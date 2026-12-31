//! Bots、自动化调度、纯 Rust 原生 CUA Broker、内置浏览器与本机图标/编辑器 RPC 分发模块。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::automation::service::WorkspaceScope;
use crate::automation::{
    AutomationCreateParams, AutomationRecord, AutomationService, AutomationUpdateParams,
    MaxRunsPatch, ScheduleUnit,
};
use crate::automation_scheduler::{AutomationScheduler, RunNowOutcome};
use crate::bots::{
    BOT_CHANNELS_MAX_FILE_BYTES, BotChannelConfig, BotChannelKind, BotCredentialResolver,
    BotDeliveryClient, FeishuRegion, build_bot_credential_ref, build_bot_signing_secret_ref,
    default_bot_credential_resolver, load_bot_channels, parse_bot_delivery_target,
    parse_channel_reply_request, parse_topic_resource_read_request, read_bounded_regular_file,
    save_bot_channels, verify_inbound_signature, write_atomic_private,
};
use crate::browser::{
    PermissionPromptAction, SitePermissionStore, SitePermissionValue,
    normalize_element_capture_clip,
};
use crate::browser_data::{
    BrowserDataClearMode, ChromeBrowserDataImportResult, ChromeCookieDetails, ChromeCookieTarget,
    ChromeDiscoveryEnv, ChromeLocalStorageStats, ChromeProfileDiscovery,
    clear_browser_permissions_if_needed, discover_chrome_local_storage_origins,
    discover_chrome_profile, finish_chrome_import, import_chrome_cookies,
};
use crate::browser_host::resolve_browser_navigation_url;
use crate::credentials::{delete_credential_at, load_credential, save_credential_at};
use crate::cua::native_broker::{
    NativeCuaBrokerConfig, NativeCuaBrokerServer, capture_live_screen_png_base64,
    send_native_broker_request,
};
use crate::cua::{
    CuaOnboardingStep, CuaPermissionKind, CuaPermissionOnboardingManager, CuaPermissionState,
    CuaPipFocusRouter, parse_broker_permission_status,
};
use crate::http::ReqwestTransport;
use crate::models::load_model_catalog;
use crate::paths::ShellPaths;
use crate::platform::{AppIconLocator, detect_installed_editors, resolve_application_icon};
use crate::rpc::{RpcContext, RpcError, RpcResult, extract_string_array_param, now_millis};
use crate::rpc_bridge::{RpcBridge, ShellCommand};
use crate::workspace::recent_workspaces;

const BOTS_CONFIG_FILE: &str = "bots.json";
const BOTS_CONFIG_VERSION: u32 = 3;
const BROWSER_TABS_FILE: &str = "tabs.json";
const BROWSER_TABS_MAX_BYTES: u64 = 4 * 1024 * 1024;
const CUA_BROKER_GRANT_OWNER: &str = "nibi-native-rust-broker";
const CUA_BROKER_DISPLAY_NAME: &str = "NIBI Native Rust Broker";
const CUA_BROKER_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PIP_LIFECYCLE_EVENTS: usize = 128;

// ── Per-Bridge Runtime State ────────────────────────────────────────────────

struct NativeBrokerHandle {
    server: NativeCuaBrokerServer,
    authority: String,
}

#[derive(Debug, Clone)]
struct BotBindCodeRecord {
    bot_id: Option<String>,
    allowed_workspaces: Vec<String>,
    expires_at: u64,
}

#[derive(Debug, Clone, Default)]
struct BotRuntimePreferences {
    ask_user_question_auto_resolution_enabled: bool,
    model_io_full_retention_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedBrowserTabShell {
    tab_id: String,
    workspace_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_session_id: Option<String>,
    session_id: String,
    browser_id: String,
    browser_generation: u64,
    origin: String,
    restore_url: Option<String>,
    title: Option<String>,
    favicon_url: Option<String>,
    opened_at: u64,
    last_selected_at: Option<u64>,
}

#[derive(Debug, Clone)]
struct AttachedBrowserGuest {
    web_contents_id: u64,
    residency_generation: Option<u64>,
}

#[derive(Debug, Clone)]
struct PendingPermissionPrompt {
    origin: String,
    permission: String,
}

struct BotsCuaBrowserState {
    automation_scheduler: Mutex<Option<Arc<AutomationScheduler>>>,
    fallback_automation_service: Mutex<Option<Arc<AutomationService>>>,
    bot_states: Mutex<BTreeMap<String, Value>>,
    bot_bind_codes: Mutex<BTreeMap<String, BotBindCodeRecord>>,
    bot_runtime_errors: Mutex<BTreeMap<String, String>>,
    bot_runtime_prefs: Mutex<BotRuntimePreferences>,
    group_enabled: Mutex<BTreeMap<String, bool>>,
    fallback_cua_broker: Mutex<Option<NativeBrokerHandle>>,
    cua_onboarding: Mutex<CuaPermissionOnboardingManager>,
    cua_pip_router: Mutex<CuaPipFocusRouter>,
    cua_pip_lifecycle: Mutex<Vec<Value>>,
    browser_tabs: Mutex<BTreeMap<String, PersistedBrowserTabShell>>,
    browser_guests: Mutex<BTreeMap<String, AttachedBrowserGuest>>,
    browser_viewports: Mutex<BTreeMap<String, Value>>,
    browser_pending_prompts: Mutex<BTreeMap<String, PendingPermissionPrompt>>,
    browser_tabs_loaded: AtomicBool,
    next_guest_generation: AtomicU64,
    next_probe_id: AtomicU64,
}

impl BotsCuaBrowserState {
    fn new() -> Self {
        Self {
            automation_scheduler: Mutex::new(None),
            fallback_automation_service: Mutex::new(None),
            bot_states: Mutex::new(BTreeMap::new()),
            bot_bind_codes: Mutex::new(BTreeMap::new()),
            bot_runtime_errors: Mutex::new(BTreeMap::new()),
            bot_runtime_prefs: Mutex::new(BotRuntimePreferences::default()),
            group_enabled: Mutex::new(BTreeMap::new()),
            fallback_cua_broker: Mutex::new(None),
            cua_onboarding: Mutex::new(CuaPermissionOnboardingManager::new()),
            cua_pip_router: Mutex::new(CuaPipFocusRouter::new()),
            cua_pip_lifecycle: Mutex::new(Vec::new()),
            browser_tabs: Mutex::new(BTreeMap::new()),
            browser_guests: Mutex::new(BTreeMap::new()),
            browser_viewports: Mutex::new(BTreeMap::new()),
            browser_pending_prompts: Mutex::new(BTreeMap::new()),
            browser_tabs_loaded: AtomicBool::new(false),
            next_guest_generation: AtomicU64::new(1),
            next_probe_id: AtomicU64::new(1),
        }
    }

    fn shutdown(&self) {
        let scheduler = self
            .automation_scheduler
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(scheduler) = scheduler {
            scheduler.dispose();
        }
        let broker = self
            .fallback_cua_broker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut handle) = broker {
            handle.server.shutdown();
        }
        self.browser_guests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.browser_pending_prompts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

fn bridge_states() -> &'static Mutex<BTreeMap<u64, Arc<BotsCuaBrowserState>>> {
    static STATES: OnceLock<Mutex<BTreeMap<u64, Arc<BotsCuaBrowserState>>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn bridge_state(bridge: &RpcBridge) -> Arc<BotsCuaBrowserState> {
    let id = bridge.instance_id();
    let mut created = false;
    let state = {
        let mut guard = bridge_states()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(guard.entry(id).or_insert_with(|| {
            created = true;
            Arc::new(BotsCuaBrowserState::new())
        }))
    };
    if created {
        bridge.register_shutdown_hook(move || {
            let removed = bridge_states()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            if let Some(state) = removed {
                state.shutdown();
            }
        });
    }
    state
}

// ── Public RPC Dispatch Hooks ───────────────────────────────────────────────

pub(crate) fn try_dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "getCuaOsSupport" => Some(Ok(cua_os_support_json())),
        "openCuaPermissionOnboarding" => Some(handle_open_cua_permission_onboarding(ctx)),
        "cancelCuaPermissionOnboarding" => Some(handle_cancel_cua_permission_onboarding(ctx)),
        "prepareCuaHelperPermissionDrag" => Some(handle_prepare_cua_helper_permission_drag()),
        "startCuaHelperPermissionDrag" => {
            ctx.bridge.send_shell_command(ShellCommand::OpenChildWindow(
                "cua-permission-panel".to_owned(),
            ));
            Some(Ok(Value::Null))
        }
        "notifyCuaHelperPermissionDragEnded" => Some(Ok(Value::Null)),
        "resolveBrowserLocalPreviewUrl" => {
            let input = ctx.arg_str(0).unwrap_or_default();
            let res = match ctx.bridge.preview_key().resolve_navigation(input) {
                Ok(url) => Ok(json!({ "success": true, "url": url })),
                Err(error) => Ok(json!({ "success": false, "error": error })),
            };
            Some(res)
        }
        "getEmbeddedBrowserSitePermissions" => {
            let store = load_site_permission_store();
            Some(Ok(site_permissions_to_json(&store)))
        }
        "setEmbeddedBrowserSitePermission" => {
            let mut store = load_site_permission_store();
            if let Some(obj) = ctx.arg(0).and_then(Value::as_object) {
                let origin = obj
                    .get("origin")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let perm = obj
                    .get("permission")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let state = obj.get("state").and_then(Value::as_str).unwrap_or("ask");
                match state {
                    "allow" => {
                        let _ = store.write(origin, perm, SitePermissionValue::Allow);
                    }
                    "deny" => {
                        let _ = store.write(origin, perm, SitePermissionValue::Deny);
                    }
                    _ => {
                        let _ = store.remove(origin, perm);
                    }
                }
            }
            Some(Ok(site_permissions_to_json(&store)))
        }
        "clearEmbeddedBrowserSitePermissions" => {
            let mut store = load_site_permission_store();
            let _ = store.clear();
            Some(Ok(site_permissions_to_json(&store)))
        }
        "resetEmbeddedBrowserSitePermission" => {
            let mut store = load_site_permission_store();
            if let Some(origin) = ctx.param_str("origin") {
                let _ = store.remove_origin(origin);
            }
            Some(Ok(site_permissions_to_json(&store)))
        }
        "resolveEmbeddedBrowserPermissionPrompt" => {
            Some(handle_resolve_embedded_browser_permission_prompt(ctx))
        }
        "browserHostSyncSurface" => Some(handle_browser_host_sync_surface(ctx)),
        "browserHostNavigate" | "browserHostLoadUrl" | "browserHostLoadURL" => {
            Some(handle_browser_host_navigate(ctx))
        }
        "browserHostReload" => Some(handle_browser_host_tab_action(ctx, |tab_id| {
            ShellCommand::BrowserReload { tab_id }
        })),
        "browserHostGoBack" => Some(handle_browser_host_tab_action(ctx, |tab_id| {
            ShellCommand::BrowserGoBack { tab_id }
        })),
        "browserHostGoForward" => Some(handle_browser_host_tab_action(ctx, |tab_id| {
            ShellCommand::BrowserGoForward { tab_id }
        })),
        "browserHostStop" => Some(handle_browser_host_tab_action(ctx, |tab_id| {
            ShellCommand::BrowserStop { tab_id }
        })),
        "browserHostCloseTab" | "browserHostDisposeSurface" => {
            Some(handle_browser_host_tab_action(ctx, |tab_id| {
                ShellCommand::BrowserCloseTab { tab_id }
            }))
        }
        "browserHostSetZoom" | "browserHostSetZoomFactor" => {
            Some(handle_browser_host_set_zoom(ctx))
        }
        "browserViewAttachGuest" => Some(handle_browser_view_attach_guest(ctx)),
        "browserViewDetachGuest" => Some(handle_browser_view_detach_guest(ctx)),
        "browserViewCloseTab" => Some(handle_browser_view_close_tab(ctx)),
        "browserViewReportResidency" => Some(handle_browser_view_report_residency(ctx)),
        "browserViewSuspendReady" => Some(handle_browser_view_suspend_ready(ctx)),
        "browserViewEnsureResident" => Some(handle_browser_view_ensure_resident(ctx)),
        "browserViewRestoreTabs" => Some(handle_browser_view_restore_tabs(ctx)),
        "browserViewUpdateViewport" => Some(handle_browser_view_update_viewport(ctx)),
        "browserViewScreenshotSurfaceReady" => Some(Ok(Value::Null)),
        "browserViewExportPage" => Some(handle_browser_view_export_page(ctx)),
        "captureBrowserGuestPage" => Some(handle_capture_browser_guest_page(ctx)),
        "importChromeBrowserData" => Some(handle_import_chrome_browser_data(ctx)),
        "clearEmbeddedBrowserData" => Some(handle_clear_embedded_browser_data(ctx)),
        "captureWindowScreenshot" => Some(handle_capture_window_screenshot()),
        "getApplicationIcon" => Some(handle_get_application_icon(ctx)),
        "getInstalledEditors" => Some(handle_get_installed_editors(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_desktop_command(
    _ctx: &RpcContext<'_>,
    command: &str,
) -> Option<RpcResult> {
    match command {
        "getCuaOsSupport" => Some(Ok(cua_os_support_json())),
        _ => None,
    }
}

pub(crate) fn try_dispatch_service(
    ctx: &RpcContext<'_>,
    service: &str,
    method: &str,
) -> Option<RpcResult> {
    match service {
        "bots" => Some(dispatch_bots_service(ctx, method)),
        "automations" => try_dispatch_agent_method(ctx, method),
        "cua-permission" => Some(dispatch_cua_permission_service(ctx, method)),
        "cua-pip-session" => Some(dispatch_cua_pip_session_service(ctx, method)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_agent_method(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "listAutomations"
        | "listAllAutomations"
        | "createAutomation"
        | "updateAutomation"
        | "deleteAutomation"
        | "setAutomationEnabled"
        | "restartAutomation"
        | "runAutomationNow"
        | "triggerAutomation"
        | "listAutomationRuns"
        | "deleteAutomationRun" => Some(dispatch_automation_method(ctx, method)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_controller_method(
    _ctx: &RpcContext<'_>,
    _method: &str,
) -> Option<RpcResult> {
    None
}

// ── 1A. Bots Service & Encrypted Credentials ────────────────────────────────

fn config_dir_or_fallback() -> PathBuf {
    ShellPaths::resolve()
        .map(|paths| paths.config_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-desktop-gpui"))
}

fn bots_config_path(config_dir: &Path) -> PathBuf {
    config_dir.join(BOTS_CONFIG_FILE)
}

fn credentials_path_or_fallback() -> PathBuf {
    ShellPaths::resolve()
        .map(|paths| paths.credentials_file())
        .unwrap_or_else(|| config_dir_or_fallback().join("credentials.json"))
}

fn generate_random_hex(byte_len: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; byte_len];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "CSPRNG token generation failed".to_owned())?;
    let mut out = String::with_capacity(byte_len * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

fn default_allowed_commands_json() -> Value {
    json!({
        "status": true,
        "new": true,
        "workspace": true,
        "model": true,
        "mode": true,
        "thoughtLevel": true,
        "sandboxMode": true,
        "approvalPolicy": true,
        "reply": true,
    })
}

fn normalize_bot_config(raw: &Value) -> Result<Value, RpcError> {
    let Some(obj) = raw.as_object() else {
        return Err(RpcError::invalid_params("bot config must be an object"));
    };
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let suffix = generate_random_hex(6).unwrap_or_else(|_| now_millis().to_string());
            format!("bot-{suffix}")
        });
    let provider = obj
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("webhook")
        .to_ascii_lowercase();
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(false);

    let mut out = Map::new();
    out.insert("id".to_owned(), Value::String(id));
    out.insert("name".to_owned(), Value::String(name));
    out.insert("provider".to_owned(), Value::String(provider));
    out.insert("enabled".to_owned(), Value::Bool(enabled));

    for key in [
        "credentialRef",
        "webhookSecretRef",
        "webhookUrl",
        "webhookAuthHeaderName",
        "feishuAppId",
        "providerUserId",
        "displayName",
    ] {
        if let Some(text) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.insert(key.to_owned(), Value::String(text.to_owned()));
        }
    }

    let allowed_workspaces = obj
        .get("allowedWorkspaces")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_owned()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    out.insert(
        "allowedWorkspaces".to_owned(),
        Value::Array(allowed_workspaces),
    );

    let mut allowed_commands = default_allowed_commands_json();
    if let (Some(dst), Some(src)) = (
        allowed_commands.as_object_mut(),
        obj.get("allowedCommands").and_then(Value::as_object),
    ) {
        for (k, v) in src {
            if let Some(flag) = v.as_bool() {
                dst.insert(k.clone(), Value::Bool(flag));
            }
        }
    }
    out.insert("allowedCommands".to_owned(), allowed_commands);

    let current_options = obj
        .get("currentOptions")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    out.insert("currentOptions".to_owned(), current_options);

    let reply_mode = obj
        .get("replyMode")
        .and_then(Value::as_str)
        .filter(|mode| {
            matches!(
                *mode,
                "assistant_changes"
                    | "assistant_toolcalls_changes"
                    | "summary_changes"
                    | "streaming_card"
            )
        })
        .unwrap_or("assistant_changes");
    out.insert("replyMode".to_owned(), Value::String(reply_mode.to_owned()));

    Ok(Value::Object(out))
}

fn bot_channel_to_bot_config_json(channel: &BotChannelConfig) -> Value {
    let provider = match channel.kind {
        BotChannelKind::FeishuLark => channel.region.key(),
        BotChannelKind::Telegram => "telegram",
        BotChannelKind::WeCom => "wecom",
        BotChannelKind::Webhook => "webhook",
    };
    let mut out = Map::new();
    out.insert("id".to_owned(), Value::String(channel.id.clone()));
    out.insert("name".to_owned(), Value::String(channel.name.clone()));
    out.insert("provider".to_owned(), Value::String(provider.to_owned()));
    out.insert("enabled".to_owned(), Value::Bool(channel.enabled));
    if let Some(cred_ref) = &channel.credential_ref {
        out.insert("credentialRef".to_owned(), Value::String(cred_ref.clone()));
    }
    if let Some(secret_ref) = &channel.signing_secret_ref {
        out.insert(
            "webhookSecretRef".to_owned(),
            Value::String(secret_ref.clone()),
        );
    }
    if let Some(url) = &channel.webhook_url {
        out.insert("webhookUrl".to_owned(), Value::String(url.clone()));
    }
    if let Some(header) = &channel.auth_header_name {
        out.insert(
            "webhookAuthHeaderName".to_owned(),
            Value::String(header.clone()),
        );
    }
    if let Some(app_id) = &channel.app_id {
        out.insert("feishuAppId".to_owned(), Value::String(app_id.clone()));
    }
    if let Some(chat_id) = &channel.default_chat_id {
        out.insert("providerUserId".to_owned(), Value::String(chat_id.clone()));
    }
    out.insert("allowedWorkspaces".to_owned(), Value::Array(Vec::new()));
    out.insert(
        "allowedCommands".to_owned(),
        default_allowed_commands_json(),
    );
    out.insert("currentOptions".to_owned(), json!({}));
    out.insert(
        "replyMode".to_owned(),
        Value::String("assistant_changes".to_owned()),
    );
    Value::Object(out)
}

fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw.trim()) else {
        return false;
    };
    parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

fn bot_config_json_to_channel(bot: &Value, force_enabled: bool) -> Option<BotChannelConfig> {
    let obj = bot.as_object()?;
    let id = obj.get("id").and_then(Value::as_str)?.trim().to_owned();
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let provider = obj
        .get("provider")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    let (kind, region) = match provider.as_str() {
        "feishu" => (BotChannelKind::FeishuLark, FeishuRegion::Feishu),
        "lark" => (BotChannelKind::FeishuLark, FeishuRegion::Lark),
        "feishu_lark" => (BotChannelKind::FeishuLark, FeishuRegion::Feishu),
        "telegram" => (BotChannelKind::Telegram, FeishuRegion::Feishu),
        "wecom" => (BotChannelKind::WeCom, FeishuRegion::Feishu),
        "webhook" => (BotChannelKind::Webhook, FeishuRegion::Feishu),
        _ => return None,
    };
    let webhook_url = obj
        .get("webhookUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let allow_loopback_http = webhook_url.as_deref().is_some_and(is_loopback_http_url);
    Some(BotChannelConfig {
        id,
        name,
        kind,
        enabled: force_enabled || obj.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        region,
        app_id: obj
            .get("feishuAppId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        default_chat_id: obj
            .get("providerUserId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        webhook_url,
        auth_header_name: obj
            .get("webhookAuthHeaderName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        credential_ref: obj
            .get("credentialRef")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        signing_secret_ref: obj
            .get("webhookSecretRef")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        secret_hint: None,
        allow_group_threads: true,
        allow_loopback_http,
        updated_at_ms: now_millis() as i64,
    })
}

fn load_bots_config_file_at(config_dir: &Path) -> Result<Vec<Value>, String> {
    let path = bots_config_path(config_dir);
    if let Some(bytes) = read_bounded_regular_file(&path, BOT_CHANNELS_MAX_FILE_BYTES, "bots.json")
        .map_err(|err| err.message)?
    {
        let parsed: Value = serde_json::from_slice(&bytes)
            .map_err(|err| format!("failed to parse bots.json: {err}"))?;
        let raw_bots = parsed
            .get("bots")
            .and_then(Value::as_array)
            .ok_or_else(|| "bots.json missing bots array".to_owned())?;
        let mut out = Vec::with_capacity(raw_bots.len());
        for item in raw_bots {
            if let Ok(norm) = normalize_bot_config(item) {
                out.push(norm);
            }
        }
        return Ok(out);
    }
    let channels = load_bot_channels(config_dir).map_err(|err| err.message)?;
    Ok(channels
        .iter()
        .map(bot_channel_to_bot_config_json)
        .collect())
}

fn save_bots_config_file_at(config_dir: &Path, bots: &[Value]) -> Result<(), String> {
    let payload = json!({
        "version": BOTS_CONFIG_VERSION,
        "bots": bots,
    });
    let body = serde_json::to_string_pretty(&payload)
        .map_err(|err| format!("failed to serialize bots.json: {err}"))?;
    write_atomic_private(
        &bots_config_path(config_dir),
        format!("{body}\n").as_bytes(),
        "bots",
    )
    .map_err(|err| err.message)?;

    let mut channels = Vec::new();
    for bot in bots {
        if let Some(channel) = bot_config_json_to_channel(bot, false)
            && channel.validate().is_ok()
        {
            channels.push(channel);
        }
    }
    let _ = save_bot_channels(config_dir, &channels);
    Ok(())
}

fn file_sha256_prefix(path: &Path) -> String {
    let bytes = fs::read(path).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn resolve_ref_secret(cred_ref: Option<&str>, resolver: &BotCredentialResolver) -> Option<String> {
    let key = cred_ref?.trim();
    if key.is_empty() {
        return None;
    }
    load_credential(key)
        .ok()
        .flatten()
        .or_else(|| resolver(key))
}

fn resolve_bot_secret_for_channel(channel: &BotChannelConfig) -> Option<String> {
    let resolver = default_bot_credential_resolver();
    match channel.kind {
        BotChannelKind::FeishuLark => {
            if channel.webhook_url.is_some() {
                resolve_ref_secret(channel.signing_secret_ref.as_deref(), &resolver)
            } else {
                resolve_ref_secret(channel.credential_ref.as_deref(), &resolver)
            }
        }
        BotChannelKind::Telegram => {
            resolve_ref_secret(channel.credential_ref.as_deref(), &resolver)
        }
        BotChannelKind::Webhook => {
            resolve_ref_secret(channel.signing_secret_ref.as_deref(), &resolver)
                .or_else(|| resolve_ref_secret(channel.credential_ref.as_deref(), &resolver))
        }
        BotChannelKind::WeCom => None,
    }
}

fn dispatch_bots_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let config_dir = config_dir_or_fallback();
    let creds_path = credentials_path_or_fallback();

    match method {
        "getStatus" => {
            let bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            let contexts_count = state
                .bot_states
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len();
            let runtime_errors = state
                .bot_runtime_errors
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let prefs = state
                .bot_runtime_prefs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let enabled_count = bots
                .iter()
                .filter(|bot| bot.get("enabled").and_then(Value::as_bool) == Some(true))
                .count();
            let updated_at = now_millis();
            let bot_runtime: Vec<Value> = bots
                .iter()
                .filter_map(|bot| {
                    let bot_id = bot.get("id").and_then(Value::as_str)?;
                    let provider = bot
                        .get("provider")
                        .and_then(Value::as_str)
                        .unwrap_or("webhook");
                    let enabled = bot.get("enabled").and_then(Value::as_bool).unwrap_or(false);
                    let err = runtime_errors.get(bot_id);
                    let status = if !enabled {
                        "disabled"
                    } else if err.is_some() {
                        "error"
                    } else {
                        "idle"
                    };
                    let mut entry = json!({
                        "botId": bot_id,
                        "provider": provider,
                        "status": status,
                        "lastUpdateAt": updated_at,
                    });
                    if let Some(msg) = err {
                        entry["deliveryError"] = Value::String(msg.clone());
                        entry["message"] = Value::String(msg.clone());
                    }
                    Some(entry)
                })
                .collect();
            Ok(json!({
                "botsCount": bots.len(),
                "enabledBotsCount": enabled_count,
                "contextsCount": contexts_count,
                "botRuntime": bot_runtime,
                "askUserQuestionAutoResolutionEnabled":
                    prefs.ask_user_question_auto_resolution_enabled,
                "modelIoFullRetentionEnabled": prefs.model_io_full_retention_enabled,
            }))
        }
        "getConfig" => {
            let bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            Ok(json!({
                "version": BOTS_CONFIG_VERSION,
                "bots": bots,
            }))
        }
        "saveConfig" => {
            let raw_bots = ctx
                .arg(0)
                .and_then(|v| v.get("bots"))
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::invalid_params("missing bots array"))?;
            let mut normalized = Vec::with_capacity(raw_bots.len());
            for item in raw_bots {
                normalized.push(normalize_bot_config(item)?);
            }
            save_bots_config_file_at(&config_dir, &normalized).map_err(RpcError::internal)?;
            Ok(json!({
                "version": BOTS_CONFIG_VERSION,
                "bots": normalized,
            }))
        }
        "getStorageIssues" => {
            let mut issues = Vec::new();
            let bots_file = bots_config_path(&config_dir);
            if bots_file.exists() && load_bots_config_file_at(&config_dir).is_err() {
                issues.push(json!({
                    "kind": "config",
                    "filename": BOTS_CONFIG_FILE,
                    "fingerprint": file_sha256_prefix(&bots_file),
                }));
            }
            let channels_file = crate::bots::bot_channels_path(&config_dir);
            if channels_file.exists() && load_bot_channels(&config_dir).is_err() {
                issues.push(json!({
                    "kind": "config",
                    "filename": crate::bots::BOT_CHANNELS_FILE,
                    "fingerprint": file_sha256_prefix(&channels_file),
                }));
            }
            Ok(Value::Array(issues))
        }
        "recoverStorage" => {
            if let Some(items) = ctx.arg(0).and_then(Value::as_array) {
                let ts = now_millis();
                for item in items {
                    let Some(filename) = item.get("filename").and_then(Value::as_str) else {
                        continue;
                    };
                    if filename != BOTS_CONFIG_FILE && filename != crate::bots::BOT_CHANNELS_FILE {
                        continue;
                    }
                    let target = config_dir.join(filename);
                    if target.exists() {
                        let backup = config_dir.join(format!("{filename}.corrupt-{ts}.bak"));
                        let _ = fs::rename(&target, &backup);
                    }
                }
            }
            Ok(Value::Null)
        }
        "listBots" | "list" => {
            let bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            Ok(Value::Array(bots))
        }
        "saveBot" => {
            let payload = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing bot payload"))?;
            let raw_bot = payload.get("bot").unwrap_or(payload);
            let mut bot = normalize_bot_config(raw_bot)?;
            let bot_id = bot
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();

            if let Some(secret) = payload
                .get("credentialValue")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let cred_ref = bot
                    .get("credentialRef")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| build_bot_credential_ref(&bot_id));
                save_credential_at(&creds_path, &cred_ref, secret).map_err(RpcError::internal)?;
                if let Some(obj) = bot.as_object_mut() {
                    obj.insert("credentialRef".to_owned(), Value::String(cred_ref));
                }
            }

            if let Some(secret) = payload
                .get("webhookSecretValue")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let secret_ref = bot
                    .get("webhookSecretRef")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| build_bot_signing_secret_ref(&bot_id));
                save_credential_at(&creds_path, &secret_ref, secret).map_err(RpcError::internal)?;
                if let Some(obj) = bot.as_object_mut() {
                    obj.insert("webhookSecretRef".to_owned(), Value::String(secret_ref));
                }
            }

            let mut bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            if let Some(existing) = bots
                .iter_mut()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(bot_id.as_str()))
            {
                *existing = bot.clone();
            } else {
                bots.push(bot.clone());
            }
            save_bots_config_file_at(&config_dir, &bots).map_err(RpcError::internal)?;
            state
                .bot_runtime_errors
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&bot_id);
            Ok(bot)
        }
        "removeBotSecret" => {
            let bot_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("botId"))
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing botId"))?;
            let mut bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            let Some(bot) = bots
                .iter_mut()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(bot_id))
            else {
                return Err(RpcError::invalid_params(format!("bot not found: {bot_id}")));
            };
            let mut keys_to_remove = vec![
                build_bot_credential_ref(bot_id),
                build_bot_signing_secret_ref(bot_id),
            ];
            if let Some(obj) = bot.as_object_mut() {
                if let Some(cred_ref) = obj
                    .remove("credentialRef")
                    .and_then(|v| v.as_str().map(str::to_owned))
                {
                    keys_to_remove.push(cred_ref);
                }
                if let Some(secret_ref) = obj
                    .remove("webhookSecretRef")
                    .and_then(|v| v.as_str().map(str::to_owned))
                {
                    keys_to_remove.push(secret_ref);
                }
            }
            for key in keys_to_remove {
                let _ = delete_credential_at(&creds_path, &key);
            }
            let updated = bot.clone();
            save_bots_config_file_at(&config_dir, &bots).map_err(RpcError::internal)?;
            Ok(updated)
        }
        "deleteBot" => {
            let bot_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("botId"))
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing botId"))?;
            let mut bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            if let Some(existing) = bots
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(bot_id))
            {
                for field in ["credentialRef", "webhookSecretRef"] {
                    if let Some(cred_key) = existing.get(field).and_then(Value::as_str) {
                        let _ = delete_credential_at(&creds_path, cred_key);
                    }
                }
            }
            let _ = delete_credential_at(&creds_path, &build_bot_credential_ref(bot_id));
            let _ = delete_credential_at(&creds_path, &build_bot_signing_secret_ref(bot_id));
            bots.retain(|entry| entry.get("id").and_then(Value::as_str) != Some(bot_id));
            save_bots_config_file_at(&config_dir, &bots).map_err(RpcError::internal)?;
            state
                .bot_runtime_errors
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(bot_id);
            state
                .bot_states
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|_, value| value.get("botId").and_then(Value::as_str) != Some(bot_id));
            Ok(Value::Null)
        }
        "testBot" => {
            let bot_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("botId"))
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing botId"))?;
            let bots = load_bots_config_file_at(&config_dir).unwrap_or_default();
            let Some(bot) = bots
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(bot_id))
            else {
                return Ok(json!({
                    "ok": false,
                    "message": format!("Bot not found: {bot_id}"),
                }));
            };
            let name = bot.get("name").and_then(Value::as_str).unwrap_or(bot_id);
            let provider = bot
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("webhook");
            let Some(channel) = bot_config_json_to_channel(bot, true) else {
                return Ok(json!({
                    "ok": false,
                    "message": format!("Provider '{provider}' does not support direct test cards"),
                    "name": name,
                    "provider": provider,
                }));
            };
            let secret = resolve_bot_secret_for_channel(&channel);
            let client = BotDeliveryClient::new(&ReqwestTransport);
            match client.send_test_message(&channel, secret.as_deref(), now_millis() as i64) {
                Ok(outcome) => {
                    state
                        .bot_runtime_errors
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(bot_id);
                    Ok(json!({
                        "ok": true,
                        "message": format!("Test card delivered (HTTP {})", outcome.status),
                        "name": name,
                        "provider": provider,
                    }))
                }
                Err(error) => {
                    state
                        .bot_runtime_errors
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(bot_id.to_owned(), error.message.clone());
                    Ok(json!({
                        "ok": false,
                        "message": error.message,
                        "name": name,
                        "provider": provider,
                    }))
                }
            }
        }
        "createBindCode" => {
            let bot_id = ctx.param_str("botId").map(str::to_owned);
            let allowed_workspaces = extract_string_array_param(ctx, "allowedWorkspaces");
            let ttl_ms = ctx
                .param_u64("ttlMs")
                .unwrap_or(600_000)
                .clamp(30_000, 86_400_000);
            let code = generate_random_hex(4)
                .unwrap_or_else(|_| format!("{:08x}", now_millis()))
                .to_ascii_uppercase();
            let now = now_millis();
            let expires_at = now.saturating_add(ttl_ms);
            let mut guard = state
                .bot_bind_codes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.retain(|_, record| record.expires_at > now);
            guard.insert(
                code.clone(),
                BotBindCodeRecord {
                    bot_id,
                    allowed_workspaces,
                    expires_at,
                },
            );
            Ok(json!({
                "code": code,
                "expiresAt": expires_at,
            }))
        }
        "getBotStates" => {
            let states: Vec<Value> = state
                .bot_states
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .cloned()
                .collect();
            Ok(Value::Array(states))
        }
        "resetBotState" => {
            if let Some(key) = ctx.arg_str(0).or_else(|| ctx.param_str("contextKey")) {
                state
                    .bot_states
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(key);
            }
            Ok(Value::Null)
        }
        "listWorkspaceRefs" => {
            let mut seen = BTreeSet::new();
            let mut refs = Vec::new();
            if let Some(current) = ctx
                .arg(0)
                .and_then(|v| v.get("currentWorkspace"))
                .filter(|v| v.is_object())
                && let Some(ws_path) = current.get("workspacePath").and_then(Value::as_str)
                && seen.insert(ws_path.to_owned())
            {
                refs.push(current.clone());
            }
            let raw_settings = crate::settings::raw_json();
            let workspaces =
                recent_workspaces(&ctx.bridge.current_workspace(), raw_settings.as_ref());
            for ws in workspaces {
                let ws_str = ws.to_string_lossy().into_owned();
                if !seen.insert(ws_str.clone()) {
                    continue;
                }
                let label = ws
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ws_str)
                    .to_owned();
                refs.push(json!({
                    "id": ws_str,
                    "label": label,
                    "workspacePath": ws_str,
                    "hostId": "local",
                }));
            }
            Ok(Value::Array(refs))
        }
        "getUserConfigOptions" => {
            let catalog = load_model_catalog();
            let options: Vec<Value> = catalog
                .into_iter()
                .map(|item| {
                    json!({
                        "provider": item.provider,
                        "providerName": item.provider_name,
                        "model": item.model,
                        "thoughtLevels": item.thought_levels,
                    })
                })
                .collect();
            Ok(Value::Array(options))
        }
        "syncAppRuntimePreferences" => {
            let ask_auto = ctx
                .param_bool("askUserQuestionAutoResolutionEnabled")
                .unwrap_or(false);
            let full_retention = ctx
                .param_bool("modelIoFullRetentionEnabled")
                .unwrap_or(false);
            {
                let mut prefs = state
                    .bot_runtime_prefs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                prefs.ask_user_question_auto_resolution_enabled = ask_auto;
                prefs.model_io_full_retention_enabled = full_retention;
            }
            let _ = crate::settings::update_field("askAutoResolution", Some(json!(ask_auto)));
            Ok(Value::Null)
        }
        "watchAutomationRun" => {
            let payload = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing watchAutomationRun payload"))?;
            let task_id = payload
                .get("taskId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            if let Some(raw_target) = payload.get("target") {
                let target = parse_bot_delivery_target(raw_target)
                    .map_err(|err| RpcError::invalid_params(err.message))?;
                let bot_bridge = {
                    let host = ctx
                        .bridge
                        .host()
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    Arc::clone(host.bot_bridge())
                };
                bot_bridge
                    .register_reply_target(task_id, None, target.clone())
                    .map_err(|err| RpcError::internal(err.message))?;
                let ws_path = payload
                    .get("workspacePath")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let ws_identity = payload
                    .get("workspaceIdentity")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let context_key = format!("{}:{}", target.bot_id, target.provider_user_id);
                let mut ctx_state = json!({
                    "botId": target.bot_id,
                    "workspacePath": ws_path,
                    "mode": "task",
                    "activeTaskId": task_id,
                    "privateRecipientId": target.provider_user_id,
                    "updatedAt": now_millis(),
                });
                if let Some(identity) = ws_identity {
                    ctx_state["workspaceIdentity"] = Value::String(identity);
                }
                state
                    .bot_states
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(context_key, ctx_state);
            }
            Ok(Value::Null)
        }
        "replyToChannel" => {
            let payload = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing replyToChannel payload"))?;
            let req = parse_channel_reply_request(payload)
                .map_err(|err| RpcError::invalid_params(err.message))?;
            let bot_bridge = {
                let host = ctx
                    .bridge
                    .host()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                Arc::clone(host.bot_bridge())
            };
            bot_bridge
                .handle_channel_reply(&req)
                .map_err(|err| RpcError::internal(err.message))
        }
        "validateTopicResource" | "readTopicResource" => {
            let payload = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing topic resource payload"))?;
            let req = parse_topic_resource_read_request(payload)
                .map_err(|err| RpcError::invalid_params(err.message))?;
            let bot_bridge = {
                let host = ctx
                    .bridge
                    .host()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                Arc::clone(host.bot_bridge())
            };
            bot_bridge
                .handle_topic_read(&req)
                .map_err(|err| RpcError::internal(err.message))
        }
        "handleInboundMessage" => handle_bot_inbound_message(ctx, &state),
        "handleProviderCallback" => {
            let replies = handle_bot_provider_callback(ctx, &state, &config_dir)?;
            Ok(Value::Array(replies))
        }
        "handleProviderCallbackResponse" => {
            if let Some(challenge) = ctx
                .arg(1)
                .and_then(|v| v.get("challenge"))
                .and_then(Value::as_str)
            {
                return Ok(json!({
                    "ok": true,
                    "replies": [],
                    "responseBody": { "challenge": challenge },
                    "status": 200,
                }));
            }
            let replies = handle_bot_provider_callback(ctx, &state, &config_dir)?;
            Ok(json!({
                "ok": true,
                "replies": replies,
                "status": 200,
            }))
        }
        "getGroupMemberNames" => Ok(json!({})),
        "setGroupEnabled" => {
            if let (Some(bot_id), Some(chat_id)) = (ctx.param_str("botId"), ctx.param_str("chatId"))
            {
                let enabled = ctx.param_bool("enabled").unwrap_or(true);
                state
                    .group_enabled
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(format!("{bot_id}:{chat_id}"), enabled);
            }
            Ok(Value::Null)
        }
        "getTopicDetails" => Ok(json!({
            "messageCount": 0,
            "hasGap": false,
            "historyEnabled": true,
            "summaries": [],
        })),
        "beginFeishuRegistration" => {
            let domain = ctx.param_str("domain").unwrap_or("feishu");
            Err(RpcError::internal(format!(
                "Feishu/Lark QR device registration ({domain}) requires configured app credentials"
            )))
        }
        "pollFeishuRegistration" => {
            let domain = ctx.param_str("domain").unwrap_or("feishu");
            Ok(json!({
                "status": "error",
                "message": "No active Feishu/Lark device registration session",
                "domain": domain,
            }))
        }
        "beginWeixinRegistration" => Err(RpcError::internal(
            "Weixin QR registration is unavailable in the pure-Rust desktop host",
        )),
        "pollWeixinRegistration" => Ok(json!({
            "status": "error",
            "message": "No active Weixin registration session",
        })),
        "retryTopicPreparation"
        | "reconcileGroupResult"
        | "resendGroupResult"
        | "retryPrivateDelivery" => Ok(Value::Null),
        _ => Ok(Value::Null),
    }
}

fn handle_bot_inbound_message(ctx: &RpcContext<'_>, state: &BotsCuaBrowserState) -> RpcResult {
    let Some(msg) = ctx.arg(0).and_then(Value::as_object) else {
        return Ok(Value::Array(Vec::new()));
    };
    let bot_id = msg
        .get("botId")
        .and_then(Value::as_str)
        .unwrap_or("default")
        .to_owned();
    let chat_id = msg
        .get("chatId")
        .or_else(|| msg.get("providerUserId"))
        .and_then(Value::as_str)
        .unwrap_or("direct")
        .to_owned();
    let context_key = format!("{bot_id}:{chat_id}");
    let is_disabled_group = state
        .group_enabled
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&context_key)
        .copied()
        == Some(false);
    if is_disabled_group {
        return Ok(Value::Array(Vec::new()));
    }
    let text = msg
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let now = now_millis();

    if let Some(code_raw) = text
        .strip_prefix("/bind")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| msg.get("bindCode").and_then(Value::as_str))
    {
        let code_upper = code_raw.trim().to_ascii_uppercase();
        let matched = {
            let mut codes = state
                .bot_bind_codes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            codes.retain(|_, rec| rec.expires_at > now);
            codes.remove(&code_upper)
        };
        if let Some(record) = matched {
            let bound_bot = record.bot_id.unwrap_or_else(|| bot_id.clone());
            let workspace_path = record
                .allowed_workspaces
                .first()
                .cloned()
                .unwrap_or_else(|| {
                    ctx.bridge
                        .current_workspace()
                        .to_string_lossy()
                        .into_owned()
                });
            state
                .bot_states
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    context_key,
                    json!({
                        "botId": bound_bot,
                        "workspacePath": workspace_path,
                        "mode": "draft",
                        "activeTaskId": Value::Null,
                        "privateBindingId": code_upper,
                        "privateRecipientId": chat_id,
                        "updatedAt": now,
                    }),
                );
            return Ok(json!([{
                "botId": bot_id,
                "chatId": chat_id,
                "text": "Workspace binding succeeded.",
            }]));
        }
        return Ok(json!([{
            "botId": bot_id,
            "chatId": chat_id,
            "text": "Bind code is invalid or expired.",
        }]));
    }

    let workspace_path = msg
        .get("workspacePath")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            ctx.bridge
                .current_workspace()
                .to_string_lossy()
                .into_owned()
        });
    let mut states = state
        .bot_states
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let entry = states.entry(context_key).or_insert_with(|| {
        json!({
            "botId": bot_id,
            "workspacePath": workspace_path,
            "mode": "draft",
            "activeTaskId": Value::Null,
            "privateRecipientId": chat_id,
            "updatedAt": now,
        })
    });
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("updatedAt".to_owned(), json!(now));
        if text == "/new" {
            obj.insert("mode".to_owned(), Value::String("draft".to_owned()));
            obj.insert("activeTaskId".to_owned(), Value::Null);
        }
    }
    if text == "/status" {
        return Ok(json!([{
            "botId": bot_id,
            "chatId": chat_id,
            "text": "Bot session is online.",
        }]));
    }
    Ok(Value::Array(Vec::new()))
}

fn handle_bot_provider_callback(
    ctx: &RpcContext<'_>,
    state: &BotsCuaBrowserState,
    config_dir: &Path,
) -> Result<Vec<Value>, RpcError> {
    let provider = ctx.arg_str(0).unwrap_or("webhook");
    let payload = ctx.arg(1).cloned().unwrap_or(Value::Null);
    if let Some(kind) = BotChannelKind::from_key(provider)
        && let Some(headers_obj) = payload.get("headers").and_then(Value::as_object)
        && let Some(bot_id) = payload.get("botId").and_then(Value::as_str)
    {
        let bots = load_bots_config_file_at(config_dir).unwrap_or_default();
        if let Some(bot) = bots
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_str) == Some(bot_id))
            && let Some(channel) = bot_config_json_to_channel(bot, true)
            && let Some(secret) = resolve_bot_secret_for_channel(&channel)
        {
            let headers: Vec<(String, String)> = headers_obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect();
            let raw_body = payload
                .get("rawBody")
                .and_then(Value::as_str)
                .map(|s| s.as_bytes().to_vec())
                .unwrap_or_else(|| serde_json::to_vec(&payload).unwrap_or_default());
            verify_inbound_signature(
                kind,
                &secret,
                &headers,
                &raw_body,
                (now_millis() / 1000) as i64,
            )
            .map_err(|err| RpcError::invalid_params(err.message))?;
        }
    }
    let sub_args = [payload];
    let sub_ctx = RpcContext {
        bridge: ctx.bridge,
        args: &sub_args,
    };
    match handle_bot_inbound_message(&sub_ctx, state)? {
        Value::Array(items) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

// ── 1B. Automations (nibi-agent + automations alias) ────────────────────────

fn ensure_automation_service(
    bridge: &RpcBridge,
    state: &BotsCuaBrowserState,
) -> Result<Arc<AutomationService>, RpcError> {
    if let Some(shared) = bridge.automation_service() {
        return Ok(shared);
    }
    let mut guard = state
        .fallback_automation_service
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(existing) = guard.as_ref() {
        return Ok(Arc::clone(existing));
    }
    let db_path = ShellPaths::resolve()
        .map(|paths| paths.config_dir().join("automations.sqlite"))
        .unwrap_or_else(|| config_dir_or_fallback().join("automations.sqlite"));
    let opened = AutomationService::open(&db_path).map_err(RpcError::internal)?;
    let arc = Arc::new(opened);
    *guard = Some(Arc::clone(&arc));
    Ok(arc)
}

fn ensure_automation_scheduler(
    bridge: &RpcBridge,
    state: &BotsCuaBrowserState,
    service: &Arc<AutomationService>,
) -> Arc<AutomationScheduler> {
    let mut guard = state
        .automation_scheduler
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(existing) = guard.as_ref() {
        return Arc::clone(existing);
    }
    let bot_config_dir = config_dir_or_fallback();
    let (bot_bridge, active_kernel) = {
        let host = bridge.host().lock().unwrap_or_else(PoisonError::into_inner);
        (Some(Arc::clone(host.bot_bridge())), host.kernel().cloned())
    };
    let scheduler = AutomationScheduler::start_with_bot_delivery_and_bridge(
        Arc::clone(service),
        Arc::new(ReqwestTransport),
        bot_config_dir,
        default_bot_credential_resolver(),
        bot_bridge,
    );
    if active_kernel.is_some() {
        scheduler.set_kernel(active_kernel);
    }
    *guard = Some(Arc::clone(&scheduler));
    scheduler
}

fn parse_workspace_scope(ctx: &RpcContext<'_>) -> Option<WorkspaceScope> {
    let ws = ctx.param_str("workspacePath")?;
    let identity = ctx.param_str("workspaceIdentity").map(str::to_owned);
    Some(WorkspaceScope::new(ws, identity))
}

fn automation_record_to_json(record: &AutomationRecord) -> Value {
    let mut obj = Map::new();
    obj.insert(
        "automationId".to_owned(),
        Value::String(record.automation_id.clone()),
    );
    if let Some(project_id) = &record.project_id {
        obj.insert("projectId".to_owned(), Value::String(project_id.clone()));
    }
    if let Some(host_id) = &record.host_id {
        obj.insert("hostId".to_owned(), Value::String(host_id.clone()));
    }
    if !record.additional_directories.is_empty() {
        obj.insert(
            "additionalDirectories".to_owned(),
            json!(record.additional_directories),
        );
    }
    obj.insert("title".to_owned(), Value::String(record.title.clone()));
    obj.insert(
        "cronExpr".to_owned(),
        Value::String(record.cron_expr.clone()),
    );
    obj.insert("prompt".to_owned(), Value::String(record.prompt.clone()));
    if let Some(model_selection) = &record.model_selection {
        obj.insert("modelSelection".to_owned(), model_selection.clone());
    }
    if let Some(mode) = &record.mode {
        obj.insert("mode".to_owned(), Value::String(mode.clone()));
    }
    obj.insert(
        "workspaceKey".to_owned(),
        Value::String(record.workspace_key.clone()),
    );
    obj.insert(
        "workspacePath".to_owned(),
        Value::String(record.workspace_path.clone()),
    );
    if let Some(identity) = &record.workspace_identity {
        obj.insert(
            "workspaceIdentity".to_owned(),
            Value::String(identity.clone()),
        );
    }
    if let Some(target_task_id) = &record.target_task_id {
        obj.insert(
            "targetTaskId".to_owned(),
            Value::String(target_task_id.clone()),
        );
    }
    obj.insert(
        "locationKind".to_owned(),
        Value::String(record.location_kind.clone()),
    );
    obj.insert("recurring".to_owned(), Value::Bool(record.recurring));
    if let Some(max_runs) = record.max_runs {
        obj.insert("maxRuns".to_owned(), json!(max_runs));
    }
    if let Some(end_at) = record.end_at {
        obj.insert("endAt".to_owned(), json!(end_at));
    }
    if let Some(schedule_rule) = &record.schedule_rule {
        obj.insert("scheduleRule".to_owned(), schedule_rule.to_json());
    }
    obj.insert(
        "scheduleEditedByUser".to_owned(),
        Value::Bool(record.schedule_edited_by_user),
    );
    obj.insert("runCount".to_owned(), json!(record.run_count));
    obj.insert("enabled".to_owned(), Value::Bool(record.enabled));
    obj.insert(
        "lifecycleStatus".to_owned(),
        Value::String(record.lifecycle_status.clone()),
    );
    if let Some(next_run_at) = record.next_run_at {
        obj.insert("nextRunAt".to_owned(), json!(next_run_at));
    }
    if let Some(last_run_at) = record.last_run_at {
        obj.insert("lastRunAt".to_owned(), json!(last_run_at));
    }
    obj.insert(
        "dispatchStatus".to_owned(),
        Value::String(record.dispatch_status.clone()),
    );
    obj.insert(
        "dispatchAttempts".to_owned(),
        json!(record.dispatch_attempts),
    );
    if let Some(retry_at) = record.retry_at {
        obj.insert("retryAt".to_owned(), json!(retry_at));
    }
    if let Some(last_error) = &record.last_error {
        obj.insert("lastError".to_owned(), Value::String(last_error.clone()));
    }
    obj.insert("createdAt".to_owned(), json!(record.created_at));
    obj.insert("updatedAt".to_owned(), json!(record.updated_at));
    Value::Object(obj)
}

fn dispatch_automation_method(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let service = ensure_automation_service(ctx.bridge, &state)?;
    let scheduler = ensure_automation_scheduler(ctx.bridge, &state, &service);

    match method {
        "listAutomations" => {
            let scope = parse_workspace_scope(ctx);
            let list = service.list(scope.as_ref()).map_err(RpcError::internal)?;
            Ok(Value::Array(
                list.iter().map(automation_record_to_json).collect(),
            ))
        }
        "listAllAutomations" => {
            let list = service.list(None).map_err(RpcError::internal)?;
            Ok(Value::Array(
                list.iter().map(automation_record_to_json).collect(),
            ))
        }
        "createAutomation" => {
            let Some(obj) = ctx.arg(0).and_then(Value::as_object) else {
                return Err(RpcError::invalid_params("missing automation payload"));
            };
            let default_ws = ctx
                .bridge
                .current_workspace()
                .to_string_lossy()
                .into_owned();
            let workspace_path = obj
                .get("workspacePath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or(default_ws);
            let workspace_identity = obj
                .get("workspaceIdentity")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let project_id = obj
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let host_id = obj
                .get("hostId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let cron_expr = obj
                .get("cronExpr")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let prompt = obj
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let relative_delay_minutes = obj.get("relativeDelayMinutes").and_then(Value::as_i64);
            let model_selection = obj.get("modelSelection").filter(|v| !v.is_null()).cloned();
            let mode = obj
                .get("mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let target_task_id = obj
                .get("targetTaskId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let bot_delivery_target = obj
                .get("botDeliveryTarget")
                .filter(|v| !v.is_null())
                .cloned();
            let recurring = obj.get("recurring").and_then(Value::as_bool);
            let max_runs = obj.get("maxRuns").and_then(Value::as_i64);
            let end_at = obj.get("endAt").and_then(Value::as_i64);
            let schedule_rule = obj.get("scheduleRule").filter(|v| !v.is_null()).cloned();
            let interval_unit = match obj.get("intervalUnit").and_then(Value::as_str) {
                Some(raw) => Some(ScheduleUnit::parse(raw).ok_or_else(|| {
                    RpcError::invalid_params(format!("invalid intervalUnit: {raw}"))
                })?),
                None => None,
            };
            let interval = obj.get("interval").and_then(Value::as_i64);
            let additional_directories = extract_string_array_param(ctx, "additionalDirectories");

            let created = service
                .create(AutomationCreateParams {
                    title,
                    cron_expr,
                    relative_delay_minutes,
                    prompt,
                    model_selection,
                    mode,
                    target_task_id,
                    bot_delivery_target,
                    recurring,
                    max_runs,
                    interval_unit,
                    interval,
                    workspace_path,
                    workspace_identity,
                    project_id,
                    host_id,
                    additional_directories,
                    end_at,
                    schedule_rule,
                })
                .map_err(RpcError::invalid_params)?;
            scheduler.wake();
            Ok(automation_record_to_json(&created))
        }
        "updateAutomation" => {
            let Some(obj) = ctx.arg(0).and_then(Value::as_object) else {
                return Err(RpcError::invalid_params(
                    "missing automation update payload",
                ));
            };
            let automation_id = obj
                .get("automationId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let scope = parse_workspace_scope(ctx);
            let max_runs = match obj.get("maxRuns") {
                None => MaxRunsPatch::Keep,
                Some(Value::Null) => MaxRunsPatch::Clear,
                Some(val) => {
                    let n = val
                        .as_i64()
                        .ok_or_else(|| RpcError::invalid_params("maxRuns must be an integer"))?;
                    MaxRunsPatch::Set(n)
                }
            };
            let model_selection = match obj.get("modelSelection") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(val) => Some(Some(val.clone())),
            };
            let mode = match obj.get("mode") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(Some(s.clone())),
                Some(_) => return Err(RpcError::invalid_params("mode must be a string or null")),
            };
            let end_at = match obj.get("endAt") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(val) => {
                    Some(Some(val.as_i64().ok_or_else(|| {
                        RpcError::invalid_params("endAt must be an integer")
                    })?))
                }
            };
            let schedule_rule = match obj.get("scheduleRule") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(val) => Some(Some(val.clone())),
            };
            let interval_unit = match obj.get("intervalUnit").and_then(Value::as_str) {
                Some(raw) => Some(ScheduleUnit::parse(raw).ok_or_else(|| {
                    RpcError::invalid_params(format!("invalid intervalUnit: {raw}"))
                })?),
                None => None,
            };
            let params = AutomationUpdateParams {
                title: obj.get("title").and_then(Value::as_str).map(str::to_owned),
                cron_expr: obj
                    .get("cronExpr")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                prompt: obj.get("prompt").and_then(Value::as_str).map(str::to_owned),
                model_selection,
                mode,
                recurring: obj.get("recurring").and_then(Value::as_bool),
                max_runs,
                end_at,
                schedule_rule,
                interval_unit,
                interval: obj.get("interval").and_then(Value::as_i64),
                schedule_edited_by_user: obj.get("scheduleEditedByUser").and_then(Value::as_bool),
            };
            let updated = service
                .update(automation_id, &params, scope.as_ref())
                .map_err(RpcError::invalid_params)?;
            scheduler.wake();
            Ok(updated
                .as_ref()
                .map(automation_record_to_json)
                .unwrap_or(Value::Null))
        }
        "deleteAutomation" => {
            let automation_id = ctx
                .param_str("automationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let scope = parse_workspace_scope(ctx);
            let _ = service
                .delete(automation_id, scope.as_ref())
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setAutomationEnabled" => {
            let automation_id = ctx
                .param_str("automationId")
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            let scope = parse_workspace_scope(ctx);
            let _ = service
                .set_enabled(automation_id, enabled, scope.as_ref())
                .map_err(RpcError::internal)?;
            scheduler.wake();
            Ok(Value::Null)
        }
        "restartAutomation" => {
            let automation_id = ctx
                .param_str("automationId")
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let scope = parse_workspace_scope(ctx);
            let _ = service
                .restart(automation_id, scope.as_ref())
                .map_err(RpcError::internal)?;
            scheduler.wake();
            Ok(Value::Null)
        }
        "runAutomationNow" | "triggerAutomation" => {
            let automation_id = ctx
                .param_str("automationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let scope = parse_workspace_scope(ctx);
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                scheduler.set_kernel(Some(kernel));
                match scheduler
                    .run_now(automation_id, scope.as_ref())
                    .map_err(RpcError::internal)?
                {
                    RunNowOutcome::Queued(_) => return Ok(json!({ "status": "queued" })),
                    RunNowOutcome::Duplicate => return Ok(json!({ "status": "duplicate" })),
                }
            }
            match service
                .run_now(automation_id, scope.as_ref())
                .map_err(RpcError::internal)?
            {
                Some(_) => {
                    scheduler.wake();
                    Ok(json!({ "status": "queued" }))
                }
                None => Ok(json!({ "status": "duplicate" })),
            }
        }
        "listAutomationRuns" => {
            let automation_id = ctx
                .param_str("automationId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing automationId"))?;
            let scope = parse_workspace_scope(ctx);
            let runs = service
                .list_runs(automation_id, scope.as_ref())
                .map_err(RpcError::internal)?;
            Ok(Value::Array(
                runs.into_iter().map(|run| run.to_json()).collect(),
            ))
        }
        "deleteAutomationRun" => {
            let run_id = ctx
                .param_str("runId")
                .or_else(|| ctx.arg_str(0))
                .ok_or_else(|| RpcError::invalid_params("missing runId"))?;
            let scope = parse_workspace_scope(ctx);
            let _ = service
                .delete_run(run_id, scope.as_ref())
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

// ── 2. CUA Native Broker, Permission, Onboarding & PiP Session ──────────────

fn cua_os_support_json() -> Value {
    json!({
        "kind": "supported",
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "broker": CUA_BROKER_GRANT_OWNER,
    })
}

fn ensure_cua_broker_endpoint(
    bridge: &RpcBridge,
    state: &BotsCuaBrowserState,
) -> Result<(SocketAddr, String), String> {
    {
        let host = bridge.host().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kernel) = host.kernel()
            && let (Some(addr), Some(authority)) = (
                kernel.native_cua_broker_addr(),
                kernel.native_cua_broker_authority(),
            )
        {
            return Ok((addr, authority));
        }
    }
    let mut guard = state
        .fallback_cua_broker
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(handle) = guard.as_ref() {
        return Ok((handle.server.local_addr(), handle.authority.clone()));
    }
    let authority = generate_random_hex(16)?;
    let config = NativeCuaBrokerConfig::new(authority.clone());
    let server = NativeCuaBrokerServer::start_loopback(config)
        .map_err(|err| format!("failed to start loopback native CUA broker: {err}"))?;
    let addr = server.local_addr();
    *guard = Some(NativeBrokerHandle {
        server,
        authority: authority.clone(),
    });
    Ok((addr, authority))
}

fn restart_cua_broker_endpoint(
    bridge: &RpcBridge,
    state: &BotsCuaBrowserState,
) -> Result<(SocketAddr, String), String> {
    let active_kernel = {
        let host = bridge.host().lock().unwrap_or_else(PoisonError::into_inner);
        host.kernel().cloned()
    };
    if let Some(kernel) = active_kernel
        && kernel.native_cua_broker_addr().is_some()
    {
        let new_addr = kernel.restart_native_cua_broker()?;
        let authority = kernel
            .native_cua_broker_authority()
            .ok_or_else(|| "restarted kernel CUA broker missing authority".to_owned())?;
        return Ok((new_addr, authority));
    }

    let existing_authority = {
        let guard = state
            .fallback_cua_broker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(|handle| handle.authority.clone())
    };
    let authority = match existing_authority {
        Some(existing) if !existing.trim().is_empty() => existing,
        _ => generate_random_hex(16)?,
    };
    let config = NativeCuaBrokerConfig::new(authority.clone());
    let server = NativeCuaBrokerServer::start_loopback(config)
        .map_err(|err| format!("failed to restart loopback native CUA broker: {err}"))?;
    let new_addr = server.local_addr();
    let previous = {
        let mut guard = state
            .fallback_cua_broker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.replace(NativeBrokerHandle {
            server,
            authority: authority.clone(),
        })
    };
    drop(previous);
    Ok((new_addr, authority))
}

fn probe_cua_broker(addr: SocketAddr, authority: &str, probe_seq: u64) -> Result<Value, String> {
    let health_resp = send_native_broker_request(
        addr,
        &json!({
            "id": format!("health-{probe_seq}"),
            "method": "helper_health",
            "pluginAuthority": authority,
            "params": {},
        }),
        CUA_BROKER_PROBE_TIMEOUT,
    )?;
    if health_resp.get("ok").and_then(Value::as_bool) != Some(true) {
        let reason = health_resp["error"]["message"]
            .as_str()
            .unwrap_or("native CUA broker health probe failed");
        return Err(reason.to_owned());
    }

    let perm_resp = send_native_broker_request(
        addr,
        &json!({
            "id": format!("perm-{probe_seq}"),
            "method": "permission_status",
            "pluginAuthority": authority,
            "params": {},
        }),
        CUA_BROKER_PROBE_TIMEOUT,
    )?;
    if perm_resp.get("ok").and_then(Value::as_bool) != Some(true) {
        let reason = perm_resp["error"]["message"]
            .as_str()
            .unwrap_or("native CUA broker permission_status failed");
        return Err(reason.to_owned());
    }
    let parsed = parse_broker_permission_status(&perm_resp["result"])?;
    let accessibility_ok = parsed.accessibility == CuaPermissionState::Granted;
    let screen_ok = parsed.screen_recording == CuaPermissionState::Granted;

    Ok(json!({
        "available": true,
        "platform": std::env::consts::OS,
        "grantOwner": CUA_BROKER_GRANT_OWNER,
        "grantOwnerDisplayName": CUA_BROKER_DISPLAY_NAME,
        "owner": { "display_name": CUA_BROKER_DISPLAY_NAME },
        "brokerAddr": addr.to_string(),
        "accessibility": parsed.accessibility.as_str(),
        "screenRecording": parsed.screen_recording.as_str(),
        "accessibility_probe_ok": accessibility_ok,
        "accessibilityProbeOk": accessibility_ok,
        "screenCaptureProbeOk": screen_ok,
        "idle": false,
    }))
}

fn open_macos_settings_url_best_effort(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = url;
    }
}

fn dispatch_cua_permission_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    match method {
        "getStatus" => {
            let probe_seq = state.next_probe_id.fetch_add(1, Ordering::Relaxed);
            match ensure_cua_broker_endpoint(ctx.bridge, &state)
                .and_then(|(addr, authority)| probe_cua_broker(addr, &authority, probe_seq))
            {
                Ok(status) => Ok(status),
                Err(reason) => Ok(json!({
                    "available": false,
                    "reason": reason,
                    "grantOwnerDisplayName": CUA_BROKER_DISPLAY_NAME,
                })),
            }
        }
        "requestAccess" => {
            let (addr, authority) =
                ensure_cua_broker_endpoint(ctx.bridge, &state).map_err(RpcError::internal)?;
            let probe_seq = state.next_probe_id.fetch_add(1, Ordering::Relaxed);
            let mut params = Map::new();
            if let Some(perms) = ctx
                .arg(0)
                .and_then(|v| v.get("permissions"))
                .filter(|v| v.is_array())
            {
                params.insert("permissions".to_owned(), perms.clone());
            }
            let resp = send_native_broker_request(
                addr,
                &json!({
                    "id": format!("access-{probe_seq}"),
                    "method": "request_access",
                    "pluginAuthority": authority,
                    "params": Value::Object(params),
                }),
                CUA_BROKER_PROBE_TIMEOUT,
            )
            .map_err(RpcError::internal)?;
            if resp.get("ok").and_then(Value::as_bool) != Some(true) {
                let msg = resp["error"]["message"]
                    .as_str()
                    .unwrap_or("requestAccess failed");
                return Err(RpcError::internal(msg));
            }
            let mut result = resp["result"].clone();
            if let Some(obj) = result.as_object_mut() {
                obj.insert(
                    "grantOwner".to_owned(),
                    Value::String(CUA_BROKER_GRANT_OWNER.to_owned()),
                );
                obj.insert("brokerAddr".to_owned(), Value::String(addr.to_string()));
            }
            Ok(result)
        }
        "restartHelper" => {
            let probe_seq = state.next_probe_id.fetch_add(1, Ordering::Relaxed);
            match restart_cua_broker_endpoint(ctx.bridge, &state)
                .and_then(|(addr, authority)| probe_cua_broker(addr, &authority, probe_seq))
            {
                Ok(status) => {
                    ctx.bridge.push_service_event(
                        "cua-permission",
                        "onDidChange",
                        status.clone(),
                        None,
                    );
                    ctx.bridge.push_service_event(
                        "cua-permission",
                        "onStatusChanged",
                        status.clone(),
                        None,
                    );
                    Ok(json!({
                        "ok": true,
                        "brokerAddr": status["brokerAddr"],
                    }))
                }
                Err(reason) => Ok(json!({
                    "ok": false,
                    "reason": reason,
                })),
            }
        }
        "openAccessibilitySettings" => {
            ctx.bridge.send_shell_command(ShellCommand::OpenChildWindow(
                "cua-permission-panel".to_owned(),
            ));
            let url = CuaPermissionKind::Accessibility.settings_url();
            open_macos_settings_url_best_effort(url);
            Ok(json!({ "ok": true, "settingsUrl": url }))
        }
        "openScreenRecordingSettings" => {
            ctx.bridge.send_shell_command(ShellCommand::OpenChildWindow(
                "cua-permission-panel".to_owned(),
            ));
            let url = CuaPermissionKind::ScreenRecording.settings_url();
            open_macos_settings_url_best_effort(url);
            Ok(json!({ "ok": true, "settingsUrl": url }))
        }
        _ => Ok(Value::Null),
    }
}

fn handle_open_cua_permission_onboarding(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    ctx.bridge.send_shell_command(ShellCommand::OpenChildWindow(
        "cua-permission-panel".to_owned(),
    ));
    let operation_id = ctx.param_str("operationId");
    let initial = ctx
        .param_str("initialPermission")
        .and_then(CuaPermissionKind::parse);
    let required_vec: Vec<CuaPermissionKind> = ctx
        .arg(0)
        .and_then(|v| v.get("requiredPermissions"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter_map(CuaPermissionKind::parse)
                .collect()
        })
        .unwrap_or_default();
    let required_opt = (!required_vec.is_empty()).then_some(required_vec.as_slice());

    if cfg!(target_os = "macos") {
        let step = state
            .cua_onboarding
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin(
                "darwin",
                "renderer",
                operation_id,
                CUA_BROKER_GRANT_OWNER,
                initial,
                required_opt,
            );
        return match step {
            CuaOnboardingStep::OpenSettings {
                session_id, url, ..
            } => {
                open_macos_settings_url_best_effort(url);
                Ok(json!({
                    "success": true,
                    "canceled": false,
                    "sessionId": session_id,
                    "returnedFromSettings": false,
                    "restartHelperAfterReturn": true,
                }))
            }
            CuaOnboardingStep::Complete(result) => Ok(result.to_json()),
        };
    }

    let probe_seq = state.next_probe_id.fetch_add(1, Ordering::Relaxed);
    match ensure_cua_broker_endpoint(ctx.bridge, &state)
        .and_then(|(addr, authority)| probe_cua_broker(addr, &authority, probe_seq))
    {
        Ok(_) => Ok(json!({
            "success": true,
            "canceled": false,
            "sessionId": format!("cua-native-{}", ctx.bridge.instance_id()),
            "returnedFromSettings": true,
            "restartHelperAfterReturn": false,
        })),
        Err(error) => Ok(json!({
            "success": false,
            "canceled": false,
            "returnedFromSettings": false,
            "error": error,
        })),
    }
}

fn handle_cancel_cua_permission_onboarding(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    if let Some(op_id) = ctx.arg_str(0).or_else(|| ctx.param_str("operationId")) {
        let _ = state
            .cua_onboarding
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cancel_by_operation("renderer", op_id, "user canceled");
    }
    Ok(Value::Null)
}

fn handle_prepare_cua_helper_permission_drag() -> RpcResult {
    let helper_path = std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(json!({
        "success": true,
        "helperAppPath": helper_path,
        "helperDisplayName": CUA_BROKER_DISPLAY_NAME,
        "helperBundleId": crate::platform::app_user_model_id(),
    }))
}

fn parse_window_numeric_id(source_window_id: Option<&str>, fallback: u64) -> u64 {
    source_window_id
        .and_then(|raw| {
            raw.trim()
                .strip_prefix("window-")
                .unwrap_or(raw)
                .parse()
                .ok()
        })
        .unwrap_or(fallback)
}

fn dispatch_cua_pip_session_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let default_window_id = ctx.bridge.instance_id();
    match method {
        "publishFocus" => {
            let payload = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
            let window_id = parse_window_numeric_id(
                payload.get("sourceWindowId").and_then(Value::as_str),
                default_window_id,
            );
            let session_id = payload
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let events = {
                let mut router = state
                    .cua_pip_router
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let mut out = router.focus_window(window_id);
                out.extend(router.update_active_session(window_id, session_id));
                out
            };
            let broadcast_payload = events.last().map(|(_, ev)| ev.to_json()).unwrap_or(payload);
            ctx.bridge.push_service_event(
                "cua-pip-session",
                "onDidChange",
                broadcast_payload.clone(),
                None,
            );
            ctx.bridge
                .push_platform_event("cuaPipFocusChanged", broadcast_payload);
            Ok(Value::Null)
        }
        "publishLifecycle" => {
            let payload = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
            {
                let mut list = state
                    .cua_pip_lifecycle
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                list.push(payload.clone());
                if list.len() > MAX_PIP_LIFECYCLE_EVENTS {
                    let excess = list.len() - MAX_PIP_LIFECYCLE_EVENTS;
                    list.drain(..excess);
                }
            }
            if payload.get("kind").and_then(Value::as_str) == Some("session-closed") {
                let mut router = state
                    .cua_pip_router
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let _ = router.update_active_session(default_window_id, None);
            }
            ctx.bridge
                .push_service_event("cua-pip-session", "onDidChange", payload, None);
            Ok(Value::Null)
        }
        "dispose" => {
            let events = state
                .cua_pip_router
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove_window(default_window_id);
            state
                .cua_pip_lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            for (_, event) in events {
                let payload = event.to_json();
                ctx.bridge.push_service_event(
                    "cua-pip-session",
                    "onDidChange",
                    payload.clone(),
                    None,
                );
                ctx.bridge
                    .push_platform_event("cuaPipFocusChanged", payload);
            }
            Ok(Value::Null)
        }
        "getState" | "getStatus" => {
            let events = state
                .cua_pip_lifecycle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            Ok(json!({
                "lifecycleEvents": events,
            }))
        }
        _ => Ok(Value::Null),
    }
}

// ── 3. Embedded BrowserHost, Tab Persistence, Chrome Data, Screenshot, Icons ─

fn browser_dir_or_fallback() -> PathBuf {
    config_dir_or_fallback().join("browser")
}

fn browser_tabs_path(config_dir: &Path) -> PathBuf {
    config_dir.join("browser").join(BROWSER_TABS_FILE)
}

fn load_persisted_browser_tabs_at(config_dir: &Path) -> BTreeMap<String, PersistedBrowserTabShell> {
    let path = browser_tabs_path(config_dir);
    let Ok(Some(bytes)) = read_bounded_regular_file(&path, BROWSER_TABS_MAX_BYTES, "browser tabs")
    else {
        return BTreeMap::new();
    };
    let Ok(list) = serde_json::from_slice::<Vec<PersistedBrowserTabShell>>(&bytes) else {
        return BTreeMap::new();
    };
    let mut map = BTreeMap::new();
    for shell in list {
        if !shell.tab_id.trim().is_empty() {
            map.insert(shell.tab_id.clone(), shell);
        }
    }
    map
}

fn save_persisted_browser_tabs_at(
    config_dir: &Path,
    tabs: &BTreeMap<String, PersistedBrowserTabShell>,
) -> Result<(), String> {
    let list: Vec<&PersistedBrowserTabShell> = tabs.values().collect();
    let body = serde_json::to_string_pretty(&list)
        .map_err(|err| format!("failed to serialize browser tabs: {err}"))?;
    write_atomic_private(
        &browser_tabs_path(config_dir),
        format!("{body}\n").as_bytes(),
        "browser-tabs",
    )
    .map_err(|err| err.message)
}

fn ensure_browser_tabs_loaded(state: &BotsCuaBrowserState) {
    if state.browser_tabs_loaded.load(Ordering::Acquire) {
        return;
    }
    let loaded = load_persisted_browser_tabs_at(&config_dir_or_fallback());
    let mut guard = state
        .browser_tabs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !state.browser_tabs_loaded.swap(true, Ordering::AcqRel) {
        for (tab_id, shell) in loaded {
            guard.entry(tab_id).or_insert(shell);
        }
    }
}

fn extract_tab_id_arg(ctx: &RpcContext<'_>) -> Result<String, RpcError> {
    ctx.param_str("tabId")
        .or_else(|| ctx.arg_str(0).map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_owned)
        .ok_or_else(|| RpcError::invalid_params("missing tabId"))
}

fn handle_browser_host_sync_surface(ctx: &RpcContext<'_>) -> RpcResult {
    let tab_id = extract_tab_id_arg(ctx)?;
    let root = ctx.arg(0).unwrap_or(&Value::Null);
    let bounds = root.get("bounds").unwrap_or(root);
    let x = bounds.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let y = bounds.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let width = bounds.get("width").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let height = bounds.get("height").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let scale_factor = bounds
        .get("scaleFactor")
        .or_else(|| root.get("scaleFactor"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0);
    let visible = root.get("visible").and_then(Value::as_bool).unwrap_or(true);
    let url = root
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            resolve_browser_navigation_url(raw, ctx.bridge.preview_key())
                .unwrap_or_else(|_| raw.to_owned())
        });
    ctx.bridge
        .send_shell_command(ShellCommand::BrowserSyncSurface {
            tab_id,
            url,
            x,
            y,
            width,
            height,
            scale_factor,
            visible,
        });
    Ok(Value::Null)
}

fn handle_browser_host_navigate(ctx: &RpcContext<'_>) -> RpcResult {
    let tab_id = extract_tab_id_arg(ctx)?;
    let raw_url = ctx
        .param_str("url")
        .or_else(|| ctx.arg_str(1).map(str::trim).filter(|s| !s.is_empty()))
        .ok_or_else(|| RpcError::invalid_params("missing url"))?;
    let resolved = resolve_browser_navigation_url(raw_url, ctx.bridge.preview_key())
        .map_err(RpcError::invalid_params)?;

    let state = bridge_state(ctx.bridge);
    ensure_browser_tabs_loaded(&state);
    {
        let mut tabs = state
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(shell) = tabs.get_mut(&tab_id) {
            shell.restore_url = Some(resolved.clone());
            let _ = save_persisted_browser_tabs_at(&config_dir_or_fallback(), &tabs);
        }
    }

    ctx.bridge
        .send_shell_command(ShellCommand::BrowserNavigate {
            tab_id,
            url: resolved,
        });
    Ok(Value::Null)
}

fn handle_browser_host_tab_action(
    ctx: &RpcContext<'_>,
    build_cmd: impl FnOnce(String) -> ShellCommand,
) -> RpcResult {
    let tab_id = extract_tab_id_arg(ctx)?;
    ctx.bridge.send_shell_command(build_cmd(tab_id));
    Ok(Value::Null)
}

fn handle_browser_host_set_zoom(ctx: &RpcContext<'_>) -> RpcResult {
    let tab_id = extract_tab_id_arg(ctx)?;
    let raw_scale = ctx
        .arg(0)
        .and_then(|v| {
            v.get("scale")
                .or_else(|| v.get("factor"))
                .or_else(|| v.get("zoomFactor"))
        })
        .or_else(|| ctx.arg(1))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0)
        .clamp(0.25, 5.0);
    ctx.bridge.send_shell_command(ShellCommand::BrowserSetZoom {
        tab_id,
        scale: raw_scale,
    });
    Ok(Value::Null)
}

fn handle_browser_view_attach_guest(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(obj) = ctx.arg(0).and_then(Value::as_object) else {
        return Ok(json!({
            "ok": false,
            "reason": "not-found",
            "recoveryRequested": false,
        }));
    };
    let Some(key) = obj
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(json!({
            "ok": false,
            "reason": "not-found",
            "recoveryRequested": false,
        }));
    };
    let Some(web_contents_id) = obj.get("webContentsId").and_then(Value::as_u64) else {
        return Ok(json!({
            "ok": false,
            "reason": "not-webview",
            "recoveryRequested": false,
        }));
    };
    let workspace_key = obj
        .get("workspaceKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let remote_session_id = obj
        .get("remoteSessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let session_id = obj
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let residency_generation = obj.get("residencyGeneration").and_then(Value::as_u64);

    ensure_browser_tabs_loaded(&state);
    {
        let tabs = state
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = tabs.get(key) {
            if let Some(ws) = workspace_key.as_deref()
                && existing.workspace_key != ws
            {
                return Ok(json!({
                    "ok": false,
                    "reason": "workspace-mismatch",
                    "recoveryRequested": false,
                }));
            }
            if let Some(sid) = session_id.as_deref()
                && !existing.session_id.is_empty()
                && existing.session_id != sid
            {
                return Ok(json!({
                    "ok": false,
                    "reason": "session-mismatch",
                    "recoveryRequested": false,
                }));
            }
            if existing.remote_session_id != remote_session_id
                && existing.remote_session_id.is_some()
            {
                return Ok(json!({
                    "ok": false,
                    "reason": "remote-session-mismatch",
                    "recoveryRequested": false,
                }));
            }
        }
    }

    let guest_generation = state.next_guest_generation.fetch_add(1, Ordering::Relaxed);
    state
        .browser_guests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            key.to_owned(),
            AttachedBrowserGuest {
                web_contents_id,
                residency_generation,
            },
        );
    Ok(json!({
        "ok": true,
        "guestGeneration": guest_generation,
    }))
}

fn handle_browser_view_detach_guest(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(key) = ctx.param_str("key") else {
        return Ok(json!(false));
    };
    let Some(web_contents_id) = ctx.param_u64("webContentsId") else {
        return Ok(json!(false));
    };
    let mut guests = state
        .browser_guests
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let detached = guests
        .get(key)
        .is_some_and(|guest| guest.web_contents_id == web_contents_id);
    if detached {
        guests.remove(key);
    }
    Ok(json!(detached))
}

fn handle_browser_view_close_tab(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    ensure_browser_tabs_loaded(&state);
    let Some(tab_id) = ctx.param_str("tabId") else {
        return Ok(Value::Null);
    };
    let workspace_key = ctx.param_str("workspaceKey").map(str::to_owned);
    let remote_session_id = ctx.param_str("remoteSessionId").map(str::to_owned);
    let session_id = ctx.param_str("sessionId").map(str::to_owned);

    {
        let mut tabs = state
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if tabs.remove(tab_id).is_some() {
            let _ = save_persisted_browser_tabs_at(&config_dir_or_fallback(), &tabs);
        }
    }
    state
        .browser_guests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(tab_id);
    state
        .browser_viewports
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(tab_id);

    ctx.bridge
        .send_shell_command(ShellCommand::BrowserCloseTab {
            tab_id: tab_id.to_owned(),
        });
    let mut event = json!({ "tabId": tab_id });
    if let Some(ws) = workspace_key {
        event["workspaceKey"] = Value::String(ws);
    }
    if let Some(rsid) = remote_session_id {
        event["remoteSessionId"] = Value::String(rsid);
    }
    if let Some(sid) = session_id {
        event["sessionId"] = Value::String(sid);
    }
    ctx.bridge.push_platform_event("browserViewCloseTab", event);
    Ok(Value::Null)
}

fn handle_browser_view_report_residency(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    ensure_browser_tabs_loaded(&state);
    let Some(obj) = ctx.arg(0).and_then(Value::as_object) else {
        return Ok(Value::Null);
    };
    let Some(tab_id) = obj
        .get("tabId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(Value::Null);
    };
    let default_ws = ctx
        .bridge
        .current_workspace()
        .to_string_lossy()
        .into_owned();
    let workspace_key = obj
        .get("workspaceKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(default_ws);
    let remote_session_id = obj
        .get("remoteSessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let session_id = obj
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let selected = obj
        .get("selected")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let restore_url = obj
        .get("restoreUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "nibi-browser-restore://pending")
        .map(str::to_owned);
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let favicon_url = obj
        .get("faviconUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let now = now_millis();

    let mut tabs = state
        .browser_tabs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let entry = tabs
        .entry(tab_id.to_owned())
        .or_insert_with(|| PersistedBrowserTabShell {
            tab_id: tab_id.to_owned(),
            workspace_key: workspace_key.clone(),
            remote_session_id: remote_session_id.clone(),
            session_id: session_id.clone(),
            browser_id: format!("browser-{tab_id}"),
            browser_generation: 1,
            origin: "user".to_owned(),
            restore_url: None,
            title: None,
            favicon_url: None,
            opened_at: now,
            last_selected_at: None,
        });
    entry.workspace_key = workspace_key;
    entry.remote_session_id = remote_session_id;
    entry.session_id = session_id;
    if restore_url.is_some() {
        entry.restore_url = restore_url;
    }
    if title.is_some() {
        entry.title = title;
    }
    if favicon_url.is_some() {
        entry.favicon_url = favicon_url;
    }
    if selected {
        entry.last_selected_at = Some(now);
    }
    let _ = save_persisted_browser_tabs_at(&config_dir_or_fallback(), &tabs);
    Ok(Value::Null)
}

fn handle_browser_view_suspend_ready(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(tab_id) = ctx.param_str("tabId") else {
        return Ok(Value::Null);
    };
    let generation = ctx.param_u64("generation");
    let mut guests = state
        .browser_guests
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let should_remove = guests.get(tab_id).is_some_and(|guest| {
        generation.is_none()
            || guest.residency_generation.is_none()
            || guest.residency_generation == generation
    });
    if should_remove {
        guests.remove(tab_id);
    }
    Ok(Value::Null)
}

fn handle_browser_view_ensure_resident(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    ensure_browser_tabs_loaded(&state);
    let Some(tab_id) = ctx.param_str("tabId") else {
        return Ok(Value::Null);
    };
    let maybe_shell = state
        .browser_tabs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(tab_id)
        .cloned();
    if let Some(shell) = maybe_shell {
        let mut payload = json!({
            "tabId": shell.tab_id,
            "workspaceKey": shell.workspace_key,
            "sessionId": shell.session_id,
            "browserId": shell.browser_id,
            "browserGeneration": shell.browser_generation,
            "generation": shell.browser_generation,
            "residency": "restoring",
        });
        if let Some(rsid) = shell.remote_session_id {
            payload["remoteSessionId"] = Value::String(rsid);
        }
        ctx.bridge
            .push_platform_event("browserViewRestore", payload);
    }
    Ok(Value::Null)
}

fn handle_browser_view_restore_tabs(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    ensure_browser_tabs_loaded(&state);
    let workspace_key = ctx.param_str("workspaceKey");
    let remote_session_id = ctx.param_str("remoteSessionId");
    let session_id = ctx.param_str("sessionId");

    let tabs = state
        .browser_tabs
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut matched: Vec<&PersistedBrowserTabShell> = tabs
        .values()
        .filter(|shell| {
            if let Some(ws) = workspace_key
                && shell.workspace_key != ws
            {
                return false;
            }
            if shell.remote_session_id.as_deref() != remote_session_id {
                return false;
            }
            if let Some(sid) = session_id
                && shell.session_id != sid
            {
                return false;
            }
            true
        })
        .collect();
    matched.sort_by(|left, right| {
        right
            .last_selected_at
            .cmp(&left.last_selected_at)
            .then_with(|| left.opened_at.cmp(&right.opened_at))
    });
    let out: Vec<Value> = matched
        .into_iter()
        .filter_map(|shell| serde_json::to_value(shell).ok())
        .collect();
    Ok(Value::Array(out))
}

fn handle_browser_view_update_viewport(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(tab_id) = ctx.param_str("tabId") else {
        return Ok(Value::Null);
    };
    let viewport = ctx.arg(0).and_then(|v| v.get("viewport")).cloned();
    let mut map = state
        .browser_viewports
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    match viewport {
        Some(val) if !val.is_null() => {
            map.insert(tab_id.to_owned(), val);
        }
        _ => {
            map.remove(tab_id);
        }
    }
    Ok(Value::Null)
}

fn handle_resolve_embedded_browser_permission_prompt(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let request_id = ctx.param_str("requestId").unwrap_or_default();
    let resolution = ctx.param_str("resolution").unwrap_or("dismiss");
    let pending = state
        .browser_pending_prompts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(request_id);
    let origin = pending
        .as_ref()
        .map(|item| item.origin.as_str())
        .or_else(|| ctx.param_str("origin"));
    let permission = pending
        .as_ref()
        .map(|item| item.permission.as_str())
        .or_else(|| ctx.param_str("permission"));
    if let (Some(origin), Some(permission)) = (origin, permission) {
        let action = match resolution {
            "allow-always" | "allowAlways" | "allow" => PermissionPromptAction::AllowAlways,
            "allow-session" | "allowSession" | "allow-once" => PermissionPromptAction::AllowSession,
            "block-always" | "blockAlways" | "deny" => PermissionPromptAction::BlockAlways,
            _ => PermissionPromptAction::Dismiss,
        };
        let mut store = load_site_permission_store();
        let _ = store.apply_prompt(origin, permission, action);
    }
    Ok(Value::Null)
}

fn verify_guest_ownership(
    state: &BotsCuaBrowserState,
    key: &str,
    web_contents_id: u64,
) -> Result<(), &'static str> {
    let guests = state
        .browser_guests
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(guest) = guests.get(key) else {
        return Err("tab_not_found");
    };
    if guest.web_contents_id != web_contents_id {
        return Err("not_owner");
    }
    Ok(())
}

fn handle_browser_view_export_page(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(key) = ctx.param_str("key") else {
        return Ok(json!({ "success": false, "error": "tab_not_found" }));
    };
    let Some(web_contents_id) = ctx.param_u64("webContentsId") else {
        return Ok(json!({ "success": false, "error": "not_webview" }));
    };
    let format = ctx.param_str("format").unwrap_or_default();
    if !matches!(format, "png" | "pdf") {
        return Ok(json!({ "success": false, "error": "invalid_format" }));
    }
    if let Err(code) = verify_guest_ownership(&state, key, web_contents_id) {
        return Ok(json!({ "success": false, "error": code }));
    }
    if format == "pdf" {
        return Ok(json!({ "success": false, "error": "unsupported" }));
    }
    match capture_live_screen_png_base64() {
        Some((data_base64, _)) => Ok(json!({
            "success": true,
            "__nibiBytesBase64": data_base64,
            "dataBase64": data_base64,
        })),
        None => Ok(json!({ "success": false, "error": "guest_unavailable" })),
    }
}

fn handle_capture_browser_guest_page(ctx: &RpcContext<'_>) -> RpcResult {
    let state = bridge_state(ctx.bridge);
    let Some(key) = ctx.param_str("key") else {
        return Ok(json!({ "success": false, "error": "tab_not_found" }));
    };
    let Some(web_contents_id) = ctx.param_u64("webContentsId") else {
        return Ok(json!({ "success": false, "error": "not_webview" }));
    };
    if let Err(code) = verify_guest_ownership(&state, key, web_contents_id) {
        return Ok(json!({ "success": false, "error": code }));
    }
    if let Some(clip) = ctx
        .arg(0)
        .and_then(|v| v.get("clip"))
        .and_then(Value::as_object)
    {
        let x = clip.get("x").and_then(Value::as_f64).unwrap_or(-1.0);
        let y = clip.get("y").and_then(Value::as_f64).unwrap_or(-1.0);
        let width = clip.get("width").and_then(Value::as_f64).unwrap_or(0.0);
        let height = clip.get("height").and_then(Value::as_f64).unwrap_or(0.0);
        let vw = clip
            .get("viewportWidth")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let vh = clip
            .get("viewportHeight")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if let Err(reason) = normalize_element_capture_clip(x, y, width, height, vw, vh) {
            let code = if reason == "capture_too_large" {
                "capture_too_large"
            } else {
                "invalid_clip"
            };
            return Ok(json!({ "success": false, "error": code }));
        }
    }
    match capture_live_screen_png_base64() {
        Some((data_base64, _)) => Ok(json!({
            "success": true,
            "__nibiBytesBase64": data_base64,
            "dataBase64": data_base64,
        })),
        None => Ok(json!({ "success": false, "error": "guest_unavailable" })),
    }
}

struct RedactedCookieImportSink;

impl ChromeCookieTarget for RedactedCookieImportSink {
    fn set_cookie(&mut self, _cookie: &ChromeCookieDetails) -> Result<(), String> {
        // Accept validated cookies without storing or serializing raw cookie values across RPC.
        Ok(())
    }
}

fn map_chrome_import_error_code(raw: &str) -> &'static str {
    match raw {
        "chrome_profile_not_found" => "chrome_profile_not_found",
        "chrome_profile_ambiguous" => "chrome_profile_ambiguous",
        "chrome_executable_not_found" => "chrome_executable_not_found",
        "chrome_cookie_access_denied" => "chrome_cookie_access_denied",
        "chrome_cookie_elevation_required" => "chrome_cookie_elevation_required",
        "chrome_cookie_elevation_cancelled" => "chrome_cookie_elevation_cancelled",
        "chrome_cookie_helper_verification_failed" => "chrome_cookie_helper_verification_failed",
        "chrome_cookie_app_bound_decryption_failed" => "chrome_cookie_app_bound_decryption_failed",
        "chrome_cookie_protection_unsupported" => "chrome_cookie_protection_unsupported",
        "chrome_profile_locked" => "chrome_profile_locked",
        "chrome_local_storage_import_failed" => "chrome_local_storage_import_failed",
        "chrome_import_not_supported" => "chrome_import_not_supported",
        "chrome_default_profile_not_found" => "chrome_default_profile_not_found",
        _ => "chrome_data_import_failed",
    }
}

fn handle_import_chrome_browser_data(ctx: &RpcContext<'_>) -> RpcResult {
    let allow_elevated = ctx
        .param_bool("allowElevatedChromeDecryption")
        .unwrap_or(false);
    let env = ChromeDiscoveryEnv::from_process();
    let profile = match discover_chrome_profile(&env) {
        ChromeProfileDiscovery::Found(profile) => profile,
        ChromeProfileDiscovery::Error(code) => {
            return Ok(ChromeBrowserDataImportResult::failed(code).to_json());
        }
    };
    let ls_origins = discover_chrome_local_storage_origins(&profile.profile_path);
    let mut sink = RedactedCookieImportSink;
    let outcome = match import_chrome_cookies(
        env.platform,
        &profile.profile_path,
        allow_elevated,
        &mut sink,
    ) {
        Ok(outcome) => outcome,
        Err(err) => {
            let code = map_chrome_import_error_code(err.trim());
            return Ok(ChromeBrowserDataImportResult::failed(code).to_json());
        }
    };
    let result = finish_chrome_import(
        Some(&outcome),
        ChromeLocalStorageStats::default(),
        ls_origins.len(),
    );
    Ok(result.to_json())
}

fn remove_dir_if_exists(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("failed to clear {}: {err}", path.display())),
    }
}

fn handle_clear_embedded_browser_data(ctx: &RpcContext<'_>) -> RpcResult {
    let raw_mode = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("mode"))
        .unwrap_or("cache");
    let Some(mode) = BrowserDataClearMode::parse(raw_mode) else {
        return Ok(json!({
            "success": false,
            "error": format!("invalid clear mode: {raw_mode}"),
        }));
    };
    let browser_dir = browser_dir_or_fallback();
    let profile_dir = browser_dir.join("profile");

    let clear_result: Result<(), String> = (|| match mode {
        BrowserDataClearMode::Cache => {
            for rel in [
                "Cache",
                "Code Cache",
                "GPUCache",
                "EBWebView/Default/Cache",
                "EBWebView/Default/Code Cache",
            ] {
                remove_dir_if_exists(&profile_dir.join(rel))?;
            }
            Ok(())
        }
        BrowserDataClearMode::All => {
            let mut store = load_site_permission_store();
            clear_browser_permissions_if_needed(mode, &mut store)?;
            let state = bridge_state(ctx.bridge);
            state
                .browser_tabs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            let tabs_path = browser_tabs_path(&config_dir_or_fallback());
            if tabs_path.exists() {
                let _ = fs::remove_file(&tabs_path);
            }
            remove_dir_if_exists(&profile_dir)
        }
    })();

    match clear_result {
        Ok(()) => Ok(json!({ "success": true })),
        Err(error) => Ok(json!({ "success": false, "error": error })),
    }
}

fn handle_capture_window_screenshot() -> RpcResult {
    match capture_live_screen_png_base64() {
        Some((data_base64, size)) => Ok(json!({
            "dataBase64": data_base64,
            "filename": format!("nibi-screenshot-{}.png", now_millis()),
            "contentType": "image/png",
            "size": size,
        })),
        None => Ok(Value::Null),
    }
}

fn handle_get_application_icon(ctx: &RpcContext<'_>) -> RpcResult {
    let mut locators = Vec::new();
    if let Some(raw) = ctx.arg_str(0) {
        locators.push(AppIconLocator {
            kind: "identifier".to_owned(),
            value: raw.to_owned(),
        });
    } else if let Some(items) = ctx
        .arg(0)
        .and_then(|v| v.get("locators"))
        .and_then(Value::as_array)
    {
        for item in items {
            let kind = item
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("identifier")
                .to_owned();
            if let Some(value) = item.get("value").and_then(Value::as_str) {
                locators.push(AppIconLocator {
                    kind,
                    value: value.to_owned(),
                });
            }
        }
    }
    match resolve_application_icon(&locators) {
        Some(icon_data_url) => Ok(json!({ "iconDataUrl": icon_data_url })),
        None => Ok(Value::Null),
    }
}

fn handle_get_installed_editors(ctx: &RpcContext<'_>) -> RpcResult {
    let editors: Vec<Value> = detect_installed_editors(ctx.arg_str(0))
        .into_iter()
        .map(|editor| {
            json!({
                "id": editor.id,
                "name": editor.name,
                "iconDataUrl": editor.icon_data_url,
            })
        })
        .collect();
    Ok(Value::Array(editors))
}

fn load_site_permission_store() -> SitePermissionStore {
    let path = ShellPaths::resolve().map(|p| {
        p.config_dir()
            .join("browser")
            .join(crate::browser::SITE_PERMISSIONS_FILE)
    });
    SitePermissionStore::new(path)
}

fn site_permissions_to_json(store: &SitePermissionStore) -> Value {
    let mut root = Map::new();
    for (origin, perms) in &store.record {
        let mut inner = Map::new();
        for (perm, value) in perms {
            let label = match value {
                SitePermissionValue::Allow => "allow",
                SitePermissionValue::Deny => "deny",
            };
            inner.insert(perm.clone(), Value::String(label.to_owned()));
        }
        root.insert(origin.clone(), Value::Object(inner));
    }
    Value::Object(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibi-bots-cua-browser-{label}-{}-{}",
            std::process::id(),
            now_millis(),
        ));
        fs::create_dir_all(dir.join(".nibi").join("v2")).expect("create temp test dir");
        dir
    }

    #[test]
    fn encrypted_bot_credential_roundtrips_via_credentials_module() {
        let root = temp_test_dir("cred");
        let creds_path = root.join(".nibi").join("v2").join("credentials.json");
        save_credential_at(&creds_path, "bot:demo:credential", "test-secret-value")
            .expect("save encrypted");
        let raw_file = fs::read_to_string(&creds_path).expect("read credentials file");
        assert!(!raw_file.contains("test-secret-value"));
        assert!(raw_file.contains("enc:v2:"));

        let decrypted =
            crate::credentials::load_credential_at(&creds_path, "bot:demo:credential", &root)
                .expect("decrypt");
        assert_eq!(decrypted.as_deref(), Some("test-secret-value"));

        delete_credential_at(&creds_path, "bot:demo:credential").expect("delete credential");
        let after_delete =
            crate::credentials::load_credential_at(&creds_path, "bot:demo:credential", &root)
                .expect("after delete");
        assert_eq!(after_delete, None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn bots_config_and_browser_tabs_persist_atomically() {
        let root = temp_test_dir("persist");
        let cfg_dir = root.join(".nibi").join("v2");
        let bot = normalize_bot_config(&json!({
            "id": "hook-1",
            "name": "Local Hook",
            "provider": "webhook",
            "enabled": true,
            "webhookUrl": "http://127.0.0.1:9999/hook",
        }))
        .expect("normalize bot");
        save_bots_config_file_at(&cfg_dir, &[bot]).expect("save bots");
        let loaded = load_bots_config_file_at(&cfg_dir).expect("load bots");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0]["id"], "hook-1");
        assert_eq!(load_bot_channels(&cfg_dir).expect("channels").len(), 1);

        let mut tabs = BTreeMap::new();
        tabs.insert(
            "tab-1".to_owned(),
            PersistedBrowserTabShell {
                tab_id: "tab-1".to_owned(),
                workspace_key: "/ws/demo".to_owned(),
                remote_session_id: None,
                session_id: "sess-1".to_owned(),
                browser_id: "browser-tab-1".to_owned(),
                browser_generation: 1,
                origin: "user".to_owned(),
                restore_url: Some("https://example.com".to_owned()),
                title: Some("Example".to_owned()),
                favicon_url: None,
                opened_at: 100,
                last_selected_at: Some(200),
            },
        );
        save_persisted_browser_tabs_at(&cfg_dir, &tabs).expect("save tabs");
        let restored = load_persisted_browser_tabs_at(&cfg_dir);
        assert_eq!(restored.len(), 1);
        assert_eq!(
            restored["tab-1"].restore_url.as_deref(),
            Some("https://example.com")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn native_cua_broker_live_probe_succeeds_over_loopback() {
        let authority = generate_random_hex(16).expect("authority");
        let server =
            NativeCuaBrokerServer::start_loopback(NativeCuaBrokerConfig::new(authority.clone()))
                .expect("start loopback broker");
        let status = probe_cua_broker(server.local_addr(), &authority, 1).expect("probe broker");
        assert_eq!(status["available"], true);
        assert_eq!(status["grantOwner"], CUA_BROKER_GRANT_OWNER);
        assert_eq!(status["brokerAddr"], server.local_addr().to_string());
    }

    #[test]
    fn automation_record_json_exposes_full_ui_schema() {
        let root = temp_test_dir("auto");
        let db = root.join("automations.sqlite");
        let service = AutomationService::open(&db).expect("open automation db");
        let created = service
            .create(AutomationCreateParams {
                title: "Daily check".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                prompt: "Check repo status".to_owned(),
                workspace_path: "/ws/demo".to_owned(),
                recurring: Some(true),
                ..Default::default()
            })
            .expect("create automation");
        let serialized = automation_record_to_json(&created);
        assert_eq!(serialized["automationId"], created.automation_id);
        assert_eq!(serialized["workspaceKey"], "/ws/demo");
        assert_eq!(serialized["workspacePath"], "/ws/demo");
        assert_eq!(serialized["locationKind"], "local");
        assert_eq!(serialized["dispatchStatus"], "idle");
        assert!(serialized["createdAt"].is_i64());
        let _ = fs::remove_dir_all(root);
    }
}
