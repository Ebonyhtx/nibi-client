//! 插件 UI bridge 与 `ui.surfaces[]` 投影（W2-04）。
//!
//! 封装 Rust 内核的 `mcp/ui*` 协议族（实例凭证、资源读取、订阅、页面工具调用、
//! App tools 注册/认领/回执、sampling），参数形状与 `kernel/crates/protocol-nibi/src/mcp_rpc.rs`
//! 的 strict schema 对齐；同时从插件清单 `ui.surfaces[]` 解析并投影可用的 UI 面板入口
//! （与 Node `parsePluginUiSurfaces` / `listPluginUiSurfaces` 同口径）。
//!
//! 边界：GPUI 原生壳当前没有 WebView 宿主（W2-08），本轮只落 Host 侧协议封装、状态与
//! surfaces 元数据，真实页面渲染/沙箱仍由后续 WebView 任务接管。实例 `token` 是凭据，
//! 只留在内存，不写日志、不展示。

use std::collections::BTreeMap;
use std::fmt;
use std::fs;

use serde_json::{Map, Value, json};

use crate::extensions::PluginRecord;
use crate::kernel::KernelClient;

pub const MCP_APPS_UI_RESOURCE_SCHEME: &str = "ui://";
pub const MCP_APPS_RESOURCE_URI_MAX_CHARS: usize = 2048;
pub const MCP_APPS_SURFACE_ID_MAX_CHARS: usize = 128;
const SURFACE_TITLE_MAX_CHARS: usize = 200;
const SURFACE_ICON_MAX_CHARS: usize = 2048;

// ── 内核请求抽象（测试可注入 mock） ────────────────────────────────────────

pub trait KernelRequester {
    fn request(&self, method: &str, params: Value) -> Result<Value, String>;
}

impl KernelRequester for KernelClient {
    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        KernelClient::request(self, method, params)
    }
}

impl<T: KernelRequester + ?Sized> KernelRequester for std::sync::Arc<T> {
    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        (**self).request(method, params)
    }
}

// ── 插件 UI 面板入口（ui.surfaces[]） ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginUiTitle {
    Text(String),
    Localized(BTreeMap<String, String>),
}

impl PluginUiTitle {
    pub fn display(&self, locale: Option<&str>) -> String {
        match self {
            PluginUiTitle::Text(text) => text.clone(),
            PluginUiTitle::Localized(map) => locale
                .and_then(|locale| map.get(locale))
                .or_else(|| map.get("zh-CN"))
                .or_else(|| map.get("en-US"))
                .or_else(|| map.values().next())
                .cloned()
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginUiSurface {
    pub plugin_id: String,
    pub plugin_name: String,
    pub id: String,
    pub title: PluginUiTitle,
    pub icon: Option<String>,
    /// 运行时 namespaced server 名：`plugin:<name>:<declaredServer>`。
    pub server: String,
    pub resource_uri: String,
    pub availability: String,
    pub slot: Option<String>,
}

fn manifest_view(raw: &Value) -> Option<&Map<String, Value>> {
    let object = raw.as_object()?;
    if let Some(extension) = object
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| {
            extensions
                .get("dev.nibi.ext")
                .or_else(|| extensions.get("com.nibistudio.nibi"))
        })
        .and_then(Value::as_object)
    {
        return Some(extension);
    }
    Some(object)
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn read_surface_id(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    if text.is_empty() || text.chars().count() > MCP_APPS_SURFACE_ID_MAX_CHARS {
        return None;
    }
    let mut chars = text.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphanumeric() {
        return None;
    }
    chars
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        .then(|| text.to_owned())
}

fn read_surface_title(value: Option<&Value>) -> Option<PluginUiTitle> {
    let value = value?;
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        return (!trimmed.is_empty())
            .then(|| PluginUiTitle::Text(truncate_chars(trimmed, SURFACE_TITLE_MAX_CHARS)));
    }
    let object = value.as_object()?;
    let mut map = BTreeMap::new();
    for (locale, text) in object {
        let Some(text) = text.as_str() else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        map.insert(
            locale.clone(),
            truncate_chars(trimmed, SURFACE_TITLE_MAX_CHARS),
        );
    }
    (!map.is_empty()).then_some(PluginUiTitle::Localized(map))
}

/// 按 Node `parsePluginUiSurfaces` 逐项校验；非法项丢弃，不影响其余面板。
pub fn parse_manifest_ui_surfaces(
    plugin_id: &str,
    plugin_name: &str,
    manifest: &Value,
    declared_servers: &[String],
) -> Vec<PluginUiSurface> {
    let Some(view) = manifest_view(manifest) else {
        return Vec::new();
    };
    let Some(ui) = view.get("ui").and_then(Value::as_object) else {
        return Vec::new();
    };
    let Some(list) = ui.get("surfaces").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut surfaces = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for raw in list {
        let Some(object) = raw.as_object() else {
            continue;
        };
        let Some(id) = read_surface_id(object.get("id")) else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(title) = read_surface_title(object.get("title")) else {
            continue;
        };
        let declared_server = object
            .get("server")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if declared_server.is_empty()
            || !declared_servers.iter().any(|name| name == declared_server)
        {
            continue;
        }
        let resource_uri = object
            .get("resourceUri")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !resource_uri.starts_with(MCP_APPS_UI_RESOURCE_SCHEME)
            || resource_uri.chars().count() > MCP_APPS_RESOURCE_URI_MAX_CHARS
        {
            continue;
        }
        if object.get("availability").and_then(Value::as_str) != Some("session") {
            continue;
        }
        let icon = object
            .get("icon")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|icon| !icon.is_empty())
            .map(|icon| truncate_chars(icon, SURFACE_ICON_MAX_CHARS));
        let slot = match object.get("slot") {
            None => None,
            Some(Value::String(slot)) if slot == "composer.status" || slot == "nav.primary" => {
                Some(slot.clone())
            }
            Some(_) => continue,
        };
        surfaces.push(PluginUiSurface {
            plugin_id: plugin_id.to_owned(),
            plugin_name: plugin_name.to_owned(),
            id,
            title,
            icon,
            server: format!("plugin:{plugin_name}:{declared_server}"),
            resource_uri: resource_uri.to_owned(),
            availability: "session".to_owned(),
            slot,
        });
    }
    surfaces
}

/// 从插件根目录读取清单并解析 `ui.surfaces[]`。
pub fn read_plugin_ui_surfaces(plugin: &PluginRecord) -> Vec<PluginUiSurface> {
    let Some(root) = plugin.root_path.as_ref() else {
        return Vec::new();
    };
    let Some(manifest_path) = crate::extensions::PLUGIN_MANIFEST_PATHS
        .iter()
        .map(|relative| root.join(relative))
        .find(|path| path.is_file())
    else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(manifest_path) else {
        return Vec::new();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    parse_manifest_ui_surfaces(&plugin.id, &plugin.name, &raw, &plugin.mcp_servers)
}

/// 已启用插件的全部合法 UI 面板入口（禁用插件没有运行时 MCP，不投影）。
pub fn list_plugin_ui_surfaces(plugins: &[PluginRecord]) -> Vec<PluginUiSurface> {
    let mut surfaces = Vec::new();
    for plugin in plugins {
        if !plugin.enabled {
            continue;
        }
        surfaces.extend(read_plugin_ui_surfaces(plugin));
    }
    surfaces
}

// ── mcp/ui* 协议封装 ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginUiScope {
    pub workspace: std::path::PathBuf,
    pub session_id: String,
    pub plugin_id: String,
    pub server_name: String,
}

impl PluginUiScope {
    fn insert_params(&self, params: &mut Map<String, Value>) {
        let path = self.workspace.to_string_lossy().into_owned();
        params.insert(
            "workspace".to_owned(),
            json!({"workspacePath": path, "workspaceKey": path}),
        );
        params.insert("sessionId".to_owned(), json!(self.session_id));
        params.insert("pluginId".to_owned(), json!(self.plugin_id));
        params.insert("serverName".to_owned(), json!(self.server_name));
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PluginUiInstance {
    pub runtime_id: String,
    pub generation: u64,
    pub app_identity: String,
    pub token: String,
}

impl fmt::Debug for PluginUiInstance {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PluginUiInstance")
            .field("runtime_id", &self.runtime_id)
            .field("generation", &self.generation)
            .field("app_identity", &self.app_identity)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl PluginUiInstance {
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| "mcp/uiOpenInstance 返回不是对象".to_owned())?;
        let runtime_id = object
            .get("runtimeId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "mcp/uiOpenInstance 缺少 runtimeId".to_owned())?
            .to_owned();
        let generation = object
            .get("generation")
            .and_then(Value::as_u64)
            .ok_or_else(|| "mcp/uiOpenInstance 缺少 generation".to_owned())?;
        let app_identity = object
            .get("appIdentity")
            .and_then(Value::as_str)
            .unwrap_or("");
        if app_identity.len() != 64
            || !app_identity
                .chars()
                .all(|character| matches!(character, '0'..='9' | 'a'..='f'))
        {
            return Err("mcp/uiOpenInstance 返回的 appIdentity 非法".to_owned());
        }
        let token = object
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "mcp/uiOpenInstance 缺少 token".to_owned())?
            .to_owned();
        Ok(Self {
            runtime_id,
            generation,
            app_identity: app_identity.to_owned(),
            token,
        })
    }

    fn to_value(&self) -> Value {
        json!({
            "runtimeId": self.runtime_id,
            "generation": self.generation,
            "appIdentity": self.app_identity,
            "token": self.token,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenInstanceRequest {
    pub scope: PluginUiScope,
    pub scope_id: String,
    pub resource_uri: String,
    pub owner_web_contents_id: i64,
    pub account_context: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSubscription {
    pub scope: PluginUiScope,
    pub instance: PluginUiInstance,
    pub scope_id: String,
    pub generation: u64,
}

fn require_text(name: &str, value: &str, max: usize) -> Result<(), String> {
    if value.is_empty() || value.chars().count() > max {
        return Err(format!("{name} 不能为空且不超过 {max} 个字符"));
    }
    Ok(())
}

fn require_bool(value: &Value, key: &str, method: &str) -> Result<bool, String> {
    value
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("{method} 返回缺少布尔字段 {key}"))
}

pub struct PluginUiBridge<R> {
    requester: R,
}

impl<R: KernelRequester> PluginUiBridge<R> {
    pub fn new(requester: R) -> Self {
        Self { requester }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.requester.request(method, params)
    }

    pub fn open_instance(&self, request: &OpenInstanceRequest) -> Result<PluginUiInstance, String> {
        require_text("scopeId", &request.scope_id, 4096)?;
        require_text(
            "resourceUri",
            &request.resource_uri,
            MCP_APPS_RESOURCE_URI_MAX_CHARS,
        )?;
        if request.owner_web_contents_id <= 0 {
            return Err("ownerWebContentsId 必须是正整数".to_owned());
        }
        let mut params = Map::new();
        request.scope.insert_params(&mut params);
        params.insert("scopeId".to_owned(), json!(request.scope_id));
        params.insert("resourceUri".to_owned(), json!(request.resource_uri));
        params.insert(
            "ownerWebContentsId".to_owned(),
            json!(request.owner_web_contents_id),
        );
        if let Some(context) = request
            .account_context
            .as_deref()
            .filter(|context| !context.is_empty())
        {
            if context.chars().count() > 256 {
                return Err("accountContext 不能超过 256 个字符".to_owned());
            }
            params.insert("accountContext".to_owned(), json!(context));
        }
        let value = self.call("mcp/uiOpenInstance", Value::Object(params))?;
        PluginUiInstance::from_value(&value)
    }

    fn instance_params(scope: &PluginUiScope, instance: &PluginUiInstance) -> Map<String, Value> {
        let mut params = Map::new();
        scope.insert_params(&mut params);
        params.insert("instance".to_owned(), instance.to_value());
        params
    }

    pub fn validate_instance(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
    ) -> Result<(), String> {
        let params = Self::instance_params(scope, instance);
        self.call("mcp/uiValidateInstance", Value::Object(params))?;
        Ok(())
    }

    pub fn close_instance(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        only_if_idle: bool,
    ) -> Result<bool, String> {
        let mut params = Self::instance_params(scope, instance);
        if only_if_idle {
            params.insert("onlyIfIdle".to_owned(), json!(true));
        }
        let value = self.call("mcp/uiCloseInstance", Value::Object(params))?;
        require_bool(&value, "closed", "mcp/uiCloseInstance")
    }

    fn resource_params(
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        uri: &str,
    ) -> Result<Map<String, Value>, String> {
        require_text("uri", uri, MCP_APPS_RESOURCE_URI_MAX_CHARS)?;
        let mut params = Self::instance_params(scope, instance);
        params.insert("uri".to_owned(), json!(uri));
        Ok(params)
    }

    pub fn read_resource(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        uri: &str,
    ) -> Result<Value, String> {
        let params = Self::resource_params(scope, instance, uri)?;
        self.call("mcp/readResource", Value::Object(params))
    }

    pub fn read_resource_for_ui(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        uri: &str,
    ) -> Result<Value, String> {
        let params = Self::resource_params(scope, instance, uri)?;
        self.call("mcp/uiReadResource", Value::Object(params))
    }

    fn list_params(
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        cursor: Option<&str>,
    ) -> Result<Map<String, Value>, String> {
        let mut params = Self::instance_params(scope, instance);
        if let Some(cursor) = cursor {
            require_text("cursor", cursor, 2048)?;
            params.insert("cursor".to_owned(), json!(cursor));
        }
        Ok(params)
    }

    pub fn list_resources(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        cursor: Option<&str>,
    ) -> Result<Value, String> {
        let params = Self::list_params(scope, instance, cursor)?;
        self.call("mcp/uiListResources", Value::Object(params))
    }

    pub fn list_resource_templates(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        cursor: Option<&str>,
    ) -> Result<Value, String> {
        let params = Self::list_params(scope, instance, cursor)?;
        self.call("mcp/uiListResourceTemplates", Value::Object(params))
    }

    fn subscription_params(
        subscription: &UiSubscription,
        uri: &str,
    ) -> Result<Map<String, Value>, String> {
        require_text("scopeId", &subscription.scope_id, 256)?;
        require_text("uri", uri, MCP_APPS_RESOURCE_URI_MAX_CHARS)?;
        let mut params = Self::instance_params(&subscription.scope, &subscription.instance);
        params.insert("scopeId".to_owned(), json!(subscription.scope_id));
        params.insert("generation".to_owned(), json!(subscription.generation));
        params.insert("uri".to_owned(), json!(uri));
        Ok(params)
    }

    pub fn subscribe_resource(
        &self,
        subscription: &UiSubscription,
        uri: &str,
    ) -> Result<(), String> {
        let params = Self::subscription_params(subscription, uri)?;
        self.call("mcp/uiSubscribeResource", Value::Object(params))?;
        Ok(())
    }

    pub fn unsubscribe_resource(
        &self,
        subscription: &UiSubscription,
        uri: &str,
    ) -> Result<(), String> {
        let params = Self::subscription_params(subscription, uri)?;
        self.call("mcp/uiUnsubscribeResource", Value::Object(params))?;
        Ok(())
    }

    pub fn call_tool(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        tool_name: &str,
        arguments: &Value,
        call_id: &str,
    ) -> Result<Value, String> {
        require_text("toolName", tool_name, 1024)?;
        require_text("callId", call_id, 128)?;
        let arguments = match arguments {
            Value::Null => Map::new(),
            Value::Object(map) => map.clone(),
            _ => return Err("arguments 必须是对象".to_owned()),
        };
        let mut params = Self::instance_params(scope, instance);
        params.insert("toolName".to_owned(), json!(tool_name));
        params.insert("arguments".to_owned(), Value::Object(arguments));
        params.insert("callId".to_owned(), json!(call_id));
        self.call("mcp/uiCallTool", Value::Object(params))
    }

    pub fn cancel_call(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        call_id: &str,
    ) -> Result<bool, String> {
        require_text("callId", call_id, 128)?;
        let mut params = Self::instance_params(scope, instance);
        params.insert("callId".to_owned(), json!(call_id));
        let value = self.call("mcp/uiCancelCall", Value::Object(params))?;
        require_bool(&value, "cancelled", "mcp/uiCancelCall")
    }

    fn app_tool_binding(
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        scope_id: &str,
        generation: u64,
    ) -> Result<Map<String, Value>, String> {
        require_text("scopeId", scope_id, 256)?;
        let mut params = Self::instance_params(scope, instance);
        params.insert("scopeId".to_owned(), json!(scope_id));
        params.insert("generation".to_owned(), json!(generation));
        Ok(params)
    }

    pub fn register_app_tools(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        scope_id: &str,
        generation: u64,
        tools: &[Value],
    ) -> Result<Vec<Value>, String> {
        let mut params = Self::app_tool_binding(scope, instance, scope_id, generation)?;
        params.insert("tools".to_owned(), Value::Array(tools.to_vec()));
        let value = self.call("mcp/uiRegisterAppTools", Value::Object(params))?;
        value
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| "mcp/uiRegisterAppTools 返回缺少 tools".to_owned())
    }

    pub fn unregister_app_tools(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        scope_id: &str,
        generation: u64,
    ) -> Result<u64, String> {
        let params = Self::app_tool_binding(scope, instance, scope_id, generation)?;
        let value = self.call("mcp/uiUnregisterAppTools", Value::Object(params))?;
        value
            .get("removed")
            .and_then(Value::as_u64)
            .ok_or_else(|| "mcp/uiUnregisterAppTools 返回缺少 removed".to_owned())
    }

    pub fn claim_app_tool_call(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        scope_id: &str,
        generation: u64,
        call_id: &str,
    ) -> Result<bool, String> {
        require_text("callId", call_id, 128)?;
        let mut params = Self::app_tool_binding(scope, instance, scope_id, generation)?;
        params.insert("callId".to_owned(), json!(call_id));
        let value = self.call("mcp/uiClaimAppToolCall", Value::Object(params))?;
        require_bool(&value, "accepted", "mcp/uiClaimAppToolCall")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_app_tool_call(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        scope_id: &str,
        generation: u64,
        call_id: &str,
        result: Option<&Value>,
        error: Option<&str>,
    ) -> Result<bool, String> {
        require_text("callId", call_id, 128)?;
        if result.is_some() == error.is_some() {
            return Err("result 与 error 必须恰好提供一个".to_owned());
        }
        if let Some(error) = error
            && (error.is_empty() || error.chars().count() > 4096)
        {
            return Err("error.message 必须是 1..=4096 个字符".to_owned());
        }
        let mut params = Self::app_tool_binding(scope, instance, scope_id, generation)?;
        params.insert("callId".to_owned(), json!(call_id));
        if let Some(result) = result {
            params.insert("result".to_owned(), result.clone());
        }
        if let Some(error) = error {
            params.insert("error".to_owned(), json!({"message": error}));
        }
        let value = self.call("mcp/uiResolveAppToolCall", Value::Object(params))?;
        require_bool(&value, "accepted", "mcp/uiResolveAppToolCall")
    }

    pub fn sample(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        operation_id: &str,
        request: &Value,
    ) -> Result<Value, String> {
        require_text("operationId", operation_id, 128)?;
        if !request.is_object() {
            return Err("sampling request 必须是对象".to_owned());
        }
        let mut params = Self::instance_params(scope, instance);
        params.insert("operationId".to_owned(), json!(operation_id));
        params.insert("request".to_owned(), request.clone());
        self.call("mcp/uiSampling", Value::Object(params))
    }

    pub fn cancel_sampling(
        &self,
        scope: &PluginUiScope,
        instance: &PluginUiInstance,
        operation_id: &str,
    ) -> Result<bool, String> {
        require_text("operationId", operation_id, 128)?;
        let mut params = Self::instance_params(scope, instance);
        params.insert("operationId".to_owned(), json!(operation_id));
        let value = self.call("mcp/uiCancelSampling", Value::Object(params))?;
        require_bool(&value, "cancelled", "mcp/uiCancelSampling")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockRequester {
        calls: Mutex<Vec<(String, Value)>>,
        responses: Mutex<Vec<Result<Value, String>>>,
    }

    impl MockRequester {
        fn new(responses: Vec<Result<Value, String>>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                responses: Mutex::new(responses),
            }
        }

        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().expect("calls").clone()
        }
    }

    impl KernelRequester for MockRequester {
        fn request(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("calls")
                .push((method.to_owned(), params));
            let mut responses = self.responses.lock().expect("responses");
            if responses.is_empty() {
                return Err("unexpected request".to_owned());
            }
            responses.remove(0)
        }
    }

    fn scope() -> PluginUiScope {
        PluginUiScope {
            workspace: std::path::PathBuf::from("/ws/demo"),
            session_id: "s1".to_owned(),
            plugin_id: "demo@nibi-official".to_owned(),
            server_name: "plugin:demo:main".to_owned(),
        }
    }

    #[test]
    fn manifest_ui_surfaces_parse_validate_and_project() {
        let manifest = json!({
            "name": "demo",
            "mcpServers": {"main": {"type": "stdio", "command": "node"}},
            "ui": {
                "surfaces": [
                    {
                        "id": "board",
                        "title": {"zh-CN": "看板", "en-US": "Board"},
                        "server": "main",
                        "resourceUri": "ui://demo/board.html",
                        "availability": "session",
                        "slot": "nav.primary",
                        "icon": "icon.png"
                    },
                    {
                        "id": "bad-server",
                        "title": "Bad",
                        "server": "missing",
                        "resourceUri": "ui://x",
                        "availability": "session"
                    },
                    {
                        "id": "bad-uri",
                        "title": "Bad",
                        "server": "main",
                        "resourceUri": "http://example.com",
                        "availability": "session"
                    },
                    {
                        "id": "bad-slot",
                        "title": "Bad",
                        "server": "main",
                        "resourceUri": "ui://x",
                        "availability": "session",
                        "slot": "toolbar"
                    },
                    {
                        "id": "board",
                        "title": "Duplicate",
                        "server": "main",
                        "resourceUri": "ui://dup",
                        "availability": "session"
                    }
                ]
            }
        });
        let surfaces = parse_manifest_ui_surfaces(
            "demo@nibi-official",
            "demo",
            &manifest,
            &["main".to_owned()],
        );
        assert_eq!(surfaces.len(), 1);
        let surface = &surfaces[0];
        assert_eq!(surface.id, "board");
        assert_eq!(surface.server, "plugin:demo:main");
        assert_eq!(surface.resource_uri, "ui://demo/board.html");
        assert_eq!(surface.slot.as_deref(), Some("nav.primary"));
        assert_eq!(surface.title.display(Some("zh-CN")), "看板");
        assert_eq!(surface.title.display(Some("en-US")), "Board");
        assert_eq!(surface.title.display(Some("ja-JP")), "看板");

        // 扩展字段里的 ui 同样生效。
        let extended = json!({
            "name": "demo",
            "extensions": {
                "com.nibistudio.nibi": {
                    "ui": {
                        "surfaces": [{
                            "id": "panel",
                            "title": "Panel",
                            "server": "main",
                            "resourceUri": "ui://demo/panel",
                            "availability": "session"
                        }]
                    }
                }
            }
        });
        let surfaces = parse_manifest_ui_surfaces(
            "demo@nibi-official",
            "demo",
            &extended,
            &["main".to_owned()],
        );
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].id, "panel");
    }

    #[test]
    fn list_ui_surfaces_filters_disabled_and_reads_manifest() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-ui-bridge-{}-{nanos}",
            std::process::id()
        ));
        let root = dir.join("plugin");
        fs::create_dir_all(&root).expect("mkdir");
        fs::write(
            root.join("plugin.json"),
            serde_json::to_string(&json!({
                "name": "demo",
                "mcpServers": {"main": {"type": "stdio", "command": "node"}},
                "ui": {"surfaces": [{
                    "id": "panel",
                    "title": "Panel",
                    "server": "main",
                    "resourceUri": "ui://demo/panel",
                    "availability": "session"
                }]}
            }))
            .expect("json"),
        )
        .expect("write");
        let record = PluginRecord {
            id: "demo@inline".to_owned(),
            name: "demo".to_owned(),
            title: "demo".to_owned(),
            description: String::new(),
            version: "1.0.0".to_owned(),
            marketplace: "inline".to_owned(),
            category: "community".to_owned(),
            source: "local".to_owned(),
            trust: "local".to_owned(),
            enabled: true,
            installed: false,
            builtin: false,
            suppressed: false,
            restorable: false,
            conflicting: false,
            root_path: Some(root),
            permissions: Vec::new(),
            capabilities: Vec::new(),
            consent_granted: true,
            sensitive_capabilities: Vec::new(),
            capability_consent_granted: true,
            package_hash: None,
            paid: false,
            revoked_action: None,
            revoked_reason: None,
            runtime_entry: None,
            skills: Vec::new(),
            mcp_servers: vec!["main".to_owned()],
            subagents: Vec::new(),
        };
        assert_eq!(
            list_plugin_ui_surfaces(std::slice::from_ref(&record)).len(),
            1
        );
        let mut disabled = record;
        disabled.enabled = false;
        assert!(list_plugin_ui_surfaces(&[disabled]).is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bridge_methods_send_strict_kernel_params_and_parse_results() {
        let instance_json = json!({
            "runtimeId": "runtime-1",
            "generation": 2,
            "appIdentity": "a".repeat(64),
            "token": "secret-token"
        });
        let requester = MockRequester::new(vec![
            Ok(instance_json),
            Ok(json!({})),
            Ok(json!({"closed": true})),
            Ok(json!({"contents": [{"text": "ok"}]})),
            Ok(json!({"contents": [{"text": "ok"}]})),
            Ok(json!({"resources": []})),
            Ok(json!({"resourceTemplates": []})),
            Ok(json!({})),
            Ok(json!({})),
            Ok(json!({"content": []})),
            Ok(json!({"cancelled": false})),
            Ok(json!({"tools": [{"name": "tool"}]})),
            Ok(json!({"removed": 1})),
            Ok(json!({"accepted": true})),
            Ok(json!({"accepted": false})),
            Ok(json!({"role": "assistant", "content": {"type": "text", "text": "hi"}})),
            Ok(json!({"cancelled": true})),
        ]);
        let bridge = PluginUiBridge::new(requester);
        let scope = scope();
        let open = bridge
            .open_instance(&OpenInstanceRequest {
                scope: scope.clone(),
                scope_id: "scope-1".to_owned(),
                resource_uri: "ui://demo/board".to_owned(),
                owner_web_contents_id: 42,
                account_context: Some("ctx".to_owned()),
            })
            .expect("open");
        assert_eq!(open.runtime_id, "runtime-1");
        assert_eq!(open.generation, 2);
        assert!(!format!("{open:?}").contains("secret-token"));
        bridge.validate_instance(&scope, &open).expect("validate");
        assert!(bridge.close_instance(&scope, &open, true).expect("close"));
        bridge
            .read_resource(&scope, &open, "ui://demo/board")
            .expect("read");
        bridge
            .read_resource_for_ui(&scope, &open, "ui://demo/board")
            .expect("ui read");
        bridge.list_resources(&scope, &open, None).expect("list");
        bridge
            .list_resource_templates(&scope, &open, Some("cursor-1"))
            .expect("templates");
        let subscription = UiSubscription {
            scope: scope.clone(),
            instance: open.clone(),
            scope_id: "scope-1".to_owned(),
            generation: 2,
        };
        bridge
            .subscribe_resource(&subscription, "ui://demo/board")
            .expect("subscribe");
        bridge
            .unsubscribe_resource(&subscription, "ui://demo/board")
            .expect("unsubscribe");
        bridge
            .call_tool(&scope, &open, "run", &json!({"x": 1}), "call-1")
            .expect("call");
        assert!(!bridge.cancel_call(&scope, &open, "call-1").expect("cancel"));
        assert_eq!(
            bridge
                .register_app_tools(&scope, &open, "scope-1", 2, &[json!({"name": "tool"})],)
                .expect("register"),
            vec![json!({"name": "tool"})]
        );
        assert_eq!(
            bridge
                .unregister_app_tools(&scope, &open, "scope-1", 2)
                .expect("unregister"),
            1
        );
        assert!(
            bridge
                .claim_app_tool_call(&scope, &open, "scope-1", 2, "call-2")
                .expect("claim")
        );
        assert!(
            !bridge
                .resolve_app_tool_call(&scope, &open, "scope-1", 2, "call-2", None, Some("failed"))
                .expect("resolve")
        );
        bridge
            .sample(
                &scope,
                &open,
                "op-1",
                &json!({"messages": [], "maxTokens": 16}),
            )
            .expect("sample");
        assert!(
            bridge
                .cancel_sampling(&scope, &open, "op-1")
                .expect("cancel sampling")
        );

        let calls = bridge.requester.calls();
        let methods: Vec<&str> = calls.iter().map(|(method, _)| method.as_str()).collect();
        assert_eq!(
            methods,
            vec![
                "mcp/uiOpenInstance",
                "mcp/uiValidateInstance",
                "mcp/uiCloseInstance",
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
            ]
        );
        let (_, open_params) = &calls[0];
        assert_eq!(open_params["workspace"]["workspacePath"], json!("/ws/demo"));
        assert_eq!(open_params["scopeId"], json!("scope-1"));
        assert_eq!(open_params["ownerWebContentsId"], json!(42));
        assert_eq!(open_params["accountContext"], json!("ctx"));
        let (_, close_params) = &calls[2];
        assert_eq!(close_params["onlyIfIdle"], json!(true));
        assert_eq!(close_params["instance"]["token"], json!("secret-token"));
        let (_, read_params) = &calls[3];
        assert!(read_params.get("uri").is_some());
        let (_, list_template_params) = &calls[6];
        assert_eq!(list_template_params["cursor"], json!("cursor-1"));
        let (_, call_params) = &calls[9];
        assert_eq!(call_params["arguments"], json!({"x": 1}));
        let (_, resolve_params) = &calls[14];
        assert_eq!(resolve_params["error"], json!({"message": "failed"}));
        assert!(resolve_params.get("result").is_none());
        // 本地校验：result 与 error 二选一、参数类型。
        let bridge = PluginUiBridge::new(MockRequester::new(vec![]));
        assert!(
            bridge
                .resolve_app_tool_call(
                    &scope,
                    &open,
                    "scope-1",
                    2,
                    "call",
                    Some(&json!({})),
                    Some("x")
                )
                .is_err()
        );
        assert!(
            bridge
                .call_tool(&scope, &open, "run", &json!([1]), "call")
                .is_err()
        );
    }
}
