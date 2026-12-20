//! 本地 HTML 预览签名与读取（W2-08）：进程内随机 HMAC-SHA256 密钥、`nibi-html://` URL 生成、
//! 导航解析与自定义协议响应校验。原始 `file:` 不作为 WebView 可直接读取的页面，必须换成签名 URL。

use std::path::{Component, Path, PathBuf};

use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use url::Url;

use crate::browser_design::file_url_to_local_path;
use crate::browser_design::{
    BROWSER_LOCAL_PREVIEW_SCHEME, browser_local_preview_source_url, is_signed_preview_host,
    signed_preview_url,
};

pub const LOCAL_PREVIEW_UNAVAILABLE_REASON: &str = "local-preview-unavailable";

#[derive(Clone)]
pub struct LocalPreviewKey {
    key: [u8; 32],
}

impl std::fmt::Debug for LocalPreviewKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LocalPreviewKey(<redacted>)")
    }
}

impl LocalPreviewKey {
    pub fn generate() -> Result<Self, String> {
        let mut key = [0u8; 32];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| "无法生成本地预览签名密钥".to_owned())?;
        Ok(Self { key })
    }

    /// 系统随机源不可用时的退化密钥（仍只在进程内使用、不落盘）。
    pub(crate) fn from_key_bytes(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn sign(&self, root_url: &str) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &self.key);
        let tag = hmac::sign(&key, root_url.as_bytes());
        tag.as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub fn verify(&self, root_url: &str, host: &str) -> bool {
        if !is_signed_preview_host(host) {
            return false;
        }
        let expected = self.sign(root_url);
        let expected = expected.as_bytes();
        let host = host.as_bytes();
        if expected.len() != host.len() {
            return false;
        }
        let mut difference = 0u8;
        for (left, right) in expected.iter().zip(host.iter()) {
            difference |= left ^ right;
        }
        difference == 0
    }

    /// 把本地 HTML 的 `file:` 输入解析为签名预览 URL；其他协议原样返回。
    pub fn resolve_navigation(&self, input: &str) -> Result<String, String> {
        let parsed = Url::parse(input).map_err(|_| "无效的 URL".to_owned())?;
        if parsed.scheme() != "file" {
            return Ok(input.to_owned());
        }
        let host = parsed.host_str().unwrap_or_default();
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return Err("Only local HTML can be previewed".to_owned());
        }
        let pathname = parsed.path();
        let extension = Path::new(pathname)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if extension != "html" && extension != "htm" {
            return Err("Only local HTML can be previewed".to_owned());
        }
        let path = file_url_to_local_path(&parsed)
            .ok_or_else(|| "Only local HTML can be previewed".to_owned())?;
        let root = path
            .parent()
            .ok_or_else(|| "HTML is outside the preview directory".to_owned())?
            .canonicalize()
            .map_err(|_| "HTML is outside the preview directory".to_owned())?;
        let file = path
            .canonicalize()
            .map_err(|_| "HTML is outside the preview directory".to_owned())?;
        if root.parent().is_none()
            || root
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'))
            || !is_contained(&root, &file)
            || !file.is_file()
        {
            return Err("HTML is outside the preview directory".to_owned());
        }
        let root_url = Url::from_directory_path(&root)
            .map_err(|_| "HTML is outside the preview directory".to_owned())?
            .to_string();
        if !Url::parse(&root_url)
            .ok()
            .is_some_and(|url| url.host_str().unwrap_or_default().is_empty())
        {
            return Err("Network files cannot be previewed".to_owned());
        }
        let basename = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "HTML is outside the preview directory".to_owned())?;
        let hmac = self.sign(&root_url);
        Ok(signed_preview_url(
            &root_url,
            basename,
            &hmac,
            parsed.query(),
            parsed.fragment(),
        ))
    }

    /// 处理 `nibi-html://` 请求；任何校验失败都 fail-closed（403/404/405）。
    pub fn respond(&self, request_url: &str, method: &str) -> PreviewResponse {
        if method != "GET" && method != "HEAD" {
            return PreviewResponse::status(
                405,
                "text/plain; charset=utf-8",
                b"Method Not Allowed".to_vec(),
            );
        }
        // wry 在 Windows 上把 nibi-html://<sig>/... 映射为 http://nibi-html.<sig>/...。
        let mapped_request;
        let request_url = match Url::parse(request_url) {
            Ok(parsed)
                if matches!(parsed.scheme(), "http" | "https")
                    && parsed
                        .host_str()
                        .is_some_and(|host| host.starts_with("nibi-html.")) =>
            {
                let host = parsed
                    .host_str()
                    .unwrap_or_default()
                    .strip_prefix("nibi-html.")
                    .unwrap_or_default();
                let path = parsed.path();
                let mut canonical = format!("{BROWSER_LOCAL_PREVIEW_SCHEME}://{host}{path}");
                if let Some(query) = parsed.query() {
                    canonical.push('?');
                    canonical.push_str(query);
                }
                mapped_request = canonical;
                mapped_request.as_str()
            }
            _ => request_url,
        };
        let Ok(parsed) = Url::parse(request_url) else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        if parsed.scheme() != BROWSER_LOCAL_PREVIEW_SCHEME
            || parsed.port().is_some()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        }
        let Some(host) = parsed.host_str() else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        let raw_segments: Vec<&str> = parsed.path().trim_start_matches('/').split('/').collect();
        if raw_segments.len() < 2 || raw_segments[0].is_empty() {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        }
        let Some(root_url) = percent_decode(raw_segments[0]) else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        if !self.verify(&root_url, host) {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        }
        let Ok(root_parsed) = Url::parse(&root_url) else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        let Some(root_path) = file_url_to_local_path(&root_parsed) else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        let Ok(canonical_root) = root_path.canonicalize() else {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        };
        if !canonical_root.is_dir()
            || !std::path::absolute(&root_path)
                .ok()
                .is_some_and(|absolute| absolute.is_absolute())
        {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        }
        let mut relative = PathBuf::new();
        for segment in &raw_segments[1..] {
            let Some(decoded) = percent_decode(segment) else {
                return PreviewResponse::status(
                    403,
                    "text/plain; charset=utf-8",
                    b"Forbidden".to_vec(),
                );
            };
            if decoded.is_empty()
                || decoded.starts_with('.')
                || decoded.contains('\0')
                || decoded.contains('\\')
                || decoded.contains('/')
                || decoded.contains(':')
            {
                return PreviewResponse::status(
                    403,
                    "text/plain; charset=utf-8",
                    b"Forbidden".to_vec(),
                );
            }
            relative.push(decoded);
        }
        let candidate = canonical_root.join(&relative);
        let Ok(file) = candidate.canonicalize() else {
            return PreviewResponse::status(
                404,
                "text/plain; charset=utf-8",
                b"Not Found".to_vec(),
            );
        };
        if !is_contained(&canonical_root, &file) {
            return PreviewResponse::status(
                403,
                "text/plain; charset=utf-8",
                b"Forbidden".to_vec(),
            );
        }
        let metadata = match std::fs::metadata(&file) {
            Ok(metadata) => metadata,
            Err(_) => {
                return PreviewResponse::status(
                    404,
                    "text/plain; charset=utf-8",
                    b"Not Found".to_vec(),
                );
            }
        };
        if !metadata.is_file() {
            return PreviewResponse::status(
                404,
                "text/plain; charset=utf-8",
                b"Not Found".to_vec(),
            );
        }
        let content_type = content_type_for_path(&file);
        if method == "HEAD" {
            return PreviewResponse {
                status: 200,
                content_type,
                body: Vec::new(),
                content_length: metadata.len(),
            };
        }
        match std::fs::read(&file) {
            Ok(body) => PreviewResponse {
                status: 200,
                content_type,
                content_length: body.len() as u64,
                body,
            },
            Err(_) => {
                PreviewResponse::status(404, "text/plain; charset=utf-8", b"Not Found".to_vec())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PreviewResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub content_length: u64,
}

impl PreviewResponse {
    fn status(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: content_type.to_owned(),
            content_length: body.len() as u64,
            body,
        }
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        vec![
            ("Content-Type".to_owned(), self.content_type.clone()),
            ("Content-Length".to_owned(), self.content_length.to_string()),
            ("Cache-Control".to_owned(), "no-store".to_owned()),
            ("X-Content-Type-Options".to_owned(), "nosniff".to_owned()),
        ]
    }
}

pub fn is_local_preview_url(url: &str) -> bool {
    browser_local_preview_source_url(url).is_some()
}

fn is_contained(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if relative.as_os_str().is_empty() {
        return false;
    }
    relative.components().all(|component| match component {
        Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
        Component::ParentDir | Component::RootDir | Component::Prefix(_) | Component::CurDir => {
            false
        }
    })
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = (bytes[index + 1] as char).to_digit(16)?;
            let low = (bytes[index + 2] as char).to_digit(16)?;
            output.push((high * 16 + low) as u8);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

fn content_type_for_path(path: &Path) -> String {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let mime = match extension.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "ico" => "image/x-icon",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    };
    if mime.starts_with("text/") || mime == "application/json" || mime == "image/svg+xml" {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibi-preview-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn signs_file_navigation_and_serves_only_verified_paths() {
        let dir = temp_workspace("ok");
        let page = dir.join("index.html");
        std::fs::write(&page, "<h1>hi</h1>").expect("write");
        std::fs::create_dir_all(dir.join("assets")).expect("assets");
        let asset = dir.join("assets").join("style.css");
        std::fs::write(&asset, "body{}").expect("write asset");
        let key = LocalPreviewKey::generate().expect("key");
        let input = Url::from_file_path(&page).expect("file url").to_string() + "?v=1#top";
        let signed = key.resolve_navigation(&input).expect("signed");
        assert!(signed.starts_with("nibi-html://"));
        assert!(signed.ends_with("?v=1#top"));
        assert!(browser_local_preview_source_url(&signed).is_some());

        let root_url = Url::from_directory_path(&dir).expect("dir url").to_string();
        let response = key.respond(&signed, "GET");
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"<h1>hi</h1>");
        assert!(response.content_type.starts_with("text/html"));
        assert!(
            response
                .headers()
                .iter()
                .any(|(key, value)| key == "Cache-Control" && value == "no-store")
        );

        let asset_url = signed.replace("index.html", "assets/style.css");
        let asset_url = asset_url.split('?').next().unwrap().to_owned();
        let asset_response = key.respond(&asset_url, "GET");
        assert_eq!(asset_response.status, 200);
        assert_eq!(asset_response.body, b"body{}");

        let hmac = key.sign(&root_url);
        let tampered = signed.replacen(&hmac, &"0".repeat(64), 1);
        assert_eq!(key.respond(&tampered, "GET").status, 403);
        let dotdot = format!(
            "nibi-html://{hmac}/{}/%2E%2E/secret.txt",
            signed.split('/').nth(3).expect("encoded root").to_owned()
        );
        assert_eq!(key.respond(&dotdot, "GET").status, 403);
        assert_eq!(key.respond(&signed, "POST").status, 405);
        let missing = signed.replace("index.html", "missing.html");
        assert_eq!(key.respond(&missing, "GET").status, 404);
        let head = key.respond(&signed, "HEAD");
        assert_eq!(head.status, 200);
        assert!(head.body.is_empty());
        assert_eq!(head.content_length, 11);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unc_non_html_hidden_root_and_remote_urls() {
        let key = LocalPreviewKey::generate().expect("key");
        assert_eq!(
            key.resolve_navigation("https://example.com/")
                .expect("passthrough"),
            "https://example.com/"
        );
        assert!(
            key.resolve_navigation("file://server/share/a.html")
                .is_err()
        );
        assert!(key.resolve_navigation("file:///C:/work/a.txt").is_err());
        let dir = temp_workspace("hidden").join(".hidden");
        std::fs::create_dir_all(&dir).expect("hidden dir");
        let page = dir.join("a.html");
        std::fs::write(&page, "x").expect("write");
        let input = Url::from_file_path(&page).expect("url").to_string();
        assert!(key.resolve_navigation(&input).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
