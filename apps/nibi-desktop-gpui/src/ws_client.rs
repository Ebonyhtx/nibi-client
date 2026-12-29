//! 纯 Rust RFC 6455 WebSocket 客户端（支持 `ws://` / `wss://`、HTTP `CONNECT` 代理与自定义 CA）。
//!
//! 复用 `crate::http` 管理的共享 `nibi-net-rt` Tokio 运行时线程，向 GPUI 业务层暴露
//! 无需 Tokio 上下文的 [`WsSender`] + `smol::channel::Receiver<WsInbound>` 接口。
//!
//! 安全边界：
//! - 严格校验 `101 Switching Protocols`、`Upgrade`、`Connection` 与 `Sec-WebSocket-Accept`；
//! - 所有客户端出站帧均按 RFC 6455 §5.3 设置 MASK 位并使用 CSPRNG 生成 4 字节掩码；
//! - 强制单帧与重组消息上限（默认 16 MiB，Relay V2 可下调至 1 MiB），防止内存放大；
//! - 拒绝请求头中的 CR/LF，错误文案不泄露完整 URL 查询串或凭据。

use std::fs;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::ClientConfig;
use rustls::RootCertStore;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::mpsc as tokio_mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use url::Url;

use crate::http::{block_on_net, ensure_rustls_provider, spawn_on_net_runtime};
use crate::network;
use crate::settings::{self, NativeSettings};

pub const DEFAULT_MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HANDSHAKE_BYTES: usize = 64 * 1024;
const MAX_CONTROL_PAYLOAD_BYTES: usize = 125;
const CLOSE_GRACE_SECS: u64 = 2;

const OPCODE_CONT: u8 = 0x0;
const OPCODE_TEXT: u8 = 0x1;
const OPCODE_BINARY: u8 = 0x2;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;

#[derive(Debug, Clone)]
pub struct WsConnectOptions {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub max_frame_bytes: usize,
    pub connect_timeout_secs: u64,
}

impl WsConnectOptions {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            connect_timeout_secs: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsInbound {
    Text(String),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Closed { code: Option<u16>, reason: String },
    Error(String),
}

enum WsOutbound {
    Text(String),
    Ping(Vec<u8>),
    Close,
}

#[derive(Clone)]
pub struct WsSender {
    tx: tokio_mpsc::UnboundedSender<WsOutbound>,
}

impl WsSender {
    pub fn send_text(&self, text: &str) -> Result<(), String> {
        self.tx
            .send(WsOutbound::Text(text.to_owned()))
            .map_err(|_| "WebSocket 连接已关闭".to_owned())
    }

    pub fn send_ping(&self, payload: &[u8]) -> Result<(), String> {
        if payload.len() > MAX_CONTROL_PAYLOAD_BYTES {
            return Err("WebSocket Ping 载荷不能超过 125 字节".to_owned());
        }
        self.tx
            .send(WsOutbound::Ping(payload.to_vec()))
            .map_err(|_| "WebSocket 连接已关闭".to_owned())
    }

    pub fn close(&self) {
        let _ = self.tx.send(WsOutbound::Close);
    }
}

pub struct WsClient;

impl WsClient {
    pub fn connect(
        options: WsConnectOptions,
    ) -> Result<(WsSender, smol::channel::Receiver<WsInbound>), String> {
        if options.max_frame_bytes == 0 {
            return Err("WebSocket max_frame_bytes 必须大于 0".to_owned());
        }
        let parsed = Url::parse(&options.url).map_err(|_| "WebSocket URL 非法".to_owned())?;
        if !matches!(parsed.scheme(), "ws" | "wss") {
            return Err("仅支持 ws:// 或 wss:// WebSocket 地址".to_owned());
        }
        let host = parsed
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "WebSocket URL 缺少主机名".to_owned())?
            .to_owned();
        validate_custom_headers(&options.headers)?;

        crate::resource_monitor::record_http_request("GET", &options.url);
        let settings = settings::load_settings();
        let timeout_dur = Duration::from_secs(options.connect_timeout_secs.max(1));
        let max_frame_bytes = options.max_frame_bytes;
        let headers = options.headers.clone();

        let (stream, leftover) = block_on_net(async move {
            tokio::time::timeout(timeout_dur, establish_ws(parsed, host, headers, settings))
                .await
                .map_err(|_| "WebSocket 握手超时".to_owned())?
        })??;

        let (out_tx, out_rx) = tokio_mpsc::unbounded_channel();
        let (in_tx, in_rx) = smol::channel::unbounded();
        spawn_on_net_runtime(run_ws_pump(
            stream,
            leftover,
            max_frame_bytes,
            out_rx,
            in_tx,
        ))?;
        Ok((WsSender { tx: out_tx }, in_rx))
    }
}

enum WsStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    ProxyTls(Box<TlsStream<TlsStream<TcpStream>>>),
}

impl AsyncRead for WsStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::Tls(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::ProxyTls(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for WsStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::Tls(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::ProxyTls(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => Pin::new(stream).poll_flush(cx),
            Self::ProxyTls(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::ProxyTls(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

struct PrefixedReader<R> {
    prefix: Vec<u8>,
    offset: usize,
    inner: R,
}

impl<R: AsyncRead + Unpin> PrefixedReader<R> {
    fn new(prefix: Vec<u8>, inner: R) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }

    async fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        let mut filled = 0;
        if self.offset < self.prefix.len() {
            let avail = self.prefix.len() - self.offset;
            let take = avail.min(buf.len());
            buf[..take].copy_from_slice(&self.prefix[self.offset..self.offset + take]);
            self.offset += take;
            filled += take;
            if self.offset == self.prefix.len() {
                self.prefix.clear();
                self.offset = 0;
            }
        }
        if filled < buf.len() {
            self.inner.read_exact(&mut buf[filled..]).await?;
        }
        Ok(())
    }
}

struct ParsedFrame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

fn validate_custom_headers(headers: &[(String, String)]) -> Result<(), String> {
    for (name, value) in headers {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.contains(['\r', '\n', ':']) || value.contains(['\r', '\n'])
        {
            return Err("WebSocket 请求头包含非法字符".to_owned());
        }
    }
    Ok(())
}

fn compute_accept_key(ws_key: &str) -> String {
    let mut combined = String::with_capacity(ws_key.len() + WS_GUID.len());
    combined.push_str(ws_key);
    combined.push_str(WS_GUID);
    let sum = digest(&SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes());
    BASE64_STANDARD.encode(sum.as_ref())
}

fn generate_ws_key() -> Result<String, String> {
    let mut raw = [0u8; 16];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| "生成 WebSocket 随机密钥失败".to_owned())?;
    Ok(BASE64_STANDARD.encode(raw))
}

fn host_without_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

fn format_host_header(host: &str, port: u16, is_tls: bool) -> String {
    let bare = host_without_brackets(host);
    let display_host = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_owned()
    };
    let is_default_port = (is_tls && port == 443) || (!is_tls && port == 80);
    if is_default_port {
        display_host
    } else {
        format!("{display_host}:{port}")
    }
}

fn format_connect_authority(host: &str, port: u16) -> String {
    let bare = host_without_brackets(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

fn request_target(url: &Url) -> String {
    let path = if url.path().is_empty() {
        "/"
    } else {
        url.path()
    };
    match url.query() {
        Some(query) if !query.is_empty() => format!("{path}?{query}"),
        _ => path.to_owned(),
    }
}

fn env_var_non_empty(keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| std::env::var(key).ok())
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

fn host_matches_no_proxy(host: &str, port: u16, no_proxy: &str) -> bool {
    let normalized_host = host_without_brackets(host).trim().to_ascii_lowercase();
    for raw_entry in no_proxy.split(',') {
        let entry = raw_entry.trim().to_ascii_lowercase();
        if entry.is_empty() {
            continue;
        }
        if entry == "*" {
            return true;
        }
        let (entry_host, entry_port) = split_no_proxy_entry(&entry);
        if let Some(expected_port) = entry_port
            && expected_port != port
        {
            continue;
        }
        let entry_host = host_without_brackets(entry_host);
        if let Some(suffix) = entry_host.strip_prefix('.') {
            if normalized_host == suffix || normalized_host.ends_with(entry_host) {
                return true;
            }
        } else if normalized_host == entry_host
            || normalized_host.ends_with(&format!(".{entry_host}"))
        {
            return true;
        }
    }
    false
}

fn split_no_proxy_entry(entry: &str) -> (&str, Option<u16>) {
    if let Some(rest) = entry.strip_prefix('[')
        && let Some((host, after)) = rest.split_once(']')
    {
        let port = after.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        return (host, port);
    }
    // 含多个冒号时视为裸 IPv6 地址，不拆端口。
    if entry.matches(':').count() == 1
        && let Some((host, port_str)) = entry.split_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host, Some(port));
    }
    (entry, None)
}

fn resolve_ws_proxy(
    settings: &NativeSettings,
    scheme: &str,
    host: &str,
    port: u16,
) -> Option<String> {
    let mode = settings::resolve_http_proxy_mode(settings);
    if mode == "manual" {
        let proxy = network::normalize_proxy_value(settings.http_proxy.as_deref())?;
        let no_proxy = network::merge_implicit_no_proxy(settings.http_proxy_no_proxy.as_deref());
        if host_matches_no_proxy(host, port, &no_proxy) {
            return None;
        }
        return Some(proxy);
    }

    let no_proxy = settings
        .http_proxy_no_proxy
        .as_deref()
        .and_then(|value| network::normalize_no_proxy_value(Some(value)))
        .map(|value| network::merge_implicit_no_proxy(Some(&value)))
        .or_else(|| env_var_non_empty(&["no_proxy", "NO_PROXY"]));
    if let Some(list) = no_proxy.as_deref()
        && host_matches_no_proxy(host, port, list)
    {
        return None;
    }
    let env_proxy = if scheme == "wss" {
        env_var_non_empty(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"])
    } else {
        env_var_non_empty(&["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"])
    }?;
    network::normalize_proxy_value(Some(&env_proxy))
}

fn build_tls_config(settings: &NativeSettings) -> Result<Arc<ClientConfig>, String> {
    ensure_rustls_provider();
    let mut root_store = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = root_store.add(cert);
    }
    if let Some(ca_path) = settings
        .http_proxy_ca_cert_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let pem_bytes =
            fs::read(ca_path).map_err(|error| format!("读取自定义 CA 证书失败：{error}"))?;
        let mut added = 0usize;
        for item in CertificateDer::pem_slice_iter(&pem_bytes) {
            let cert = item.map_err(|error| format!("解析自定义 CA 证书失败：{error}"))?;
            root_store
                .add(cert)
                .map_err(|error| format!("添加自定义 CA 证书失败：{error}"))?;
            added += 1;
        }
        if added == 0 {
            return Err("自定义 CA 证书文件未包含有效证书".to_owned());
        }
    }
    // 原因：仓库锁文件仅锁定 `ring`，刻意不启用 `aws-lc-rs` 以避免引入新的 C/CMake 依赖。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("初始化 TLS 协议版本失败：{error}"))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

async fn connect_via_http_proxy(
    proxy_url_str: &str,
    target_host: &str,
    target_port: u16,
    settings: &NativeSettings,
) -> Result<WsStream, String> {
    let proxy_url = Url::parse(proxy_url_str).map_err(|_| "代理地址非法".to_owned())?;
    let proxy_is_tls = match proxy_url.scheme() {
        "http" => false,
        "https" => true,
        _ => return Err("WebSocket 暂仅支持 HTTP/HTTPS 代理隧道".to_owned()),
    };
    let proxy_host = proxy_url
        .host_str()
        .ok_or_else(|| "代理地址缺少主机名".to_owned())?
        .to_owned();
    let proxy_port = proxy_url
        .port()
        .unwrap_or(if proxy_is_tls { 443 } else { 80 });
    let tcp = TcpStream::connect((host_without_brackets(&proxy_host), proxy_port))
        .await
        .map_err(|error| format!("连接代理失败：{error}"))?;
    let mut stream = if proxy_is_tls {
        let tls_config = build_tls_config(settings)?;
        let server_name = ServerName::try_from(host_without_brackets(&proxy_host).to_owned())
            .map_err(|_| "代理 TLS 主机名非法".to_owned())?;
        let tls = TlsConnector::from(tls_config)
            .connect(server_name, tcp)
            .await
            .map_err(|error| format!("代理 TLS 握手失败：{error}"))?;
        WsStream::Tls(Box::new(tls))
    } else {
        WsStream::Plain(tcp)
    };

    let authority = format_connect_authority(target_host, target_port);
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !proxy_url.username().is_empty() || proxy_url.password().is_some() {
        let creds = format!(
            "{}:{}",
            proxy_url.username(),
            proxy_url.password().unwrap_or("")
        );
        let encoded = BASE64_STANDARD.encode(creds.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|error| format!("发送代理 CONNECT 请求失败：{error}"))?;
    stream
        .flush()
        .await
        .map_err(|error| format!("刷新代理 CONNECT 请求失败：{error}"))?;

    let (head, _leftover) = read_http_head(&mut stream, MAX_HANDSHAKE_BYTES).await?;
    let status = parse_status_code(&head).ok_or_else(|| "代理 CONNECT 响应无效".to_owned())?;
    if !(200..300).contains(&status) {
        return Err(format!("代理 CONNECT 隧道建立失败（HTTP {status}）"));
    }
    Ok(stream)
}

async fn establish_ws(
    url: Url,
    host: String,
    custom_headers: Vec<(String, String)>,
    settings: NativeSettings,
) -> Result<(WsStream, Vec<u8>), String> {
    let is_tls = url.scheme() == "wss";
    let port = url.port().unwrap_or(if is_tls { 443 } else { 80 });
    let proxy = resolve_ws_proxy(&settings, url.scheme(), &host, port);

    let transport = match proxy {
        Some(proxy_url) => connect_via_http_proxy(&proxy_url, &host, port, &settings).await?,
        None => {
            let tcp = TcpStream::connect((host_without_brackets(&host), port))
                .await
                .map_err(|error| format!("连接 WebSocket 服务器失败：{error}"))?;
            WsStream::Plain(tcp)
        }
    };

    let mut stream = if is_tls {
        let tls_config = build_tls_config(&settings)?;
        let server_name = ServerName::try_from(host_without_brackets(&host).to_owned())
            .map_err(|_| "WebSocket TLS 主机名非法".to_owned())?;
        let connector = TlsConnector::from(tls_config);
        match transport {
            WsStream::Plain(tcp) => {
                let tls = connector
                    .connect(server_name, tcp)
                    .await
                    .map_err(|error| format!("WebSocket TLS 握手失败：{error}"))?;
                WsStream::Tls(Box::new(tls))
            }
            WsStream::Tls(proxy_tls) => {
                let tls = connector
                    .connect(server_name, *proxy_tls)
                    .await
                    .map_err(|error| format!("WebSocket 隧道 TLS 握手失败：{error}"))?;
                WsStream::ProxyTls(Box::new(tls))
            }
            WsStream::ProxyTls(_) => {
                return Err("不支持嵌套多层代理 TLS 隧道".to_owned());
            }
        }
    } else {
        transport
    };

    let ws_key = generate_ws_key()?;
    let target = request_target(&url);
    let host_header = format_host_header(&host, port, is_tls);
    let mut request = format!(
        "GET {target} HTTP/1.1\r\n\
Host: {host_header}\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Key: {ws_key}\r\n\
Sec-WebSocket-Version: 13\r\n"
    );
    for (name, value) in &custom_headers {
        let trimmed = name.trim();
        if matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "host" | "upgrade" | "connection" | "sec-websocket-key" | "sec-websocket-version"
        ) {
            continue;
        }
        request.push_str(trimmed);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");

    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| format!("发送 WebSocket 握手请求失败：{error}"))?;
    stream
        .flush()
        .await
        .map_err(|error| format!("刷新 WebSocket 握手请求失败：{error}"))?;

    let (head, leftover) = read_http_head(&mut stream, MAX_HANDSHAKE_BYTES).await?;
    validate_handshake_response(&head, &ws_key)?;
    Ok((stream, leftover))
}

async fn read_http_head<S: AsyncRead + Unpin>(
    stream: &mut S,
    max_bytes: usize,
) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut temp = [0u8; 1024];
    loop {
        if let Some(pos) = find_header_end(&buf) {
            let head_bytes = &buf[..pos];
            let leftover = buf[pos + 4..].to_vec();
            let head = String::from_utf8_lossy(head_bytes).into_owned();
            return Ok((head, leftover));
        }
        if buf.len() >= max_bytes {
            return Err("WebSocket 握手响应头超过大小上限".to_owned());
        }
        let read = stream
            .read(&mut temp)
            .await
            .map_err(|error| format!("读取握手响应失败：{error}"))?;
        if read == 0 {
            return Err("WebSocket 握手响应提前断开".to_owned());
        }
        buf.extend_from_slice(&temp[..read]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_status_code(head: &str) -> Option<u16> {
    let status_line = head.lines().next()?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

fn validate_handshake_response(head: &str, ws_key: &str) -> Result<(), String> {
    let status =
        parse_status_code(head).ok_or_else(|| "WebSocket 握手响应状态行非法".to_owned())?;
    if status != 101 {
        return Err(format!("WebSocket 握手失败（HTTP {status}）"));
    }
    let mut upgrade_ok = false;
    let mut connection_ok = false;
    let mut accept_value: Option<String> = None;
    for line in head.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
            upgrade_ok = true;
        } else if name.eq_ignore_ascii_case("connection")
            && value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        {
            connection_ok = true;
        } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
            accept_value = Some(value.to_owned());
        }
    }
    if !upgrade_ok || !connection_ok {
        return Err("WebSocket 握手响应缺少 Upgrade/Connection 头".to_owned());
    }
    let expected = compute_accept_key(ws_key);
    match accept_value {
        Some(actual) if actual == expected => Ok(()),
        _ => Err("WebSocket 握手响应 Sec-WebSocket-Accept 校验失败".to_owned()),
    }
}

async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut PrefixedReader<R>,
    max_frame_bytes: usize,
) -> Result<Option<ParsedFrame>, String> {
    let mut head = [0u8; 2];
    match reader.read_exact(&mut head).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(format!("读取 WebSocket 帧头失败：{error}")),
    }
    let fin = (head[0] & 0x80) != 0;
    if (head[0] & 0x70) != 0 {
        return Err("收到未协商的 WebSocket 扩展保留位".to_owned());
    }
    let opcode = head[0] & 0x0f;
    let masked = (head[1] & 0x80) != 0;
    if masked {
        return Err("服务端 WebSocket 帧不允许携带掩码".to_owned());
    }
    let len_code = head[1] & 0x7f;
    let payload_len: u64 = match len_code {
        0..=125 => u64::from(len_code),
        126 => {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|error| format!("读取 WebSocket 扩展长度失败：{error}"))?;
            u64::from(u16::from_be_bytes(ext))
        }
        127 => {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .await
                .map_err(|error| format!("读取 WebSocket 扩展长度失败：{error}"))?;
            let value = u64::from_be_bytes(ext);
            if (value & (1u64 << 63)) != 0 {
                return Err("WebSocket 帧长度最高位非法".to_owned());
            }
            value
        }
        _ => unreachable!(),
    };

    if opcode >= 0x8 && (!fin || payload_len > MAX_CONTROL_PAYLOAD_BYTES as u64) {
        return Err("WebSocket 控制帧非法（分片或超长）".to_owned());
    }
    if payload_len > max_frame_bytes as u64 {
        return Err(format!(
            "WebSocket 帧大小超过限制（{payload_len} > {max_frame_bytes} 字节）"
        ));
    }

    let len = payload_len as usize;
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader
            .read_exact(&mut payload)
            .await
            .map_err(|error| format!("读取 WebSocket 帧载荷失败：{error}"))?;
    }
    Ok(Some(ParsedFrame {
        fin,
        opcode,
        payload,
    }))
}

async fn write_client_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    opcode: u8,
    payload: &[u8],
) -> Result<(), String> {
    let mut mask = [0u8; 4];
    SystemRandom::new()
        .fill(&mut mask)
        .map_err(|_| "生成 WebSocket 帧掩码失败".to_owned())?;

    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len <= 125 {
        frame.push(0x80 | (len as u8));
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (idx, byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[idx % 4]);
    }
    writer
        .write_all(&frame)
        .await
        .map_err(|error| format!("发送 WebSocket 帧失败：{error}"))?;
    writer
        .flush()
        .await
        .map_err(|error| format!("刷新 WebSocket 帧失败：{error}"))?;
    Ok(())
}

fn parse_close_payload(payload: &[u8]) -> Result<(Option<u16>, String), String> {
    if payload.is_empty() {
        return Ok((None, String::new()));
    }
    if payload.len() == 1 {
        return Err("WebSocket Close 帧长度非法".to_owned());
    }
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    let reason = String::from_utf8(payload[2..].to_vec())
        .map_err(|_| "WebSocket Close 帧原因不是合法 UTF-8".to_owned())?;
    Ok((Some(code), reason))
}

enum WsControl {
    Pong(Vec<u8>),
    Close(Option<u16>),
}

async fn run_ws_pump(
    stream: WsStream,
    leftover: Vec<u8>,
    max_frame_bytes: usize,
    mut out_rx: tokio_mpsc::UnboundedReceiver<WsOutbound>,
    in_tx: smol::channel::Sender<WsInbound>,
) {
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = PrefixedReader::new(leftover, read_half);
    let (ctrl_tx, mut ctrl_rx) = tokio_mpsc::unbounded_channel::<WsControl>();
    let close_grace = Arc::new(tokio::sync::Notify::new());
    let writer_close_grace = Arc::clone(&close_grace);
    let close_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer_close_sent = Arc::clone(&close_sent);
    let writer_err_tx = in_tx.clone();

    // 拆分独立写任务与读任务，确保 `read_frame` 不会在帧中途被 select 取消而破坏流状态，
    // 同时无需启用 `tokio-macros`（避免引入锁文件之外的 proc-macro crate）。
    tokio::spawn(async move {
        loop {
            match crate::http::race2(out_rx.recv(), ctrl_rx.recv()).await {
                crate::http::Either::Left(Some(WsOutbound::Text(text))) => {
                    if let Err(err) =
                        write_client_frame(&mut write_half, OPCODE_TEXT, text.as_bytes()).await
                    {
                        let _ = writer_err_tx.send(WsInbound::Error(err)).await;
                        break;
                    }
                }
                crate::http::Either::Left(Some(WsOutbound::Ping(payload))) => {
                    if let Err(err) =
                        write_client_frame(&mut write_half, OPCODE_PING, &payload).await
                    {
                        let _ = writer_err_tx.send(WsInbound::Error(err)).await;
                        break;
                    }
                }
                crate::http::Either::Left(Some(WsOutbound::Close)) => {
                    if !writer_close_sent.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        let _ = write_client_frame(
                            &mut write_half,
                            OPCODE_CLOSE,
                            &1000u16.to_be_bytes(),
                        )
                        .await;
                    }
                    let notify = Arc::clone(&writer_close_grace);
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(CLOSE_GRACE_SECS)).await;
                        notify.notify_waiters();
                    });
                    break;
                }
                crate::http::Either::Left(None) | crate::http::Either::Right(None) => {
                    if !writer_close_sent.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        let _ = write_client_frame(
                            &mut write_half,
                            OPCODE_CLOSE,
                            &1000u16.to_be_bytes(),
                        )
                        .await;
                    }
                    break;
                }
                crate::http::Either::Right(Some(WsControl::Pong(payload))) => {
                    if let Err(err) =
                        write_client_frame(&mut write_half, OPCODE_PONG, &payload).await
                    {
                        let _ = writer_err_tx.send(WsInbound::Error(err)).await;
                        break;
                    }
                }
                crate::http::Either::Right(Some(WsControl::Close(code))) => {
                    let reply = code.map(|c| c.to_be_bytes().to_vec()).unwrap_or_default();
                    let _ = write_client_frame(&mut write_half, OPCODE_CLOSE, &reply).await;
                    break;
                }
            }
        }
        let _ = write_half.shutdown().await;
    });

    let mut frag_opcode: Option<u8> = None;
    let mut frag_buf: Vec<u8> = Vec::new();

    loop {
        let inbound = match crate::http::race2(
            close_grace.notified(),
            read_frame(&mut reader, max_frame_bytes),
        )
        .await
        {
            crate::http::Either::Left(()) => {
                // 宽限期到期，主动结束读循环并上报关闭。
                let _ = in_tx
                    .send(WsInbound::Closed {
                        code: None,
                        reason: String::new(),
                    })
                    .await;
                break;
            }
            crate::http::Either::Right(res) => res,
        };

        match inbound {
            Ok(None) => {
                let event = if close_sent.load(std::sync::atomic::Ordering::Acquire) {
                    WsInbound::Closed {
                        code: None,
                        reason: String::new(),
                    }
                } else {
                    WsInbound::Closed {
                        code: Some(1006),
                        reason: "连接意外断开".to_owned(),
                    }
                };
                let _ = in_tx.send(event).await;
                break;
            }
            Ok(Some(frame)) => match frame.opcode {
                OPCODE_PING => {
                    if ctrl_tx.send(WsControl::Pong(frame.payload)).is_err() {
                        break;
                    }
                }
                OPCODE_PONG => {
                    if in_tx.send(WsInbound::Pong(frame.payload)).await.is_err() {
                        break;
                    }
                }
                OPCODE_CLOSE => {
                    let (code, reason) = match parse_close_payload(&frame.payload) {
                        Ok(parsed) => parsed,
                        Err(err) => {
                            let _ = in_tx.send(WsInbound::Error(err)).await;
                            break;
                        }
                    };
                    if !close_sent.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        let _ = ctrl_tx.send(WsControl::Close(code));
                    }
                    let _ = in_tx.send(WsInbound::Closed { code, reason }).await;
                    break;
                }
                OPCODE_TEXT | OPCODE_BINARY => {
                    if frag_opcode.is_some() {
                        let _ = in_tx
                            .send(WsInbound::Error(
                                "WebSocket 分片序列非法（未结束即收到新数据帧）".to_owned(),
                            ))
                            .await;
                        break;
                    }
                    if frame.fin {
                        let msg = if frame.opcode == OPCODE_TEXT {
                            match String::from_utf8(frame.payload) {
                                Ok(text) => WsInbound::Text(text),
                                Err(_) => {
                                    let _ = in_tx
                                        .send(WsInbound::Error(
                                            "WebSocket 文本帧不是合法 UTF-8".to_owned(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                        } else {
                            WsInbound::Binary(frame.payload)
                        };
                        if in_tx.send(msg).await.is_err() {
                            if !close_sent.swap(true, std::sync::atomic::Ordering::AcqRel) {
                                let _ = ctrl_tx.send(WsControl::Close(Some(1000)));
                            }
                            break;
                        }
                    } else {
                        frag_opcode = Some(frame.opcode);
                        frag_buf = frame.payload;
                    }
                }
                OPCODE_CONT => {
                    let Some(opcode) = frag_opcode else {
                        let _ = in_tx
                            .send(WsInbound::Error("WebSocket 收到孤立的续帧".to_owned()))
                            .await;
                        break;
                    };
                    if frag_buf.len().saturating_add(frame.payload.len()) > max_frame_bytes {
                        let _ = in_tx
                            .send(WsInbound::Error(format!(
                                "WebSocket 分片消息超过大小限制（{max_frame_bytes} 字节）"
                            )))
                            .await;
                        break;
                    }
                    frag_buf.extend_from_slice(&frame.payload);
                    if frame.fin {
                        frag_opcode = None;
                        let assembled = std::mem::take(&mut frag_buf);
                        let msg = if opcode == OPCODE_TEXT {
                            match String::from_utf8(assembled) {
                                Ok(text) => WsInbound::Text(text),
                                Err(_) => {
                                    let _ = in_tx
                                        .send(WsInbound::Error(
                                            "WebSocket 分片文本不是合法 UTF-8".to_owned(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                        } else {
                            WsInbound::Binary(assembled)
                        };
                        if in_tx.send(msg).await.is_err() {
                            if !close_sent.swap(true, std::sync::atomic::Ordering::AcqRel) {
                                let _ = ctrl_tx.send(WsControl::Close(Some(1000)));
                            }
                            break;
                        }
                    }
                }
                _ => {
                    let _ = in_tx
                        .send(WsInbound::Error(format!(
                            "未知 WebSocket 帧类型：{}",
                            frame.opcode
                        )))
                        .await;
                    break;
                }
            },
            Err(err) => {
                let _ = in_tx.send(WsInbound::Error(err)).await;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream as StdTcpStream};

    fn server_accept_handshake(stream: &mut StdTcpStream, accept_override: Option<&str>) -> String {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let head = loop {
            if let Some(pos) = find_header_end(&buf) {
                break String::from_utf8_lossy(&buf[..pos]).into_owned();
            }
            let n = stream.read(&mut tmp).expect("read handshake");
            assert!(n > 0, "unexpected eof during handshake");
            buf.extend_from_slice(&tmp[..n]);
        };
        let key = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim().to_owned())
            })
            .expect("missing Sec-WebSocket-Key");
        let accept = accept_override
            .map(str::to_owned)
            .unwrap_or_else(|| compute_accept_key(&key));
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).expect("write 101");
        stream.flush().expect("flush 101");
        head
    }

    fn encode_server_ws_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.push((if fin { 0x80 } else { 0x00 }) | (opcode & 0x0f));
        let len = payload.len();
        if len <= 125 {
            frame.push(len as u8);
        } else if len <= u16::MAX as usize {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    fn server_write_frame(stream: &mut StdTcpStream, fin: bool, opcode: u8, payload: &[u8]) {
        let frame = encode_server_ws_frame(fin, opcode, payload);
        stream.write_all(&frame).expect("write server frame");
        stream.flush().expect("flush server frame");
    }

    /// 仅用于故意发送超限帧的测试：客户端读取帧头发现 `payload_len > max_frame_bytes`
    /// 后会立即关闭 TCP 连接，模拟服务端仍在 `write_all` 时可能收到
    /// `BrokenPipe` / `ConnectionReset` / `ConnectionAborted`（避免跨平台时序抖动）。
    fn server_write_frame_allow_disconnect(
        stream: &mut StdTcpStream,
        fin: bool,
        opcode: u8,
        payload: &[u8],
    ) {
        let frame = encode_server_ws_frame(fin, opcode, payload);
        if let Err(err) = stream.write_all(&frame).and_then(|()| stream.flush()) {
            assert!(
                matches!(
                    err.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                ),
                "unexpected server write error for oversized frame: {err}"
            );
        }
    }

    fn server_read_client_frame(stream: &mut StdTcpStream) -> (bool, u8, bool, Vec<u8>) {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).expect("read client header");
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len_code = head[1] & 0x7f;
        let len = match len_code {
            0..=125 => len_code as usize,
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).expect("read len16");
                u16::from_be_bytes(ext) as usize
            }
            127 => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).expect("read len64");
                u64::from_be_bytes(ext) as usize
            }
            _ => unreachable!(),
        };
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).expect("read mask");
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut payload).expect("read payload");
        }
        if masked {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
        }
        (fin, opcode, masked, payload)
    }

    fn bind_loopback() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        (listener, port)
    }

    #[test]
    fn handshake_validates_sec_websocket_accept_and_rejects_mismatch() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            server_accept_handshake(&mut stream, Some("bad-accept-value"));
        });
        let err =
            match WsClient::connect(WsConnectOptions::new(format!("ws://127.0.0.1:{port}/ws"))) {
                Ok(_) => panic!("expected handshake mismatch error"),
                Err(err) => err,
            };
        assert!(err.contains("Sec-WebSocket-Accept"));
        server.join().expect("server");
    }

    #[test]
    fn masked_text_roundtrip_verifies_client_mask_bit() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let head = server_accept_handshake(&mut stream, None);
            assert!(head.contains("Authorization: Bearer test-token"));
            let (fin, opcode, masked, payload) = server_read_client_frame(&mut stream);
            assert!(fin);
            assert_eq!(opcode, OPCODE_TEXT);
            assert!(masked, "client frame MUST be masked per RFC 6455");
            assert_eq!(String::from_utf8(payload).unwrap(), "hello-ws");
            server_write_frame(&mut stream, true, OPCODE_TEXT, b"echo:hello-ws");
            let (_, close_op, close_masked, _) = server_read_client_frame(&mut stream);
            assert_eq!(close_op, OPCODE_CLOSE);
            assert!(close_masked);
            server_write_frame(&mut stream, true, OPCODE_CLOSE, &1000u16.to_be_bytes());
        });

        let mut opts = WsConnectOptions::new(format!("ws://127.0.0.1:{port}/chat"));
        opts.headers
            .push(("Authorization".to_owned(), "Bearer test-token".to_owned()));
        let (sender, rx) = WsClient::connect(opts).expect("connect");
        sender.send_text("hello-ws").expect("send text");
        let msg = rx.recv_blocking().expect("recv");
        assert_eq!(msg, WsInbound::Text("echo:hello-ws".to_owned()));
        sender.close();
        assert_eq!(
            rx.recv_blocking().expect("close"),
            WsInbound::Closed {
                code: Some(1000),
                reason: String::new()
            }
        );
        server.join().expect("server");
    }

    #[test]
    fn reassembles_fragmented_server_text_message() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            server_accept_handshake(&mut stream, None);
            server_write_frame(&mut stream, false, OPCODE_TEXT, b"part-one ");
            server_write_frame(&mut stream, false, OPCODE_CONT, b"part-two ");
            server_write_frame(&mut stream, true, OPCODE_CONT, b"part-three");
        });

        let (_sender, rx) =
            WsClient::connect(WsConnectOptions::new(format!("ws://127.0.0.1:{port}/frag")))
                .expect("connect");
        assert_eq!(
            rx.recv_blocking().expect("recv"),
            WsInbound::Text("part-one part-two part-three".to_owned())
        );
        server.join().expect("server");
    }

    #[test]
    fn auto_replies_pong_to_server_ping() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            server_accept_handshake(&mut stream, None);
            server_write_frame(&mut stream, true, OPCODE_PING, b"beat-42");
            let (fin, opcode, masked, payload) = server_read_client_frame(&mut stream);
            assert!(fin);
            assert_eq!(opcode, OPCODE_PONG);
            assert!(masked);
            assert_eq!(payload, b"beat-42");
            server_write_frame(&mut stream, true, OPCODE_TEXT, b"pong-verified");
        });

        let (_sender, rx) =
            WsClient::connect(WsConnectOptions::new(format!("ws://127.0.0.1:{port}/ping")))
                .expect("connect");
        assert_eq!(
            rx.recv_blocking().expect("recv"),
            WsInbound::Text("pong-verified".to_owned())
        );
        server.join().expect("server");
    }

    #[test]
    fn rejects_oversized_server_frame() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            server_accept_handshake(&mut stream, None);
            let big = vec![b'X'; 2048];
            // 客户端读完帧头即按上限断开连接，仅对该故意超限帧容忍写端断连错误。
            server_write_frame_allow_disconnect(&mut stream, true, OPCODE_TEXT, &big);
        });

        let mut opts = WsConnectOptions::new(format!("ws://127.0.0.1:{port}/big"));
        opts.max_frame_bytes = 1024;
        let (_sender, rx) = WsClient::connect(opts).expect("connect");
        match rx.recv_blocking().expect("recv") {
            WsInbound::Error(msg) => assert!(msg.contains("超过限制")),
            other => panic!("expected oversized error, got {other:?}"),
        }
        server.join().expect("server");
    }

    #[test]
    fn handles_clean_close_handshake() {
        let (listener, port) = bind_loopback();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            server_accept_handshake(&mut stream, None);
            let mut close_payload = 1001u16.to_be_bytes().to_vec();
            close_payload.extend_from_slice(b"going away");
            server_write_frame(&mut stream, true, OPCODE_CLOSE, &close_payload);
            let (_, opcode, masked, _) = server_read_client_frame(&mut stream);
            assert_eq!(opcode, OPCODE_CLOSE);
            assert!(masked);
        });

        let (_sender, rx) = WsClient::connect(WsConnectOptions::new(format!(
            "ws://127.0.0.1:{port}/close"
        )))
        .expect("connect");
        assert_eq!(
            rx.recv_blocking().expect("recv"),
            WsInbound::Closed {
                code: Some(1001),
                reason: "going away".to_owned()
            }
        );
        server.join().expect("server");
    }

    #[test]
    fn no_proxy_matching_handles_loopback_suffix_and_ipv6() {
        assert!(host_matches_no_proxy(
            "localhost",
            80,
            "localhost,127.0.0.1,::1"
        ));
        assert!(host_matches_no_proxy(
            "127.0.0.1",
            8080,
            "localhost,127.0.0.1,::1"
        ));
        assert!(host_matches_no_proxy(
            "[::1]",
            443,
            "localhost,127.0.0.1,::1"
        ));
        assert!(host_matches_no_proxy(
            "api.example.com",
            443,
            ".example.com"
        ));
        assert!(host_matches_no_proxy("example.com", 443, ".example.com"));
        assert!(host_matches_no_proxy(
            "internal.corp:8443".split(':').next().unwrap(),
            8443,
            "internal.corp:8443"
        ));
        assert!(!host_matches_no_proxy(
            "internal.corp",
            443,
            "internal.corp:8443"
        ));
        assert!(!host_matches_no_proxy(
            "public.other.org",
            443,
            "localhost,.example.com"
        ));
    }

    #[test]
    fn http_connect_proxy_tunnel_forwards_ws_upgrade() {
        let (proxy_listener, proxy_port) = bind_loopback();
        let (target_listener, target_port) = bind_loopback();

        let target = std::thread::spawn(move || {
            let (mut stream, _) = target_listener.accept().expect("target accept");
            server_accept_handshake(&mut stream, None);
            server_write_frame(&mut stream, true, OPCODE_TEXT, b"via-proxy");
        });

        let proxy = std::thread::spawn(move || {
            let (mut client, _) = proxy_listener.accept().expect("proxy accept");
            let mut buf = Vec::new();
            let mut tmp = [0u8; 512];
            loop {
                if let Some(pos) = find_header_end(&buf) {
                    let head = String::from_utf8_lossy(&buf[..pos]);
                    assert!(head.starts_with(&format!("CONNECT 127.0.0.1:{target_port} HTTP/1.1")));
                    break;
                }
                let n = client.read(&mut tmp).expect("proxy read");
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
            }
            let mut upstream =
                StdTcpStream::connect(("127.0.0.1", target_port)).expect("connect target");
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .expect("proxy 200");
            client.flush().expect("proxy flush");

            let mut c2 = client.try_clone().expect("clone c");
            let mut u2 = upstream.try_clone().expect("clone u");
            let t1 = std::thread::spawn(move || {
                let _ = std::io::copy(&mut client, &mut upstream);
            });
            let t2 = std::thread::spawn(move || {
                let _ = std::io::copy(&mut u2, &mut c2);
            });
            let _ = t1.join();
            let _ = t2.join();
        });

        let settings = NativeSettings {
            http_proxy_mode: Some("manual".to_owned()),
            http_proxy: Some(format!("http://127.0.0.1:{proxy_port}")),
            ..NativeSettings::default()
        };
        let (stream, leftover) = block_on_net(async move {
            let mut ws_stream = connect_via_http_proxy(
                &format!("http://127.0.0.1:{proxy_port}"),
                "127.0.0.1",
                target_port,
                &settings,
            )
            .await?;
            let key = generate_ws_key()?;
            let req = format!(
                "GET /tunnel HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            );
            ws_stream
                .write_all(req.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            ws_stream.flush().await.map_err(|e| e.to_string())?;
            let (head, leftover) = read_http_head(&mut ws_stream, MAX_HANDSHAKE_BYTES).await?;
            validate_handshake_response(&head, &key)?;
            Ok::<_, String>((ws_stream, leftover))
        })
        .expect("block_on")
        .expect("tunnel handshake");

        let (_tx, out_rx) = tokio_mpsc::unbounded_channel();
        let (in_tx, in_rx) = smol::channel::unbounded();
        spawn_on_net_runtime(run_ws_pump(
            stream,
            leftover,
            DEFAULT_MAX_FRAME_BYTES,
            out_rx,
            in_tx,
        ))
        .expect("spawn pump");
        assert_eq!(
            in_rx.recv_blocking().expect("recv"),
            WsInbound::Text("via-proxy".to_owned())
        );
        target.join().expect("target");
        drop(proxy);
    }
}
