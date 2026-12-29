//! 轻量 HTTP/1.1 + RFC 6455 WebSocket 服务端与 IEEE CRC32 分片帧校验辅助。
//!
//! 安全边界：
//! - 严格限制请求行、请求头、请求体与 WebSocket 帧大小上限防 OOM；
//! - 拒绝空字节、盘符前缀、反斜杠、`..` 穿越与双重百分号编码穿越；
//! - 所有普通 HTTP 响应附带安全响应头（`X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、严格 CSP）；
//! - WebSocket 握手复用 `nibi_kernel_net::websocket_accept`（底层复用 `net/src/sha1.rs`，零重复实现）；
//! - 强制校验客户端帧掩码（RFC 6455 §5.1）、RSV 位、控制帧长度与 CSWSH Origin。

use std::sync::Arc;
use std::time::Duration;

use nibi_kernel_base::TaskScope;
use nibi_kernel_net::tcp::{TcpListener, TcpStream};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::serve::protocol::{self, ServerState};

pub(crate) const MAX_REQUEST_LINE_BYTES: usize = 8 * 1024;
pub(crate) const MAX_HEADER_BYTES: usize = 32 * 1024;
pub(crate) const MAX_HEADER_COUNT: usize = 128;
pub(crate) const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_WS_FRAME_BYTES: usize = 1_048_576;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// 默认严格内容安全策略（无内联脚本与内联样式，所有静态资产同源直出）。
pub(crate) const DEFAULT_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self' ws: wss:; img-src 'self' data:; font-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

/// HTTP 解析错误，携带对应状态码与可读原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpError {
    pub status: u16,
    pub message: String,
}

impl HttpError {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

/// 解析后的 HTTP/1.1 请求。
#[derive(Debug, Clone)]
pub(crate) struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// HTTP/1.1 响应对象。
#[derive(Debug, Clone)]
pub(crate) struct HttpResponse {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub cache_control: Option<&'static str>,
    pub extra_headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub(crate) fn json(status: u16, value: &Value) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            reason: status_reason(status),
            content_type: "application/json; charset=utf-8",
            cache_control: Some("no-store"),
            extra_headers: Vec::new(),
            body,
        }
    }

    pub(crate) fn text(
        status: u16,
        content_type: &'static str,
        cache_control: Option<&'static str>,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type,
            cache_control,
            extra_headers: Vec::new(),
            body: body.into(),
        }
    }

    pub(crate) fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }

    /// 序列化为 HTTP/1.1 字节流并统一注入安全响应头（过滤 CR/LF 防响应头注入）。
    pub(crate) fn encode(&self) -> Vec<u8> {
        use std::fmt::Write;
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, self.reason);
        let _ = write!(head, "Content-Type: {}\r\n", self.content_type);
        let _ = write!(head, "Content-Length: {}\r\n", self.body.len());
        head.push_str("Connection: close\r\n");
        head.push_str("X-Content-Type-Options: nosniff\r\n");
        head.push_str("X-Frame-Options: DENY\r\n");
        head.push_str("Referrer-Policy: no-referrer\r\n");
        let _ = write!(head, "Content-Security-Policy: {DEFAULT_CSP}\r\n");
        if let Some(cache) = self.cache_control {
            let _ = write!(head, "Cache-Control: {cache}\r\n");
        }
        for (name, value) in &self.extra_headers {
            let clean_name = strip_crlf(name);
            let clean_value = strip_crlf(value);
            if !clean_name.is_empty() {
                let _ = write!(head, "{clean_name}: {clean_value}\r\n");
            }
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "Error",
    }
}

fn strip_crlf(raw: &str) -> String {
    raw.chars()
        .filter(|ch| *ch != '\r' && *ch != '\n' && *ch != '\0')
        .collect()
}

/// 校验并拆分请求目标路径与查询参数；防御 `..`、空字节、反斜杠、盘符路径与双重编码穿越。
pub(crate) fn sanitize_request_target(
    raw_target: &str,
) -> Result<(String, Vec<(String, String)>), HttpError> {
    if raw_target.is_empty() || !raw_target.starts_with('/') {
        return Err(HttpError::new(400, "request target must start with '/'"));
    }
    if raw_target.contains('\0') {
        return Err(HttpError::new(400, "null byte in request target"));
    }
    let without_fragment = raw_target.split('#').next().unwrap_or(raw_target);
    let (raw_path, raw_query) = match without_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (without_fragment, None),
    };

    let lower_path = raw_path.to_ascii_lowercase();
    if lower_path.contains("%00") || lower_path.contains("%5c") || raw_path.contains('\\') {
        return Err(HttpError::new(400, "forbidden character in path"));
    }

    let decoded_once = percent_decode(raw_path)
        .ok_or_else(|| HttpError::new(400, "invalid percent encoding in path"))?;
    validate_clean_path(&decoded_once)?;

    // 二次解码检测双重编码穿越（如 `%252e%252e`、`%252f`、`%255c`）。
    if decoded_once.contains('%')
        && let Some(decoded_twice) = percent_decode(&decoded_once)
    {
        validate_clean_path(&decoded_twice)?;
    }

    let mut query = Vec::new();
    if let Some(raw_query) = raw_query {
        for pair in raw_query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            let key = percent_decode_query(raw_key)
                .ok_or_else(|| HttpError::new(400, "invalid percent encoding in query"))?;
            let value = percent_decode_query(raw_value)
                .ok_or_else(|| HttpError::new(400, "invalid percent encoding in query"))?;
            query.push((key, value));
        }
    }

    Ok((decoded_once, query))
}

fn validate_clean_path(path: &str) -> Result<(), HttpError> {
    if path.contains('\0') || path.contains('\\') {
        return Err(HttpError::new(400, "forbidden path character"));
    }
    if path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(HttpError::new(400, "control character in path"));
    }
    let stripped = path.trim_start_matches('/');
    // 拦截 Windows 盘符路径（例如 `Z:/x`、`Z:x`），与 packages/server/src/http.ts:344-348 对齐。
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(HttpError::new(400, "drive-qualified path is forbidden"));
    }
    for segment in stripped.split('/') {
        if segment == ".." {
            return Err(HttpError::new(400, "path traversal is forbidden"));
        }
    }
    Ok(())
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_decode_query(input: &str) -> Option<String> {
    percent_decode(input)
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 从异步流解析单条 HTTP/1.1 请求（严格限制头大小、头数量与请求体上限）。
pub(crate) async fn parse_http_request<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<HttpRequest>, HttpError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpError::new(431, "request headers exceed limit"));
        }
        let n = reader
            .read(&mut chunk)
            .await
            .map_err(|_| HttpError::new(400, "failed reading request"))?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(HttpError::new(400, "incomplete HTTP request"));
        }
        let remaining = MAX_HEADER_BYTES + 4 - buf.len();
        if n > remaining {
            return Err(HttpError::new(431, "request headers exceed limit"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_bytes = &buf[..header_end];
    let leftover = &buf[header_end + 4..];

    let header_text = std::str::from_utf8(header_bytes)
        .map_err(|_| HttpError::new(400, "headers must be valid UTF-8"))?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| HttpError::new(400, "missing request line"))?;
    if request_line.len() > MAX_REQUEST_LINE_BYTES {
        return Err(HttpError::new(431, "request line exceeds limit"));
    }
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| HttpError::new(400, "missing HTTP method"))?;
    let raw_target = parts
        .next()
        .ok_or_else(|| HttpError::new(400, "missing request target"))?;
    let version = parts
        .next()
        .ok_or_else(|| HttpError::new(400, "missing HTTP version"))?;
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err(HttpError::new(400, "unsupported HTTP request line"));
    }

    let (path, query) = sanitize_request_target(raw_target)?;

    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    for line in lines {
        if headers.len() >= MAX_HEADER_COUNT {
            return Err(HttpError::new(431, "too many request headers"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| HttpError::new(400, "malformed header line"))?;
        let trimmed_name = name.trim();
        if trimmed_name.is_empty()
            || !trimmed_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(HttpError::new(400, "invalid header name"));
        }
        let trimmed_value = value.trim();
        if trimmed_name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(HttpError::new(501, "Transfer-Encoding is not supported"));
        }
        if trimmed_name.eq_ignore_ascii_case("content-length") {
            let parsed = trimmed_value
                .parse::<usize>()
                .map_err(|_| HttpError::new(400, "invalid Content-Length"))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(HttpError::new(400, "conflicting Content-Length headers"));
            }
            if parsed > MAX_BODY_BYTES {
                return Err(HttpError::new(413, "request body exceeds limit"));
            }
            content_length = Some(parsed);
        }
        headers.push((trimmed_name.to_ascii_lowercase(), trimmed_value.to_owned()));
    }

    let expected_len = content_length.unwrap_or(0);
    if leftover.len() > expected_len {
        return Err(HttpError::new(400, "unexpected extra body bytes"));
    }
    let mut body = Vec::with_capacity(expected_len);
    body.extend_from_slice(leftover);
    while body.len() < expected_len {
        let mut temp = vec![0_u8; (expected_len - body.len()).min(16 * 1024)];
        let n = reader
            .read(&mut temp)
            .await
            .map_err(|_| HttpError::new(400, "failed reading request body"))?;
        if n == 0 {
            return Err(HttpError::new(400, "truncated request body"));
        }
        body.extend_from_slice(&temp[..n]);
    }

    Ok(Some(HttpRequest {
        method: method.to_owned(),
        path,
        query,
        headers,
        body,
    }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

/// 严格同源校验（不含回环通配）：用于 Cookie 鉴权的 `POST /api/v1/rpc` 防跨端口 CSRF。
pub(crate) fn is_strict_same_origin(origin: Option<&str>, host_header: Option<&str>) -> bool {
    let Some(origin) = origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if origin == "null" {
        return false;
    }
    let Some(host_header) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(origin_url) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(origin_url.scheme(), "http" | "https") {
        return false;
    }
    let Some(origin_host) = origin_url.host_str() else {
        return false;
    };
    let origin_authority = match origin_url.port() {
        Some(port) => format!("{origin_host}:{port}"),
        None => origin_host.to_owned(),
    };
    origin_authority.eq_ignore_ascii_case(host_header)
}

/// 浏览器 CSWSH 防护：对齐 `packages/server/src/http.ts:281-299` 并限定 http/https scheme。
pub(crate) fn is_ws_origin_allowed(origin: Option<&str>, host_header: Option<&str>) -> bool {
    let Some(origin) = origin.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if origin == "null" {
        return false;
    }
    let Some(host_header) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(origin_url) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(origin_url.scheme(), "http" | "https") {
        return false;
    }
    let Some(origin_host) = origin_url.host_str() else {
        return false;
    };
    let origin_authority = match origin_url.port() {
        Some(port) => format!("{origin_host}:{port}"),
        None => origin_host.to_owned(),
    };
    if origin_authority.eq_ignore_ascii_case(host_header) {
        return true;
    }
    let req_host = extract_hostname(host_header);
    is_loopback_hostname(origin_host) && is_loopback_hostname(req_host)
}

fn extract_hostname(host_header: &str) -> &str {
    if host_header.starts_with('[') {
        host_header
            .split(']')
            .next()
            .map_or(host_header, |s| &s[1..])
    } else {
        host_header.split(':').next().unwrap_or(host_header)
    }
}

fn is_loopback_hostname(host: &str) -> bool {
    let normalized = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    normalized.eq_ignore_ascii_case("localhost") || normalized == "127.0.0.1" || normalized == "::1"
}

/// 检查 HTTP 请求是否满足 RFC 6455 服务端升级握手并返回 `Sec-WebSocket-Accept`。
pub(crate) fn validate_ws_upgrade(req: &HttpRequest) -> Result<String, HttpError> {
    if req.method != "GET" {
        return Err(HttpError::new(405, "WebSocket upgrade requires GET"));
    }
    let upgrade = req.header("upgrade").unwrap_or("");
    if !upgrade.eq_ignore_ascii_case("websocket") {
        return Err(HttpError::new(400, "missing Upgrade: websocket header"));
    }
    let connection = req.header("connection").unwrap_or("");
    if !connection
        .split(',')
        .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    {
        return Err(HttpError::new(400, "missing Connection: Upgrade header"));
    }
    let version = req.header("sec-websocket-version").unwrap_or("");
    if version != "13" {
        return Err(HttpError::new(400, "Sec-WebSocket-Version must be 13"));
    }
    let key = req
        .header("sec-websocket-key")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HttpError::new(400, "missing Sec-WebSocket-Key header"))?;
    Ok(nibi_kernel_net::websocket_accept(key))
}

/// 生成 HTTP 101 Switching Protocols 响应字节。
pub(crate) fn ws_handshake_response(accept: &str, set_cookie: Option<&str>) -> Vec<u8> {
    use std::fmt::Write;
    let mut head = String::from("HTTP/1.1 101 Switching Protocols\r\n");
    head.push_str("Upgrade: websocket\r\n");
    head.push_str("Connection: Upgrade\r\n");
    let _ = write!(head, "Sec-WebSocket-Accept: {}\r\n", strip_crlf(accept));
    if let Some(cookie) = set_cookie {
        let _ = write!(head, "Set-Cookie: {}\r\n", strip_crlf(cookie));
    }
    head.push_str("\r\n");
    head.into_bytes()
}

/// RFC 6455 操作码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WsOpcode {
    Continuation = 0,
    Text = 1,
    Binary = 2,
    Close = 8,
    Ping = 9,
    Pong = 10,
}

impl WsOpcode {
    fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Continuation),
            1 => Some(Self::Text),
            2 => Some(Self::Binary),
            8 => Some(Self::Close),
            9 => Some(Self::Ping),
            10 => Some(Self::Pong),
            _ => None,
        }
    }

    fn is_control(self) -> bool {
        matches!(self, Self::Close | Self::Ping | Self::Pong)
    }
}

/// 单个 WebSocket 帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WsFrame {
    pub fin: bool,
    pub opcode: WsOpcode,
    pub payload: Vec<u8>,
}

/// WebSocket 编解码错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WsError(pub String);

/// 编码单个 WebSocket 帧（服务端发送 `mask = None`，测试客户端发送 `Some(mask_key)`）。
pub(crate) fn encode_ws_frame(
    fin: bool,
    opcode: WsOpcode,
    payload: &[u8],
    mask: Option<[u8; 4]>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    let first = (if fin { 0x80 } else { 0x00 }) | (opcode as u8);
    out.push(first);
    let mask_bit = if mask.is_some() { 0x80 } else { 0x00 };
    let len = payload.len();
    if len <= 125 {
        out.push(mask_bit | (len as u8));
    } else if len <= u16::MAX as usize {
        out.push(mask_bit | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(mask_bit | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if let Some(key) = mask {
        out.extend_from_slice(&key);
        for (idx, byte) in payload.iter().enumerate() {
            out.push(byte ^ key[idx & 3]);
        }
    } else {
        out.extend_from_slice(payload);
    }
    out
}

/// 从流读取单个 WebSocket 帧（服务端模式下强制客户端掩码）。
pub(crate) async fn read_ws_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    require_masked: bool,
    max_payload: usize,
) -> Result<Option<WsFrame>, WsError> {
    let mut header = [0_u8; 2];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(WsError(format!("read ws header failed: {err}"))),
    }

    let fin = (header[0] & 0x80) != 0;
    let rsv = header[0] & 0x70;
    if rsv != 0 {
        return Err(WsError("non-zero RSV bits are not allowed".to_owned()));
    }
    let opcode = WsOpcode::from_u8(header[0] & 0x0f)
        .ok_or_else(|| WsError("unsupported WebSocket opcode".to_owned()))?;
    let masked = (header[1] & 0x80) != 0;
    if require_masked && !masked {
        return Err(WsError("client WebSocket frames must be masked".to_owned()));
    }
    let len_code = header[1] & 0x7f;
    let payload_len: usize = match len_code {
        0..=125 => usize::from(len_code),
        126 => {
            let mut ext = [0_u8; 2];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|err| WsError(format!("read ws 16-bit length failed: {err}")))?;
            usize::from(u16::from_be_bytes(ext))
        }
        _ => {
            let mut ext = [0_u8; 8];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|err| WsError(format!("read ws 64-bit length failed: {err}")))?;
            let raw_len = u64::from_be_bytes(ext);
            usize::try_from(raw_len)
                .map_err(|_| WsError("WebSocket payload length overflow".to_owned()))?
        }
    };

    if opcode.is_control() && (!fin || payload_len > 125) {
        return Err(WsError("invalid WebSocket control frame".to_owned()));
    }
    if payload_len > max_payload {
        return Err(WsError("WebSocket frame exceeds payload limit".to_owned()));
    }

    let mask_key = if masked {
        let mut key = [0_u8; 4];
        reader
            .read_exact(&mut key)
            .await
            .map_err(|err| WsError(format!("read ws mask key failed: {err}")))?;
        Some(key)
    } else {
        None
    };

    let mut payload = vec![0_u8; payload_len];
    if payload_len > 0 {
        reader
            .read_exact(&mut payload)
            .await
            .map_err(|err| WsError(format!("read ws payload failed: {err}")))?;
    }
    if let Some(key) = mask_key {
        for (idx, byte) in payload.iter_mut().enumerate() {
            *byte ^= key[idx & 3];
        }
    }

    Ok(Some(WsFrame {
        fin,
        opcode,
        payload,
    }))
}

/// 读取并重组一条完整的文本/二进制消息，自动应答 Ping 并处理 Close。
pub(crate) async fn read_ws_message<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    require_masked: bool,
    max_payload: usize,
) -> Result<Option<(WsOpcode, Vec<u8>)>, WsError> {
    let mut frag_opcode: Option<WsOpcode> = None;
    let mut frag_buf: Vec<u8> = Vec::new();
    loop {
        let Some(frame) = read_ws_frame(reader, require_masked, max_payload).await? else {
            return Ok(None);
        };
        match frame.opcode {
            WsOpcode::Ping => {
                let pong = encode_ws_frame(true, WsOpcode::Pong, &frame.payload, None);
                writer
                    .write_all(&pong)
                    .await
                    .map_err(|err| WsError(format!("send pong failed: {err}")))?;
                let _ = writer.flush().await;
            }
            WsOpcode::Pong => {}
            WsOpcode::Close => {
                let code = if frame.payload.len() >= 2 {
                    &frame.payload[..2]
                } else {
                    &1000_u16.to_be_bytes()[..]
                };
                let close = encode_ws_frame(true, WsOpcode::Close, code, None);
                let _ = writer.write_all(&close).await;
                let _ = writer.flush().await;
                return Ok(None);
            }
            WsOpcode::Text | WsOpcode::Binary => {
                if frag_opcode.is_some() {
                    return Err(WsError(
                        "unexpected new data frame during fragmentation".to_owned(),
                    ));
                }
                if frame.fin {
                    return Ok(Some((frame.opcode, frame.payload)));
                }
                frag_opcode = Some(frame.opcode);
                frag_buf = frame.payload;
            }
            WsOpcode::Continuation => {
                let Some(op) = frag_opcode else {
                    return Err(WsError("unexpected continuation frame".to_owned()));
                };
                if frag_buf.len().saturating_add(frame.payload.len()) > max_payload {
                    return Err(WsError(
                        "fragmented WebSocket message exceeds limit".to_owned(),
                    ));
                }
                frag_buf.extend_from_slice(&frame.payload);
                if frame.fin {
                    return Ok(Some((op, frag_buf)));
                }
            }
        }
    }
}

/// 发送文本帧（服务端非掩码）。
pub(crate) async fn send_ws_text<W: AsyncWrite + Unpin>(
    writer: &mut W,
    text: &str,
) -> Result<(), WsError> {
    let frame = encode_ws_frame(true, WsOpcode::Text, text.as_bytes(), None);
    writer
        .write_all(&frame)
        .await
        .map_err(|err| WsError(format!("write ws text failed: {err}")))?;
    writer
        .flush()
        .await
        .map_err(|err| WsError(format!("flush ws text failed: {err}")))
}

/// IEEE 802.3 CRC32（兼容 Relay V2 / `ws2` 分片校验语义）。
pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// 为 `ws2` 消息分片封装带 CRC32 的信封（Base64 无损载荷，保证每片外层 JSON `<= MAX_WS_FRAME_BYTES`）。
#[allow(dead_code)] // 供后续 Relay V2 桥接复用
pub(crate) fn encode_ws2_fragments(
    message_seq: u64,
    payload: &[u8],
    max_envelope_bytes: usize,
) -> Vec<Value> {
    use base64::Engine;
    // 预留 JSON 字段名、数字与引号开销（至少 256 字节），并换算 Base64 4/3 膨胀系数。
    const ENVELOPE_OVERHEAD: usize = 256;
    let budget = max_envelope_bytes.clamp(ENVELOPE_OVERHEAD + 4, MAX_WS_FRAME_BYTES);
    let max_b64_len = budget.saturating_sub(ENVELOPE_OVERHEAD);
    let chunk_size = ((max_b64_len / 4) * 3).max(1);
    let total_bytes = payload.len();
    let crc = crc32_ieee(payload);
    if payload.is_empty() {
        return vec![json!({
            "type": "data",
            "encoding": "base64",
            "messageSeq": message_seq,
            "fragmentIndex": 0,
            "fragmentCount": 1,
            "messageBytes": 0,
            "crc32": crc,
            "payload": "",
        })];
    }
    let count = total_bytes.div_ceil(chunk_size);
    payload
        .chunks(chunk_size)
        .enumerate()
        .map(|(index, chunk)| {
            let encoded = base64::engine::general_purpose::STANDARD.encode(chunk);
            json!({
                "type": "data",
                "encoding": "base64",
                "messageSeq": message_seq,
                "fragmentIndex": index,
                "fragmentCount": count,
                "messageBytes": total_bytes,
                "crc32": crc,
                "payload": encoded,
            })
        })
        .collect()
}

/// 校验单个 `ws2` 完整载荷与期望 CRC32 是否一致。
#[allow(dead_code)] // 供后续 Relay V2 桥接复用
pub(crate) fn verify_ws2_crc32(payload: &[u8], expected_crc32: u32) -> bool {
    crc32_ieee(payload) == expected_crc32
}

/// 监听并并发服务 HTTP/1.1 与 WebSocket 连接，支持优雅关停信号。
pub(crate) async fn serve_listener(
    listener: TcpListener,
    state: Arc<ServerState>,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    let scope = TaskScope::root("nibi-serve", |panic| {
        tracing::error!(target: "nibi_serve", task = panic.task, message = %panic.message, "serve task panicked");
    });
    let spawner = scope.spawner();
    loop {
        tokio::select! {
            () = shutdown.cancelled() => {
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        let state = state.clone();
                        let shutdown = shutdown.clone();
                        drop(spawner.spawn("conn", async move {
                            if let Err(err) = handle_connection(stream, peer.ip().to_string(), state, shutdown).await {
                                tracing::debug!(target: "nibi_serve", %err, "connection closed with error");
                            }
                        }));
                    }
                    Err(err) => {
                        tracing::warn!(target: "nibi_serve", %err, "accept failed");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            }
        }
    }
    let _ = tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, async {
        // 留出短窗供在途任务完成 Close / 响应刷出；scope drop 时兜底中止剩余任务。
        tokio::time::sleep(Duration::from_millis(50)).await;
    })
    .await;
    drop(scope);
    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    peer_ip: String,
    state: Arc<ServerState>,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let (mut reader, mut writer) = stream.into_split();
    let parsed = match tokio::time::timeout(READ_TIMEOUT, parse_http_request(&mut reader)).await {
        Ok(Ok(Some(req))) => req,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(http_err)) => {
            let resp = HttpResponse::json(http_err.status, &json!({ "error": http_err.message }));
            let _ = writer.write_all(&resp.encode()).await;
            let _ = writer.flush().await;
            return Ok(());
        }
        Err(_) => {
            let resp = HttpResponse::json(400, &json!({ "error": "request timeout" }));
            let _ = writer.write_all(&resp.encode()).await;
            let _ = writer.flush().await;
            return Ok(());
        }
    };

    if parsed.path == "/api/v1/remote/ws2" {
        return protocol::handle_ws2_upgrade(parsed, peer_ip, state, reader, writer, shutdown)
            .await;
    }

    let response = protocol::handle_http(parsed, &peer_ip, &state).await;
    writer
        .write_all(&response.encode())
        .await
        .map_err(|err| format!("write response failed: {err}"))?;
    writer
        .flush()
        .await
        .map_err(|err| format!("flush response failed: {err}"))?;
    Ok(())
}
