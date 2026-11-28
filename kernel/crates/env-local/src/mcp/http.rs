//! streamable HTTP 与 SSE 传输（docs/specs/rust-cli/ext.md §3.2；MCP SDK `StreamableHTTPClientTransport`、
//! `SSEClientTransport`），请求经 `nibi-kernel-net` 的 [`Egress`]。
//!
//! - streamable HTTP：每条消息一个 POST；响应是 JSON 或 SSE 流（流在后台任务里读）；记下
//!   `mcp-session-id`；`notifications/initialized` 发出后开一个 GET SSE 流收服务器消息（405 时不开）；
//!   带会话 ID 的请求得到 404 时会话已过期，送出 `Closed{session_expired}`。
//! - SSE：GET 得到事件流，第一个 `endpoint` 事件给出 POST 地址；响应经事件流的 `message` 事件到达。
//!
//! 会话结束时应发 `DELETE`；net 还没有 DELETE，这里不发（ext.md §8）。
//!
//! 事件通道有界（审查 R1-18）：读响应流的任务在通道满时停读（背压到服务器）；`send` 自己收到的 JSON 响应与
//! 会话过期交给一个后台任务送出——`send` 可能正由事件的唯一读者调用（回答服务器的请求），在这里等通道就是
//! 自己等自己。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nibi_kernel_base::OwnedTask;
use nibi_kernel_base::secret::RedactedString;
use nibi_kernel_api::mcp::{McpError, McpTransportEvent};
use nibi_kernel_net::header::{ACCEPT, CONTENT_TYPE, EVENT_STREAM, JSON};
use nibi_kernel_net::sse::SseDecoder;
use nibi_kernel_net::{Egress, HeaderValue, HttpRequest, HttpResponse};
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Streamable HTTP 的会话头（MCP 规范；请求带上、响应里读，F55：以前写了两次）。
const SESSION_HEADER: &str = "mcp-session-id";
/// 错误响应体最多读这么多字节（只用于错误文本）。
const ERROR_BODY_LIMIT: usize = 64 * 1024;
/// JSON 响应体的上限。
const BODY_LIMIT: usize = 64 * 1024 * 1024;
/// 连续多少次网络层失败判死；任何 HTTP 响应清零（响应头与事件流体两层都要清零）。
/// HTTP / SSE 服务器停掉时不派发任何关闭事件，只能由这里判死。
const TERMINAL_NETWORK_FAILURES: u32 = 3;

type Events = super::EventSender;

/// 事件流体上的一次失败：传输层读取出错（网络）或 SSE 解码出错（协议，不计）。
#[derive(Debug)]
enum StreamError {
    Network(String),
    Decode(String),
}

impl StreamError {
    fn reason(&self) -> String {
        match self {
            Self::Network(error) | Self::Decode(error) => error.clone(),
        }
    }
}

/// 服务器只用正文表达「会话不存在」（400）时的识别。这是「不用错误文本做流程判断」规则的
/// 文档化例外：没有结构化字段可用，只匹配会话失效的三种已知写法。
fn session_expired_body(body: &str) -> bool {
    let body = body.to_ascii_lowercase();
    body.contains("server not initialized")
        || body.contains("no valid session id")
        || body.contains("mcp-session-id header is required")
}

/// 一条 HTTP 连接（streamable 或 SSE）。
pub(crate) struct HttpLink {
    egress: Arc<Egress>,
    headers: BTreeMap<String, String>,
    /// streamable：服务器 URL；SSE：`endpoint` 事件给出的 POST 地址。
    post_url: String,
    streamable: bool,
    session: Mutex<Option<String>>,
    events: Events,
    /// 后台读响应流的任务；连接释放时一起中止。
    readers: Mutex<Vec<OwnedTask<()>>>,
    closed: CancellationToken,
    /// 网络失败计数（连续失败判死，见 [`TERMINAL_NETWORK_FAILURES`]）。
    network: NetworkWatch,
}

/// 网络失败计数：请求失败或事件流体出错都计一次，任何 HTTP 响应清零。
/// 主动关闭产生的失败不计数（`closed` 之后读者已停，判死事件也送不出去）。
struct NetworkWatch {
    failures: Mutex<u32>,
    /// 判死只送一次关闭事件。
    dead: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(message: String) -> McpError {
    McpError::Connect { message }
}

/// 加上配置给的 header。
///
/// 缺陷修复 R2-13：值原来按普通值交给 net；配置里的 header 常是 Authorization 或 API key，现在一律是秘密值
/// （发送时标为敏感，任何 Debug 输出都看不到原值）。
fn with_headers(request: HttpRequest, headers: &BTreeMap<String, String>) -> HttpRequest {
    headers.iter().fold(request, |request, (name, value)| {
        request.header(
            name.as_str(),
            HeaderValue::Secret(RedactedString::new(value.as_str())),
        )
    })
}

fn messages(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        other => vec![other],
    }
}

/// 读一个 SSE 流，把 `message`（或没有名字的）事件交出去；`endpoint` 事件交给 `endpoint`。
/// 传输层读取出错归 `Network`，SSE 解码出错归 `Decode`。
async fn read_sse(
    mut response: HttpResponse,
    events: Events,
    mut endpoint: Option<oneshot::Sender<String>>,
) -> Result<(), StreamError> {
    let mut decoder = SseDecoder::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => return Ok(()),
            Err(error) => return Err(StreamError::Network(error.to_string())),
        };
        let found = decoder
            .push(&chunk)
            .map_err(|error| StreamError::Decode(error.to_string()))?;
        for event in found {
            match event.event.as_deref() {
                Some("endpoint") => {
                    if let Some(sender) = endpoint.take() {
                        let _ = sender.send(event.data);
                    }
                }
                None | Some("message") => match serde_json::from_str::<Value>(&event.data) {
                    Ok(value) => {
                        for message in messages(value) {
                            // 通道满时等（背压）；读者已经释放事件流时不再读这个流。
                            if events
                                .send(McpTransportEvent::Message { message })
                                .await
                                .is_err()
                            {
                                return Ok(());
                            }
                        }
                    }
                    Err(error) => tracing::debug!(%error, "ignored a non-JSON MCP SSE event"),
                },
                Some(other) => tracing::debug!(event = other, "ignored an MCP SSE event"),
            }
        }
    }
}

impl HttpLink {
    fn request(&self, request: HttpRequest) -> HttpRequest {
        let mut request = with_headers(request, &self.headers);
        if let Some(session) = lock(&self.session).clone() {
            request = request.header(SESSION_HEADER, session);
        }
        request
    }

    fn keep(&self, task: OwnedTask<()>) {
        let mut readers = lock(&self.readers);
        readers.retain(|reader| !reader.is_finished());
        readers.push(task);
    }

    /// 在后台按顺序送出这些事件（通道满时等，不卡住 `send` 的调用方）。
    fn deliver(&self, batch: Vec<McpTransportEvent>) {
        let events = self.events.clone();
        self.keep(nibi_kernel_base::owned(async move {
            for event in batch {
                if events.send(event).await.is_err() {
                    return;
                }
            }
        }));
    }

    /// 收服务器主动发来的消息（streamable 的 GET 流）。405 表示服务器不提供，静默跳过
    /// （只实现 POST 的有状态 server 对 GET 回 404/405）：打开失败不判死连接。
    async fn open_listener(self: &Arc<Self>) {
        let request = self.request(HttpRequest::get(&self.post_url).header(ACCEPT, EVENT_STREAM));
        match self.egress.send(request).await {
            Ok(response) if response.is_success() => {
                self.responded();
                let link = self.clone();
                let events = self.events.clone();
                self.keep(nibi_kernel_base::owned(async move {
                    if let Err(StreamError::Network(error)) = read_sse(response, events, None).await
                    {
                        tracing::debug!(error, "MCP listener stream ended");
                        link.network_failed(error);
                    }
                }));
            }
            Ok(response) => {
                // 404 / 405：服务器不提供推送流（只实现 POST 的有状态 server），不是失败。
                // 但它回了一个 HTTP 响应，说明服务器活着：与 POST 一样清零失败计数。
                self.responded();
                tracing::debug!(
                    status = response.status(),
                    "MCP server has no listener stream"
                );
            }
            Err(error) => {
                // 打开事件流时的网络层失败与 POST 同样计数（HTTP 响应本身已在上面清零）。
                if error.is_transient() {
                    self.network_failed(error.to_string());
                }
                tracing::debug!(%error, "MCP listener stream failed");
            }
        }
    }

    /// 任何 HTTP 响应清零（服务器回了话就是活着；状态码不管）。
    fn responded(&self) {
        *lock(&self.network.failures) = 0;
    }

    /// 网络层失败计一次；连续 [`TERMINAL_NETWORK_FAILURES`] 次判死：送出连接关闭事件，
    /// 恢复交给连接任务的重连（ext 的连接管理走既有失效/恢复流程）。
    fn network_failed(self: &Arc<Self>, error: String) {
        if self.closed.is_cancelled() {
            // 主动关闭产生的失败不计数，也不判死。
            return;
        }
        let exhausted = {
            let mut failures = lock(&self.network.failures);
            *failures += 1;
            let count = *failures;
            tracing::debug!(error, failures = count, "MCP HTTP transport network failure");
            count >= TERMINAL_NETWORK_FAILURES
        };
        if !exhausted || self.network.dead.swap(true, Ordering::SeqCst) {
            return;
        }
        tracing::warn!(
            server_url = %self.post_url,
            %error,
            "MCP HTTP transport declared the server unreachable after consecutive network failures"
        );
        self.deliver(vec![McpTransportEvent::Closed {
            reason: Some("MCP server unreachable after consecutive network failures".to_owned()),
            session_expired: false,
            exited: false,
        }]);
    }

    pub(crate) async fn send(self: &Arc<Self>, message: Value) -> Result<(), McpError> {
        if self.closed.is_cancelled() {
            return Err(McpError::Closed {
                message: "connection closed".to_owned(),
            });
        }
        let initialized =
            message.get("method").and_then(Value::as_str) == Some("notifications/initialized");
        let request = self.request(
            HttpRequest::post(&self.post_url, message.to_string())
                .header(CONTENT_TYPE, JSON)
                .header(ACCEPT, "application/json, text/event-stream"),
        );
        let response = match self.egress.send(request).await {
            Ok(response) => {
                self.responded();
                response
            }
            Err(error) => {
                // 临时性网络层失败（连接重置/拒绝/超时类）计一次；策略、请求本身与 TLS 错误
                // 重试也不会好，不计。
                if error.is_transient() {
                    self.network_failed(error.to_string());
                }
                return Err(failed(error.to_string()));
            }
        };
        let status = response.status();
        if let Some(session) = response.headers().get(SESSION_HEADER) {
            *lock(&self.session) = Some(session.to_owned());
        }
        if status == 404 && self.streamable && lock(&self.session).is_some() {
            self.deliver(vec![McpTransportEvent::Closed {
                reason: Some("MCP session expired".to_owned()),
                session_expired: true,
                exited: false,
            }]);
            return Err(McpError::Closed {
                message: "MCP session expired".to_owned(),
            });
        }
        if !response.is_success() {
            let body = response.text(ERROR_BODY_LIMIT).await.unwrap_or_default();
            // 只用正文表达「会话不存在」的服务器（400）：与 404 同一处理（见 session_expired_body）。
            if status == 400
                && self.streamable
                && lock(&self.session).is_some()
                && session_expired_body(&body)
            {
                self.deliver(vec![McpTransportEvent::Closed {
                    reason: Some("MCP session expired".to_owned()),
                    session_expired: true,
                    exited: false,
                }]);
                return Err(McpError::Closed {
                    message: "MCP session expired".to_owned(),
                });
            }
            return Err(failed(format!("HTTP {status}: {body}")));
        }
        if initialized && self.streamable {
            self.open_listener().await;
        }
        if !self.streamable || status == 202 {
            return Ok(());
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if content_type.starts_with(EVENT_STREAM) {
            let link = self.clone();
            let events = self.events.clone();
            self.keep(nibi_kernel_base::owned(async move {
                if let Err(StreamError::Network(error)) = read_sse(response, events, None).await {
                    tracing::debug!(error, "MCP response stream ended early");
                    link.network_failed(error);
                }
            }));
        } else if content_type.starts_with(JSON) {
            let body = response
                .text(BODY_LIMIT)
                .await
                .map_err(|error| failed(error.to_string()))?;
            let value: Value = serde_json::from_str(&body)
                .map_err(|error| failed(format!("invalid JSON from the MCP server: {error}")))?;
            self.deliver(
                messages(value)
                    .into_iter()
                    .map(|message| McpTransportEvent::Message { message })
                    .collect(),
            );
        }
        Ok(())
    }

    pub(crate) async fn close(&self) {
        self.closed.cancel();
        lock(&self.readers).clear();
    }
}

/// 连接任务：等关闭，送出 `Closed`。
async fn until_closed(closed: CancellationToken, events: Events) {
    closed.cancelled().await;
    let _ = events
        .send(McpTransportEvent::Closed {
            reason: None,
            session_expired: false,
            exited: false,
        })
        .await;
}

/// streamable HTTP：建连不发请求（第一条消息是 `initialize`）。
pub(crate) fn streamable(
    egress: Arc<Egress>,
    url: &str,
    headers: &BTreeMap<String, String>,
    events: Events,
) -> (Arc<HttpLink>, OwnedTask<()>) {
    let closed = CancellationToken::new();
    let link = Arc::new(HttpLink {
        egress,
        headers: headers.clone(),
        post_url: url.to_owned(),
        streamable: true,
        session: Mutex::default(),
        events: events.clone(),
        readers: Mutex::default(),
        closed: closed.clone(),
        network: NetworkWatch {
            failures: Mutex::default(),
            dead: AtomicBool::new(false),
        },
    });
    (link, nibi_kernel_base::owned(until_closed(closed, events)))
}

/// SSE：GET 事件流，等 `endpoint` 事件；连接任务读这个流直到结束。
pub(crate) async fn sse(
    egress: Arc<Egress>,
    url: &str,
    headers: &BTreeMap<String, String>,
    events: Events,
) -> Result<(Arc<HttpLink>, OwnedTask<()>), McpError> {
    let request = with_headers(HttpRequest::get(url), headers).header(ACCEPT, EVENT_STREAM);
    let response = egress
        .send(request)
        .await
        .map_err(|error| failed(error.to_string()))?;
    if !response.is_success() {
        let status = response.status();
        let body = response.text(ERROR_BODY_LIMIT).await.unwrap_or_default();
        return Err(failed(format!("HTTP {status}: {body}")));
    }
    let (endpoint, found) = oneshot::channel();
    let closed = CancellationToken::new();
    let stream_events = events.clone();
    let stop = closed.clone();
    let task = nibi_kernel_base::owned(async move {
        let reason = tokio::select! {
            read = read_sse(response, stream_events.clone(), Some(endpoint)) => {
                Some(match read {
                    Err(error) => error.reason(),
                    // 流正常结束也是断开（服务器不再推事件）。
                    Ok(()) => "MCP SSE stream ended".to_owned(),
                })
            }
            () = stop.cancelled() => None,
        };
        let _ = stream_events
            .send(McpTransportEvent::Closed {
                reason,
                session_expired: false,
                exited: false,
            })
            .await;
    });
    let endpoint = found
        .await
        .map_err(|_| failed("the SSE stream ended before the endpoint event".to_owned()))?;
    let base = url::Url::parse(url)
        .map_err(|error| failed(format!("invalid MCP endpoint {endpoint}: {error}")))?;
    let post_url = base
        .join(&endpoint)
        .map_err(|error| failed(format!("invalid MCP endpoint {endpoint}: {error}")))?;
    // 缺陷修复 R2-5：`endpoint` 原来可以指向别的 origin，配置的 header（常有 Authorization）会跟着 POST 过去。
    // 按 MCP SDK `SSEClientTransport`：origin 不同时连接失败（文字相同），事件流随连接任务一起结束。
    if post_url.origin() != base.origin() {
        return Err(failed(format!(
            "Endpoint origin does not match connection origin: {}",
            post_url.origin().ascii_serialization()
        )));
    }
    let link = Arc::new(HttpLink {
        egress,
        headers: headers.clone(),
        post_url: post_url.to_string(),
        streamable: false,
        session: Mutex::default(),
        events,
        readers: Mutex::default(),
        closed,
        network: NetworkWatch {
            failures: Mutex::default(),
            dead: AtomicBool::new(false),
        },
    });
    Ok((link, task))
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
