//! 编译期静态内嵌 Vite 前端资产与 `wry` 自定义协议响应器（`nibi://` / `nibi-media://`）。
//!
//! - 构建时 `build.rs` 扫描 `../../packages/desktop/out/renderer` 并生成
//!   `$OUT_DIR/embedded_renderer_assets.rs`；
//! - Windows 入口为 `http://nibi.localhost/index.html`，Linux 入口为 `nibi://localhost/index.html`；
//! - 提供精确 MIME 类型、严格 CSP 响应头与本地媒体只读预览协议（`nibi-media`）。

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use wry::http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
};
use wry::http::{Request, Response, StatusCode};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/embedded_renderer_assets.rs"));
}

/// 标记当前二进制是否嵌入了完整的 Vite 前端产物（`packages/desktop/out/renderer/index.html`）。
pub const HAS_EMBEDDED_RENDERER_BUNDLE: bool = generated::HAS_EMBEDDED_RENDERER_BUNDLE;

/// 排序后的静态内嵌资产表：`(&str /* normalized path */, &str /* mime */, &[u8] /* bytes */)`。
pub static EMBEDDED_RENDERER_ASSETS: &[(&str, &str, &[u8])] = generated::EMBEDDED_RENDERER_ASSETS;

pub const NIBI_PROTOCOL_SCHEME: &str = "nibi";
pub const MEDIA_PROTOCOL_SCHEME: &str = "nibi-media";
pub const HTML_PREVIEW_PROTOCOL_SCHEME: &str = "nibi-html";
pub const PLUGIN_SANDBOX_PROTOCOL_SCHEME: &str = "nibi-plugin-sandbox";

/// 返回当前平台的 WebView 入口 URL。
pub fn app_entry_url() -> &'static str {
    if cfg!(target_os = "windows") {
        "http://nibi.localhost/index.html"
    } else {
        "nibi://localhost/index.html"
    }
}

/// 按当前平台构造主协议内的完整 URL（供主窗口与子窗口共用）。
pub fn app_url_for_path(path_and_query: &str) -> String {
    let trimmed = path_and_query.trim();
    let suffix = if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };
    if cfg!(target_os = "windows") {
        format!("http://nibi.localhost{suffix}")
    } else {
        format!("nibi://localhost{suffix}")
    }
}

/// 返回前端主文档使用的严格 CSP（放行本地自托管自定义协议、回环 WebSocket/HTTP 与内嵌字体/WASM）。
pub fn app_csp_header() -> &'static str {
    "default-src 'self' http://nibi.localhost nibi: data: blob:; \
     script-src 'self' http://nibi.localhost nibi: 'unsafe-inline' 'wasm-unsafe-eval' blob: http://127.0.0.1:*; \
     style-src 'self' http://nibi.localhost nibi: 'unsafe-inline' blob: http://127.0.0.1:*; \
     img-src 'self' http://nibi.localhost nibi: data: blob: http://127.0.0.1:* https: nibi-media: http://nibi-media.localhost; \
     font-src 'self' http://nibi.localhost nibi: data: blob:; \
     media-src 'self' http://nibi.localhost nibi: data: blob: http://127.0.0.1:* nibi-media: http://nibi-media.localhost; \
     worker-src 'self' http://nibi.localhost nibi: blob:; \
     frame-src 'self' http://nibi.localhost nibi: nibi-html: http://nibi-html.localhost nibi-plugin-sandbox: http://nibi-plugin-sandbox.localhost blob: data: http://127.0.0.1:* https:; \
     connect-src 'self' http://nibi.localhost nibi: ws://127.0.0.1:* http://127.0.0.1:* ws: wss: https: data: blob: nibi-media: http://nibi-media.localhost nibi-html: http://nibi-html.localhost nibi-plugin-sandbox: http://nibi-plugin-sandbox.localhost; \
     object-src 'none'; base-uri 'self'; form-action 'self'"
}

/// 按文件扩展名推断准确 MIME 类型。
pub fn mime_for_path(path: &str) -> &'static str {
    let stripped = path.strip_prefix(r"\\?\").unwrap_or(path);
    let clean = stripped.split(['?', '#']).next().unwrap_or(stripped);
    let ext = Path::new(clean)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        Some("pdf") => "application/pdf",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// 百分号解码 URI 片段；非法转义或含 NUL 时返回 `None`。
pub fn percent_decode_utf8(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            let val = (hi << 4) | lo;
            if val == 0 {
                return None;
            }
            out.push(val);
            i += 3;
        } else {
            if bytes[i] == 0 {
                return None;
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 规范化请求路径；拦截 `..` / 反斜杠穿越；空路径与 `/` 归一化为 `/index.html`。
pub fn normalize_asset_request_path(raw_path: &str) -> Option<String> {
    let without_query = raw_path.split(['?', '#']).next().unwrap_or("");
    let decoded = percent_decode_utf8(without_query)?;
    if decoded.contains('\\') {
        return None;
    }
    let mut segments = Vec::new();
    for segment in decoded.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return None;
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        Some("/index.html".to_owned())
    } else {
        Some(format!("/{}", segments.join("/")))
    }
}

/// 在静态内嵌表中查找资产（`O(log N)`）；对无扩展名 SPA 路由回落至 `/index.html`。
pub fn lookup_embedded_asset(raw_path: &str) -> Option<(&'static str, &'static [u8])> {
    let normalized = normalize_asset_request_path(raw_path)?;
    if let Ok(index) = EMBEDDED_RENDERER_ASSETS.binary_search_by_key(&normalized.as_str(), |e| e.0)
    {
        let (_, mime, bytes) = EMBEDDED_RENDERER_ASSETS[index];
        return Some((mime, bytes));
    }
    let has_extension = normalized
        .rsplit('/')
        .next()
        .is_some_and(|segment| segment.contains('.'));
    if !has_extension
        && let Ok(index) = EMBEDDED_RENDERER_ASSETS.binary_search_by_key(&"/index.html", |e| e.0)
    {
        let (_, mime, bytes) = EMBEDDED_RENDERER_ASSETS[index];
        return Some((mime, bytes));
    }
    None
}

/// 处理 `nibi://` 自定义协议请求，返回带 MIME 与 CSP 头的 `wry::http::Response`。
pub fn handle_nibi_protocol_request(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let method = request.method().as_str();
    if method != "GET" && method != "HEAD" {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Method Not Allowed".as_slice()))
            .expect("static 405 response");
    }

    let path = request.uri().path();
    let Some((mime, bytes)) = lookup_embedded_asset(path) else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Not Found".as_slice()))
            .expect("static 404 response");
    };

    let body = if method == "HEAD" {
        Cow::Borrowed(&[][..])
    } else {
        Cow::Borrowed(bytes)
    };
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    if mime.starts_with("text/html") {
        builder = builder
            .header(CONTENT_SECURITY_POLICY, app_csp_header())
            .header(CACHE_CONTROL, "no-store");
    } else {
        builder = builder.header(CACHE_CONTROL, "public, max-age=31536000, immutable");
    }
    builder.body(body).expect("embedded asset response")
}

/// 解析查询串里的 `path` 参数（供 `nibi-media://` 与 `/media` 共用）。
pub fn extract_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            let plus_decoded = v.replace('+', "%20");
            return percent_decode_utf8(&plus_decoded);
        }
    }
    None
}

/// 验证本地媒体预览路径并只读读取（限制 ≤ 64 MiB 且必须为本地常规文件）。
pub fn read_local_media_file(
    raw_path: &str,
) -> Result<(&'static str, Vec<u8>), (u16, &'static str)> {
    const MAX_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err((400, "missing path"));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err((403, "invalid media path"));
    }
    let canonical = std::fs::canonicalize(&path).map_err(|_| (404, "media file not found"))?;
    let meta = std::fs::metadata(&canonical).map_err(|_| (404, "media file not found"))?;
    if !meta.is_file() {
        return Err((403, "not a file"));
    }
    if meta.len() > MAX_MEDIA_BYTES {
        return Err((413, "media file too large"));
    }
    let mime = mime_for_path(&canonical.to_string_lossy());
    let allowed = mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || mime == "application/pdf";
    if !allowed {
        return Err((403, "unsupported media mime"));
    }
    let bytes = std::fs::read(&canonical).map_err(|_| (500, "failed to read media"))?;
    Ok((mime, bytes))
}

/// 处理 `nibi-media://local/preview?path=...` 自定义协议请求。
pub fn handle_media_protocol_request(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let query = request.uri().query().unwrap_or("");
    let Some(path) = extract_query_param(query, "path") else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"missing path".as_slice()))
            .expect("static 400");
    };
    match read_local_media_file(&path) {
        Ok((mime, bytes)) => Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, mime)
            .header(CACHE_CONTROL, "no-store")
            .header(ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(Cow::Owned(bytes))
            .expect("media response"),
        Err((status, msg)) => Response::builder()
            .status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST))
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(msg.as_bytes()))
            .expect("media error response"),
    }
}

/// 处理 `nibi-html://` 本地 HTML 签名预览自定义协议请求（HMAC 校验失败即 fail-closed）。
pub fn handle_html_preview_protocol_request(
    preview_key: &crate::browser_preview::LocalPreviewKey,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let preview = preview_key.respond(&request.uri().to_string(), request.method().as_str());
    let status = StatusCode::from_u16(preview.status).unwrap_or(StatusCode::FORBIDDEN);
    let mut builder = Response::builder().status(status);
    for (name, value) in preview.headers() {
        builder = builder.header(name, value);
    }
    builder.body(Cow::Owned(preview.body)).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Internal Server Error".as_slice()))
            .expect("static 500 response")
    })
}

/// 处理 `nibi-plugin-sandbox://` 插件沙盒文档自定义协议请求。
pub fn handle_plugin_sandbox_protocol_request(
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let method = request.method().as_str();
    if method != "GET" && method != "HEAD" {
        return Response::builder()
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Method Not Allowed".as_slice()))
            .expect("static 405 response");
    }
    let uri = request.uri().to_string();
    let Some((mime, csp, bytes)) = crate::rpc::plugins_ext::lookup_plugin_sandbox_document(&uri)
    else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Not Found".as_slice()))
            .expect("static 404 response");
    };
    let body = if method == "HEAD" {
        Cow::Borrowed(&[][..])
    } else {
        Cow::Owned(bytes)
    };
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff");
    if !csp.trim().is_empty() {
        builder = builder.header(CONTENT_SECURITY_POLICY, csp);
    }
    builder.body(body).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .header(CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"Internal Server Error".as_slice()))
            .expect("static 500 response")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_and_rejects_traversal() {
        assert_eq!(
            normalize_asset_request_path("/").as_deref(),
            Some("/index.html")
        );
        assert_eq!(
            normalize_asset_request_path("").as_deref(),
            Some("/index.html")
        );
        assert_eq!(
            normalize_asset_request_path("/assets/app.js?v=1").as_deref(),
            Some("/assets/app.js")
        );
        assert_eq!(
            normalize_asset_request_path("/material-icons/rust.svg").as_deref(),
            Some("/material-icons/rust.svg")
        );
        assert!(normalize_asset_request_path("/../etc/passwd").is_none());
        assert!(normalize_asset_request_path("/%2e%2e/secret").is_none());
        assert!(normalize_asset_request_path("/foo\\bar").is_none());
    }

    #[test]
    fn resolves_index_and_mime_types() {
        let (mime, bytes) = lookup_embedded_asset("/").expect("root index.html must exist");
        assert!(mime.starts_with("text/html"));
        assert!(!bytes.is_empty());

        assert_eq!(
            mime_for_path("/assets/index.mjs"),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(mime_for_path("/fonts/inter.woff2"), "font/woff2");
        assert_eq!(mime_for_path("/icons/file.svg"), "image/svg+xml");
        assert_eq!(mime_for_path("/wasm/shiki.wasm"), "application/wasm");
        assert_eq!(mime_for_path("/tmp/doc.pdf"), "application/pdf");
        assert_eq!(mime_for_path(r"\\?\C:\tmp\doc.pdf"), "application/pdf");
        assert!(app_csp_header().contains("ws://127.0.0.1:*"));
        assert!(app_csp_header().contains("http://nibi.localhost"));
        assert!(app_csp_header().contains("nibi:"));
        assert!(app_csp_header().contains("nibi-plugin-sandbox:"));
        assert!(app_csp_header().contains("http://nibi-plugin-sandbox.localhost"));
        assert!(app_csp_header().contains("nibi-html:"));
        assert!(app_csp_header().contains("http://nibi-html.localhost"));
    }

    #[test]
    fn html_preview_protocol_fails_closed_on_tampered_or_post_request() {
        let key = crate::browser_preview::LocalPreviewKey::from_key_bytes([7u8; 32]);
        let uri = format!("nibi-html://{}/root/index.html", "0".repeat(64));
        let tampered = Request::builder()
            .uri(&uri)
            .body(Vec::new())
            .expect("tampered req");
        let resp = handle_html_preview_protocol_request(&key, &tampered);
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        let post = Request::builder()
            .method("POST")
            .uri(&uri)
            .body(Vec::new())
            .expect("post req");
        let resp_405 = handle_html_preview_protocol_request(&key, &post);
        assert_eq!(resp_405.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[test]
    fn builds_protocol_response_for_index_and_404() {
        let req = Request::builder()
            .uri("http://nibi.localhost/index.html")
            .body(Vec::new())
            .expect("req");
        let resp = handle_nibi_protocol_request(&req);
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().contains_key(CONTENT_SECURITY_POLICY));

        let missing = Request::builder()
            .uri("http://nibi.localhost/assets/definitely-missing-file.js")
            .body(Vec::new())
            .expect("req");
        let resp_404 = handle_nibi_protocol_request(&missing);
        assert_eq!(resp_404.status(), StatusCode::NOT_FOUND);
    }
}
