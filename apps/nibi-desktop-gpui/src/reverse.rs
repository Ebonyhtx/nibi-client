//! 内核反向请求路由器（W1-01 / W1-02）。
//!
//! `nibi-rs app-server` 在运行时会经 stdio 向 Host 发反向 JSON-RPC 请求（带 `id` 与
//! `method`）。本模块统一处理参数校验、标准错误码、按方法的 Host 应答，以及
//! Provider runtime headers 的 pending map / 超时 / 取消；读取线程只负责分发，不在
//! 协议读取线程上阻塞等待慢操作。
//!
//! 语义对齐 Node Host 的 `wireRequests.ts` / `wireAutomationRequests.ts` / `app-control/reverseRpc.ts`：
//! - 未知方法回 `-32601`；参数不合法回 `-32602`；
//! - `interaction/requestProviderRuntimeHeaders` 是异步应答：先登记 pending，后台线程
//!   解析凭据后回包；`interaction/providerRuntimeHeadersCancelled` 或超时会移除 pending，
//!   迟到结果不会回传；
//! - `appControl/*` 交给 [`AppControlDispatcher`]（GPUI Host 的 `AppControlBridge` 把请求
//!   投递到 UI 线程；未装配 dispatcher 时保留最小协议应答）；Topic / Bot 反向请求交给
//!   [`crate::bots::BotReverseBridge`]（出站固定 `execute_no_redirect`）；Automation 按需委托
//!   `AutomationService`；Browser 保留最小协议应答，不伪造成功。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::app_control::{AppControlAction, AppControlDispatcher, error_reply, ok_result};

pub use crate::app_control::{
    METHOD_APP_CONTROL_CANCEL, METHOD_APP_CONTROL_LIST_PROJECTS, METHOD_APP_CONTROL_OPEN_SESSION,
    METHOD_APP_CONTROL_SESSION_ARCHIVED, METHOD_APP_CONTROL_SESSION_CREATED,
    METHOD_APP_CONTROL_SET_SESSION_ARCHIVED, METHOD_APP_CONTROL_SET_SESSION_PINNED,
};

pub const METHOD_RUNTIME_PREFERENCES: &str = "session/requestRuntimePreferences";
pub const METHOD_REPLY_LANGUAGE: &str = "session/readReplyLanguage";
pub const METHOD_SUBAGENTS_RUNTIME_CONFIG: &str = "subagents/readRuntimeConfig";
pub const METHOD_PROVIDER_HEADERS: &str = "interaction/requestProviderRuntimeHeaders";
pub const METHOD_PROVIDER_HEADERS_CANCELLED: &str = "interaction/providerRuntimeHeadersCancelled";
pub const METHOD_BROWSER_LIST: &str = "interaction/browserList";
pub const METHOD_BROWSER_EXECUTE: &str = "interaction/browserExecute";
pub const METHOD_AUTOMATION_CREATE: &str = "automation/create";
pub const METHOD_AUTOMATION_UPDATE: &str = "automation/update";
pub const METHOD_AUTOMATION_LIST: &str = "automation/list";
pub const METHOD_AUTOMATION_DELETE: &str = "automation/delete";
pub const METHOD_AUTOMATION_CHECK_TASK_BINDING: &str = "automation/checkTaskBinding";
pub const METHOD_TOPIC_READ: &str = "topic/resource/read";
pub const METHOD_TOPIC_CANCEL: &str = "topic/resource/cancel";
pub const METHOD_CHANNEL_REPLY: &str = "bot/channel/reply";

/// Host 侧等待凭据解析的上限；略小于内核的 180 s，超时先回 `headersApplied:false`。
const PROVIDER_HEADERS_TIMEOUT: Duration = Duration::from_secs(170);

pub const JOB_NOT_FOUND_CODE: i64 = -32601;
pub const INVALID_PARAMS_CODE: i64 = -32602;
pub const INTERNAL_ERROR_CODE: i64 = -32603;

pub type CredentialLookup = Arc<dyn Fn(&str) -> Result<Option<String>, String> + Send + Sync>;
pub type Responder = Arc<dyn Fn(ReverseResponse) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseRpcError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReverseResponse {
    pub id: Value,
    pub result: Result<Value, ReverseRpcError>,
}

impl ReverseResponse {
    pub fn result(id: Value, result: Value) -> Self {
        Self {
            id,
            result: Ok(result),
        }
    }

    pub fn error(id: Value, code: i64, message: impl Into<String>) -> Self {
        Self {
            id,
            result: Err(ReverseRpcError {
                code,
                message: message.into(),
            }),
        }
    }

    /// JSON-RPC 线形：`{id, result}` 或 `{id, error:{code, message}}`。
    pub fn into_json(self) -> Value {
        match self.result {
            Ok(result) => json!({"id": self.id, "result": result}),
            Err(error) => json!({
                "id": self.id,
                "error": {"code": error.code, "message": error.message},
            }),
        }
    }
}

type SettingsLoader = Arc<dyn Fn() -> Option<Value> + Send + Sync>;
type ProviderResolver = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

struct PendingProvider {
    id: Value,
    deadline: Instant,
}

struct ProviderHeadersState {
    resolver: ProviderResolver,
    timeout: Duration,
    pending: Mutex<HashMap<String, PendingProvider>>,
}

impl ProviderHeadersState {
    fn expire_due(&self, respond: &Responder) {
        let now = Instant::now();
        let expired = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            let keys: Vec<String> = pending
                .iter()
                .filter(|(_, entry)| entry.deadline <= now)
                .map(|(key, _)| key.clone())
                .collect();
            keys.into_iter()
                .filter_map(|key| pending.remove(&key))
                .collect::<Vec<_>>()
        };
        if !expired.is_empty() {
            crate::logging::warn("reverse", "provider runtime headers request timed out");
        }
        for entry in expired {
            respond(ReverseResponse::result(
                entry.id,
                provider_headers_failure("Requesting the account credentials timed out"),
            ));
        }
    }

    fn cancel(&self, key: &str) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key)
            .is_some()
    }
}

struct RouterInner {
    settings_loader: SettingsLoader,
    provider_headers: ProviderHeadersState,
    app_control: Option<Arc<dyn AppControlDispatcher>>,
    automation: Option<Arc<crate::automation::AutomationService>>,
    bot_bridge: Arc<crate::bots::BotReverseBridge>,
}

#[derive(Clone)]
pub struct ReverseRouter {
    inner: Arc<RouterInner>,
}

impl Default for ReverseRouter {
    fn default() -> Self {
        Self::new()
    }
}

fn default_router_parts() -> (SettingsLoader, ProviderResolver) {
    let settings_loader: SettingsLoader = Arc::new(crate::settings::raw_json);
    let credential_loader: CredentialLookup = Arc::new(crate::credentials::load_credential);
    let settings_for_resolver = settings_loader.clone();
    let resolver: ProviderResolver = Arc::new(move |params| {
        let settings = settings_for_resolver();
        Ok(provider_runtime_headers_result(
            params,
            settings.as_ref(),
            &credential_loader,
        ))
    });
    (settings_loader, resolver)
}

impl ReverseRouter {
    pub fn new() -> Self {
        let (settings_loader, resolver) = default_router_parts();
        Self::with_parts_inner(
            settings_loader,
            resolver,
            PROVIDER_HEADERS_TIMEOUT,
            None,
            None,
            Arc::new(crate::bots::BotReverseBridge::with_defaults()),
        )
    }

    /// 带 AppControl dispatcher 的路由器（GPUI Host 使用 `AppControlBridge`）。
    pub fn with_app_control(app_control: Option<Arc<dyn AppControlDispatcher>>) -> Self {
        Self::with_app_control_and_automation(app_control, None)
    }

    /// 完整 Host 服务：AppControl dispatcher + 自动化服务（`automation/*` 真实读写）。
    pub fn with_app_control_and_automation(
        app_control: Option<Arc<dyn AppControlDispatcher>>,
        automation: Option<Arc<crate::automation::AutomationService>>,
    ) -> Self {
        let (settings_loader, resolver) = default_router_parts();
        Self::with_parts_inner(
            settings_loader,
            resolver,
            PROVIDER_HEADERS_TIMEOUT,
            app_control,
            automation,
            Arc::new(crate::bots::BotReverseBridge::with_defaults()),
        )
    }

    /// 构造期链式注入自定义 `BotReverseBridge`（用于宿主装配或测试 mock）。
    pub fn with_bot_bridge(self, bot_bridge: Arc<crate::bots::BotReverseBridge>) -> Self {
        Self::with_parts_inner(
            self.inner.settings_loader.clone(),
            self.inner.provider_headers.resolver.clone(),
            self.inner.provider_headers.timeout,
            self.inner.app_control.clone(),
            self.inner.automation.clone(),
            bot_bridge,
        )
    }

    #[cfg(test)]
    fn with_parts(
        settings_loader: SettingsLoader,
        resolver: ProviderResolver,
        timeout: Duration,
    ) -> Self {
        Self::with_parts_inner(
            settings_loader,
            resolver,
            timeout,
            None,
            None,
            Arc::new(crate::bots::BotReverseBridge::with_defaults()),
        )
    }

    fn with_parts_inner(
        settings_loader: SettingsLoader,
        resolver: ProviderResolver,
        timeout: Duration,
        app_control: Option<Arc<dyn AppControlDispatcher>>,
        automation: Option<Arc<crate::automation::AutomationService>>,
        bot_bridge: Arc<crate::bots::BotReverseBridge>,
    ) -> Self {
        Self {
            inner: Arc::new(RouterInner {
                settings_loader,
                provider_headers: ProviderHeadersState {
                    resolver,
                    timeout,
                    pending: Mutex::new(HashMap::new()),
                },
                app_control,
                automation,
                bot_bridge,
            }),
        }
    }

    /// 处理一条内核反向请求。同步方法立即回包；Provider headers 与 AppControl 异步回包。
    pub fn dispatch(&self, id: Value, method: &str, params: &Value, respond: Responder) {
        self.inner.provider_headers.expire_due(&respond);
        if method == METHOD_PROVIDER_HEADERS {
            self.dispatch_provider_headers(id, params, respond);
            return;
        }
        if crate::app_control::is_method(method) {
            self.dispatch_app_control(id, method, params, respond);
            return;
        }
        respond(self.sync_response(&id, method, params));
    }

    fn dispatch_app_control(&self, id: Value, method: &str, params: &Value, respond: Responder) {
        match crate::app_control::parse_request(method, params) {
            Err(message) => {
                respond(ReverseResponse::result(
                    id,
                    error_reply("invalid_input", message),
                ));
            }
            Ok(request) => {
                if let Some(dispatcher) = self.inner.app_control.clone() {
                    dispatcher.dispatch(id, request, respond);
                    return;
                }
                let payload = match request.action {
                    AppControlAction::Cancel | AppControlAction::SessionCreated { .. } => {
                        ok_result(json!({}))
                    }
                    _ => error_reply("unavailable", "App control is not available in this host"),
                };
                respond(ReverseResponse::result(id, payload));
            }
        }
    }

    /// 处理内核发来的通知（无 `id`）。返回 `true` 表示该通知由本模块消费。
    pub fn handle_notification(&self, method: &str, params: &Value) -> bool {
        match method {
            METHOD_PROVIDER_HEADERS_CANCELLED => {
                if let Some(key) = provider_headers_key(params) {
                    let cancelled = self.inner.provider_headers.cancel(&key);
                    crate::logging::debug(
                        "reverse",
                        &format!("provider runtime headers cancelled (pending={cancelled})"),
                    );
                }
                true
            }
            METHOD_TOPIC_CANCEL => {
                if let Some(request_id) = params
                    .get("requestId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let task_id = params
                        .get("taskId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let cancelled = self
                        .inner
                        .bot_bridge
                        .handle_topic_cancel(request_id, task_id);
                    crate::logging::debug(
                        "reverse",
                        &format!("topic resource cancelled (pending={cancelled})"),
                    );
                }
                true
            }
            _ => false,
        }
    }

    fn dispatch_provider_headers(&self, id: Value, params: &Value, respond: Responder) {
        if let Err(message) = validate_provider_headers_params(params) {
            respond(ReverseResponse::error(
                id,
                INVALID_PARAMS_CODE,
                format!("Invalid params for {METHOD_PROVIDER_HEADERS}: {message}"),
            ));
            return;
        }
        let Some(key) = provider_headers_key(params) else {
            respond(ReverseResponse::error(
                id,
                INVALID_PARAMS_CODE,
                format!("Invalid params for {METHOD_PROVIDER_HEADERS}: request key is missing"),
            ));
            return;
        };
        let deadline = Instant::now() + self.inner.provider_headers.timeout;
        self.inner
            .provider_headers
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key.clone(),
                PendingProvider {
                    id: id.clone(),
                    deadline,
                },
            );
        let inner = self.inner.clone();
        let params = params.clone();
        let worker_key = key.clone();
        let worker_id = id.clone();
        let worker_respond = respond.clone();
        let spawn = thread::Builder::new()
            .name("nibi-provider-headers".to_owned())
            .spawn(move || {
                let result = (inner.provider_headers.resolver)(&params).unwrap_or_else(|message| {
                    let message = message.trim();
                    provider_headers_failure(if message.is_empty() {
                        "Provider request auth is unavailable"
                    } else {
                        message
                    })
                });
                let deliver = {
                    let mut pending = inner
                        .provider_headers
                        .pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let current = pending
                        .get(&worker_key)
                        .is_some_and(|entry| entry.id == worker_id);
                    if current {
                        pending.remove(&worker_key);
                    }
                    current
                };
                if deliver {
                    worker_respond(ReverseResponse::result(worker_id, result));
                }
            });
        if let Err(error) = spawn {
            let removed = self
                .inner
                .provider_headers
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key)
                .is_some();
            if removed {
                respond(ReverseResponse::result(
                    id,
                    provider_headers_failure(&format!(
                        "Unable to start provider headers worker: {error}"
                    )),
                ));
            }
        }
    }

    fn sync_response(&self, id: &Value, method: &str, params: &Value) -> ReverseResponse {
        let invalid = |message: String| {
            ReverseResponse::error(
                id.clone(),
                INVALID_PARAMS_CODE,
                format!("Invalid params for {method}: {message}"),
            )
        };
        let result = |value: Value| ReverseResponse::result(id.clone(), value);
        match method {
            METHOD_RUNTIME_PREFERENCES => {
                if let Err(message) = validate_runtime_preferences_params(params) {
                    return invalid(message);
                }
                let settings = (self.inner.settings_loader)();
                result(runtime_preferences_result(settings.as_ref(), params))
            }
            METHOD_REPLY_LANGUAGE => {
                if let Err(message) = validate_reply_language_params(params) {
                    return invalid(message);
                }
                let settings = (self.inner.settings_loader)();
                result(reply_language_result(settings.as_ref()))
            }
            METHOD_SUBAGENTS_RUNTIME_CONFIG => {
                if let Err(message) = require_non_empty_string(params, "sessionId") {
                    return invalid(message);
                }
                result(json!({"kind": "built-in-fallback"}))
            }
            METHOD_BROWSER_LIST => {
                if let Err(message) = validate_browser_list_params(params) {
                    return invalid(message);
                }
                result(json!({"browsers": []}))
            }
            METHOD_BROWSER_EXECUTE => {
                if let Err(message) = validate_browser_execute_params(params) {
                    return invalid(message);
                }
                result(json!({
                    "ok": false,
                    "error": {
                        "code": "backend_unavailable",
                        "message": "browser control not available"
                    },
                    "elapsedMs": 0
                }))
            }
            METHOD_AUTOMATION_LIST => {
                if let Some(service) = self.inner.automation.as_ref() {
                    if let Err(message) =
                        validate_empty_automation_params(params, "automation list")
                    {
                        return invalid(message);
                    }
                    let scope = service.active_scope();
                    let scope = (!scope.is_empty()).then_some(&scope);
                    match service.list(scope) {
                        Ok(records) => result(json!({
                            "automations": records
                                .iter()
                                .map(|record| record.to_protocol_json())
                                .collect::<Vec<_>>()
                        })),
                        Err(message) => {
                            ReverseResponse::error(id.clone(), INTERNAL_ERROR_CODE, message)
                        }
                    }
                } else {
                    result(json!({"automations": []}))
                }
            }
            METHOD_AUTOMATION_CHECK_TASK_BINDING => {
                let target_task_id = if self.inner.automation.is_some() {
                    match crate::automation::parse_automation_id(
                        params,
                        "targetTaskId",
                        "Automation task binding params",
                    ) {
                        Ok(value) => value,
                        Err(message) => return invalid(message),
                    }
                } else {
                    if let Err(message) = require_non_empty_string(params, "targetTaskId") {
                        return invalid(message);
                    }
                    params["targetTaskId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                };
                if let Some(service) = self.inner.automation.as_ref() {
                    let scope = service.active_scope();
                    let scope = (!scope.is_empty()).then_some(&scope);
                    match service.has_task_binding(&target_task_id, scope) {
                        Ok(bound) => result(json!({"bound": bound})),
                        Err(message) => {
                            ReverseResponse::error(id.clone(), INTERNAL_ERROR_CODE, message)
                        }
                    }
                } else {
                    result(json!({"bound": false}))
                }
            }
            METHOD_AUTOMATION_CREATE => {
                let Some(service) = self.inner.automation.as_ref() else {
                    return ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        "Scheduled tasks are not available in this host",
                    );
                };
                let mut create = match crate::automation::parse_create_protocol_params(params) {
                    Ok(params) => params,
                    Err(message) => {
                        return ReverseResponse::error(
                            id.clone(),
                            INVALID_PARAMS_CODE,
                            format!("Invalid automation create params: {message}"),
                        );
                    }
                };
                let scope = service.active_scope();
                create.workspace_path = scope.workspace_path;
                create.workspace_identity = scope.workspace_identity;
                match service.create(create) {
                    Ok(record) => result(json!({"automation": record.to_protocol_json()})),
                    Err(message) => {
                        ReverseResponse::error(id.clone(), INTERNAL_ERROR_CODE, message)
                    }
                }
            }
            METHOD_AUTOMATION_UPDATE => {
                let Some(service) = self.inner.automation.as_ref() else {
                    return ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        "Scheduled tasks are not available in this host",
                    );
                };
                let update = match crate::automation::parse_update_protocol_params(params) {
                    Ok(params) => params,
                    Err(message) => {
                        return ReverseResponse::error(
                            id.clone(),
                            INVALID_PARAMS_CODE,
                            format!("Invalid automation update params: {message}"),
                        );
                    }
                };
                let automation_id =
                    match crate::automation::extract_automation_id(params, "automationId") {
                        Ok(value) => value,
                        Err(message) => {
                            return ReverseResponse::error(
                                id.clone(),
                                INVALID_PARAMS_CODE,
                                format!("Invalid automation update params: {message}"),
                            );
                        }
                    };
                let scope = service.active_scope();
                let scope = (!scope.is_empty()).then_some(&scope);
                match service.update(&automation_id, &update, scope) {
                    Ok(Some(record)) => result(json!({"automation": record.to_protocol_json()})),
                    Ok(None) => ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        "Scheduled task not found in the current workspace.",
                    ),
                    Err(message) => {
                        ReverseResponse::error(id.clone(), INTERNAL_ERROR_CODE, message)
                    }
                }
            }
            METHOD_AUTOMATION_DELETE => {
                let Some(service) = self.inner.automation.as_ref() else {
                    return ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        "Scheduled tasks are not available in this host",
                    );
                };
                let automation_id = match crate::automation::parse_automation_id(
                    params,
                    "automationId",
                    "Automation delete params",
                ) {
                    Ok(value) => value,
                    Err(message) => {
                        return ReverseResponse::error(
                            id.clone(),
                            INVALID_PARAMS_CODE,
                            format!("Invalid automation delete params: {message}"),
                        );
                    }
                };
                let scope = service.active_scope();
                let scope = (!scope.is_empty()).then_some(&scope);
                match service.delete(&automation_id, scope) {
                    Ok(deleted) => result(json!({"deleted": deleted})),
                    Err(message) => {
                        ReverseResponse::error(id.clone(), INTERNAL_ERROR_CODE, message)
                    }
                }
            }
            METHOD_TOPIC_READ => {
                let req = match crate::bots::parse_topic_resource_read_request(params) {
                    Ok(req) => req,
                    Err(err) => return invalid(err.message),
                };
                match self.inner.bot_bridge.handle_topic_read(&req) {
                    Ok(value) => result(value),
                    Err(err) => ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        format!("Topic resource read failed: {}", err.message),
                    ),
                }
            }
            METHOD_TOPIC_CANCEL => {
                let Some(request_id) = params
                    .get("requestId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return invalid("requestId must be a non-empty string".to_owned());
                };
                let task_id = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let cancelled = self
                    .inner
                    .bot_bridge
                    .handle_topic_cancel(request_id, task_id);
                result(json!({"cancelled": cancelled}))
            }
            METHOD_CHANNEL_REPLY => {
                let req = match crate::bots::parse_channel_reply_request(params) {
                    Ok(req) => req,
                    Err(err) => return invalid(err.message),
                };
                match self.inner.bot_bridge.handle_channel_reply(&req) {
                    Ok(value) => result(value),
                    Err(err) => ReverseResponse::error(
                        id.clone(),
                        INTERNAL_ERROR_CODE,
                        format!("Channel reply failed: {}", err.message),
                    ),
                }
            }
            _ => ReverseResponse::error(
                id.clone(),
                JOB_NOT_FOUND_CODE,
                format!("Unsupported NIBI Protocol request: {method}"),
            ),
        }
    }

    #[cfg(test)]
    fn pending_provider_count(&self) -> usize {
        self.inner
            .provider_headers
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    #[cfg(test)]
    fn expire_pending(&self, respond: &Responder) {
        self.inner.provider_headers.expire_due(respond);
    }
}

fn provider_headers_failure(message: &str) -> Value {
    json!({"headersApplied": false, "errorMessage": message})
}

pub fn runtime_preferences_result(settings: Option<&Value>, params: &Value) -> Value {
    let settings = settings.unwrap_or(&Value::Null);
    let scope = params["scope"]
        .as_str()
        .unwrap_or("runtime-materialization");
    let tool_search_mode = match settings["toolSearchMode"].as_str() {
        Some("auto") => "auto",
        Some("local") => "local",
        _ => "off",
    };
    let mut result = json!({
        "nativeSearchEnhancementsEnabled": settings["nativeSearchEnhancementsEnabled"].as_bool().unwrap_or(true),
        "toolSearchMode": tool_search_mode,
        "memoryEnabled": settings["memoryEnabled"].as_bool().unwrap_or(false),
        "askUserQuestionAutoResolutionEnabled": settings["askUserQuestionAutoResolutionEnabled"].as_bool().unwrap_or(true),
        "modelContextBudgetStrategy": "preflight-v1",
    });
    if scope == "runtime-materialization" {
        result["additionalDirectories"] = json!([]);
    }
    if scope == "user-execution"
        && let Some(shell) = integrated_terminal_shell(settings.get("integratedTerminalShell"))
    {
        result["integratedTerminalShell"] = shell;
    }
    result
}

fn integrated_terminal_shell(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    match value["mode"].as_str()? {
        "auto" => Some(json!({"mode": "auto"})),
        "shell" => {
            let dialect = value["dialect"].as_str()?;
            if !matches!(dialect, "cmd" | "git-bash") {
                return None;
            }
            let field = |name: &str| {
                value[name]
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            };
            Some(json!({
                "mode": "shell",
                "dialect": dialect,
                "id": field("id")?,
                "label": field("label")?,
                "path": field("path")?,
            }))
        }
        _ => None,
    }
}

pub fn reply_language_result(settings: Option<&Value>) -> Value {
    let language = settings
        .and_then(|settings| settings["replyLanguage"].as_str())
        .map(str::trim)
        .filter(|language| !language.is_empty() && language.chars().count() <= 256);
    json!({"language": language})
}

/// `interaction/requestProviderRuntimeHeaders` 的同步解析核心（Node
/// `AccountProviderRequestAuthService` + `resolveCurrentAccountAccess` 的 NIBI 口径）。
///
/// NIBI 当前官方模板均为 API Key，账号型 Provider 的套餐业务已下线；这里仍按协议校验
/// `accountAccess` 与当前 family 选择，只在 `start-plan` 且凭据里有 `nibi-jwttoken` 时返回
/// `headersApplied:true`，其余场景显式返回 `headersApplied:false` 的错误说明，绝不回传空凭据。
pub fn provider_runtime_headers_result(
    params: &Value,
    settings: Option<&Value>,
    load_credential: &CredentialLookup,
) -> Value {
    let unavailable = |message: String| provider_headers_failure(&message);
    let Some(account_access) = params
        .get("accountAccess")
        .filter(|value| value.is_object())
    else {
        return unavailable("Provider request auth is unavailable".to_owned());
    };
    let provider_id = params["providerId"].as_str().unwrap_or_default().to_owned();
    let account_type = account_access["accountType"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mode = account_access["mode"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let settings = settings.unwrap_or(&Value::Null);
    if settings["providerFamilyDomain"].as_str() != Some(account_type.as_str()) {
        return unavailable(format!(
            "Account request credential is unavailable: {provider_id}"
        ));
    }
    let identity_key = format!("oauth:{account_type}:user_info");
    let identity = match load_credential(&identity_key) {
        Ok(Some(raw)) => identity_from_user_info(&raw, &account_type),
        Ok(None) => None,
        Err(error) => return unavailable(error),
    };
    if identity.is_none() {
        return unavailable(format!(
            "Account request credential is unavailable: {provider_id}"
        ));
    }
    if mode != "start-plan" {
        return unavailable(format!(
            "account provider {provider_id} ({mode}) is not available without the NIBI app"
        ));
    }
    let token = match load_credential("nibi-jwttoken") {
        Ok(Some(token)) if !token.trim().is_empty() => token,
        Ok(_) => {
            return unavailable(format!(
                "Account request credential is unavailable: {provider_id}"
            ));
        }
        Err(error) => return unavailable(error),
    };
    json!({
        "headersApplied": true,
        "requestAuth": {"apiKey": token}
    })
}

fn identity_from_user_info(raw: &str, family: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let text = |name: &str| parsed.get(name).and_then(Value::as_str);
    let id =
        if let (Some(id), Some(_), Some(_)) = (text("id"), text("username"), text("displayName")) {
            id.to_owned()
        } else if family == "zai" && parsed.is_object() {
            let id = text("user_id").unwrap_or("unknown");
            let name = text("name").map(str::trim).unwrap_or_default();
            let email = text("email").unwrap_or_default();
            if name.is_empty() && email.is_empty() && id == "unknown" {
                return None;
            }
            id.to_owned()
        } else {
            return None;
        };
    (!id.trim().is_empty()).then_some(id)
}

fn provider_headers_key(params: &Value) -> Option<String> {
    let request_id = params.get("requestId")?.as_str()?;
    let session_id = params.get("sessionId")?.as_str()?;
    let workspace = params.get("workspace")?;
    let workspace_key = workspace.get("workspaceKey")?.as_str()?;
    Some(format!(
        "{workspace_key}\u{1f}{session_id}\u{1f}{request_id}"
    ))
}

fn require_non_empty_string(params: &Value, key: &str) -> Result<(), String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|_| ())
        .ok_or_else(|| format!("{key} must be a non-empty string"))
}

fn validate_runtime_preferences_params(params: &Value) -> Result<(), String> {
    if !params.is_object() {
        return Err("params must be an object".to_owned());
    }
    require_non_empty_string(params, "sessionId")?;
    match params.get("scope").and_then(Value::as_str) {
        Some("runtime-materialization" | "user-execution") => Ok(()),
        _ => Err("scope must be runtime-materialization or user-execution".to_owned()),
    }
}

fn validate_reply_language_params(params: &Value) -> Result<(), String> {
    if !params.is_object() {
        return Err("params must be an object".to_owned());
    }
    require_non_empty_string(params, "sessionId")
}

fn validate_browser_list_params(params: &Value) -> Result<(), String> {
    if !params.is_object() {
        return Err("params must be an object".to_owned());
    }
    for key in [
        "requestId",
        "sessionId",
        "workspaceKey",
        "workspacePath",
        "clientMode",
        "sessionContext",
    ] {
        require_non_empty_string(params, key)?;
    }
    Ok(())
}

fn validate_browser_execute_params(params: &Value) -> Result<(), String> {
    if !params.is_object() {
        return Err("params must be an object".to_owned());
    }
    require_non_empty_string(params, "requestId")?;
    require_non_empty_string(params, "sessionId")?;
    if !params.get("command").is_some_and(Value::is_object) {
        return Err("command must be an object".to_owned());
    }
    Ok(())
}

fn validate_empty_automation_params(params: &Value, label: &str) -> Result<(), String> {
    let object = params
        .as_object()
        .ok_or_else(|| format!("{label} params must be an object"))?;
    if let Some(key) = object.keys().next() {
        return Err(format!("{label} params has unknown field {key}"));
    }
    Ok(())
}

fn validate_provider_headers_params(params: &Value) -> Result<(), String> {
    if !params.is_object() {
        return Err("params must be an object".to_owned());
    }
    for key in ["requestId", "sessionId", "providerId"] {
        require_non_empty_string(params, key)?;
    }
    let workspace = params
        .get("workspace")
        .filter(|value| value.is_object())
        .ok_or_else(|| "workspace must be an object".to_owned())?;
    require_non_empty_string(workspace, "workspacePath")?;
    require_non_empty_string(workspace, "workspaceKey")?;
    let selection = params
        .get("modelSelection")
        .filter(|value| value.is_object())
        .ok_or_else(|| "modelSelection must be an object".to_owned())?;
    require_non_empty_string(selection, "providerId")?;
    require_non_empty_string(selection, "modelId")?;
    match params.get("reason").and_then(Value::as_str) {
        Some("model-request") => {}
        _ => return Err("reason must be model-request".to_owned()),
    }
    if let Some(turn_id) = params.get("turnId")
        && !turn_id
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("turnId must be a non-empty string".to_owned());
    }
    if let Some(account_access) = params.get("accountAccess") {
        validate_account_access(account_access)?;
    }
    for key in ["expectedAccountScope", "rejectedProjectTokenFingerprint"] {
        if let Some(value) = params.get(key) {
            let valid = value.as_str().is_some_and(|text| {
                text.len() == 64
                    && text
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            });
            if !valid {
                return Err(format!("{key} must be 64 lowercase hex characters"));
            }
        }
    }
    Ok(())
}

fn validate_account_access(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "accountAccess must be an object".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "type" | "accountType" | "mode" | "entitled") {
            return Err(format!("accountAccess has unknown field {key}"));
        }
    }
    if object.get("type").and_then(Value::as_str) != Some("zhipu-account") {
        return Err("accountAccess.type must be zhipu-account".to_owned());
    }
    if !matches!(
        object.get("accountType").and_then(Value::as_str),
        Some("zai" | "bigmodel")
    ) {
        return Err("accountAccess.accountType must be zai or bigmodel".to_owned());
    }
    if !matches!(
        object.get("mode").and_then(Value::as_str),
        Some("start-plan" | "individual-coding-plan" | "team-coding-plan")
    ) {
        return Err("accountAccess.mode is invalid".to_owned());
    }
    if !object.get("entitled").is_some_and(Value::is_boolean) {
        return Err("accountAccess.entitled must be a boolean".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use smol::channel::{Receiver, unbounded};

    fn test_router(
        settings: Value,
        credentials: BTreeMap<&'static str, &'static str>,
        timeout: Duration,
    ) -> ReverseRouter {
        let settings_for_loader = settings.clone();
        let settings_loader: SettingsLoader = Arc::new(move || Some(settings_for_loader.clone()));
        let credentials: Arc<BTreeMap<String, String>> = Arc::new(
            credentials
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect(),
        );
        let lookup: CredentialLookup = Arc::new(move |key| Ok(credentials.get(key).cloned()));
        let resolver: ProviderResolver = Arc::new(move |params| {
            Ok(provider_runtime_headers_result(
                params,
                Some(&settings),
                &lookup,
            ))
        });
        ReverseRouter::with_parts(settings_loader, resolver, timeout)
    }

    fn test_responder() -> (Responder, Receiver<ReverseResponse>) {
        let (sender, receiver) = unbounded();
        let responder: Responder = Arc::new(move |response| {
            let _ = sender.try_send(response);
        });
        (responder, receiver)
    }

    fn provider_params(workspace_key: &str, request_id: &str) -> Value {
        json!({
            "requestId": request_id,
            "sessionId": "s1",
            "workspace": {"workspacePath": "/w", "workspaceKey": workspace_key},
            "modelSelection": {"providerId": "zai-start", "modelId": "GLM-5.3"},
            "providerId": "zai-start",
            "accountAccess": {
                "type": "zhipu-account",
                "accountType": "zai",
                "mode": "start-plan",
                "entitled": true
            },
            "reason": "model-request"
        })
    }

    fn provider_settings() -> Value {
        json!({"providerFamilyDomain": "zai"})
    }

    fn provider_credentials() -> BTreeMap<&'static str, &'static str> {
        BTreeMap::from([
            (
                "oauth:zai:user_info",
                r#"{"id":"u1","username":"user","displayName":"User"}"#,
            ),
            ("nibi-jwttoken", "fixture-jwt"),
        ])
    }

    #[test]
    fn routes_sync_reverse_requests_with_validation_and_fallbacks() {
        let router = test_router(
            json!({
                "memoryEnabled": true,
                "toolSearchMode": "local",
                "replyLanguage": "简体中文"
            }),
            BTreeMap::new(),
            Duration::from_secs(1),
        );
        let (respond, receiver) = test_responder();

        router.dispatch(
            json!(1),
            METHOD_RUNTIME_PREFERENCES,
            &json!({"sessionId": "s1", "scope": "runtime-materialization"}),
            respond.clone(),
        );
        let response = receiver.try_recv().expect("runtime preferences");
        assert_eq!(response.id, json!(1));
        let value = response.result.expect("result");
        assert_eq!(value["memoryEnabled"], true);
        assert_eq!(value["toolSearchMode"], "local");
        assert_eq!(value["additionalDirectories"], json!([]));

        router.dispatch(
            json!(2),
            METHOD_REPLY_LANGUAGE,
            &json!({"sessionId": "s1"}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("reply language").result.unwrap(),
            json!({"language": "简体中文"})
        );

        router.dispatch(
            json!(3),
            METHOD_RUNTIME_PREFERENCES,
            &json!({"sessionId": "s1", "scope": "bogus"}),
            respond.clone(),
        );
        let invalid = receiver.try_recv().expect("invalid params");
        assert_eq!(invalid.result.unwrap_err().code, INVALID_PARAMS_CODE);

        router.dispatch(
            json!(4),
            METHOD_SUBAGENTS_RUNTIME_CONFIG,
            &json!({"sessionId": "s1"}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("subagents").result.unwrap(),
            json!({"kind": "built-in-fallback"})
        );

        router.dispatch(
            json!(5),
            METHOD_BROWSER_LIST,
            &json!({
                "requestId": "b1",
                "sessionId": "s1",
                "workspaceKey": "/w",
                "workspacePath": "/w",
                "clientMode": "desktop-continuous",
                "sessionContext": "live"
            }),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("browser list").result.unwrap(),
            json!({"browsers": []})
        );

        router.dispatch(
            json!(6),
            METHOD_BROWSER_EXECUTE,
            &json!({"requestId": "b2", "sessionId": "s1", "command": {"method": "getState"}}),
            respond.clone(),
        );
        let execute = receiver
            .try_recv()
            .expect("browser execute")
            .result
            .unwrap();
        assert_eq!(execute["ok"], false);
        assert_eq!(execute["error"]["code"], "backend_unavailable");
        assert_eq!(execute["elapsedMs"], 0);

        router.dispatch(
            json!(7),
            METHOD_AUTOMATION_LIST,
            &json!({}),
            respond.clone(),
        );
        assert_eq!(
            receiver
                .try_recv()
                .expect("automation list")
                .result
                .unwrap(),
            json!({"automations": []})
        );
        router.dispatch(
            json!(8),
            METHOD_AUTOMATION_CHECK_TASK_BINDING,
            &json!({"targetTaskId": "task-1"}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("binding").result.unwrap(),
            json!({"bound": false})
        );
        router.dispatch(
            json!(9),
            METHOD_AUTOMATION_CREATE,
            &json!({"cronExpr": "* * * * *", "prompt": "x"}),
            respond.clone(),
        );
        assert_eq!(
            receiver
                .try_recv()
                .expect("automation create")
                .result
                .unwrap_err()
                .code,
            INTERNAL_ERROR_CODE
        );

        let envelope = json!({
            "callerSessionId": "caller",
            "callId": "call-1",
            "workspacePath": "/w",
            "input": {"query": "alpha"}
        });
        router.dispatch(
            json!(10),
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &envelope,
            respond.clone(),
        );
        let list_projects = receiver.try_recv().expect("app control").result.unwrap();
        assert_eq!(list_projects["ok"], false);
        assert_eq!(list_projects["error"]["code"], "unavailable");

        router.dispatch(
            json!(11),
            METHOD_APP_CONTROL_CANCEL,
            &json!({
                "callerSessionId": "caller",
                "callId": "call-1",
                "workspacePath": "/w",
                "input": {}
            }),
            respond.clone(),
        );
        assert_eq!(
            receiver
                .try_recv()
                .expect("app control cancel")
                .result
                .unwrap(),
            json!({"ok": true, "result": {}})
        );

        router.dispatch(
            json!(12),
            METHOD_APP_CONTROL_LIST_PROJECTS,
            &json!({"callerSessionId": "caller"}),
            respond.clone(),
        );
        let invalid_envelope = receiver
            .try_recv()
            .expect("invalid envelope")
            .result
            .unwrap();
        assert_eq!(invalid_envelope["ok"], false);
        assert_eq!(invalid_envelope["error"]["code"], "invalid_input");

        router.dispatch(
            json!(13),
            METHOD_TOPIC_READ,
            &json!({
                "requestId": "t1",
                "taskId": "task",
                "inputId": "in",
                "authorizationId": "auth",
                "messageId": "m",
                "resourceIndex": 0
            }),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("topic").result.unwrap_err().code,
            INTERNAL_ERROR_CODE
        );

        router.dispatch(json!(14), "unknown/method", &json!({}), respond.clone());
        assert_eq!(
            receiver
                .try_recv()
                .expect("unknown")
                .result
                .unwrap_err()
                .code,
            JOB_NOT_FOUND_CODE
        );

        router.dispatch(json!(15), METHOD_PROVIDER_HEADERS, &json!({}), respond);
        assert_eq!(
            receiver
                .try_recv()
                .expect("provider invalid")
                .result
                .unwrap_err()
                .code,
            INVALID_PARAMS_CODE
        );
    }

    #[test]
    fn provider_headers_returns_account_token_and_fails_closed_without_it() {
        let router = test_router(
            provider_settings(),
            provider_credentials(),
            Duration::from_secs(1),
        );
        let (respond, receiver) = test_responder();
        router.dispatch(
            json!("provider-1"),
            METHOD_PROVIDER_HEADERS,
            &provider_params("/w", "req-1"),
            respond,
        );
        let response = receiver.recv_blocking().expect("provider headers response");
        assert_eq!(response.id, json!("provider-1"));
        let value = response.result.expect("result");
        assert_eq!(value["headersApplied"], true);
        assert_eq!(value["requestAuth"]["apiKey"], "fixture-jwt");
        assert_eq!(router.pending_provider_count(), 0);

        let router = test_router(
            provider_settings(),
            BTreeMap::from([(
                "oauth:zai:user_info",
                r#"{"id":"u1","username":"user","displayName":"User"}"#,
            )]),
            Duration::from_secs(1),
        );
        let (respond, receiver) = test_responder();
        router.dispatch(
            json!(2),
            METHOD_PROVIDER_HEADERS,
            &provider_params("/w", "req-2"),
            respond,
        );
        let value = receiver
            .recv_blocking()
            .expect("provider failure response")
            .result
            .expect("result");
        assert_eq!(value["headersApplied"], false);
        assert!(
            value["errorMessage"].as_str().is_some_and(
                |message| message.contains("Account request credential is unavailable")
            )
        );
        assert!(value.get("requestAuth").is_none());

        // 未配置账号访问：显式失败，不读凭据。
        let router = test_router(provider_settings(), BTreeMap::new(), Duration::from_secs(1));
        let (respond, receiver) = test_responder();
        let mut params = provider_params("/w", "req-3");
        params
            .as_object_mut()
            .expect("object")
            .remove("accountAccess");
        router.dispatch(json!(3), METHOD_PROVIDER_HEADERS, &params, respond);
        let value = receiver
            .recv_blocking()
            .expect("provider unavailable response")
            .result
            .expect("result");
        assert_eq!(value["headersApplied"], false);
        assert_eq!(
            value["errorMessage"],
            "Provider request auth is unavailable"
        );
    }

    #[test]
    fn provider_headers_cancellation_drops_pending_without_reply() {
        let settings_loader: SettingsLoader = Arc::new(|| Some(provider_settings()));
        let resolver: ProviderResolver = Arc::new(|_| {
            thread::sleep(Duration::from_millis(150));
            Ok(json!({"headersApplied": true, "requestAuth": {"apiKey": "late"}}))
        });
        let router = ReverseRouter::with_parts(settings_loader, resolver, Duration::from_secs(1));
        let (respond, receiver) = test_responder();
        let params = provider_params("/w", "req-cancel");
        router.dispatch(json!(1), METHOD_PROVIDER_HEADERS, &params, respond.clone());
        assert!(router.handle_notification(
            METHOD_PROVIDER_HEADERS_CANCELLED,
            &json!({
                "requestId": "req-cancel",
                "sessionId": "s1",
                "workspace": {"workspacePath": "/w", "workspaceKey": "/w"}
            })
        ));
        assert_eq!(router.pending_provider_count(), 0);
        // 不同 workspace 的取消不能影响其他请求；这里用相同 key 已被移除，迟到结果不得回包。
        thread::sleep(Duration::from_millis(220));
        assert!(
            receiver.try_recv().is_err(),
            "cancelled provider request must not reply late"
        );
        assert_eq!(router.pending_provider_count(), 0);
    }

    #[test]
    fn provider_headers_timeout_replies_once_and_ignores_late_result() {
        let settings_loader: SettingsLoader = Arc::new(|| Some(provider_settings()));
        let (started_tx, started_rx) = unbounded();
        let (release_tx, release_rx) = unbounded::<()>();
        let resolver: ProviderResolver = Arc::new(move |_| {
            let _ = started_tx.try_send(());
            let _ = release_rx.recv_blocking();
            Ok(json!({"headersApplied": true, "requestAuth": {"apiKey": "late"}}))
        });
        let router =
            ReverseRouter::with_parts(settings_loader, resolver, Duration::from_millis(30));
        let (respond, receiver) = test_responder();
        router.dispatch(
            json!("timeout-1"),
            METHOD_PROVIDER_HEADERS,
            &provider_params("/w", "req-timeout"),
            respond.clone(),
        );
        started_rx
            .recv_blocking()
            .expect("resolver worker should start");
        assert_eq!(router.pending_provider_count(), 1);
        thread::sleep(Duration::from_millis(60));
        router.expire_pending(&respond);
        let response = receiver.try_recv().expect("timeout response");
        assert_eq!(response.id, json!("timeout-1"));
        let value = response.result.expect("result");
        assert_eq!(value["headersApplied"], false);
        assert_eq!(
            value["errorMessage"],
            "Requesting the account credentials timed out"
        );
        assert_eq!(router.pending_provider_count(), 0);
        let _ = release_tx.try_send(());
        thread::sleep(Duration::from_millis(80));
        assert!(
            receiver.try_recv().is_err(),
            "timed out provider request must not reply twice"
        );
    }

    #[test]
    fn provider_headers_cancel_requires_matching_workspace_and_session() {
        let settings_loader: SettingsLoader = Arc::new(|| Some(provider_settings()));
        let resolver: ProviderResolver = Arc::new(|_| {
            thread::sleep(Duration::from_millis(80));
            Ok(json!({"headersApplied": true, "requestAuth": {"apiKey": "ok"}}))
        });
        let router = ReverseRouter::with_parts(settings_loader, resolver, Duration::from_secs(1));
        let (respond, receiver) = test_responder();
        router.dispatch(
            json!(9),
            METHOD_PROVIDER_HEADERS,
            &provider_params("/workspace-a", "req-a"),
            respond,
        );
        assert!(router.handle_notification(
            METHOD_PROVIDER_HEADERS_CANCELLED,
            &json!({
                "requestId": "req-a",
                "sessionId": "s1",
                "workspace": {"workspacePath": "/other", "workspaceKey": "/workspace-b"}
            })
        ));
        assert_eq!(router.pending_provider_count(), 1);
        let response = receiver
            .recv_blocking()
            .expect("other workspace cancel must not drop request");
        assert_eq!(response.result.expect("result")["headersApplied"], true);
    }

    #[test]
    fn settings_and_reply_language_pure_results_keep_defaults() {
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
        assert_eq!(materialization["additionalDirectories"], json!([]));
        assert!(materialization.get("integratedTerminalShell").is_none());

        let execution =
            runtime_preferences_result(Some(&settings), &json!({"scope": "user-execution"}));
        assert_eq!(execution["integratedTerminalShell"]["dialect"], "git-bash");
        assert!(execution.get("additionalDirectories").is_none());

        let defaults = runtime_preferences_result(None, &json!({}));
        assert_eq!(defaults["nativeSearchEnhancementsEnabled"], true);
        assert_eq!(defaults["toolSearchMode"], "off");
        assert_eq!(defaults["memoryEnabled"], false);
        assert_eq!(defaults["askUserQuestionAutoResolutionEnabled"], true);
        assert_eq!(defaults["modelContextBudgetStrategy"], "preflight-v1");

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
    fn automation_reverse_requests_use_real_service() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-reverse-automation-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let service = Arc::new(
            crate::automation::AutomationService::open(&dir.join("tasks-index.sqlite"))
                .expect("service"),
        );
        service.set_active_workspace("/workspace/reverse", None);
        let router = ReverseRouter::with_app_control_and_automation(None, Some(service));
        let (respond, receiver) = test_responder();

        router.dispatch(
            json!(1),
            METHOD_AUTOMATION_CREATE,
            &json!({
                "title": "reverse",
                "cronExpr": "0 9 * * *",
                "prompt": "生成日报",
                "recurring": true
            }),
            respond.clone(),
        );
        let created = receiver.try_recv().expect("create").result.expect("ok");
        let automation = &created["automation"];
        assert_eq!(automation["title"], "reverse");
        assert!(automation.get("workspacePath").is_none());
        let id = automation["automationId"].as_str().unwrap().to_owned();

        router.dispatch(
            json!(2),
            METHOD_AUTOMATION_LIST,
            &json!({}),
            respond.clone(),
        );
        let listed = receiver.try_recv().expect("list").result.expect("ok");
        assert_eq!(listed["automations"].as_array().unwrap().len(), 1);
        assert_eq!(listed["automations"][0]["automationId"], id);

        router.dispatch(
            json!(3),
            METHOD_AUTOMATION_UPDATE,
            &json!({"automationId": id, "title": "改名"}),
            respond.clone(),
        );
        let updated = receiver.try_recv().expect("update").result.expect("ok");
        assert_eq!(updated["automation"]["title"], "改名");

        router.dispatch(
            json!(4),
            METHOD_AUTOMATION_CHECK_TASK_BINDING,
            &json!({"targetTaskId": "task-1"}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("binding").result.unwrap(),
            json!({"bound": false})
        );

        router.dispatch(
            json!(5),
            METHOD_AUTOMATION_CREATE,
            &json!({"cronExpr": "* * * * *"}),
            respond.clone(),
        );
        assert_eq!(
            receiver
                .try_recv()
                .expect("invalid")
                .result
                .unwrap_err()
                .code,
            INVALID_PARAMS_CODE
        );

        router.dispatch(
            json!(6),
            METHOD_AUTOMATION_DELETE,
            &json!({"automationId": id}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().expect("delete").result.unwrap(),
            json!({"deleted": true})
        );

        router.dispatch(
            json!(7),
            METHOD_AUTOMATION_UPDATE,
            &json!({"automationId": id, "title": "已删除"}),
            respond.clone(),
        );
        let missing = receiver.try_recv().expect("missing").result.unwrap_err();
        assert_eq!(missing.code, INTERNAL_ERROR_CODE);
        assert_eq!(
            missing.message,
            "Scheduled task not found in the current workspace."
        );
    }

    struct NoRedirectMockTransport {
        requests: Arc<Mutex<Vec<crate::http::HttpRequest>>>,
        response: Result<crate::http::HttpResponse, String>,
    }

    impl crate::http::HttpTransport for NoRedirectMockTransport {
        fn execute(
            &self,
            _request: &crate::http::HttpRequest,
        ) -> Result<crate::http::HttpResponse, String> {
            panic!("Bot/Webhook outbound requests MUST call execute_no_redirect");
        }

        fn execute_no_redirect(
            &self,
            request: &crate::http::HttpRequest,
        ) -> Result<crate::http::HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.response.clone()
        }
    }

    fn temp_bot_dir(label: &str) -> std::path::PathBuf {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-reverse-bot-{label}-{}-{suffix}",
            std::process::id()
        ))
    }

    #[test]
    fn channel_reply_routes_to_bot_bridge_using_no_redirect_and_redacts_errors() {
        let dir = temp_bot_dir("reply");
        let channel = crate::bots::BotChannelConfig {
            id: "wh-rev".to_owned(),
            name: "Reverse Webhook".to_owned(),
            kind: crate::bots::BotChannelKind::Webhook,
            enabled: true,
            region: crate::bots::FeishuRegion::Feishu,
            app_id: None,
            default_chat_id: Some("chat-1".to_owned()),
            webhook_url: Some("http://127.0.0.1:18081/hook?token=WH_URL_SECRET".to_owned()),
            auth_header_name: None,
            credential_ref: None,
            signing_secret_ref: Some(crate::bots::build_bot_signing_secret_ref("wh-rev")),
            secret_hint: Some(crate::bots::mask_secret("REV_SECRET_12345")),
            allow_group_threads: true,
            allow_loopback_http: true,
            updated_at_ms: 1_760_000_000_000,
        };
        crate::bots::save_bot_channels(&dir, &[channel]).expect("save channels");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(NoRedirectMockTransport {
            requests: requests.clone(),
            response: Ok(crate::http::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"id":"wh-msg-42"}"#.to_vec(),
            }),
        });
        let resolver: crate::bots::BotCredentialResolver = Arc::new(|cred_ref| {
            (cred_ref == "bot:wh-rev:webhook-secret").then(|| "REV_SECRET_12345".to_owned())
        });
        let bridge = Arc::new(crate::bots::BotReverseBridge::new(
            dir.clone(),
            transport,
            resolver.clone(),
            Arc::new(crate::bots::TopicResourceStore::default()),
        ));
        bridge
            .register_reply_target(
                "task-r1",
                Some("in-r1"),
                crate::bots::BotDeliveryTarget {
                    provider: "webhook".to_owned(),
                    bot_id: "wh-rev".to_owned(),
                    provider_user_id: "chat-1".to_owned(),
                    chat_type: "group".to_owned(),
                    thread_id: Some("th-1".to_owned()),
                    root_message_id: Some("msg-1".to_owned()),
                },
            )
            .expect("register target");

        let router = ReverseRouter::new().with_bot_bridge(bridge);
        let (respond, receiver) = test_responder();

        // 未绑定会话拒绝发送
        router.dispatch(
            json!(1),
            METHOD_CHANNEL_REPLY,
            &json!({
                "taskId": "task-unbound",
                "inputId": "in-x",
                "toolCallId": "c1",
                "parts": [{"type": "text", "text": "hello"}]
            }),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().unwrap().result.unwrap_err().code,
            INTERNAL_ERROR_CODE
        );
        assert!(requests.lock().unwrap().is_empty());

        // 已绑定目标经 execute_no_redirect 发送
        router.dispatch(
            json!(2),
            METHOD_CHANNEL_REPLY,
            &json!({
                "taskId": "task-r1",
                "inputId": "in-r1",
                "toolCallId": "c2",
                "parts": [
                    {"type": "text", "text": "结果已就绪"},
                    {"type": "mentionName", "name": "Bob"}
                ]
            }),
            respond.clone(),
        );
        let ok = receiver.try_recv().unwrap().result.expect("reply ok");
        assert_eq!(ok["delivered"], true);
        assert_eq!(ok["channelId"], "wh-rev");
        assert_eq!(ok["providerMessageId"], "wh-msg-42");
        assert_eq!(ok["linkProfile"], crate::bots::BOT_LINK_PROFILE);
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert!(captured[0].headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("X-Nibi-Link-Profile") && v == crate::bots::BOT_LINK_PROFILE
        }));
        let body: Value = serde_json::from_slice(captured[0].body.as_deref().unwrap()).unwrap();
        assert!(body["text"].as_str().unwrap_or("").contains("@Bob"));
        assert!(body["text"].as_str().unwrap_or("").contains("结果已就绪"));
        drop(captured);

        // 出站错误脱敏
        let fail_bridge = Arc::new(crate::bots::BotReverseBridge::new(
            dir.clone(),
            Arc::new(NoRedirectMockTransport {
                requests: Arc::new(Mutex::new(Vec::new())),
                response: Err(
                    "timeout http://127.0.0.1:18081/hook?token=WH_URL_SECRET secret=REV_SECRET_12345"
                        .to_owned(),
                ),
            }),
            resolver,
            Arc::new(crate::bots::TopicResourceStore::default()),
        ));
        fail_bridge
            .register_reply_target(
                "task-r1",
                Some("in-r1"),
                crate::bots::BotDeliveryTarget {
                    provider: "webhook".to_owned(),
                    bot_id: "wh-rev".to_owned(),
                    provider_user_id: "chat-1".to_owned(),
                    chat_type: "private".to_owned(),
                    thread_id: None,
                    root_message_id: None,
                },
            )
            .expect("bind fail");
        let fail_router = ReverseRouter::new().with_bot_bridge(fail_bridge);
        fail_router.dispatch(
            json!(3),
            METHOD_CHANNEL_REPLY,
            &json!({
                "taskId": "task-r1",
                "inputId": "in-r1",
                "toolCallId": "c3",
                "parts": [{"type": "text", "text": "retry"}]
            }),
            respond,
        );
        let err = receiver.try_recv().unwrap().result.unwrap_err();
        assert_eq!(err.code, INTERNAL_ERROR_CODE);
        assert!(!err.message.contains("WH_URL_SECRET"));
        assert!(!err.message.contains("REV_SECRET_12345"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn topic_resource_read_and_cancel_enforce_workspace_isolation() {
        let topics = Arc::new(crate::bots::TopicResourceStore::default());
        topics
            .insert(
                Some("/same"),
                Some("remote://node/app"),
                "task-t1",
                "msg-t1",
                0,
                crate::bots::TopicResourceEntry {
                    reference: "artifact:t1".to_owned(),
                    file_name: "report.txt".to_owned(),
                    mime: "text/plain".to_owned(),
                    data: b"ok-bytes".to_vec(),
                },
            )
            .expect("insert");
        let bridge = Arc::new(crate::bots::BotReverseBridge::new(
            temp_bot_dir("unused"),
            Arc::new(NoRedirectMockTransport {
                requests: Arc::new(Mutex::new(Vec::new())),
                response: Err("unused".to_owned()),
            }),
            Arc::new(|_| None),
            topics.clone(),
        ));
        let router = ReverseRouter::new().with_bot_bridge(bridge);
        let (respond, receiver) = test_responder();

        // 仅传相同 workspacePath（缺 workspaceIdentity）必须拒绝
        router.dispatch(
            json!(1),
            METHOD_TOPIC_READ,
            &json!({
                "requestId": "req-mismatch",
                "taskId": "task-t1",
                "inputId": "in-1",
                "authorizationId": "auth-1",
                "messageId": "msg-t1",
                "resourceIndex": 0,
                "workspacePath": "/same"
            }),
            respond.clone(),
        );
        let err = receiver.try_recv().unwrap().result.unwrap_err();
        assert_eq!(err.code, INTERNAL_ERROR_CODE);
        assert!(err.message.contains("workspace mismatch"));

        // 匹配 workspaceIdentity 读取成功
        router.dispatch(
            json!(2),
            METHOD_TOPIC_READ,
            &json!({
                "requestId": "req-ok",
                "taskId": "task-t1",
                "inputId": "in-1",
                "authorizationId": "auth-1",
                "messageId": "msg-t1",
                "resourceIndex": 0,
                "workspacePath": "/same",
                "workspaceIdentity": "remote://node/app"
            }),
            respond.clone(),
        );
        let ok = receiver.try_recv().unwrap().result.expect("read ok");
        assert_eq!(ok["ref"], "artifact:t1");
        assert_eq!(ok["fileName"], "report.txt");
        assert_eq!(ok["bytes"], 8);
        assert_eq!(ok["workspaceKey"], "remote://node/app");
        assert_eq!(ok["linkProfile"], crate::bots::BOT_LINK_PROFILE);

        // cancel RPC 取消进行中读取
        topics.register_pending("req-c1", "task-t1");
        router.dispatch(
            json!(3),
            METHOD_TOPIC_CANCEL,
            &json!({"requestId": "req-c1", "taskId": "task-t1"}),
            respond.clone(),
        );
        assert_eq!(
            receiver.try_recv().unwrap().result.unwrap(),
            json!({"cancelled": true})
        );
        router.dispatch(
            json!(4),
            METHOD_TOPIC_READ,
            &json!({
                "requestId": "req-c1",
                "taskId": "task-t1",
                "inputId": "in-1",
                "authorizationId": "auth-1",
                "messageId": "msg-t1",
                "resourceIndex": 0,
                "workspacePath": "/same",
                "workspaceIdentity": "remote://node/app"
            }),
            respond.clone(),
        );
        assert!(
            receiver
                .try_recv()
                .unwrap()
                .result
                .unwrap_err()
                .message
                .contains("cancelled")
        );

        // cancel 通知同样生效
        topics.register_pending("req-c2", "task-t1");
        assert!(router.handle_notification(
            METHOD_TOPIC_CANCEL,
            &json!({"requestId": "req-c2", "taskId": "task-t1"})
        ));
        router.dispatch(
            json!(5),
            METHOD_TOPIC_READ,
            &json!({
                "requestId": "req-c2",
                "taskId": "task-t1",
                "inputId": "in-1",
                "authorizationId": "auth-1",
                "messageId": "msg-t1",
                "resourceIndex": 0,
                "workspacePath": "/same",
                "workspaceIdentity": "remote://node/app"
            }),
            respond,
        );
        assert!(
            receiver
                .try_recv()
                .unwrap()
                .result
                .unwrap_err()
                .message
                .contains("cancelled")
        );
    }
}
