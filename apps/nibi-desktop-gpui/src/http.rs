//! 轻量 HTTP 传输（W2-06/W2-07 分享、项目同步与云端调用）。
//!
//! GPUI 壳当前不依赖进程内 HTTP/TLS crate；生产传输通过系统 `curl` 子进程执行，并复用
//! `network::apply_child_network_env` 的代理/No Proxy/自定义 CA 语义（令牌只走 stdin 配置，
//! 不出现在命令行参数或日志里）。上层服务依赖 `HttpTransport` trait，测试使用内存假实现。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartPart {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub multipart: Vec<MultipartPart>,
    pub timeout_secs: u64,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
            multipart: Vec::new(),
            timeout_secs: 60,
        }
    }

    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> Self {
        let bytes = serde_json::to_vec(body).unwrap_or_default();
        Self {
            method: "POST".to_owned(),
            url: url.into(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(bytes),
            multipart: Vec::new(),
            timeout_secs: 60,
        }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }

    pub fn timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Result<serde_json::Value, String> {
        serde_json::from_slice(&self.body)
            .map_err(|error| format!("HTTP 响应不是合法 JSON：{error}"))
    }
}

pub trait HttpTransport: Send + Sync {
    fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String>;

    /// 执行禁止自动跟随 3xx 重定向的请求（防 SSRF / https->http 降级与鉴权头泄漏）。
    ///
    /// 默认回退至 `execute` 以保持既有内存 mock 传输实现向后兼容；生产 [`CurlTransport`]
    /// 会显式移除 `--location`。
    fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute(request)
    }
}

/// 生产传输：调用系统 `curl`。
#[derive(Debug, Default, Clone, Copy)]
pub struct CurlTransport;

impl CurlTransport {
    fn execute_with_redirect(
        &self,
        request: &HttpRequest,
        follow_redirects: bool,
    ) -> Result<HttpResponse, String> {
        if !request.url.starts_with("http://") && !request.url.starts_with("https://") {
            return Err("仅允许 http/https 请求地址".to_owned());
        }
        // 资源管理器网络捕获：只记录方法/脱敏 URL/时间，未开启捕获时为零成本。
        crate::resource_monitor::record_http_request(&request.method, &request.url);
        let temp = temp_work_dir()?;
        let result = execute_curl(request, &temp, follow_redirects);
        let _ = fs::remove_dir_all(&temp);
        result
    }
}

impl HttpTransport for CurlTransport {
    fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute_with_redirect(request, true)
    }

    fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute_with_redirect(request, false)
    }
}

fn temp_work_dir() -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "nibi-gpui-http-{}-{stamp}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).map_err(|error| format!("创建 HTTP 临时目录失败：{error}"))?;
    Ok(dir)
}

fn build_curl_base_args(
    request: &HttpRequest,
    body_path: &Path,
    headers_path: &Path,
    follow_redirects: bool,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "--config".into(),
        "-".into(),
        "--silent".into(),
        "--show-error".into(),
    ];
    if follow_redirects {
        args.push("--location".into());
    }
    args.extend([
        "--max-time".into(),
        request.timeout_secs.max(1).to_string().into(),
        "--connect-timeout".into(),
        "15".into(),
        "--request".into(),
        request.method.clone().into(),
        "--url".into(),
        request.url.clone().into(),
        "--output".into(),
        body_path.as_os_str().to_os_string(),
        "--dump-header".into(),
        headers_path.as_os_str().to_os_string(),
        "--write-out".into(),
        "%{http_code}".into(),
    ]);
    args
}

fn execute_curl(
    request: &HttpRequest,
    temp: &Path,
    follow_redirects: bool,
) -> Result<HttpResponse, String> {
    let settings = crate::settings::load_settings();
    let body_path = temp.join("body.out");
    let headers_path = temp.join("headers.out");
    let mut command = Command::new("curl");
    crate::platform::hide_console(&mut command);
    crate::network::apply_child_network_env(&mut command);
    command.args(build_curl_base_args(
        request,
        &body_path,
        &headers_path,
        follow_redirects,
    ));
    if let Some(ca) = settings
        .http_proxy_ca_cert_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        command.arg("--cacert").arg(ca);
    }
    if !request.multipart.is_empty() {
        for (index, part) in request.multipart.iter().enumerate() {
            let file_path = temp.join(format!("part-{index}.bin"));
            fs::write(&file_path, &part.data)
                .map_err(|error| format!("写入 multipart 临时文件失败：{error}"))?;
            let mut spec = format!("{}=@{}", part.name, file_path.display());
            if let Some(filename) = &part.filename {
                let safe = filename.replace(['"', '\r', '\n', ';'], "_");
                spec.push_str(&format!(";filename={safe}"));
            }
            if let Some(content_type) = &part.content_type {
                let safe = content_type.replace(['"', '\r', '\n', ';'], "_");
                spec.push_str(&format!(";type={safe}"));
            }
            command.arg("--form").arg(spec);
        }
    } else if let Some(body) = &request.body {
        let input_path = temp.join("request-body.bin");
        fs::write(&input_path, body)
            .map_err(|error| format!("写入 HTTP 请求体临时文件失败：{error}"))?;
        command
            .arg("--data-binary")
            .arg(format!("@{}", input_path.display()));
    }
    let mut config = String::new();
    for (name, value) in &request.headers {
        config.push_str("header = \"");
        config.push_str(&escape_curl_config_line(name, value));
        config.push_str("\"\n");
    }
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 curl：{error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(config.as_bytes())
            .map_err(|error| format!("写入 curl 配置失败：{error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 curl 失败：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.trim();
        return Err(format!(
            "curl 请求失败（{}）：{}",
            output.status.code().unwrap_or(-1),
            if message.is_empty() {
                "无错误详情"
            } else {
                message
            }
        ));
    }
    let status: u16 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .map_err(|_| "curl 响应缺少 HTTP 状态码".to_owned())?;
    let headers = parse_header_file(&fs::read(&headers_path).unwrap_or_default());
    let body = fs::read(&body_path).unwrap_or_default();
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn escape_curl_config_line(name: &str, value: &str) -> String {
    let combined = format!("{name}: {value}");
    combined
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

pub(crate) fn parse_header_file(bytes: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(bytes);
    let mut headers = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line.starts_with("HTTP/") {
            headers.clear();
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_parser_keeps_last_response_block_and_lookup_is_case_insensitive() {
        let headers = parse_header_file(
            b"HTTP/1.1 100 Continue\r\nX-Ignored: one\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 12\r\nRetry-After-Ms: 500\r\n",
        );
        assert_eq!(headers.len(), 2);
        let response = HttpResponse {
            status: 200,
            headers,
            body: b"{}".to_vec(),
        };
        assert_eq!(response.header("content-length"), Some("12"));
        assert_eq!(response.header("RETRY-AFTER-MS"), Some("500"));
        assert_eq!(response.header("missing"), None);
    }

    #[test]
    fn curl_config_escapes_quotes_newlines_and_backslashes() {
        assert_eq!(
            escape_curl_config_line("Authorization", "Bearer a\"b\\c\nd"),
            "Authorization: Bearer a\\\"b\\\\c d"
        );
    }

    #[test]
    fn request_helpers_reject_non_http_urls_before_spawning() {
        let request = HttpRequest::get("file:///tmp/x");
        let error = CurlTransport.execute(&request).unwrap_err();
        assert!(error.contains("http/https"));
    }

    #[test]
    fn curl_args_include_or_omit_location_flag() {
        let request = HttpRequest::get("https://example.com/healthz");
        let body = Path::new("/tmp/body.out");
        let headers = Path::new("/tmp/headers.out");
        let with_redirect = build_curl_base_args(&request, body, headers, true);
        let without_redirect = build_curl_base_args(&request, body, headers, false);
        assert!(with_redirect.iter().any(|arg| arg == "--location"));
        assert!(!without_redirect.iter().any(|arg| arg == "--location"));
    }
}
