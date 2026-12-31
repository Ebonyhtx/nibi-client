//! 轻量纯 Rust HTTP 传输（基于 `reqwest` + `rustls`）。
//!
//! 所有请求与流式下载都在进程内共享的轻量 Tokio 运行时线程（`nibi-net-rt`）上执行，
//! 不再依赖系统 `curl` 子进程；并完整保留 `network.rs` 的代理、`No Proxy` 与自定义 CA
//! 策略。上层服务继续依赖 [`HttpTransport`] trait，[`CurlTransport`] 作为兼容名称
//! 直接委托至 [`ReqwestTransport`]。

use std::fs::{self, File};
use std::future::Future;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy as RedirectPolicy;
use reqwest::{Certificate, Client, Method, NoProxy, Proxy};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

use crate::network;
use crate::settings::{self, NativeSettings};

const CONNECT_TIMEOUT_SECS: u64 = 15;
const MAX_REDIRECTS: usize = 10;
const STREAM_CHANNEL_CAPACITY: usize = 8;
const STREAM_CANCEL_POLL_MS: u64 = 50;

type RuntimeTask = Pin<Box<dyn Future<Output = ()> + Send>>;

static NET_RUNTIME_TX: OnceLock<Result<tokio_mpsc::UnboundedSender<RuntimeTask>, String>> =
    OnceLock::new();

/// 安装 `ring` 作为 `rustls` 默认加密提供方（重复调用安全且幂等）。
///
/// 原因：仓库锁文件仅锁定 `ring`，刻意不启用 `aws-lc-rs` 以避免引入新的 C/CMake 依赖。
#[allow(deprecated)]
pub(crate) fn ensure_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn net_runtime_sender() -> Result<&'static tokio_mpsc::UnboundedSender<RuntimeTask>, String> {
    NET_RUNTIME_TX
        .get_or_init(|| {
            ensure_rustls_provider();
            let (tx, mut rx) = tokio_mpsc::unbounded_channel::<RuntimeTask>();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
            let spawn_result = std::thread::Builder::new()
                .name("nibi-net-rt".to_owned())
                .spawn(move || {
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(error) => {
                            let _ = ready_tx.send(Err(format!("初始化网络运行时失败：{error}")));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    runtime.block_on(async move {
                        while let Some(task) = rx.recv().await {
                            tokio::spawn(task);
                        }
                    });
                });
            if let Err(error) = spawn_result {
                return Err(format!("启动网络运行时线程失败：{error}"));
            }
            ready_rx
                .recv()
                .map_err(|_| "网络运行时线程提前退出".to_owned())??;
            Ok(tx)
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// 在共享 `nibi-net-rt` 线程上派发后台异步任务（供 HTTP 与 WebSocket 复用）。
pub(crate) fn spawn_on_net_runtime<F>(future: F) -> Result<(), String>
where
    F: Future<Output = ()> + Send + 'static,
{
    let tx = net_runtime_sender()?;
    tx.send(Box::pin(future))
        .map_err(|_| "网络运行时已关闭".to_owned())
}

/// 在共享 `nibi-net-rt` 线程上同步执行一个异步任务并等待结果。
pub(crate) fn block_on_net<F, T>(future: F) -> Result<T, String>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (done_tx, done_rx) = mpsc::sync_channel::<T>(1);
    spawn_on_net_runtime(async move {
        let result = future.await;
        let _ = done_tx.send(result);
    })?;
    done_rx
        .recv()
        .map_err(|_| "网络请求任务意外终止".to_owned())
}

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
    /// 默认回退至 `execute` 以保持既有内存 mock 传输实现向后兼容；生产 [`ReqwestTransport`]
    /// / [`CurlTransport`] 会显式使用 `RedirectPolicy::none()`。
    fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute(request)
    }
}

/// 纯 Rust 生产传输（基于 `reqwest` + `rustls`）。
#[derive(Debug, Default, Clone, Copy)]
pub struct ReqwestTransport;

impl ReqwestTransport {
    fn execute_with_redirect(
        &self,
        request: &HttpRequest,
        follow_redirects: bool,
    ) -> Result<HttpResponse, String> {
        validate_http_url(&request.url)?;
        // 资源管理器网络捕获：只记录方法/脱敏 URL/时间，未开启捕获时为零成本。
        crate::resource_monitor::record_http_request(&request.method, &request.url);
        let settings = settings::load_settings();
        let request = request.clone();
        block_on_net(async move { execute_reqwest(&request, &settings, follow_redirects).await })?
    }
}

impl HttpTransport for ReqwestTransport {
    fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute_with_redirect(request, true)
    }

    fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        self.execute_with_redirect(request, false)
    }
}

/// 兼容既有调用方的传输别名：内部直接委托至纯 Rust [`ReqwestTransport`]。
#[derive(Debug, Default, Clone, Copy)]
pub struct CurlTransport;

impl HttpTransport for CurlTransport {
    fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        ReqwestTransport.execute(request)
    }

    fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
        ReqwestTransport.execute_no_redirect(request)
    }
}

/// 流式下载错误分类，供更新器与预装工具安装器映射到各自领域错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamDownloadError {
    Cancelled,
    TooLarge { max_bytes: u64 },
    DiskSpace(String),
    Interrupted(String),
    HttpStatus(u16),
    Network(String),
}

impl std::fmt::Display for StreamDownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("下载已取消"),
            Self::TooLarge { max_bytes } => {
                write!(f, "下载内容超过大小上限（{max_bytes} 字节）")
            }
            Self::DiskSpace(msg) | Self::Interrupted(msg) | Self::Network(msg) => f.write_str(msg),
            Self::HttpStatus(code) => write!(f, "HTTP 状态码异常：{code}"),
        }
    }
}

enum StreamEvent {
    Chunk(Vec<u8>),
    Done,
    Error(StreamDownloadError),
}

/// 以流式方式将 `http`/`https` 资源下载至 `dest`，支持大小上限、超时、取消标志与进度回调。
///
/// 取消或任意错误发生时会立即关闭并删除未完成的目标文件，且不会泄露完整 URL 或凭据参数。
pub fn download_to_path_streaming(
    url: &str,
    dest: &Path,
    max_bytes: Option<u64>,
    timeout_secs: u64,
    cancel: Option<&AtomicBool>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, StreamDownloadError> {
    download_to_path_streaming_with_options(
        url,
        dest,
        max_bytes,
        timeout_secs,
        true,
        &[],
        cancel,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn download_to_path_streaming_with_options(
    url: &str,
    dest: &Path,
    max_bytes: Option<u64>,
    timeout_secs: u64,
    follow_redirects: bool,
    extra_headers: &[(String, String)],
    cancel: Option<&AtomicBool>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, StreamDownloadError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        let _ = fs::remove_file(dest);
        return Err(StreamDownloadError::Cancelled);
    }
    if let Err(msg) = validate_http_url(url) {
        return Err(StreamDownloadError::Network(msg));
    }
    crate::resource_monitor::record_http_request("GET", url);

    let settings = settings::load_settings();
    let url_owned = url.to_owned();
    let headers_owned = extra_headers.to_vec();
    let (event_tx, event_rx) = mpsc::sync_channel::<StreamEvent>(STREAM_CHANNEL_CAPACITY);
    let (abort_tx, abort_rx) = oneshot::channel::<()>();

    let spawn_result = spawn_on_net_runtime(async move {
        run_streaming_download(
            url_owned,
            headers_owned,
            settings,
            max_bytes,
            timeout_secs,
            follow_redirects,
            event_tx,
            abort_rx,
        )
        .await;
    });
    if let Err(error) = spawn_result {
        let _ = fs::remove_file(dest);
        return Err(StreamDownloadError::Network(error));
    }

    let mut file: Option<File> = None;
    let mut downloaded: u64 = 0;

    let result = loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            break Err(StreamDownloadError::Cancelled);
        }
        match event_rx.recv_timeout(Duration::from_millis(STREAM_CANCEL_POLL_MS)) {
            Ok(StreamEvent::Chunk(chunk)) => {
                if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    break Err(StreamDownloadError::Cancelled);
                }
                let next_total = downloaded.saturating_add(chunk.len() as u64);
                if let Some(limit) = max_bytes
                    && next_total > limit
                {
                    break Err(StreamDownloadError::TooLarge { max_bytes: limit });
                }
                let handle = match file.as_mut() {
                    Some(existing) => existing,
                    None => match File::create(dest) {
                        Ok(created) => file.insert(created),
                        Err(error) => break Err(classify_io_error("创建下载文件失败", &error)),
                    },
                };
                if let Err(error) = handle.write_all(&chunk) {
                    break Err(classify_io_error("写入下载文件失败", &error));
                }
                downloaded = next_total;
                on_progress(downloaded);
            }
            Ok(StreamEvent::Done) => {
                let handle = match file.as_mut() {
                    Some(existing) => existing,
                    None => match File::create(dest) {
                        Ok(created) => file.insert(created),
                        Err(error) => break Err(classify_io_error("创建下载文件失败", &error)),
                    },
                };
                if let Err(error) = handle.flush() {
                    break Err(classify_io_error("刷新下载文件失败", &error));
                }
                break Ok(downloaded);
            }
            Ok(StreamEvent::Error(error)) => break Err(error),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err(StreamDownloadError::Interrupted(
                    "下载任务提前结束".to_owned(),
                ));
            }
        }
    };

    // 无论成功或失败都触发 abort_tx（已结束时发送被忽略）并显式关闭文件句柄。
    let _ = abort_tx.send(());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(dest);
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_streaming_download(
    url: String,
    extra_headers: Vec<(String, String)>,
    settings: NativeSettings,
    max_bytes: Option<u64>,
    timeout_secs: u64,
    follow_redirects: bool,
    event_tx: mpsc::SyncSender<StreamEvent>,
    mut abort_rx: oneshot::Receiver<()>,
) {
    let client = match build_reqwest_client(&settings, follow_redirects, timeout_secs) {
        Ok(client) => client,
        Err(error) => {
            let _ = send_stream_event(
                &event_tx,
                &mut abort_rx,
                StreamEvent::Error(StreamDownloadError::Network(error)),
            )
            .await;
            return;
        }
    };
    let mut headers = match build_header_map(&extra_headers, false) {
        Ok(map) => map,
        Err(error) => {
            let _ = send_stream_event(
                &event_tx,
                &mut abort_rx,
                StreamEvent::Error(StreamDownloadError::Network(error)),
            )
            .await;
            return;
        }
    };
    // 禁用透明解压，确保 Content-Length 与落盘字节数一致并防止压缩炸弹绕过上限。
    if !headers.contains_key(reqwest::header::ACCEPT_ENCODING) {
        headers.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
    }

    let send_fut = client.get(&url).headers(headers).send();
    let mut response = match race2(&mut abort_rx, send_fut).await {
        Either::Left(_) => {
            let _ = event_tx.try_send(StreamEvent::Error(StreamDownloadError::Cancelled));
            return;
        }
        Either::Right(Ok(resp)) => resp,
        Either::Right(Err(error)) => {
            let err = classify_reqwest_error(error, false);
            let _ = send_stream_event(&event_tx, &mut abort_rx, StreamEvent::Error(err)).await;
            return;
        }
    };

    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let _ = send_stream_event(
            &event_tx,
            &mut abort_rx,
            StreamEvent::Error(StreamDownloadError::HttpStatus(status)),
        )
        .await;
        return;
    }
    if let Some(limit) = max_bytes
        && let Some(content_length) = response.content_length()
        && content_length > limit
    {
        let _ = send_stream_event(
            &event_tx,
            &mut abort_rx,
            StreamEvent::Error(StreamDownloadError::TooLarge { max_bytes: limit }),
        )
        .await;
        return;
    }

    let mut received: u64 = 0;
    loop {
        let next = match race2(&mut abort_rx, response.chunk()).await {
            Either::Left(_) => {
                let _ = event_tx.try_send(StreamEvent::Error(StreamDownloadError::Cancelled));
                return;
            }
            Either::Right(chunk) => chunk,
        };
        match next {
            Ok(Some(bytes)) => {
                let next_total = received.saturating_add(bytes.len() as u64);
                if let Some(limit) = max_bytes
                    && next_total > limit
                {
                    let _ = send_stream_event(
                        &event_tx,
                        &mut abort_rx,
                        StreamEvent::Error(StreamDownloadError::TooLarge { max_bytes: limit }),
                    )
                    .await;
                    return;
                }
                received = next_total;
                if !send_stream_event(&event_tx, &mut abort_rx, StreamEvent::Chunk(bytes.to_vec()))
                    .await
                {
                    return;
                }
            }
            Ok(None) => {
                let _ = send_stream_event(&event_tx, &mut abort_rx, StreamEvent::Done).await;
                return;
            }
            Err(error) => {
                let err = classify_reqwest_error(error, received > 0);
                let _ = send_stream_event(&event_tx, &mut abort_rx, StreamEvent::Error(err)).await;
                return;
            }
        }
    }
}

/// 在单线程共享 `nibi-net-rt` 上非阻塞投递流式事件；通道满时异步让出调度并响应取消。
async fn send_stream_event(
    event_tx: &mpsc::SyncSender<StreamEvent>,
    abort_rx: &mut oneshot::Receiver<()>,
    mut event: StreamEvent,
) -> bool {
    loop {
        match event_tx.try_send(event) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
            Err(mpsc::TrySendError::Full(returned)) => {
                event = returned;
                if matches!(
                    race2(&mut *abort_rx, tokio::time::sleep(Duration::from_millis(5))).await,
                    Either::Left(_)
                ) {
                    return false;
                }
            }
        }
    }
}

pub(crate) enum Either<A, B> {
    Left(A),
    Right(B),
}

/// 零宏异步竞速辅助（避免为 `tokio::select!` 引入不在锁文件中的 `tokio-macros`）。
pub(crate) async fn race2<A, B, FA, FB>(left: FA, right: FB) -> Either<A, B>
where
    FA: Future<Output = A>,
    FB: Future<Output = B>,
{
    let mut left = std::pin::pin!(left);
    let mut right = std::pin::pin!(right);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(value) = left.as_mut().poll(cx) {
            return std::task::Poll::Ready(Either::Left(value));
        }
        if let std::task::Poll::Ready(value) = right.as_mut().poll(cx) {
            return std::task::Poll::Ready(Either::Right(value));
        }
        std::task::Poll::Pending
    })
    .await
}

fn classify_reqwest_error(error: reqwest::Error, received_any: bool) -> StreamDownloadError {
    let is_body_or_timeout = error.is_body() || error.is_timeout();
    let message = error.without_url().to_string();
    if received_any || is_body_or_timeout {
        StreamDownloadError::Interrupted(format!("网络传输中断：{message}"))
    } else {
        StreamDownloadError::Network(format!("HTTP 请求失败：{message}"))
    }
}

fn classify_io_error(prefix: &str, error: &std::io::Error) -> StreamDownloadError {
    let lower = error.to_string().to_lowercase();
    let is_disk_full = error.kind() == ErrorKind::StorageFull
        || matches!(error.raw_os_error(), Some(28) | Some(112))
        || lower.contains("no space left")
        || lower.contains("disk full")
        || lower.contains("not enough space");
    if is_disk_full {
        StreamDownloadError::DiskSpace(format!("{prefix}：{error}"))
    } else {
        StreamDownloadError::Network(format!("{prefix}：{error}"))
    }
}

fn validate_http_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw).map_err(|_| "仅允许 http/https 请求地址".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅允许 http/https 请求地址".to_owned());
    }
    Ok(parsed)
}

fn redirect_policy(follow_redirects: bool) -> RedirectPolicy {
    if !follow_redirects {
        return RedirectPolicy::none();
    }
    RedirectPolicy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error(format!("重定向次数超过限制（{MAX_REDIRECTS}）"));
        }
        if !matches!(attempt.url().scheme(), "http" | "https") {
            return attempt.error("禁止重定向至非 http/https 地址");
        }
        attempt.follow()
    })
}

fn env_var_non_empty(keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| std::env::var(key).ok())
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

fn apply_proxy_settings(
    mut builder: reqwest::ClientBuilder,
    settings: &NativeSettings,
) -> Result<reqwest::ClientBuilder, String> {
    let mode = settings::resolve_http_proxy_mode(settings);
    if mode == "manual" {
        builder = builder.no_proxy();
        if let Some(proxy_url) = network::normalize_proxy_value(settings.http_proxy.as_deref()) {
            let no_proxy_str =
                network::merge_implicit_no_proxy(settings.http_proxy_no_proxy.as_deref());
            let no_proxy = NoProxy::from_string(&no_proxy_str);
            let proxy = Proxy::all(&proxy_url)
                .map_err(|error| format!("代理地址无效：{}", error.without_url()))?
                .no_proxy(no_proxy);
            builder = builder.proxy(proxy);
        }
    } else if let Some(raw_no_proxy) = settings
        .http_proxy_no_proxy
        .as_deref()
        .and_then(|value| network::normalize_no_proxy_value(Some(value)))
    {
        // system 模式下若用户显式配置了 No Proxy，不修改进程 env（避免并发竞态），
        // 而是读取环境代理变量并显式附加合并隐式回环规则后的 NoProxy。
        let merged = network::merge_implicit_no_proxy(Some(&raw_no_proxy));
        let no_proxy = NoProxy::from_string(&merged);
        builder = builder.no_proxy();
        if let Some(raw) = env_var_non_empty(&["http_proxy", "HTTP_PROXY"])
            && let Some(normalized) = network::normalize_proxy_value(Some(&raw))
        {
            let proxy = Proxy::http(&normalized)
                .map_err(|error| format!("系统 HTTP 代理配置无效：{}", error.without_url()))?
                .no_proxy(no_proxy.clone());
            builder = builder.proxy(proxy);
        }
        if let Some(raw) = env_var_non_empty(&["https_proxy", "HTTPS_PROXY"])
            && let Some(normalized) = network::normalize_proxy_value(Some(&raw))
        {
            let proxy = Proxy::https(&normalized)
                .map_err(|error| format!("系统 HTTPS 代理配置无效：{}", error.without_url()))?
                .no_proxy(no_proxy.clone());
            builder = builder.proxy(proxy);
        }
        if let Some(raw) = env_var_non_empty(&["all_proxy", "ALL_PROXY"])
            && let Some(normalized) = network::normalize_proxy_value(Some(&raw))
        {
            let proxy = Proxy::all(&normalized)
                .map_err(|error| format!("系统 ALL_PROXY 代理配置无效：{}", error.without_url()))?
                .no_proxy(no_proxy);
            builder = builder.proxy(proxy);
        }
    }
    Ok(builder)
}

fn build_reqwest_client(
    settings: &NativeSettings,
    follow_redirects: bool,
    timeout_secs: u64,
) -> Result<Client, String> {
    ensure_rustls_provider();
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(timeout_secs.max(1)))
        .redirect(redirect_policy(follow_redirects));

    builder = apply_proxy_settings(builder, settings)?;

    if let Some(ca_path) = settings
        .http_proxy_ca_cert_path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let pem_bytes =
            fs::read(ca_path).map_err(|error| format!("读取自定义 CA 证书失败：{error}"))?;
        let certs = Certificate::from_pem_bundle(&pem_bytes)
            .map_err(|error| format!("解析自定义 CA 证书失败：{error}"))?;
        if certs.is_empty() {
            return Err("自定义 CA 证书文件未包含有效证书".to_owned());
        }
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }

    builder
        .build()
        .map_err(|error| format!("构建 HTTP 客户端失败：{}", error.without_url()))
}

fn build_header_map(
    headers: &[(String, String)],
    skip_content_type: bool,
) -> Result<HeaderMap, String> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        if skip_content_type && name.eq_ignore_ascii_case("content-type") {
            continue;
        }
        let header_name = HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("HTTP 请求头名称非法：{name}"))?;
        let header_value =
            HeaderValue::from_str(value).map_err(|_| format!("HTTP 请求头值非法：{name}"))?;
        map.append(header_name, header_value);
    }
    Ok(map)
}

async fn execute_reqwest(
    request: &HttpRequest,
    settings: &NativeSettings,
    follow_redirects: bool,
) -> Result<HttpResponse, String> {
    let client = build_reqwest_client(settings, follow_redirects, request.timeout_secs)?;
    let method = Method::from_bytes(request.method.trim().as_bytes())
        .map_err(|_| format!("HTTP 方法非法：{}", request.method))?;

    let is_multipart = !request.multipart.is_empty();
    let mut headers = build_header_map(&request.headers, is_multipart)?;
    let mut req_builder = client.request(method, &request.url);

    if is_multipart {
        let (boundary, body) = build_multipart_body(&request.multipart)?;
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let value = HeaderValue::from_str(&content_type)
            .map_err(|_| "生成 multipart Content-Type 失败".to_owned())?;
        headers.insert(reqwest::header::CONTENT_TYPE, value);
        req_builder = req_builder.body(body);
    } else if let Some(body) = &request.body {
        req_builder = req_builder.body(body.clone());
    }

    let response = req_builder
        .headers(headers)
        .send()
        .await
        .map_err(|error| format!("HTTP 请求失败：{}", error.without_url()))?;

    let status = response.status().as_u16();
    // 原因：reqwest 0.12 遇到非 http/https 的 Location 会直接停止跟随并原样返回 3xx，
    // 不会进入 Policy::custom 回调。修复：显式 fail-closed 拒绝非 http/https 重定向目标。
    if follow_redirects
        && (300..400).contains(&status)
        && let Some(location) = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
        && let Ok(base) = url::Url::parse(&request.url)
        && let Ok(target) = base.join(location.trim())
        && !matches!(target.scheme(), "http" | "https")
    {
        return Err("禁止重定向至非 http/https 地址".to_owned());
    }
    let resp_headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("读取 HTTP 响应体失败：{}", error.without_url()))?
        .to_vec();

    Ok(HttpResponse {
        status,
        headers: resp_headers,
        body,
    })
}

fn generate_multipart_boundary() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "生成 multipart 边界随机数失败".to_owned())?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(format!("----nibi-boundary-{hex}"))
}

fn sanitize_multipart_param(value: &str) -> String {
    value.replace(['\r', '\n', '"', ';'], "_")
}

fn sanitize_multipart_content_type(value: &str) -> String {
    value.replace(['\r', '\n', '"'], "_")
}

fn build_multipart_body(parts: &[MultipartPart]) -> Result<(String, Vec<u8>), String> {
    let boundary = generate_multipart_boundary()?;
    let mut body = Vec::new();
    for part in parts {
        body.extend_from_slice(b"--");
        body.extend_from_slice(boundary.as_bytes());
        body.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        body.extend_from_slice(sanitize_multipart_param(&part.name).as_bytes());
        body.extend_from_slice(b"\"");
        if let Some(filename) = &part.filename {
            body.extend_from_slice(b"; filename=\"");
            body.extend_from_slice(sanitize_multipart_param(filename).as_bytes());
            body.extend_from_slice(b"\"");
        }
        body.extend_from_slice(b"\r\n");
        if let Some(content_type) = &part.content_type {
            body.extend_from_slice(b"Content-Type: ");
            body.extend_from_slice(sanitize_multipart_content_type(content_type).as_bytes());
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(&part.data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--");
    body.extend_from_slice(boundary.as_bytes());
    body.extend_from_slice(b"--\r\n");
    Ok((boundary, body))
}

#[cfg(test)]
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
    use std::io::{BufRead, BufReader, Read};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;

    static TEST_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dest_path(label: &str) -> std::path::PathBuf {
        let seq = TEST_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "nibi-http-test-{label}-{}-{seq}.bin",
            std::process::id()
        ))
    }

    fn read_http_request(stream: &mut TcpStream) -> (String, Vec<(String, String)>, Vec<u8>) {
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .expect("read request line");
        let mut headers = Vec::new();
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("read header line");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, value)) = trimmed.split_once(':') {
                let name = name.trim().to_owned();
                let value = value.trim().to_owned();
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.parse().unwrap_or(0);
                }
                headers.push((name, value));
            }
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).expect("read request body");
        }
        (request_line.trim_end().to_owned(), headers, body)
    }

    fn spawn_server<F>(handler: F) -> (String, std::thread::JoinHandle<()>)
    where
        F: FnOnce(TcpStream) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            handler(stream);
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn spawn_multi_server<F>(count: usize, handler: F) -> (String, std::thread::JoinHandle<()>)
    where
        F: Fn(TcpStream, usize) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            for idx in 0..count {
                let (stream, _) = listener.accept().expect("accept");
                handler(stream, idx);
            }
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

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
    fn request_helpers_reject_non_http_urls() {
        let request = HttpRequest::get("file:///tmp/x");
        let error = CurlTransport.execute(&request).unwrap_err();
        assert!(error.contains("http/https"));
        let dest = temp_dest_path("non-http");
        let err = download_to_path_streaming("file:///tmp/x", &dest, None, 5, None, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, StreamDownloadError::Network(_)));
    }

    #[test]
    fn build_multipart_body_sanitizes_headers_and_encodes_parts() {
        let parts = vec![
            MultipartPart {
                name: "field\"a\r\n;b".to_owned(),
                filename: None,
                content_type: None,
                data: b"value-one".to_vec(),
            },
            MultipartPart {
                name: "file".to_owned(),
                filename: Some("report\"1\r\n.txt".to_owned()),
                content_type: Some("text/plain\r\n\"x".to_owned()),
                data: b"hello-bytes".to_vec(),
            },
        ];
        let (boundary, body) = build_multipart_body(&parts).expect("multipart body");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains(&format!("--{boundary}\r\n")));
        assert!(text.contains(&format!("--{boundary}--\r\n")));
        assert!(text.contains("name=\"field_a___b\""));
        assert!(text.contains("filename=\"report_1__.txt\""));
        assert!(text.contains("Content-Type: text/plain___x\r\n"));
        assert!(text.contains("value-one\r\n"));
        assert!(text.contains("hello-bytes\r\n"));
    }

    #[test]
    fn execute_supports_get_post_json_and_multipart() {
        let (base, handle) = spawn_multi_server(3, |mut stream, idx| {
            let (line, headers, body) = read_http_request(&mut stream);
            match idx {
                0 => {
                    assert!(line.starts_with("GET /ping "));
                    let auth = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("x-test"))
                        .map(|(_, v)| v.as_str());
                    assert_eq!(auth, Some("ok"));
                    let resp =
                        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong";
                    let _ = stream.write_all(resp.as_bytes());
                }
                1 => {
                    assert!(line.starts_with("POST /json "));
                    let parsed: serde_json::Value = serde_json::from_slice(&body).expect("json");
                    assert_eq!(parsed["hello"], "world");
                    let out = br#"{"saved":true}"#;
                    let resp = format!(
                        "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        out.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(out);
                }
                _ => {
                    assert!(line.starts_with("POST /upload "));
                    let ct = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("");
                    assert!(ct.starts_with("multipart/form-data; boundary="));
                    let body_text = String::from_utf8_lossy(&body);
                    assert!(body_text.contains("name=\"note\""));
                    assert!(body_text.contains("filename=\"a.txt\""));
                    assert!(body_text.contains("payload-123"));
                    let resp =
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let get_resp = CurlTransport
            .execute(&HttpRequest::get(format!("{base}/ping")).header("X-Test", "ok"))
            .expect("get");
        assert_eq!(get_resp.status, 200);
        assert_eq!(get_resp.body, b"pong");

        let post_resp = ReqwestTransport
            .execute(&HttpRequest::post_json(
                format!("{base}/json"),
                &serde_json::json!({ "hello": "world" }),
            ))
            .expect("post json");
        assert_eq!(post_resp.status, 201);
        assert_eq!(post_resp.json().expect("resp json")["saved"], true);

        let mut mp = HttpRequest {
            method: "POST".to_owned(),
            url: format!("{base}/upload"),
            headers: vec![("Content-Type".to_owned(), "text/plain".to_owned())],
            body: None,
            multipart: vec![
                MultipartPart {
                    name: "note".to_owned(),
                    filename: None,
                    content_type: None,
                    data: b"hi".to_vec(),
                },
                MultipartPart {
                    name: "file".to_owned(),
                    filename: Some("a.txt".to_owned()),
                    content_type: Some("text/plain".to_owned()),
                    data: b"payload-123".to_vec(),
                },
            ],
            timeout_secs: 15,
        };
        mp.headers.push(("X-Mode".to_owned(), "mp".to_owned()));
        let mp_resp = ReqwestTransport.execute(&mp).expect("multipart");
        assert_eq!(mp_resp.status, 200);
        assert_eq!(mp_resp.body, b"ok");
        handle.join().expect("server join");
    }

    #[test]
    fn execute_follows_redirect_while_no_redirect_stops() {
        let (base, handle) = spawn_multi_server(3, |mut stream, idx| {
            let (line, _, _) = read_http_request(&mut stream);
            if idx == 0 {
                assert!(line.starts_with("GET /start "));
                let resp = "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            } else if idx == 1 {
                assert!(line.starts_with("GET /final "));
                let resp =
                    "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\narrived";
                let _ = stream.write_all(resp.as_bytes());
            } else {
                assert!(line.starts_with("GET /start "));
                let resp = "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let followed = CurlTransport
            .execute(&HttpRequest::get(format!("{base}/start")))
            .expect("follow redirect");
        assert_eq!(followed.status, 200);
        assert_eq!(followed.body, b"arrived");

        let stopped = CurlTransport
            .execute_no_redirect(&HttpRequest::get(format!("{base}/start")))
            .expect("no redirect");
        assert_eq!(stopped.status, 302);
        assert_eq!(stopped.header("location"), Some("/final"));
        handle.join().expect("server join");
    }

    #[test]
    fn redirect_policy_rejects_non_http_scheme() {
        let (base, handle) = spawn_server(|mut stream| {
            let _ = read_http_request(&mut stream);
            let resp = "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        });
        let err = CurlTransport
            .execute(&HttpRequest::get(format!("{base}/evil")))
            .unwrap_err();
        assert!(err.contains("HTTP") || err.contains("http"));
        handle.join().expect("server join");
    }

    #[test]
    fn streaming_download_reports_progress_and_writes_file() {
        let payload = vec![b'A'; 4096];
        let payload_server = payload.clone();
        let (base, handle) = spawn_server(move |mut stream| {
            let _ = read_http_request(&mut stream);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload_server.len()
            );
            let _ = stream.write_all(header.as_bytes());
            for chunk in payload_server.chunks(1024) {
                let _ = stream.write_all(chunk);
                let _ = stream.flush();
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let dest = temp_dest_path("stream-ok");
        let mut updates = Vec::new();
        let written = download_to_path_streaming(
            &format!("{base}/file.bin"),
            &dest,
            Some(16 * 1024),
            15,
            None,
            &mut |bytes| updates.push(bytes),
        )
        .expect("stream download");
        assert_eq!(written, payload.len() as u64);
        assert!(!updates.is_empty());
        assert_eq!(*updates.last().expect("progress"), payload.len() as u64);
        assert_eq!(fs::read(&dest).expect("read downloaded"), payload);
        let _ = fs::remove_file(&dest);
        handle.join().expect("server join");
    }

    #[test]
    fn streaming_download_aborts_on_max_bytes_and_deletes_partial() {
        let (base, handle) = spawn_server(|mut stream| {
            let _ = read_http_request(&mut stream);
            let resp =
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n400\r\n";
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&vec![b'B'; 1024]);
            let _ = stream.write_all(b"\r\n400\r\n");
            let _ = stream.write_all(&vec![b'C'; 1024]);
            let _ = stream.write_all(b"\r\n0\r\n\r\n");
        });
        let dest = temp_dest_path("stream-too-large");
        let err = download_to_path_streaming(
            &format!("{base}/big.bin"),
            &dest,
            Some(1500),
            15,
            None,
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(err, StreamDownloadError::TooLarge { max_bytes: 1500 });
        assert!(!dest.exists(), "partial file must be removed on TooLarge");
        handle.join().expect("server join");
    }

    #[test]
    fn streaming_download_aborts_on_cancel_and_deletes_partial() {
        let (started_tx, started_rx) = mpsc::sync_channel::<()>(1);
        let (base, handle) = spawn_server(move |mut stream| {
            let _ = read_http_request(&mut stream);
            let header = "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&vec![b'Z'; 512]);
            let _ = stream.flush();
            let _ = started_tx.send(());
            // 故意停滞流式响应，验证 cancel 标志会立即中断阻塞读并清理文件。
            std::thread::sleep(Duration::from_secs(5));
        });
        let dest = temp_dest_path("stream-cancel");
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let canceller = std::thread::spawn(move || {
            let _ = started_rx.recv();
            std::thread::sleep(Duration::from_millis(80));
            cancel_bg.store(true, Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        let err = download_to_path_streaming(
            &format!("{base}/stall.bin"),
            &dest,
            None,
            30,
            Some(cancel.as_ref()),
            &mut |_| {},
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(err, StreamDownloadError::Cancelled);
        assert!(
            elapsed < Duration::from_secs(2),
            "cancel took too long: {elapsed:?}"
        );
        assert!(!dest.exists(), "partial file must be removed on Cancelled");
        canceller.join().expect("canceller join");
        handle.join().expect("server join");
    }
}
