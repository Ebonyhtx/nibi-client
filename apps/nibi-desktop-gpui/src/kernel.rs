//! Rust 内核客户端：拉起 `nibi-rs app-server --stdio --surface desktop`，走 NDJSON V4 协议。
//!
//! 传输形状与 `docs/nibi-protocol.md`、`kernel/crates/protocol-core/src/rpc.rs` 一致：
//! 一行一个 JSON，请求/回复不带 `jsonrpc` 字段。内核反向请求交给 [`ReverseRouter`]
//! （`src/reverse.rs`）统一路由与应答。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender as ResponseSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use smol::channel::{Receiver, Sender, unbounded};

use crate::app_control::AppControlDispatcher;
use crate::http::{HttpRequest, HttpTransport};
use crate::model::SessionSummary;
use crate::notifications::LifecycleSnapshot;
use crate::remote_workspace::{
    RemoteProfile, RemoteTransportKind, build_remote_app_server_command,
    build_source_server_rpc_url, build_source_server_ws_url, redact_remote_text,
    workspace_identity_key,
};
use crate::reverse::{Responder, ReverseResponse, ReverseRouter};
use crate::ws_client::{WsClient, WsConnectOptions, WsInbound, WsSender};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// 会话冷加载（`ensureReady`/`restart`）可能初始化会话级 MCP/插件，给足 60s。
const LIFECYCLE_TIMEOUT: Duration = Duration::from_secs(60);
/// `workspace/generateText`：内核自身 60s 超时 + 取消缓冲，必须长于普通请求的 30s。
const GENERATE_TEXT_TIMEOUT: Duration = Duration::from_secs(75);
/// 超时后尽力通知内核取消；必须是短超时，避免收尾阶段再次挂住。
const CANCEL_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_ID: &str = "nibi-desktop-gpui";
pub(crate) const CONNECTION_ID: &str = "gpui-desktop";
const MAX_PENDING_FRAGMENTS: usize = 64;

#[derive(Default)]
pub struct SendTextExtras<'a> {
    pub shared_context_id: Option<&'a str>,
    pub held_queue_disposition: Option<&'a str>,
    pub expected_held_queue_item_ids: Option<&'a [String]>,
    pub conversation_quotes: &'a [Value],
    pub requested_delivery: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub plan_enabled: Option<bool>,
    pub model_selection: Option<(&'a str, &'a str, &'a str)>,
    pub automation_id: Option<&'a str>,
    pub bot_delivery_target: Option<&'a Value>,
    pub tool_disallowlist: Option<&'a [String]>,
}

#[derive(Debug, Clone)]
pub enum KernelEvent {
    StorageState {
        phase: String,
        error_code: Option<String>,
    },
    Frame {
        topic: String,
        subscription_id: String,
        from_seq: u64,
        to_seq: u64,
        payload: Value,
    },
    /// `session/lifecycle/changed`：只对已订阅会话推送的运行实例状态。
    Lifecycle {
        session_id: String,
        payload: Value,
    },
    /// `v4/telemetry/event`、`v4/telemetry/local-ttft` 与 `process/*` 遥测通知。
    Telemetry {
        method: String,
        payload: Value,
    },
    /// `computer-use/operation-event`：CUA 操作回合前向通知（无反向 RPC）。
    CuaOperation {
        payload: Value,
    },
    /// `v4/cua/permission-observation`：macOS 权限缺失观测。
    CuaPermissionObservation {
        payload: Value,
    },
    Exited(String),
}

/// `v4/conversation/subscribe` / `resync` 的 ack。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionAck {
    pub subscription_id: String,
    pub mode: String,
    pub log_epoch: String,
}

/// `session/releaseUnderDirectory` 的结果：已卸载与被标记为忙碌的会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseUnderDirectoryResult {
    pub released: Vec<String>,
    pub busy: Vec<String>,
}

/// `v4/commands/query` 的逐命令结果：`unknown` 或已记录的命令 ack 对象。
#[derive(Debug, Clone, PartialEq)]
pub enum CommandQueryResult {
    Unknown,
    Ack(Value),
}

/// `v4/sessionsIndex/reconcile` 的逐会话结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionReconcileEntry {
    pub session_id: String,
    pub exists: bool,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub enum LoginEvent {
    Prompt { url: String, code: String },
    Finished(Result<String, String>),
}

pub struct LoginProcess {
    child: Arc<Mutex<Option<Child>>>,
    events: Receiver<LoginEvent>,
}

impl LoginProcess {
    pub fn events(&self) -> Receiver<LoginEvent> {
        self.events.clone()
    }

    pub fn cancel(&self) {
        if let Some(mut child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for LoginProcess {
    fn drop(&mut self) {
        self.cancel();
    }
}

type PendingResponses = Arc<Mutex<HashMap<u64, ResponseSender<Result<Value, String>>>>>;

enum KernelTransport {
    Stdio {
        child: Mutex<Option<Child>>,
        stdin: Arc<Mutex<Option<ChildStdin>>>,
        #[allow(dead_code, reason = "保持 Job 句柄存活以绑定子进程生命周期")]
        process_job: Option<crate::platform::ProcessJob>,
    },
    SourceServer {
        rpc_url: String,
        #[allow(dead_code, reason = "保留 WS 端点用于诊断与后续断线重连")]
        ws_url: String,
        bearer_token: Option<String>,
        http: Arc<dyn HttpTransport>,
        ws_sender: Arc<Mutex<Option<WsSender>>>,
        closed: Arc<AtomicBool>,
    },
}

struct NativeCuaBrokerHandle {
    server: crate::cua::native_broker::NativeCuaBrokerServer,
    authority: String,
}

impl NativeCuaBrokerHandle {
    fn local_addr(&self) -> std::net::SocketAddr {
        self.server.local_addr()
    }
}

pub struct KernelClient {
    transport: KernelTransport,
    next_id: AtomicU64,
    pending: PendingResponses,
    events: Receiver<KernelEvent>,
    connection_id: String,
    dynamic_workflow_mode: Mutex<String>,
    workspace_identity: Option<String>,
    remote_profile_id: Option<String>,
    native_cua_broker: Mutex<Option<NativeCuaBrokerHandle>>,
}

impl KernelClient {
    pub fn spawn(workspace: &Path) -> Result<Arc<Self>, String> {
        let binary = find_kernel_binary();
        Self::spawn_with_binary(&binary, workspace)
    }

    /// Host 入口：内核 appControl 反向请求交给 `AppControlBridge` 投递到 UI 线程。
    pub fn spawn_with_dispatcher(
        workspace: &Path,
        app_control: Option<Arc<dyn AppControlDispatcher>>,
    ) -> Result<Arc<Self>, String> {
        let binary = find_kernel_binary();
        let router = Arc::new(ReverseRouter::with_app_control(app_control));
        Self::spawn_with_binary_and_router(&binary, workspace, router)
    }

    /// Host 入口：指定反向路由器（含 AppControl 与 Automation 服务）。
    pub fn spawn_with_dispatcher_and_router(
        workspace: &Path,
        router: Arc<ReverseRouter>,
    ) -> Result<Arc<Self>, String> {
        let binary = find_kernel_binary();
        Self::spawn_with_binary_and_router(&binary, workspace, router)
    }

    /// 用指定可执行文件拉起内核；测试用 fake kernel 走这条入口，避免改写进程级环境变量。
    pub fn spawn_with_binary(binary: &Path, workspace: &Path) -> Result<Arc<Self>, String> {
        Self::spawn_with_binary_and_router(binary, workspace, Arc::new(ReverseRouter::new()))
    }

    /// 指定可执行文件与反向路由器（测试可注入自定义 AppControl dispatcher）。
    pub fn spawn_with_binary_and_router(
        binary: &Path,
        workspace: &Path,
        router: Arc<ReverseRouter>,
    ) -> Result<Arc<Self>, String> {
        let mut command = Command::new(binary);
        crate::paths::apply_child_env(&mut command);
        crate::dwf_sidecar::apply_child_env(&mut command);
        crate::network::apply_child_network_env(&mut command);
        let native_cua_broker = apply_desktop_kernel_env(&mut command, binary);
        crate::platform::hide_console(&mut command);
        command
            .args(["app-server", "--stdio", "--surface", "desktop"])
            .current_dir(workspace);
        let label = format!("Rust 内核（{}）", binary.display());
        Self::spawn_stdio_process(command, router, None, None, native_cua_broker, &label)
    }

    /// 拉起远程进程传输（SSH / WSL / Docker）：不注入本地桌面 env、不在本地切换 cwd、
    /// 失败时直接返回脱敏错误，严禁静默回落到本地内核。
    pub fn spawn_remote_process(
        profile: &RemoteProfile,
        router: Arc<ReverseRouter>,
    ) -> Result<Arc<Self>, String> {
        if profile.kind == RemoteTransportKind::Wsl && !cfg!(windows) {
            return Err("WSL 仅在 Windows 平台可用；当前平台不会回落到本地执行".to_owned());
        }
        let (program, args) = build_remote_app_server_command(profile)?;
        let workspace_identity = profile.workspace_identity()?;
        let mut command = Command::new(&program);
        command.args(&args);
        crate::platform::hide_console(&mut command);
        let label = format!("远程内核（{program} · {}）", profile.id);
        Self::spawn_stdio_process(
            command,
            router,
            Some(workspace_identity),
            Some(profile.id.clone()),
            None,
            &label,
        )
        .map_err(|error| redact_remote_text(&error))
    }

    fn spawn_stdio_process(
        mut command: Command,
        router: Arc<ReverseRouter>,
        workspace_identity: Option<String>,
        remote_profile_id: Option<String>,
        native_cua_broker: Option<NativeCuaBrokerHandle>,
        label: &str,
    ) -> Result<Arc<Self>, String> {
        let is_remote = remote_profile_id.is_some();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                let msg = format!("无法启动{label}：{error}");
                if is_remote {
                    redact_remote_text(&msg)
                } else {
                    msg
                }
            })?;
        let process_job = crate::platform::ProcessJob::attach(&child);
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} stdin 不可用"));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} stdout 不可用"));
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} stderr 不可用"));
        };
        if let Err(error) = thread::Builder::new()
            .name("nibi-kernel-stderr".to_owned())
            .spawn(move || read_stderr_loop(stderr, is_remote))
        {
            crate::logging::warn("kernel", &format!("无法启动内核 stderr 线程：{error}"));
        }

        let stdin = Arc::new(Mutex::new(Some(stdin)));
        let pending: PendingResponses = Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, event_rx) = unbounded();
        let reader_stdin = stdin.clone();
        let reader_pending = pending.clone();
        let reader_router = router.clone();
        let spawn_result = thread::Builder::new()
            .name("nibi-kernel-reader".to_owned())
            .spawn(move || {
                read_loop(
                    stdout,
                    reader_stdin,
                    reader_pending,
                    event_tx,
                    reader_router,
                );
            });
        if let Err(error) = spawn_result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("无法启动内核读取线程：{error}"));
        }

        Ok(Arc::new(Self {
            transport: KernelTransport::Stdio {
                child: Mutex::new(Some(child)),
                stdin,
                process_job,
            },
            next_id: AtomicU64::new(0),
            pending,
            events: event_rx,
            connection_id: CONNECTION_ID.to_owned(),
            dynamic_workflow_mode: Mutex::new("alwaysOn".to_owned()),
            workspace_identity,
            remote_profile_id,
            native_cua_broker: Mutex::new(native_cua_broker),
        }))
    }

    /// 连接远端 Source Server：`POST /api/v1/rpc`（JSON-RPC 2.0 + `execute_no_redirect`）
    /// 与 `WS /api/v1/remote/ws2`（Bearer 头 + 事件流转译为 `KernelEvent`）。
    ///
    /// 注意：桌面层维持 `desktop-continuous` 语义；Bearer token 仅保留在内存中用于授权头，
    /// 严禁写入日志、错误文案或查询参数。
    pub fn connect_source_server(
        profile: &RemoteProfile,
        bearer_token: Option<String>,
        http: Arc<dyn HttpTransport>,
        router: Arc<ReverseRouter>,
    ) -> Result<Arc<Self>, String> {
        if profile.kind != RemoteTransportKind::SourceServer {
            return Err("当前档案不是 Source Server 类型".to_owned());
        }
        let rpc_url = build_source_server_rpc_url(profile)?;
        let ws_url = build_source_server_ws_url(profile)?;
        let workspace_identity = profile.workspace_identity()?;
        let normalized_token = bearer_token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());

        let mut ws_options = WsConnectOptions::new(ws_url.clone());
        if let Some(token) = normalized_token.as_deref() {
            ws_options
                .headers
                .push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        let (ws_sender, ws_rx) =
            WsClient::connect(ws_options).map_err(|error| redact_remote_text(&error))?;

        let ws_sender_slot = Arc::new(Mutex::new(Some(ws_sender)));
        let closed = Arc::new(AtomicBool::new(false));
        let pending: PendingResponses = Arc::new(Mutex::new(HashMap::new()));
        let (event_tx, event_rx) = unbounded();

        let reader_closed = closed.clone();
        let reader_pending = pending.clone();
        let reader_ws_sender = ws_sender_slot.clone();
        let spawn_result = thread::Builder::new()
            .name("nibi-source-server-ws".to_owned())
            .spawn(move || {
                source_server_ws_loop(
                    ws_rx,
                    reader_ws_sender,
                    reader_pending,
                    event_tx,
                    router,
                    reader_closed,
                );
            });
        if let Err(error) = spawn_result {
            closed.store(true, Ordering::Release);
            if let Some(sender) = ws_sender_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                sender.close();
            }
            return Err(format!(
                "无法启动 Source Server 事件线程：{}",
                redact_remote_text(&error.to_string())
            ));
        }

        Ok(Arc::new(Self {
            transport: KernelTransport::SourceServer {
                rpc_url,
                ws_url,
                bearer_token: normalized_token,
                http,
                ws_sender: ws_sender_slot,
                closed,
            },
            next_id: AtomicU64::new(0),
            pending,
            events: event_rx,
            connection_id: CONNECTION_ID.to_owned(),
            dynamic_workflow_mode: Mutex::new("alwaysOn".to_owned()),
            workspace_identity: Some(workspace_identity),
            remote_profile_id: Some(profile.id.clone()),
            native_cua_broker: Mutex::new(None),
        }))
    }

    pub fn events(&self) -> Receiver<KernelEvent> {
        self.events.clone()
    }

    #[cfg(test)]
    pub(crate) fn mock_http_client(
        http: Arc<dyn HttpTransport>,
        workspace_identity: Option<String>,
    ) -> Arc<Self> {
        let (_event_tx, event_rx) = unbounded();
        Arc::new(Self {
            transport: KernelTransport::SourceServer {
                rpc_url: "http://127.0.0.1:0/api/v1/rpc".to_owned(),
                ws_url: "ws://127.0.0.1:0/api/v1/remote/ws2".to_owned(),
                bearer_token: None,
                http,
                ws_sender: Arc::new(Mutex::new(None)),
                closed: Arc::new(AtomicBool::new(false)),
            },
            next_id: AtomicU64::new(0),
            pending: Arc::new(Mutex::new(HashMap::new())),
            events: event_rx,
            connection_id: CONNECTION_ID.to_owned(),
            dynamic_workflow_mode: Mutex::new("alwaysOn".to_owned()),
            workspace_identity,
            remote_profile_id: None,
            native_cua_broker: Mutex::new(None),
        })
    }

    #[allow(dead_code, reason = "诊断与远端隔离检查访问器")]
    pub fn workspace_identity(&self) -> Option<&str> {
        self.workspace_identity.as_deref()
    }

    #[allow(dead_code, reason = "诊断与远端连接状态访问器")]
    pub fn remote_profile_id(&self) -> Option<&str> {
        self.remote_profile_id.as_deref()
    }

    pub fn native_cua_broker_addr(&self) -> Option<std::net::SocketAddr> {
        let guard = self
            .native_cua_broker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(NativeCuaBrokerHandle::local_addr)
    }

    pub fn native_cua_broker_authority(&self) -> Option<String> {
        let guard = self
            .native_cua_broker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(|handle| handle.authority.clone())
    }

    pub fn restart_native_cua_broker(&self) -> Result<std::net::SocketAddr, String> {
        let existing_authority = {
            let guard = self
                .native_cua_broker
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.as_ref().map(|handle| handle.authority.clone())
        };
        let authority = match existing_authority {
            Some(existing) if !existing.trim().is_empty() => existing,
            _ => generate_cua_broker_authority()?,
        };
        let config = crate::cua::native_broker::NativeCuaBrokerConfig::new(authority.clone());
        let server = crate::cua::native_broker::NativeCuaBrokerServer::start_loopback(config)
            .map_err(|error| format!("启动纯 Rust 原生 CUA Broker 失败：{error}"))?;
        let addr = server.local_addr();
        let previous = {
            let mut guard = self
                .native_cua_broker
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.replace(NativeCuaBrokerHandle { server, authority })
        };
        drop(previous);
        Ok(addr)
    }

    fn scoped_workspace_key(&self, workspace: &Path) -> String {
        let path = workspace_key(workspace);
        workspace_identity_key(self.workspace_identity.as_deref(), &path)
    }

    fn scoped_workspace_ref(&self, workspace: &Path) -> Value {
        let path = workspace_key(workspace);
        let key = workspace_identity_key(self.workspace_identity.as_deref(), &path);
        let mut obj = json!({"workspacePath": path, "workspaceKey": key});
        if let Some(identity) = self
            .workspace_identity
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            obj["workspaceIdentity"] = json!(identity);
        }
        obj
    }

    pub fn set_dynamic_workflow_mode(&self, mode: &str) {
        let mode = normalize_dynamic_workflow_mode(mode);
        *self
            .dynamic_workflow_mode
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = mode.to_owned();
    }

    fn apply_dynamic_workflow_flags(&self, payload: &mut Value) {
        let mode = self
            .dynamic_workflow_mode
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if mode != "disabled" {
            payload["dynamicWorkflowEnabled"] = json!(true);
            payload["dynamicWorkflowMode"] = json!(mode);
        }
    }

    pub fn update_dynamic_workflow_policy(
        &self,
        workspace: &Path,
        mode: &str,
    ) -> Result<Value, String> {
        let mode = normalize_dynamic_workflow_mode(mode);
        let enabled = mode != "disabled";
        let mut params = json!({
            "workspace": self.scoped_workspace_ref(workspace),
            "enabled": enabled,
        });
        if enabled {
            params["mode"] = json!(mode);
        }
        self.request("workspace/updateDynamicWorkflowPolicy", params)
    }

    pub fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with_timeout(method, params, REQUEST_TIMEOUT)
    }

    /// 调用内核 JSON-RPC 方法（转发至 [`Self::request`]，供远端与 Relay 泵复用）。
    pub fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        self.request(method, params)
    }

    /// 向内核发送无 id 的通知（Stdio 写 NDJSON，SourceServer 经 WS 发送）。
    pub fn notify(&self, method: &str, params: Value) -> bool {
        match &self.transport {
            KernelTransport::Stdio { stdin, .. } => {
                write_line(stdin, &json!({"method": method, "params": params}))
            }
            KernelTransport::SourceServer {
                ws_sender, closed, ..
            } => {
                if closed.load(Ordering::Acquire) {
                    return false;
                }
                let guard = ws_sender.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(sender) = guard.as_ref() else {
                    return false;
                };
                let frame = json!({"type": "notification", "method": method, "params": params});
                sender.send_text(&frame.to_string()).is_ok()
            }
        }
    }

    /// 内核子进程 PID（资源管理器取消采样/终止保护使用；SourceServer 无本地子进程）。
    pub fn child_pid(&self) -> Option<u32> {
        match &self.transport {
            KernelTransport::Stdio { child, .. } => child
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|child| child.id()),
            KernelTransport::SourceServer { .. } => None,
        }
    }

    pub fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.request_raw(method, params, timeout)
            .map_err(|failure| failure.message(method))
    }

    fn request_raw(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RequestFailure> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        match &self.transport {
            KernelTransport::Stdio { stdin, .. } => {
                let (tx, rx) = mpsc::channel();
                self.pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id, tx);
                let message = json!({"id": id, "method": method, "params": params});
                if !write_line(stdin, &message) {
                    self.pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&id);
                    return Err(RequestFailure::Closed);
                }
                match rx.recv_timeout(timeout) {
                    Ok(Ok(result)) => Ok(result),
                    Ok(Err(message)) => Err(RequestFailure::Rpc(message)),
                    Err(_) => {
                        self.pending
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&id);
                        Err(RequestFailure::Timeout)
                    }
                }
            }
            KernelTransport::SourceServer {
                rpc_url,
                bearer_token,
                http,
                closed,
                ..
            } => {
                if closed.load(Ordering::Acquire) {
                    return Err(RequestFailure::Closed);
                }
                execute_source_server_rpc(
                    http.as_ref(),
                    rpc_url,
                    bearer_token.as_deref(),
                    id,
                    method,
                    params,
                    timeout,
                )
            }
        }
    }

    /// `runtime/capabilities`：按内核真实能力判断 worktree cwd 等协议面。
    pub fn runtime_capabilities(&self) -> Result<Value, String> {
        self.request("runtime/capabilities", json!({}))
    }

    /// `session/releaseUnderDirectory`：卸载 cwd 位于指定目录内的驻留会话。
    pub fn release_sessions_under_directory(
        &self,
        directory: &str,
    ) -> Result<ReleaseUnderDirectoryResult, String> {
        let result = self.request(
            "session/releaseUnderDirectory",
            json!({"directory": directory}),
        )?;
        let parse_ids = |key: &str| -> Vec<String> {
            result[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect()
        };
        Ok(ReleaseUnderDirectoryResult {
            released: parse_ids("released"),
            busy: parse_ids("busy"),
        })
    }

    /// `v4/commands/query`：按 commandId 查询 CLI 对命令的裁决。
    pub fn query_command_result(
        &self,
        session_id: Option<&str>,
        command_id: &str,
    ) -> Result<CommandQueryResult, String> {
        let result = self.request(
            "v4/commands/query",
            json!({
                "commands": [{
                    "sessionId": session_id,
                    "commandId": command_id,
                }]
            }),
        )?;
        let first = result["results"]
            .as_array()
            .and_then(|results| results.first())
            .ok_or_else(|| "v4/commands/query 响应缺少 results".to_owned())?;
        match &first["result"] {
            Value::String(value) if value == "unknown" => Ok(CommandQueryResult::Unknown),
            Value::Object(_) => Ok(CommandQueryResult::Ack(first["result"].clone())),
            other => Err(format!("无法识别的命令查询响应：{other}")),
        }
    }

    /// 发送任意 V4 命令并返回原始 ack（供 worktree 服务携带 Host 可信字段）。
    #[allow(clippy::too_many_arguments)]
    pub fn send_v4_command_raw(
        &self,
        command_id: &str,
        session_id: Option<&str>,
        command_type: &str,
        payload: Value,
        base_revision: Option<u64>,
        base_log_epoch: Option<&str>,
    ) -> Result<Value, String> {
        let mut command = json!({
            "commandId": command_id,
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "type": command_type,
            "payload": payload,
            "issuedAt": now_millis(),
        });
        if let Some(revision) = base_revision {
            command["baseRevision"] = json!(revision);
        }
        if let Some(epoch) = base_log_epoch {
            command["baseLogEpoch"] = json!(epoch);
        }
        self.request("v4/command", command)
    }

    pub fn list_sessions(&self, workspace: &Path) -> Result<Vec<SessionSummary>, String> {
        let result = self.request(
            "session/list",
            json!({
                "workspace": self.scoped_workspace_ref(workspace),
                "limit": 50,
            }),
        )?;
        let sessions = result
            .get("sessions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(sessions
            .iter()
            .filter_map(SessionSummary::from_value)
            .collect())
    }

    pub fn subscribe_conversation(
        &self,
        workspace: &Path,
        session_id: &str,
        base: Option<(&str, u64)>,
    ) -> Result<SubscriptionAck, String> {
        let mut params =
            subscribe_conversation_params(workspace, session_id, &self.connection_id, base);
        if self.workspace_identity.is_some() {
            params["workspace"] = self.scoped_workspace_ref(workspace);
        }
        let result = self.request("v4/conversation/subscribe", params)?;
        parse_subscription_ack(&result)
    }

    pub fn unsubscribe_conversation(
        &self,
        session_id: &str,
        subscription_id: &str,
    ) -> Result<Value, String> {
        self.request(
            "v4/conversation/unsubscribe",
            json!({
                "topic": format!("conversation/{session_id}"),
                "subscriptionId": subscription_id,
                "connectionId": self.connection_id,
            }),
        )
    }

    /// `v4/conversation/resync`：按水位续传或回快照；`base` 传 `None` 时内核一律回快照。
    pub fn resync_conversation(
        &self,
        session_id: &str,
        subscription_id: &str,
        base: Option<(&str, u64)>,
        force_snapshot: bool,
    ) -> Result<SubscriptionAck, String> {
        let mut params = json!({
            "topic": format!("conversation/{session_id}"),
            "subscriptionId": subscription_id,
            "connectionId": self.connection_id,
            "base": base.map(|(log_epoch, seq)| json!({"logEpoch": log_epoch, "seq": seq})),
        });
        if force_snapshot {
            params["forceSnapshot"] = json!(true);
        }
        let result = self.request("v4/conversation/resync", params)?;
        parse_subscription_ack(&result)
    }

    /// `v4/connection/flow`：向下游内核同步当前连接背压状态（`saturated` / `drained` / `closed`）。
    pub fn update_connection_flow(&self, params: Value) -> Result<Value, String> {
        let params = update_connection_flow_params(&self.connection_id, params)?;
        self.request("v4/connection/flow", params)
    }

    pub fn subscribe_sessions_index(&self, workspace: &Path) -> Result<SubscriptionAck, String> {
        let topic = format!("sessions-index/{}", self.scoped_workspace_key(workspace));
        let result = self.request(
            "v4/conversation/subscribe",
            json!({
                "topic": topic,
                "connectionId": self.connection_id,
                "clientMode": "desktop-continuous",
                "workspace": self.scoped_workspace_ref(workspace),
                "workflowRunDeltas": true,
                "historyFirst": true,
            }),
        )?;
        parse_subscription_ack(&result)
    }

    /// 对账：按 sessionIds 回会话是否存在/已删除（`tasks-index` 镜像清理用）。
    pub fn reconcile_sessions(
        &self,
        workspace: &Path,
        session_ids: &[String],
    ) -> Result<Vec<SessionReconcileEntry>, String> {
        let result = self.request(
            "v4/sessionsIndex/reconcile",
            json!({
                "workspaceId": self.scoped_workspace_key(workspace),
                "sessionIds": session_ids,
            }),
        )?;
        Ok(parse_reconcile_entries(&result))
    }

    pub fn send_text(
        &self,
        session_id: &str,
        text: &str,
        attachments: &[Value],
        extras: SendTextExtras<'_>,
    ) -> Result<Value, String> {
        let mut payload = json!({
            "text": text,
            "inputOrigin": "desktop",
        });
        if !attachments.is_empty() {
            payload["attachments"] = json!(attachments);
        }
        if let Some(context_id) = extras.shared_context_id {
            payload["context_refs"] = json!([{
                "kind": "shared_context_import",
                "context_id": context_id,
            }]);
        }
        if let Some(disposition) = extras.held_queue_disposition {
            payload["heldQueueDisposition"] = json!(disposition);
        }
        if let Some(ids) = extras.expected_held_queue_item_ids {
            payload["expectedHeldQueueItemIds"] = json!(ids);
        }
        if !extras.conversation_quotes.is_empty() {
            payload["conversationQuotes"] = json!(extras.conversation_quotes);
        }
        if let Some(delivery) = extras.requested_delivery {
            payload["requestedDelivery"] = json!(delivery);
        }
        if let Some(mode) = extras.mode {
            payload["mode"] = json!(mode);
        }
        if let Some(plan_enabled) = extras.plan_enabled {
            payload["planEnabled"] = json!(plan_enabled);
        }
        if let Some((provider, model, thought)) = extras.model_selection {
            payload["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        if let Some(automation_id) = extras.automation_id {
            payload["automationId"] = json!(automation_id);
        }
        if let Some(target) = extras.bot_delivery_target {
            payload["botDeliveryTarget"] = target.clone();
        }
        if let Some(tools) = extras.tool_disallowlist
            && !tools.is_empty()
        {
            payload["toolDisallowlist"] = json!(tools);
        }
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "type": "sendText",
            "payload": payload,
            "issuedAt": now_millis(),
        });
        let ack = self.request("v4/command", command)?;
        match ack["status"].as_str() {
            Some("accepted" | "duplicate" | "noop") => Ok(ack),
            Some(status) => {
                let detail = ack["message"]
                    .as_str()
                    .or_else(|| ack["reasonCode"].as_str())
                    .unwrap_or("未知原因");
                Err(format!("内核拒绝了发送（{status}）：{detail}"))
            }
            None => Err(format!("无法识别的内核响应：{ack}")),
        }
    }

    pub fn cancel_generate_text(&self, operation_id: &str) -> Result<Value, String> {
        self.request(
            "workspace/cancelGenerateText",
            json!({"operationId": operation_id}),
        )
    }

    /// 构造 `createSession` payload（不发送）；worktree 服务在注入 `sessionId/cwd/worktreeCreation`
    /// 前复用同一份字段集合，保证普通新建与 worktree 新建的 firstInput/additionalDirectories/动态工作流标志一致。
    #[allow(clippy::too_many_arguments)]
    pub fn build_create_session_payload(
        &self,
        workspace: &Path,
        first_text: &str,
        model: Option<(&str, &str, &str)>,
        attachments: &[Value],
        additional_directories: &[String],
        mode: &str,
        plan_enabled: bool,
    ) -> Value {
        let mut first_input = json!({"text": first_text});
        if !mode.trim().is_empty() {
            first_input["mode"] = json!(mode);
        }
        first_input["planEnabled"] = json!(plan_enabled);
        if let Some((provider, model, thought)) = model {
            first_input["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        if !attachments.is_empty() {
            first_input["attachments"] = json!(attachments);
        }
        let mut payload = json!({
            "workspaceId": self.scoped_workspace_key(workspace),
            "firstInput": first_input,
        });
        if !additional_directories.is_empty() {
            payload["additionalDirectories"] = json!(additional_directories);
        }
        self.apply_dynamic_workflow_flags(&mut payload);
        payload
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &self,
        workspace: &Path,
        first_text: &str,
        model: Option<(&str, &str, &str)>,
        attachments: &[Value],
        additional_directories: &[String],
        mode: &str,
        plan_enabled: bool,
    ) -> Result<String, String> {
        let payload = self.build_create_session_payload(
            workspace,
            first_text,
            model,
            attachments,
            additional_directories,
            mode,
            plan_enabled,
        );
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": null,
            "type": "createSession",
            "payload": payload,
            "issuedAt": now_millis(),
        });
        let ack = self.request("v4/command", command)?;
        match ack["status"].as_str() {
            Some("accepted" | "duplicate") => {
                let session_id = ack["result"]["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| "createSession 响应缺少 sessionId".to_owned())?;
                Ok(session_id.to_owned())
            }
            Some(status) => {
                let detail = ack["message"]
                    .as_str()
                    .or_else(|| ack["reasonCode"].as_str())
                    .unwrap_or("未知原因");
                Err(format!("内核拒绝了新建任务（{status}）：{detail}"))
            }
            None => Err(format!("无法识别的内核响应：{ack}")),
        }
    }

    pub fn create_empty_session(
        &self,
        workspace: &Path,
        additional_directories: &[String],
    ) -> Result<String, String> {
        let mut payload = json!({"workspaceId": self.scoped_workspace_key(workspace)});
        if !additional_directories.is_empty() {
            payload["additionalDirectories"] = json!(additional_directories);
        }
        self.apply_dynamic_workflow_flags(&mut payload);
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": null,
            "type": "createSession",
            "payload": payload,
            "issuedAt": now_millis(),
        });
        let ack = self.request("v4/command", command)?;
        match ack["status"].as_str() {
            Some("accepted" | "duplicate") => ack["result"]["sessionId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| "createSession 响应缺少 sessionId".to_owned()),
            Some(status) => {
                let detail = ack["message"]
                    .as_str()
                    .or_else(|| ack["reasonCode"].as_str())
                    .unwrap_or("未知原因");
                Err(format!("内核拒绝了新建空会话（{status}）：{detail}"))
            }
            None => Err(format!("无法识别的内核响应：{ack}")),
        }
    }

    pub fn create_selection_side_session(
        &self,
        parent_session_id: &str,
        first_input: Option<&str>,
    ) -> Result<String, String> {
        let mut payload = json!({});
        if let Some(text) = first_input.map(str::trim).filter(|text| !text.is_empty()) {
            payload["firstInput"] = json!({"text": text});
        }
        let ack = self.session_command(
            parent_session_id,
            "createSelectionSideSession",
            payload,
            "创建辅助对话",
        )?;
        let result = &ack["result"];
        if result["type"].as_str() != Some("createSelectionSideSession") {
            let detail = ack["message"]
                .as_str()
                .or_else(|| ack["reasonCode"].as_str())
                .unwrap_or("未知原因");
            return Err(format!("内核拒绝了创建辅助对话：{detail}"));
        }
        result["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "createSelectionSideSession 响应缺少 sessionId".to_owned())
    }

    pub fn start_saved_workflow(
        &self,
        session_id: &str,
        name: &str,
        scope: &str,
        args: Option<&Value>,
    ) -> Result<Value, String> {
        let mut payload = json!({"name": name, "scope": scope});
        if let Some(args) = args
            && args.as_object().is_some_and(|object| !object.is_empty())
        {
            payload["args"] = args.clone();
        }
        let ack = self.session_command(session_id, "startSavedWorkflow", payload, "启动工作流")?;
        let result = &ack["result"];
        if result["type"].as_str() != Some("startSavedWorkflow") {
            let detail = ack["message"]
                .as_str()
                .or_else(|| ack["reasonCode"].as_str())
                .unwrap_or("未知原因");
            return Err(format!("内核拒绝了启动工作流：{detail}"));
        }
        Ok(result.clone())
    }

    pub fn set_assistant_feedback(
        &self,
        session_id: &str,
        target: (u64, &str),
        feedback: Option<&str>,
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "baseLogEpoch": base_log_epoch,
            "type": "setAssistantFeedback",
            "payload": {
                "target": {"rowId": row_id, "entityId": entity_id},
                "feedback": feedback.map(Value::from).unwrap_or(Value::Null),
            },
            "issuedAt": now_millis(),
        });
        self.command_ack(command, "提交助手反馈")
    }

    pub fn discard_shared_context(
        &self,
        session_id: &str,
        context_id: &str,
    ) -> Result<Value, String> {
        self.session_command(
            session_id,
            "discardSharedContext",
            json!({"contextId": context_id}),
            "忽略共享上下文",
        )
    }

    pub fn stop_session(&self, session_id: &str) -> Result<Value, String> {
        self.stop_session_with_execution(session_id, None)
    }

    /// 携带快照 `activeWorks` 的 `foregroundExecutionId`，避免迟到 stop 误杀后续执行。
    pub fn stop_session_with_execution(
        &self,
        session_id: &str,
        expected_foreground_execution_id: Option<&str>,
    ) -> Result<Value, String> {
        let mut payload = json!({});
        if let Some(execution_id) = expected_foreground_execution_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            payload["expectedForegroundExecutionId"] = json!(execution_id);
        }
        self.session_command(session_id, "stop", payload, "停止任务")
    }

    pub fn rename_session(&self, session_id: &str, title: &str) -> Result<Value, String> {
        self.session_command(
            session_id,
            "renameSession",
            json!({"title": title}),
            "重命名会话",
        )
    }

    pub fn delete_session(&self, session_id: &str) -> Result<Value, String> {
        self.session_command(session_id, "deleteSession", json!({}), "删除会话")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn edit_user_query(
        &self,
        session_id: &str,
        target: (u64, &str),
        new_text: &str,
        attachments: Option<&[Value]>,
        conversation_quotes: &[Value],
        model_selection: Option<(&str, &str, &str)>,
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        let mut payload = json!({
            "target": {"rowId": row_id, "entityId": entity_id},
            "newText": new_text,
        });
        if let Some(attachments) = attachments {
            payload["attachments"] = json!(attachments);
        }
        if !conversation_quotes.is_empty() {
            payload["conversationQuotes"] = json!(conversation_quotes);
        }
        if let Some((provider, model, thought)) = model_selection {
            payload["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "baseLogEpoch": base_log_epoch,
            "type": "editUserQuery",
            "payload": payload,
            "issuedAt": now_millis(),
        });
        self.command_ack(command, "编辑重发")
    }

    pub fn fork_assistant(
        &self,
        session_id: &str,
        target: (u64, &str),
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<String, String> {
        let (row_id, entity_id) = target;
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "baseLogEpoch": base_log_epoch,
            "type": "forkAssistant",
            "payload": {"target": {"rowId": row_id, "entityId": entity_id}},
            "issuedAt": now_millis(),
        });
        let ack = self.request("v4/command", command)?;
        match ack["status"].as_str() {
            Some("accepted" | "duplicate") => ack["result"]["sessionId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| "forkAssistant 响应缺少 sessionId".to_owned()),
            Some(status) => {
                let detail = ack["message"]
                    .as_str()
                    .or_else(|| ack["reasonCode"].as_str())
                    .unwrap_or("未知原因");
                Err(format!("分叉失败（{status}）：{detail}"))
            }
            None => Err(format!("无法识别的内核响应：{ack}")),
        }
    }

    pub fn retry_turn(
        &self,
        session_id: &str,
        target: (u64, &str),
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<(), String> {
        let (row_id, entity_id) = target;
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "baseLogEpoch": base_log_epoch,
            "type": "retryTurn",
            "payload": {"target": {"rowId": row_id, "entityId": entity_id}},
            "issuedAt": now_millis(),
        });
        self.command_ack(command, "重试上一轮").map(|_| ())
    }

    pub fn compact_session(&self, session_id: &str) -> Result<Value, String> {
        self.session_command(session_id, "compact", json!({}), "压缩上下文")
    }

    pub fn conversation_file_changes(
        &self,
        session_id: &str,
        target: (u64, &str),
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        self.request(
            "v4/conversation/fileChanges",
            json!({
                "sessionId": session_id,
                "target": {"rowId": row_id, "entityId": entity_id},
                "baseRevision": base_revision,
                "baseLogEpoch": base_log_epoch,
            }),
        )
    }

    pub fn conversation_file_rewind_preview(
        &self,
        session_id: &str,
        target: (u64, &str),
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        self.request(
            "v4/conversation/fileRewindPreview",
            json!({
                "sessionId": session_id,
                "target": {"rowId": row_id, "entityId": entity_id},
                "baseRevision": base_revision,
                "baseLogEpoch": base_log_epoch,
            }),
        )
    }

    pub fn apply_file_rewind(
        &self,
        session_id: &str,
        target: (u64, &str),
        base_revision: u64,
        base_log_epoch: &str,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "baseLogEpoch": base_log_epoch,
            "type": "applyFileRewind",
            "payload": {"target": {"rowId": row_id, "entityId": entity_id}},
            "issuedAt": now_millis(),
        });
        let ack = self.command_ack(command, "回退文件")?;
        Ok(ack["result"].clone())
    }

    pub fn background_bash_output(&self, session_id: &str, work_id: &str) -> Result<Value, String> {
        self.request(
            "v4/conversation/backgroundBashOutput",
            json!({"sessionId": session_id, "workId": work_id}),
        )
    }

    pub fn session_debug(&self, session_id: &str) -> Result<Value, String> {
        self.request("session/debug", json!({"sessionId": session_id}))
    }

    pub fn child_processes(&self) -> Result<Value, String> {
        self.request("process/childProcesses", json!({}))
    }

    pub fn deletion_preview(&self, workspace: &Path, session_id: &str) -> Result<Value, String> {
        self.request(
            "v4/storage/sessionData/deletionPreview",
            json!({
                "sessionId": session_id,
                "workspace": {"workspacePath": workspace_key(workspace)},
            }),
        )
    }

    pub fn deletion_execute(
        &self,
        workspace: &Path,
        session_id: &str,
        revision: &str,
        operation_id: &str,
    ) -> Result<Value, String> {
        self.request(
            "v4/storage/sessionData/deletionExecute",
            json!({
                "sessionId": session_id,
                "workspace": {"workspacePath": workspace_key(workspace)},
                "revision": revision,
                "operationId": operation_id,
            }),
        )
    }

    pub fn storage_measure(
        &self,
        session_ids: &[String],
        workspace: &Path,
    ) -> Result<Value, String> {
        self.request(
            "v4/storage/sessionData/measure",
            json!({
                "sessionIds": session_ids,
                "directories": [{"workspacePath": workspace_key(workspace)}],
            }),
        )
    }

    pub fn storage_purge(
        &self,
        session_ids: &[String],
        directories: &[String],
    ) -> Result<Value, String> {
        let directories: Vec<Value> = directories
            .iter()
            .map(|path| json!({"workspacePath": path}))
            .collect();
        self.request(
            "v4/storage/sessionData/purge",
            json!({"sessionIds": session_ids, "directories": directories}),
        )
    }

    pub fn conversation_plans(&self, session_id: &str) -> Result<Value, String> {
        self.request("v4/conversation/plans", json!({"sessionId": session_id}))
    }

    /// `v4/conversation/workflowRuns`：查询指定会话发起的动态工作流 run 目录。
    pub fn conversation_workflow_runs(&self, session_id: &str) -> Result<Value, String> {
        self.request(
            "v4/conversation/workflowRuns",
            conversation_workflow_runs_params(session_id),
        )
    }

    pub fn workflow_run_events(
        &self,
        session_id: &str,
        run_id: &str,
        after_sequence: Option<u64>,
        limit: u64,
    ) -> Result<Value, String> {
        let mut params = json!({
            "sessionId": session_id,
            "runId": run_id,
            "limit": limit,
        });
        if let Some(after) = after_sequence {
            params["afterSequence"] = json!(after);
        }
        self.request("v4/conversation/workflowRunEvents", params)
    }

    pub fn workflow_run_artifacts(&self, session_id: &str, run_id: &str) -> Result<Value, String> {
        self.request(
            "v4/conversation/workflowRunArtifacts",
            json!({"sessionId": session_id, "runId": run_id}),
        )
    }

    pub fn workflow_run_artifact_read(
        &self,
        session_id: &str,
        run_id: &str,
        artifact_id: &str,
        version: u64,
        offset: u64,
        limit: u64,
    ) -> Result<Value, String> {
        self.request(
            "v4/conversation/workflowRunArtifactRead",
            json!({
                "sessionId": session_id,
                "runId": run_id,
                "artifactId": artifact_id,
                "version": version,
                "offset": offset,
                "limit": limit,
            }),
        )
    }

    pub fn workflow_run_artifact_data(
        &self,
        session_id: &str,
        run_id: &str,
        artifact_id: &str,
        after_sequence: Option<u64>,
        limit: u64,
        fields: Option<&[String]>,
    ) -> Result<Value, String> {
        let mut params = json!({
            "sessionId": session_id,
            "runId": run_id,
            "artifactId": artifact_id,
            "limit": limit,
        });
        if let Some(after) = after_sequence {
            params["afterSequence"] = json!(after);
        }
        if let Some(fields) = fields
            && !fields.is_empty()
        {
            params["fields"] = json!(fields);
        }
        self.request("v4/conversation/workflowRunArtifactData", params)
    }

    pub fn workflow_run_workspace(&self, session_id: &str, run_id: &str) -> Result<Value, String> {
        self.request(
            "v4/conversation/workflowRunWorkspace",
            json!({"sessionId": session_id, "runId": run_id}),
        )
    }

    pub fn workflow_run_node_result(
        &self,
        session_id: &str,
        run_id: &str,
        site_id: &str,
        ordinal: u64,
    ) -> Result<Value, String> {
        self.request(
            "v4/conversation/workflowRunNodeResult",
            json!({
                "sessionId": session_id,
                "runId": run_id,
                "siteId": site_id,
                "ordinal": ordinal,
            }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attachment_begin(
        &self,
        upload_id: &str,
        session_id: &str,
        file_name: &str,
        mime: &str,
        total_bytes: u64,
        total_chunks: u64,
        checksum: &str,
    ) -> Result<Value, String> {
        self.request(
            "v4/attachment/begin",
            json!({
                "connectionId": CONNECTION_ID,
                "uploadId": upload_id,
                "sessionId": session_id,
                "fileName": file_name,
                "mime": mime,
                "totalBytes": total_bytes,
                "totalChunks": total_chunks,
                "checksum": checksum,
            }),
        )
    }

    pub fn attachment_chunk(
        &self,
        upload_id: &str,
        session_id: &str,
        chunk_index: u64,
        data_base64: &str,
    ) -> Result<Value, String> {
        self.request(
            "v4/attachment/chunk",
            json!({
                "connectionId": CONNECTION_ID,
                "uploadId": upload_id,
                "sessionId": session_id,
                "chunkIndex": chunk_index,
                "dataBase64": data_base64,
            }),
        )
    }

    pub fn attachment_commit(&self, upload_id: &str, session_id: &str) -> Result<Value, String> {
        self.request(
            "v4/attachment/commit",
            json!({
                "connectionId": CONNECTION_ID,
                "uploadId": upload_id,
                "sessionId": session_id,
            }),
        )
    }

    pub fn attachment_abort(&self, upload_id: &str, session_id: &str) -> Result<Value, String> {
        self.request(
            "v4/attachment/abort",
            json!({
                "connectionId": CONNECTION_ID,
                "uploadId": upload_id,
                "sessionId": session_id,
            }),
        )
    }

    pub fn conversation_attachment_read(
        &self,
        session_id: &str,
        target: (u64, &str),
        attachment_index: usize,
        reference: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Value, String> {
        let (row_id, entity_id) = target;
        self.request(
            "v4/conversation/attachmentRead",
            json!({
                "sessionId": session_id,
                "ref": reference,
                "target": {"rowId": row_id, "entityId": entity_id},
                "attachmentIndex": attachment_index,
                "offset": offset,
                "limit": limit,
            }),
        )
    }

    /// `v4/attachment/read`：按 512 KiB 分块读取已授权的图片/视频/PDF/材料附件预览。
    pub fn attachment_read(
        &self,
        session_id: &str,
        reference: &str,
        target: Option<(u64, &str, usize)>,
        offset: u64,
        limit: u64,
    ) -> Result<Value, String> {
        self.request(
            "v4/attachment/read",
            attachment_read_params(session_id, reference, target, offset, limit),
        )
    }

    /// `v4/attachment/previewSource`：查询已授权媒体附件的预览源（桌面或 Web 远端回放模式）。
    pub fn attachment_preview_source(
        &self,
        session_id: &str,
        reference: &str,
        target: Option<(u64, &str, usize)>,
        client_mode: &str,
    ) -> Result<Value, String> {
        let params = attachment_preview_source_params(session_id, reference, target, client_mode)?;
        self.request("v4/attachment/previewSource", params)
    }

    /// `v4/conversation/attachmentStat`：探测已授权会话附件的元信息（MIME / 总字节 / mtime）。
    pub fn conversation_attachment_stat(
        &self,
        session_id: &str,
        target: (u64, &str),
        attachment_index: usize,
        reference: &str,
    ) -> Result<Value, String> {
        self.request(
            "v4/conversation/attachmentStat",
            conversation_attachment_stat_params(session_id, target, attachment_index, reference),
        )
    }

    pub fn pause_goal(&self, session_id: &str, base_revision: u64) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "pauseGoal",
            json!({}),
            base_revision,
            "暂停目标",
        )
    }

    pub fn resume_goal(&self, session_id: &str, base_revision: u64) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "resumeGoal",
            json!({}),
            base_revision,
            "恢复目标",
        )
    }

    pub fn send_queued_now(
        &self,
        session_id: &str,
        queue_item_id: &str,
        model_selection: Option<(&str, &str, &str)>,
        base_revision: u64,
    ) -> Result<Value, String> {
        let mut payload = json!({"queueItemId": queue_item_id});
        if let Some((provider, model, thought)) = model_selection {
            payload["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        self.cas_session_command(
            session_id,
            "sendQueuedNow",
            payload,
            base_revision,
            "立即发送队列项",
        )
    }

    pub fn delete_queue_item(
        &self,
        session_id: &str,
        queue_item_id: &str,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "deleteQueueItem",
            json!({"queueItemId": queue_item_id}),
            base_revision,
            "删除队列项",
        )
    }

    pub fn lock_queue_item_edit(
        &self,
        session_id: &str,
        queue_item_id: &str,
        editor_id: &str,
    ) -> Result<Value, String> {
        self.session_command(
            session_id,
            "lockQueueItemEdit",
            json!({"queueItemId": queue_item_id, "editorId": editor_id}),
            "锁定队列项编辑",
        )
    }

    pub fn release_queue_item_edit(
        &self,
        session_id: &str,
        queue_item_id: &str,
    ) -> Result<Value, String> {
        self.session_command(
            session_id,
            "releaseQueueItemEdit",
            json!({"queueItemId": queue_item_id}),
            "释放队列项编辑锁",
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn edit_queue_item(
        &self,
        session_id: &str,
        queue_item_id: &str,
        new_text: &str,
        editor_id: &str,
        conversation_quotes: &[Value],
        model_selection: Option<(&str, &str, &str)>,
        mode: Option<&str>,
        plan_enabled: Option<bool>,
    ) -> Result<Value, String> {
        let mut payload = json!({
            "queueItemId": queue_item_id,
            "newText": new_text,
            "editorId": editor_id,
        });
        if !conversation_quotes.is_empty() {
            payload["conversationQuotes"] = json!(conversation_quotes);
        }
        if let Some((provider, model, thought)) = model_selection {
            payload["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        if let Some(mode) = mode {
            payload["mode"] = json!(mode);
        }
        if let Some(plan_enabled) = plan_enabled {
            payload["planEnabled"] = json!(plan_enabled);
        }
        self.session_command(session_id, "editQueueItem", payload, "编辑队列项")
    }

    pub fn reorder_queue_item(
        &self,
        session_id: &str,
        queue_item_id: &str,
        before_queue_item_id: Option<&str>,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "reorderQueueItem",
            json!({
                "queueItemId": queue_item_id,
                "beforeQueueItemId": before_queue_item_id,
            }),
            base_revision,
            "调整队列顺序",
        )
    }

    pub fn set_auto_drain(
        &self,
        session_id: &str,
        auto_drain: bool,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "setAutoDrain",
            json!({"autoDrain": auto_drain}),
            base_revision,
            "切换自动发送",
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_goal_command(
        &self,
        session_id: &str,
        objective: &str,
        display_text: &str,
        held_queue_disposition: Option<&str>,
        expected_held_queue_item_ids: Option<&[String]>,
        model_selection: Option<(&str, &str, &str)>,
        mode: Option<&str>,
        plan_enabled: Option<bool>,
    ) -> Result<Value, String> {
        let mut payload = json!({"text": objective, "displayText": display_text});
        if let Some(disposition) = held_queue_disposition {
            payload["heldQueueDisposition"] = json!(disposition);
        }
        if let Some(ids) = expected_held_queue_item_ids {
            payload["expectedHeldQueueItemIds"] = json!(ids);
        }
        if let Some((provider, model, thought)) = model_selection {
            payload["modelSelection"] = json!({
                "providerId": provider,
                "modelId": model,
                "options": {"reasoningLevel": thought},
            });
        }
        if let Some(mode) = mode {
            payload["mode"] = json!(mode);
        }
        if let Some(plan_enabled) = plan_enabled {
            payload["planEnabled"] = json!(plan_enabled);
        }
        self.session_command(session_id, "sendGoalCommand", payload, "发送目标")
    }

    pub fn cancel_background_work(&self, session_id: &str, work_id: &str) -> Result<Value, String> {
        self.session_command(
            session_id,
            "cancelBackgroundWork",
            json!({"workId": work_id}),
            "取消后台任务",
        )
    }

    pub fn update_interaction_preferences(
        &self,
        workspace: &Path,
        ask_auto_resolution: bool,
    ) -> Result<Value, String> {
        self.request(
            "workspace/updateInteractionPreferences",
            json!({
                "workspace": workspace_ref(workspace),
                "preferences": {
                    "askUserQuestionAutoResolutionEnabled": ask_auto_resolution,
                },
            }),
        )
    }

    pub fn update_model_io_preferences(
        &self,
        workspace: &Path,
        full_retention_enabled: bool,
    ) -> Result<Value, String> {
        self.request(
            "workspace/updateModelIoPreferences",
            json!({
                "workspace": workspace_ref(workspace),
                "preferences": {
                    "fullRetentionEnabled": full_retention_enabled,
                },
            }),
        )
    }

    pub fn conversation_usage(&self, session_id: &str) -> Result<Value, String> {
        self.request("v4/conversation/usage", json!({"sessionId": session_id}))
    }

    pub fn list_subagents(
        &self,
        session_id: &str,
        ended_limit: u64,
        ended_cursor: Option<&str>,
    ) -> Result<Value, String> {
        let mut params = json!({"sessionId": session_id, "endedLimit": ended_limit});
        if let Some(cursor) = ended_cursor {
            params["endedCursor"] = json!(cursor);
        }
        self.request("session/subagents", params)
    }

    pub fn usage_stats(&self, range: &str) -> Result<Value, String> {
        self.request("v4/usage/stats", json!({"range": range}))
    }

    pub fn rows_range(
        &self,
        session_id: &str,
        before_row_id: Option<u64>,
        limit: u64,
    ) -> Result<Value, String> {
        let mut params = json!({
            "sessionId": session_id,
            "clientMode": "desktop-continuous",
            "limit": limit,
        });
        if let Some(before_row_id) = before_row_id {
            params["beforeRowId"] = json!(before_row_id);
        }
        self.request("v4/conversation/rowsRange", params)
    }

    pub fn generate_text(
        &self,
        workspace: &Path,
        selection: (&str, &str, Option<&str>),
        prompt: &str,
        query_source: &str,
        operation_id: &str,
        session_id: Option<&str>,
    ) -> Result<String, String> {
        let params = generate_text_params(
            workspace,
            selection,
            prompt,
            query_source,
            operation_id,
            session_id,
        );
        let result = match self.request_raw("workspace/generateText", params, GENERATE_TEXT_TIMEOUT)
        {
            Ok(result) => result,
            Err(RequestFailure::Timeout) => {
                // 本地先超时不能只报失败：内核侧任务还在跑，必须尽力取消并释放 operationId。
                let _ = self.request_with_timeout(
                    "workspace/cancelGenerateText",
                    json!({"operationId": operation_id}),
                    CANCEL_REQUEST_TIMEOUT,
                );
                return Err(format!(
                    "生成文本超时（{} 秒），已请求内核取消",
                    GENERATE_TEXT_TIMEOUT.as_secs()
                ));
            }
            Err(failure) => return Err(failure.message("workspace/generateText")),
        };
        let text = result["text"].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            return Err("模型返回了空的文本结果。".to_owned());
        }
        Ok(text.to_owned())
    }

    /// `session/lifecycle/getState`：只读观察运行实例状态，不隐式启动。
    pub fn session_lifecycle_state(&self, session_id: &str) -> Result<LifecycleSnapshot, String> {
        let value = self.request(
            "session/lifecycle/getState",
            json!({"sessionId": session_id}),
        )?;
        let snapshot = LifecycleSnapshot::parse(&value)
            .ok_or_else(|| format!("会话生命周期响应无效：{value}"))?;
        if snapshot.session_id != session_id {
            return Err(format!(
                "会话生命周期响应会话不匹配：期望 {session_id}，实际 {}",
                snapshot.session_id
            ));
        }
        Ok(snapshot)
    }

    /// `session/lifecycle/ensureReady`：幂等加载运行实例（内核按持久记录定位 workspace，
    /// 协议能力 `sessionLifecycleWorkspace=false`，不随请求携带 workspace）。
    pub fn ensure_session_ready(&self, session_id: &str) -> Result<(), String> {
        let value = self.request_with_timeout(
            "session/lifecycle/ensureReady",
            json!({"sessionId": session_id}),
            LIFECYCLE_TIMEOUT,
        )?;
        expect_lifecycle_completed("加载会话运行实例", &value)
    }

    /// `session/lifecycle/stop`：幂等释放运行实例；不删持久会话与历史。
    pub fn stop_session_runtime(&self, session_id: &str) -> Result<(), String> {
        let value = self.request_with_timeout(
            "session/lifecycle/stop",
            json!({"sessionId": session_id}),
            LIFECYCLE_TIMEOUT,
        )?;
        expect_lifecycle_completed("释放会话运行实例", &value)
    }

    /// `session/lifecycle/restart`：原子 stop → ensureReady。
    pub fn restart_session_lifecycle(&self, session_id: &str) -> Result<(), String> {
        let value = self.request_with_timeout(
            "session/lifecycle/restart",
            json!({"sessionId": session_id}),
            LIFECYCLE_TIMEOUT,
        )?;
        expect_lifecycle_completed("重启会话", &value)
    }

    pub fn read_workspace_presentation(&self, workspace: &Path) -> Result<Value, String> {
        self.request(
            "workspace/readPresentation",
            json!({"workspace": workspace_ref(workspace)}),
        )
    }

    pub fn list_workflows(&self, workspace: &Path, scope: &str) -> Result<Value, String> {
        self.request(
            "workflows/list",
            json!({"workspace": workspace_ref(workspace), "scope": scope}),
        )
    }

    pub fn save_workflow_from_run(
        &self,
        workspace: &Path,
        run_id: &str,
        name: &str,
        description: &str,
        scope: &str,
        overwrite: bool,
    ) -> Result<Value, String> {
        let mut params = json!({
            "workspace": workspace_ref(workspace),
            "runId": run_id,
            "name": name,
            "meta": {"description": description},
            "scope": scope,
        });
        if overwrite {
            params["overwrite"] = json!(true);
        }
        self.request("workflows/save", params)
    }

    pub fn resume_workflow_run(
        &self,
        session_id: &str,
        work_id: &str,
        name: Option<&str>,
    ) -> Result<Value, String> {
        let mut payload = json!({"workId": work_id});
        if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
            payload["name"] = json!(name);
        }
        self.session_command(session_id, "resumeWorkflowRun", payload, "恢复工作流运行")
    }

    pub fn amend_workflow_run_settings(
        &self,
        session_id: &str,
        work_id: &str,
        subagent_model: Option<&Value>,
        max_concurrency: Option<&Value>,
    ) -> Result<Value, String> {
        let mut payload = json!({"workId": work_id});
        if let Some(model) = subagent_model {
            payload["subagentModel"] = model.clone();
        }
        if let Some(concurrency) = max_concurrency {
            payload["maxConcurrency"] = concurrency.clone();
        }
        let ack = self.session_command(
            session_id,
            "amendWorkflowRunSettings",
            payload,
            "配置工作流运行",
        )?;
        let result = &ack["result"];
        if result["type"].as_str() != Some("amendWorkflowRunSettings") {
            let detail = ack["message"]
                .as_str()
                .or_else(|| ack["reasonCode"].as_str())
                .unwrap_or("未知原因");
            return Err(format!("内核拒绝了配置工作流运行：{detail}"));
        }
        Ok(result.clone())
    }

    pub fn list_workflow_runs(
        &self,
        workspace: &Path,
        scope: &str,
        limit: u64,
    ) -> Result<Value, String> {
        self.request(
            "workflows/runs",
            json!({
                "workspace": workspace_ref(workspace),
                "scope": scope,
                "limit": limit,
            }),
        )
    }

    pub fn get_workflow(&self, workspace: &Path, name: &str, scope: &str) -> Result<Value, String> {
        self.request(
            "workflows/get",
            json!({
                "workspace": workspace_ref(workspace),
                "name": name,
                "scope": scope,
            }),
        )
    }

    pub fn delete_workflow(
        &self,
        workspace: &Path,
        name: &str,
        scope: &str,
    ) -> Result<Value, String> {
        self.request(
            "workflows/delete",
            json!({
                "workspace": workspace_ref(workspace),
                "name": name,
                "scope": scope,
            }),
        )
    }

    pub fn update_workflow_meta(
        &self,
        workspace: &Path,
        name: &str,
        meta: &Value,
        scope: &str,
    ) -> Result<Value, String> {
        self.request(
            "workflows/updateMeta",
            json!({
                "workspace": workspace_ref(workspace),
                "name": name,
                "meta": meta,
                "scope": scope,
            }),
        )
    }

    pub fn move_workflow(&self, workspace: &Path, name: &str) -> Result<Value, String> {
        self.request(
            "workflows/move",
            json!({
                "workspace": workspace_ref(workspace),
                "name": name,
            }),
        )
    }

    /// `workflows/forRun`：根据 runId 推导对应的已保存工作流。
    pub fn workflow_for_run(&self, workspace: &Path, run_id: &str) -> Result<Value, String> {
        let params = workflow_for_run_params(self.scoped_workspace_ref(workspace), run_id)?;
        self.request("workflows/forRun", params)
    }

    pub fn test_model_connectivity(
        &self,
        workspace: &Path,
        provider_id: &str,
        model_id: &str,
    ) -> Result<Value, String> {
        self.request(
            "provider/testModelConnectivity",
            json!({
                "workspace": workspace_ref(workspace),
                "selection": {"providerId": provider_id, "modelId": model_id},
            }),
        )
    }

    /// `provider/updateAccountConfig`：向内核同步无 Secret 的账户 Provider 覆盖配置。
    pub fn update_provider_account_config(
        &self,
        revision: u64,
        providers: &Value,
    ) -> Result<Value, String> {
        let params = update_provider_account_config_params(revision, providers)?;
        self.request("provider/updateAccountConfig", params)
    }

    /// `provider/refreshRegistry`：通知内核重新读取本地配置并刷新 Provider 注册表。
    pub fn refresh_provider_registry(&self) -> Result<Value, String> {
        self.request(
            "provider/refreshRegistry",
            refresh_provider_registry_params(),
        )
    }

    pub fn mcp_list(&self, workspace: &Path, connect: bool) -> Result<Value, String> {
        self.request(
            "mcp/list",
            json!({
                "workspace": workspace_ref(workspace),
                "mode": if connect { "connect" } else { "status" },
            }),
        )
    }

    /// 插件 `nibi.sessions.read` 能力的只读载荷：只暴露协议承诺的会话元数据。
    pub fn plugin_sessions_metadata(
        &self,
        workspace: &Path,
        limit: Option<u32>,
    ) -> Result<Value, String> {
        let limit = limit.unwrap_or(50).clamp(1, 100);
        let result = self.request(
            "session/list",
            json!({
                "workspace": workspace_ref(workspace),
                "limit": limit,
            }),
        )?;
        Ok(plugin_sessions_metadata_value(&result))
    }

    pub fn plugin_reference_catalog(
        &self,
        workspace: &Path,
        session_id: Option<&str>,
    ) -> Result<Value, String> {
        let mut params = json!({"workspace": workspace_ref(workspace)});
        if let Some(session_id) = session_id {
            params["sessionId"] = json!(session_id);
        }
        self.request("plugins/referenceCatalogWithCategory", params)
    }

    /// `plugins/referenceCatalog`：基础插件引用目录（不含 `category` 扩展字段）。
    pub fn plugin_reference_catalog_basic(
        &self,
        workspace: &Path,
        session_id: Option<&str>,
    ) -> Result<Value, String> {
        let params =
            plugin_reference_catalog_params(self.scoped_workspace_ref(workspace), session_id);
        self.request("plugins/referenceCatalog", params)
    }

    /// `plugins/resolveSuggestedReference`：安装前可信解析官方推荐插件引用。
    pub fn resolve_suggested_plugin_reference(
        &self,
        workspace: &Path,
        params: Value,
    ) -> Result<Value, String> {
        let params = resolve_suggested_plugin_reference_params(
            self.scoped_workspace_ref(workspace),
            params,
        )?;
        self.request("plugins/resolveSuggestedReference", params)
    }

    pub fn skill_reference_catalog(
        &self,
        workspace: &Path,
        session_id: Option<&str>,
    ) -> Result<Value, String> {
        let mut params = json!({"workspace": workspace_ref(workspace)});
        if let Some(session_id) = session_id {
            params["sessionId"] = json!(session_id);
        }
        self.request("skills/referenceCatalog", params)
    }

    pub fn resolve_interaction(
        &self,
        session_id: &str,
        interaction_id: &str,
        answer: Value,
    ) -> Result<Value, String> {
        self.session_command(
            session_id,
            "resolveInteraction",
            json!({"interactionId": interaction_id, "answer": answer}),
            "提交交互应答",
        )
    }

    pub fn snooze_interaction_auto_resolution(
        &self,
        session_id: &str,
        interaction_id: &str,
    ) -> Result<Value, String> {
        self.session_command(
            session_id,
            "snoozeInteractionAutoResolution",
            json!({"interactionId": interaction_id}),
            "暂停自动结束",
        )
    }

    pub fn switch_collaboration_mode(
        &self,
        session_id: &str,
        mode: &str,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "switchCollaborationMode",
            json!({"mode": mode}),
            base_revision,
            "切换模式",
        )
    }

    pub fn set_followup_mode(
        &self,
        session_id: &str,
        mode: &str,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "setFollowupMode",
            json!({"mode": mode}),
            base_revision,
            "切换跟进方式",
        )
    }

    pub fn switch_model_config(
        &self,
        session_id: &str,
        provider: &str,
        model: &str,
        thought: &str,
        base_revision: u64,
    ) -> Result<Value, String> {
        self.cas_session_command(
            session_id,
            "switchModelConfig",
            json!({"provider": provider, "model": model, "thought": thought}),
            base_revision,
            "切换模型",
        )
    }

    fn cas_session_command(
        &self,
        session_id: &str,
        kind: &str,
        payload: Value,
        base_revision: u64,
        action: &str,
    ) -> Result<Value, String> {
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "baseRevision": base_revision,
            "type": kind,
            "payload": payload,
            "issuedAt": now_millis(),
        });
        self.command_ack(command, action)
    }

    pub fn workspace_hook_command(
        &self,
        session_id: &str,
        kind: &str,
        payload: Value,
    ) -> Result<Value, String> {
        self.session_command(session_id, kind, payload, "工作区 Hook 审核")
    }

    /// `workspace/hooks/trustGrant`：设置页无会话上下文时的工作区钩子预信任授权。
    pub fn grant_workspace_hook_trust(
        &self,
        workspace: &Path,
        extra: Option<&Value>,
    ) -> Result<Value, String> {
        let params =
            grant_workspace_hook_trust_params(self.scoped_workspace_ref(workspace), extra)?;
        self.request("workspace/hooks/trustGrant", params)
    }

    fn session_command(
        &self,
        session_id: &str,
        kind: &str,
        payload: Value,
        action: &str,
    ) -> Result<Value, String> {
        let command = json!({
            "commandId": fresh_command_id(),
            "clientId": CLIENT_ID,
            "sessionId": session_id,
            "type": kind,
            "payload": payload,
            "issuedAt": now_millis(),
        });
        self.command_ack(command, action)
    }

    fn command_ack(&self, command: Value, action: &str) -> Result<Value, String> {
        let ack = self.request("v4/command", command)?;
        match ack["status"].as_str() {
            Some("accepted" | "duplicate" | "noop") => Ok(ack),
            Some(status) => {
                let detail = ack["message"]
                    .as_str()
                    .or_else(|| ack["reasonCode"].as_str())
                    .unwrap_or("未知原因");
                Err(format!("{action}被拒（{status}）：{detail}"))
            }
            None => Err(format!("无法识别的内核响应：{ack}")),
        }
    }
}

impl Drop for KernelClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl KernelClient {
    pub fn shutdown(&self) {
        match &self.transport {
            KernelTransport::Stdio { child, stdin, .. } => {
                drop(stdin.lock().unwrap_or_else(PoisonError::into_inner).take());
                if let Some(mut child) = child.lock().unwrap_or_else(PoisonError::into_inner).take()
                {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            KernelTransport::SourceServer {
                ws_sender, closed, ..
            } => {
                closed.store(true, Ordering::Release);
                if let Some(sender) = ws_sender
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    sender.close();
                }
                let waiting: Vec<_> = self
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain()
                    .map(|(_, sender)| sender)
                    .collect();
                for sender in waiting {
                    let _ = sender.send(Err("Source Server 连接已关闭".to_owned()));
                }
            }
        }
    }

    /// 优雅关闭：Stdio 关闭 stdin 等待内核自行退出（超时强杀）；SourceServer 关闭 WS 连接并停止读取线程。
    pub fn shutdown_gracefully(&self, grace: Duration) {
        match &self.transport {
            KernelTransport::Stdio { child, stdin, .. } => {
                drop(stdin.lock().unwrap_or_else(PoisonError::into_inner).take());
                let Some(mut child) = child.lock().unwrap_or_else(PoisonError::into_inner).take()
                else {
                    return;
                };
                let deadline = Instant::now() + grace;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => return,
                        Ok(None) => {}
                        Err(_) => break,
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            KernelTransport::SourceServer { .. } => self.shutdown(),
        }
    }
}

pub fn default_workspace() -> PathBuf {
    let raw = std::env::var_os("NIBI_WORKSPACE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if cwd.file_name().and_then(|name| name.to_str()) == Some("nibi-desktop-gpui")
                && let Some(root) = cwd.parent().and_then(Path::parent)
            {
                return root.to_path_buf();
            }
            cwd
        });
    std::path::absolute(&raw).unwrap_or(raw)
}

fn workspace_key(workspace: &Path) -> String {
    workspace.to_string_lossy().into_owned()
}

fn normalize_dynamic_workflow_mode(mode: &str) -> &str {
    match mode {
        "disabled" | "onDemand" | "alwaysOn" => mode,
        _ => "alwaysOn",
    }
}

fn plugin_sessions_metadata_value(result: &Value) -> Value {
    let sessions = result
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Value::Array(
        sessions
            .iter()
            .filter_map(|session| {
                let id = session
                    .get("sessionId")
                    .or_else(|| session.get("id"))
                    .and_then(Value::as_str)?;
                let parent_id = session
                    .get("parentSessionId")
                    .or_else(|| session.get("parentId"))
                    .and_then(Value::as_str);
                let title = session.get("title").and_then(Value::as_str).unwrap_or("");
                let created_at = session.get("createdAt").and_then(Value::as_u64);
                let updated_at = session
                    .get("updatedAt")
                    .or_else(|| session.get("lastActivityAt"))
                    .and_then(Value::as_u64)
                    .or(created_at);
                Some(json!({
                    "id": id,
                    "parentId": parent_id,
                    "title": title,
                    "createdAt": created_at,
                    "updatedAt": updated_at,
                }))
            })
            .collect(),
    )
}

fn workspace_ref(workspace: &Path) -> Value {
    let path = workspace_key(workspace);
    json!({"workspacePath": path, "workspaceKey": path})
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn fresh_command_id() -> String {
    static COMMAND_SEQ: AtomicU64 = AtomicU64::new(0);
    let sequence = COMMAND_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("gpui-{}-{sequence}", now_millis())
}

/// 运行 `nibi-rs provider …` 子命令（只走本机文件，不出网）。API Key 只经 stdin 传递，不进参数。
pub(crate) fn run_provider_cli(args: &[&str], stdin_line: Option<&str>) -> Result<String, String> {
    let binary = find_kernel_binary();
    let mut command = Command::new(&binary);
    crate::paths::apply_child_env(&mut command);
    command.arg("provider").args(args);
    command.stdin(if stdin_line.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::platform::hide_console(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 provider CLI 失败：{error}"))?;
    if let Some(line) = stdin_line
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .map_err(|error| format!("写入 provider CLI 标准输入失败：{error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 provider CLI 失败：{error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr
            .trim()
            .strip_prefix("Error:")
            .unwrap_or(stderr.trim())
            .trim();
        Err(if message.is_empty() {
            format!("provider CLI 退出状态：{}", output.status)
        } else {
            message.to_owned()
        })
    }
}

#[allow(dead_code)]
pub(crate) fn start_login_process() -> Result<LoginProcess, String> {
    let binary = find_kernel_binary();
    let mut command = Command::new(&binary);
    crate::paths::apply_child_env(&mut command);
    command.args(["login", "--no-browser", "--json"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::hide_console(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动登录进程失败（{}）：{error}", binary.display()))?;
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        return Err("登录进程 stderr 不可用".to_owned());
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("登录进程 stdout 不可用".to_owned());
    };

    let (event_tx, event_rx) = unbounded();
    let stderr_log = Arc::new(Mutex::new(String::new()));
    let log_for_stderr = stderr_log.clone();
    let prompt_tx = event_tx.clone();
    let stderr_thread = thread::Builder::new()
        .name("nibi-login-stderr".to_owned())
        .spawn(move || {
            let reader = BufReader::new(stderr);
            let mut last_url: Option<String> = None;
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                {
                    let mut log = log_for_stderr
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if log.len() < 8192 {
                        log.push_str(trimmed);
                        log.push('\n');
                    }
                }
                if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                    last_url = Some(trimmed.to_owned());
                } else if let Some(code) = trimmed.strip_prefix("Code:") {
                    let code = code.trim();
                    if !code.is_empty()
                        && let Some(url) = last_url.clone()
                    {
                        let _ = prompt_tx.try_send(LoginEvent::Prompt {
                            url,
                            code: code.to_owned(),
                        });
                    }
                }
            }
        });
    if let Err(error) = stderr_thread {
        let _ = child.kill();
        return Err(format!("无法启动登录读取线程：{error}"));
    }

    let child_handle = Arc::new(Mutex::new(Some(child)));
    let wait_child = child_handle.clone();
    let wait_tx = event_tx;
    let wait_thread = thread::Builder::new()
        .name("nibi-login-wait".to_owned())
        .spawn(move || {
            let mut stdout_text = String::new();
            let mut stdout = stdout;
            let _ = stdout.read_to_string(&mut stdout_text);
            let status = loop {
                let result = {
                    let mut guard = wait_child.lock().unwrap_or_else(PoisonError::into_inner);
                    match guard.as_mut() {
                        Some(child) => child.try_wait(),
                        None => break None,
                    }
                };
                match result {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) => thread::sleep(Duration::from_millis(100)),
                    Err(error) => {
                        let _ = wait_tx.try_send(LoginEvent::Finished(Err(format!(
                            "等待登录进程失败：{error}"
                        ))));
                        return;
                    }
                }
            };
            let Some(status) = status else {
                return;
            };
            let outcome = if status.success() {
                Ok(stdout_text.trim().to_owned())
            } else {
                let log = stderr_log
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                let lines: Vec<&str> = log
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect();
                let message = lines
                    .iter()
                    .rev()
                    .find_map(|line| line.strip_prefix("Error:"))
                    .map(str::trim)
                    .or_else(|| lines.last().copied())
                    .unwrap_or("");
                Err(if message.is_empty() {
                    format!("登录进程退出状态：{status}")
                } else {
                    message.to_owned()
                })
            };
            let _ = wait_tx.try_send(LoginEvent::Finished(outcome));
        });
    if let Err(error) = wait_thread {
        if let Some(mut child) = child_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        return Err(format!("无法启动登录等待线程：{error}"));
    }
    Ok(LoginProcess {
        child: child_handle,
        events: event_rx,
    })
}

#[allow(dead_code)]
pub(crate) fn logout_nibi_cli() -> Result<String, String> {
    let binary = find_kernel_binary();
    let mut command = Command::new(&binary);
    crate::paths::apply_child_env(&mut command);
    command.args(["logout", "--json"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::hide_console(&mut command);
    let output = command
        .output()
        .map_err(|error| format!("启动退出登录失败：{error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr
            .trim()
            .strip_prefix("Error:")
            .unwrap_or(stderr.trim())
            .trim();
        Err(if message.is_empty() {
            format!("退出登录进程退出状态：{}", output.status)
        } else {
            message.to_owned()
        })
    }
}

fn kernel_executable_name() -> &'static str {
    if cfg!(windows) {
        "nibi-rs.exe"
    } else {
        "nibi-rs"
    }
}

/// 发布/随包布局：`<exe 目录>/resources/rust-kernel/nibi-rs[.exe]`
/// （macOS 额外检查 `.app/Contents/Resources/rust-kernel`）。
pub(crate) fn bundled_kernel_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    let name = kernel_executable_name();
    let bundled = exe_dir.join("resources").join("rust-kernel").join(name);
    #[cfg(not(target_os = "macos"))]
    {
        vec![bundled]
    }
    #[cfg(target_os = "macos")]
    {
        vec![
            bundled,
            exe_dir
                .join("..")
                .join("Resources")
                .join("rust-kernel")
                .join(name),
        ]
    }
}

fn find_kernel_binary() -> PathBuf {
    let configured = std::env::var_os("NIBI_KERNEL_BIN");
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    resolve_kernel_binary(configured.as_deref(), exe_dir.as_deref(), cwd.as_deref())
}

/// 优先级：`NIBI_KERNEL_BIN` → 随包 `resources/rust-kernel` → 源码树 `kernel/target/{release,debug}` → PATH。
fn resolve_kernel_binary(
    configured: Option<&std::ffi::OsStr>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> PathBuf {
    if let Some(configured) = configured.filter(|value| !value.is_empty()) {
        return PathBuf::from(configured);
    }
    if let Some(dir) = exe_dir {
        for candidate in bundled_kernel_candidates(dir) {
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let name = kernel_executable_name();
    for root in search_roots(cwd, exe_dir) {
        for profile in ["release", "debug"] {
            let candidate = root.join("kernel").join("target").join(profile).join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(name)
}

fn search_roots(cwd: Option<&Path>, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(cwd) = cwd {
        roots.extend(cwd.ancestors().map(Path::to_path_buf));
    }
    if let Some(exe_dir) = exe_dir {
        roots.extend(exe_dir.ancestors().map(Path::to_path_buf));
    }
    roots
}

fn write_line(stdin: &Mutex<Option<ChildStdin>>, message: &Value) -> bool {
    let mut guard = stdin.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(stream) = guard.as_mut() else {
        return false;
    };
    let mut line = message.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).is_ok() && stream.flush().is_ok()
}

struct Fragments {
    parts: Vec<Option<Vec<u8>>>,
    received: usize,
}

fn read_stderr_loop(stderr: impl Read, redact_remote: bool) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        if redact_remote {
            crate::logging::kernel_stderr_line(&redact_remote_text(&line));
        } else {
            crate::logging::kernel_stderr_line(&line);
        }
    }
}

fn redact_bearer(text: &str, bearer_token: Option<&str>) -> String {
    let mut out = redact_remote_text(text);
    if let Some(token) = bearer_token
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        out = out.replace(token, crate::logging::REDACTED);
    }
    out
}

fn execute_source_server_rpc(
    http: &dyn HttpTransport,
    rpc_url: &str,
    bearer_token: Option<&str>,
    id: u64,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, RequestFailure> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let mut request =
        HttpRequest::post_json(rpc_url.to_owned(), &body).timeout(timeout.as_secs().max(1));
    if let Some(token) = bearer_token
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = http
        .execute_no_redirect(&request)
        .map_err(|error| RequestFailure::Rpc(redact_bearer(&error, bearer_token)))?;
    if response.status == 401 {
        return Err(RequestFailure::Rpc(
            "Source Server 鉴权失败（HTTP 401）".to_owned(),
        ));
    }
    if response.status == 429 {
        return Err(RequestFailure::Rpc(
            "Source Server 请求被限流（HTTP 429）".to_owned(),
        ));
    }
    if (300..400).contains(&response.status) {
        return Err(RequestFailure::Rpc(format!(
            "Source Server 返回重定向（HTTP {}），已按安全策略拒绝跟随",
            response.status
        )));
    }
    let payload = response
        .json()
        .map_err(|error| RequestFailure::Rpc(redact_bearer(&error, bearer_token)))?;
    if let Some(error) = payload.get("error").filter(|value| !value.is_null()) {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(RequestFailure::Rpc(format!(
            "{} ({code})",
            redact_bearer(text, bearer_token)
        )));
    }
    if !(200..300).contains(&response.status) {
        return Err(RequestFailure::Rpc(format!(
            "Source Server RPC 返回异常状态码 HTTP {}",
            response.status
        )));
    }
    payload
        .get("result")
        .cloned()
        .ok_or_else(|| RequestFailure::Rpc("Source Server RPC 响应缺少 result 字段".to_owned()))
}

#[derive(Default)]
struct SourceServerWsCursor {
    log_epoch: Option<String>,
    last_seq: u64,
}

fn source_server_ws_loop(
    ws_rx: Receiver<WsInbound>,
    ws_sender: Arc<Mutex<Option<WsSender>>>,
    pending: PendingResponses,
    event_tx: Sender<KernelEvent>,
    router: Arc<ReverseRouter>,
    closed: Arc<AtomicBool>,
) {
    let mut fragments = HashMap::new();
    let mut cursor = SourceServerWsCursor::default();
    let mut exit_reason = "Source Server 连接已断开".to_owned();
    while let Ok(inbound) = ws_rx.recv_blocking() {
        if closed.load(Ordering::Acquire) {
            exit_reason = "Source Server 连接已关闭".to_owned();
            break;
        }
        match inbound {
            WsInbound::Text(text) => {
                handle_source_server_ws_message(
                    &text,
                    &ws_sender,
                    &pending,
                    &event_tx,
                    &mut fragments,
                    &router,
                    &mut cursor,
                );
            }
            WsInbound::Binary(_) | WsInbound::Pong(_) => {}
            WsInbound::Closed { code, reason } => {
                let safe_reason = redact_remote_text(reason.trim());
                exit_reason = match (code, safe_reason.is_empty()) {
                    (Some(code), false) => {
                        format!("Source Server 连接已关闭（{code}）：{safe_reason}")
                    }
                    (Some(code), true) => format!("Source Server 连接已关闭（{code}）"),
                    (None, false) => format!("Source Server 连接已关闭：{safe_reason}"),
                    (None, true) => "Source Server 连接已关闭".to_owned(),
                };
                break;
            }
            WsInbound::Error(err) => {
                exit_reason = format!("Source Server WS 连接异常：{}", redact_remote_text(&err));
                break;
            }
        }
    }
    closed.store(true, Ordering::Release);
    if let Some(sender) = ws_sender
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        sender.close();
    }
    let waiting: Vec<_> = pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    for sender in waiting {
        let _ = sender.send(Err("Source Server 连接已关闭".to_owned()));
    }
    let _ = event_tx.try_send(KernelEvent::Exited(exit_reason));
}

fn handle_source_server_ws_message(
    raw: &str,
    ws_sender: &Arc<Mutex<Option<WsSender>>>,
    pending: &PendingResponses,
    event_tx: &Sender<KernelEvent>,
    fragments: &mut HashMap<String, Fragments>,
    router: &Arc<ReverseRouter>,
    cursor: &mut SourceServerWsCursor,
) {
    let Ok(message) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    match message.get("type").and_then(Value::as_str) {
        Some("welcome" | "resume-ack" | "replay-reset") => {
            if let Some(epoch) = message
                .get("logEpoch")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                cursor.log_epoch = Some(epoch.to_owned());
            }
            if message.get("reset").and_then(Value::as_bool) == Some(true) {
                cursor.last_seq = 0;
            } else if message.get("replayedCount").and_then(Value::as_u64) == Some(0)
                && let Some(latest) = message.get("latestSeq").and_then(Value::as_u64)
            {
                cursor.last_seq = cursor.last_seq.max(latest);
            }
        }
        Some("event") => {
            if let Some(epoch) = message
                .get("logEpoch")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                cursor.log_epoch = Some(epoch.to_owned());
            }
            if let Some(seq) = message.get("seq").and_then(Value::as_u64) {
                cursor.last_seq = cursor.last_seq.max(seq);
            }
            let kind = message
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let payload = message.get("payload").cloned().unwrap_or(Value::Null);
            handle_source_server_event(event_tx, fragments, router, kind, &payload);
        }
        Some("rpc-result") => {
            if let Some(id) = message.get("id") {
                resolve_response(pending, id, &message);
            }
        }
        Some("ping") => {
            if let Some(sender) = ws_sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                let _ = sender.send_text(&json!({"type": "pong"}).to_string());
            }
        }
        Some("pong") => {}
        Some("error") => {
            let detail = message
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Source Server WS 错误");
            crate::logging::warn("kernel", &redact_remote_text(detail));
        }
        Some(_) => {}
        None => {
            let method = message.get("method").and_then(Value::as_str);
            let id = message.get("id");
            match (method, id) {
                (Some(method), Some(id)) => {
                    let params = message.get("params").cloned().unwrap_or(Value::Null);
                    let responder = make_ws_reverse_responder(ws_sender.clone());
                    router.dispatch(id.clone(), method, &params, responder);
                }
                (Some(method), None) => {
                    let params = message.get("params").cloned().unwrap_or(Value::Null);
                    if !router.handle_notification(method, &params) {
                        handle_notification(event_tx, fragments, method, &params);
                    }
                }
                (None, Some(id)) => resolve_response(pending, id, &message),
                (None, None) => {}
            }
        }
    }
}

fn handle_source_server_event(
    event_tx: &Sender<KernelEvent>,
    fragments: &mut HashMap<String, Fragments>,
    router: &Arc<ReverseRouter>,
    kind: &str,
    payload: &Value,
) {
    if kind.is_empty() {
        return;
    }
    if router.handle_notification(kind, payload) {
        return;
    }
    match kind {
        "startup/storageState"
        | "session/lifecycle/changed"
        | "computer-use/operation-event"
        | "v4/cua/permission-observation"
        | "v4/telemetry/event"
        | "v4/telemetry/local-ttft"
        | "process/resourceSample"
        | "process/networkRequests"
        | "process/toolExecResource"
        | "process/mcpTelemetry"
        | "process/mcpResourceSamples" => {
            handle_notification(event_tx, fragments, kind, payload);
        }
        "v4/conversation/frame" | "frame" | "conversation/frame" => {
            if matches!(
                payload.get("kind").and_then(Value::as_str),
                Some("complete" | "fragment")
            ) {
                handle_wire_frame(event_tx, fragments, payload);
            } else if payload.get("topic").and_then(Value::as_str).is_some() {
                emit_frame(event_tx, payload);
            }
        }
        other => {
            if payload.get("topic").and_then(Value::as_str).is_some()
                && payload.get("payload").is_some()
            {
                emit_frame(event_tx, payload);
            } else {
                let _ = event_tx.try_send(KernelEvent::Telemetry {
                    method: other.to_owned(),
                    payload: payload.clone(),
                });
            }
        }
    }
}

fn make_ws_reverse_responder(ws_sender: Arc<Mutex<Option<WsSender>>>) -> Responder {
    Arc::new(move |response: ReverseResponse| {
        if let Some(sender) = ws_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = sender.send_text(&response.into_json().to_string());
        }
    })
}

fn read_loop(
    stdout: impl Read,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pending: PendingResponses,
    event_tx: Sender<KernelEvent>,
    router: Arc<ReverseRouter>,
) {
    let reader = BufReader::new(stdout);
    let mut fragments = HashMap::new();
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id");
        match (method, id) {
            (Some(method), Some(id)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let responder = make_reverse_responder(stdin.clone());
                router.dispatch(id.clone(), method, &params, responder);
            }
            (Some(method), None) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                if !router.handle_notification(method, &params) {
                    handle_notification(&event_tx, &mut fragments, method, &params);
                }
            }
            (None, Some(id)) => resolve_response(&pending, id, &message),
            (None, None) => {}
        }
    }

    let waiting: Vec<_> = pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain()
        .map(|(_, sender)| sender)
        .collect();
    writer_closed(waiting, &event_tx);
}

fn writer_closed(
    waiting: Vec<ResponseSender<Result<Value, String>>>,
    event_tx: &Sender<KernelEvent>,
) {
    for sender in waiting {
        let _ = sender.send(Err("Rust 内核连接已关闭".to_owned()));
    }
    let _ = event_tx.try_send(KernelEvent::Exited("Rust 内核已退出".to_owned()));
}

fn resolve_response(pending: &PendingResponses, id: &Value, message: &Value) {
    let Some(key) = id.as_u64() else {
        return;
    };
    let sender = pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key);
    let Some(sender) = sender else {
        return;
    };
    let result = if let Some(result) = message.get("result") {
        Ok(result.clone())
    } else {
        let error = message.get("error");
        let code = error
            .and_then(|value| value.get("code"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let text = error
            .and_then(|value| value.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        Err(format!("{text} ({code})"))
    };
    let _ = sender.send(result);
}

fn make_reverse_responder(stdin: Arc<Mutex<Option<ChildStdin>>>) -> Responder {
    Arc::new(move |response: ReverseResponse| {
        write_line(stdin.as_ref(), &response.into_json());
    })
}

#[derive(Debug)]
enum RequestFailure {
    Timeout,
    Closed,
    Rpc(String),
}

impl RequestFailure {
    fn message(&self, method: &str) -> String {
        match self {
            Self::Timeout => format!("等待内核响应超时：{method}"),
            Self::Closed => "Rust 内核连接已关闭".to_owned(),
            Self::Rpc(message) => message.clone(),
        }
    }
}

fn subscribe_conversation_params(
    workspace: &Path,
    session_id: &str,
    connection_id: &str,
    base: Option<(&str, u64)>,
) -> Value {
    let mut params = json!({
        "topic": format!("conversation/{session_id}"),
        "connectionId": connection_id,
        "clientMode": "desktop-continuous",
        "workspace": workspace_ref(workspace),
        "workflowRunDeltas": true,
        "historyFirst": true,
    });
    if let Some((log_epoch, seq)) = base {
        params["base"] = json!({"logEpoch": log_epoch, "seq": seq});
    }
    params
}

fn expect_lifecycle_completed(action: &str, value: &Value) -> Result<(), String> {
    if value["completed"].as_bool() == Some(true) {
        Ok(())
    } else {
        Err(format!("{action}返回异常：{value}"))
    }
}

fn parse_subscription_ack(result: &Value) -> Result<SubscriptionAck, String> {
    let ack = &result["ack"];
    let subscription_id = ack["subscriptionId"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("内核响应缺少 subscriptionId：{result}"))?;
    Ok(SubscriptionAck {
        subscription_id: subscription_id.to_owned(),
        mode: ack["mode"].as_str().unwrap_or_default().to_owned(),
        log_epoch: ack["logEpoch"].as_str().unwrap_or_default().to_owned(),
    })
}

fn parse_reconcile_entries(result: &Value) -> Vec<SessionReconcileEntry> {
    result["sessions"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let session_id = item["sessionId"].as_str().filter(|id| !id.is_empty())?;
                    Some(SessionReconcileEntry {
                        session_id: session_id.to_owned(),
                        exists: item["exists"].as_bool().unwrap_or(false),
                        deleted: item["deleted"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn generate_text_params(
    workspace: &Path,
    selection: (&str, &str, Option<&str>),
    prompt: &str,
    query_source: &str,
    operation_id: &str,
    session_id: Option<&str>,
) -> Value {
    let (provider, model, thought) = selection;
    let mut selection = json!({"providerId": provider, "modelId": model});
    if let Some(level) = thought.map(str::trim).filter(|level| !level.is_empty()) {
        selection["options"] = json!({"reasoningLevel": level});
    }
    let mut params = json!({
        "workspace": workspace_ref(workspace),
        "selection": selection,
        "prompt": prompt,
        "querySource": query_source,
        "operationId": operation_id,
    });
    if let Some(session_id) = session_id.map(str::trim).filter(|id| !id.is_empty()) {
        params["sessionId"] = json!(session_id);
    }
    params
}

fn merge_workspace_remote_session(workspace: &mut Value, candidate: Option<&Value>) {
    if workspace.get("remoteSessionId").is_some() {
        return;
    }
    if let Some(remote_session_id) = candidate
        .and_then(Value::as_object)
        .and_then(|map| map.get("remoteSessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        workspace["remoteSessionId"] = json!(remote_session_id);
    }
}

fn plugin_reference_catalog_params(workspace: Value, session_id: Option<&str>) -> Value {
    let mut params = json!({"workspace": workspace});
    if let Some(session_id) = session_id
        .map(str::trim)
        .filter(|session_id| !session_id.is_empty())
    {
        params["sessionId"] = json!(session_id);
    }
    params
}

fn resolve_suggested_plugin_reference_params(
    mut workspace: Value,
    params: Value,
) -> Result<Value, String> {
    let Value::Object(mut obj) = params else {
        return Err("plugins/resolveSuggestedReference 参数必须是 JSON 对象".to_owned());
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "workspace" | "stableId" | "operationId" | "clientMode" | "deliveryKind"
        ) {
            return Err(format!(
                "plugins/resolveSuggestedReference 包含未知参数：{key}"
            ));
        }
    }
    merge_workspace_remote_session(&mut workspace, obj.get("workspace"));
    obj.insert("workspace".to_owned(), workspace);
    if obj.get("stableId").and_then(Value::as_str).is_none() {
        return Err("plugins/resolveSuggestedReference 缺少字符串参数 stableId".to_owned());
    }
    for (key, fallback) in [
        ("clientMode", "desktop-continuous"),
        ("deliveryKind", "desktop-continuous"),
    ] {
        match obj.get(key) {
            None => {
                obj.insert(key.to_owned(), json!(fallback));
            }
            Some(Value::String(text)) if !text.trim().is_empty() => {}
            Some(_) => {
                return Err(format!(
                    "plugins/resolveSuggestedReference 的 {key} 必须是非空字符串"
                ));
            }
        }
    }
    match obj.get("operationId") {
        None => {
            obj.insert("operationId".to_owned(), json!(fresh_command_id()));
        }
        Some(Value::String(text)) if !text.trim().is_empty() => {}
        Some(_) => {
            return Err(
                "plugins/resolveSuggestedReference 的 operationId 必须是非空字符串".to_owned(),
            );
        }
    }
    Ok(Value::Object(obj))
}

fn update_provider_account_config_params(
    revision: u64,
    providers: &Value,
) -> Result<Value, String> {
    if !providers.is_object() {
        return Err("provider/updateAccountConfig 的 providers 必须是 JSON 对象".to_owned());
    }
    Ok(json!({
        "revision": revision.to_string(),
        "basedOnNibiBuiltinRevision": "nibi-builtin:1",
        "providers": providers,
        "states": {},
    }))
}

fn refresh_provider_registry_params() -> Value {
    json!({"reason": "manual-refresh"})
}

fn grant_workspace_hook_trust_params(
    mut workspace: Value,
    extra: Option<&Value>,
) -> Result<Value, String> {
    let mut obj = serde_json::Map::new();
    if let Some(extra) = extra {
        let Some(map) = extra.as_object() else {
            return Err("workspace/hooks/trustGrant 附加参数必须是 JSON 对象".to_owned());
        };
        merge_workspace_remote_session(&mut workspace, map.get("workspace"));
        for (key, value) in map {
            if key != "workspace" {
                obj.insert(key.clone(), value.clone());
            }
        }
    }
    obj.insert("workspace".to_owned(), workspace);
    Ok(Value::Object(obj))
}

fn update_connection_flow_params(
    default_connection_id: &str,
    params: Value,
) -> Result<Value, String> {
    let Value::Object(obj) = params else {
        return Err("v4/connection/flow 参数必须是 JSON 对象".to_owned());
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "connectionId" | "state") {
            return Err(format!("v4/connection/flow 包含未知参数：{key}"));
        }
    }
    let connection_id = match obj.get("connectionId") {
        None => default_connection_id.to_owned(),
        Some(Value::String(id)) if !id.trim().is_empty() => id.trim().to_owned(),
        Some(_) => {
            return Err("v4/connection/flow 的 connectionId 必须是非空字符串".to_owned());
        }
    };
    let state = obj
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| matches!(*state, "saturated" | "drained" | "closed"))
        .ok_or_else(|| {
            "v4/connection/flow 的 state 必须是 saturated、drained 或 closed".to_owned()
        })?;
    Ok(json!({
        "connectionId": connection_id,
        "state": state,
    }))
}

fn workflow_for_run_params(workspace: Value, run_id: &str) -> Result<Value, String> {
    let run_id = run_id.trim();
    if run_id.is_empty() {
        return Err("workflows/forRun 的 runId 不能为空".to_owned());
    }
    Ok(json!({
        "workspace": workspace,
        "runId": run_id,
    }))
}

fn conversation_workflow_runs_params(session_id: &str) -> Value {
    json!({"sessionId": session_id})
}

fn attachment_read_params(
    session_id: &str,
    reference: &str,
    target: Option<(u64, &str, usize)>,
    offset: u64,
    limit: u64,
) -> Value {
    let mut params = json!({
        "sessionId": session_id,
        "ref": reference,
        "offset": offset,
        "limit": limit,
    });
    if let Some((row_id, entity_id, attachment_index)) = target {
        params["target"] = json!({"rowId": row_id, "entityId": entity_id});
        params["attachmentIndex"] = json!(attachment_index);
    }
    params
}

fn attachment_preview_source_params(
    session_id: &str,
    reference: &str,
    target: Option<(u64, &str, usize)>,
    client_mode: &str,
) -> Result<Value, String> {
    if !matches!(client_mode, "desktop-continuous" | "web-remote-replayable") {
        return Err(
            "v4/attachment/previewSource 的 clientMode 必须是 desktop-continuous 或 web-remote-replayable"
                .to_owned(),
        );
    }
    let mut params = json!({
        "sessionId": session_id,
        "ref": reference,
        "clientMode": client_mode,
    });
    if let Some((row_id, entity_id, attachment_index)) = target {
        params["target"] = json!({"rowId": row_id, "entityId": entity_id});
        params["attachmentIndex"] = json!(attachment_index);
    }
    Ok(params)
}

fn conversation_attachment_stat_params(
    session_id: &str,
    target: (u64, &str),
    attachment_index: usize,
    reference: &str,
) -> Value {
    let (row_id, entity_id) = target;
    json!({
        "sessionId": session_id,
        "ref": reference,
        "target": {"rowId": row_id, "entityId": entity_id},
        "attachmentIndex": attachment_index,
    })
}

fn handle_notification(
    event_tx: &Sender<KernelEvent>,
    fragments: &mut HashMap<String, Fragments>,
    method: &str,
    params: &Value,
) {
    match method {
        "startup/storageState" => {
            let phase = params["phase"].as_str().unwrap_or_default().to_owned();
            let error_code = params["errorCode"].as_str().map(str::to_owned);
            let _ = event_tx.try_send(KernelEvent::StorageState { phase, error_code });
        }
        "v4/conversation/frame" => handle_wire_frame(event_tx, fragments, params),
        "session/lifecycle/changed" => {
            if let Some(session_id) = params["sessionId"].as_str().filter(|id| !id.is_empty()) {
                let _ = event_tx.try_send(KernelEvent::Lifecycle {
                    session_id: session_id.to_owned(),
                    payload: params.clone(),
                });
            }
        }
        "computer-use/operation-event" => {
            let _ = event_tx.try_send(KernelEvent::CuaOperation {
                payload: params.clone(),
            });
        }
        "v4/cua/permission-observation" => {
            let _ = event_tx.try_send(KernelEvent::CuaPermissionObservation {
                payload: params.clone(),
            });
        }
        "v4/telemetry/event"
        | "v4/telemetry/local-ttft"
        | "process/resourceSample"
        | "process/networkRequests"
        | "process/toolExecResource"
        | "process/mcpTelemetry"
        | "process/mcpResourceSamples" => {
            let _ = event_tx.try_send(KernelEvent::Telemetry {
                method: method.to_owned(),
                payload: params.clone(),
            });
        }
        _ => {}
    }
}

fn handle_wire_frame(
    event_tx: &Sender<KernelEvent>,
    fragments: &mut HashMap<String, Fragments>,
    wire: &Value,
) {
    match wire["kind"].as_str().unwrap_or_default() {
        "complete" => {
            if let Some(frame) = wire.get("frame") {
                emit_frame(event_tx, frame);
            }
        }
        "fragment" => {
            let Some(logical_id) = wire["logicalFrameId"].as_str() else {
                return;
            };
            let count = wire["fragmentCount"].as_u64().unwrap_or(0) as usize;
            let index = wire["fragmentIndex"].as_u64().unwrap_or(0) as usize;
            if count == 0 || index >= count {
                return;
            }
            let Some(data) = wire["dataBase64"]
                .as_str()
                .and_then(|text| STANDARD.decode(text).ok())
            else {
                return;
            };
            if fragments.len() >= MAX_PENDING_FRAGMENTS && !fragments.contains_key(logical_id) {
                fragments.clear();
            }
            let entry = fragments
                .entry(logical_id.to_owned())
                .or_insert_with(|| Fragments {
                    parts: vec![None; count],
                    received: 0,
                });
            if entry.parts.len() != count {
                *entry = Fragments {
                    parts: vec![None; count],
                    received: 0,
                };
            }
            if entry.parts[index].is_none() {
                entry.parts[index] = Some(data);
                entry.received += 1;
            }
            if entry.received != count {
                return;
            }
            let Some(entry) = fragments.remove(logical_id) else {
                return;
            };
            let bytes: Vec<u8> = entry.parts.into_iter().flatten().flatten().collect();
            if let Some(expected) = wire["checksum"]["value"].as_str()
                && crc32(&bytes) != expected
            {
                return;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                return;
            };
            let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                return;
            };
            emit_frame(event_tx, &frame);
        }
        _ => {}
    }
}

fn emit_frame(event_tx: &Sender<KernelEvent>, frame: &Value) {
    let topic = frame["topic"].as_str().unwrap_or_default().to_owned();
    let subscription_id = frame["subscriptionId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let from_seq = frame["fromSeq"].as_u64().unwrap_or(0);
    let to_seq = frame["toSeq"].as_u64().unwrap_or(0);
    let payload = frame["payload"].clone();
    let _ = event_tx.try_send(KernelEvent::Frame {
        topic,
        subscription_id,
        from_seq,
        to_seq,
        payload,
    });
}

fn crc32(bytes: &[u8]) -> String {
    let mut crc: u32 = 0xffff_ffff;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
        }
    }
    format!("{:08x}", crc ^ 0xffff_ffff)
}

fn generate_cua_broker_authority() -> Result<String, String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "生成原生 CUA Broker 令牌失败".to_owned())?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// 纯 Rust CUA 模式激活时在回环地址启动 [`crate::cua::native_broker::NativeCuaBrokerServer`]，
/// 并把子进程 `NIBI_CUA_PERMISSION_BROKER_SOCKET` 改写为实际绑定的 `127.0.0.1:<port>`。
fn start_native_cua_broker_if_active(
    cua_env: &mut crate::cua::CuaKernelEnv,
) -> Option<NativeCuaBrokerHandle> {
    let native_active = cua_env
        .vars
        .iter()
        .any(|(key, value)| key == crate::cua::NATIVE_RUST_BROKER_ENV && value == "1");
    if !native_active {
        return None;
    }
    let authority = cua_env
        .vars
        .iter()
        .find(|(key, _)| key == crate::cua::PLUGIN_AUTHORITY_ENV)
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())?
        .to_owned();
    let config = crate::cua::native_broker::NativeCuaBrokerConfig::new(authority.clone());
    match crate::cua::native_broker::NativeCuaBrokerServer::start_loopback(config) {
        Ok(server) => {
            let bound = server.local_addr().to_string();
            cua_env
                .vars
                .retain(|(key, _)| key != crate::cua::BROKER_SOCKET_ENV);
            cua_env
                .vars
                .push((crate::cua::BROKER_SOCKET_ENV.to_owned(), bound));
            Some(NativeCuaBrokerHandle { server, authority })
        }
        Err(error) => {
            crate::logging::warn("cua", &format!("无法启动纯 Rust 原生 CUA Broker：{error}"));
            cua_env.vars.retain(|(key, _)| {
                key != crate::cua::NATIVE_RUST_BROKER_ENV
                    && key != crate::cua::BROKER_SOCKET_ENV
                    && key != crate::cua::PLUGIN_AUTHORITY_ENV
            });
            cua_env.vars.push((
                crate::cua::BROKER_UNAVAILABLE_ENV.to_owned(),
                format!("broker_unavailable: {error}"),
            ));
            None
        }
    }
}

/// 本机桌面内核的子进程环境：预装工具 PATH 哨兵与 CUA / 纯 Rust Host MCP 权威变量。
///
/// 只作用于本机桌面内核；远端 Source Server / 独立 CLI 不经过这里。凭据只在子进程
/// env 中短暂存在，不写日志、不落盘。
fn apply_desktop_kernel_env(
    command: &mut Command,
    kernel_binary: &Path,
) -> Option<NativeCuaBrokerHandle> {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        command.env(crate::cua::HOST_RUST_MCP_ENV, "1");
        command.env(crate::cua::RUST_MCP_EXEC_PATH_ENV, kernel_binary);
        return None;
    };
    let env_pairs = crate::preinstalled_tools::current_env_pairs();
    let release = crate::preinstalled_tools::resolve_release_from_env(&env_pairs);
    let data_root = paths.nibi_data_root();
    crate::preinstalled_tools::apply_kernel_env(command, &data_root, release);

    let app_exe = std::env::current_exe().unwrap_or_else(|_| kernel_binary.to_path_buf());
    let resources_path = app_exe
        .parent()
        .map(|dir| dir.join("resources"))
        .filter(|dir| dir.is_dir());
    let electron_version = env_pairs
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("NIBI_CUA_HELPER_ELECTRON_VERSION"))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let cua_enabled = crate::cua::is_cua_enabled_for_workspace(&env_pairs, false);
    let mut cua_env = crate::cua::compute_cua_kernel_env(&crate::cua::CuaKernelEnvInput {
        env: &env_pairs,
        platform: crate::preinstalled_tools::host_platform(),
        arch: crate::preinstalled_tools::host_arch(),
        storage_root: &data_root,
        current_exe: &app_exe,
        resources_path: resources_path.as_deref(),
        electron_version: electron_version.as_deref(),
        cua_enabled,
        browser_broker: false,
        host_pid: std::process::id(),
    });
    for warning in &cua_env.warnings {
        crate::logging::warn("cua", warning);
    }
    let native_cua_broker = start_native_cua_broker_if_active(&mut cua_env);
    cua_env
        .vars
        .push((crate::cua::HOST_RUST_MCP_ENV.to_owned(), "1".to_owned()));
    cua_env.vars.push((
        crate::cua::RUST_MCP_EXEC_PATH_ENV.to_owned(),
        kernel_binary.to_string_lossy().into_owned(),
    ));
    crate::cua::apply_kernel_env(command, &cua_env);
    native_cua_broker
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reverse::{reply_language_result, runtime_preferences_result};

    #[test]
    fn crc32_matches_standard_check_value() {
        assert_eq!(crc32(b"123456789"), "cbf43926");
    }

    #[test]
    fn subscribe_params_only_include_resume_base_when_supplied() {
        let workspace = Path::new("C:/workspace");
        let without_base = subscribe_conversation_params(workspace, "s1", "connection-1", None);
        assert_eq!(without_base["topic"], json!("conversation/s1"));
        assert_eq!(without_base["connectionId"], json!("connection-1"));
        assert_eq!(without_base["clientMode"], json!("desktop-continuous"));
        assert_eq!(without_base["historyFirst"], json!(true));
        assert_eq!(without_base["workflowRunDeltas"], json!(true));
        assert!(without_base.get("base").is_none());

        let with_base =
            subscribe_conversation_params(workspace, "s1", "connection-1", Some(("epoch-7", 91)));
        assert_eq!(with_base["base"], json!({"logEpoch": "epoch-7", "seq": 91}));
    }

    #[test]
    fn runtime_preferences_read_settings_and_scope() {
        let settings = json!({
            "nativeSearchEnhancementsEnabled": false,
            "toolSearchMode": "local",
            "memoryEnabled": true,
            "askUserQuestionAutoResolutionEnabled": false,
            "integratedTerminalShell": {
                "mode": "shell",
                "dialect": "git-bash",
                "id": "git-bash",
                "label": "Git Bash",
                "path": "C:/Program Files/Git/bin/bash.exe"
            }
        });
        let materialization = runtime_preferences_result(
            Some(&settings),
            &json!({"scope": "runtime-materialization"}),
        );
        assert_eq!(materialization["nativeSearchEnhancementsEnabled"], false);
        assert_eq!(materialization["toolSearchMode"], "local");
        assert_eq!(materialization["memoryEnabled"], true);
        assert_eq!(
            materialization["askUserQuestionAutoResolutionEnabled"],
            false
        );
        assert_eq!(materialization["additionalDirectories"], json!([]));
        assert!(materialization.get("integratedTerminalShell").is_none());

        let execution =
            runtime_preferences_result(Some(&settings), &json!({"scope": "user-execution"}));
        assert!(execution.get("additionalDirectories").is_none());
        assert_eq!(execution["integratedTerminalShell"]["dialect"], "git-bash");

        let defaults = runtime_preferences_result(None, &json!({}));
        assert_eq!(defaults["nativeSearchEnhancementsEnabled"], true);
        assert_eq!(defaults["toolSearchMode"], "off");
        assert_eq!(defaults["memoryEnabled"], false);
        assert_eq!(defaults["askUserQuestionAutoResolutionEnabled"], true);
        assert_eq!(defaults["modelContextBudgetStrategy"], "preflight-v1");
    }

    #[test]
    fn reply_language_trims_and_validates() {
        assert_eq!(
            reply_language_result(Some(&json!({"replyLanguage": " 简体中文 "}))),
            json!({"language": "简体中文"})
        );
        assert_eq!(
            reply_language_result(Some(&json!({"replyLanguage": "   "}))),
            json!({"language": null})
        );
        assert_eq!(reply_language_result(None), json!({"language": null}));
    }

    #[test]
    #[ignore = "needs nibi-rs app-server and NIBI_TEST_WORKSPACE"]
    fn sessions_index_subscribe_returns_snapshot() {
        let workspace = PathBuf::from(
            std::env::var("NIBI_TEST_WORKSPACE").expect("NIBI_TEST_WORKSPACE must be set"),
        );
        let client = KernelClient::spawn(&workspace).expect("spawn kernel");
        let subscription = client
            .subscribe_sessions_index(&workspace)
            .expect("subscribe sessions index");
        assert!(!subscription.subscription_id.is_empty());

        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut got_snapshot = false;
        while std::time::Instant::now() < deadline {
            match client.events().try_recv() {
                Ok(KernelEvent::Frame { topic, payload, .. })
                    if topic.starts_with("sessions-index/") && payload["kind"] == "snapshot" =>
                {
                    assert!(
                        payload["snapshot"]["sessions"]
                            .as_array()
                            .is_some_and(|sessions| !sessions.is_empty())
                    );
                    got_snapshot = true;
                    break;
                }
                Ok(_) | Err(smol::channel::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(smol::channel::TryRecvError::Closed) => break,
            }
        }
        assert!(got_snapshot, "expected an initial sessions-index snapshot");
    }

    #[test]
    #[ignore = "needs nibi-rs app-server and NIBI_TEST_WORKSPACE"]
    fn lists_and_subscribes_against_real_kernel() {
        let workspace = PathBuf::from(
            std::env::var("NIBI_TEST_WORKSPACE").expect("NIBI_TEST_WORKSPACE must be set"),
        );
        let client = KernelClient::spawn(&workspace).expect("spawn kernel");
        let sessions = client.list_sessions(&workspace).expect("list sessions");
        assert!(
            !sessions.is_empty(),
            "test workspace should contain a session"
        );
        let session = &sessions[0];
        let subscription = client
            .subscribe_conversation(&workspace, &session.id, None)
            .expect("subscribe conversation");
        assert!(!subscription.subscription_id.is_empty());

        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut got_snapshot = false;
        while std::time::Instant::now() < deadline {
            match client.events().try_recv() {
                Ok(KernelEvent::Frame { topic, payload, .. })
                    if topic == format!("conversation/{}", session.id)
                        && payload["kind"] == "snapshot" =>
                {
                    assert_eq!(payload["snapshot"]["sessionId"], session.id);
                    got_snapshot = true;
                    break;
                }
                Ok(_) | Err(smol::channel::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(smol::channel::TryRecvError::Closed) => break,
            }
        }
        assert!(got_snapshot, "expected an initial conversation snapshot");
    }

    #[test]
    #[ignore = "needs nibi-rs app-server and NIBI_TEST_WORKSPACE"]
    fn resource_catalogs_against_real_kernel() {
        let workspace = PathBuf::from(
            std::env::var("NIBI_TEST_WORKSPACE").expect("NIBI_TEST_WORKSPACE must be set"),
        );
        let client = KernelClient::spawn(&workspace).expect("spawn kernel");
        let mcp = client.mcp_list(&workspace, false).expect("mcp/list status");
        assert!(mcp["statuses"].is_object(), "unexpected mcp/list: {mcp}");
        let plugins = client
            .plugin_reference_catalog(&workspace, None)
            .expect("plugins/referenceCatalogWithCategory");
        assert!(
            plugins["plugins"].is_array(),
            "unexpected plugins: {plugins}"
        );
        let skills = client
            .skill_reference_catalog(&workspace, None)
            .expect("skills/referenceCatalog");
        assert!(skills["skills"].is_array(), "unexpected skills: {skills}");
        let presentation = client
            .read_workspace_presentation(&workspace)
            .expect("workspace/readPresentation");
        let commands = presentation["slashCommands"]
            .as_array()
            .expect("slashCommands array");
        assert!(
            commands.iter().any(|command| command["name"] == "compact"),
            "expected builtin compact command: {presentation}"
        );
        let sessions = client.list_sessions(&workspace).expect("list sessions");
        if let Some(session) = sessions.first() {
            let range = client
                .rows_range(&session.id, None, 5)
                .expect("v4/conversation/rowsRange");
            assert!(range["rows"].is_array(), "unexpected rowsRange: {range}");
            assert!(
                range["hasMore"].is_boolean(),
                "unexpected rowsRange: {range}"
            );
            let usage = client
                .conversation_usage(&session.id)
                .expect("v4/conversation/usage");
            assert!(
                usage["totalTokens"].is_u64(),
                "unexpected conversation usage: {usage}"
            );
        }
        let stats = client.usage_stats("7d").expect("v4/usage/stats");
        assert!(
            stats["summary"].is_object(),
            "unexpected usage stats: {stats}"
        );
    }

    fn temp_dir(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-kernel-discovery-{label}-{}-{suffix}",
            std::process::id()
        ))
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, b"").expect("write");
    }

    #[test]
    fn kernel_discovery_prefers_bin_override_then_bundled_then_source_tree() {
        let dir = temp_dir("priority");
        let exe_dir = dir.join("install");
        let repo = dir.join("repo");
        let name = kernel_executable_name();
        let bundled = exe_dir.join("resources").join("rust-kernel").join(name);
        let source = repo
            .join("kernel")
            .join("target")
            .join("release")
            .join(name);

        // 全都没有：回退到 PATH 名字。
        assert_eq!(
            resolve_kernel_binary(None, Some(&exe_dir), Some(&repo)),
            PathBuf::from(name)
        );

        // 只有源码树：开发模式命中 release。
        touch(&source);
        assert_eq!(
            resolve_kernel_binary(None, Some(&exe_dir), Some(&repo)),
            source
        );

        // 随包二进制优先于源码树。
        touch(&bundled);
        assert_eq!(
            resolve_kernel_binary(None, Some(&exe_dir), Some(&repo)),
            bundled
        );

        // 显式 NIBI_KERNEL_BIN 优先于一切（即使文件不存在也按配置值使用）。
        let custom = dir.join("custom").join(name);
        assert_eq!(
            resolve_kernel_binary(Some(custom.as_os_str()), Some(&exe_dir), Some(&repo)),
            custom
        );
        assert_eq!(
            resolve_kernel_binary(Some(std::ffi::OsStr::new("")), Some(&exe_dir), Some(&repo)),
            bundled
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kernel_discovery_falls_back_to_debug_tree_and_cwd_ancestors() {
        let dir = temp_dir("debug");
        let repo = dir.join("repo");
        let nested = repo.join("apps").join("nibi-desktop-gpui");
        let name = kernel_executable_name();
        let debug = repo.join("kernel").join("target").join("debug").join(name);
        touch(&debug);
        std::fs::create_dir_all(&nested).expect("mkdir");
        assert_eq!(resolve_kernel_binary(None, None, Some(&nested)), debug);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_text_params_include_optional_session_and_thought() {
        let workspace = Path::new("D:/ws");
        let params = generate_text_params(
            workspace,
            ("prov", "model-x", Some("high")),
            "enhance this",
            "prompt_enhance",
            "op-1",
            Some("sess_1"),
        );
        assert_eq!(params["selection"]["providerId"], "prov");
        assert_eq!(params["selection"]["options"]["reasoningLevel"], "high");
        assert_eq!(params["querySource"], "prompt_enhance");
        assert_eq!(params["operationId"], "op-1");
        assert_eq!(params["sessionId"], "sess_1");

        let without_session = generate_text_params(
            workspace,
            ("prov", "model-x", None),
            "commit msg",
            "git_commit_message",
            "op-2",
            Some("   "),
        );
        assert!(without_session.get("sessionId").is_none());
        assert!(without_session["selection"].get("options").is_none());
    }

    #[test]
    fn parses_subscription_ack_and_reconcile_entries() {
        let ack = parse_subscription_ack(&json!({
            "ack": {"subscriptionId": "sub-1", "mode": "resume", "logEpoch": "epoch-7"}
        }))
        .expect("ack");
        assert_eq!(ack.subscription_id, "sub-1");
        assert_eq!(ack.mode, "resume");
        assert_eq!(ack.log_epoch, "epoch-7");
        assert!(parse_subscription_ack(&json!({"ack": {}})).is_err());

        let entries = parse_reconcile_entries(&json!({
            "sessions": [
                {"sessionId": "s1", "exists": true, "deleted": false, "title": "A"},
                {"sessionId": "s2", "exists": true, "deleted": true},
                {"sessionId": "s3", "exists": false, "deleted": false},
                {"exists": true}
            ]
        }));
        assert_eq!(
            entries,
            vec![
                SessionReconcileEntry {
                    session_id: "s1".to_owned(),
                    exists: true,
                    deleted: false
                },
                SessionReconcileEntry {
                    session_id: "s2".to_owned(),
                    exists: true,
                    deleted: true
                },
                SessionReconcileEntry {
                    session_id: "s3".to_owned(),
                    exists: false,
                    deleted: false
                },
            ]
        );
    }

    #[test]
    fn frame_events_keep_subscription_and_sequence_metadata() {
        let (event_tx, event_rx) = unbounded();
        let frame = json!({
            "topic": "conversation/sess_1",
            "subscriptionId": "sub-9",
            "fromSeq": 4,
            "toSeq": 7,
            "sentAt": 123,
            "payload": {"kind": "deltas", "deltas": []}
        });
        emit_frame(&event_tx, &frame);
        match event_rx.try_recv().expect("frame event") {
            KernelEvent::Frame {
                topic,
                subscription_id,
                from_seq,
                to_seq,
                payload,
            } => {
                assert_eq!(topic, "conversation/sess_1");
                assert_eq!(subscription_id, "sub-9");
                assert_eq!(from_seq, 4);
                assert_eq!(to_seq, 7);
                assert_eq!(payload["kind"], "deltas");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn notifications_route_lifecycle_and_telemetry_events() {
        let (event_tx, event_rx) = unbounded();
        let mut fragments = HashMap::new();
        handle_notification(
            &event_tx,
            &mut fragments,
            "session/lifecycle/changed",
            &json!({"sessionId": "sess_1", "state": "faulted", "generation": 2, "revision": 5}),
        );
        handle_notification(
            &event_tx,
            &mut fragments,
            "v4/telemetry/event",
            &json!({"kind": "turn.started", "sessionId": "sess_1"}),
        );
        match event_rx.try_recv().expect("lifecycle") {
            KernelEvent::Lifecycle {
                session_id,
                payload,
            } => {
                assert_eq!(session_id, "sess_1");
                assert_eq!(payload["state"], "faulted");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match event_rx.try_recv().expect("telemetry") {
            KernelEvent::Telemetry { method, payload } => {
                assert_eq!(method, "v4/telemetry/event");
                assert_eq!(payload["kind"], "turn.started");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        handle_notification(
            &event_tx,
            &mut fragments,
            "computer-use/operation-event",
            &json!({"eventId": "e1", "sequenceNumber": 1, "sessionId": "sess_1", "kind": "turn-started"}),
        );
        handle_notification(
            &event_tx,
            &mut fragments,
            "v4/cua/permission-observation",
            &json!({"schemaVersion": 1}),
        );
        match event_rx.try_recv().expect("cua operation") {
            KernelEvent::CuaOperation { payload } => {
                assert_eq!(payload["kind"], "turn-started");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match event_rx.try_recv().expect("cua observation") {
            KernelEvent::CuaPermissionObservation { payload } => {
                assert_eq!(payload["schemaVersion"], 1);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    #[test]
    fn plugin_sessions_metadata_only_exposes_promised_fields() {
        let value = plugin_sessions_metadata_value(&json!({
            "sessions": [{
                "sessionId": "s1",
                "parentSessionId": "p1",
                "title": "Hello",
                "createdAt": 10,
                "updatedAt": 20,
                "prompt": "secret prompt",
                "filePath": "/secret"
            }]
        }));
        assert_eq!(value[0]["id"], json!("s1"));
        assert_eq!(value[0]["parentId"], json!("p1"));
        assert_eq!(value[0]["title"], json!("Hello"));
        assert_eq!(value[0]["createdAt"], json!(10));
        assert_eq!(value[0]["updatedAt"], json!(20));
        assert!(value[0].get("prompt").is_none());
        assert!(value[0].get("filePath").is_none());
    }

    struct NoRedirectSpyTransport {
        inner: crate::http::ReqwestTransport,
        execute_calls: AtomicU64,
        no_redirect_calls: AtomicU64,
    }

    impl NoRedirectSpyTransport {
        fn new() -> Self {
            Self {
                inner: crate::http::ReqwestTransport,
                execute_calls: AtomicU64::new(0),
                no_redirect_calls: AtomicU64::new(0),
            }
        }
    }

    impl HttpTransport for NoRedirectSpyTransport {
        fn execute(&self, request: &HttpRequest) -> Result<crate::http::HttpResponse, String> {
            self.execute_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.execute(request)
        }

        fn execute_no_redirect(
            &self,
            request: &HttpRequest,
        ) -> Result<crate::http::HttpResponse, String> {
            self.no_redirect_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.execute_no_redirect(request)
        }
    }

    fn ws_accept_value(client_key: &str) -> String {
        let mut combined = String::with_capacity(client_key.len() + 36);
        combined.push_str(client_key.trim());
        combined.push_str("258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let hash =
            ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes());
        STANDARD.encode(hash.as_ref())
    }

    fn send_unmasked_ws_frame(stream: &mut std::net::TcpStream, opcode: u8, payload: &[u8]) {
        let mut frame = Vec::with_capacity(10 + payload.len());
        frame.push(0x80 | (opcode & 0x0f));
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
        let _ = stream.write_all(&frame);
        let _ = stream.flush();
    }

    type ParsedHttpRequest = (String, String, HashMap<String, String>, Vec<u8>);

    fn read_http_request(stream: &mut std::net::TcpStream) -> Option<ParsedHttpRequest> {
        let mut buf = Vec::with_capacity(2048);
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = head.lines();
        let request_line = lines.next()?;
        let mut parts = request_line.split_whitespace();
        let method = parts.next()?.to_owned();
        let target = parts.next()?.to_owned();
        let mut headers = HashMap::new();
        let mut content_length = 0usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_owned();
                if key == "content-length" {
                    content_length = val.parse::<usize>().unwrap_or(0);
                }
                headers.insert(key, val);
            }
        }
        let mut body = buf[header_end + 4..].to_vec();
        while body.len() < content_length {
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(content_length);
        Some((method, target, headers, body))
    }

    fn sample_source_server_profile(endpoint: String) -> RemoteProfile {
        RemoteProfile {
            id: "ss-loop".to_owned(),
            label: "Loopback Source Server".to_owned(),
            kind: RemoteTransportKind::SourceServer,
            host: endpoint,
            port: None,
            user: None,
            remote_path: "/srv/remote/repo".to_owned(),
            auth_ref_key: Some("remote:server:loop".to_owned()),
            tls_enabled: false,
            last_connected_at_ms: None,
            status: crate::remote_workspace::RemoteConnectionStatus::Disconnected,
            last_error: None,
            last_server_version: Some("4.2.0".to_owned()),
            last_min_compatible_version: Some("4.0.0".to_owned()),
            lifecycle_control_supported: true,
            host_fingerprint: None,
            link_profile: crate::remote_workspace::DESKTOP_LINK_PROFILE.to_owned(),
            remote_session_id: Some("rsess-1".to_owned()),
        }
    }

    #[test]
    fn source_server_transport_round_trips_rpc_no_redirect_and_ws_events() {
        let token = "ss-secret-token-xyz";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let redirect_followed = Arc::new(AtomicBool::new(false));
        let ws_auth_ok = Arc::new(AtomicBool::new(false));
        let rpc_auth_ok = Arc::new(AtomicBool::new(false));
        let saw_jsonrpc_2 = Arc::new(AtomicBool::new(false));
        let close_ws = Arc::new(AtomicBool::new(false));

        let srv_redirect = redirect_followed.clone();
        let srv_ws_auth = ws_auth_ok.clone();
        let srv_rpc_auth = rpc_auth_ok.clone();
        let srv_jsonrpc = saw_jsonrpc_2.clone();
        let srv_close_ws = close_ws.clone();

        let server_thread = thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(mut stream) = incoming else {
                    break;
                };
                let srv_redirect = srv_redirect.clone();
                let srv_ws_auth = srv_ws_auth.clone();
                let srv_rpc_auth = srv_rpc_auth.clone();
                let srv_jsonrpc = srv_jsonrpc.clone();
                let srv_close_ws = srv_close_ws.clone();
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let Some((method, target, headers, body)) = read_http_request(&mut stream)
                    else {
                        return;
                    };
                    if target == "/should-not-follow" {
                        srv_redirect.store(true, Ordering::SeqCst);
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nno");
                        return;
                    }
                    let auth_matches = headers.get("authorization").map(String::as_str)
                        == Some(&format!("Bearer {token}"));
                    if method == "GET" && target == "/api/v1/remote/ws2" {
                        srv_ws_auth.store(auth_matches, Ordering::SeqCst);
                        let Some(ws_key) = headers.get("sec-websocket-key") else {
                            return;
                        };
                        let accept = ws_accept_value(ws_key);
                        let resp = format!(
                            "HTTP/1.1 101 Switching Protocols\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Accept: {accept}\r\n\r\n"
                        );
                        if stream.write_all(resp.as_bytes()).is_err() {
                            return;
                        }
                        let _ = stream.flush();
                        let messages = [
                            json!({"type": "welcome", "logEpoch": "ep-1", "latestSeq": 0, "reset": false, "replayedCount": 0}),
                            json!({"type": "event", "logEpoch": "ep-1", "seq": 1, "kind": "startup/storageState", "payload": {"phase": "ready"}}),
                            json!({"type": "event", "logEpoch": "ep-1", "seq": 2, "kind": "v4/conversation/frame", "payload": {"kind": "complete", "frame": {"topic": "conversation/s1", "subscriptionId": "sub-1", "fromSeq": 1, "toSeq": 2, "payload": {"kind": "snapshot"}}}}),
                            json!({"type": "event", "logEpoch": "ep-1", "seq": 3, "kind": "session/lifecycle/changed", "payload": {"sessionId": "s1", "state": "ready"}}),
                            json!({"type": "event", "logEpoch": "ep-1", "seq": 4, "kind": "v4/telemetry/event", "payload": {"kind": "tick"}}),
                        ];
                        for msg in messages {
                            send_unmasked_ws_frame(&mut stream, 0x1, msg.to_string().as_bytes());
                        }
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while !srv_close_ws.load(Ordering::Acquire) && Instant::now() < deadline {
                            thread::sleep(Duration::from_millis(10));
                        }
                        send_unmasked_ws_frame(&mut stream, 0x8, &1000_u16.to_be_bytes());
                        return;
                    }
                    if method == "POST" && target == "/api/v1/rpc" {
                        srv_rpc_auth.store(auth_matches, Ordering::SeqCst);
                        let req_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        if req_json["jsonrpc"] == "2.0" {
                            srv_jsonrpc.store(true, Ordering::SeqCst);
                        }
                        let rpc_method = req_json["method"].as_str().unwrap_or("");
                        if rpc_method == "redirect/test" {
                            let resp = format!(
                                "HTTP/1.1 302 Found\r\nLocation: http://{addr}/should-not-follow\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        let (status_line, resp_body) = if rpc_method == "secret/fail" {
                            (
                                "HTTP/1.1 500 Internal Server Error",
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": req_json["id"],
                                    "error": {"code": -32000, "message": format!("boom {token}")}
                                }),
                            )
                        } else {
                            (
                                "HTTP/1.1 200 OK",
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": req_json["id"],
                                    "result": {"echoMethod": rpc_method, "params": req_json["params"]}
                                }),
                            )
                        };
                        let bytes = resp_body.to_string().into_bytes();
                        let header = format!(
                            "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&bytes);
                    }
                });
            }
        });

        let spy = Arc::new(NoRedirectSpyTransport::new());
        let profile = sample_source_server_profile(format!("http://{addr}"));
        let client = KernelClient::connect_source_server(
            &profile,
            Some(token.to_owned()),
            spy.clone(),
            Arc::new(ReverseRouter::new()),
        )
        .expect("connect source server");
        assert!(client.child_pid().is_none());
        assert_eq!(
            client.workspace_identity(),
            Some("remote:server:ss-loop:/srv/remote/repo")
        );
        assert_eq!(client.remote_profile_id(), Some("ss-loop"));

        let rpc_res = client
            .call_rpc("test/ping", json!({"hello": "world"}))
            .expect("call_rpc ok");
        assert_eq!(rpc_res["echoMethod"], json!("test/ping"));
        assert_eq!(rpc_res["params"]["hello"], json!("world"));
        assert!(rpc_auth_ok.load(Ordering::SeqCst));
        assert!(ws_auth_ok.load(Ordering::SeqCst));
        assert!(saw_jsonrpc_2.load(Ordering::SeqCst));
        assert_eq!(spy.execute_calls.load(Ordering::SeqCst), 0);
        assert!(spy.no_redirect_calls.load(Ordering::SeqCst) >= 1);

        // 302 必须被 execute_no_redirect 拦截且不跟随
        let redir_err = client
            .call_rpc("redirect/test", json!({}))
            .expect_err("302 must fail closed");
        assert!(redir_err.contains("302"), "{redir_err}");
        assert!(!redirect_followed.load(Ordering::SeqCst));

        // 服务端错误文案中包含 Bearer token 时必须被脱敏
        let secret_err = client
            .call_rpc("secret/fail", json!({}))
            .expect_err("secret error");
        assert!(!secret_err.contains(token), "{secret_err}");

        // 等待 WS 事件转译并触发服务器 Close -> KernelEvent::Exited
        let events_rx = client.events();
        let mut saw_storage = false;
        let mut saw_frame = false;
        let mut saw_lifecycle = false;
        let mut saw_telemetry = false;
        let mut saw_exited = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline
            && !(saw_storage && saw_frame && saw_lifecycle && saw_telemetry)
        {
            match events_rx.try_recv() {
                Ok(KernelEvent::StorageState { phase, .. }) if phase == "ready" => {
                    saw_storage = true;
                }
                Ok(KernelEvent::Frame { topic, payload, .. })
                    if topic == "conversation/s1" && payload["kind"] == "snapshot" =>
                {
                    saw_frame = true;
                }
                Ok(KernelEvent::Lifecycle { session_id, .. }) if session_id == "s1" => {
                    saw_lifecycle = true;
                }
                Ok(KernelEvent::Telemetry { method, .. }) if method == "v4/telemetry/event" => {
                    saw_telemetry = true;
                }
                Ok(_) | Err(smol::channel::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(smol::channel::TryRecvError::Closed) => break,
            }
        }
        assert!(saw_storage && saw_frame && saw_lifecycle && saw_telemetry);

        close_ws.store(true, Ordering::Release);
        let exit_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < exit_deadline && !saw_exited {
            match events_rx.try_recv() {
                Ok(KernelEvent::Exited(_)) => saw_exited = true,
                Ok(_) | Err(smol::channel::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(smol::channel::TryRecvError::Closed) => break,
            }
        }
        assert!(saw_exited, "expected KernelEvent::Exited on WS close");

        client.shutdown();
        let after_shutdown = client.call_rpc("test/ping", json!({}));
        assert!(after_shutdown.is_err());
        drop(server_thread);
    }

    #[test]
    fn spawn_remote_process_rejects_source_server_and_invalid_profiles() {
        let ss = sample_source_server_profile("https://node.example.com:3030".to_owned());
        assert!(KernelClient::spawn_remote_process(&ss, Arc::new(ReverseRouter::new())).is_err());

        let bad_ssh = RemoteProfile {
            id: "ssh-bad".to_owned(),
            label: "Bad SSH".to_owned(),
            kind: RemoteTransportKind::Ssh,
            host: "-oProxyCommand=id".to_owned(),
            port: Some(22),
            user: None,
            remote_path: "/srv/app".to_owned(),
            auth_ref_key: None,
            tls_enabled: false,
            last_connected_at_ms: None,
            status: crate::remote_workspace::RemoteConnectionStatus::Disconnected,
            last_error: None,
            last_server_version: None,
            last_min_compatible_version: None,
            lifecycle_control_supported: false,
            host_fingerprint: None,
            link_profile: crate::remote_workspace::DESKTOP_LINK_PROFILE.to_owned(),
            remote_session_id: None,
        };
        assert!(
            KernelClient::spawn_remote_process(&bad_ssh, Arc::new(ReverseRouter::new())).is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn remote_stdio_script_round_trips_rpc_workspace_identity_and_reverse_router() {
        let dir = temp_dir("remote-stdio");
        let fake_bin_dir = dir.join("bin");
        std::fs::create_dir_all(&fake_bin_dir).expect("mkdir bin");
        let fake_script = fake_bin_dir.join("nibi-rs");
        std::fs::write(
            &fake_script,
            r#"#!/bin/sh
echo '{"id":77,"method":"session/readReplyLanguage","params":{}}'
while IFS= read -r line; do
  case "$line" in
    *'"method":"session/list"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"id":%s,"result":{"sessions":[{"sessionId":"rs1","title":"Remote","workspace":"%s"}],"echo":%s}}\n' "$id" "$PWD" "$line"
      ;;
    *'"id":77'*)
      printf '{"method":"v4/telemetry/event","params":{"kind":"reverse-ack","line":%s}}\n' "$(printf '%s' "$line" | jq -c . 2>/dev/null || echo 'true')"
      ;;
    *'"method":"test/ping"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
      printf '{"id":%s,"result":{"ok":true}}\n' "$id"
      ;;
  esac
done
"#,
        )
        .expect("write fake script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&fake_script, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake script");
        }

        let quoted_dir = crate::remote_workspace::posix_single_quote(&dir.to_string_lossy());
        let quoted_bin =
            crate::remote_workspace::posix_single_quote(&fake_bin_dir.to_string_lossy());
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(format!(
            "PATH={quoted_bin}:\"$PATH\" && export PATH && cd -- {quoted_dir} && exec nibi-rs app-server --stdio --surface desktop"
        ));
        let identity = "remote:ssh:dev-box:/srv/remote/repo".to_owned();
        let client = KernelClient::spawn_stdio_process(
            cmd,
            Arc::new(ReverseRouter::new()),
            Some(identity.clone()),
            Some("dev-box".to_owned()),
            None,
            "fake-remote-sh",
        )
        .expect("spawn remote stdio fake");
        assert_eq!(client.workspace_identity(), Some(identity.as_str()));
        assert_eq!(client.remote_profile_id(), Some("dev-box"));

        let pong = client
            .call_rpc("test/ping", json!({}))
            .expect("remote stdio call_rpc");
        assert_eq!(pong["ok"], json!(true));

        let listed = client
            .request("session/list", json!({"workspace": client.scoped_workspace_ref(Path::new("/srv/remote/repo")), "limit": 10}))
            .expect("remote session/list");
        assert_eq!(
            listed["echo"]["params"]["workspace"]["workspaceIdentity"],
            json!(identity)
        );
        assert_eq!(
            listed["echo"]["params"]["workspace"]["workspaceKey"],
            json!(identity)
        );

        let rx = client.events();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got_reverse_ack = false;
        while Instant::now() < deadline && !got_reverse_ack {
            match rx.try_recv() {
                Ok(KernelEvent::Telemetry { method, payload })
                    if method == "v4/telemetry/event" && payload["kind"] == "reverse-ack" =>
                {
                    got_reverse_ack = true;
                }
                Ok(_) | Err(smol::channel::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(smol::channel::TryRecvError::Closed) => break,
            }
        }
        assert!(got_reverse_ack, "expected ReverseRouter response ack");

        client.shutdown_gracefully(Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct RecordingRpcTransport {
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl RecordingRpcTransport {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }

        fn recorded(&self) -> Vec<(String, Value)> {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl HttpTransport for RecordingRpcTransport {
        fn execute(&self, request: &HttpRequest) -> Result<crate::http::HttpResponse, String> {
            let body = request.body.as_deref().unwrap_or_default();
            let parsed: Value = serde_json::from_slice(body).map_err(|err| err.to_string())?;
            let method = parsed["method"].as_str().unwrap_or_default().to_owned();
            let params = parsed["params"].clone();
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((method.clone(), params.clone()));
            let reply = json!({
                "jsonrpc": "2.0",
                "id": parsed["id"],
                "result": {
                    "echoMethod": method,
                    "echoParams": params,
                },
            });
            Ok(crate::http::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: serde_json::to_vec(&reply).unwrap_or_default(),
            })
        }
    }

    #[test]
    fn active_v4_forward_protocol_methods_serialize_exact_rpc_payloads() {
        let transport = Arc::new(RecordingRpcTransport::new());
        let client = KernelClient::mock_http_client(transport.clone(), None);
        let workspace = Path::new("/workspace/demo");

        // 1. plugins/referenceCatalog
        let catalog_ws = client
            .plugin_reference_catalog_basic(workspace, None)
            .expect("plugins/referenceCatalog workspace");
        assert_eq!(catalog_ws["echoMethod"], json!("plugins/referenceCatalog"));
        assert_eq!(
            catalog_ws["echoParams"],
            json!({"workspace": {"workspacePath": "/workspace/demo", "workspaceKey": "/workspace/demo"}})
        );
        let catalog_sess = client
            .plugin_reference_catalog_basic(workspace, Some(" sess_1 "))
            .expect("plugins/referenceCatalog session");
        assert_eq!(catalog_sess["echoParams"]["sessionId"], json!("sess_1"));

        // 2. plugins/resolveSuggestedReference
        let suggested = client
            .resolve_suggested_plugin_reference(
                workspace,
                json!({
                    "stableId": "pdf@nibi-official",
                    "operationId": "op-suggested-1",
                    "workspace": {"workspacePath": "/ignored", "remoteSessionId": "rs-9"},
                }),
            )
            .expect("plugins/resolveSuggestedReference");
        assert_eq!(
            suggested["echoMethod"],
            json!("plugins/resolveSuggestedReference")
        );
        assert_eq!(
            suggested["echoParams"],
            json!({
                "workspace": {
                    "workspacePath": "/workspace/demo",
                    "workspaceKey": "/workspace/demo",
                    "remoteSessionId": "rs-9",
                },
                "stableId": "pdf@nibi-official",
                "operationId": "op-suggested-1",
                "clientMode": "desktop-continuous",
                "deliveryKind": "desktop-continuous",
            })
        );

        // 3. provider/updateAccountConfig
        let providers = json!({"account:demo": {"builtinModelIds": ["glm-5"]}});
        let account_cfg = client
            .update_provider_account_config(42, &providers)
            .expect("provider/updateAccountConfig");
        assert_eq!(
            account_cfg["echoMethod"],
            json!("provider/updateAccountConfig")
        );
        assert_eq!(
            account_cfg["echoParams"],
            json!({
                "revision": "42",
                "basedOnNibiBuiltinRevision": "nibi-builtin:1",
                "providers": providers,
                "states": {},
            })
        );

        // 4. provider/refreshRegistry
        let refreshed = client
            .refresh_provider_registry()
            .expect("provider/refreshRegistry");
        assert_eq!(refreshed["echoMethod"], json!("provider/refreshRegistry"));
        assert_eq!(refreshed["echoParams"], json!({"reason": "manual-refresh"}));

        // 5. workspace/hooks/trustGrant
        let bundle_digest = "b".repeat(64);
        let decl_digest = "a".repeat(64);
        let hook_grant = client
            .grant_workspace_hook_trust(
                workspace,
                Some(&json!({
                    "bundleDigest": bundle_digest,
                    "hookDeclarationDigest": decl_digest,
                })),
            )
            .expect("workspace/hooks/trustGrant");
        assert_eq!(
            hook_grant["echoMethod"],
            json!("workspace/hooks/trustGrant")
        );
        assert_eq!(
            hook_grant["echoParams"],
            json!({
                "workspace": {"workspacePath": "/workspace/demo", "workspaceKey": "/workspace/demo"},
                "bundleDigest": "b".repeat(64),
                "hookDeclarationDigest": "a".repeat(64),
            })
        );

        // 6. v4/connection/flow
        let flow_default = client
            .update_connection_flow(json!({"state": "saturated"}))
            .expect("v4/connection/flow default connection");
        assert_eq!(flow_default["echoMethod"], json!("v4/connection/flow"));
        assert_eq!(
            flow_default["echoParams"],
            json!({"connectionId": CONNECTION_ID, "state": "saturated"})
        );
        let flow_custom = client
            .update_connection_flow(json!({"connectionId": "conn-9", "state": "drained"}))
            .expect("v4/connection/flow custom connection");
        assert_eq!(
            flow_custom["echoParams"],
            json!({"connectionId": "conn-9", "state": "drained"})
        );

        // 7. workflows/forRun
        let for_run = client
            .workflow_for_run(workspace, " run-123 ")
            .expect("workflows/forRun");
        assert_eq!(for_run["echoMethod"], json!("workflows/forRun"));
        assert_eq!(
            for_run["echoParams"],
            json!({
                "workspace": {"workspacePath": "/workspace/demo", "workspaceKey": "/workspace/demo"},
                "runId": "run-123",
            })
        );

        // 8. v4/conversation/workflowRuns
        let runs = client
            .conversation_workflow_runs("sess_wf")
            .expect("v4/conversation/workflowRuns");
        assert_eq!(runs["echoMethod"], json!("v4/conversation/workflowRuns"));
        assert_eq!(runs["echoParams"], json!({"sessionId": "sess_wf"}));

        // 9. v4/attachment/read (legacy without target + targeted with paired row/index)
        let read_legacy = client
            .attachment_read("sess_a", "nibi-artifact://sess_a/img-1", None, 0, 4096)
            .expect("v4/attachment/read legacy");
        assert_eq!(read_legacy["echoMethod"], json!("v4/attachment/read"));
        assert_eq!(
            read_legacy["echoParams"],
            json!({
                "sessionId": "sess_a",
                "ref": "nibi-artifact://sess_a/img-1",
                "offset": 0,
                "limit": 4096,
            })
        );
        assert!(read_legacy["echoParams"].get("target").is_none());
        assert!(read_legacy["echoParams"].get("attachmentIndex").is_none());

        let read_targeted = client
            .attachment_read(
                "sess_a",
                "nibi-artifact://sess_a/img-1",
                Some((7, "msg_u1", 2)),
                128,
                1024,
            )
            .expect("v4/attachment/read targeted");
        assert_eq!(
            read_targeted["echoParams"],
            json!({
                "sessionId": "sess_a",
                "ref": "nibi-artifact://sess_a/img-1",
                "target": {"rowId": 7, "entityId": "msg_u1"},
                "attachmentIndex": 2,
                "offset": 128,
                "limit": 1024,
            })
        );

        // 10. v4/attachment/previewSource
        let preview = client
            .attachment_preview_source(
                "sess_a",
                "nibi-artifact://sess_a/vid-1",
                Some((9, "msg_u2", 0)),
                "desktop-continuous",
            )
            .expect("v4/attachment/previewSource");
        assert_eq!(preview["echoMethod"], json!("v4/attachment/previewSource"));
        assert_eq!(
            preview["echoParams"],
            json!({
                "sessionId": "sess_a",
                "ref": "nibi-artifact://sess_a/vid-1",
                "target": {"rowId": 9, "entityId": "msg_u2"},
                "attachmentIndex": 0,
                "clientMode": "desktop-continuous",
            })
        );

        // 11. v4/conversation/attachmentStat
        let stat = client
            .conversation_attachment_stat(
                "sess_a",
                (11, "msg_u3"),
                1,
                "nibi-artifact://sess_a/doc.pdf",
            )
            .expect("v4/conversation/attachmentStat");
        assert_eq!(stat["echoMethod"], json!("v4/conversation/attachmentStat"));
        assert_eq!(
            stat["echoParams"],
            json!({
                "sessionId": "sess_a",
                "ref": "nibi-artifact://sess_a/doc.pdf",
                "target": {"rowId": 11, "entityId": "msg_u3"},
                "attachmentIndex": 1,
            })
        );

        assert_eq!(transport.recorded().len(), 14);
    }

    #[test]
    fn active_v4_forward_protocol_param_builders_reject_invalid_inputs_and_scope_remote() {
        let remote_transport = Arc::new(RecordingRpcTransport::new());
        let remote_client = KernelClient::mock_http_client(
            remote_transport,
            Some("remote:ssh:box:/srv/app".to_owned()),
        );
        let remote_catalog = remote_client
            .plugin_reference_catalog_basic(Path::new("/srv/app"), Some("   "))
            .expect("remote catalog");
        assert_eq!(
            remote_catalog["echoParams"],
            json!({
                "workspace": {
                    "workspacePath": "/srv/app",
                    "workspaceKey": "remote:ssh:box:/srv/app",
                    "workspaceIdentity": "remote:ssh:box:/srv/app",
                }
            })
        );

        let ws = workspace_ref(Path::new("/ws"));
        assert!(resolve_suggested_plugin_reference_params(ws.clone(), json!("bad")).is_err());
        assert!(
            resolve_suggested_plugin_reference_params(
                ws.clone(),
                json!({"stableId": "pdf@nibi-official", "unknown": true})
            )
            .is_err()
        );
        assert!(resolve_suggested_plugin_reference_params(ws.clone(), json!({})).is_err());
        assert!(
            resolve_suggested_plugin_reference_params(
                ws.clone(),
                json!({"stableId": "pdf@nibi-official", "operationId": 7})
            )
            .is_err()
        );

        assert!(update_provider_account_config_params(1, &json!([])).is_err());
        assert!(grant_workspace_hook_trust_params(ws.clone(), Some(&json!("bad"))).is_err());
        assert!(update_connection_flow_params(CONNECTION_ID, json!({"state": "paused"})).is_err());
        assert!(
            update_connection_flow_params(CONNECTION_ID, json!({"state": "closed", "extra": true}))
                .is_err()
        );
        assert!(
            update_connection_flow_params(
                CONNECTION_ID,
                json!({"connectionId": " ", "state": "closed"})
            )
            .is_err()
        );
        assert!(workflow_for_run_params(ws, "   ").is_err());
        assert!(attachment_preview_source_params("s1", "ref", None, "bogus-mode").is_err());
    }

    #[test]
    fn native_cua_broker_binds_loopback_and_rewrites_kernel_env_socket() {
        let authority = "0123456789abcdef0123456789abcdef";
        let mut inactive = crate::cua::CuaKernelEnv {
            vars: vec![(
                crate::cua::BROKER_SOCKET_ENV.to_owned(),
                "placeholder-socket".to_owned(),
            )],
            warnings: Vec::new(),
        };
        assert!(start_native_cua_broker_if_active(&mut inactive).is_none());
        assert_eq!(inactive.vars[0].1, "placeholder-socket");

        let mut active = crate::cua::CuaKernelEnv {
            vars: vec![
                (
                    crate::cua::NATIVE_RUST_BROKER_ENV.to_owned(),
                    "1".to_owned(),
                ),
                (
                    crate::cua::BROKER_SOCKET_ENV.to_owned(),
                    "placeholder-socket".to_owned(),
                ),
                (
                    crate::cua::PLUGIN_AUTHORITY_ENV.to_owned(),
                    authority.to_owned(),
                ),
            ],
            warnings: Vec::new(),
        };
        let server =
            start_native_cua_broker_if_active(&mut active).expect("loopback native CUA broker");
        let bound = server.local_addr().to_string();
        assert!(bound.starts_with("127.0.0.1:"));
        assert_eq!(
            active
                .vars
                .iter()
                .find(|(key, _)| key == crate::cua::BROKER_SOCKET_ENV)
                .map(|(_, value)| value.as_str()),
            Some(bound.as_str())
        );

        let reply = crate::cua::native_broker::send_native_broker_request(
            server.local_addr(),
            &json!({
                "id": "k1",
                "method": "ping",
                "pluginAuthority": authority,
            }),
            Duration::from_secs(2),
        )
        .expect("live loopback ping");
        assert_eq!(reply["ok"], json!(true));
        assert_eq!(reply["result"]["pong"], json!(true));
        drop(server);
    }
}
