//! Provider 设置、模型选择、凭据、MCP、Onboarding、通知与附件相关 RPC 分发模块。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Map, Value, json};

use crate::attachment_upload::{
    normalize_mime_type, plan_upload, validate_path_attachment, validate_upload_bytes,
};
use crate::attachments::PreviewImageFormat;
use crate::credentials::{delete_credential, has_credential, load_credential, save_credential};
use crate::extensions::{
    ExtensionPaths, ExtensionScope, delete_mcp_server, load_snapshot, now_iso, set_mcp_enabled,
    upsert_mcp_server,
};
use crate::http::{HttpRequest, HttpTransport, ReqwestTransport};
use crate::mcp_trust::{
    decide_workspace_mcp_trust, inspect_workspace_mcp_trust, workspace_identity,
};
use crate::models::{default_thought_for, load_model_catalog};
use crate::notifications::{TelemetryNotice, push_bounded};
use crate::onboarding_record::{
    OnboardingEntryInput, append_record_at, claim_anonymous_now, clear_records_at,
    dismiss_onboarding_at, ensure_device_mid, entry_to_value, get_latest_entry_now,
    has_existing_local_task, read_records_at, record_file_path, serialize_record_file,
    should_onboard_at, sync_settings_patch_now, update_preferences_now,
};
use crate::paths::ShellPaths;
use crate::providers::{builtin_provider_config_json, load_provider_templates};
use crate::rpc::{RpcContext, RpcError, RpcResult, load_settings_json, now_millis};
use crate::settings;
use crate::task_notifications::{
    NotificationDeduper, NotificationPreferences, TaskNotificationStatus, play_notification_sound,
    resolve_dispatch,
};

const MAX_PROVIDER_CONFIG_BYTES: u64 = 8 * 1024 * 1024;
const PROVIDER_CREDENTIAL_PREFIX: &str = "provider:";
const PROVIDER_CREDENTIAL_SUFFIX: &str = ":apiKey";

static PROVIDER_VIEW_REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct StagedAttachmentEntry {
    staged_path: PathBuf,
    adopted: bool,
}

#[derive(Default)]
struct BridgeProviderState {
    staged_attachments: BTreeMap<String, StagedAttachmentEntry>,
    notification_deduper: NotificationDeduper,
    recent_notices: VecDeque<TelemetryNotice>,
}

fn bridge_states() -> &'static Mutex<BTreeMap<u64, BridgeProviderState>> {
    static STATES: OnceLock<Mutex<BTreeMap<u64, BridgeProviderState>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn ensure_bridge_cleanup_hook(ctx: &RpcContext<'_>) {
    let instance_id = ctx.bridge.instance_id();
    let mut states = bridge_states()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if states.contains_key(&instance_id) {
        return;
    }
    states.insert(instance_id, BridgeProviderState::default());
    drop(states);
    ctx.bridge.register_shutdown_hook(move || {
        let removed = bridge_states()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&instance_id);
        if let Some(state) = removed {
            for entry in state.staged_attachments.values() {
                if !entry.adopted {
                    let _ = fs::remove_file(&entry.staged_path);
                }
            }
        }
    });
}

pub(crate) fn try_dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "saveFile" => Some(handle_save_file(ctx)),
        "createTempTextAttachment" => Some(handle_create_temp_text_attachment(ctx)),
        "materializeWorkflowArtifactFile" => Some(handle_materialize_artifact_file(ctx)),
        "loadMcpFromUserDirectory" => Some(handle_load_mcp_from_user_directory(ctx)),
        "saveMcpToUserDirectory" => Some(handle_save_mcp_to_user_directory(ctx)),
        "decideWorkspaceMcpTrust" => Some(handle_decide_workspace_mcp_trust(ctx)),
        "showTaskNotification" => Some(handle_show_task_notification(ctx)),
        "getDesktopSessionActivity" => Some(handle_get_desktop_session_activity(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_desktop_command(
    _ctx: &RpcContext<'_>,
    _command: &str,
) -> Option<RpcResult> {
    None
}

pub(crate) fn try_dispatch_service(
    ctx: &RpcContext<'_>,
    service: &str,
    method: &str,
) -> Option<RpcResult> {
    match service {
        "provider-settings" => Some(dispatch_provider_settings_service(ctx, method)),
        "model-selection" => Some(dispatch_model_selection_service(ctx, method)),
        "credential" => Some(dispatch_credential_service(ctx, method)),
        "onboarding-record" => Some(dispatch_onboarding_record_service(ctx, method)),
        "prompt-attachment-transfer" => {
            Some(dispatch_prompt_attachment_transfer_service(ctx, method))
        }
        _ => None,
    }
}

pub(crate) fn try_dispatch_agent_method(_ctx: &RpcContext<'_>, _method: &str) -> Option<RpcResult> {
    None
}

pub(crate) fn try_dispatch_controller_method(
    _ctx: &RpcContext<'_>,
    _method: &str,
) -> Option<RpcResult> {
    None
}

// ── Credential Service ───────────────────────────────────────────────────────

fn extract_credential_key<'a>(ctx: &'a RpcContext<'_>) -> Result<&'a str, RpcError> {
    ctx.arg_str(0)
        .or_else(|| ctx.param_str("key"))
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing credential key"))
}

fn dispatch_credential_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "load" | "get" => {
            let key = extract_credential_key(ctx)?;
            let value = load_credential(key).map_err(RpcError::internal)?;
            Ok(value.map(Value::String).unwrap_or(Value::Null))
        }
        "save" | "set" => {
            let key = extract_credential_key(ctx)?;
            let value = ctx
                .arg_str(1)
                .or_else(|| {
                    ctx.arg(0)
                        .and_then(|v| v.get("value"))
                        .and_then(Value::as_str)
                })
                .ok_or_else(|| RpcError::invalid_params("missing credential value"))?;
            save_credential(key, value).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "delete" | "remove" => {
            let key = extract_credential_key(ctx)?;
            delete_credential(key).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "has" | "exists" => {
            let key = extract_credential_key(ctx)?;
            let exists = has_credential(key).map_err(RpcError::internal)?;
            Ok(Value::Bool(exists))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported credential method: {method}"
        ))),
    }
}

// ── Provider Settings & Model Selection ──────────────────────────────────────

fn provider_api_key_credential_key(provider_id: &str) -> String {
    format!("{PROVIDER_CREDENTIAL_PREFIX}{provider_id}{PROVIDER_CREDENTIAL_SUFFIX}")
}

fn bump_revision(persisted: Option<u64>) -> u64 {
    let mut current = PROVIDER_VIEW_REVISION.load(Ordering::Acquire);
    loop {
        let next = current.max(persisted.unwrap_or(0)).saturating_add(1);
        match PROVIDER_VIEW_REVISION.compare_exchange(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return next,
            Err(observed) => current = observed,
        }
    }
}

fn current_revision(persisted: Option<u64>) -> u64 {
    let mem = PROVIDER_VIEW_REVISION.load(Ordering::Acquire);
    let floor = persisted.unwrap_or(1).max(1);
    if floor > mem {
        PROVIDER_VIEW_REVISION.fetch_max(floor, Ordering::AcqRel);
        floor
    } else {
        mem.max(1)
    }
}

fn empty_provider_config_doc() -> Value {
    json!({
        "schemaVersion": 1,
        "revision": 1,
        "config": {
            "providerOrder": [],
            "providerConfigRules": { "providerRules": [] },
            "modelConfigRules": {
                "providerModelRules": [],
                "manualProviderModelRules": [],
            },
        },
    })
}

fn read_provider_config_doc() -> (Option<PathBuf>, Value, bool) {
    let Some(paths) = ShellPaths::resolve() else {
        return (None, empty_provider_config_doc(), false);
    };
    let file_path = paths.provider_config_file();
    let Ok(meta) = fs::metadata(&file_path) else {
        return (Some(file_path), empty_provider_config_doc(), false);
    };
    if meta.len() > MAX_PROVIDER_CONFIG_BYTES {
        return (Some(file_path), empty_provider_config_doc(), false);
    }
    let Ok(text) = fs::read_to_string(&file_path) else {
        return (Some(file_path), empty_provider_config_doc(), false);
    };
    let Ok(mut doc) = serde_json::from_str::<Value>(&text) else {
        return (Some(file_path), empty_provider_config_doc(), false);
    };
    normalize_provider_config_doc(&mut doc);
    (Some(file_path), doc, true)
}

fn normalize_provider_config_doc(doc: &mut Value) {
    if !doc.is_object() {
        *doc = empty_provider_config_doc();
        return;
    }
    let obj = doc.as_object_mut().expect("verified object");
    obj.entry("schemaVersion").or_insert_with(|| json!(1));
    if !obj.get("config").is_some_and(Value::is_object) {
        obj.insert("config".to_owned(), json!({}));
    }
    let config = obj
        .get_mut("config")
        .and_then(Value::as_object_mut)
        .expect("verified config object");
    if !config.get("providerOrder").is_some_and(Value::is_array) {
        config.insert("providerOrder".to_owned(), json!([]));
    }
    if !config
        .get("providerConfigRules")
        .is_some_and(Value::is_object)
    {
        config.insert(
            "providerConfigRules".to_owned(),
            json!({ "providerRules": [] }),
        );
    }
    if let Some(pcr) = config
        .get_mut("providerConfigRules")
        .and_then(Value::as_object_mut)
        && !pcr.get("providerRules").is_some_and(Value::is_array)
    {
        pcr.insert("providerRules".to_owned(), json!([]));
    }
    if !config.get("modelConfigRules").is_some_and(Value::is_object) {
        config.insert(
            "modelConfigRules".to_owned(),
            json!({
                "providerModelRules": [],
                "manualProviderModelRules": [],
            }),
        );
    }
    if let Some(mcr) = config
        .get_mut("modelConfigRules")
        .and_then(Value::as_object_mut)
    {
        if !mcr.get("providerModelRules").is_some_and(Value::is_array) {
            mcr.insert("providerModelRules".to_owned(), json!([]));
        }
        if !mcr
            .get("manualProviderModelRules")
            .is_some_and(Value::is_array)
        {
            mcr.insert("manualProviderModelRules".to_owned(), json!([]));
        }
    }
}

/// 写盘前清除所有规则中的明文 `access.apiKey`，保证明文密钥绝不落入 `provider_config.json`。
fn strip_plaintext_api_keys_from_doc(doc: &mut Value) {
    let Some(rules) = doc
        .get_mut("config")
        .and_then(|c| c.get_mut("providerConfigRules"))
        .and_then(|pcr| pcr.get_mut("providerRules"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for rule in rules {
        if let Some(access) = rule
            .get_mut("config")
            .and_then(|c| c.get_mut("access"))
            .and_then(Value::as_object_mut)
        {
            access.remove("apiKey");
        }
    }
}

fn write_json_file_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("missing parent directory".to_owned());
    };
    fs::create_dir_all(parent).map_err(|e| format!("failed to create directory: {e}"))?;
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|e| format!("failed to serialize json: {e}"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let temp = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        now_millis()
    ));
    fs::write(&temp, [bytes.as_slice(), b"\n"].concat())
        .map_err(|e| format!("failed to write temp file: {e}"))?;
    if let Err(rename_err) = fs::rename(&temp, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&temp, path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&temp);
        return Err(format!("failed to replace file: {rename_err}"));
    }
    Ok(())
}

fn persist_provider_config_doc(path: &Path, doc: &mut Value) -> Result<u64, String> {
    normalize_provider_config_doc(doc);
    strip_plaintext_api_keys_from_doc(doc);
    let persisted_rev = doc.get("revision").and_then(Value::as_u64);
    let next_rev = bump_revision(persisted_rev);
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("revision".to_owned(), json!(next_rev));
    }
    write_json_file_atomic(path, doc)?;
    Ok(next_rev)
}

fn persist_default_model_selection_setting(selection: Option<&Value>) {
    let value = selection.cloned();
    let _ = settings::update_field("defaultModelSelection", value);
}

fn notify_connected_kernel_provider_refresh(ctx: &RpcContext<'_>) {
    let kernel = ctx
        .bridge
        .host()
        .lock()
        .ok()
        .and_then(|host| host.kernel().cloned());
    if let Some(client) = kernel {
        let _ = client.call_rpc("provider/refreshRegistry", json!({}));
    }
}

fn broadcast_provider_and_model_views(ctx: &RpcContext<'_>) -> (Value, Value) {
    let provider_view = build_provider_settings_view(ctx);
    let model_view = build_model_selection_view(ctx, None);
    ctx.bridge.push_service_event(
        "provider-settings",
        "onDidChange",
        provider_view.clone(),
        None,
    );
    ctx.bridge
        .push_service_event("model-selection", "onDidChange", model_view.clone(), None);
    (provider_view, model_view)
}

fn builtin_templates_array() -> Vec<Value> {
    builtin_provider_config_json()["config"]["providerConfigRules"]["templateRules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn find_builtin_template(template_id: &str) -> Option<Value> {
    builtin_templates_array().into_iter().find(|tpl| {
        tpl.get("templateId")
            .and_then(Value::as_str)
            .is_some_and(|id| id == template_id)
    })
}

fn baseline_model_config(supports_image: bool) -> Value {
    json!({
        "enabled": true,
        "properties": {
            "requiresMfjsToolSchema": false,
            "contextWindow": 200_000,
            "inputFormat": {
                "supportsText": true,
                "supportsImage": supports_image,
                "supportsVideo": false,
                "supportsAudio": false,
                "supportsPdf": true,
            },
            "outputFormat": { "supportsText": true },
            "supportsToolCall": true,
            "supportsJsonSchemaOutput": true,
            "supportsNativeWebSearch": false,
            "supportsMidConversationSystem": true,
        },
        "optionSpecs": {
            "reasoningLevel": {
                "values": ["off", "low", "medium", "high"],
                "map": "{}",
            },
            "maxOutputTokens": {
                "max": 64_000,
                "map": "{}",
            },
        },
    })
}

fn deep_merge_overlay(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base_map), Value::Object(overlay_map)) => {
            for (k, v) in overlay_map {
                if v.is_null() {
                    base_map.remove(k);
                } else if let Some(existing) = base_map.get_mut(k) {
                    if existing.is_object() && v.is_object() {
                        deep_merge_overlay(existing, v);
                    } else {
                        *existing = v.clone();
                    }
                } else {
                    base_map.insert(k.clone(), v.clone());
                }
            }
        }
        (slot, other) if !other.is_null() => {
            *slot = other.clone();
        }
        _ => {}
    }
}

fn simple_pattern_matches(pattern: &str, candidate: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lowered_candidate = candidate.to_ascii_lowercase();
    let core = trimmed
        .trim_start_matches('^')
        .trim_end_matches('$')
        .trim_start_matches(".*")
        .trim_end_matches(".*")
        .replace("\\.", ".");
    if core.is_empty() {
        return false;
    }
    if core.contains(['(', ')', '[', ']', '|', '+', '?']) {
        let stripped: String = core
            .chars()
            .take_while(|c| !matches!(c, '(' | '[' | '|' | '+' | '?'))
            .collect();
        return !stripped.is_empty() && lowered_candidate.contains(&stripped.to_ascii_lowercase());
    }
    lowered_candidate.contains(&core.to_ascii_lowercase())
}

fn resolve_builtin_model_config(
    provider_id: &str,
    template_id: Option<&str>,
    model_id: &str,
    api_type: Option<&str>,
    base_url: Option<&str>,
) -> Value {
    let builtin = builtin_provider_config_json();
    let mcr = &builtin["config"]["modelConfigRules"];
    let mut resolved = baseline_model_config(true);

    if let Some(rules) = mcr["modelRules"].as_array() {
        for rule in rules {
            if let Some(pattern) = rule["modelMatch"].as_str()
                && simple_pattern_matches(pattern, model_id)
            {
                deep_merge_overlay(&mut resolved, &rule["config"]);
            }
        }
    }
    if let Some(api) = api_type
        && let Some(rules) = mcr["modelApiRules"].as_array()
    {
        for rule in rules {
            let model_ok = rule["modelMatch"]
                .as_str()
                .is_some_and(|p| simple_pattern_matches(p, model_id));
            let api_ok = rule["apiTypeMatch"]
                .as_str()
                .is_some_and(|p| simple_pattern_matches(p, api));
            if model_ok && api_ok {
                deep_merge_overlay(&mut resolved, &rule["config"]);
            }
        }
    }
    if let Some(url) = base_url
        && let Some(rules) = mcr["providerSiteRules"].as_array()
    {
        for rule in rules {
            let model_ok = rule["modelMatch"]
                .as_str()
                .is_some_and(|p| simple_pattern_matches(p, model_id));
            let url_ok = rule["baseUrlMatch"]
                .as_str()
                .is_some_and(|p| simple_pattern_matches(p, url));
            let api_ok = match rule["apiTypeMatch"].as_str() {
                Some(p) => api_type.is_some_and(|api| simple_pattern_matches(p, api)),
                None => true,
            };
            if model_ok && url_ok && api_ok {
                deep_merge_overlay(&mut resolved, &rule["config"]);
            }
        }
    }
    if let Some(tpl) = template_id
        && let Some(rules) = mcr["templateModelRules"].as_array()
    {
        for rule in rules {
            if rule["templateId"].as_str() == Some(tpl)
                && rule["modelId"].as_str() == Some(model_id)
            {
                deep_merge_overlay(&mut resolved, &rule["config"]);
            }
        }
    }
    if let Some(rules) = mcr["builtinProviderModelRules"].as_array() {
        for rule in rules {
            if rule["providerId"].as_str() == Some(provider_id)
                && rule["modelId"].as_str() == Some(model_id)
            {
                deep_merge_overlay(&mut resolved, &rule["config"]);
            }
        }
    }

    ensure_complete_model_config(&mut resolved);
    resolved
}

fn ensure_complete_model_config(config: &mut Value) {
    let mut complete = baseline_model_config(true);
    deep_merge_overlay(&mut complete, config);
    if !complete["optionSpecs"]["reasoningLevel"]["values"]
        .as_array()
        .is_some_and(|v| !v.is_empty())
    {
        complete["optionSpecs"]["reasoningLevel"]["values"] =
            json!(["off", "low", "medium", "high"]);
    }
    if complete["optionSpecs"]["reasoningLevel"]["map"]
        .as_str()
        .is_none()
    {
        complete["optionSpecs"]["reasoningLevel"]["map"] = json!("{}");
    }
    if complete["optionSpecs"]["maxOutputTokens"]["max"]
        .as_u64()
        .unwrap_or(0)
        == 0
    {
        complete["optionSpecs"]["maxOutputTokens"]["max"] = json!(64_000);
    }
    if complete["optionSpecs"]["maxOutputTokens"]["map"]
        .as_str()
        .is_none()
    {
        complete["optionSpecs"]["maxOutputTokens"]["map"] = json!("{}");
    }
    if complete["properties"]["contextWindow"]
        .as_u64()
        .unwrap_or(0)
        == 0
    {
        complete["properties"]["contextWindow"] = json!(200_000);
    }
    *config = complete;
}

fn validate_model_config(provider_id: &str, model_id: &str, config: &Value) -> Vec<Value> {
    let mut issues = Vec::new();
    let base_path = vec![
        "providers".to_owned(),
        provider_id.to_owned(),
        "models".to_owned(),
        model_id.to_owned(),
    ];
    if config["properties"]["contextWindow"].as_u64().unwrap_or(0) == 0 {
        let mut path = base_path.clone();
        path.extend(["properties".to_owned(), "contextWindow".to_owned()]);
        issues.push(json!({
            "code": "required-field-missing",
            "path": path,
            "message": "contextWindow must be a positive integer",
        }));
    }
    if !config["optionSpecs"]["reasoningLevel"]["values"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty())
    {
        let mut path = base_path;
        path.extend([
            "optionSpecs".to_owned(),
            "reasoningLevel".to_owned(),
            "values".to_owned(),
        ]);
        issues.push(json!({
            "code": "invalid-option-spec",
            "path": path,
            "message": "reasoningLevel.values must be non-empty",
        }));
    }
    issues
}

fn is_valid_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    url::Url::parse(trimmed).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
    })
}

fn is_loopback_url(raw: &str) -> bool {
    url::Url::parse(raw.trim()).is_ok_and(|parsed| {
        matches!(
            parsed.host_str(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        )
    })
}

fn is_valid_api_type(raw: &str) -> bool {
    matches!(
        raw,
        "anthropic-messages"
            | "openai-chat-completions"
            | "openai-responses"
            | "google-interactions"
            | "google-generative-ai"
    )
}

fn synthesize_starter_provider_rules() -> (Vec<String>, Vec<Value>) {
    let preferred_ids = ["anthropic", "openai", "deepseek"];
    let templates = builtin_templates_array();
    let mut order = Vec::new();
    let mut rules = Vec::new();

    for wanted in preferred_ids {
        if let Some(tpl) = templates.iter().find(|t| {
            t.get("templateId")
                .and_then(Value::as_str)
                .is_some_and(|id| id == wanted)
        }) {
            let name = tpl["templateNameMap"]["en-US"]
                .as_str()
                .or_else(|| tpl["templateNameMap"]["zh-CN"].as_str())
                .unwrap_or(wanted);
            let mut config = tpl["config"].clone();
            if let Some(obj) = config.as_object_mut() {
                obj.entry("group")
                    .or_insert_with(|| json!("standard-personal"));
                obj.entry("visibility").or_insert_with(|| json!("visible"));
            }
            order.push(wanted.to_owned());
            rules.push(json!({
                "providerId": wanted,
                "templateId": wanted,
                "providerName": name,
                "enabled": true,
                "config": config,
            }));
        }
    }

    if rules.is_empty() {
        for tpl in load_provider_templates().into_iter().take(3) {
            let models: Vec<Value> = tpl.models.into_iter().map(Value::String).collect();
            order.push(tpl.id.clone());
            rules.push(json!({
                "providerId": tpl.id,
                "templateId": tpl.id,
                "providerName": tpl.name,
                "enabled": true,
                "config": {
                    "group": "standard-personal",
                    "access": {
                        "type": "api-key",
                        "apiKeyManagementUrl": tpl.api_key_url,
                    },
                    "api": {
                        "type": tpl.protocol,
                        "baseUrl": tpl.base_url,
                    },
                    "builtinModelIds": models,
                    "visibility": "visible",
                },
            }));
        }
    }

    (order, rules)
}

fn find_personal_model_rule<'a>(
    doc: &'a Value,
    provider_id: &str,
    model_id: &str,
) -> (Option<&'a Value>, Option<bool>) {
    let mcr = &doc["config"]["modelConfigRules"];
    if let Some(rules) = mcr["providerModelRules"].as_array() {
        for rule in rules {
            if rule["providerId"].as_str() == Some(provider_id)
                && rule["modelId"].as_str() == Some(model_id)
            {
                let use_recommended = rule
                    .get("useRecommendedConfig")
                    .and_then(Value::as_bool)
                    .or(Some(true));
                return (Some(&rule["config"]), use_recommended);
            }
        }
    }
    if let Some(rules) = mcr["manualProviderModelRules"].as_array() {
        for rule in rules {
            if rule["providerId"].as_str() == Some(provider_id)
                && rule["modelId"].as_str() == Some(model_id)
            {
                return (Some(&rule["config"]), Some(false));
            }
        }
    }
    (None, None)
}

fn collect_ordered_model_ids(
    builtin_ids: &[String],
    personal_ids: &[String],
    explicit_order: &[String],
) -> Vec<String> {
    let mut all = Vec::new();
    for id in personal_ids.iter().chain(builtin_ids.iter()) {
        if !id.is_empty() && !all.contains(id) {
            all.push(id.clone());
        }
    }
    let mut ordered = Vec::with_capacity(all.len());
    for id in explicit_order {
        if all.contains(id) && !ordered.contains(id) {
            ordered.push(id.clone());
        }
    }
    for id in all {
        if !ordered.contains(&id) {
            ordered.push(id);
        }
    }
    ordered
}

fn json_string_vec(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn hydrate_provider_api_key(provider_id: &str, effective_config: &mut Value) -> String {
    let cred_key = provider_api_key_credential_key(provider_id);
    let from_cred = load_credential(&cred_key)
        .ok()
        .flatten()
        .unwrap_or_default();
    let legacy = effective_config["access"]["apiKey"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let resolved = if !from_cred.is_empty() {
        from_cred
    } else {
        legacy
    };
    if let Some(access) = effective_config
        .get_mut("access")
        .and_then(Value::as_object_mut)
    {
        let access_type = access
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("api-key");
        if matches!(access_type, "api-key" | "zhipu-coding-plan-api-key") {
            access.insert("apiKey".to_owned(), Value::String(resolved.clone()));
        }
    }
    resolved
}

fn build_provider_settings_view(ctx: &RpcContext<'_>) -> Value {
    let (_path, doc, disk_exists) = read_provider_config_doc();
    let revision = current_revision(doc.get("revision").and_then(Value::as_u64));
    let templates = builtin_templates_array();
    let persisted_rules = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    let (is_synthesized, raw_order, raw_rules) = if !disk_exists && persisted_rules.is_empty() {
        let (order, rules) = synthesize_starter_provider_rules();
        (true, order, rules)
    } else {
        let order = json_string_vec(&doc["config"]["providerOrder"]);
        (false, order, persisted_rules)
    };

    let catalog = load_model_catalog();
    let mut rules_by_id: BTreeMap<String, Value> = BTreeMap::new();
    let mut natural_order = Vec::new();
    for rule in raw_rules {
        if let Some(id) = rule.get("providerId").and_then(Value::as_str)
            && !id.trim().is_empty()
        {
            let id_owned = id.trim().to_owned();
            if !rules_by_id.contains_key(&id_owned) {
                natural_order.push(id_owned.clone());
            }
            rules_by_id.insert(id_owned, rule);
        }
    }

    let mut provider_order = Vec::new();
    for id in &raw_order {
        if rules_by_id.contains_key(id) && !provider_order.contains(id) {
            provider_order.push(id.clone());
        }
    }
    for id in &natural_order {
        if !provider_order.contains(id) {
            provider_order.push(id.clone());
        }
    }

    let snapshot_mode = ctx.bridge.snapshot_mode();
    let mut providers_out = Vec::with_capacity(provider_order.len());

    for provider_id in &provider_order {
        let Some(rule) = rules_by_id.get(provider_id) else {
            continue;
        };
        let template_id = rule
            .get("templateId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let template_doc = template_id.as_deref().and_then(find_builtin_template);
        let builtin_config = template_doc.as_ref().map(|tpl| tpl["config"].clone());
        let personal_config = rule.get("config").cloned().unwrap_or_else(|| json!({}));

        let mut effective_config = builtin_config.clone().unwrap_or_else(|| {
            json!({
                "group": "standard-personal",
                "access": { "type": "api-key", "apiKey": "" },
                "api": { "type": "openai-chat-completions", "baseUrl": "" },
            })
        });
        deep_merge_overlay(&mut effective_config, &personal_config);
        if let Some(obj) = effective_config.as_object_mut() {
            obj.entry("group")
                .or_insert_with(|| json!("standard-personal"));
            if !obj.get("access").is_some_and(Value::is_object) {
                obj.insert(
                    "access".to_owned(),
                    json!({ "type": "api-key", "apiKey": "" }),
                );
            }
        }

        let hydrated_key = hydrate_provider_api_key(provider_id, &mut effective_config);
        let mut hydrated_personal = personal_config.clone();
        if let Some(access) = hydrated_personal
            .get_mut("access")
            .and_then(Value::as_object_mut)
            && !hydrated_key.is_empty()
        {
            access.insert("apiKey".to_owned(), Value::String(hydrated_key.clone()));
        }

        let enabled = rule.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let provider_name = rule
            .get("providerName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                template_doc.as_ref().and_then(|tpl| {
                    tpl["templateNameMap"]["en-US"]
                        .as_str()
                        .or_else(|| tpl["templateNameMap"]["zh-CN"].as_str())
                        .map(str::to_owned)
                })
            });

        let api_type = effective_config["api"]["type"].as_str().unwrap_or_default();
        let base_url = effective_config["api"]["baseUrl"]
            .as_str()
            .unwrap_or_default();
        let mut provider_issues = Vec::new();
        if !is_valid_api_type(api_type) {
            provider_issues.push(json!({
                "code": "required-field-missing",
                "path": ["providers", provider_id, "api", "type"],
                "message": "API protocol type is required",
            }));
        }
        if !is_valid_http_url(base_url) {
            provider_issues.push(json!({
                "code": "invalid-url",
                "path": ["providers", provider_id, "api", "baseUrl"],
                "message": "Base URL must be a valid http(s) URL",
            }));
        }
        let needs_key = !is_loopback_url(base_url) && !snapshot_mode && !is_synthesized;
        if needs_key && hydrated_key.is_empty() {
            provider_issues.push(json!({
                "code": "required-field-missing",
                "path": ["providers", provider_id, "access", "apiKey"],
                "message": "API key is required",
            }));
        }
        let provider_executable = enabled && provider_issues.is_empty();

        let builtin_model_ids = builtin_config
            .as_ref()
            .map(|c| json_string_vec(&c["builtinModelIds"]))
            .unwrap_or_else(|| json_string_vec(&effective_config["builtinModelIds"]));
        let mut personal_model_ids = json_string_vec(&personal_config["personalModelIds"]);
        for option in catalog.iter().filter(|opt| opt.provider == *provider_id) {
            if !builtin_model_ids.contains(&option.model)
                && !personal_model_ids.contains(&option.model)
            {
                personal_model_ids.push(option.model.clone());
            }
        }
        let explicit_model_order = json_string_vec(&effective_config["modelOrder"]);
        let ordered_models = collect_ordered_model_ids(
            &builtin_model_ids,
            &personal_model_ids,
            &explicit_model_order,
        );

        let mut models_out = Vec::with_capacity(ordered_models.len());
        for model_id in ordered_models {
            let is_builtin = builtin_model_ids.contains(&model_id);
            let effective_builtin_cfg = resolve_builtin_model_config(
                provider_id,
                template_id.as_deref(),
                &model_id,
                Some(api_type),
                Some(base_url),
            );
            let (personal_exact, use_recommended) =
                find_personal_model_rule(&doc, provider_id, &model_id);
            let mut effective_model_cfg = effective_builtin_cfg.clone();
            if let Some(exact) = personal_exact {
                deep_merge_overlay(&mut effective_model_cfg, exact);
            }
            ensure_complete_model_config(&mut effective_model_cfg);
            let model_enabled = effective_model_cfg
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let model_issues = validate_model_config(provider_id, &model_id, &effective_model_cfg);
            let model_executable = provider_executable && model_enabled && model_issues.is_empty();

            let mut model_obj = Map::new();
            model_obj.insert("kind".to_owned(), json!("candidate"));
            model_obj.insert("modelId".to_owned(), json!(model_id));
            model_obj.insert("builtin".to_owned(), json!(is_builtin));
            model_obj.insert("effectiveBuiltinConfig".to_owned(), effective_builtin_cfg);
            if let Some(exact) = personal_exact {
                model_obj.insert("personalExactConfig".to_owned(), exact.clone());
            }
            if let Some(recommended) = use_recommended {
                model_obj.insert("useRecommendedConfig".to_owned(), json!(recommended));
            }
            model_obj.insert("effectiveConfig".to_owned(), effective_model_cfg);
            model_obj.insert("enabled".to_owned(), json!(model_enabled));
            model_obj.insert("executable".to_owned(), json!(model_executable));
            model_obj.insert("selectable".to_owned(), json!(model_executable));
            model_obj.insert("issues".to_owned(), Value::Array(model_issues));
            models_out.push(Value::Object(model_obj));
        }

        let mut provider_obj = Map::new();
        provider_obj.insert("providerId".to_owned(), json!(provider_id));
        if let Some(name) = provider_name {
            provider_obj.insert("providerName".to_owned(), json!(name));
        }
        if let Some(tpl) = template_id {
            provider_obj.insert("templateId".to_owned(), json!(tpl));
        }
        provider_obj.insert("enabled".to_owned(), json!(enabled));
        provider_obj.insert("executable".to_owned(), json!(provider_executable));
        if let Some(builtin_cfg) = builtin_config {
            provider_obj.insert("effectiveBuiltinConfig".to_owned(), builtin_cfg);
        }
        if !is_synthesized {
            provider_obj.insert("personalConfig".to_owned(), hydrated_personal);
        }
        provider_obj.insert("effectiveConfig".to_owned(), effective_config);
        provider_obj.insert("issues".to_owned(), Value::Array(provider_issues));
        provider_obj.insert("models".to_owned(), Value::Array(models_out));
        providers_out.push(Value::Object(provider_obj));
    }

    json!({
        "revision": revision,
        "providerTemplates": templates,
        "providerOrder": provider_order,
        "providers": providers_out,
    })
}

fn read_configured_default_selection(doc: &Value) -> Option<Value> {
    if let Some(sel) = doc["config"]
        .get("defaultModelSelection")
        .filter(|v| v.is_object())
    {
        return Some(sel.clone());
    }
    settings::raw_json().and_then(|s| {
        s.get("defaultModelSelection")
            .filter(|v| v.is_object())
            .cloned()
    })
}

fn find_selectable_model<'a>(
    providers: &'a [Value],
    provider_id: &str,
    model_id: &str,
) -> Option<&'a Value> {
    providers
        .iter()
        .find(|p| p["providerId"].as_str() == Some(provider_id))
        .and_then(|p| p["models"].as_array())
        .and_then(|models| {
            models
                .iter()
                .find(|m| m["modelId"].as_str() == Some(model_id))
        })
}

fn model_reasoning_levels(model_entry: &Value) -> Vec<String> {
    json_string_vec(&model_entry["config"]["optionSpecs"]["reasoningLevel"]["values"])
}

fn first_fallback_selection(providers: &[Value]) -> Option<Value> {
    for provider in providers {
        if provider["config"]["visibility"].as_str() == Some("hidden") {
            continue;
        }
        let Some(provider_id) = provider["providerId"].as_str() else {
            continue;
        };
        let Some(models) = provider["models"].as_array() else {
            continue;
        };
        for model in models {
            let Some(model_id) = model["modelId"].as_str() else {
                continue;
            };
            let levels = model_reasoning_levels(model);
            let reasoning = default_thought_for(&levels, "");
            return Some(json!({
                "providerId": provider_id,
                "modelId": model_id,
                "options": { "reasoningLevel": reasoning },
            }));
        }
    }
    None
}

fn resolve_selection_against_providers(
    providers: &[Value],
    selection: Option<&Value>,
) -> (Value, Option<&'static str>) {
    let Some(sel) = selection.and_then(Value::as_object) else {
        return (Value::Null, Some("selection-missing"));
    };
    let Some(provider_id) = sel
        .get("providerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (Value::Null, Some("selection-missing"));
    };
    let Some(model_id) = sel
        .get("modelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (Value::Null, Some("selection-missing"));
    };
    let Some(provider) = providers
        .iter()
        .find(|p| p["providerId"].as_str() == Some(provider_id))
    else {
        return (Value::Null, Some("provider-not-found"));
    };
    if provider["config"]["visibility"].as_str() == Some("hidden") {
        return (Value::Null, Some("provider-not-found"));
    }
    let Some(model) = find_selectable_model(providers, provider_id, model_id) else {
        return (Value::Null, Some("model-not-found"));
    };
    let levels = model_reasoning_levels(model);
    let requested_level = sel
        .get("options")
        .and_then(|o| o.get("reasoningLevel"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match requested_level {
        None => (
            json!({
                "providerId": provider_id,
                "modelId": model_id,
            }),
            Some("reasoning-level-missing"),
        ),
        Some(level) if !levels.iter().any(|candidate| candidate == level) => (
            json!({
                "providerId": provider_id,
                "modelId": model_id,
            }),
            Some("reasoning-level-not-supported"),
        ),
        Some(level) => (
            json!({
                "providerId": provider_id,
                "modelId": model_id,
                "options": { "reasoningLevel": level },
            }),
            None,
        ),
    }
}

fn build_model_selection_view(ctx: &RpcContext<'_>, input: Option<&Value>) -> Value {
    let settings_view = build_provider_settings_view(ctx);
    let revision = settings_view["revision"].as_u64().unwrap_or(1);
    let mut selectable_providers = Vec::new();

    if let Some(providers) = settings_view["providers"].as_array() {
        for provider in providers {
            if provider["executable"].as_bool() != Some(true) {
                continue;
            }
            let models: Vec<Value> = provider["models"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter(|m| m["selectable"].as_bool() == Some(true))
                        .map(|m| {
                            json!({
                                "modelId": m["modelId"],
                                "config": m["effectiveConfig"],
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if models.is_empty() {
                continue;
            }
            let mut entry = Map::new();
            entry.insert("providerId".to_owned(), provider["providerId"].clone());
            if let Some(name) = provider.get("providerName") {
                entry.insert("providerName".to_owned(), name.clone());
            }
            if let Some(tpl) = provider.get("templateId") {
                entry.insert("templateId".to_owned(), tpl.clone());
            }
            entry.insert("config".to_owned(), provider["effectiveConfig"].clone());
            entry.insert("models".to_owned(), Value::Array(models));
            selectable_providers.push(Value::Object(entry));
        }
    }

    let (_, doc, _) = read_provider_config_doc();
    let configured = read_configured_default_selection(&doc);
    let preferred = configured
        .as_ref()
        .and_then(|sel| {
            let (resolved, issue) =
                resolve_selection_against_providers(&selectable_providers, Some(sel));
            issue.is_none().then_some(resolved)
        })
        .or_else(|| first_fallback_selection(&selectable_providers));

    let (effective_selection, selection_issue) = if let Some(obj) = input.and_then(Value::as_object)
        && obj.contains_key("selection")
    {
        resolve_selection_against_providers(&selectable_providers, obj.get("selection"))
    } else if let Some(ref pref) = preferred {
        (pref.clone(), None)
    } else {
        (Value::Null, Some("selection-missing"))
    };

    let mut out = Map::new();
    out.insert("revision".to_owned(), json!(revision));
    out.insert("providers".to_owned(), Value::Array(selectable_providers));
    if let Some(pref) = preferred {
        out.insert("preferredSelection".to_owned(), pref);
    }
    out.insert("effectiveSelection".to_owned(), effective_selection);
    if let Some(issue) = selection_issue {
        out.insert("selectionIssue".to_owned(), json!(issue));
    }
    Value::Object(out)
}

fn ensure_writable_provider_doc() -> Result<(PathBuf, Value), RpcError> {
    let (Some(path), mut doc, _) = read_provider_config_doc() else {
        return Err(RpcError::internal("unable to resolve provider config path"));
    };
    normalize_provider_config_doc(&mut doc);
    Ok((path, doc))
}

fn slugify_provider_id(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "custom".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn allocate_personal_provider_id(
    existing_rules: &[Value],
    template_id: Option<&str>,
    provider_name: Option<&str>,
) -> String {
    let existing: BTreeSet<String> = existing_rules
        .iter()
        .filter_map(|r| r["providerId"].as_str().map(str::to_owned))
        .collect();
    let seed = template_id
        .or(provider_name)
        .map(slugify_provider_id)
        .unwrap_or_else(|| "custom".to_owned());
    let base = format!("personal:{seed}");
    if !existing.contains(&base) {
        return base;
    }
    let mut idx = 2u32;
    loop {
        let candidate = format!("{base}-{idx}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn extract_and_store_api_key(provider_id: &str, config: &mut Value) -> Result<(), RpcError> {
    let Some(access) = config.get_mut("access").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if let Some(raw_key) = access.remove("apiKey") {
        match raw_key {
            Value::String(s) if !s.trim().is_empty() => {
                let cred_key = provider_api_key_credential_key(provider_id);
                save_credential(&cred_key, s.trim()).map_err(RpcError::internal)?;
            }
            Value::String(_) | Value::Null => {
                let cred_key = provider_api_key_credential_key(provider_id);
                delete_credential(&cred_key).map_err(RpcError::internal)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn dispatch_provider_settings_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getView" => Ok(build_provider_settings_view(ctx)),
        "refresh" => {
            notify_connected_kernel_provider_refresh(ctx);
            bump_revision(None);
            let (view, _) = broadcast_provider_and_model_views(ctx);
            Ok(view)
        }
        "createPersonalProvider" => handle_create_personal_provider(ctx),
        "savePersonalProviderOverlay" => handle_save_personal_provider_overlay(ctx),
        "deletePersonalProvider" => handle_delete_personal_provider(ctx),
        "reorderPersonalProviders" => handle_reorder_personal_providers(ctx),
        "reorderPersonalModels" => handle_reorder_personal_models(ctx),
        "addPersonalModel" => handle_add_personal_model(ctx),
        "renamePersonalModel" => handle_rename_personal_model(ctx),
        "deletePersonalModel" => handle_delete_personal_model(ctx),
        "savePersonalModelDraft" => handle_save_personal_model_draft(ctx),
        "setPersonalModelEnabled" => handle_set_personal_model_enabled(ctx),
        "resolveModelConfig" => handle_resolve_model_config(ctx),
        "testModelConnectivity" => handle_test_model_connectivity(ctx),
        _ => Err(RpcError::invalid_params(format!(
            "unsupported provider-settings method: {method}"
        ))),
    }
}

fn handle_create_personal_provider(ctx: &RpcContext<'_>) -> RpcResult {
    let input = ctx.arg(0).and_then(Value::as_object);
    let template_id = input
        .and_then(|o| o.get("templateId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let locale = input
        .and_then(|o| o.get("locale"))
        .and_then(Value::as_str)
        .unwrap_or("en-US");
    let explicit_name = input
        .and_then(|o| o.get("providerName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let template_doc = template_id.and_then(find_builtin_template);
    let resolved_name = explicit_name.map(str::to_owned).or_else(|| {
        template_doc.as_ref().and_then(|tpl| {
            tpl["templateNameMap"][locale]
                .as_str()
                .or_else(|| tpl["templateNameMap"]["en-US"].as_str())
                .or_else(|| tpl["templateNameMap"]["zh-CN"].as_str())
                .map(str::to_owned)
        })
    });

    let (path, mut doc) = ensure_writable_provider_doc()?;
    let existing_rules = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let provider_id =
        allocate_personal_provider_id(&existing_rules, template_id, resolved_name.as_deref());

    let mut initial_config = input
        .and_then(|o| o.get("initialConfig"))
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    extract_and_store_api_key(&provider_id, &mut initial_config)?;
    if let Some(obj) = initial_config.as_object_mut() {
        obj.entry("group")
            .or_insert_with(|| json!("standard-personal"));
    }

    let mut rule = Map::new();
    rule.insert("providerId".to_owned(), json!(provider_id));
    if let Some(tpl) = template_id {
        rule.insert("templateId".to_owned(), json!(tpl));
    }
    if let Some(name) = resolved_name {
        rule.insert("providerName".to_owned(), json!(name));
    }
    rule.insert("enabled".to_owned(), json!(true));
    rule.insert("config".to_owned(), initial_config);

    if let Some(rules) = doc["config"]["providerConfigRules"]["providerRules"].as_array_mut() {
        rules.push(Value::Object(rule));
    }
    if let Some(order) = doc["config"]["providerOrder"].as_array_mut() {
        order.push(json!(provider_id));
    }

    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(json!({
        "providerId": provider_id,
        "view": view,
    }))
}

fn handle_save_personal_provider_overlay(ctx: &RpcContext<'_>) -> RpcResult {
    let (provider_id, mut overlay_config, metadata) = if let Some(id) = ctx.arg_str(0) {
        let cfg = ctx.arg(1).cloned().unwrap_or_else(|| json!({}));
        let meta = ctx.arg(2).and_then(Value::as_object).cloned();
        (id.trim().to_owned(), cfg, meta)
    } else if let Some(obj) = ctx.arg(0).and_then(Value::as_object) {
        let id = obj
            .get("providerId")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let cfg = obj.get("config").cloned().unwrap_or_else(|| json!({}));
        let meta = obj.get("metadata").and_then(Value::as_object).cloned();
        (id, cfg, meta)
    } else {
        return Err(RpcError::invalid_params("missing providerId"));
    };

    if provider_id.is_empty() {
        return Err(RpcError::invalid_params("providerId cannot be empty"));
    }

    extract_and_store_api_key(&provider_id, &mut overlay_config)?;

    let (path, mut doc) = ensure_writable_provider_doc()?;
    let rules = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .ok_or_else(|| RpcError::internal("corrupt providerRules"))?;

    if let Some(existing) = rules
        .iter_mut()
        .find(|r| r["providerId"].as_str() == Some(provider_id.as_str()))
    {
        if let Some(existing_obj) = existing.as_object_mut() {
            if let Some(meta) = &metadata {
                if let Some(name) = meta.get("providerName") {
                    if name.is_null() {
                        existing_obj.remove("providerName");
                    } else if let Some(text) = name.as_str() {
                        existing_obj.insert("providerName".to_owned(), json!(text));
                    }
                }
                if let Some(tpl) = meta.get("templateId") {
                    if tpl.is_null() {
                        existing_obj.remove("templateId");
                    } else if let Some(text) = tpl.as_str() {
                        existing_obj.insert("templateId".to_owned(), json!(text));
                    }
                }
                if let Some(enabled) = meta.get("enabled").and_then(Value::as_bool) {
                    existing_obj.insert("enabled".to_owned(), json!(enabled));
                }
            }
            let current_cfg = existing_obj
                .entry("config".to_owned())
                .or_insert_with(|| json!({}));
            deep_merge_overlay(current_cfg, &overlay_config);
        }
    } else {
        let mut rule = Map::new();
        rule.insert("providerId".to_owned(), json!(provider_id));
        if let Some(tpl) = metadata
            .as_ref()
            .and_then(|m| m.get("templateId"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            rule.insert("templateId".to_owned(), json!(tpl));
        } else if find_builtin_template(&provider_id).is_some() {
            rule.insert("templateId".to_owned(), json!(provider_id));
        }
        if let Some(name) = metadata
            .as_ref()
            .and_then(|m| m.get("providerName"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            rule.insert("providerName".to_owned(), json!(name));
        }
        let enabled = metadata
            .as_ref()
            .and_then(|m| m.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        rule.insert("enabled".to_owned(), json!(enabled));
        rule.insert("config".to_owned(), overlay_config);
        rules.push(Value::Object(rule));
        if let Some(order) = doc["config"]["providerOrder"].as_array_mut()
            && !order
                .iter()
                .any(|v| v.as_str() == Some(provider_id.as_str()))
        {
            order.push(json!(provider_id));
        }
    }

    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_delete_personal_provider(ctx: &RpcContext<'_>) -> RpcResult {
    let provider_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("providerId"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?;

    let (path, mut doc) = ensure_writable_provider_doc()?;
    if let Some(rules) = doc["config"]["providerConfigRules"]["providerRules"].as_array_mut() {
        rules.retain(|r| r["providerId"].as_str() != Some(provider_id));
    }
    if let Some(order) = doc["config"]["providerOrder"].as_array_mut() {
        order.retain(|v| v.as_str() != Some(provider_id));
    }
    for bucket in ["providerModelRules", "manualProviderModelRules"] {
        if let Some(rules) = doc["config"]["modelConfigRules"][bucket].as_array_mut() {
            rules.retain(|r| r["providerId"].as_str() != Some(provider_id));
        }
    }
    if doc["config"]["defaultModelSelection"]["providerId"].as_str() == Some(provider_id)
        && let Some(cfg) = doc["config"].as_object_mut()
    {
        cfg.remove("defaultModelSelection");
        persist_default_model_selection_setting(None);
    }

    let _ = delete_credential(&provider_api_key_credential_key(provider_id));
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_reorder_personal_providers(ctx: &RpcContext<'_>) -> RpcResult {
    let requested = ctx
        .arg(0)
        .and_then(|v| {
            v.as_array()
                .or_else(|| v.get("providerIds").and_then(Value::as_array))
        })
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .ok_or_else(|| RpcError::invalid_params("missing providerIds array"))?;

    let (path, mut doc) = ensure_writable_provider_doc()?;
    let mut deduped = Vec::new();
    for id in requested {
        if !deduped.contains(&id) {
            deduped.push(id);
        }
    }
    if let Some(rules) = doc["config"]["providerConfigRules"]["providerRules"].as_array() {
        for rule in rules {
            if let Some(id) = rule["providerId"].as_str()
                && !deduped.iter().any(|existing| existing == id)
            {
                deduped.push(id.to_owned());
            }
        }
    }
    doc["config"]["providerOrder"] = Value::Array(deduped.into_iter().map(Value::String).collect());
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_reorder_personal_models(ctx: &RpcContext<'_>) -> RpcResult {
    let (provider_id, model_ids) = if let Some(id) = ctx.arg_str(0) {
        let ids = ctx
            .arg(1)
            .map(json_string_vec)
            .ok_or_else(|| RpcError::invalid_params("missing modelIds"))?;
        (id.trim().to_owned(), ids)
    } else if let Some(obj) = ctx.arg(0).and_then(Value::as_object) {
        let id = obj
            .get("providerId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let ids = obj.get("modelIds").map(json_string_vec).unwrap_or_default();
        (id, ids)
    } else {
        return Err(RpcError::invalid_params("missing providerId"));
    };

    if provider_id.is_empty() {
        return Err(RpcError::invalid_params("providerId cannot be empty"));
    }

    let (path, mut doc) = ensure_writable_provider_doc()?;
    ensure_provider_rule_exists(&mut doc, &provider_id);
    if let Some(rule) = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .and_then(|rules| {
            rules
                .iter_mut()
                .find(|r| r["providerId"].as_str() == Some(provider_id.as_str()))
        })
        && let Some(cfg) = rule.get_mut("config").and_then(Value::as_object_mut)
    {
        cfg.insert(
            "modelOrder".to_owned(),
            Value::Array(model_ids.into_iter().map(Value::String).collect()),
        );
    }

    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn ensure_provider_rule_exists(doc: &mut Value, provider_id: &str) {
    let exists = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array()
        .is_some_and(|rules| {
            rules
                .iter()
                .any(|r| r["providerId"].as_str() == Some(provider_id))
        });
    if exists {
        return;
    }
    let mut rule = Map::new();
    rule.insert("providerId".to_owned(), json!(provider_id));
    if let Some(tpl) = find_builtin_template(provider_id) {
        rule.insert("templateId".to_owned(), json!(provider_id));
        if let Some(name) = tpl["templateNameMap"]["en-US"]
            .as_str()
            .or_else(|| tpl["templateNameMap"]["zh-CN"].as_str())
        {
            rule.insert("providerName".to_owned(), json!(name));
        }
    }
    rule.insert("enabled".to_owned(), json!(true));
    rule.insert("config".to_owned(), json!({ "group": "standard-personal" }));
    if let Some(rules) = doc["config"]["providerConfigRules"]["providerRules"].as_array_mut() {
        rules.push(Value::Object(rule));
    }
    if let Some(order) = doc["config"]["providerOrder"].as_array_mut()
        && !order.iter().any(|v| v.as_str() == Some(provider_id))
    {
        order.push(json!(provider_id));
    }
}

fn upsert_model_rule_in_doc(
    doc: &mut Value,
    provider_id: &str,
    model_id: &str,
    config: Value,
    use_recommended: Option<bool>,
) {
    let is_manual = use_recommended == Some(false);
    let target_bucket = if is_manual {
        "manualProviderModelRules"
    } else {
        "providerModelRules"
    };
    let other_bucket = if is_manual {
        "providerModelRules"
    } else {
        "manualProviderModelRules"
    };

    if let Some(other) = doc["config"]["modelConfigRules"][other_bucket].as_array_mut() {
        other.retain(|r| {
            !(r["providerId"].as_str() == Some(provider_id)
                && r["modelId"].as_str() == Some(model_id))
        });
    }
    if let Some(target) = doc["config"]["modelConfigRules"][target_bucket].as_array_mut() {
        target.retain(|r| {
            !(r["providerId"].as_str() == Some(provider_id)
                && r["modelId"].as_str() == Some(model_id))
        });
        let mut entry = Map::new();
        entry.insert("providerId".to_owned(), json!(provider_id));
        entry.insert("modelId".to_owned(), json!(model_id));
        if let Some(rec) = use_recommended
            && !is_manual
        {
            entry.insert("useRecommendedConfig".to_owned(), json!(rec));
        }
        entry.insert("config".to_owned(), config);
        target.push(Value::Object(entry));
    }
}

fn handle_add_personal_model(ctx: &RpcContext<'_>) -> RpcResult {
    let provider_id = ctx
        .arg_str(0)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?
        .to_owned();
    let model_id = ctx
        .arg_str(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?
        .to_owned();
    let config = ctx.arg(2).cloned().unwrap_or_else(|| json!({}));
    let use_recommended = ctx.arg(3).and_then(Value::as_bool);

    let (path, mut doc) = ensure_writable_provider_doc()?;
    ensure_provider_rule_exists(&mut doc, &provider_id);

    if let Some(rule) = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .and_then(|rules| {
            rules
                .iter_mut()
                .find(|r| r["providerId"].as_str() == Some(provider_id.as_str()))
        })
        && let Some(cfg) = rule.get_mut("config").and_then(Value::as_object_mut)
    {
        let mut personal_ids = cfg
            .get("personalModelIds")
            .map(json_string_vec)
            .unwrap_or_default();
        if !personal_ids.contains(&model_id) {
            personal_ids.push(model_id.clone());
        }
        cfg.insert(
            "personalModelIds".to_owned(),
            Value::Array(personal_ids.into_iter().map(Value::String).collect()),
        );
    }

    upsert_model_rule_in_doc(&mut doc, &provider_id, &model_id, config, use_recommended);
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn rename_model_in_doc(
    doc: &mut Value,
    provider_id: &str,
    current_model_id: &str,
    next_model_id: &str,
) {
    if current_model_id == next_model_id {
        return;
    }
    if let Some(rule) = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .and_then(|rules| {
            rules
                .iter_mut()
                .find(|r| r["providerId"].as_str() == Some(provider_id))
        })
        && let Some(cfg) = rule.get_mut("config").and_then(Value::as_object_mut)
    {
        for field in ["personalModelIds", "modelOrder"] {
            if let Some(arr) = cfg.get_mut(field).and_then(Value::as_array_mut) {
                let mut seen = BTreeSet::new();
                let mut updated = Vec::with_capacity(arr.len());
                for item in arr.iter() {
                    if let Some(text) = item.as_str() {
                        let mapped = if text == current_model_id {
                            next_model_id
                        } else {
                            text
                        };
                        if seen.insert(mapped.to_owned()) {
                            updated.push(Value::String(mapped.to_owned()));
                        }
                    }
                }
                *arr = updated;
            }
        }
    }
    for bucket in ["providerModelRules", "manualProviderModelRules"] {
        if let Some(rules) = doc["config"]["modelConfigRules"][bucket].as_array_mut() {
            for rule in rules.iter_mut() {
                if rule["providerId"].as_str() == Some(provider_id)
                    && rule["modelId"].as_str() == Some(current_model_id)
                    && let Some(obj) = rule.as_object_mut()
                {
                    obj.insert("modelId".to_owned(), json!(next_model_id));
                }
            }
        }
    }
    if doc["config"]["defaultModelSelection"]["providerId"].as_str() == Some(provider_id)
        && doc["config"]["defaultModelSelection"]["modelId"].as_str() == Some(current_model_id)
        && let Some(sel) = doc["config"]["defaultModelSelection"].as_object_mut()
    {
        sel.insert("modelId".to_owned(), json!(next_model_id));
    }
}

fn handle_rename_personal_model(ctx: &RpcContext<'_>) -> RpcResult {
    let provider_id = ctx
        .arg_str(0)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?
        .to_owned();
    let current_model_id = ctx
        .arg_str(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing currentModelId"))?
        .to_owned();
    let next_model_id = ctx
        .arg_str(2)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing nextModelId"))?
        .to_owned();

    let (path, mut doc) = ensure_writable_provider_doc()?;
    rename_model_in_doc(&mut doc, &provider_id, &current_model_id, &next_model_id);
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_delete_personal_model(ctx: &RpcContext<'_>) -> RpcResult {
    let provider_id = ctx
        .arg_str(0)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?
        .to_owned();
    let model_id = ctx
        .arg_str(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?
        .to_owned();

    let (path, mut doc) = ensure_writable_provider_doc()?;
    if let Some(rule) = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .and_then(|rules| {
            rules
                .iter_mut()
                .find(|r| r["providerId"].as_str() == Some(provider_id.as_str()))
        })
        && let Some(cfg) = rule.get_mut("config").and_then(Value::as_object_mut)
    {
        for field in ["personalModelIds", "modelOrder"] {
            if let Some(arr) = cfg.get_mut(field).and_then(Value::as_array_mut) {
                arr.retain(|v| v.as_str() != Some(model_id.as_str()));
            }
        }
    }
    for bucket in ["providerModelRules", "manualProviderModelRules"] {
        if let Some(rules) = doc["config"]["modelConfigRules"][bucket].as_array_mut() {
            rules.retain(|r| {
                !(r["providerId"].as_str() == Some(provider_id.as_str())
                    && r["modelId"].as_str() == Some(model_id.as_str()))
            });
        }
    }
    if doc["config"]["defaultModelSelection"]["providerId"].as_str() == Some(provider_id.as_str())
        && doc["config"]["defaultModelSelection"]["modelId"].as_str() == Some(model_id.as_str())
        && let Some(cfg) = doc["config"].as_object_mut()
    {
        cfg.remove("defaultModelSelection");
        persist_default_model_selection_setting(None);
    }

    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_save_personal_model_draft(ctx: &RpcContext<'_>) -> RpcResult {
    let input = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing savePersonalModelDraft payload"))?;
    let provider_id = input
        .get("providerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?
        .to_owned();
    let original_model_id = input
        .get("originalModelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let next_model_id = input
        .get("nextModelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing nextModelId"))?
        .to_owned();
    let personal_config = input
        .get("personalConfig")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let use_recommended = input.get("useRecommendedConfig").and_then(Value::as_bool);

    let (path, mut doc) = ensure_writable_provider_doc()?;
    ensure_provider_rule_exists(&mut doc, &provider_id);

    if !original_model_id.is_empty() && original_model_id != next_model_id {
        rename_model_in_doc(&mut doc, &provider_id, &original_model_id, &next_model_id);
    }

    if let Some(rule) = doc["config"]["providerConfigRules"]["providerRules"]
        .as_array_mut()
        .and_then(|rules| {
            rules
                .iter_mut()
                .find(|r| r["providerId"].as_str() == Some(provider_id.as_str()))
        })
    {
        let template_builtins = rule
            .get("templateId")
            .and_then(Value::as_str)
            .and_then(find_builtin_template)
            .map(|tpl| json_string_vec(&tpl["config"]["builtinModelIds"]))
            .unwrap_or_default();
        if !template_builtins.contains(&next_model_id)
            && let Some(cfg) = rule.get_mut("config").and_then(Value::as_object_mut)
        {
            let mut personal_ids = cfg
                .get("personalModelIds")
                .map(json_string_vec)
                .unwrap_or_default();
            if !personal_ids.contains(&next_model_id) {
                personal_ids.push(next_model_id.clone());
            }
            cfg.insert(
                "personalModelIds".to_owned(),
                Value::Array(personal_ids.into_iter().map(Value::String).collect()),
            );
        }
    }

    upsert_model_rule_in_doc(
        &mut doc,
        &provider_id,
        &next_model_id,
        personal_config,
        use_recommended,
    );
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_set_personal_model_enabled(ctx: &RpcContext<'_>) -> RpcResult {
    let provider_id = ctx
        .arg_str(0)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?
        .to_owned();
    let model_id = ctx
        .arg_str(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?
        .to_owned();
    let enabled = ctx
        .arg(2)
        .and_then(Value::as_bool)
        .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;

    let (path, mut doc) = ensure_writable_provider_doc()?;
    ensure_provider_rule_exists(&mut doc, &provider_id);

    let (existing_cfg, existing_rec) = find_personal_model_rule(&doc, &provider_id, &model_id);
    let mut updated = existing_cfg.cloned().unwrap_or_else(|| json!({}));
    if let Some(obj) = updated.as_object_mut() {
        obj.insert("enabled".to_owned(), json!(enabled));
    }
    upsert_model_rule_in_doc(&mut doc, &provider_id, &model_id, updated, existing_rec);
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    notify_connected_kernel_provider_refresh(ctx);
    let (view, _) = broadcast_provider_and_model_views(ctx);
    Ok(view)
}

fn handle_resolve_model_config(ctx: &RpcContext<'_>) -> RpcResult {
    let input = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing resolveModelConfig input"))?;
    let provider_id = input
        .get("providerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?;
    let model_id = input
        .get("modelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?;

    let settings_view = build_provider_settings_view(ctx);
    let provider = settings_view["providers"].as_array().and_then(|list| {
        list.iter()
            .find(|p| p["providerId"].as_str() == Some(provider_id))
    });
    let template_id = provider.and_then(|p| p["templateId"].as_str());
    let api_type = provider.and_then(|p| p["effectiveConfig"]["api"]["type"].as_str());
    let base_url = provider.and_then(|p| p["effectiveConfig"]["api"]["baseUrl"].as_str());

    let inherited =
        resolve_builtin_model_config(provider_id, template_id, model_id, api_type, base_url);
    let mut effective = inherited.clone();
    if let Some(personal_cfg) = input.get("personalConfig") {
        deep_merge_overlay(&mut effective, personal_cfg);
    } else {
        let (_, doc, _) = read_provider_config_doc();
        let (saved_exact, _) = find_personal_model_rule(&doc, provider_id, model_id);
        if let Some(exact) = saved_exact {
            deep_merge_overlay(&mut effective, exact);
        }
    }
    ensure_complete_model_config(&mut effective);
    let issues = validate_model_config(provider_id, model_id, &effective);

    Ok(json!({
        "inheritedConfig": inherited,
        "effectiveConfig": effective,
        "issues": issues,
    }))
}

fn handle_test_model_connectivity(ctx: &RpcContext<'_>) -> RpcResult {
    let input = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing testModelConnectivity input"))?;
    let provider_id = input
        .get("providerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?;
    let model_id = input
        .get("modelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?;

    let view = build_provider_settings_view(ctx);
    let Some(provider) = view["providers"].as_array().and_then(|list| {
        list.iter()
            .find(|p| p["providerId"].as_str() == Some(provider_id))
    }) else {
        return Ok(json!({
            "success": false,
            "error": {
                "code": "provider-unavailable",
                "message": "This provider is currently unavailable for connectivity testing.",
            },
        }));
    };
    if provider["enabled"].as_bool() != Some(true) || provider["executable"].as_bool() != Some(true)
    {
        return Ok(json!({
            "success": false,
            "error": {
                "code": "provider-unavailable",
                "message": "This provider is currently unavailable for connectivity testing.",
            },
        }));
    }
    let Some(model) = provider["models"].as_array().and_then(|list| {
        list.iter()
            .find(|m| m["modelId"].as_str() == Some(model_id))
    }) else {
        return Ok(json!({
            "success": false,
            "error": {
                "code": "model-unavailable",
                "message": "This model is currently unavailable for connectivity testing.",
            },
        }));
    };
    if model["enabled"].as_bool() != Some(true) || model["executable"].as_bool() != Some(true) {
        return Ok(json!({
            "success": false,
            "error": {
                "code": "model-unavailable",
                "message": "This model is currently unavailable for connectivity testing.",
            },
        }));
    }

    // 优先经已连接的 nibi-rs 内核执行连通性探测。
    let kernel = ctx
        .bridge
        .host()
        .lock()
        .ok()
        .and_then(|host| host.kernel().cloned());
    if let Some(client) = kernel
        && let Ok(res) = client.call_rpc(
            "provider/testModelConnectivity",
            json!({
                "workspacePath": ctx.workspace_path().to_string_lossy(),
                "providerId": provider_id,
                "modelId": model_id,
            }),
        )
        && res.get("success").is_some()
    {
        return Ok(res);
    }

    let base_url = provider["effectiveConfig"]["api"]["baseUrl"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .trim_end_matches('/');
    let api_type = provider["effectiveConfig"]["api"]["type"]
        .as_str()
        .unwrap_or("openai-chat-completions");
    let api_key = provider["effectiveConfig"]["access"]["apiKey"]
        .as_str()
        .unwrap_or_default()
        .trim();

    let probe_url = match api_type {
        "anthropic-messages" => format!("{base_url}/v1/models"),
        "google-generative-ai" | "google-interactions" => format!("{base_url}/models"),
        _ => format!("{base_url}/models"),
    };
    let mut request = HttpRequest::get(probe_url).timeout(15);
    if !api_key.is_empty() {
        match api_type {
            "anthropic-messages" => {
                request = request
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01");
            }
            "google-generative-ai" | "google-interactions" => {
                request = request.header("x-goog-api-key", api_key);
            }
            _ => {
                request = request.header("Authorization", format!("Bearer {api_key}"));
            }
        }
    }
    if let Some(headers) = provider["effectiveConfig"]["api"]["headers"].as_object() {
        for (k, v) in headers {
            if let Some(val) = v.as_str() {
                request = request.header(k, val);
            }
        }
    }

    let transport = ReqwestTransport;
    match transport.execute_no_redirect(&request) {
        Ok(resp) if (200..300).contains(&resp.status) => Ok(json!({ "success": true })),
        Ok(resp) if resp.status == 401 || resp.status == 403 => Ok(json!({
            "success": false,
            "error": { "message": format!("Authentication failed (HTTP {})", resp.status) },
        })),
        Ok(resp) => Ok(json!({
            "success": false,
            "error": { "message": format!("Provider endpoint returned HTTP {}", resp.status) },
        })),
        Err(error) => Ok(json!({
            "success": false,
            "error": { "message": error },
        })),
    }
}

fn dispatch_model_selection_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getView" => Ok(build_model_selection_view(ctx, ctx.arg(0))),
        "refresh" => {
            notify_connected_kernel_provider_refresh(ctx);
            bump_revision(None);
            let (_, model_view) = broadcast_provider_and_model_views(ctx);
            Ok(model_view)
        }
        "setPreferredSelection" | "selectModel" | "updatePreferredSelection" => {
            handle_set_preferred_selection(ctx)
        }
        "setReasoningLevel" => handle_set_reasoning_level(ctx),
        _ => Err(RpcError::invalid_params(format!(
            "unsupported model-selection method: {method}"
        ))),
    }
}

fn parse_model_selection_args(ctx: &RpcContext<'_>) -> Result<Value, RpcError> {
    if let Some(obj) = ctx.arg(0).and_then(Value::as_object) {
        let candidate = obj
            .get("selection")
            .and_then(Value::as_object)
            .unwrap_or(obj);
        let provider_id = candidate
            .get("providerId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("missing providerId"))?;
        let model_id = candidate
            .get("modelId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::invalid_params("missing modelId"))?;
        let reasoning = candidate
            .get("options")
            .and_then(|o| o.get("reasoningLevel"))
            .and_then(Value::as_str)
            .or_else(|| candidate.get("reasoningLevel").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut selection = json!({
            "providerId": provider_id,
            "modelId": model_id,
        });
        if let Some(level) = reasoning {
            selection["options"] = json!({ "reasoningLevel": level });
        }
        return Ok(selection);
    }
    let provider_id = ctx
        .arg_str(0)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing providerId"))?;
    let model_id = ctx
        .arg_str(1)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing modelId"))?;
    let mut selection = json!({
        "providerId": provider_id,
        "modelId": model_id,
    });
    if let Some(level) = ctx.arg_str(2).map(str::trim).filter(|s| !s.is_empty()) {
        selection["options"] = json!({ "reasoningLevel": level });
    }
    Ok(selection)
}

fn handle_set_preferred_selection(ctx: &RpcContext<'_>) -> RpcResult {
    let mut selection = parse_model_selection_args(ctx)?;
    let current_view = build_model_selection_view(ctx, None);
    let providers = current_view["providers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if selection["options"]["reasoningLevel"].as_str().is_none()
        && let (Some(pid), Some(mid)) = (
            selection["providerId"].as_str(),
            selection["modelId"].as_str(),
        )
        && let Some(model_entry) = find_selectable_model(&providers, pid, mid)
    {
        let levels = model_reasoning_levels(model_entry);
        let fallback = default_thought_for(&levels, "");
        selection["options"] = json!({ "reasoningLevel": fallback });
    }

    let (path, mut doc) = ensure_writable_provider_doc()?;
    doc["config"]["defaultModelSelection"] = selection.clone();
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    persist_default_model_selection_setting(Some(&selection));
    let (_, model_view) = broadcast_provider_and_model_views(ctx);
    Ok(model_view)
}

fn handle_set_reasoning_level(ctx: &RpcContext<'_>) -> RpcResult {
    let level = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("reasoningLevel"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing reasoningLevel"))?;

    let current_view = build_model_selection_view(ctx, None);
    let base = ctx
        .arg(0)
        .and_then(|v| v.get("selection"))
        .filter(|v| v.is_object())
        .cloned()
        .or_else(|| {
            current_view
                .get("preferredSelection")
                .filter(|v| v.is_object())
                .cloned()
        })
        .or_else(|| {
            current_view
                .get("effectiveSelection")
                .filter(|v| v.is_object())
                .cloned()
        })
        .ok_or_else(|| RpcError::invalid_params("no active model selection to update"))?;

    let mut updated = base;
    updated["options"] = json!({ "reasoningLevel": level });

    let (path, mut doc) = ensure_writable_provider_doc()?;
    doc["config"]["defaultModelSelection"] = updated.clone();
    persist_provider_config_doc(&path, &mut doc).map_err(RpcError::internal)?;
    persist_default_model_selection_setting(Some(&updated));
    let (_, model_view) = broadcast_provider_and_model_views(ctx);
    Ok(model_view)
}

// ── MCP User Directory & Workspace Trust ─────────────────────────────────────

fn map_mcp_source(raw: &str) -> &'static str {
    match raw {
        "nibi" | "nibiagentmcp" => "nibiagentmcp",
        "claudeclimcp" => "claudeclimcp",
        "geminiclimcp" => "geminiclimcp",
        "codexclimcp" => "codexclimcp",
        "opencodemcp" => "opencodemcp",
        _ => "mcp",
    }
}

fn handle_load_mcp_from_user_directory(ctx: &RpcContext<'_>) -> RpcResult {
    let ws = ctx.workspace_path();
    let Some(ext) = ExtensionPaths::resolve(&ws) else {
        return Ok(json!({ "servers": [] }));
    };
    let snap = load_snapshot(&ext, &[]).map_err(RpcError::internal)?;
    let ws_str = ws.to_string_lossy().into_owned();
    let ws_identity = ctx
        .param_str("workspaceIdentity")
        .map(str::to_owned)
        .unwrap_or_else(|| workspace_identity(&ws));

    let mut servers_out = Vec::with_capacity(snap.mcp_servers.len());
    let mut workspace_servers = Vec::new();
    let mut workspace_source_paths: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for srv in snap.mcp_servers {
        let scope_str = match srv.scope {
            ExtensionScope::User => "user",
            ExtensionScope::Workspace => "workspace",
        };
        let file_path = srv.path.to_string_lossy().into_owned();
        if srv.scope == ExtensionScope::Workspace {
            workspace_servers.push((srv.name.clone(), srv.config.clone(), srv.enabled));
            workspace_source_paths
                .entry(srv.name.clone())
                .or_default()
                .push(file_path.clone());
        }
        let mut rec = Map::new();
        rec.insert("source".to_owned(), json!(map_mcp_source(&srv.source)));
        rec.insert("scope".to_owned(), json!(scope_str));
        rec.insert("name".to_owned(), json!(srv.name));
        rec.insert("config".to_owned(), srv.config);
        rec.insert("enabled".to_owned(), json!(srv.enabled));
        if srv.scope == ExtensionScope::Workspace {
            rec.insert("projectPath".to_owned(), json!(ws_str));
        }
        rec.insert(
            "file".to_owned(),
            json!({
                "format": "json",
                "filePath": file_path,
            }),
        );
        servers_out.push(Value::Object(rec));
    }

    let mut result = Map::new();
    result.insert("servers".to_owned(), Value::Array(servers_out));

    if !workspace_servers.is_empty() {
        let inspection = inspect_workspace_mcp_trust(
            &ext.trust_store_path(),
            &ws_identity,
            &ws,
            &workspace_servers,
        );
        let mut trust_map = Map::new();
        for (name, review) in inspection.reviews {
            let source_paths = workspace_source_paths.remove(&name).unwrap_or_default();
            trust_map.insert(
                name,
                json!({
                    "declarationDigest": review.declaration_digest,
                    "configuredEnabled": review.configured_enabled,
                    "transport": review.transport,
                    "sourcePaths": source_paths,
                    "display": review.display,
                    "trusted": review.trusted,
                    "declarationChanged": review.declaration_changed,
                }),
            );
        }
        result.insert("trust".to_owned(), Value::Object(trust_map));
        if !inspection.unreviewable.is_empty() {
            result.insert("unreviewable".to_owned(), json!(inspection.unreviewable));
        }
        if inspection.store_corrupt {
            result.insert(
                "trustReasonCode".to_owned(),
                json!("workspace_mcp_trust_unavailable"),
            );
        }
    }

    Ok(Value::Object(result))
}

fn handle_save_mcp_to_user_directory(ctx: &RpcContext<'_>) -> RpcResult {
    let payload = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing saveMcpToUserDirectory payload"))?;
    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("upsert");
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing MCP server name"))?;
    let project_path = payload
        .get("projectPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (ws, scope) = match project_path {
        Some(project) => (PathBuf::from(project), ExtensionScope::Workspace),
        None => (ctx.workspace_path(), ExtensionScope::User),
    };
    let Some(ext) = ExtensionPaths::resolve(&ws) else {
        return Ok(json!({
            "success": false,
            "error": "unable to resolve extension paths",
        }));
    };

    let outcome = match action {
        "upsert" => {
            let mut config = payload.get("config").cloned().unwrap_or_else(|| json!({}));
            if let Some(enabled) = payload.get("enabled").and_then(Value::as_bool)
                && let Some(obj) = config.as_object_mut()
            {
                obj.insert("enabled".to_owned(), json!(enabled));
            }
            upsert_mcp_server(&ext, scope, Some(name), name, &config)
        }
        "delete" => delete_mcp_server(&ext, scope, name),
        "set-enabled" => {
            let enabled = payload
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| RpcError::invalid_params("missing enabled flag"))?;
            set_mcp_enabled(&ext, scope, name, enabled)
        }
        other => Err(format!("unsupported MCP save action: {other}")),
    };

    match outcome {
        Ok(()) => Ok(json!({ "success": true })),
        Err(error) => Ok(json!({ "success": false, "error": error })),
    }
}

fn handle_decide_workspace_mcp_trust(ctx: &RpcContext<'_>) -> RpcResult {
    let payload = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing decideWorkspaceMcpTrust payload"))?;
    let workspace_path_str = payload
        .get("workspacePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
    let server_name = payload
        .get("serverName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing serverName"))?;
    let declaration_digest = payload
        .get("declarationDigest")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing declarationDigest"))?;
    let trusted = payload
        .get("trusted")
        .and_then(Value::as_bool)
        .ok_or_else(|| RpcError::invalid_params("missing trusted boolean"))?;

    let ws = PathBuf::from(workspace_path_str);
    let Some(ext) = ExtensionPaths::resolve(&ws) else {
        return Ok(json!({
            "accepted": false,
            "reasonCode": "workspace_mcp_trust_unavailable",
        }));
    };
    let Ok(snap) = load_snapshot(&ext, &[]) else {
        return Ok(json!({
            "accepted": false,
            "reasonCode": "workspace_mcp_trust_unavailable",
        }));
    };
    let workspace_servers: Vec<(String, Value, bool)> = snap
        .mcp_servers
        .into_iter()
        .filter(|srv| srv.scope == ExtensionScope::Workspace)
        .map(|srv| (srv.name, srv.config, srv.enabled))
        .collect();
    let ws_identity = payload
        .get("workspaceIdentity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| workspace_identity(&ws));

    match decide_workspace_mcp_trust(
        &ext.trust_store_path(),
        &ws_identity,
        &ws,
        &workspace_servers,
        server_name,
        declaration_digest,
        trusted,
        None,
    ) {
        Ok(()) => Ok(json!({ "accepted": true })),
        Err(reason) if reason == "workspace_mcp_declaration_changed" => Ok(json!({
            "accepted": false,
            "reasonCode": "workspace_mcp_declaration_changed",
        })),
        Err(_) => Ok(json!({
            "accepted": false,
            "reasonCode": "workspace_mcp_trust_unavailable",
        })),
    }
}

// ── Prompt Attachment Transfer & File Materialization ────────────────────────

fn sanitize_single_segment(raw: &str, fallback: &str) -> String {
    let leaf = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_matches('.');
    let cleaned: String = leaf
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let collapsed = cleaned.trim_matches('.');
    if collapsed.is_empty() || collapsed.contains("..") {
        fallback.to_owned()
    } else {
        collapsed.to_owned()
    }
}

fn decode_binary_value(value: &Value) -> Result<Vec<u8>, String> {
    match value {
        Value::String(b64) => BASE64_STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("invalid base64 binary payload: {e}")),
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let byte = item
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| "invalid byte entry in array".to_owned())?;
                out.push(byte);
            }
            Ok(out)
        }
        Value::Object(map) => {
            let mut pairs: Vec<(usize, u8)> = Vec::with_capacity(map.len());
            for (k, v) in map {
                let idx = k
                    .parse::<usize>()
                    .map_err(|_| "invalid numeric key in binary map".to_owned())?;
                let byte = v
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| "invalid byte value in binary map".to_owned())?;
                pairs.push((idx, byte));
            }
            pairs.sort_by_key(|(idx, _)| *idx);
            Ok(pairs.into_iter().map(|(_, b)| b).collect())
        }
        _ => Err("unsupported binary payload type".to_owned()),
    }
}

fn dispatch_prompt_attachment_transfer_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    ensure_bridge_cleanup_hook(ctx);
    match method {
        "stage" | "transfer" => handle_stage_prompt_attachment(ctx),
        "adopt" => {
            let op_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("operationId"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing operationId"))?;
            let mut states = bridge_states()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(state) = states.get_mut(&ctx.bridge.instance_id())
                && let Some(entry) = state.staged_attachments.get_mut(op_id)
            {
                entry.adopted = true;
            }
            Ok(Value::Null)
        }
        "cancel" => {
            let op_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("operationId"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing operationId"))?;
            let removed = {
                let mut states = bridge_states()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                states
                    .get_mut(&ctx.bridge.instance_id())
                    .and_then(|state| state.staged_attachments.remove(op_id))
            };
            if let Some(entry) = removed {
                let _ = fs::remove_file(&entry.staged_path);
            }
            ctx.bridge.push_service_event(
                "prompt-attachment-transfer",
                "onDynamicProgress",
                json!({
                    "operationId": op_id,
                    "phase": "canceled",
                    "uploadedBytes": 0,
                    "totalBytes": 0,
                }),
                Some(op_id),
            );
            Ok(Value::Null)
        }
        "cleanup" => {
            let op_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("operationId"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing operationId"))?;
            let removed = {
                let mut states = bridge_states()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                states
                    .get_mut(&ctx.bridge.instance_id())
                    .and_then(|state| state.staged_attachments.remove(op_id))
            };
            if let Some(entry) = removed {
                let _ = fs::remove_file(&entry.staged_path);
            }
            Ok(Value::Null)
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported prompt-attachment-transfer method: {method}"
        ))),
    }
}

fn handle_stage_prompt_attachment(ctx: &RpcContext<'_>) -> RpcResult {
    let params = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing stage payload"))?;
    let operation_id = params
        .get("operationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("op-{}", now_millis()));
    let local_path_str = params
        .get("localPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing localPath"))?;
    let local_path = Path::new(local_path_str);
    let file_name = params
        .get("fileName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| local_path.file_name().and_then(|n| n.to_str()))
        .unwrap_or("attachment.bin");
    let raw_mime = params
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let normalized_mime = normalize_mime_type(raw_mime, file_name);
    let effective_mime = PreviewImageFormat::from_mime_type(&normalized_mime)
        .map(PreviewImageFormat::mime_type)
        .unwrap_or(normalized_mime.as_str())
        .to_owned();

    let metadata = fs::metadata(local_path)
        .map_err(|e| RpcError::invalid_params(format!("attachment file unreadable: {e}")))?;
    if !metadata.is_file() {
        return Err(RpcError::invalid_params("attachment path is not a file"));
    }
    let size = metadata.len();
    validate_path_attachment(local_path, &effective_mime, size)
        .map_err(RpcError::invalid_params)?;

    let bytes = fs::read(local_path)
        .map_err(|e| RpcError::internal(format!("failed to read attachment: {e}")))?;
    validate_upload_bytes(&bytes).map_err(RpcError::invalid_params)?;
    let plan = plan_upload(&bytes, operation_id.clone()).map_err(RpcError::invalid_params)?;

    ctx.bridge.push_service_event(
        "prompt-attachment-transfer",
        "onDynamicProgress",
        json!({
            "operationId": operation_id,
            "phase": "uploading",
            "uploadedBytes": 0,
            "totalBytes": plan.total_bytes,
        }),
        Some(&operation_id),
    );

    let stage_dir = ShellPaths::resolve()
        .map(|p| p.config_dir().join("staged-attachments"))
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-staged-attachments"));
    fs::create_dir_all(&stage_dir).map_err(|e| RpcError::internal(e.to_string()))?;
    let safe_op = sanitize_single_segment(&operation_id, "op");
    let safe_file = sanitize_single_segment(file_name, "attachment.bin");
    let staged_path = stage_dir.join(format!("{safe_op}-{safe_file}"));
    fs::write(&staged_path, &bytes).map_err(|e| RpcError::internal(e.to_string()))?;

    ctx.bridge.push_service_event(
        "prompt-attachment-transfer",
        "onDynamicProgress",
        json!({
            "operationId": operation_id,
            "phase": "committing",
            "uploadedBytes": plan.total_bytes,
            "totalBytes": plan.total_bytes,
        }),
        Some(&operation_id),
    );

    {
        let mut states = bridge_states()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let state = states.entry(ctx.bridge.instance_id()).or_default();
        state.staged_attachments.insert(
            operation_id.clone(),
            StagedAttachmentEntry {
                staged_path: staged_path.clone(),
                adopted: false,
            },
        );
    }

    ctx.bridge.push_service_event(
        "prompt-attachment-transfer",
        "onDynamicProgress",
        json!({
            "operationId": operation_id,
            "phase": "complete",
            "uploadedBytes": plan.total_bytes,
            "totalBytes": plan.total_bytes,
        }),
        Some(&operation_id),
    );

    Ok(json!({
        "operationId": operation_id,
        "ref": staged_path.to_string_lossy(),
        "bytes": plan.total_bytes,
        "staged": true,
        "mime": effective_mime,
        "checksum": plan.checksum,
    }))
}

fn decode_data_url(url: &str) -> Result<Vec<u8>, String> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| "not a data URL".to_owned())?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "malformed data URL".to_owned())?;
    if meta
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        BASE64_STANDARD
            .decode(payload.trim())
            .map_err(|e| format!("invalid base64 data URL: {e}"))
    } else {
        Ok(payload.as_bytes().to_vec())
    }
}

fn handle_save_file(ctx: &RpcContext<'_>) -> RpcResult {
    let payload = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing saveFile payload"))?;
    let suggested_raw = payload
        .get("suggestedName")
        .and_then(Value::as_str)
        .unwrap_or("export.txt");
    let suggested = sanitize_single_segment(suggested_raw, "export.txt");

    let bytes = if let Some(b64) = payload.get("dataBase64").and_then(Value::as_str) {
        BASE64_STANDARD
            .decode(b64.trim())
            .map_err(|e| RpcError::invalid_params(format!("invalid base64: {e}")))?
    } else if let Some(data_val) = payload.get("data").filter(|v| !v.is_null()) {
        decode_binary_value(data_val).map_err(RpcError::invalid_params)?
    } else if let Some(text) = payload.get("text").and_then(Value::as_str) {
        text.as_bytes().to_vec()
    } else if let Some(source_url) = payload.get("sourceUrl").and_then(Value::as_str) {
        let trimmed = source_url.trim();
        if trimmed.starts_with("data:") {
            decode_data_url(trimmed).map_err(RpcError::invalid_params)?
        } else if let Ok(parsed) = url::Url::parse(trimmed) {
            match parsed.scheme() {
                "file" => {
                    let src_path = parsed
                        .to_file_path()
                        .map_err(|_| RpcError::invalid_params("invalid file:// sourceUrl"))?;
                    fs::read(&src_path).map_err(|e| RpcError::internal(e.to_string()))?
                }
                "http" | "https" => {
                    let resp = ReqwestTransport
                        .execute(&HttpRequest::get(trimmed).timeout(30))
                        .map_err(RpcError::internal)?;
                    if !(200..300).contains(&resp.status) {
                        return Ok(json!({
                            "success": false,
                            "error": format!("failed to fetch sourceUrl (HTTP {})", resp.status),
                        }));
                    }
                    resp.body
                }
                other => {
                    return Err(RpcError::invalid_params(format!(
                        "unsupported sourceUrl scheme: {other}"
                    )));
                }
            }
        } else {
            return Err(RpcError::invalid_params("invalid sourceUrl"));
        }
    } else {
        Vec::new()
    };

    let target = payload
        .get("targetPath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("NIBI_TEST_SAVE_FILE_PATH")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| rfd::FileDialog::new().set_file_name(&suggested).save_file());

    let Some(target) = target else {
        return Ok(json!({ "success": false, "canceled": true }));
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| RpcError::internal(e.to_string()))?;
    }
    fs::write(&target, bytes).map_err(|e| RpcError::internal(e.to_string()))?;
    Ok(json!({
        "success": true,
        "path": target.to_string_lossy(),
    }))
}

fn handle_create_temp_text_attachment(ctx: &RpcContext<'_>) -> RpcResult {
    let text = ctx
        .arg(0)
        .and_then(|v| v.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let raw_name = ctx.param_str("filename").unwrap_or("pasted-text.txt");
    let safe_name = sanitize_single_segment(raw_name, "pasted-text.txt");
    let base_dir = ShellPaths::resolve()
        .map(|p| p.config_dir().join("tmp-attachments"))
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-tmp-attachments"));
    fs::create_dir_all(&base_dir).map_err(|e| RpcError::internal(e.to_string()))?;
    let file_path = base_dir.join(format!("{}-{safe_name}", now_millis()));
    fs::write(&file_path, text.as_bytes()).map_err(|e| RpcError::internal(e.to_string()))?;
    Ok(json!({
        "filename": safe_name,
        "localPath": file_path.to_string_lossy(),
        "mimeType": "text/plain",
        "sizeBytes": text.len(),
    }))
}

fn handle_materialize_artifact_file(ctx: &RpcContext<'_>) -> RpcResult {
    let payload = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing materializeWorkflowArtifactFile input"))?;
    let run_id = sanitize_single_segment(
        payload
            .get("runId")
            .and_then(Value::as_str)
            .unwrap_or("run"),
        "run",
    );
    let artifact_id = sanitize_single_segment(
        payload
            .get("artifactId")
            .and_then(Value::as_str)
            .unwrap_or("artifact"),
        "artifact",
    );
    let version = payload.get("version").and_then(Value::as_u64).unwrap_or(1);
    let file_name = sanitize_single_segment(
        payload
            .get("fileName")
            .and_then(Value::as_str)
            .unwrap_or("artifact.bin"),
        "artifact.bin",
    );

    let bytes = if let Some(b64) = payload.get("bytesBase64").and_then(Value::as_str) {
        BASE64_STANDARD
            .decode(b64.trim())
            .map_err(|e| RpcError::invalid_params(format!("invalid bytesBase64: {e}")))?
    } else if let Some(raw_bytes) = payload.get("bytes").filter(|v| !v.is_null()) {
        decode_binary_value(raw_bytes).map_err(RpcError::invalid_params)?
    } else {
        Vec::new()
    };

    let base_dir = ShellPaths::resolve()
        .map(|p| {
            p.config_dir()
                .join("workflow-artifacts")
                .join(&run_id)
                .join(format!("{artifact_id}-v{version}"))
        })
        .unwrap_or_else(|| {
            std::env::temp_dir()
                .join("nibi-artifacts")
                .join(&run_id)
                .join(format!("{artifact_id}-v{version}"))
        });
    fs::create_dir_all(&base_dir).map_err(|e| RpcError::internal(e.to_string()))?;
    let dest = base_dir.join(&file_name);
    fs::write(&dest, bytes).map_err(|e| RpcError::internal(e.to_string()))?;
    Ok(json!({ "localPath": dest.to_string_lossy() }))
}

// ── Onboarding Record, Task Notifications & Session Activity ─────────────────

fn parse_onboarding_entry_input(value: &Value) -> (OnboardingEntryInput, String) {
    let entry_obj = value.get("entry").unwrap_or(value);
    let occupation = entry_obj
        .get("occupation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let interface_mode = entry_obj
        .get("interfaceMode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let memory_enabled = entry_obj.get("memoryEnabled").and_then(Value::as_bool);
    let proactive_suggestions_enabled = entry_obj
        .get("proactiveSuggestionsEnabled")
        .and_then(Value::as_bool);
    let completed_at = entry_obj
        .get("completedAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(now_iso);
    (
        OnboardingEntryInput {
            occupation,
            interface_mode,
            memory_enabled,
            proactive_suggestions_enabled,
        },
        completed_at,
    )
}

fn dispatch_onboarding_record_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    // 快照场景中必须零阻塞跳过引导，确保 26 张 WebView2 视觉快照稳定无弹窗。
    if ctx.bridge.snapshot_mode() {
        return match method {
            "shouldOnboard" => Ok(json!(false)),
            "claimAnonymousRecord" => Ok(Value::Null),
            "getLatestEntry" | "syncSettingsFromRecord" | "getRecords" => Ok(Value::Null),
            _ => Ok(Value::Null),
        };
    }

    let Some(paths) = ShellPaths::resolve() else {
        return match method {
            "shouldOnboard" => Ok(json!(false)),
            _ => Ok(Value::Null),
        };
    };
    let record_path = record_file_path(paths.config_dir());

    match method {
        "shouldOnboard" => {
            let device_mid = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("deviceMid"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| ensure_device_mid(paths.config_dir()));
            let env: Vec<(String, String)> = std::env::vars().collect();
            let result = should_onboard_at(
                &record_path,
                &device_mid,
                None,
                || has_existing_local_task(&paths, &env),
                &now_iso(),
            );
            match result {
                Ok(should) => Ok(json!(should)),
                Err(_) => Ok(json!(false)),
            }
        }
        "appendRecord" | "recordCompletion" | "saveRecord" => {
            let (device_mid, entry_val) = if let Some(mid) = ctx.arg_str(0) {
                let entry = ctx.arg(1).cloned().unwrap_or_else(|| json!({}));
                (mid.trim().to_owned(), entry)
            } else {
                let arg0 = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
                let mid = arg0
                    .get("deviceMid")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| ensure_device_mid(paths.config_dir()));
                (mid, arg0)
            };
            let device_mid = if device_mid.is_empty() {
                ensure_device_mid(paths.config_dir())
            } else {
                device_mid
            };
            let (input, completed_at) = parse_onboarding_entry_input(&entry_val);
            append_record_at(&record_path, &device_mid, None, &input, &completed_at)
                .map_err(RpcError::invalid_params)?;
            Ok(Value::Null)
        }
        "dismissOnboarding" => {
            let device_mid = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("deviceMid"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| ensure_device_mid(paths.config_dir()));
            dismiss_onboarding_at(&record_path, &device_mid, None, &now_iso())
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "claimAnonymousRecord" => {
            claim_anonymous_now(None).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getLatestEntry" => Ok(get_latest_entry_now(None)
            .map(|entry| entry_to_value(&entry))
            .unwrap_or(Value::Null)),
        "syncSettingsFromRecord" => {
            let Some(patch) = sync_settings_patch_now(None) else {
                return Ok(Value::Null);
            };
            let fields = [
                (
                    "onboardingOccupation",
                    Some(Value::String(patch.onboarding_occupation.clone())),
                ),
                (
                    "proactiveSuggestionsEnabled",
                    Some(json!(patch.proactive_suggestions_enabled)),
                ),
                ("memoryEnabled", Some(json!(patch.memory_enabled))),
            ];
            let _ = settings::update_fields(&fields);
            ctx.bridge
                .push_platform_event("settingsChanged", load_settings_json());
            Ok(json!({
                "onboardingOccupation": patch.onboarding_occupation,
                "proactiveSuggestionsEnabled": patch.proactive_suggestions_enabled,
                "memoryEnabled": patch.memory_enabled,
            }))
        }
        "updateRecordPreferences" => {
            let memory_enabled = ctx.param_bool("memoryEnabled");
            let proactive_enabled = ctx.param_bool("proactiveSuggestionsEnabled");
            update_preferences_now(None, memory_enabled, proactive_enabled)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getRecords" => {
            let Some(file) = read_records_at(&record_path) else {
                return Ok(Value::Null);
            };
            let bytes = serialize_record_file(&file).map_err(RpcError::internal)?;
            let value = serde_json::from_slice::<Value>(&bytes)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(value)
        }
        "clearRecords" => {
            clear_records_at(&record_path).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported onboarding-record method: {method}"
        ))),
    }
}

fn parse_task_notification_status(raw: &str) -> Option<TaskNotificationStatus> {
    match raw {
        "completed" => Some(TaskNotificationStatus::Completed),
        "failed" => Some(TaskNotificationStatus::Failed),
        "permission_request" => Some(TaskNotificationStatus::PermissionRequest),
        "elicitation_request" => Some(TaskNotificationStatus::ElicitationRequest),
        "feedback_update" => Some(TaskNotificationStatus::FeedbackUpdate),
        _ => None,
    }
}

fn is_headless_notifications_mode(ctx: &RpcContext<'_>) -> bool {
    if ctx.bridge.snapshot_mode() {
        return true;
    }
    let env_truthy = |name: &str| {
        std::env::var(name)
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    };
    env_truthy("CI") || env_truthy("NIBI_HEADLESS_NOTIFICATIONS")
}

fn handle_show_task_notification(ctx: &RpcContext<'_>) -> RpcResult {
    ensure_bridge_cleanup_hook(ctx);
    let payload = ctx
        .arg(0)
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing showTaskNotification payload"))?;
    let task_id = payload
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
    let status_raw = payload
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("completed");
    let Some(status) = parse_task_notification_status(status_raw) else {
        return Ok(Value::Null);
    };
    let request_id = payload
        .get("requestId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let title = payload
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("NIBI");
    let body = payload
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default();

    let suppressed = {
        let mut states = bridge_states()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let state = states.entry(ctx.bridge.instance_id()).or_default();
        let notice = TelemetryNotice::from_payload(
            "task/notification",
            &json!({ "kind": status.as_str(), "summary": title, "taskId": task_id }),
            now_millis(),
        );
        push_bounded(&mut state.recent_notices, notice);
        state
            .notification_deduper
            .should_suppress(task_id, status, request_id, Instant::now())
    };
    if suppressed {
        return Ok(Value::Null);
    }

    let current_settings = settings::load_settings();
    let prefs = NotificationPreferences {
        enabled: current_settings.task_notification_enabled,
        sound_enabled: current_settings.task_notification_sound_enabled,
    };
    let dispatch = resolve_dispatch(prefs, status, false);
    let headless = is_headless_notifications_mode(ctx);

    if let Some(sound) = dispatch.play_sound {
        ctx.bridge
            .push_platform_event("taskNotificationSound", json!(status.as_str()));
        if !headless {
            play_notification_sound(sound);
        }
    }

    if dispatch.show_system_notification && !headless {
        dispatch_nonblocking_os_notification(title, body);
    }

    Ok(Value::Null)
}

fn dispatch_nonblocking_os_notification(title: &str, body: &str) {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("notify-send")
            .arg("--app-name=NIBI")
            .arg(title)
            .arg(body)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = (title, body);
    }
}

fn handle_get_desktop_session_activity(ctx: &RpcContext<'_>) -> RpcResult {
    Ok(json!({
        "runningAgentSessionCount": ctx.bridge.running_agent_session_count(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_single_segment_blocks_traversal_and_separators() {
        assert_eq!(sanitize_single_segment("../../etc/passwd", "x"), "passwd");
        assert_eq!(
            sanitize_single_segment("..\\..\\secret.txt", "x"),
            "secret.txt"
        );
        assert_eq!(
            sanitize_single_segment("...", "fallback.bin"),
            "fallback.bin"
        );
        assert_eq!(
            sanitize_single_segment("a..b.txt", "fallback.bin"),
            "fallback.bin"
        );
        assert_eq!(
            sanitize_single_segment("report_v1.pdf", "x"),
            "report_v1.pdf"
        );
    }

    #[test]
    fn decode_binary_value_accepts_base64_array_and_numeric_object_map() {
        let from_b64 = decode_binary_value(&json!(BASE64_STANDARD.encode(b"hello"))).unwrap();
        assert_eq!(from_b64, b"hello");

        let from_arr = decode_binary_value(&json!([104, 105])).unwrap();
        assert_eq!(from_arr, b"hi");

        let from_map = decode_binary_value(&json!({ "1": 66, "0": 65, "2": 67 })).unwrap();
        assert_eq!(from_map, b"ABC");
    }

    #[test]
    fn strip_plaintext_api_keys_removes_keys_before_disk_write() {
        let sample = "sk-1234567890abcdefghijklmnopqrstuv";
        let mut doc = json!({
            "schemaVersion": 1,
            "config": {
                "providerConfigRules": {
                    "providerRules": [
                        {
                            "providerId": "personal:openai",
                            "config": {
                                "access": {
                                    "type": "api-key",
                                    "apiKey": sample,
                                }
                            }
                        }
                    ]
                }
            }
        });
        strip_plaintext_api_keys_from_doc(&mut doc);
        let serialized = serde_json::to_string(&doc).unwrap();
        assert!(!serialized.contains(sample));
        assert!(
            doc["config"]["providerConfigRules"]["providerRules"][0]["config"]["access"]
                .get("apiKey")
                .is_none()
        );
    }

    #[test]
    fn starter_provider_rules_load_from_embedded_builtin_templates() {
        let (order, rules) = synthesize_starter_provider_rules();
        assert!(!order.is_empty());
        assert_eq!(order.len(), rules.len());
        assert!(order.iter().any(|id| id == "anthropic" || id == "openai"));
    }
}
