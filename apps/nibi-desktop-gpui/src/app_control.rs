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
/// 与 Node `MAX_RECEIPTS` 一致：默认上限 4096 条，结合 TTL 自动回收过期回执以限制内存。
pub const MAX_RECEIPTS: usize = 4096;
/// 写请求幂等回执默认存活时长（30 分钟）；过期回执自动淘汰以防常驻内存无限增长。
pub const RECEIPT_TTL: Duration = Duration::from_secs(30 * 60);
const RECEIPT_CAPACITY_ERROR: &str =
    "App control receipt capacity reached; existing receipts remain queryable";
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

#[derive(Debug, Default)]
struct PendingState {
    cancelled: AtomicBool,
    timed_out: AtomicBool,
}

impl PendingState {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn is_timed_out(&self) -> bool {
        self.timed_out.load(Ordering::SeqCst)
    }

    fn is_aborted(&self) -> bool {
        self.is_cancelled() || self.is_timed_out()
    }
}

pub struct AppControlCall {
    request: AppControlRequest,
    reply: SyncSender<Value>,
    state: Arc<PendingState>,
}

impl AppControlCall {
    pub fn request(&self) -> &AppControlRequest {
        &self.request
    }

    /// 返回该调用是否已被 `appControl/cancel` 取消或已超时，供 UI 线程跳过过时副作用。
    pub fn is_cancelled(&self) -> bool {
        self.state.is_aborted()
    }

    pub fn respond(self, value: Value) {
        if !self.is_cancelled() {
            let _ = self.reply.send(value);
        }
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

fn required_mutation_request_id(object: &Map<String, Value>) -> Result<String, String> {
    let request_id = optional_identifier(object, "requestId")?;
    let retry_of = optional_identifier(object, "retryOf")?;
    match (retry_of, request_id) {
        (Some(retry_of), _) => Ok(retry_of),
        (None, Some(request_id)) => Ok(request_id),
        (None, None) => Err("requestId or retryOf must be a canonical identifier".to_owned()),
    }
}

/// 解析写请求的幂等键：`retryOf` 优先于 `requestId`，确保重试命中原始回执而非重复产生副作用。
pub fn resolve_idempotency_key<'a>(request_id: &'a str, retry_of: Option<&'a str>) -> &'a str {
    retry_of
        .filter(|value| !value.is_empty())
        .unwrap_or(request_id)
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
            ensure_known_keys(input, &["sessionId", "archived", "requestId", "retryOf"])?;
            let archived = input
                .get("archived")
                .and_then(Value::as_bool)
                .ok_or_else(|| "archived must be a boolean".to_owned())?;
            AppControlAction::SetSessionArchived {
                session_id: required_identifier(input, "sessionId")?,
                archived,
                request_id: required_mutation_request_id(input)?,
            }
        }
        METHOD_APP_CONTROL_SET_SESSION_PINNED => {
            ensure_known_keys(input, &["sessionId", "pinned", "requestId", "retryOf"])?;
            let pinned = input
                .get("pinned")
                .and_then(Value::as_bool)
                .ok_or_else(|| "pinned must be a boolean".to_owned())?;
            AppControlAction::SetSessionPinned {
                session_id: required_identifier(input, "sessionId")?,
                pinned,
                request_id: required_mutation_request_id(input)?,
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
    recorded_at: Instant,
    order: u64,
}

#[derive(Debug, PartialEq)]
pub enum ReceiptLookup {
    Miss,
    Hit(Value),
    Conflict,
}

/// 写请求幂等回执；进程内有效，不落盘（与 Node `createAppControlReverseRpc` 一致），
/// 并通过 TTL 过期清理与容量上限（支持默认保旧或显式 FIFO 淘汰）防止内存泄漏。
#[derive(Debug)]
pub struct AppControlReceipts {
    entries: HashMap<(String, String), Receipt>,
    max_entries: usize,
    ttl: Duration,
    evict_oldest_on_full: bool,
    next_order: u64,
}

impl Default for AppControlReceipts {
    fn default() -> Self {
        Self::with_limits(MAX_RECEIPTS, RECEIPT_TTL)
    }
}

impl AppControlReceipts {
    /// 构造有界且带 TTL 的幂等回执缓存；容量满且全部未过期时保留旧回执并拒绝新写入。
    pub fn with_limits(max_entries: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            ttl,
            evict_oldest_on_full: false,
            next_order: 0,
        }
    }

    /// 构造在容量满时自动按 FIFO 淘汰最旧回执的有界缓存。
    pub fn with_evicting_limits(max_entries: usize, ttl: Duration) -> Self {
        Self {
            evict_oldest_on_full: true,
            ..Self::with_limits(max_entries, ttl)
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn is_expired(&self, receipt: &Receipt, now: Instant) -> bool {
        now.saturating_duration_since(receipt.recorded_at) >= self.ttl
    }

    /// 清理所有超过 TTL 的过期回执，返回回收条数。
    pub fn evict_expired(&mut self) -> usize {
        self.evict_expired_at(Instant::now())
    }

    pub fn evict_expired_at(&mut self, now: Instant) -> usize {
        let before = self.entries.len();
        let ttl = self.ttl;
        self.entries
            .retain(|_, receipt| now.saturating_duration_since(receipt.recorded_at) < ttl);
        before - self.entries.len()
    }

    /// 按写入顺序淘汰最旧的 `count` 条回执，返回实际淘汰条数。
    pub fn evict_oldest(&mut self, count: usize) -> usize {
        if count == 0 || self.entries.is_empty() {
            return 0;
        }
        let mut keys_by_age: Vec<((String, String), u64)> = self
            .entries
            .iter()
            .map(|(key, receipt)| (key.clone(), receipt.order))
            .collect();
        keys_by_age.sort_by_key(|(_, order)| *order);
        let mut removed = 0usize;
        for (key, _) in keys_by_age.into_iter().take(count) {
            if self.entries.remove(&key).is_some() {
                removed += 1;
            }
        }
        removed
    }

    pub fn check(
        &self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: &str,
    ) -> ReceiptLookup {
        self.check_at(caller_session_id, request_id, fingerprint, Instant::now())
    }

    pub fn check_with_retry_of(
        &self,
        caller_session_id: &str,
        request_id: &str,
        retry_of: Option<&str>,
        fingerprint: &str,
    ) -> ReceiptLookup {
        let key = resolve_idempotency_key(request_id, retry_of);
        self.check(caller_session_id, key, fingerprint)
    }

    pub fn check_at(
        &self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: &str,
        now: Instant,
    ) -> ReceiptLookup {
        let key = (caller_session_id.to_owned(), request_id.to_owned());
        match self.entries.get(&key) {
            None => ReceiptLookup::Miss,
            Some(entry) if self.is_expired(entry, now) => ReceiptLookup::Miss,
            Some(entry) if entry.fingerprint == fingerprint => {
                ReceiptLookup::Hit(entry.result.clone())
            }
            Some(_) => ReceiptLookup::Conflict,
        }
    }

    fn has_slot_for_new(&self) -> bool {
        self.evict_oldest_on_full || self.entries.len() < self.max_entries
    }

    pub fn remember(
        &mut self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: String,
        result: Value,
    ) -> Result<(), String> {
        self.remember_at(
            caller_session_id,
            request_id,
            fingerprint,
            result,
            Instant::now(),
        )
    }

    pub fn remember_with_retry_of(
        &mut self,
        caller_session_id: &str,
        request_id: &str,
        retry_of: Option<&str>,
        fingerprint: String,
        result: Value,
    ) -> Result<(), String> {
        let key = resolve_idempotency_key(request_id, retry_of);
        self.remember(caller_session_id, key, fingerprint, result)
    }

    pub fn remember_at(
        &mut self,
        caller_session_id: &str,
        request_id: &str,
        fingerprint: String,
        result: Value,
        now: Instant,
    ) -> Result<(), String> {
        self.evict_expired_at(now);
        let key = (caller_session_id.to_owned(), request_id.to_owned());
        if let Some(existing) = self.entries.get(&key) {
            return if existing.fingerprint == fingerprint {
                Ok(())
            } else {
                Err("requestId already belongs to a different request".to_owned())
            };
        }
        if self.entries.len() >= self.max_entries {
            if self.evict_oldest_on_full {
                let overflow = self
                    .entries
                    .len()
                    .saturating_add(1)
                    .saturating_sub(self.max_entries);
                self.evict_oldest(overflow);
            } else {
                // 容量满且未过期时保留旧回执（仍可对账），新请求按 unavailable 拒绝。
                return Err(RECEIPT_CAPACITY_ERROR.to_owned());
            }
        }
        let order = self.next_order;
        self.next_order = self.next_order.saturating_add(1);
        self.entries.insert(
            key,
            Receipt {
                fingerprint,
                result,
                recorded_at: now,
                order,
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

/// 计算 `listProjects` 成功回执：读取 Node 迁移后的 `projects` 表（`deleted=0` 且
/// `host_id='local'`，按 `position, project_id` 排序）；仅当表尚不存在时才把当前
/// 工作区投影为 Node 旧版单根项目 id。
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
    let now = Instant::now();
    receipts.evict_expired_at(now);
    let fingerprint = request_fingerprint(&action);
    match receipts.check_at(caller_session_id, request_id, &fingerprint, now) {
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
    if !receipts.has_slot_for_new() {
        // 先检查回执容量再执行副作用，防止容量满时已落盘却无回执可对账导致重试重复写入。
        return error_reply("unavailable", RECEIPT_CAPACITY_ERROR);
    }
    let result = match apply(task_index) {
        Ok(()) => json!({"status": "applied", "requestId": request_id}),
        Err(error) => json!({"status": "unknown", "requestId": request_id, "reason": error}),
    };
    match receipts.remember_at(
        caller_session_id,
        request_id,
        fingerprint,
        result.clone(),
        now,
    ) {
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

struct PendingEntry {
    state: Arc<PendingState>,
    deadline: Instant,
}

struct PendingEntryGuard {
    pending: Arc<Mutex<HashMap<String, PendingEntry>>>,
    key: String,
    state: Arc<PendingState>,
    active: bool,
}

impl Drop for PendingEntryGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut map = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if map
            .get(&self.key)
            .is_some_and(|entry| Arc::ptr_eq(&entry.state, &self.state))
        {
            map.remove(&self.key);
        }
    }
}

/// 把 UI 线程请求桥接给后台等待线程：`dispatch` 立即返回，不阻塞内核协议读取线程。
pub struct AppControlBridge {
    tx: Sender<AppControlCall>,
    pending: Arc<Mutex<HashMap<String, PendingEntry>>>,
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

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<String, PendingEntry>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 返回当前在途可取消请求数量（取消、超时或完成后应收敛为 0）。
    pub fn pending_count(&self) -> usize {
        self.pending().len()
    }

    /// 显式按 `(callerSessionId, callId)` 取消并清理在途请求；命中时返回 `true`。
    pub fn cancel_call(&self, caller_session_id: &str, call_id: &str) -> bool {
        let call_key = format!("{caller_session_id}\0{call_id}");
        if let Some(entry) = self.pending().remove(&call_key) {
            entry.state.cancelled.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    /// 显式取消并清空所有在途请求（窗口退出或桥接销毁时确保零泄漏）。
    pub fn cancel_all(&self) -> usize {
        let mut map = self.pending();
        let mut count = 0usize;
        for (_, entry) in map.drain() {
            entry.state.cancelled.store(true, Ordering::SeqCst);
            count += 1;
        }
        count
    }

    /// 扫描并清理已超过截止时间的在途条目，标记超时状态并返回清理条数。
    pub fn sweep_expired_pending(&self) -> usize {
        self.sweep_expired_pending_at(Instant::now())
    }

    fn sweep_expired_pending_at(&self, now: Instant) -> usize {
        let mut map = self.pending();
        let mut swept = 0usize;
        map.retain(|_, entry| {
            if now >= entry.deadline {
                entry.state.timed_out.store(true, Ordering::SeqCst);
                swept += 1;
                false
            } else {
                true
            }
        });
        swept
    }
}

impl Drop for AppControlBridge {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

fn deliver_response(
    reply: &std::sync::mpsc::Receiver<Value>,
    state: &PendingState,
    deadline: Instant,
) -> Value {
    loop {
        if state.is_cancelled() {
            return error_reply("cancelled", "App control request was cancelled");
        }
        let now = Instant::now();
        if state.is_timed_out() || now >= deadline {
            state.timed_out.store(true, Ordering::SeqCst);
            return error_reply("unavailable", "App control request timed out");
        }
        let wait = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(10));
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
        let now = Instant::now();
        self.sweep_expired_pending_at(now);
        if matches!(request.action, AppControlAction::Cancel) {
            self.cancel_call(
                &request.envelope.caller_session_id,
                &request.envelope.call_id,
            );
            respond(ReverseResponse::result(id, ok_result(json!({}))));
            return;
        }
        let call_key = format!(
            "{}\0{}",
            request.envelope.caller_session_id, request.envelope.call_id
        );
        let state = Arc::new(PendingState::default());
        let deadline = now + self.timeout;
        // 与 Node reverseRpc 一致：sessionCreated 是单向通知，不登记到可取消的 pending map。
        let track_pending = !matches!(request.action, AppControlAction::SessionCreated { .. });
        if track_pending
            && let Some(previous) = self.pending().insert(
                call_key.clone(),
                PendingEntry {
                    state: state.clone(),
                    deadline,
                },
            )
        {
            // 同键重复在途请求：显式取消旧条目，防止旧工作线程成为悬空孤儿。
            previous.state.cancelled.store(true, Ordering::SeqCst);
        }
        let guard = PendingEntryGuard {
            pending: self.pending.clone(),
            key: call_key,
            state: state.clone(),
            active: track_pending,
        };
        let tx = self.tx.clone();
        let worker_respond = respond.clone();
        let worker_id = id.clone();
        let spawn = thread::Builder::new()
            .name("nibi-app-control".to_owned())
            .spawn(move || {
                let id = worker_id;
                let payload = if state.is_cancelled() {
                    error_reply("cancelled", "App control request was cancelled")
                } else {
                    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
                    let call = AppControlCall {
                        request,
                        reply: reply_tx,
                        state: state.clone(),
                    };
                    if tx.try_send(call).is_err() {
                        error_reply("unavailable", "App control is unavailable in this host")
                    } else {
                        deliver_response(&reply_rx, &state, deadline)
                    }
                };
                // 在回包前即释放 pending 注册，保证调用方收到取消/超时/结果时 pending 已归零。
                drop(guard);
                worker_respond(ReverseResponse::result(id, payload));
            });
        if let Err(error) = spawn {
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
            has_background_work: false,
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
    fn list_projects_reads_migrated_projects_table_and_filters() {
        let root = temp_root("projects");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("demo-workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);

        // Node CONTRACT：settings 缺失时不推断项目，迁移后的 projects 表为空即返回空列表。
        let empty = list_projects_response(&index, &workspace, None);
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["result"]["projects"], json!([]));
        assert_eq!(
            empty["result"]["searchScope"],
            json!({"scopes": [{"kind": "app", "scope": "host"}], "unavailableSources": []})
        );

        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch(
            "INSERT INTO projects(project_id,host_id,name,position,created_at,updated_at)
               VALUES ('beta-2','local','Beta',2,1,1),
                      ('alpha-1','local','Alpha',1,1,1),
                      ('deleted-1','local','Deleted',0,1,1);
             UPDATE projects SET deleted=1 WHERE project_id='deleted-1';",
        )
        .expect("seed projects");
        drop(conn);

        let listed = list_projects_response(&index, &workspace, None);
        assert_eq!(
            listed["result"]["projects"],
            json!([
                {"project": {"kind": "app", "projectId": "alpha-1"}, "title": "Alpha"},
                {"project": {"kind": "app", "projectId": "beta-2"}, "title": "Beta"},
            ])
        );
        assert_eq!(
            list_projects_response(&index, &workspace, Some(" nope "))["result"]["projects"],
            json!([])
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

    #[test]
    fn retry_of_parses_and_replays_without_duplicate_side_effects() {
        assert_eq!(resolve_idempotency_key("req-2", Some("req-1")), "req-1");
        assert_eq!(resolve_idempotency_key("req-2", Some("")), "req-2");
        assert_eq!(resolve_idempotency_key("req-2", None), "req-2");

        let parsed_retry_only = parse_request(
            METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
            &envelope_with(json!({
                "sessionId": "sess_1",
                "archived": true,
                "retryOf": "req-orig",
            })),
        )
        .expect("retryOf alone");
        assert_eq!(
            parsed_retry_only.action,
            AppControlAction::SetSessionArchived {
                session_id: "sess_1".to_owned(),
                archived: true,
                request_id: "req-orig".to_owned(),
            }
        );

        let parsed_both = parse_request(
            METHOD_APP_CONTROL_SET_SESSION_PINNED,
            &envelope_with(json!({
                "sessionId": "sess_2",
                "pinned": true,
                "requestId": "req-attempt-2",
                "retryOf": "req-pin-1",
            })),
        )
        .expect("requestId + retryOf");
        assert_eq!(
            parsed_both.action,
            AppControlAction::SetSessionPinned {
                session_id: "sess_2".to_owned(),
                pinned: true,
                request_id: "req-pin-1".to_owned(),
            }
        );

        assert!(
            parse_request(
                METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
                &envelope_with(json!({
                    "sessionId": "sess_1",
                    "archived": true,
                    "retryOf": " bad ",
                })),
            )
            .is_err()
        );

        let root = temp_root("retry-of");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let mut index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);
        index
            .sync_sessions(&[session("sess_1", "One")])
            .expect("sync");
        let mut receipts = AppControlReceipts::default();

        let first_req = parse_request(
            METHOD_APP_CONTROL_SET_SESSION_ARCHIVED,
            &envelope_with(json!({
                "sessionId": "sess_1",
                "archived": true,
                "requestId": "req-orig",
            })),
        )
        .expect("first archive");
        let AppControlAction::SetSessionArchived {
            session_id,
            archived,
            request_id,
        } = first_req.action
        else {
            panic!("expected SetSessionArchived");
        };
        let applied = set_session_archived_response(
            &mut index,
            &mut receipts,
            &first_req.envelope.caller_session_id,
            &session_id,
            archived,
            &request_id,
        );
        assert_eq!(
            applied,
            ok_result(json!({"status": "applied", "requestId": "req-orig"}))
        );
        assert!(index.is_archived("sess_1"));

        // 手动解除归档后用 retryOf 重试：命中幂等回执，不得重复执行副作用。
        index.set_archived("sess_1", false).expect("unarchive");
        let AppControlAction::SetSessionArchived {
            session_id,
            archived,
            request_id,
        } = parsed_retry_only.action
        else {
            panic!("expected SetSessionArchived");
        };
        let replayed = set_session_archived_response(
            &mut index,
            &mut receipts,
            &parsed_retry_only.envelope.caller_session_id,
            &session_id,
            archived,
            &request_id,
        );
        assert_eq!(replayed, applied);
        assert!(!index.is_archived("sess_1"));

        // 同 retryOf 改写不同动作或载荷必须报 conflict。
        let conflict_action = set_session_pinned_response(
            &mut index,
            &mut receipts,
            "sess_caller",
            "sess_1",
            true,
            "req-orig",
        );
        assert_eq!(conflict_action["ok"], false);
        assert_eq!(conflict_action["error"]["code"], "conflict");
        assert!(!index.is_pinned("sess_1"));

        // 显式辅助 API 也遵循 retryOf 优先语义。
        let fp = request_fingerprint(&AppControlAction::SetSessionArchived {
            session_id: "sess_1".to_owned(),
            archived: true,
            request_id: "req-orig".to_owned(),
        });
        assert_eq!(
            receipts.check_with_retry_of("sess_caller", "req-new", Some("req-orig"), &fp),
            ReceiptLookup::Hit(json!({"status": "applied", "requestId": "req-orig"}))
        );
        receipts
            .remember_with_retry_of(
                "sess_caller",
                "req-pin-new",
                Some("req-pin-orig"),
                "fp-pin".to_owned(),
                json!({"status": "applied"}),
            )
            .expect("remember with retryOf");
        assert_eq!(
            receipts.check("sess_caller", "req-pin-orig", "fp-pin"),
            ReceiptLookup::Hit(json!({"status": "applied"}))
        );

        drop(index);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn receipts_enforce_ttl_expiration_bounded_eviction_and_pre_apply_capacity_guard() {
        let base = Instant::now();
        let mut ttl_cache = AppControlReceipts::with_limits(2, Duration::from_secs(60));
        assert!(ttl_cache.is_empty());
        ttl_cache
            .remember_at("caller", "req-1", "fp-1".to_owned(), json!(1), base)
            .expect("req-1");
        ttl_cache
            .remember_at(
                "caller",
                "req-2",
                "fp-2".to_owned(),
                json!(2),
                base + Duration::from_secs(10),
            )
            .expect("req-2");
        assert_eq!(ttl_cache.len(), 2);

        // 全部未过期且容量满：拒绝新写入并保留旧回执，但重复写同一指纹幂等成功。
        assert!(
            ttl_cache
                .remember_at(
                    "caller",
                    "req-3",
                    "fp-3".to_owned(),
                    json!(3),
                    base + Duration::from_secs(20),
                )
                .is_err()
        );
        ttl_cache
            .remember_at(
                "caller",
                "req-1",
                "fp-1".to_owned(),
                json!(1),
                base + Duration::from_secs(20),
            )
            .expect("same fingerprint at capacity is idempotent");

        // req-1 超过 TTL 后立即失效并被回收，腾出容量给 req-3，同时 req-2 仍有效。
        let after_first_ttl = base + Duration::from_secs(65);
        assert_eq!(
            ttl_cache.check_at("caller", "req-1", "fp-1", after_first_ttl),
            ReceiptLookup::Miss
        );
        assert_eq!(
            ttl_cache.check_at("caller", "req-2", "fp-2", after_first_ttl),
            ReceiptLookup::Hit(json!(2))
        );
        ttl_cache
            .remember_at(
                "caller",
                "req-3",
                "fp-3".to_owned(),
                json!(3),
                after_first_ttl,
            )
            .expect("expired req-1 evicted to make room");
        assert_eq!(ttl_cache.len(), 2);
        assert_eq!(
            ttl_cache.evict_expired_at(base + Duration::from_secs(200)),
            2
        );
        assert!(ttl_cache.is_empty());

        // FIFO 淘汰模式：容量严格封顶，按写入顺序淘汰最旧条目。
        let mut fifo = AppControlReceipts::with_evicting_limits(2, Duration::from_secs(60));
        fifo.remember_at("c", "r1", "f1".to_owned(), json!(1), base)
            .expect("r1");
        fifo.remember_at("c", "r2", "f2".to_owned(), json!(2), base)
            .expect("r2");
        fifo.remember_at("c", "r3", "f3".to_owned(), json!(3), base)
            .expect("r3");
        assert_eq!(fifo.len(), 2);
        assert_eq!(fifo.check_at("c", "r1", "f1", base), ReceiptLookup::Miss);
        assert_eq!(
            fifo.check_at("c", "r2", "f2", base),
            ReceiptLookup::Hit(json!(2))
        );
        assert_eq!(
            fifo.check_at("c", "r3", "f3", base),
            ReceiptLookup::Hit(json!(3))
        );
        assert_eq!(fifo.evict_oldest(1), 1);
        assert_eq!(fifo.check_at("c", "r2", "f2", base), ReceiptLookup::Miss);
        assert_eq!(fifo.len(), 1);

        // mutation_response 在容量满时必须在执行 TaskIndex 副作用前即 fail-closed。
        let root = temp_root("capacity-guard");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let mut index =
            crate::task_index::load_task_index_at(&db_path, &root.join("legacy.json"), &workspace);
        index
            .sync_sessions(&[session("sess_cap", "Cap")])
            .expect("sync");
        let mut bounded = AppControlReceipts::with_limits(1, Duration::from_secs(600));
        bounded
            .remember("caller", "existing", "fp-existing".to_owned(), json!({}))
            .expect("seed existing");
        let rejected = set_session_archived_response(
            &mut index,
            &mut bounded,
            "caller",
            "sess_cap",
            true,
            "req-over-cap",
        );
        assert_eq!(rejected["ok"], false);
        assert_eq!(rejected["error"]["code"], "unavailable");
        assert!(
            !index.is_archived("sess_cap"),
            "side effect must not run when receipt capacity is full"
        );
        assert_eq!(bounded.evict_expired(), 0);
        drop(index);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bridge_cleans_up_pending_entries_with_zero_leaks_on_cancel_timeout_duplicate_and_drop() {
        // 1. 取消场景：取消后 pending 立即归零，UI 持有的 AppControlCall 感知已取消。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_secs(2));
        let (respond, responses) = responder_channel();
        let open_req = parse_request(
            METHOD_APP_CONTROL_OPEN_SESSION,
            &envelope_with(json!({"sessionId": "sess_1"})),
        )
        .expect("open req");
        bridge.dispatch(json!(100), open_req, respond.clone());
        let call = inbox.recv_blocking().expect("receive open call");
        assert!(!call.is_cancelled());
        assert_eq!(bridge.pending_count(), 1);

        let cancel_req =
            parse_request(METHOD_APP_CONTROL_CANCEL, &envelope_with(json!({}))).expect("cancel");
        bridge.dispatch(json!(101), cancel_req, respond.clone());
        assert_eq!(bridge.pending_count(), 0);
        assert!(call.is_cancelled());
        // 重复/未知 cancel 幂等无副作用且不泄漏 pending。
        assert!(!bridge.cancel_call("sess_caller", "call-1"));
        assert_eq!(bridge.pending_count(), 0);

        let mut got_cancelled = false;
        let mut got_ack = false;
        for _ in 0..2 {
            let reply = responses.recv_blocking().expect("reply");
            if reply.id == json!(100) {
                assert_eq!(reply.result.expect("res")["error"]["code"], "cancelled");
                got_cancelled = true;
            } else if reply.id == json!(101) {
                assert_eq!(
                    reply.result.expect("res"),
                    json!({"ok": true, "result": {}})
                );
                got_ack = true;
            }
        }
        assert!(got_cancelled && got_ack);
        call.respond(ok_result(json!({"ignored": true})));
        assert_eq!(bridge.pending_count(), 0);

        // 2. 超时场景：超时响应到达时 pending 已为 0，且迟到 UI 看到的 call.is_cancelled() 为 true。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_millis(30));
        let (respond, responses) = responder_channel();
        let req = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("list req");
        bridge.dispatch(json!(200), req, respond);
        let timed_out_reply = responses.recv_blocking().expect("timeout reply");
        assert_eq!(
            timed_out_reply.result.expect("res")["error"]["code"],
            "unavailable"
        );
        assert_eq!(bridge.pending_count(), 0);
        let stale_call = inbox.recv_blocking().expect("stale call");
        assert!(stale_call.is_cancelled());
        stale_call.respond(ok_result(json!({"tooLate": true})));
        assert_eq!(bridge.pending_count(), 0);

        // 3. 相同 (callerSessionId, callId) 重复派发：显式取消旧条目，两个响应收敛后 pending 归零。
        let (bridge, inbox) = AppControlBridge::channel(Duration::from_secs(2));
        let (respond, responses) = responder_channel();
        let req1 = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("req1");
        let req2 = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("req2");
        bridge.dispatch(json!(301), req1, respond.clone());
        let first_call = inbox.recv_blocking().expect("first call");
        bridge.dispatch(json!(302), req2, respond);
        let second_call = inbox.recv_blocking().expect("second call");
        assert!(first_call.is_cancelled());
        assert!(!second_call.is_cancelled());
        second_call.respond(ok_result(json!({"winner": 302})));
        let mut saw_301_cancelled = false;
        let mut saw_302_ok = false;
        for _ in 0..2 {
            let reply = responses.recv_blocking().expect("dup reply");
            if reply.id == json!(301) {
                assert_eq!(reply.result.expect("res")["error"]["code"], "cancelled");
                saw_301_cancelled = true;
            } else if reply.id == json!(302) {
                assert_eq!(reply.result.expect("res")["result"]["winner"], json!(302));
                saw_302_ok = true;
            }
        }
        assert!(saw_301_cancelled && saw_302_ok);
        assert_eq!(bridge.pending_count(), 0);

        // 4. sweep_expired_pending 与 cancel_all：确保零残留条目。
        let (bridge, _inbox) = AppControlBridge::channel(Duration::from_secs(30));
        let (respond, responses) = responder_channel();
        let req = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("sweep req");
        bridge.dispatch(json!(400), req, respond);
        assert_eq!(bridge.pending_count(), 1);
        assert_eq!(bridge.sweep_expired_pending(), 0);
        assert_eq!(
            bridge.sweep_expired_pending_at(Instant::now() + Duration::from_secs(60)),
            1
        );
        assert_eq!(bridge.pending_count(), 0);
        let swept_reply = responses.recv_blocking().expect("swept reply");
        assert_eq!(
            swept_reply.result.expect("res")["error"]["code"],
            "unavailable"
        );

        let (bridge, _inbox) = AppControlBridge::channel(Duration::from_secs(30));
        let (respond, responses) = responder_channel();
        let req = parse_request(METHOD_APP_CONTROL_LIST_PROJECTS, &envelope_with(json!({})))
            .expect("cancel_all req");
        bridge.dispatch(json!(500), req, respond);
        assert_eq!(bridge.pending_count(), 1);
        assert_eq!(bridge.cancel_all(), 1);
        assert_eq!(bridge.pending_count(), 0);
        let cancelled_reply = responses.recv_blocking().expect("cancel_all reply");
        assert_eq!(
            cancelled_reply.result.expect("res")["error"]["code"],
            "cancelled"
        );
    }
}
