//! Rust 内核客户端：拉起 `nibi-rs app-server --stdio --surface desktop`，走 NDJSON V4 协议。
//!
//! 传输形状与 `docs/nibi-protocol.md`、`kernel/crates/protocol-core/src/rpc.rs` 一致：
//! 一行一个 JSON，请求/回复不带 `jsonrpc` 字段。内核反向请求交给 [`ReverseRouter`]
//! （`src/reverse.rs`）统一路由与应答。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender as ResponseSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use smol::channel::{Receiver, Sender, unbounded};

use crate::app_control::AppControlDispatcher;
use crate::model::SessionSummary;
use crate::notifications::LifecycleSnapshot;
use crate::reverse::{Responder, ReverseResponse, ReverseRouter};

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

pub struct KernelClient {
    child: Mutex<Option<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    next_id: AtomicU64,
    pending: PendingResponses,
    events: Receiver<KernelEvent>,
    connection_id: String,
    dynamic_workflow_mode: Mutex<String>,
    #[allow(dead_code, reason = "保持 Job 句柄存活以绑定子进程生命周期")]
    process_job: Option<crate::platform::ProcessJob>,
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
        apply_desktop_kernel_env(&mut command, binary);
        crate::platform::hide_console(&mut command);
        let mut child = command
            .args(["app-server", "--stdio", "--surface", "desktop"])
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("无法启动 Rust 内核（{}）：{error}", binary.display()))?;
        let process_job = crate::platform::ProcessJob::attach(&child);
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            return Err("Rust 内核 stdin 不可用".to_owned());
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err("Rust 内核 stdout 不可用".to_owned());
        };
        let Some(stderr) = child.stderr.take() else {
            let _ = child.kill();
            return Err("Rust 内核 stderr 不可用".to_owned());
        };
        if let Err(error) = thread::Builder::new()
            .name("nibi-kernel-stderr".to_owned())
            .spawn(move || read_stderr_loop(stderr))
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
            return Err(format!("无法启动内核读取线程：{error}"));
        }

        Ok(Arc::new(Self {
            child: Mutex::new(Some(child)),
            stdin,
            next_id: AtomicU64::new(0),
            pending,
            events: event_rx,
            connection_id: CONNECTION_ID.to_owned(),
            dynamic_workflow_mode: Mutex::new("alwaysOn".to_owned()),
            process_job,
        }))
    }

    pub fn events(&self) -> Receiver<KernelEvent> {
        self.events.clone()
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
            "workspace": workspace_ref(workspace),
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

    /// 向内核发送无 id 的 NDJSON 通知（如 `process/networkCapture`）。
    pub fn notify(&self, method: &str, params: Value) -> bool {
        write_line(&self.stdin, &json!({"method": method, "params": params}))
    }

    /// 内核子进程 PID（资源管理器取消采样/终止保护使用）。
    pub fn child_pid(&self) -> Option<u32> {
        self.child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|child| child.id())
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
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        let message = json!({"id": id, "method": method, "params": params});
        if !write_line(&self.stdin, &message) {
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
                "workspace": workspace_ref(workspace),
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
        let params =
            subscribe_conversation_params(workspace, session_id, &self.connection_id, base);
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

    pub fn subscribe_sessions_index(&self, workspace: &Path) -> Result<SubscriptionAck, String> {
        let topic = format!("sessions-index/{}", workspace_key(workspace));
        let result = self.request(
            "v4/conversation/subscribe",
            json!({
                "topic": topic,
                "connectionId": self.connection_id,
                "clientMode": "desktop-continuous",
                "workspace": workspace_ref(workspace),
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
                "workspaceId": workspace_key(workspace),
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
            "workspaceId": workspace_key(workspace),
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
        let mut payload = json!({"workspaceId": workspace_key(workspace)});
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

    /// 优雅关闭：先关闭 stdin（协议关闭，内核读到 EOF 后自行收尾退出），在 `grace`
    /// 内等待退出；超时仍未退出则强杀并回收。
    pub fn shutdown_gracefully(&self, grace: Duration) {
        drop(
            self.stdin
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let Some(mut child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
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

fn read_stderr_loop(stderr: impl Read) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        crate::logging::kernel_stderr_line(&line);
    }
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

/// 本机桌面内核的子进程环境：预装工具 PATH 哨兵与 CUA / node_repl 权威变量。
///
/// 只作用于本机桌面内核；远端 Source Server / 独立 CLI 不经过这里。凭据只在子进程
/// env 中短暂存在，不写日志、不落盘。
fn apply_desktop_kernel_env(command: &mut Command, kernel_binary: &Path) {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return;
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
    let cua_env = crate::cua::compute_cua_kernel_env(&crate::cua::CuaKernelEnvInput {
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
    crate::cua::apply_kernel_env(command, &cua_env);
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
}
