//! App-exclusive 会话控制协议（W1-03）：`appControl/*` 反向请求的解析、回执与 Host 桥接。
//!
//! 语义对齐 Node `packages/services/src/app-control/`：
//! - 信封与每个动作的输入都是严格对象（未知字段即 `invalid_input`），标识符必须是规范字符串，
//!   工作区路径必须是绝对路径；
//! - 归档/置顶回执按 `(callerSessionId, requestId)` 幂等缓存（最多 4096 条），相同指纹重放
//!   返回原结果，不同指纹返回 `conflict`；
//! - `cancel` 按 `(callerSessionId, callId)` 取消在途请求；桥接层把请求投递给 UI 线程，
//!   读取线程不阻塞等待，超时与 UI 关闭都按不可用信封失败；
//! - 任务行仍是唯一权威：未知/已删除目标 `forbidden`，归档目标 `openSession` 返回
//!   `{status:"unavailable", reason:"project.task-not-found"}`，不自动取消归档。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use smol::channel::{Receiver, Sender, unbounded};

use crate::reverse::{Responder, ReverseResponse};
use crate::task_index::{TaskIndex, TaskRecord};

pub const METHOD_APP_CONTROL_LIST_PROJECTS: &str = "appControl/listProjects";
pub const METHOD_APP_CONTROL_OPEN_SESSION: &str = "appControl/openSession";
pub const METHOD_APP_CONTROL_SET_SESSION_ARCHIVED: &str = "appControl/setSessionArchived";
pub const METHOD_APP_CONTROL_SET_SESSION_PINNED: &str = "appControl/setSessionPinned";
pub const METHOD_APP_CONTROL_SESSION_ARCHIVED: &str = "appControl/sessionArchived";
pub const METHOD_APP_CONTROL_CANCEL: &str = "appControl/cancel";
pub const METHOD_APP_CONTROL_SESSION_CREATED: &str = "appControl/sessionCreated";

/// 与 Node `AppControlNavigationService` 的 `uiTarget` 等价：GPUI 单窗口即宿主窗口。
pub const UI_TARGET: &str = "gpui-main-window";
/// Node `reverseRpc.ts` 的默认单请求上限。
pub const APP_CONTROL_TIMEOUT: Duration = Duration::from_secs(60);
/// 与 Node `MAX_RECEIPTS` 一致：容量满时保留旧回执，新请求按不可用拒绝。
pub const MAX_RECEIPTS: usize = 4096;
const MAX_IDENTIFIER_UNITS: usize = 4096;

pub fn is_method(method: &str) -> bool {
    matches!(
        method,
        METHOD_APP_CONTROL_LIST_PROJECTS
            | METHOD_APP_CONTROL_OPEN_SESSION
            | METHOD_APP_CONTROL_SET_SESSION_ARCHIVED
            | METHOD_APP_CONTROL_SET_SESSION_PINNED
            | METHOD_APP_CONTROL_SESSION_ARCHIVED
            | METHOD_APP_CONTROL_CANCEL
            | METHOD_APP_CONTROL_SESSION_CREATED
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppControlEnvelope {
    pub caller_session_id: String,
    pub call_id: String,
    pub turn_id: Option<String>,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppControlAction {
    ListProjects {
        query: Option<String>,
    },
    OpenSession {
        session_id: String,
    },
    SetSessionArchived {
        session_id: String,
        archived: bool,
        request_id: String,
    },
    SetSessionPinned {
        session_id: String,
        pinned: bool,
        request_id: String,
    },
    SessionArchived {
        session_id: String,
    },
    Cancel,
    SessionCreated {
        session_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppControlRequest {
    pub envelope: AppControlEnvelope,
    pub action: AppControlAction,
}

pub struct AppControlCall {
    request: AppControlRequest,
    reply: SyncSender<Value>,
}

impl AppControlCall {
    pub fn request(&self) -> &AppControlRequest {
        &self.request
    }

    pub fn respond(self, value: Value) {
        let _ = self.reply.send(value);
    }
}

/// 反向路由器到 Host 的桥接端口。实现必须立即返回（不能阻塞内核读取线程），
/// 真正的回包由后台线程/UI 线程完成后调用 `Responder`。
pub trait AppControlDispatcher: Send + Sync {
    fn dispatch(&self, id: Value, request: AppControlRequest, respond: Responder);
}

pub fn ok_result(result: Value) -> Value {
    json!({"ok": true, "result": result})
}

pub fn error_reply(code: &str, message: impl Into<String>) -> Value {
    json!({"ok": false, "error": {"code": code, "message": message.into()}})
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlError {
    pub code: &'static str,
    pub message: String,
}

impl ControlError {
    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            code: "forbidden",
            message: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            code: "unavailable",
            message: message.into(),
        }
    }

    pub fn into_reply(self) -> Value {
        error_reply(self.code, self.message)
    }
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn canonical_identifier(value: &str) -> bool {
    !value.is_empty()
        && utf16_len(value) <= MAX_IDENTIFIER_UNITS
        && value.trim() == value
        && !value.contains('\0')
}

fn absolute_workspace_path(value: &str) -> bool {
    if value.is_empty() || value.contains('\0') || utf16_len(value) > MAX_IDENTIFIER_UNITS {
        return false;
    }
    let bytes = value.as_bytes();
    if bytes[0] == b'/' {
        return true;
    }
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return true;
    }
    if let Some(rest) = value.strip_prefix("\\\\") {
        let mut parts = rest.split('\\');
        if let (Some(server), Some(share)) = (parts.next(), parts.next())
            && !server.is_empty()
            && !share.is_empty()
        {
            return true;
        }
    }
    false
}

fn required_string<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{key} must be a string"))
}

fn required_identifier(object: &Map<String, Value>, key: &str) -> Result<String, String> {
    let value = required_string(object, key)?;
    if !canonical_identifier(value) {
        return Err(format!("{key} must be a canonical identifier"));
    }
    Ok(value.to_owned())
}

fn optional_identifier(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| format!("{key} must be a string"))?;
            if !canonical_identifier(text) {
                return Err(format!("{key} must be a canonical identifier"));
            }
            Ok(Some(text.to_owned()))
        }
    }
}

fn ensure_known_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unrecognized key: {key}"));
        }
    }
    Ok(())
}

fn parse_envelope(params: &Value) -> Result<AppControlEnvelope, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "params must be an object".to_owned())?;
    ensure_known_keys(
        object,
        &[
            "callerSessionId",
            "callId",
            "turnId",
            "workspacePath",
            "workspaceIdentity",
            "input",
        ],
    )?;
    let caller_session_id = required_identifier(object, "callerSessionId")?;
    let call_id = required_identifier(object, "callId")?;
    let turn_id = optional_identifier(object, "turnId")?;
    let workspace_path = required_string(object, "workspacePath")?.to_owned();
    if !absolute_workspace_path(&workspace_path) {
        return Err("Expected an absolute workspace path".to_owned());
    }
    let workspace_identity = optional_identifier(object, "workspaceIdentity")?;
    Ok(AppControlEnvelope {
        caller_session_id,
        call_id,
        turn_id,
        workspace_path,
        workspace_identity,
    })
}

fn parse_input_object(input: &Value) -> Result<&Map<String, Value>, String> {
    input
        .as_object()
        .ok_or_else(|| "input must be an object".to_owned())
}

/// 严格解析一条 `appControl/*` 反向请求；任何信封或输入不合法都返回错误消息。
pub fn parse_request(method: &str, params: &Value) -> Result<AppControlRequest, String> {
    if !is_method(method) {
        return Err(format!("Unsupported App control method: {method}"));
    }
    let envelope = parse_envelope(params)?;
    let input = parse_input_object(
        params
            .get("input")
            .ok_or_else(|| "input must be an object".to_owned())?,
    )?;
    let action = match method {
        METHOD_APP_CONTROL_LIST_PROJECTS => {
            ensure_known_keys(input, &["query"])?;
            let query = match input.get("query") {
                None => None,
                Some(value) => {
                    let text = value
                        .as_str()
                        .ok_or_else(|| "query must be a string".to_owned())?;
                    if utf16_len(text) > MAX_IDENTIFIER_UNITS {
                        return Err("query must be at most 4096 characters".to_owned());
                    }
                    Some(text.to_owned())
                }
            };
            AppControlAction::ListProjects { query }
        }
        METHOD_APP_CONTROL_OPEN_SESSION => {
            ensure_known_keys(input, &["sessionId"])?;
            AppControlAction::OpenSession {
                session_id: required_identifier(input, "sessionId")?,
            }
        }
        METHOD_APP_CONTROL_SET_SESSION_ARCHIVED => {
            ensure_known_keys(input, &["sessionId", "archived", "requestId"])?;
            let archived = input
                .get("archived")
                .and_then(Value::as_bool)
                .ok_or_else(|| "archived must be a boolean".to_owned())?;
            AppControlAction::SetSessionArchived {
                session_id: required_identifier(input, "sessionId")?,
                archived,
                request_id: required_identifier(input, "requestId")?,
            }
        }
        METHOD_APP_CONTROL_SET_SESSION_PINNED => {
            ensure_known_keys(input, &["sessionId", "pinned", "requestId"])?;
            let pinned = input
                .get("pinned")
                .and_then(Value::as_bool)
                .ok_or_else(|| "pinned must be a boolean".to_owned())?;
            AppControlAction::SetSessionPinned {
                session_id: required_identifier(input, "sessionId")?,
                pinned,
                request_id: required_identifier(input, "requestId")?,
            }
        }
        METHOD_APP_CONTROL_SESSION_ARCHIVED => {
            ensure_known_keys(input, &["sessionId"])?;
            AppControlAction::SessionArchived {
                session_id: required_identifier(input, "sessionId")?,
            }
        }
        METHOD_APP_CONTROL_CANCEL => {
            ensure_known_keys(input, &[])?;
            AppControlAction::Cancel
        }
        METHOD_APP_CONTROL_SESSION_CREATED => {
            ensure_known_keys(input, &["sessionId"])?;
            AppControlAction::SessionCreated {
                session_id: required_identifier(input, "sessionId")?,
            }
        }
        _ => return Err(format!("Unsupported App control method: {method}")),
    };
    Ok(AppControlRequest { envelope, action })
}

/// 写请求的幂等指纹：方法 + 解析后的输入（字段顺序固定）。
pub fn request_fingerprint(action: &AppControlAction) -> String {
    let (method, input) = match action {
        AppControlAction::ListProjects { query } => {
            let mut value = Map::new();
            if let Some(query) = query {
                value.insert("query".to_owned(), json!(query));
            }
            (METHOD_APP_CONTROL_LIST_PROJECTS, Value::Object(value))
        }
        AppControlAction::OpenSession { session_id } => (
            METHOD_APP_CONTROL_OPEN_SESSION,
            json!({"sessionId": session_id}),
        ),
        AppControlAction::SetSessionArchived {
            session_id,
            archived,
            request_id,
        } => (
            METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
            json!({
                "sessionId": session_id,
                "archived": archived,
                "requestId": request_id,
            }),
        ),
        AppControlAction::SetSessionPinned {
            session_id,
            pinned,
            request_id,
        } => (
            METHOD_APP_CONTROL_SET_SESSION_PINNED,
            json!({
                "sessionId": session_id,
                "pinned": pinned,
                "requestId": request_id,
            }),
        ),
        AppControlAction::SessionArchived { session_id } => (
            METHOD_APP_CONTROL_SESSION_ARCHIVED,
            json!({"sessionId": session_id}),
        ),
        AppControlAction::Cancel => (METHOD_APP_CONTROL_CANCEL, json!({})),
        AppControlAction::SessionCreated { session_id } => (
            METHOD_APP_CONTROL_SESSION_CREATED,
            json!({"sessionId": session_id}),
        ),
    };
    format!("{method}\0{}", json!([method, input]))
}

#[derive(Debug, Clone)]
struct Receipt {
    fingerprint: String,
    result: Value,
}

#[derive(Debug, PartialEq)]
pub enum ReceiptLookup {
    Miss,
    Hit(Value),
    Conflict,
}

/// 写请求幂等回执；进程内有效，不落盘（与 Node `createAppControlReverseRpc` 一致）。
#[derive(Debug, Default)]
pub struct AppControlReceipts {
    entries: HashMap<(String, String), Receipt>,
}

impl AppControlReceipts {
    pub fn check(
        &self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> ReceiptLookup {
        let key = (caller_session_id.to_owned(), request_id.to_owned());
        match self.entries.get(&key) {
            None => ReceiptLookup::Miss,
            Some(entry) if entry.fingerprint == fingerprint => {
                ReceiptLookup::Hit(entry.result.clone())
            }
            Some(_) => ReceiptLookup::Conflict,
        }
    }

    pub fn remember(
        &mut self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: String,
        result: Value,
    ) -> Result<(), String> {
        if self.entries.len() >= MAX_RECEIPTS {
            // 容量满时保留旧回执（仍可对账），新请求按 unavailable 拒绝，不淘汰仍可重放的记录。
            return Err(
                "App control receipt capacity reached; existing receipts remain queryable"
                    .to_owned(),
            );
        }
        self.entries.insert(
            (caller_session_id.to_owned(), request_id.to_owned()),
            Receipt {
                fingerprint,
                result,
            },
        );
        Ok(())
    }
}

fn resolve_session(task_index: &TaskIndex, session_id: &str) -> Result<TaskRecord, ControlError> {
    match task_index.task_record(session_id) {
        Ok(Some(record)) => Ok(record),
        Ok(None) => Err(ControlError::forbidden(
            "Target session is outside the trusted scope",
        )),
        Err(error) => {
            crate::logging::warn("app-control", &format!("读取会话任务行失败：{error}"));
            Err(ControlError::unavailable(
                "The task index is unavailable in this host",
            ))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenSessionCheck {
    /// 目标未归档且存在：调用方应导航到该会话。
    Open,
    /// 目标存在但已归档：按 `project.task-not-found` 拒绝，不自动取消归档。
    Archived,
}

pub fn open_session_check(
    task_index: &TaskIndex,
    session_id: &str,
) -> Result<OpenSessionCheck, ControlError> {
    let record = resolve_session(task_index, session_id)?;
    Ok(if record.archived {
        OpenSessionCheck::Archived
    } else {
        OpenSessionCheck::Open
    })
}

pub fn session_archived_response(task_index: &TaskIndex, session_id: &str) -> Value {
    match resolve_session(task_index, session_id) {
        Ok(record) => ok_result(json!({"archived": record.archived})),
        Err(error) => error.into_reply(),
    }
}

/// 计算 `listProjects` 成功回执：优先读取 Node 迁移后的 `projects` 表；
/// 表还不存在（GPUI 先建库）时把当前工作区投影为 Node 旧版单根项目 id。
pub fn list_projects_response(
    task_index: &TaskIndex,
    workspace: &Path,
    query: Option<&str>,
) -> Value {
    let projects = match task_index.read_projects() {
        Ok(Some(rows)) => rows
            .into_iter()
            .map(|project| {
                let title = if project.title.trim().is_empty() {
                    project.project_id.clone()
                } else {
                    project.title
                };
                (project.project_id, title)
            })
            .collect::<Vec<_>>(),
        Ok(None) => vec![(
            legacy_workspace_project_id(workspace),
            workspace_title(workspace),
        )],
        Err(error) => {
            crate::logging::warn("app-control", &format!("读取项目列表失败：{error}"));
            return ok_result(json!({
                "projects": [],
                "searchScope": {
                    "scopes": [],
                    "unavailableSources": [{
                        "sourceServerId": "local",
                        "reason": "Project service is unavailable"
                    }]
                }
            }));
        }
    };
    let normalized = query
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    let rows: Vec<Value> = projects
        .into_iter()
        .filter(|(project_id, title)| {
            let Some(query) = normalized.as_deref() else {
                return true;
            };
            title.to_lowercase().contains(query) || project_id.to_lowercase().contains(query)
        })
        .map(|(project_id, title)| {
            json!({
                "project": {"kind": "app", "projectId": project_id},
                "title": title,
            })
        })
        .collect();
    ok_result(json!({
        "projects": rows,
        "searchScope": {
            "scopes": [{"kind": "app", "scope": "host"}],
            "unavailableSources": []
        }
    }))
}

fn workspace_title(workspace: &Path) -> String {
    let text = workspace.to_string_lossy();
    let name = text
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .map(str::trim)
        .filter(|part| !part.is_empty());
    name.unwrap_or("Workspace").to_owned()
}

fn legacy_workspace_project_id(workspace: &Path) -> String {
    let path = workspace.to_string_lossy();
    let input = serde_json::to_string(&json!(["local", path])).unwrap_or_default();
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("legacy-single-root:{hex}")
}

fn mutation_response(
    task_index: &mut TaskIndex,
    receipts: &mut AppControlReceipts,
    caller_session_id: &str,
    session_id: &str,
    request_id: &str,
    action: AppControlAction,
    apply: impl FnOnce(&mut TaskIndex) -> Result<(), String>,
) -> Value {
    let fingerprint = request_fingerprint(&action);
    match receipts.check(caller_session_id, request_id, &fingerprint) {
        ReceiptLookup::Hit(result) => return ok_result(result),
        ReceiptLookup::Conflict => {
            return error_reply(
                "conflict",
                "requestId already belongs to a different request",
            );
        }
        ReceiptLookup::Miss => {}
    }
    if let Err(error) = resolve_session(task_index, session_id) {
        return error.into_reply();
    }
    let result = match apply(task_index) {
        Ok(()) => json!({"status": "applied", "requestId": request_id}),
        Err(error) => json!({"status": "unknown", "requestId": request_id, "reason": error}),
    };
    match receipts.remember(caller_session_id, request_id, fingerprint, result.clone()) {
        Ok(()) => ok_result(result),
        Err(message) => error_reply("unavailable", message),
    }
}

pub fn set_session_archived_response(
    task_index: &mut TaskIndex,
    receipts: &mut AppControlReceipts,
    caller_session_id: &str,
    session_id: &str,
    archived: bool,
    request_id: &str,
) -> Value {
    let action = AppControlAction::SetSessionArchived {
        session_id: session_id.to_owned(),
        archived,
        request_id: request_id.to_owned(),
    };
    mutation_response(
        task_index,
        receipts,
        caller_session_id,
        session_id,
        request_id,
        action,
        |task_index| task_index.set_archived(session_id, archived),
    )
}

pub fn set_session_pinned_response(
    task_index: &mut TaskIndex,
    receipts: &mut AppControlReceipts,
    caller_session_id: &str,
    session_id: &str,
    pinned: bool,
    request_id: &str,
) -> Value {
    let action = AppControlAction::SetSessionPinned {
        session_id: session_id.to_owned(),
        pinned,
        request_id: request_id.to_owned(),
    };
    mutation_response(
        task_index,
        receipts,
        caller_session_id,
        session_id,
        request_id,
        action,
        |task_index| task_index.set_pinned(session_id, pinned),
    )
}

/// 把 UI 线程请求桥接给后台等待线程：`dispatch` 立即返回，不阻塞内核协议读取线程。
pub struct AppControlBridge {
    tx: Sender<AppControlCall>,
    pending: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    timeout: Duration,
}

impl AppControlBridge {
    pub fn channel(timeout: Duration) -> (Arc<Self>, Receiver<AppControlCall>) {
        let (tx, rx) = unbounded();
        (
            Arc::new(Self {
                tx,
                pending: Arc::new(Mutex::new(HashMap::new())),
                timeout,
            }),
            rx,
        )
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn deliver_response(
    reply: &std::sync::mpsc::Receiver<Value>,
    cancelled: &AtomicBool,
    timeout: Duration,
) -> Value {
    let deadline = Instant::now() + timeout;
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return error_reply("cancelled", "App control request was cancelled");
        }
        let now = Instant::now();
        if now >= deadline {
            return error_reply("unavailable", "App control request timed out");
        }
        let wait = (deadline - now).min(Duration::from_millis(10));
        match reply.recv_timeout(wait) {
            Ok(value) => return value,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return error_reply("unavailable", "App control is unavailable in this host");
            }
        }
    }
}

impl AppControlDispatcher for AppControlBridge {
    fn dispatch(&self, id: Value, request: AppControlRequest, respond: Responder) {
        let call_key = format!(
            "{}\0{}",
            request.envelope.caller_session_id, request.envelope.call_id
        );
        if matches!(request.action, AppControlAction::Cancel) {
            if let Some(cancelled) = self.pending().remove(&call_key) {
                cancelled.store(true, Ordering::SeqCst);
            }
            respond(ReverseResponse::result(id, ok_result(json!({}))));
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        // 与 Node reverseRpc 一致：sessionCreated 是单向通知，不登记到可取消的 pending map。
        let track_pending = !matches!(request.action, AppControlAction::SessionCreated { .. });
        if track_pending {
            self.pending().insert(call_key.clone(), cancelled.clone());
        }
        let tx = self.tx.clone();
        let pending = self.pending.clone();
        let timeout = self.timeout;
        let worker_respond = respond.clone();
        let worker_key = call_key.clone();
        let worker_cancelled = cancelled.clone();
        let worker_id = id.clone();
        let spawn = thread::Builder::new()
            .name("nibi-app-control".to_owned())
            .spawn(move || {
                let call_key = worker_key;
                let cancelled = worker_cancelled;
                let id = worker_id;
                let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
                let call = AppControlCall {
                    request,
                    reply: reply_tx,
                };
                let payload = if tx.try_send(call).is_err() {
                    error_reply("unavailable", "App control is unavailable in this host")
                } else {
                    deliver_response(&reply_rx, &cancelled, timeout)
                };
                if track_pending {
                    let mut map = pending.lock().unwrap_or_else(PoisonError::into_inner);
                    if map
                        .get(&call_key)
                        .is_some_and(|entry| Arc::ptr_eq(entry, &cancelled))
                    {
                        map.remove(&call_key);
                    }
                }
                worker_respond(ReverseResponse::result(id, payload));
            });
        if let Err(error) = spawn {
            if track_pending {
                let mut map = self.pending();
                if map
                    .get(&call_key)
                    .is_some_and(|entry| Arc::ptr_eq(entry, &cancelled))
                {
                    map.remove(&call_key);
                }
            }
            respond(ReverseResponse::result(
                id,
                error_reply(
                    "unavailable",
                    format!("Unable to start App control worker: {error}"),
                ),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::model::SessionSummary;
    use rusqlite::Connection;
    use smol::channel::Receiver as SmolReceiver;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-app-control-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    fn envelope_with(input: Value) -> Value {
        json!({
            "callerSessionId": "sess_caller",
            "callId": "call-1",
            "workspacePath": "/workspace",
            "input": input,
        })
    }

    fn session(id: &str, title: &str) -> SessionSummary {
        SessionSummary {
            id: id.to_owned(),
            title: title.to_owned(),
            phase: "idle".to_owned(),
            pending_kind: None,
            pending_tool: None,
            last_activity_at: 100,
        }
    }

    fn responder_channel() -> (Responder, SmolReceiver<ReverseResponse>) {
        let (sender, receiver) = unbounded();
        let respond: Responder = Arc::new(move |response| {
            let _ = sender.try_send(response);
        });
        (respond, receiver)
    }

    #[test]
    fn parses_strict_envelopes_and_action_inputs() {
        let request = parse_request(
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &envelope_with(json!({"query": "alpha"})),
        )
        .expect("list projects");
        assert_eq!(request.envelope.caller_session_id, "sess_caller");
        assert_eq!(
            request.action,
            AppControlAction::ListProjects {
                query: Some("alpha".to_owned())
            }
        );

        let archived = parse_request(
            METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
            &json!({
                "callerSessionId": "sess_caller",
                "callId": "call-1",
                "turnId": "turn-1",
                "workspacePath": "C:\\work",
                "workspaceIdentity": "ws-1",
                "input": {"sessionId": "sess_1", "archived": true, "requestId": "req-1"},
            }),
        )
        .expect("archive");
        assert_eq!(archived.envelope.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(archived.envelope.workspace_path, "C:\\work");
        assert_eq!(
            archived.envelope.workspace_identity.as_deref(),
            Some("ws-1")
        );
        assert_eq!(
            archived.action,
            AppControlAction::SetSessionArchived {
                session_id: "sess_1".to_owned(),
                archived: true,
                request_id: "req-1".to_owned(),
            }
        );

        assert_eq!(
            parse_request(
                METHOD_APP_CONTROL_CANCEL,
                &json!({
                    "callerSessionId": "sess_caller",
                    "callId": "call-1",
                    "workspacePath": "\\\\server\\share",
                    "input": {},
                }),
            )
            .expect("cancel")
            .action,
            AppControlAction::Cancel
        );

        let invalid_cases = [
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({"callerSessionId": "sess_caller"}),
            ),
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({
                    "callerSessionId": "sess_caller",
                    "callId": "call-1",
                    "workspacePath": "/workspace",
                    "input": {},
                    "extra": true,
                }),
            ),
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({
                    "callerSessionId": " sess_caller ",
                    "callId": "call-1",
                    "workspacePath": "/workspace",
                    "input": {},
                }),
            ),
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({
                    "callerSessionId": "sess_caller",
                    "callId": "call-1",
                    "workspacePath": "relative/path",
                    "input": {},
                }),
            ),
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({
                    "callerSessionId": "sess_caller",
                    "callId": "call-1",
                    "workspacePath": "/workspace",
                    "input": {"query": 1},
                }),
            ),
            (
                METHOD_APP_CONTROL_LIST_PROJECTS,
                json!({
                    "callerSessionId": "sess_caller",
                    "callId": "call-1",
                    "workspacePath": "/workspace",
                    "input": {"query": "a", "extra": true},
                }),
            ),
            (
                METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
                envelope_with(json!({"sessionId": "sess_1", "archived": true})),
            ),
            (
                METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
                envelope_with(json!({"sessionId": "sess_1", "archived": 1, "requestId": "req"})),
            ),
            (
                METHOD_APP_CONTROL_SET_SESSION_PINNED,
                envelope_with(json!({"sessionId": "sess_1", "pinned": "yes", "requestId": "req"})),
            ),
            (
                METHOD_APP_CONTROL_OPEN_SESSION,
                envelope_with(json!({"sessionId": "sess_1", "extra": 1})),
            ),
            (
                METHOD_APP_CONTROL_CANCEL,
                envelope_with(json!({"unexpected": true})),
            ),
            (
                METHOD_APP_CONTROL_SESSION_CREATED,
                envelope_with(json!({"sessionId": " sess_1 "})),
            ),
            ("appControl/unknown", envelope_with(json!({}))),
        ];
        for (method, params) in invalid_cases {
            assert!(
                parse_request(method, &params).is_err(),
                "expected invalid request for {method}: {params}"
            );
        }
    }

    #[test]
    fn receipts_dedupe_conflict_and_preserve_entries_at_capacity() {
        let mut receipts = AppControlReceipts::default();
        assert_eq!(
            receipts.check("caller", "req-1", "fp-a"),
            ReceiptLookup::Miss
        );
        receipts
            .remember(
                "caller",
                "req-1",
                "fp-a".to_owned(),
                json!({"status": "applied"}),
            )
            .expect("remember");
        assert_eq!(
            receipts.check("caller", "req-1", "fp-a"),
            ReceiptLookup::Hit(json!({"status": "applied"}))
        );
        assert_eq!(
            receipts.check("caller", "req-1", "fp-b"),
            ReceiptLookup::Conflict
        );
        assert_eq!(
            receipts.check("other", "req-1", "fp-a"),
            ReceiptLookup::Miss
        );

        let mut receipts = AppControlReceipts::default();
        for index in 0..MAX_RECEIPTS {
            receipts
                .remember(
                    "caller",
                    &format!("req-{index}"),
                    "fp".to_owned(),
                    json!(index),
                )
                .expect("fill receipt");
        }
        let error = receipts
            .remember("caller", "req-overflow", "fp".to_owned(), json!(0))
            .expect_err("capacity reached");
        assert!(error.contains("receipt capacity reached"));
        assert_eq!(
            receipts.check("caller", "req-0", "fp"),
            ReceiptLookup::Hit(json!(0))
        );
        assert_eq!(
            receipts.check("caller", "req-overflow", "fp"),
            ReceiptLookup::Miss
        );
    }

    #[test]
    fn list_projects_projects_workspace_then_reads_migrated_projects_table() {
        let root = temp_root("projects");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("demo-workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);

        let fallback = list_projects_response(&index, &workspace, None);
        assert_eq!(fallback["ok"], true);
        let project = &fallback["result"]["projects"][0];
        assert_eq!(project["title"], "demo-workspace");
        assert!(
            project["project"]["projectId"]
                .as_str()
                .is_some_and(|id| id.starts_with("legacy-single-root:"))
        );
        assert_eq!(
            fallback["result"]["searchScope"],
            json!({"scopes": [{"kind": "app", "scope": "host"}], "unavailableSources": []})
        );
        assert_eq!(
            list_projects_response(&index, &workspace, Some(" nope "))["result"]["projects"],
            json!([])
        );
        assert_eq!(
            list_projects_response(&index, &workspace, Some("DEMO"))["result"]["projects"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch(
            "CREATE TABLE projects (
               project_id TEXT PRIMARY KEY, host_id TEXT NOT NULL, name TEXT NOT NULL,
               name_overridden INTEGER NOT NULL DEFAULT 0, position INTEGER NOT NULL,
               pinned INTEGER NOT NULL DEFAULT 0, pinned_at INTEGER,
               deleted INTEGER NOT NULL DEFAULT 0, deleted_at INTEGER,
               created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             INSERT INTO projects(project_id,host_id,name,position,created_at,updated_at)
               VALUES ('beta-2','local','Beta',2,1,1),
                      ('alpha-1','local','Alpha',1,1,1),
                      ('deleted-1','local','Deleted',0,1,1);
             UPDATE projects SET deleted=1 WHERE project_id='deleted-1';",
        )
        .expect("create projects");
        let index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);
        let listed = list_projects_response(&index, &workspace, None);
        assert_eq!(
            listed["result"]["projects"],
            json!([
                {"project": {"kind": "app", "projectId": "alpha-1"}, "title": "Alpha"},
                {"project": {"kind": "app", "projectId": "beta-2"}, "title": "Beta"},
            ])
        );
        let filtered = list_projects_response(&index, &workspace, Some("beta-2"));
        assert_eq!(
            filtered["result"]["projects"].as_array().map(Vec::len),
            Some(1)
        );
        drop(index);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_project_id_matches_node_legacy_single_root_digest() {
        assert_eq!(
            legacy_workspace_project_id(Path::new("/workspace")),
            "legacy-single-root:74dc635ec608158ec7a44935b685386ad7608a70a6c4b025b10f1288e86e31ff"
        );
    }

    #[test]
    fn archive_and_pin_mutations_are_idempotent_and_scope_checked() {
        let root = temp_root("mutations");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let mut index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);
        index
            .sync_sessions(&[session("sess_1", "One"), session("sess_2", "Two")])
            .expect("sync");
        let mut receipts = AppControlReceipts::default();

        let applied = set_session_archived_response(
            &mut index,
            &mut receipts,
            "caller",
            "sess_1",
            true,
            "req-1",
        );
        assert_eq!(applied["ok"], true);
        assert_eq!(
            applied["result"],
            json!({"status": "applied", "requestId": "req-1"})
        );
        assert!(index.is_archived("sess_1"));
        assert_eq!(
            open_session_check(&index, "sess_1"),
            Ok(OpenSessionCheck::Archived)
        );
        assert_eq!(
            session_archived_response(&index, "sess_1")["result"],
            json!({"archived": true})
        );
        assert_eq!(
            open_session_check(&index, "sess_2"),
            Ok(OpenSessionCheck::Open)
        );

        // 同一 requestId + 同一负载：重放缓存结果，不再执行写操作。
        index
            .set_archived("sess_1", false)
            .expect("manual unarchive");
        let replay = set_session_archived_response(
            &mut index,
            &mut receipts,
            "caller",
            "sess_1",
            true,
            "req-1",
        );
        assert_eq!(replay, applied);
        assert!(!index.is_archived("sess_1"));
        let conflict = set_session_archived_response(
            &mut index,
            &mut receipts,
            "caller",
            "sess_1",
            false,
            "req-1",
        );
        assert_eq!(conflict["ok"], false);
        assert_eq!(conflict["error"]["code"], "conflict");

        let pinned = set_session_pinned_response(
            &mut index,
            &mut receipts,
            "caller",
            "sess_2",
            true,
            "req-2",
        );
        assert_eq!(
            pinned["result"],
            json!({"status": "applied", "requestId": "req-2"})
        );
        assert!(index.is_pinned("sess_2"));

        for response in [
            set_session_archived_response(
                &mut index,
                &mut receipts,
                "caller",
                "sess_missing",
                true,
                "req-3",
            ),
            session_archived_response(&index, "sess_missing"),
        ] {
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "forbidden");
        }
        assert_eq!(
            open_session_check(&index, "sess_missing")
                .expect_err("missing")
                .code,
            "forbidden"
        );

        // 删除 tombstone 之后不再是可信目标。
        index.forget("sess_1").expect("forget");
        let deleted = set_session_pinned_response(
            &mut index,
            &mut receipts,
            "caller",
            "sess_1",
            true,
            "req-4",
        );
        assert_eq!(deleted["error"]["code"], "forbidden");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bridge_routes_requests_to_ui_thread_and_handles_cancel_timeout_and_close() {
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_secs(2));
        let (seen_tx, seen_rx) = std::sync::mpsc::channel::<AppControlAction>();
        let ui = thread::spawn(move || {
            while let Ok(call) = inbox.recv_blocking() {
                seen_tx
                    .send(call.request().action.clone())
                    .expect("report action");
                call.respond(ok_result(json!({"handled": true})));
            }
        });
        let (respond, responses) = responder_channel();
        let request = parse_request(
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &envelope_with(json!({"query": "alpha"})),
        )
        .expect("request");
        bridge.dispatch(json!(1), request, respond);
        let response = responses.recv_blocking().expect("bridge response");
        assert_eq!(response.id, json!(1));
        assert_eq!(
            response.result.expect("result"),
            json!({"ok": true, "result": {"handled": true}})
        );
        assert_eq!(
            seen_rx.recv().expect("ui action"),
            AppControlAction::ListProjects {
                query: Some("alpha".to_owned())
            }
        );
        drop(bridge);
        ui.join().expect("ui thread");

        // 取消在途请求。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_secs(2));
        let (received_tx, received_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let ui = thread::spawn(move || {
            let call = inbox.recv_blocking().expect("first call");
            received_tx.send(()).expect("signal received");
            let _ = release_rx.recv();
            call.respond(ok_result(json!({"late": true})));
        });
        let (respond, responses) = responder_channel();
        let request = parse_request(
            METHOD_APP_CONTROL_OPEN_SESSION,
            &envelope_with(json!({"sessionId": "sess_1"})),
        )
        .expect("open request");
        bridge.dispatch(json!(10), request, respond.clone());
        received_rx.recv().expect("ui received");
        let cancel = parse_request(METHOD_APP_CONTROL_CANCEL, &envelope_with(json!({})))
            .expect("cancel request");
        bridge.dispatch(json!(11), cancel, respond);
        let cancel_response = responses.recv_blocking().expect("cancel response");
        let first_response = loop {
            let response = responses.recv_blocking().expect("first response");
            if response.id == json!(10) {
                break response;
            }
        };
        let by_id =
            |response: ReverseResponse| (response.id.clone(), response.result.expect("result"));
        let mut collected = [by_id(cancel_response), by_id(first_response)];
        collected.sort_by_key(|(id, _)| id.as_u64());
        let open_payload = collected
            .iter()
            .find(|(id, _)| *id == json!(10))
            .map(|(_, value)| value.clone())
            .expect("open payload");
        assert_eq!(open_payload["ok"], false);
        assert_eq!(open_payload["error"]["code"], "cancelled");
        let cancel_payload = collected
            .iter()
            .find(|(id, _)| *id == json!(11))
            .map(|(_, value)| value.clone())
            .expect("cancel payload");
        assert_eq!(cancel_payload, json!({"ok": true, "result": {}}));
        let _ = release_tx.send(());
        ui.join().expect("cancel ui thread");
        drop(bridge);

        // 超时：没有 UI 消费时按时返回 unavailable，不悬挂。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_millis(40));
        let (respond, responses) = responder_channel();
        let request = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("request");
        bridge.dispatch(json!(20), request, respond);
        let timeout = responses.recv_blocking().expect("timeout response");
        let timeout_payload = timeout.result.expect("result");
        assert_eq!(timeout_payload["ok"], false);
        assert_eq!(timeout_payload["error"]["code"], "unavailable");
        assert!(
            timeout_payload["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("timed out"))
        );
        drop(inbox);
        drop(bridge);

        // UI 通道已关闭。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_millis(40));
        drop(inbox);
        let (respond, responses) = responder_channel();
        let request = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("request");
        bridge.dispatch(json!(30), request, respond);
        let closed = responses.recv_blocking().expect("closed response");
        let closed_payload = closed.result.expect("result");
        assert_eq!(closed_payload["ok"], false);
        assert_eq!(closed_payload["error"]["code"], "unavailable");
    }

    #[test]
    fn reverse_router_uses_dispatcher_and_keeps_no_dispatcher_fallbacks() {
        struct FakeDispatcher {
            seen: Mutex<Vec<AppControlRequest>>,
        }
        impl AppControlDispatcher for FakeDispatcher {
            fn dispatch(&self, id: Value, request: AppControlRequest, respond: Responder) {
                self.seen.lock().unwrap().push(request);
                respond(ReverseResponse::result(
                    id,
                    ok_result(json!({"dispatched": true})),
                ));
            }
        }
        let fake = Arc::new(FakeDispatcher {
            seen: Mutex::new(Vec::new()),
        });
        let router = crate::reverse::ReverseRouter::with_app_control(Some(fake.clone()));
        let (respond, responses) = responder_channel();
        router.dispatch(
            json!(1),
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &envelope_with(json!({})),
            respond.clone(),
        );
        let response = responses.recv_blocking().expect("response");
        assert_eq!(
            response.result.expect("result"),
            json!({"ok": true, "result": {"dispatched": true}})
        );
        assert_eq!(fake.seen.lock().unwrap().len(), 1);

        router.dispatch(
            json!(2),
            METHOD_APP_CONTROL_OPEN_SESSION,
            &json!({"callerSessionId": "caller"}),
            respond.clone(),
        );
        let invalid = responses.recv_blocking().expect("invalid");
        let invalid_payload = invalid.result.expect("result");
        assert_eq!(invalid_payload["error"]["code"], "invalid_input");
        assert_eq!(fake.seen.lock().unwrap().len(), 1);

        // 无 dispatcher：保持 W1-01 的最小协议应答。
        let router = crate::reverse::ReverseRouter::new();
        router.dispatch(
            json!(3),
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &envelope_with(json!({})),
            respond.clone(),
        );
        let unavailable = responses.recv_blocking().expect("unavailable");
        assert_eq!(
            unavailable.result.expect("result")["error"]["code"],
            "unavailable"
        );
        router.dispatch(
            json!(4),
            METHOD_APP_CONTROL_CANCEL,
            &envelope_with(json!({})),
            respond.clone(),
        );
        assert_eq!(
            responses
                .recv_blocking()
                .expect("cancel ack")
                .result
                .expect("result"),
            json!({"ok": true, "result": {}})
        );
        assert!(responses.try_recv().is_err());
    }
}
