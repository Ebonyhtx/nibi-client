//! 进程内 `LocalKernel` V4 RPC 实时桥接（Wave 5B）。
//!
//! 职责：
//! - 镜像 `app_server.rs` 为目标 `workspace_path` 组装纯 Rust `LocalKernel`（默认 `RustWorkflowEngine`，
//!   仅当显式配置且可执行 `NIBI_DWF_ENGINE_CMD` 时启用外部 `SidecarEngine`）；
//! - 经 `tokio::io::duplex(262_144)` 直接运行 `nibi_kernel_protocol_nibi::serve`，零 Node / 零子进程额外开销；
//! - [`LiveKernelRpcDispatcher`] 实现 [`RpcDispatcher`]：严格校验白名单方法与工作区边界，发送 NDJSON 请求并按
//!   `60s` 超时匹配响应；
//! - 后台读任务解析内核出站 NDJSON：
//!   - 响应帧（`id` + `result`/`error`）唤醒对应等待者；
//!   - 内核反向请求（`id` + `method`）立即回送合法默认或 fail-closed JSON，绝不阻塞内核等待桌面 Host；
//!   - 通知帧（无 `id` 的 `method` + `params`）经递归 `redact_secrets` 脱敏后发布至 [`ReplayLog::publish`]，
//!     驱动 `/api/v1/remote/ws2`（`web-remote-replayable`）实时事件流与游标重放。
//!
//! 严守 `kernel/clippy.toml`：不直接调用 `std::env::*`、`std::fs::*`、`tokio::fs::*`、
//! `std::process::Command::new`、`SystemTime::now`、`Uuid::new_v4` 或 `tokio::net::*`。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use nibi_kernel_api::env::{EnvPath, WorkspaceRef};
use nibi_kernel_api::ids::EnvironmentId;
use nibi_kernel_api::machine::Files;
use nibi_kernel_api::provider::ModelDirectory;
use nibi_kernel_api::store::{SessionFilter, SessionStore};
use nibi_kernel_base::TaskScope;
use nibi_kernel_base::redact::redact_secrets;
use nibi_kernel_base::secret::{EnvSnapshot, RedactedString};
use nibi_kernel_env_local::{LocalCronStore, LocalEnvironment, LocalMcpTransport};
use nibi_kernel_node_store::{NodeIds, NodeStore, SystemClock};
use nibi_kernel_paths::{StoragePaths, StorageSettings, home_dir_with, user_name_with};
use nibi_kernel_protocol_core::connection::{self, Options};
use nibi_kernel_protocol_nibi::{Context, Defaults};
use nibi_kernel_runtime::{
    ContextConfig, Defaults as KernelDefaults, LocalKernel, PluginSnapshotLoader, Ports, Surface,
    TitleModel,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::args::names_search_tools;
use crate::serve::protocol::{ReplayLog, RpcDispatcher, RpcError};
use crate::{
    LOCAL_ENVIRONMENT, VERSION, config, limits, mcp, model_io, models, options, os_release, setup,
    temp_dir, time_zone,
};

const DUPLEX_BUFFER_BYTES: usize = 262_144;
const RPC_TIMEOUT: Duration = Duration::from_secs(60);
const WRITER_QUEUE_CAPACITY: usize = 1024;
const MAX_OUTBOUND_LINE_BYTES: usize = 64 * 1024 * 1024;

/// 显式白名单：严格对应 `nibi_kernel_protocol_nibi::server::Server::dispatch` 的方法集合。
const ALLOWED_RPC_METHODS: &[&str] = &[
    "runtime/capabilities",
    "skills/referenceCatalog",
    "plugins/referenceCatalog",
    "plugins/referenceCatalogWithCategory",
    "plugins/resolveSuggestedReference",
    "provider/testModelConnectivity",
    "provider/updateAccountConfig",
    "provider/refreshRegistry",
    "workspace/updateInteractionPreferences",
    "workspace/updateModelIoPreferences",
    "workspace/updateDynamicWorkflowPolicy",
    "workspace/readPresentation",
    "workspace/hooks/trustGrant",
    "workspace/generateText",
    "workspace/cancelGenerateText",
    "session/list",
    "session/create",
    "session/resume",
    "session/messages",
    "session/send",
    "session/compact",
    "session/goal",
    "session/usage",
    "session/setModel",
    "session/setThoughtLevel",
    "session/setMode",
    "session/read",
    "session/close",
    "session/releaseUnderDirectory",
    "session/lifecycle/getState",
    "session/lifecycle/ensureReady",
    "session/lifecycle/stop",
    "session/lifecycle/restart",
    "session/subagents",
    "session/debug",
    "v4/conversation/subscribe",
    "v4/conversation/unsubscribe",
    "v4/conversation/resync",
    "v4/connection/flow",
    "v4/sessionsIndex/reconcile",
    "workflows/runs",
    "workflows/list",
    "workflows/get",
    "workflows/save",
    "workflows/updateMeta",
    "workflows/delete",
    "workflows/move",
    "workflows/forRun",
    "v4/conversation/rowsRange",
    "v4/conversation/plans",
    "v4/conversation/backgroundBashOutput",
    "v4/conversation/fileChanges",
    "v4/conversation/fileRewindPreview",
    "v4/usage/stats",
    "v4/conversation/usage",
    "v4/conversation/workflowRuns",
    "v4/conversation/workflowRunEvents",
    "v4/conversation/workflowRunArtifacts",
    "v4/conversation/workflowRunArtifactData",
    "v4/conversation/workflowRunArtifactRead",
    "v4/conversation/workflowRunWorkspace",
    "v4/conversation/workflowRunNodeResult",
    "v4/storage/sessionData/measure",
    "v4/storage/sessionData/purge",
    "v4/storage/sessionData/deletionPreview",
    "v4/storage/sessionData/deletionExecute",
    "v4/attachment/begin",
    "v4/attachment/chunk",
    "v4/attachment/commit",
    "v4/attachment/abort",
    "v4/attachment/read",
    "v4/attachment/previewSource",
    "v4/conversation/attachmentRead",
    "v4/conversation/attachmentStat",
    "process/childProcesses",
    "mcp/list",
    "mcp/uiOpenInstance",
    "mcp/uiCloseInstance",
    "mcp/uiValidateInstance",
    "mcp/readResource",
    "mcp/uiReadResource",
    "mcp/uiListResources",
    "mcp/uiListResourceTemplates",
    "mcp/uiSubscribeResource",
    "mcp/uiUnsubscribeResource",
    "mcp/uiCallTool",
    "mcp/uiCancelCall",
    "mcp/uiRegisterAppTools",
    "mcp/uiUnregisterAppTools",
    "mcp/uiClaimAppToolCall",
    "mcp/uiResolveAppToolCall",
    "mcp/uiSampling",
    "mcp/uiCancelSampling",
    "v4/command",
    "v4/commands/query",
];

type PendingSender = oneshot::Sender<Result<Value, RpcError>>;

struct PendingGuard {
    pending: Arc<Mutex<HashMap<u64, PendingSender>>>,
    id: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// 进程内 `LocalKernel` 的实时 [`RpcDispatcher`] 实现。
pub(crate) struct LiveKernelRpcDispatcher {
    workspace_path: PathBuf,
    workspace_str: String,
    writer: mpsc::Sender<String>,
    pending: Arc<Mutex<HashMap<u64, PendingSender>>>,
    next_id: AtomicU64,
    model_io: Arc<model_io::ModelIo>,
    scope: Mutex<Option<TaskScope>>,
}

impl LiveKernelRpcDispatcher {
    /// 启动进程内 `LocalKernel` 与 `nibi_kernel_protocol_nibi::serve` 桥接，
    /// 并将所有内核出站通知脱敏后发布至 `replay_log`。
    pub(crate) async fn start(
        workspace_path: &Path,
        env: &EnvSnapshot,
        replay_log: Arc<ReplayLog>,
    ) -> Result<Arc<Self>> {
        let startup = build_startup(workspace_path, env)?;
        let storage = StorageSettings {
            session_db_path: startup
                .env
                .get("NIBI_SESSION_DB_PATH")
                .or_else(|| startup.env.get("NIBI_SESSION_DB")),
            storage_dir: startup.env.get("NIBI_STORAGE_DIR"),
        };
        let paths = setup::storage_paths(&startup, &storage);
        let clock = Arc::new(SystemClock::new(startup.zone.clone()));
        let scope = TaskScope::root("serve-kernel-bridge", |panic| {
            tracing::error!(
                target: "nibi_serve",
                event = "serve.kernel.panic",
                scope = %panic.scope,
                task = panic.task,
                message = %panic.message,
                "serve kernel task panicked"
            );
        });
        let spawner = scope.spawner();

        let (client_io, server_io) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);
        let (server_read, server_write) = tokio::io::split(server_io);
        let (client_read, client_write) = tokio::io::split(client_io);

        let (peer, _protocol_writer) =
            connection::start(server_write, &spawner, Options::default());
        let context = Arc::new(Context::new(peer, clock.clone()));
        let model_io = Arc::new(model_io::ModelIo::default());

        let (kernel, defaults) =
            assemble_kernel(startup, paths, clock, spawner.clone(), model_io.as_ref()).await?;

        let (writer_tx, mut writer_rx) = mpsc::channel::<String>(WRITER_QUEUE_CAPACITY);
        let pending: Arc<Mutex<HashMap<u64, PendingSender>>> = Arc::new(Mutex::new(HashMap::new()));

        drop(spawner.spawn("serve-bridge-writer", async move {
            let mut client_write = client_write;
            while let Some(mut line) = writer_rx.recv().await {
                line.push('\n');
                if let Err(error) = client_write.write_all(line.as_bytes()).await {
                    tracing::debug!(
                        target: "nibi_serve",
                        %error,
                        "serve kernel bridge writer stopped"
                    );
                    break;
                }
                if let Err(error) = client_write.flush().await {
                    tracing::debug!(
                        target: "nibi_serve",
                        %error,
                        "serve kernel bridge flush stopped"
                    );
                    break;
                }
            }
        }));

        let reader_pending = pending.clone();
        let reader_writer = writer_tx.clone();
        let reader_replay = replay_log;
        drop(spawner.spawn("serve-bridge-reader", async move {
            run_outbound_reader(client_read, reader_writer, reader_pending, reader_replay).await;
        }));

        let serve_spawner = spawner.clone();
        drop(spawner.spawn("serve-protocol-nibi", async move {
            if let Err(error) = nibi_kernel_protocol_nibi::serve(
                BufReader::new(server_read),
                context,
                kernel,
                defaults,
                serve_spawner,
                Options::default(),
            )
            .await
            {
                tracing::debug!(
                    target: "nibi_serve",
                    %error,
                    "nibi_kernel_protocol_nibi::serve exited"
                );
            }
        }));

        let workspace_buf = workspace_path.to_path_buf();
        let workspace_str = workspace_buf.to_string_lossy().into_owned();
        Ok(Arc::new(Self {
            workspace_path: workspace_buf,
            workspace_str,
            writer: writer_tx,
            pending,
            next_id: AtomicU64::new(1),
            model_io,
            scope: Mutex::new(Some(scope)),
        }))
    }

    /// 优雅关闭进程内内核桥接并刷盘模型轨迹。
    pub(crate) async fn shutdown(&self) {
        self.model_io.flush().await;
        let waiting: Vec<PendingSender> = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .map(|(_, sender)| sender)
            .collect();
        for sender in waiting {
            let _ = sender.send(Err(RpcError {
                code: -32000,
                message: "kernel bridge closed".to_owned(),
                http_status: 503,
            }));
        }
        let scope = self
            .scope
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(scope) = scope {
            let _ = scope.close(Duration::from_secs(2)).await;
        }
    }

    fn normalize_and_validate_params(
        &self,
        method: &str,
        mut params: Value,
    ) -> Result<Value, RpcError> {
        if !ALLOWED_RPC_METHODS.contains(&method) {
            return Err(RpcError {
                code: -32601,
                message: format!("method not allowed or unsupported: {method}"),
                http_status: 404,
            });
        }
        if params.is_null() {
            params = json!({});
        }
        let Some(obj) = params.as_object_mut() else {
            return Err(RpcError {
                code: -32602,
                message: "params must be a JSON object".to_owned(),
                http_status: 400,
            });
        };

        // 严格限定 workspace / cwd 作用域在服务启动绑定的 workspace_path 内，拒绝越界与穿越。
        if let Some(workspace_val) = obj.get("workspace")
            && !workspace_val.is_null()
        {
            if let Some(path_str) = workspace_val.get("workspacePath").and_then(Value::as_str) {
                self.check_workspace_path(path_str)?;
            } else if let Some(path_str) = workspace_val.as_str() {
                self.check_workspace_path(path_str)?;
            }
        }
        if let Some(cwd_str) = obj.get("cwd").and_then(Value::as_str) {
            self.check_workspace_path(cwd_str)?;
        }
        if let Some(dir_str) = obj.get("directory").and_then(Value::as_str) {
            self.check_workspace_path(dir_str)?;
        }

        // 未指定工作区时，为需要工作区隔离的目录读取/建会话方法固定绑定到当前 serve workspace。
        if matches!(method, "session/list" | "session/create") && !obj.contains_key("workspace") {
            obj.insert(
                "workspace".to_owned(),
                json!({
                    "workspacePath": self.workspace_str,
                    "workspaceKey": self.workspace_str,
                }),
            );
        }

        Ok(params)
    }

    fn check_workspace_path(&self, raw: &str) -> Result<(), RpcError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err(RpcError {
                code: -32602,
                message: "workspace path cannot be empty or contain null bytes".to_owned(),
                http_status: 400,
            });
        }
        let candidate = Path::new(trimmed);
        if candidate
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(RpcError {
                code: -32602,
                message: "workspace path traversal is forbidden".to_owned(),
                http_status: 403,
            });
        }
        let normalized_root = normalize_lexical(&self.workspace_path);
        let normalized_candidate = normalize_lexical(candidate);
        if !normalized_candidate.starts_with(&normalized_root) {
            return Err(RpcError {
                code: -32602,
                message: "workspace path is outside the served workspace".to_owned(),
                http_status: 403,
            });
        }
        Ok(())
    }
}

#[async_trait]
impl RpcDispatcher for LiveKernelRpcDispatcher {
    async fn dispatch(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let scoped_params = self.normalize_and_validate_params(method, params)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, tx);
        let _guard = PendingGuard {
            pending: self.pending.clone(),
            id,
        };

        let line = json!({
            "id": id,
            "method": method,
            "params": scoped_params,
        })
        .to_string();
        self.writer.send(line).await.map_err(|_| RpcError {
            code: -32000,
            message: "kernel bridge is closed".to_owned(),
            http_status: 503,
        })?;

        match tokio::time::timeout(RPC_TIMEOUT, rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(RpcError {
                code: -32000,
                message: "kernel bridge disconnected while awaiting reply".to_owned(),
                http_status: 503,
            }),
            Err(_) => Err(RpcError {
                code: -32000,
                message: format!(
                    "kernel RPC timed out after {}s for {method}",
                    RPC_TIMEOUT.as_secs()
                ),
                http_status: 504,
            }),
        }
    }
}

async fn run_outbound_reader(
    read_half: tokio::io::ReadHalf<tokio::io::DuplexStream>,
    writer: mpsc::Sender<String>,
    pending: Arc<Mutex<HashMap<u64, PendingSender>>>,
    replay_log: Arc<ReplayLog>,
) {
    let mut reader = BufReader::new(read_half);
    let mut line_buf = Vec::new();
    loop {
        line_buf.clear();
        let read_result =
            read_bounded_line(&mut reader, &mut line_buf, MAX_OUTBOUND_LINE_BYTES).await;
        let line = match read_result {
            Ok(Some(bytes)) => bytes,
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(
                    target: "nibi_serve",
                    %error,
                    "serve kernel bridge reader stopped"
                );
                break;
            }
        };
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            tracing::warn!(
                target: "nibi_serve",
                "dropping malformed NDJSON line from in-process kernel"
            );
            continue;
        };
        let Some(obj) = value.as_object() else {
            continue;
        };

        let id = obj.get("id");
        let method = obj.get("method").and_then(Value::as_str);

        match (id, method) {
            // 内核反向请求：立即回送合法默认或 fail-closed 应答，绝不阻塞内核等待桌面 Host。
            (Some(req_id), Some(req_method)) => {
                let reply = build_reverse_reply(req_id, req_method);
                if writer.send(reply.to_string()).await.is_err() {
                    break;
                }
            }
            // 对我方 RPC 调用的响应。
            (Some(resp_id), None) => {
                let Some(seq) = resp_id.as_u64() else {
                    continue;
                };
                let outcome = if let Some(err_obj) = obj.get("error") {
                    let code = err_obj
                        .get("code")
                        .and_then(Value::as_i64)
                        .unwrap_or(-32603);
                    let raw_msg = err_obj
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("kernel RPC error");
                    let message = redact_secrets(raw_msg).into_owned();
                    Err(RpcError {
                        code: i32::try_from(code).unwrap_or(-32603),
                        message,
                        http_status: map_rpc_error_status(code),
                    })
                } else {
                    Ok(obj.get("result").cloned().unwrap_or(Value::Null))
                };
                if let Some(sender) = pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&seq)
                {
                    let _ = sender.send(outcome);
                }
            }
            // 内核出站通知：递归脱敏后发布至 ReplayLog 供 /api/v1/remote/ws2 实时流与重放。
            (None, Some(notif_method)) => {
                let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
                let redacted = redact_json_value(params);
                replay_log.publish(notif_method.to_owned(), redacted);
            }
            (None, None) => {}
        }
    }

    let remaining: Vec<PendingSender> = pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    for sender in remaining {
        let _ = sender.send(Err(RpcError {
            code: -32000,
            message: "kernel bridge closed".to_owned(),
            http_status: 503,
        }));
    }
}

async fn read_bounded_line<'a, R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &'a mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<&'a [u8]>> {
    let mut overflowed = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !overflowed {
                return Ok(None);
            }
            break;
        }
        let (chunk, found_nl) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&available[..at], true),
            None => (available, false),
        };
        if !overflowed && buf.len().saturating_add(chunk.len()) > max_bytes {
            overflowed = true;
            buf.clear();
            tracing::warn!(
                target: "nibi_serve",
                limit = max_bytes,
                "dropping oversized NDJSON line from in-process kernel"
            );
        }
        if !overflowed {
            buf.extend_from_slice(chunk);
        }
        let consume_len = if found_nl {
            chunk.len() + 1
        } else {
            chunk.len()
        };
        reader.consume(consume_len);
        if found_nl {
            break;
        }
    }
    if overflowed {
        return Ok(Some(&[]));
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(Some(buf.as_slice()))
}

fn build_reverse_reply(id: &Value, method: &str) -> Value {
    match method {
        "interaction/requestProviderRuntimeHeaders" => json!({
            "id": id,
            "result": {
                "headersApplied": false,
                "errorMessage": "No desktop host attached to nibi-rs serve for account credentials"
            }
        }),
        "session/readReplyLanguage" => json!({
            "id": id,
            "result": {
                "language": Value::Null
            }
        }),
        "session/requestRuntimePreferences" => json!({
            "id": id,
            "result": {}
        }),
        "appControl/sessionArchived" => json!({
            "id": id,
            "result": {
                "ok": false,
                "error": {
                    "code": "forbidden",
                    "message": "No desktop host attached to nibi-rs serve"
                }
            }
        }),
        other if other.starts_with("appControl/") => json!({
            "id": id,
            "result": {
                "ok": false,
                "error": {
                    "code": "unavailable",
                    "message": format!("Desktop host is not attached in nibi-rs serve for {other}")
                }
            }
        }),
        other => json!({
            "id": id,
            "error": {
                "code": -32601,
                "message": format!("Reverse host request unavailable in nibi-rs serve: {other}")
            }
        }),
    }
}

/// 递归脱敏 JSON 内所有字符串值，保留原有 JSON 结构与字段类型。
pub(crate) fn redact_json_value(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_secrets(&text).into_owned()),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_value(v)))
                .collect(),
        ),
        other => other,
    }
}

fn map_rpc_error_status(code: i64) -> u16 {
    match code {
        -32700 | -32600 | -32602 | -32010 => 400,
        -32601 | -32004 => 404,
        -32009 => 409,
        _ => 500,
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn build_startup(workspace_path: &Path, env: &EnvSnapshot) -> Result<crate::Startup> {
    let os_lookup = |name: &str| env.get(name).map(std::ffi::OsString::from);
    let home = home_dir_with(os_lookup, setup::windows_profile)?;
    let var = |name: &str| env.get(name).map(str::to_owned);
    let zone = time_zone::system(var("TZ").as_deref());
    let max_output_tokens = limits::max_output_tokens(env);
    #[cfg(unix)]
    let uid = Some(nibi_kernel_proc::private::uid());
    #[cfg(not(unix))]
    let uid = None;
    Ok(crate::Startup {
        user_name: user_name_with(os_lookup),
        data_base_dir: non_empty(var("NIBI_DATA_BASE_DIR")),
        builtin_provider_config: non_empty(var("NIBI_BUILTIN_PROVIDER_CONFIG_FILE")),
        credential_secret: non_empty(var("NIBI_CREDENTIAL_SECRET")).map(RedactedString::new),
        explicit: models::Override {
            base_url: var("NIBI_MODEL_BASE_URL"),
            api_key: var("NIBI_API_KEY").map(RedactedString::new),
            model: non_empty(var("NIBI_MODEL")),
            assume: options::assumptions(options::TestDeclarations::BUILD, var),
            ssh: options::ssh_assumption(options::TestDeclarations::BUILD, var),
            assumed_base_url: options::assumed_base_url(options::TestDeclarations::BUILD, var),
        },
        temp: temp_dir::node_tmpdir(env, cfg!(windows)),
        max_output_tokens,
        home,
        cwd: workspace_path.to_path_buf(),
        env: env.clone(),
        zone,
        uid,
        os: os_release::current(),
    })
}

struct SessionPluginLoader {
    home: PathBuf,
    env: EnvSnapshot,
    paths: StoragePaths,
    files: Arc<dyn Files>,
    mcp_flags: mcp::McpFlags,
}

impl SessionPluginLoader {
    fn inputs<'a>(&'a self, workspace: &'a WorkspaceRef) -> config::ConfigInputs<'a> {
        config::ConfigInputs {
            files: self.files.as_ref(),
            workspace,
            paths: &self.paths,
            process_env: &self.env,
            flag: None,
            paid_license: Some(crate::read_paid_license_from(&self.home, &self.env)),
        }
    }
}

#[async_trait]
impl PluginSnapshotLoader for SessionPluginLoader {
    async fn load(&self, workspace: &WorkspaceRef) -> nibi_kernel_ext::plugins::Loaded {
        let inputs = self.inputs(workspace);
        config::plugin_snapshot(&inputs).await
    }

    async fn identity(&self, workspace: &WorkspaceRef) -> Option<String> {
        let inputs = self.inputs(workspace);
        config::plugin_snapshot_identity(&inputs).await
    }
}

fn session_mcp_server(
    server: nibi_kernel_ext::McpServer,
) -> nibi_kernel_api::mcp_session::SessionMcpServer {
    nibi_kernel_api::mcp_session::SessionMcpServer {
        name: server.name,
        transport: server.transport,
        always_load: server.options.always_load,
        timeout_ms: server.options.timeout_ms,
        isolation: Default::default(),
        oauth: server.oauth,
        protocol_version: server.protocol,
    }
}

#[async_trait]
impl nibi_kernel_ext::SessionMcpConfigSource for SessionPluginLoader {
    async fn identity(&self, workspace: &WorkspaceRef) -> Option<String> {
        let inputs = self.inputs(workspace);
        config::mcp_snapshot_identity(&inputs).await
    }

    async fn resolve(
        &self,
        workspace: &WorkspaceRef,
    ) -> Result<Vec<nibi_kernel_api::mcp_session::SessionMcpServer>, String> {
        let inputs = self.inputs(workspace);
        let (configured, enabled, trust) = config::mcp_face(&inputs).await;
        let path = self.paths.mcp_machines();
        let bindings = &crate::mcp_machines::McpBindings::load(
            self.files.as_ref(),
            workspace,
            &path.as_path().to_string_lossy(),
        )
        .await;
        let settings = crate::mcp::settings(
            self.files.as_ref(),
            workspace,
            (&self.mcp_flags, &[]),
            (&self.env, bindings),
            configured,
            enabled,
            trust,
        )
        .await;
        let loaded = config::plugin_snapshot(&inputs).await;
        Ok(settings
            .servers
            .into_iter()
            .chain(loaded.plugins.mcp_servers())
            .map(session_mcp_server)
            .collect())
    }
}

enum ActiveWorkflowEngine {
    Rust(Arc<crate::dwf_rust_engine::RustWorkflowEngine>),
    Sidecar(Arc<crate::dwf_engine_client::SidecarEngine>),
}

impl ActiveWorkflowEngine {
    fn as_trait(&self) -> Arc<dyn nibi_kernel_api::workflow::WorkflowEngine> {
        match self {
            Self::Rust(engine) => engine.clone(),
            Self::Sidecar(engine) => engine.clone(),
        }
    }

    fn attach_kernel(&self, kernel: Arc<dyn nibi_kernel_api::session_api::Kernel>) {
        match self {
            Self::Rust(engine) => engine.attach_kernel(kernel),
            Self::Sidecar(engine) => engine.attach_kernel(kernel),
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors app_server::select_workflow_engine dependencies"
)]
async fn select_workflow_engine(
    env: &EnvSnapshot,
    spawner: &nibi_kernel_base::Spawner,
    ids: &Arc<NodeIds>,
    clock: &Arc<SystemClock>,
    local_machine: &nibi_kernel_api::machine::MachineEnv,
    paths: &StoragePaths,
    platform: &Arc<nibi_kernel_platform::Platform>,
    store: &Arc<NodeStore>,
) -> ActiveWorkflowEngine {
    if let Some(text) = env
        .get("NIBI_DWF_ENGINE_CMD")
        .filter(|value| !value.trim().is_empty())
    {
        match crate::dwf_engine_client::SidecarCommand::parse(text) {
            Ok(command) => {
                if crate::dwf_rust_engine::command_is_available(&command.command, env.get("PATH"))
                    .await
                {
                    tracing::info!(
                        target: "nibi_serve",
                        event = "serve.dwf.engine.sidecar",
                        command = %command.command,
                        "explicit NIBI_DWF_ENGINE_CMD configured; delegating DWF to external sidecar"
                    );
                    return ActiveWorkflowEngine::Sidecar(Arc::new(
                        crate::dwf_engine_client::SidecarEngine::new(
                            command,
                            spawner.clone(),
                            ids.clone(),
                            local_machine.clone(),
                            paths.database().as_path().to_path_buf(),
                            platform.clone(),
                            store.clone(),
                        ),
                    ));
                }
                tracing::warn!(
                    target: "nibi_serve",
                    event = "serve.dwf.engine.sidecar_missing",
                    command = %command.command,
                    "NIBI_DWF_ENGINE_CMD binary not found; falling back to built-in pure-Rust workflow engine"
                );
            }
            Err(error) => {
                tracing::warn!(
                    target: "nibi_serve",
                    event = "serve.dwf.engine.invalid",
                    error = %error,
                    "NIBI_DWF_ENGINE_CMD is invalid; falling back to built-in pure-Rust workflow engine"
                );
            }
        }
    }
    tracing::info!(
        target: "nibi_serve",
        event = "serve.dwf.engine.rust",
        "using built-in pure-Rust workflow engine for nibi-rs serve"
    );
    ActiveWorkflowEngine::Rust(Arc::new(crate::dwf_rust_engine::RustWorkflowEngine::new(
        spawner.clone(),
        ids.clone(),
        clock.clone(),
        local_machine.clone(),
        paths.database().as_path().to_path_buf(),
        paths.root().as_path().join("workflows"),
        platform.clone(),
    )))
}

async fn assemble_kernel(
    startup: crate::Startup,
    paths: StoragePaths,
    clock: Arc<SystemClock>,
    spawner: nibi_kernel_base::Spawner,
    model_io: &model_io::ModelIo,
) -> Result<(Arc<dyn nibi_kernel_api::session_api::Kernel>, Defaults)> {
    let egress = setup::egress(&startup).await?;
    let platform = Arc::new(setup::platform(
        &startup,
        &paths,
        egress.clone(),
        clock.clone(),
    )?);
    let account = platform.clone();
    let shell =
        crate::shell::config(startup.env.clone(), &startup.temp, !names_search_tools(&[])).await;
    let monitor = options::monitor(startup.explicit.assume, shell.bash.is_some());
    let mcp_transport = Arc::new(LocalMcpTransport::new(
        shell.ledger.clone(),
        shell.env.clone(),
        Some(egress.clone()),
    ));
    let workspace = WorkspaceRef {
        environment: EnvironmentId::new(LOCAL_ENVIRONMENT),
        root: EnvPath::new(startup.cwd.to_string_lossy()),
    };
    let env = Arc::new(
        LocalEnvironment::new(Some(startup.home.clone()))
            .with_shell(shell)
            .with_web(egress.clone()),
    );
    let environments = setup::environments(env, mcp_transport);
    let local_machine = environments.local_machine();
    let config = config::assemble(&config::ConfigInputs {
        files: local_machine.files().as_ref(),
        workspace: &workspace,
        paths: &paths,
        process_env: &startup.env,
        flag: None,
        paid_license: Some(crate::read_paid_license(&startup)),
    })
    .await;
    let paths = setup::storage_paths(&startup, &config.storage.settings());
    let ids = Arc::new(NodeIds::new(clock.clone()));
    let store = Arc::new(NodeStore::new(paths.clone(), ids.clone()).with_version(VERSION));
    store
        .list(SessionFilter {
            workspace: workspace.clone(),
            limit: 1,
        })
        .await
        .context("opening the session database for nibi-rs serve failed")?;

    let device = setup::device_id(&paths, ids.clone());
    let explicit = startup
        .explicit
        .api_key
        .as_ref()
        .is_some_and(|key| !key.expose().is_empty());
    let models::Assembled {
        model,
        selection,
        limits: model_limits,
        notice: _,
    } = models::assemble(
        egress.clone(),
        platform.clone(),
        startup.explicit,
        (None, None),
        (clock.clone(), device),
        true,
    )
    .await;
    let var = |name: &str| startup.env.get(name).map(str::to_owned);
    let headers = crate::request_headers::request_headers(&var, VERSION, ids.clone());
    let model = model
        .with_stream_idle(options::stream_idle(&startup.env))
        .with_overload_retries_in_sandbox(options::is_sandbox(&startup.env))
        .with_max_output_tokens(startup.max_output_tokens)
        .with_request_headers(headers.map_err(anyhow::Error::msg)?);
    let model = model_io.attach(
        model,
        model_io::Target {
            env: &startup.env,
            paths: &paths,
            storage_dir: config.storage.dir.as_deref(),
            base: &startup.cwd,
            settings: account.settings().clone(),
        },
    );
    let ports = Ports {
        model: Arc::new(model),
        environments,
        store: store.clone(),
        artifacts: store.clone(),
        clock: clock.clone(),
        ids: ids.clone(),
    };
    let mode = config::initial_mode(None, config.mode, store.as_ref(), &workspace).await;
    let kernel_defaults = KernelDefaults {
        selection: selection.clone(),
        mode,
        max_turns: None,
        search_tools: names_search_tools(&[]),
        task_tools: options::task_tools(&startup.env),
        limits: limits::limits(&startup.env, startup.max_output_tokens),
    };
    let mut context_config = ContextConfig::new(Surface::Interactive);
    context_config.memory_dir = options::memory_dir(
        local_machine.files().as_ref(),
        &paths,
        &workspace,
        &startup.env,
    )
    .await;
    let compact = options::compact(&startup.env, startup.max_output_tokens, model_limits);
    let mcp_flags = mcp::McpFlags {
        tool_search: limits::tool_search(&startup.env).allows(),
        ..mcp::McpFlags::default()
    };
    let mut extensions = setup::extensions(
        local_machine.files().as_ref(),
        &workspace,
        (&startup.env, &startup.cwd, &startup.home),
        (&mcp_flags, &[]),
        (&[], &paths.mcp_machines()),
        &config,
    )
    .await;
    extensions.config.plugin_mcp_per_session = true;
    extensions.config.host_inline_view = false;
    let session_loader = Arc::new(SessionPluginLoader {
        home: startup.home.clone(),
        env: startup.env.clone(),
        paths: paths.clone(),
        files: local_machine.files().clone(),
        mcp_flags,
    });
    extensions.plugin_loader = Some(session_loader.clone());
    extensions.session_mcp_source = Some(session_loader);
    extensions.monitor = monitor;
    extensions.mcp_oauth = Some(setup::mcp_oauth(
        setup::nibi_store(
            &|key| startup.env.get(key).map(str::to_owned),
            paths.credentials().as_path().to_path_buf(),
        ),
        egress,
        clock.clone(),
    ));
    extensions.cron_store = Some(Arc::new(LocalCronStore::new(
        &workspace.root,
        clock.clone(),
    )));

    let kernel = LocalKernel::with_stores(
        ports,
        kernel_defaults,
        context_config,
        compact,
        store.clone(),
        store.clone(),
        extensions,
    );
    let directory: Option<Arc<dyn ModelDirectory>> =
        (!explicit).then(|| platform.clone() as Arc<dyn ModelDirectory>);
    let title_model = kernel.ports().model.clone();
    let kernel = kernel
        .with_titles(TitleModel {
            model: title_model,
            directory,
        })
        .with_host_serving();

    let workflow_engine = select_workflow_engine(
        &startup.env,
        &spawner,
        &ids,
        &clock,
        &local_machine,
        &paths,
        &platform,
        &store,
    )
    .await;
    let kernel = kernel.with_workflow_engine(workflow_engine.as_trait());
    kernel.replace_hooks(config.hooks.clone());
    let kernel = kernel.with_hook_review(
        config::user_hooks(&paths).await,
        Arc::new(nibi_kernel_platform::HookTrustStore::new(
            paths.hook_trust_store(config.storage.dir.as_deref()),
        )),
    );
    let local = config::local_rules(kernel.ports().store.as_ref(), &workspace).await;
    kernel.replace_permission_rules(
        config.permission_rules(local, crate::args::cli_rules(&[], &[], Vec::new())),
    );
    let kernel = Arc::new(kernel);
    kernel.set_agent_state_source(crate::agent_state::source(paths.root()));
    kernel.install_session_control_host();
    kernel.set_paid_plugin_gate(crate::paid_plugin_gate(&startup.home, &startup.env));
    kernel.start_extensions().await;
    kernel.start_resident_pool();
    workflow_engine.attach_kernel(kernel.clone() as Arc<dyn nibi_kernel_api::session_api::Kernel>);

    let defaults = Defaults {
        selection,
        mode,
        environment: EnvironmentId::new(LOCAL_ENVIRONMENT),
    };
    Ok((kernel, defaults))
}
