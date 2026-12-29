//! `nibi-rs serve` 路由表、鉴权门禁、V4 RPC 分发器 trait 与 `web-remote-replayable` 水位重放语义。
//!
//! 双链路明确区分：
//! - 桌面端固定为 `desktop-continuous`（本端点不伪装为桌面实时主链，`capabilities.desktopContinuous = false`）；
//! - `/api/v1/remote/ws2` 固定为 `web-remote-replayable`，基于 `logEpoch` + `lastSeq` 游标执行断线重放与缺口/代际重置提示。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_base::secret::RedactedString;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::serve::args::tokens_equal_constant_time;
use crate::serve::http_ws::{
    HttpRequest, HttpResponse, MAX_WS_FRAME_BYTES, WsOpcode, crc32_ieee, encode_ws_frame,
    is_strict_same_origin, is_ws_origin_allowed, read_ws_message, send_ws_text,
    validate_ws_upgrade, ws_handshake_response,
};
use crate::serve::web_assets;

pub(crate) const SERVER_PROTOCOL_VERSION: u32 = 1;
pub(crate) const DEFAULT_REPLAY_CAPACITY: usize = 512;
const AUTH_COOKIE_NAME: &str = "nibi_lite_token";
const AUTH_FAILURE_WINDOW_MS: u64 = 60_000;
const AUTH_FAILURE_MAX_ATTEMPTS: u32 = 20;
const AUTH_FAILURE_MAX_CLIENTS: usize = 1024;
pub(crate) const PROFILE_WEB_REMOTE_REPLAYABLE: &str = "web-remote-replayable";

/// 服务端配置（`auth_token` 以 [`RedactedString`] 持有，绝不进日志或 JSON 响应）。
#[derive(Debug, Clone)]
pub(crate) struct ServerConfig {
    pub version: String,
    pub min_compatible_version: String,
    pub workspace_path: PathBuf,
    pub host: String,
    pub port: u16,
    pub auth_token: Option<RedactedString>,
    pub serve_web: bool,
    pub daemon: bool,
    pub log_epoch: String,
}

/// RPC 分发错误（对应 JSON-RPC 2.0 `error` 与 HTTP 状态码）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RpcError {
    pub code: i32,
    pub message: String,
    pub http_status: u16,
}

impl RpcError {
    pub(crate) fn not_attached(method: &str) -> Self {
        Self {
            code: -32601,
            message: format!("kernel dispatcher not attached for method: {method}"),
            http_status: 501,
        }
    }
}

/// 最小 V4 RPC 分发器 trait：可注入进程内内核处理器或测试 stub，绝不伪造业务数据。
#[async_trait]
pub(crate) trait RpcDispatcher: Send + Sync {
    async fn dispatch(&self, method: &str, params: Value) -> Result<Value, RpcError>;
}

/// 默认未挂载内核时的 fail-closed 分发器。
pub(crate) struct UnavailableRpcDispatcher;

#[async_trait]
impl RpcDispatcher for UnavailableRpcDispatcher {
    async fn dispatch(&self, method: &str, _params: Value) -> Result<Value, RpcError> {
        Err(RpcError::not_attached(method))
    }
}

/// `web-remote-replayable` 缓冲中的单条事件。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReplayEvent {
    pub seq: u64,
    pub kind: String,
    pub payload: Value,
}

impl ReplayEvent {
    pub(crate) fn to_ws_json(&self, epoch: &str) -> Value {
        let payload_bytes = serde_json::to_vec(&self.payload).unwrap_or_default();
        json!({
            "type": "event",
            "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
            "logEpoch": epoch,
            "seq": self.seq,
            "kind": self.kind,
            "payload": self.payload,
            "crc32": crc32_ieee(&payload_bytes),
        })
    }
}

/// 重连重放批次：`reset = true` 表示 `logEpoch` 变化或游标已落后于保留窗口，客户端需重置本地快照。
#[derive(Debug, Clone)]
pub(crate) struct ReplayBatch {
    pub epoch: String,
    pub reset: bool,
    pub latest_seq: u64,
    pub events: Vec<ReplayEvent>,
}

struct ReplayInner {
    epoch: String,
    capacity: usize,
    next_seq: u64,
    events: VecDeque<ReplayEvent>,
}

/// 线程安全的 `web-remote-replayable` 事件重放缓冲与实时广播通道。
pub(crate) struct ReplayLog {
    inner: Mutex<ReplayInner>,
    tx: broadcast::Sender<ReplayEvent>,
}

impl ReplayLog {
    pub(crate) fn new(capacity: usize) -> Self {
        Self::with_epoch("ep_default".to_owned(), capacity)
    }

    pub(crate) fn with_epoch(epoch: String, capacity: usize) -> Self {
        let (tx, _rx) = broadcast::channel(256);
        Self {
            inner: Mutex::new(ReplayInner {
                epoch,
                capacity: capacity.max(1),
                next_seq: 1,
                events: VecDeque::new(),
            }),
            tx,
        }
    }

    pub(crate) fn set_epoch(&self, epoch: String) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.epoch = epoch;
        inner.next_seq = 1;
        inner.events.clear();
    }

    pub(crate) fn epoch_and_latest(&self) -> (String, u64) {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (inner.epoch.clone(), inner.next_seq.saturating_sub(1))
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "供进程内内核事件桥接发布 web-remote-replayable 事件"
        )
    )]
    pub(crate) fn publish(&self, kind: impl Into<String>, payload: Value) -> ReplayEvent {
        let event = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let seq = inner.next_seq;
            inner.next_seq = inner.next_seq.saturating_add(1);
            let event = ReplayEvent {
                seq,
                kind: kind.into(),
                payload,
            };
            if inner.events.len() >= inner.capacity {
                inner.events.pop_front();
            }
            inner.events.push_back(event.clone());
            event
        };
        let _ = self.tx.send(event.clone());
        event
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ReplayEvent> {
        self.tx.subscribe()
    }

    /// 按 `(client_epoch, last_seq)` 生成补齐或代际重置批次。
    pub(crate) fn replay_since(&self, client_epoch: Option<&str>, last_seq: u64) -> ReplayBatch {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let latest_seq = inner.next_seq.saturating_sub(1);
        let epoch_mismatch = client_epoch.is_some_and(|e| !e.is_empty() && e != inner.epoch);
        let oldest_retained = inner.events.front().map(|e| e.seq);
        let gap_exceeded = match oldest_retained {
            Some(oldest) => last_seq > 0 && last_seq.saturating_add(1) < oldest,
            None => false,
        };
        let reset = epoch_mismatch || gap_exceeded || last_seq > latest_seq;
        let events = if reset {
            inner.events.iter().cloned().collect()
        } else {
            inner
                .events
                .iter()
                .filter(|event| event.seq > last_seq)
                .cloned()
                .collect()
        };
        ReplayBatch {
            epoch: inner.epoch.clone(),
            reset,
            latest_seq,
            events,
        }
    }
}

struct AuthFailureEntry {
    count: u32,
    reset_at_ms: u64,
}

/// 服务运行时共享状态。
pub(crate) struct ServerState {
    pub config: ServerConfig,
    pub dispatcher: Arc<dyn RpcDispatcher>,
    pub replay: ReplayLog,
    pub clock: Arc<dyn Clock>,
    auth_failures: Mutex<HashMap<String, AuthFailureEntry>>,
}

impl ServerState {
    pub(crate) fn new(
        config: ServerConfig,
        dispatcher: Arc<dyn RpcDispatcher>,
        replay: ReplayLog,
        clock: Arc<dyn Clock>,
    ) -> Self {
        replay.set_epoch(config.log_epoch.clone());
        Self {
            config,
            dispatcher,
            replay,
            clock,
            auth_failures: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn auth_required(&self) -> bool {
        self.config.auth_token.is_some()
    }

    fn check_rate_limit(&self, client_key: &str) -> Option<u64> {
        let now = self.clock.now_ms();
        let failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = failures.get(client_key)?;
        if entry.reset_at_ms > now && entry.count >= AUTH_FAILURE_MAX_ATTEMPTS {
            Some(entry.reset_at_ms.saturating_sub(now).div_ceil(1000).max(1))
        } else {
            None
        }
    }

    fn record_auth_failure(&self, client_key: &str) {
        let now = self.clock.now_ms();
        let mut failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !failures.contains_key(client_key) && failures.len() >= AUTH_FAILURE_MAX_CLIENTS {
            // 先清理已过期窗口，仍满时淘汰最早过期的项。
            failures.retain(|_, entry| entry.reset_at_ms > now);
            if failures.len() >= AUTH_FAILURE_MAX_CLIENTS
                && let Some(earliest_key) = failures
                    .iter()
                    .min_by_key(|(_, entry)| entry.reset_at_ms)
                    .map(|(key, _)| key.clone())
            {
                failures.remove(&earliest_key);
            }
        }
        let entry = failures
            .entry(client_key.to_owned())
            .or_insert(AuthFailureEntry {
                count: 0,
                reset_at_ms: now + AUTH_FAILURE_WINDOW_MS,
            });
        if entry.reset_at_ms <= now {
            entry.count = 1;
            entry.reset_at_ms = now + AUTH_FAILURE_WINDOW_MS;
        } else {
            entry.count = entry.count.saturating_add(1);
        }
    }

    fn clear_auth_failure(&self, client_key: &str) {
        let mut failures = self
            .auth_failures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        failures.remove(client_key);
    }
}

/// Source Server 兼容 manifest（对齐 `packages/shared/src/source-server/compatibility.ts`）。
pub(crate) fn source_server_manifest(product_version: &str, min_compatible_version: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "productVersion": product_version,
        "minCompatibleVersion": min_compatible_version,
        "engine": "nibi-rs",
        "mode": "rust-native",
        "nodeRequired": false,
        "lifecycleControl": true,
        "wsProfiles": [PROFILE_WEB_REMOTE_REPLAYABLE],
    })
}

fn health_payload(state: &ServerState) -> Value {
    let (epoch, latest_seq) = state.replay.epoch_and_latest();
    json!({
        "ok": true,
        "status": "ok",
        "version": state.config.version,
        "mode": "rust-native",
        "engine": "nibi-rs",
        "nodeRequired": false,
        "logEpoch": epoch,
        "latestSeq": latest_seq,
    })
}

fn server_info_payload(state: &ServerState) -> Value {
    let (epoch, latest_seq) = state.replay.epoch_and_latest();
    let workspace = state.config.workspace_path.to_string_lossy().into_owned();
    let label = state
        .config
        .workspace_path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&workspace)
        .to_owned();
    json!({
        "serverId": format!("nibi-rs-{}-{}", state.config.host, state.config.port),
        "version": state.config.version,
        "protocolVersion": SERVER_PROTOCOL_VERSION,
        "mode": "rust-native",
        "engine": "nibi-rs",
        "nodeRequired": false,
        "daemon": state.config.daemon,
        "authRequired": state.auth_required(),
        "linkProfile": PROFILE_WEB_REMOTE_REPLAYABLE,
        "logEpoch": epoch,
        "latestSeq": latest_seq,
        "workspaces": [{
            "path": workspace,
            "label": label,
        }],
        "compatibility": {
            "schemaVersion": 1,
            "productVersion": state.config.version,
            "minCompatibleVersion": state.config.min_compatible_version,
        },
        "capabilities": {
            "desktopContinuous": false,
            "webRemoteReplayable": true,
            "websocketRpc": true,
            "httpRpc": true,
            "processResourceTelemetry": false,
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthSource {
    NoToken,
    Bearer,
    Query,
    Cookie,
}

enum AuthOutcome {
    Authorized {
        source: AuthSource,
        set_cookie: Option<String>,
    },
    Unauthorized,
    RateLimited {
        retry_after_secs: u64,
    },
}

fn check_auth(req: &HttpRequest, client_ip: &str, state: &ServerState) -> AuthOutcome {
    let Some(expected) = &state.config.auth_token else {
        return AuthOutcome::Authorized {
            source: AuthSource::NoToken,
            set_cookie: None,
        };
    };
    if let Some(retry_after_secs) = state.check_rate_limit(client_ip) {
        return AuthOutcome::RateLimited { retry_after_secs };
    }
    let expected_str = expected.expose();

    if let Some(auth_header) = req.header("authorization")
        && let Some(bearer) = auth_header.strip_prefix("Bearer ")
        && tokens_equal_constant_time(bearer.trim(), expected_str)
    {
        state.clear_auth_failure(client_ip);
        return AuthOutcome::Authorized {
            source: AuthSource::Bearer,
            set_cookie: None,
        };
    }

    if let Some(query_token) = req.query_param("token")
        && tokens_equal_constant_time(query_token, expected_str)
    {
        state.clear_auth_failure(client_ip);
        let cookie_val = encode_cookie_value(expected_str);
        let cookie = format!("{AUTH_COOKIE_NAME}={cookie_val}; Path=/; HttpOnly; SameSite=Lax");
        return AuthOutcome::Authorized {
            source: AuthSource::Query,
            set_cookie: Some(cookie),
        };
    }

    if let Some(cookie_header) = req.header("cookie")
        && let Some(raw_cookie) = find_cookie(cookie_header, AUTH_COOKIE_NAME)
        && (tokens_equal_constant_time(raw_cookie, expected_str)
            || decode_cookie_value(raw_cookie)
                .is_some_and(|decoded| tokens_equal_constant_time(&decoded, expected_str)))
    {
        state.clear_auth_failure(client_ip);
        return AuthOutcome::Authorized {
            source: AuthSource::Cookie,
            set_cookie: None,
        };
    }

    state.record_auth_failure(client_ip);
    AuthOutcome::Unauthorized
}

fn is_json_content_type(req: &HttpRequest) -> bool {
    req.header("content-type")
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

fn find_cookie<'a>(header: &'a str, target_name: &str) -> Option<&'a str> {
    for part in header.split(';') {
        if let Some((name, value)) = part.split_once('=')
            && name.trim() == target_name
        {
            return Some(value.trim());
        }
    }
    None
}

fn encode_cookie_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn decode_cookie_value(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            let hi = (bytes[idx + 1] as char).to_digit(16)?;
            let lo = (bytes[idx + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 分发普通 HTTP 请求。
pub(crate) async fn handle_http(
    req: HttpRequest,
    client_ip: &str,
    state: &ServerState,
) -> HttpResponse {
    if req.path == "/healthz" {
        if req.method != "GET" {
            return HttpResponse::json(405, &json!({ "error": "method not allowed" }));
        }
        return HttpResponse::json(200, &health_payload(state));
    }

    if req.path.starts_with("/api/") {
        let (auth_source, cookie) = match check_auth(&req, client_ip, state) {
            AuthOutcome::Authorized { source, set_cookie } => (source, set_cookie),
            AuthOutcome::Unauthorized => {
                return HttpResponse::json(401, &json!({ "error": "Unauthorized" }));
            }
            AuthOutcome::RateLimited { retry_after_secs } => {
                return HttpResponse::json(
                    429,
                    &json!({ "error": "Too many authentication attempts" }),
                )
                .with_header("Retry-After", retry_after_secs.to_string());
            }
        };

        let mut resp = match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/server-info") => HttpResponse::json(200, &server_info_payload(state)),
            ("GET", "/api/v1/source-server/manifest") => HttpResponse::json(
                200,
                &source_server_manifest(
                    &state.config.version,
                    &state.config.min_compatible_version,
                ),
            ),
            ("POST", "/api/v1/rpc") => {
                // Cookie 鉴权的 RPC POST 必须严格校验同源 Origin 与 application/json，防跨端口 CSRF。
                if auth_source == AuthSource::Cookie {
                    if !is_strict_same_origin(req.header("origin"), req.header("host")) {
                        return HttpResponse::json(
                            403,
                            &json!({ "error": "Forbidden cross-origin cookie request" }),
                        );
                    }
                    if !is_json_content_type(&req) {
                        return HttpResponse::json(
                            415,
                            &json!({ "error": "Content-Type must be application/json" }),
                        );
                    }
                }
                handle_rpc_http(&req, state).await
            }
            (_, "/api/server-info" | "/api/v1/source-server/manifest" | "/api/v1/rpc") => {
                HttpResponse::json(405, &json!({ "error": "method not allowed" }))
            }
            _ => HttpResponse::json(404, &json!({ "error": "not found" })),
        };
        if let Some(cookie) = cookie {
            resp = resp.with_header("Set-Cookie", cookie);
        }
        return resp;
    }

    if req.method == "GET"
        && state.config.serve_web
        && let Some(asset) = web_assets::lookup(&req.path)
    {
        return HttpResponse::text(
            200,
            asset.content_type,
            Some(asset.cache_control),
            asset.body.as_bytes(),
        );
    }

    HttpResponse::json(404, &json!({ "error": "not found" }))
}

async fn handle_rpc_http(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let payload: Value = match serde_json::from_slice(&req.body) {
        Ok(value) => value,
        Err(_) => {
            return HttpResponse::json(
                400,
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "invalid JSON body" },
                }),
            );
        }
    };
    let id = payload.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = payload
        .get("method")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return HttpResponse::json(
            400,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32600, "message": "missing RPC method" },
            }),
        );
    };
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));

    match dispatch_rpc(method, params, state).await {
        Ok(result) => HttpResponse::json(
            200,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            }),
        ),
        Err(error) => HttpResponse::json(
            error.http_status,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": error.code, "message": error.message },
            }),
        ),
    }
}

async fn dispatch_rpc(method: &str, params: Value, state: &ServerState) -> Result<Value, RpcError> {
    match method {
        "server.health" => Ok(health_payload(state)),
        "server.info" => Ok(server_info_payload(state)),
        "server.manifest" => Ok(source_server_manifest(
            &state.config.version,
            &state.config.min_compatible_version,
        )),
        "replay.snapshot" => {
            let epoch = params.get("logEpoch").and_then(Value::as_str);
            let last_seq = params.get("lastSeq").and_then(Value::as_u64).unwrap_or(0);
            let batch = state.replay.replay_since(epoch, last_seq);
            Ok(json!({
                "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
                "logEpoch": batch.epoch,
                "reset": batch.reset,
                "latestSeq": batch.latest_seq,
                "events": batch.events.into_iter().map(|e| e.to_ws_json(&batch.epoch)).collect::<Vec<_>>(),
            }))
        }
        other => state.dispatcher.dispatch(other, params).await,
    }
}

/// 升级并处理 `/api/v1/remote/ws2`（`web-remote-replayable` 水位重放语义）。
pub(crate) async fn handle_ws2_upgrade<R, W>(
    req: HttpRequest,
    client_ip: String,
    state: Arc<ServerState>,
    mut reader: R,
    mut writer: W,
    shutdown: CancellationToken,
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    if !is_ws_origin_allowed(req.header("origin"), req.header("host")) {
        let resp = HttpResponse::json(403, &json!({ "error": "Forbidden origin" }));
        let _ = writer.write_all(&resp.encode()).await;
        let _ = writer.flush().await;
        return Ok(());
    }

    let set_cookie = match check_auth(&req, &client_ip, &state) {
        AuthOutcome::Authorized { set_cookie, .. } => set_cookie,
        AuthOutcome::Unauthorized => {
            let resp = HttpResponse::json(401, &json!({ "error": "Unauthorized" }));
            let _ = writer.write_all(&resp.encode()).await;
            let _ = writer.flush().await;
            return Ok(());
        }
        AuthOutcome::RateLimited { retry_after_secs } => {
            let resp =
                HttpResponse::json(429, &json!({ "error": "Too many authentication attempts" }))
                    .with_header("Retry-After", retry_after_secs.to_string());
            let _ = writer.write_all(&resp.encode()).await;
            let _ = writer.flush().await;
            return Ok(());
        }
    };

    let accept = match validate_ws_upgrade(&req) {
        Ok(accept) => accept,
        Err(http_err) => {
            let resp = HttpResponse::json(http_err.status, &json!({ "error": http_err.message }));
            let _ = writer.write_all(&resp.encode()).await;
            let _ = writer.flush().await;
            return Ok(());
        }
    };

    let initial_epoch = req.query_param("logEpoch").map(str::to_owned);
    let initial_last_seq = req
        .query_param("lastSeq")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    let handshake = ws_handshake_response(&accept, set_cookie.as_deref());
    writer
        .write_all(&handshake)
        .await
        .map_err(|err| format!("write ws handshake failed: {err}"))?;
    writer
        .flush()
        .await
        .map_err(|err| format!("flush ws handshake failed: {err}"))?;

    let mut rx = state.replay.subscribe();
    let batch = state
        .replay
        .replay_since(initial_epoch.as_deref(), initial_last_seq);
    let mut current_epoch = batch.epoch.clone();
    let welcome = json!({
        "type": "welcome",
        "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
        "engine": "nibi-rs",
        "mode": "rust-native",
        "version": state.config.version,
        "logEpoch": batch.epoch,
        "reset": batch.reset,
        "latestSeq": batch.latest_seq,
        "replayedCount": batch.events.len(),
    });
    send_ws_text(&mut writer, &welcome.to_string())
        .await
        .map_err(|err| err.0)?;

    // 若未触发 reset 且无补发事件，仍推进到 latest_seq，防止 subscribe 与 replay_since 竞态重发。
    let mut sent_seq = if batch.reset { 0_u64 } else { batch.latest_seq };
    for event in batch.events {
        sent_seq = sent_seq.max(event.seq);
        let text = event.to_ws_json(&current_epoch).to_string();
        send_ws_text(&mut writer, &text)
            .await
            .map_err(|err| err.0)?;
    }

    loop {
        tokio::select! {
            () = shutdown.cancelled() => {
                let close = encode_ws_frame(true, WsOpcode::Close, &1001_u16.to_be_bytes(), None);
                let _ = writer.write_all(&close).await;
                let _ = writer.flush().await;
                return Ok(());
            }
            live = rx.recv() => {
                match live {
                    Ok(event) => {
                        let (epoch, latest_seq) = state.replay.epoch_and_latest();
                        if epoch != current_epoch {
                            current_epoch = epoch;
                            sent_seq = 0;
                            let notice = json!({
                                "type": "replay-reset",
                                "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
                                "logEpoch": current_epoch,
                                "reset": true,
                                "latestSeq": latest_seq,
                                "replayedCount": 1,
                            });
                            send_ws_text(&mut writer, &notice.to_string()).await.map_err(|err| err.0)?;
                        }
                        if event.seq > sent_seq {
                            sent_seq = event.seq;
                            let text = event.to_ws_json(&current_epoch).to_string();
                            send_ws_text(&mut writer, &text).await.map_err(|err| err.0)?;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let batch = state.replay.replay_since(Some(&current_epoch), sent_seq);
                        current_epoch = batch.epoch.clone();
                        let notice = json!({
                            "type": "replay-reset",
                            "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
                            "logEpoch": batch.epoch,
                            "reset": batch.reset,
                            "latestSeq": batch.latest_seq,
                            "replayedCount": batch.events.len(),
                        });
                        send_ws_text(&mut writer, &notice.to_string()).await.map_err(|err| err.0)?;
                        if batch.reset {
                            sent_seq = 0;
                        }
                        for event in batch.events {
                            if event.seq > sent_seq {
                                sent_seq = event.seq;
                                send_ws_text(&mut writer, &event.to_ws_json(&current_epoch).to_string())
                                    .await
                                    .map_err(|err| err.0)?;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                }
            }
            incoming = read_ws_message(&mut reader, &mut writer, true, MAX_WS_FRAME_BYTES) => {
                match incoming {
                    Ok(Some((WsOpcode::Text, bytes))) => {
                        let Ok(text) = std::str::from_utf8(&bytes) else {
                            let err_msg = json!({ "type": "error", "message": "text frame must be UTF-8" });
                            let _ = send_ws_text(&mut writer, &err_msg.to_string()).await;
                            continue;
                        };
                        let Ok(msg) = serde_json::from_str::<Value>(text) else {
                            let err_msg = json!({ "type": "error", "message": "invalid JSON message" });
                            let _ = send_ws_text(&mut writer, &err_msg.to_string()).await;
                            continue;
                        };
                        if let Some((next_epoch, next_seq)) = handle_ws_client_message(&msg, &state, &mut writer, sent_seq).await? {
                            current_epoch = next_epoch;
                            sent_seq = next_seq;
                        }
                    }
                    Ok(Some((WsOpcode::Binary, _))) => {
                        let err_msg = json!({ "type": "error", "message": "binary frames require JSON envelope" });
                        let _ = send_ws_text(&mut writer, &err_msg.to_string()).await;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => return Ok(()),
                    Err(err) => return Err(err.0),
                }
            }
        }
    }
}

async fn handle_ws_client_message<W: AsyncWrite + Unpin>(
    msg: &Value,
    state: &ServerState,
    writer: &mut W,
    mut sent_seq: u64,
) -> Result<Option<(String, u64)>, String> {
    let msg_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
    match msg_type {
        "ping" => {
            let pong = json!({
                "type": "pong",
                "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
                "ts": state.clock.now_ms(),
            });
            send_ws_text(writer, &pong.to_string())
                .await
                .map_err(|err| err.0)?;
        }
        "resume" => {
            let client_epoch = msg.get("logEpoch").and_then(Value::as_str);
            let last_seq = msg.get("lastSeq").and_then(Value::as_u64).unwrap_or(0);
            let batch = state.replay.replay_since(client_epoch, last_seq);
            let header = json!({
                "type": "resume-ack",
                "profile": PROFILE_WEB_REMOTE_REPLAYABLE,
                "logEpoch": batch.epoch,
                "reset": batch.reset,
                "latestSeq": batch.latest_seq,
                "replayedCount": batch.events.len(),
            });
            send_ws_text(writer, &header.to_string())
                .await
                .map_err(|err| err.0)?;
            sent_seq = if batch.reset {
                0
            } else {
                sent_seq.max(batch.latest_seq)
            };
            for event in batch.events {
                sent_seq = sent_seq.max(event.seq);
                send_ws_text(writer, &event.to_ws_json(&batch.epoch).to_string())
                    .await
                    .map_err(|err| err.0)?;
            }
            return Ok(Some((batch.epoch, sent_seq)));
        }
        "rpc" => {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
            let reply = match dispatch_rpc(method, params, state).await {
                Ok(result) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": true,
                    "result": result,
                }),
                Err(err) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": false,
                    "error": { "code": err.code, "message": err.message },
                }),
            };
            send_ws_text(writer, &reply.to_string())
                .await
                .map_err(|err| err.0)?;
        }
        "submit-prompt" => {
            let id = msg.get("clientMsgId").cloned().unwrap_or(Value::Null);
            let text = msg.get("text").and_then(Value::as_str).unwrap_or("");
            let params = json!({ "text": text, "clientMsgId": id });
            let reply = match state.dispatcher.dispatch("prompt.submit", params).await {
                Ok(result) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": true,
                    "result": result,
                }),
                Err(err) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": false,
                    "error": { "code": err.code, "message": err.message },
                }),
            };
            send_ws_text(writer, &reply.to_string())
                .await
                .map_err(|err| err.0)?;
        }
        "approval-response" => {
            let id = msg.get("interactionId").cloned().unwrap_or(Value::Null);
            let decision = msg.get("decision").cloned().unwrap_or(Value::Null);
            let params = json!({ "interactionId": id, "decision": decision });
            let reply = match state
                .dispatcher
                .dispatch("interaction.respond", params)
                .await
            {
                Ok(result) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": true,
                    "result": result,
                }),
                Err(err) => json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": false,
                    "error": { "code": err.code, "message": err.message },
                }),
            };
            send_ws_text(writer, &reply.to_string())
                .await
                .map_err(|err| err.0)?;
        }
        "rpc-frame-ack" => {
            // ACK 帧被接受；当前无额外业务状态复制。
        }
        _ => {
            let err_msg = json!({ "type": "error", "message": "unknown ws2 message type" });
            send_ws_text(writer, &err_msg.to_string())
                .await
                .map_err(|err| err.0)?;
        }
    }
    Ok(None)
}
