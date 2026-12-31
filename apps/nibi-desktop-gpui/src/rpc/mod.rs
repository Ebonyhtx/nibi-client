//! 纯 Rust JSON-RPC 2.0 业务与平台分发器。
//!
//! 覆盖全部 `domain: "platform"` 命令与全部 `domain: "service"` 频道（同时兼容标准
//! kebab-case `ServiceChannels` 名称与 camelCase 别名），直接由本仓纯 Rust 后端模块与
//! `KernelClient`（`nibi-rs app-server --stdio --surface desktop`）驱动。

pub mod bots_cua_browser;
pub mod plugins_ext;
pub mod providers;
pub mod updater_share;
pub mod worktree_remote;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rusqlite::params;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::rpc_bridge::{RpcBridge, ShellCommand};

const WORKSPACE_FILE_LIST_LIMIT: usize = 200_000;
const WORKSPACE_FILES_CACHE_TTL: Duration = Duration::from_secs(60);
const WORKSPACE_FILES_CACHE_MAX_ENTRIES: usize = 8;

const NIBIIGNORE_DEFAULTS_START: &str = "# >>> nibi:defaults:start >>>";
const NIBIIGNORE_DEFAULTS_END: &str = "# <<< nibi:defaults:end <<<";
const NIBIIGNORE_GITIGNORE_START: &str = "# >>> nibi:gitignore:start >>>";
const NIBIIGNORE_GITIGNORE_END: &str = "# <<< nibi:gitignore:end <<<";
const DEFAULT_NIBIIGNORE_RULES: &str = "\
.git/
.hg/
.svn/
node_modules/
target/
dist/
build/
__pycache__/
venv/
coverage/";

type WorkspaceFilesCache = HashMap<PathBuf, (Instant, String)>;

/// RPC 错误载体（序列化为 `{ "code", "message" }`）。
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: &'static str,
    pub message: String,
}

impl RpcError {
    pub fn invalid_params(msg: impl Into<String>) -> Self {
        Self {
            code: "INVALID_PARAMS",
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            code: "INTERNAL_ERROR",
            message: msg.into(),
        }
    }
}

pub type RpcResult = Result<Value, RpcError>;

pub struct RpcContext<'a> {
    pub bridge: &'a RpcBridge,
    pub args: &'a [Value],
}

impl<'a> RpcContext<'a> {
    pub(crate) fn arg(&self, index: usize) -> Option<&'a Value> {
        self.args.get(index)
    }

    pub(crate) fn arg_str(&self, index: usize) -> Option<&'a str> {
        self.arg(index).and_then(Value::as_str)
    }

    pub(crate) fn param_str(&self, key: &str) -> Option<&'a str> {
        self.arg(0)
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn param_bool(&self, key: &str) -> Option<bool> {
        self.arg(0)
            .and_then(|v| v.get(key))
            .and_then(Value::as_bool)
    }

    pub(crate) fn param_u64(&self, key: &str) -> Option<u64> {
        self.arg(0).and_then(|v| v.get(key)).and_then(Value::as_u64)
    }

    pub(crate) fn workspace_path(&self) -> PathBuf {
        if let Some(raw) = self
            .param_str("workspacePath")
            .or_else(|| self.param_str("rootPath"))
            .or_else(|| self.param_str("cwd"))
        {
            return PathBuf::from(raw);
        }
        if let Some(raw) = self.param_str("path")
            && Path::new(raw).is_dir()
        {
            return PathBuf::from(raw);
        }
        self.bridge.current_workspace()
    }
}

/// 将 camelCase 别名或标准 kebab-case 频道名归一为 `ServiceChannels` 规范名。
pub fn canonical_service_name(raw: &str) -> &str {
    match raw {
        "file" | "fileService" => "file",
        "media-preview" | "mediaPreviewService" => "media-preview",
        "git" | "gitService" => "git",
        "git-checkpoint" | "gitCheckpointService" => "git-checkpoint",
        "managed-worktrees" | "managedWorktreeService" => "managed-worktrees",
        "system" | "systemService" => "system",
        "terminal" | "terminalService" => "terminal",
        "setting" | "settingService" => "setting",
        "onboarding-record" | "onboardingRecordService" => "onboarding-record",
        "credential" | "credentialService" => "credential",
        "broadcast" | "broadcastService" => "broadcast",
        "nibi-task" | "nibiTaskService" => "nibi-task",
        "window-controller" | "windowControllerService" => "window-controller",
        "app-control-navigation" | "appControlNavigationService" => "app-control-navigation",
        "nibi-agent" | "nibiAgentService" => "nibi-agent",
        "nibi-session" | "nibiSessionService" => "nibi-session",
        "project" | "projectService" => "project",
        "window-project" | "windowProjectService" => "window-project",
        "window-remote-projects" | "windowRemoteProjectService" => "window-remote-projects",
        "window-project-changes" | "windowProjectChangesService" => "window-project-changes",
        "task-groups" | "taskGroupService" => "task-groups",
        "remote-projects" | "remoteProjectService" => "remote-projects",
        "cua-permission" | "cuaPermissionService" => "cua-permission",
        "cua-pip-session" | "cuaPipSessionService" => "cua-pip-session",
        "conversation-share" | "conversationShareService" => "conversation-share",
        "project-sync" | "projectSyncService" => "project-sync",
        "bots" | "botsService" => "bots",
        "file-watcher" | "fileWatcherService" => "file-watcher",
        "oauth" | "oauthService" => "oauth",
        "provider-settings" | "providerSettingsService" => "provider-settings",
        "model-selection" | "modelSelectionService" => "model-selection",
        "provider-provisioning-target" | "providerProvisioningTargetService" => {
            "provider-provisioning-target"
        }
        "source-server-workspace" | "sourceServerWorkspaceService" => "source-server-workspace",
        "source-server-management" | "sourceServerManagementService" => "source-server-management",
        "usage-stats" | "usageStatsService" => "usage-stats",
        "client-config" | "clientConfigService" => "client-config",
        "client-scenes" | "clientScenesService" => "client-scenes",
        "cloud-content" | "cloudContentService" => "cloud-content",
        "marketing-touch" | "marketingTouchService" => "marketing-touch",
        "skills" | "skillsService" => "skills",
        "skill-sync" | "skillSyncService" => "skill-sync",
        "mcp-sync" | "mcpSyncService" => "mcp-sync",
        "plugin-sync" | "pluginSyncService" => "plugin-sync",
        "plugins" | "pluginsService" => "plugins",
        "plugin-management" | "pluginManagementService" => "plugin-management",
        "plugin-ui-bridge" | "pluginUiBridgeService" => "plugin-ui-bridge",
        "plugin-ui-sampling" | "pluginUiSamplingService" => "plugin-ui-sampling",
        "plugin-ui-app-tools" | "pluginUiAppToolsService" => "plugin-ui-app-tools",
        "subagents" | "subagentsService" => "subagents",
        "commands" | "commandsService" => "commands",
        "hooks" | "hooksService" => "hooks",
        "memory" | "memoryService" => "memory",
        "output-style" | "outputStyleService" => "output-style",
        "settings-sync" | "settingsSyncService" => "settings-sync",
        "feedback" | "feedbackService" => "feedback",
        "prompt-attachment-transfer" | "promptAttachmentTransferService" => {
            "prompt-attachment-transfer"
        }
        "gen-ui" | "genUiService" => "gen-ui",
        "storage" | "storageService" => "storage",
        "network" | "networkService" => "network",
        other => other,
    }
}

// ── Platform Domain Dispatch ─────────────────────────────────────────────────

pub fn dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if let Some(res) = providers::try_dispatch_platform(ctx, method)
        .or_else(|| updater_share::try_dispatch_platform(ctx, method))
        .or_else(|| worktree_remote::try_dispatch_platform(ctx, method))
        .or_else(|| bots_cua_browser::try_dispatch_platform(ctx, method))
        .or_else(|| plugins_ext::try_dispatch_platform(ctx, method))
    {
        return res;
    }

    match method {
        "window.drag" => {
            ctx.bridge.send_shell_command(ShellCommand::StartDrag);
            Ok(Value::Null)
        }
        "executeDesktopCommand" => {
            let cmd = ctx.arg_str(0).unwrap_or_default();
            dispatch_desktop_command(ctx, cmd)
        }
        "getDesktopWindowChromeState" => {
            let snap = ctx.bridge.chrome_snapshot();
            Ok(json!({
                "isMaximized": snap.is_maximized,
                "isTransforming": false,
                "macOSMajorVersion": Value::Null,
                "supportsNativeRoundedCorners": cfg!(target_os = "windows"),
            }))
        }
        "getDesktopZoomLevel" => {
            let snap = ctx.bridge.chrome_snapshot();
            Ok(json!({ "zoomLevel": snap.zoom_level }))
        }
        "setTitleBarTheme" => {
            let theme = ctx.arg_str(0).unwrap_or("system").to_owned();
            ctx.bridge
                .send_shell_command(ShellCommand::SetTitleBarTheme(theme));
            Ok(Value::Null)
        }
        "selectDirectory" => {
            let picked = rfd::FileDialog::new()
                .set_directory(ctx.bridge.current_workspace())
                .pick_folder();
            Ok(picked
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .unwrap_or(Value::Null))
        }
        "selectDirectories" => {
            let picked = rfd::FileDialog::new()
                .set_directory(ctx.bridge.current_workspace())
                .pick_folders()
                .unwrap_or_default();
            let list: Vec<Value> = picked
                .into_iter()
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .collect();
            Ok(Value::Array(list))
        }
        "selectFile" => {
            let picked = rfd::FileDialog::new()
                .set_directory(ctx.bridge.current_workspace())
                .pick_file();
            Ok(picked
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .unwrap_or(Value::Null))
        }
        "selectFiles" => {
            let picked = rfd::FileDialog::new()
                .set_directory(ctx.bridge.current_workspace())
                .pick_files()
                .unwrap_or_default();
            let list: Vec<Value> = picked
                .into_iter()
                .map(|p| Value::String(p.to_string_lossy().into_owned()))
                .collect();
            Ok(Value::Array(list))
        }
        "activateOrSetWorkspace" => {
            if let Some(raw) = ctx.arg_str(0) {
                let path = PathBuf::from(raw);
                if path.is_dir() {
                    ctx.bridge.set_current_workspace(path.clone());
                    let _ = crate::workspace::record_workspace_opened(&path);
                    return Ok(json!({ "activated": true }));
                }
            }
            Ok(json!({ "activated": false }))
        }
        "openExternal" => {
            let url = ctx
                .arg_str(0)
                .ok_or_else(|| RpcError::invalid_params("missing url"))?;
            open_external_url(url).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "openInFileManager" => {
            let Some(path) = ctx.arg_str(0).map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(json!({ "success": false, "error": "missing path" }));
            };
            match crate::platform::reveal_in_file_manager(Path::new(path)) {
                Ok(()) => Ok(json!({ "success": true })),
                Err(error) => Ok(json!({ "success": false, "error": error })),
            }
        }
        "openExternalFile" => {
            let Some(path) = ctx.arg_str(0).map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(json!({ "success": false, "error": "missing path" }));
            };
            match open_local_file_default_app(Path::new(path)) {
                Ok(()) => Ok(json!({ "success": true })),
                Err(error) => Ok(json!({ "success": false, "error": error })),
            }
        }
        "openInEditor" => {
            let editor_id = ctx.arg_str(0).unwrap_or("code");
            let path = ctx.arg_str(1).map(str::trim).unwrap_or_default();
            if path.is_empty() {
                return Ok(json!({ "success": false, "error": "missing path" }));
            }
            match launch_editor(editor_id, path) {
                Ok(()) => Ok(json!({ "success": true })),
                Err(error) => Ok(json!({ "success": false, "error": error })),
            }
        }
        "canOpenCommunity" => Ok(json!(true)),
        "exportLogs" => {
            let path = crate::logging::export_logs_now().map_err(RpcError::internal)?;
            let _ = crate::platform::reveal_in_file_manager(&path);
            Ok(json!({
                "success": true,
                "path": path.to_string_lossy(),
            }))
        }
        "getSystemLocale" => {
            let locale = crate::i18n::system_locale();
            Ok(Value::String(locale.key().to_owned()))
        }
        "setApplicationLocale" => {
            if let Some(raw) = ctx.arg_str(0) {
                let pref = crate::i18n::LocalePreference::from_key(raw)
                    .unwrap_or(crate::i18n::LocalePreference::System);
                let resolved = pref.to_locale().unwrap_or_else(crate::i18n::system_locale);
                let _ = crate::settings::update_locale(pref, resolved);
                ctx.bridge
                    .push_platform_event("applicationLocaleChanged", json!(resolved.key()));
            }
            Ok(Value::Null)
        }
        "setReplyLanguage" => {
            let lang = ctx.arg_str(0).map(str::trim).filter(|s| !s.is_empty());
            let _ = crate::settings::update_optional_string_field("replyLanguage", lang);
            ctx.bridge
                .push_platform_event("settingsChanged", load_settings_json());
            Ok(Value::Null)
        }
        "syncWindowTabs" => {
            if let Some(arr) = ctx.arg(0).and_then(Value::as_array) {
                let paths: Vec<String> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                *ctx.bridge
                    .window_tabs()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = paths;
            }
            Ok(Value::Null)
        }
        "syncWindowUnreadCount" => {
            let count = ctx.arg(0).and_then(Value::as_u64).unwrap_or(0) as usize;
            ctx.bridge
                .send_shell_command(ShellCommand::UpdateUnreadBadge(count));
            Ok(Value::Null)
        }
        "syncActiveTaskSession" => {
            let session_id = ctx.arg_str(0).map(str::to_owned);
            *ctx.bridge
                .active_task_session()
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = session_id;
            Ok(Value::Null)
        }
        "syncAppSettings" => {
            if let Some(obj) = ctx.arg(0).and_then(Value::as_object) {
                let fields: Vec<(&str, Option<Value>)> = obj
                    .iter()
                    .map(|(k, v)| (k.as_str(), Some(v.clone())))
                    .collect();
                let _ = crate::settings::update_fields(&fields);
                ctx.bridge
                    .push_platform_event("settingsChanged", load_settings_json());
            }
            Ok(Value::Null)
        }
        "getCloseToTrayCapability" => Ok(json!({
            "supported": cfg!(target_os = "windows"),
            "gnomeLikeWithoutTray": false,
        })),
        "getNibiStdioTapDevState" => Ok(json!({
            "enabled": false,
            "visible": false,
            "logDir": "",
            "statePath": "",
        })),
        "getDeviceId" => Ok(Value::String(ctx.bridge.device_id().to_owned())),
        "isDockerAvailable" => Ok(json!(command_exists("docker"))),
        "log" => {
            handle_platform_log(ctx);
            Ok(Value::Null)
        }
        "notifyRendererReady"
        | "syncTelemetryContext"
        | "reportTelemetryEvent"
        | "reportArmsCustomEvent"
        | "reportLocalTtftBatch"
        | "reportRendererActionTraceBatch"
        | "reportRendererHeapSample"
        | "setShortcutRecordingActive"
        | "notifyWebRemoteControlAuthStateChanged"
        | "registerOAuthState"
        | "completeOAuthFromWebview"
        | "setAuthWebviewTicket" => Ok(Value::Null),
        "getRendererActionTraceConfig" => Ok(json!({ "enabled": false })),
        _ => Ok(Value::Null),
    }
}

fn handle_platform_log(ctx: &RpcContext<'_>) {
    let level = ctx.arg_str(0).unwrap_or("info");
    let message = match ctx.arg(1) {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    };
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return;
    }
    match level.to_ascii_lowercase().as_str() {
        "error" => crate::logging::error("renderer", trimmed),
        "warn" | "warning" => crate::logging::warn("renderer", trimmed),
        "debug" | "trace" => crate::logging::debug("renderer", trimmed),
        _ => crate::logging::info("renderer", trimmed),
    }
}

pub fn dispatch_desktop_command(ctx: &RpcContext<'_>, command: &str) -> RpcResult {
    if let Some(res) = providers::try_dispatch_desktop_command(ctx, command)
        .or_else(|| updater_share::try_dispatch_desktop_command(ctx, command))
        .or_else(|| worktree_remote::try_dispatch_desktop_command(ctx, command))
        .or_else(|| bots_cua_browser::try_dispatch_desktop_command(ctx, command))
        .or_else(|| plugins_ext::try_dispatch_desktop_command(ctx, command))
    {
        return res;
    }

    match command {
        "minimizeWindow" => {
            ctx.bridge.send_shell_command(ShellCommand::Minimize);
            Ok(Value::Null)
        }
        "toggleMaximizeWindow" => {
            ctx.bridge.send_shell_command(ShellCommand::ToggleMaximize);
            Ok(Value::Null)
        }
        "toggleFullScreen" => {
            ctx.bridge
                .send_shell_command(ShellCommand::ToggleFullscreen);
            Ok(Value::Null)
        }
        "closeWindow" => {
            ctx.bridge.send_shell_command(ShellCommand::CloseWindow);
            Ok(Value::Null)
        }
        "resetWindowSize" => {
            ctx.bridge.send_shell_command(ShellCommand::ResetWindowSize);
            Ok(Value::Null)
        }
        "zoomIn" | "zoomOut" | "resetZoom" => {
            let current = ctx.bridge.chrome_snapshot().zoom_level;
            let next = match command {
                "zoomIn" => crate::window_state::next_zoom_level(current, 1),
                "zoomOut" => crate::window_state::next_zoom_level(current, -1),
                _ => 0,
            };
            let _ = crate::settings::update_field("desktopZoomLevel", Some(json!(next)));
            ctx.bridge.set_zoom_level(next);
            ctx.bridge.send_shell_command(ShellCommand::SetZoom(next));
            Ok(json!({ "zoomLevel": next }))
        }
        "toggleDevTools" => {
            ctx.bridge.send_shell_command(ShellCommand::ToggleDevTools);
            Ok(Value::Null)
        }
        "relaunchApp" | "restartAfterCrash" => {
            ctx.bridge.send_shell_command(ShellCommand::RelaunchApp);
            Ok(Value::Null)
        }
        "clearAllData" => {
            ctx.bridge.send_shell_command(ShellCommand::ClearAllData);
            Ok(Value::Null)
        }
        "exportLogs" => {
            let path = crate::logging::export_logs_now().map_err(RpcError::internal)?;
            let _ = crate::platform::reveal_in_file_manager(&path);
            Ok(json!({ "path": path.to_string_lossy() }))
        }
        "newTask" => {
            ctx.bridge.push_platform_event("newTask", Value::Null);
            Ok(Value::Null)
        }
        "openWorkspace" => {
            if let Some(picked) = rfd::FileDialog::new()
                .set_directory(ctx.bridge.current_workspace())
                .pick_folder()
            {
                ctx.bridge.set_current_workspace(picked.clone());
                let _ = crate::workspace::record_workspace_opened(&picked);
                ctx.bridge.push_platform_event(
                    "openWorkspacePath",
                    Value::String(picked.to_string_lossy().into_owned()),
                );
            }
            Ok(Value::Null)
        }
        "closeActiveContext" => {
            ctx.bridge
                .push_platform_event("closeActiveContextRequest", Value::Null);
            Ok(Value::Null)
        }
        "openFeedback" => {
            ctx.bridge
                .push_platform_event("openFeedbackDialog", Value::Null);
            Ok(Value::Null)
        }
        "showPreinstalledTools" => {
            ctx.bridge
                .push_platform_event("openPreinstalledToolsDialog", Value::Null);
            Ok(Value::Null)
        }
        "openCommunity" => {
            let _ = open_external_url("https://github.com/Ebonyhtx/nibi-client/discussions");
            Ok(Value::Null)
        }
        "openChangelog" => {
            let _ = open_external_url("https://github.com/Ebonyhtx/nibi-client/releases");
            Ok(Value::Null)
        }
        "showAbout" => Ok(about_info_json()),
        _ => Ok(Value::Null),
    }
}

pub(crate) fn about_info_json() -> Value {
    let info = crate::about::AboutInfo::current();
    json!({
        "version": info.version,
        "commit": info.commit,
        "buildTime": info.build_time,
        "environment": info.environment,
        "copyrightYear": info.copyright_year,
    })
}

// ── Service Domain Dispatch ──────────────────────────────────────────────────

pub fn dispatch_service(ctx: &RpcContext<'_>, raw_service: &str, method: &str) -> RpcResult {
    let service = canonical_service_name(raw_service);
    if let Some(res) = providers::try_dispatch_service(ctx, service, method)
        .or_else(|| updater_share::try_dispatch_service(ctx, service, method))
        .or_else(|| worktree_remote::try_dispatch_service(ctx, service, method))
        .or_else(|| bots_cua_browser::try_dispatch_service(ctx, service, method))
        .or_else(|| plugins_ext::try_dispatch_service(ctx, service, method))
    {
        return res;
    }

    match service {
        "setting" => dispatch_setting_service(ctx, method),
        "file" => dispatch_file_service(ctx, method),
        "media-preview" => dispatch_media_preview_service(ctx, method),
        "git" => dispatch_git_service(ctx, method),
        "terminal" => dispatch_terminal_service(ctx, method),
        "system" => dispatch_system_service(ctx, method),
        "project" | "window-project" => dispatch_project_service(ctx, method),
        "task-groups" => dispatch_task_groups_service(ctx, method),
        "nibi-agent" | "nibi-session" => dispatch_agent_service(ctx, method),
        "nibi-task" | "window-controller" => dispatch_task_controller_service(ctx, method),
        "broadcast" => dispatch_broadcast_service(ctx, method),
        "usage-stats" => dispatch_usage_stats_service(ctx, method),
        "oauth" => dispatch_oauth_service(ctx, method),
        "client-config" => Ok(json!({
            "fetchedAt": now_millis(),
            "configs": {},
        })),
        "client-scenes" => Ok(json!({ "scenes": [] })),
        "cloud-content" => Ok(json!({ "items": [] })),
        "marketing-touch" => Ok(json!({ "touches": [] })),
        _ => Ok(Value::Null),
    }
}

pub(crate) fn load_settings_json() -> Value {
    let mut base = crate::settings::raw_json().unwrap_or_else(|| json!({}));
    let parsed = crate::settings::load_settings();
    if let Some(obj) = base.as_object_mut() {
        obj.entry("uiLocale")
            .or_insert_with(|| Value::String(parsed.locale.key().to_owned()));
        obj.entry("uiLocalePreference")
            .or_insert_with(|| Value::String(parsed.locale_preference.key().to_owned()));
        obj.entry("memoryEnabled")
            .or_insert_with(|| json!(parsed.memory_enabled));
        obj.entry("askAutoResolution")
            .or_insert_with(|| json!(parsed.ask_auto_resolution));
        obj.entry("nativeSearch")
            .or_insert_with(|| json!(parsed.native_search));
        obj.entry("toolSearchMode")
            .or_insert_with(|| Value::String(parsed.tool_search_mode.clone()));
        obj.entry("dynamicWorkflowMode")
            .or_insert_with(|| Value::String(parsed.dynamic_workflow_mode.clone()));
        obj.entry("taskNotificationEnabled")
            .or_insert_with(|| json!(parsed.task_notification_enabled));
        obj.entry("taskNotificationSoundEnabled")
            .or_insert_with(|| json!(parsed.task_notification_sound_enabled));
        obj.entry("closeToTrayOnWindows")
            .or_insert_with(|| json!(parsed.close_to_tray_on_windows));
        obj.entry("keepAwakeWhileRunning")
            .or_insert_with(|| json!(parsed.keep_awake_while_running));
        obj.entry("messageStreamShowReasoning")
            .or_insert_with(|| json!(parsed.message_stream_show_reasoning));
        obj.entry("messageStreamShowTodos")
            .or_insert_with(|| json!(parsed.message_stream_show_todos));
        obj.entry("toolGroupingExploreEnabled")
            .or_insert_with(|| json!(parsed.tool_grouping_explore_enabled));
        obj.entry("toolGroupingTerminalEnabled")
            .or_insert_with(|| json!(parsed.tool_grouping_terminal_enabled));
        obj.entry("toolGroupingChangesEnabled")
            .or_insert_with(|| json!(parsed.tool_grouping_changes_enabled));
    }
    base
}

fn dispatch_setting_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "get" => Ok(load_settings_json()),
        "update" => {
            if let Some(patch) = ctx.arg(0).and_then(Value::as_object) {
                let fields: Vec<(&str, Option<Value>)> = patch
                    .iter()
                    .map(|(k, v)| {
                        let val = if v.is_null() { None } else { Some(v.clone()) };
                        (k.as_str(), val)
                    })
                    .collect();
                crate::settings::update_fields(&fields).map_err(RpcError::internal)?;
                ctx.bridge
                    .push_platform_event("settingsChanged", load_settings_json());
            }
            Ok(Value::Null)
        }
        "updateDataBaseDir" => {
            let next = ctx.arg_str(0);
            crate::settings::update_optional_string_field("dataBaseDir", next)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

fn workspace_files_cache() -> &'static Mutex<WorkspaceFilesCache> {
    static CACHE: OnceLock<Mutex<WorkspaceFilesCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn invalidate_workspace_files_cache(root: &Path) {
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut cache = workspace_files_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache.remove(&key);
    cache.remove(root);
}

fn escape_workspace_entry_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out
}

fn build_packed_workspace_files(root: &Path) -> String {
    let entries = crate::files::scan_workspace_files(root, WORKSPACE_FILE_LIST_LIMIT);
    let mut packed = String::new();
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            packed.push('\n');
        }
        packed.push_str(if entry.is_dir { "directory" } else { "file" });
        packed.push('\t');
        packed.push_str(&escape_workspace_entry_field(&entry.relative));
    }
    packed
}

fn get_or_build_packed_workspace_files(root: &Path) -> String {
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let now = Instant::now();
    {
        let cache = workspace_files_cache()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((built_at, packed)) = cache.get(&key)
            && now.saturating_duration_since(*built_at) < WORKSPACE_FILES_CACHE_TTL
        {
            return packed.clone();
        }
    }
    let packed = build_packed_workspace_files(&key);
    let mut cache = workspace_files_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if cache.len() >= WORKSPACE_FILES_CACHE_MAX_ENTRIES
        && let Some(oldest_key) = cache
            .iter()
            .min_by_key(|(_, (built_at, _))| *built_at)
            .map(|(path, _)| path.clone())
    {
        cache.remove(&oldest_key);
    }
    cache.insert(key, (now, packed.clone()));
    packed
}

fn format_ignore_section(start_marker: &str, end_marker: &str, body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        format!("{start_marker}\n{end_marker}")
    } else {
        format!("{start_marker}\n{trimmed}\n{end_marker}")
    }
}

fn replace_or_insert_ignore_section(
    existing: &str,
    start_marker: &str,
    end_marker: &str,
    body: &str,
    prepend: bool,
) -> String {
    let block = format_ignore_section(start_marker, end_marker, body);
    if let Some(start_idx) = existing.find(start_marker)
        && let Some(rel_end) = existing[start_idx..].find(end_marker)
    {
        let end_idx = start_idx + rel_end + end_marker.len();
        let mut out = String::with_capacity(existing.len() + block.len());
        out.push_str(&existing[..start_idx]);
        out.push_str(&block);
        out.push_str(&existing[end_idx..]);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        return out;
    }
    let trimmed = existing.trim();
    if trimmed.is_empty() {
        return format!("{block}\n");
    }
    if prepend {
        format!("{block}\n\n{trimmed}\n")
    } else {
        format!("{trimmed}\n\n{block}\n")
    }
}

fn build_default_nibiignore_template(root: &Path) -> String {
    let defaults = format_ignore_section(
        NIBIIGNORE_DEFAULTS_START,
        NIBIIGNORE_DEFAULTS_END,
        DEFAULT_NIBIIGNORE_RULES,
    );
    let gitignore_body = std::fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
    let gitignore_section = format_ignore_section(
        NIBIIGNORE_GITIGNORE_START,
        NIBIIGNORE_GITIGNORE_END,
        &gitignore_body,
    );
    format!("{defaults}\n\n{gitignore_section}\n")
}

fn apply_nibiignore_transform(root: &Path, transform: &str) -> String {
    let existing = std::fs::read_to_string(root.join(".nibiignore"))
        .unwrap_or_else(|_| build_default_nibiignore_template(root));
    match transform {
        "sync-gitignore" => {
            let gitignore_body =
                std::fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
            replace_or_insert_ignore_section(
                &existing,
                NIBIIGNORE_GITIGNORE_START,
                NIBIIGNORE_GITIGNORE_END,
                &gitignore_body,
                false,
            )
        }
        _ => replace_or_insert_ignore_section(
            &existing,
            NIBIIGNORE_DEFAULTS_START,
            NIBIIGNORE_DEFAULTS_END,
            DEFAULT_NIBIIGNORE_RULES,
            true,
        ),
    }
}

fn dispatch_file_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    match method {
        "readdir" => {
            let dir_str = ctx.param_str("path").unwrap_or_default();
            let dir = if dir_str.is_empty() {
                ws.clone()
            } else {
                PathBuf::from(dir_str)
            };
            let include_hidden = ctx.param_bool("includeHidden").unwrap_or(false);
            let entries = read_dir_entries(&dir, include_hidden).map_err(RpcError::internal)?;
            Ok(Value::Array(entries))
        }
        "stat" => {
            let path_str = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let path = Path::new(path_str);
            let meta = std::fs::metadata(path).map_err(|e| RpcError::internal(e.to_string()))?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            Ok(json!({
                "path": path_str,
                "name": path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                "type": if meta.is_dir() { "directory" } else { "file" },
                "isDirectory": meta.is_dir(),
                "isFile": meta.is_file(),
                "size": meta.len(),
                "mtimeMs": mtime,
            }))
        }
        "checkFilesExist" => {
            let paths = extract_string_array_param(ctx, "paths");
            let out: Vec<Value> = paths
                .iter()
                .map(|p| json!({ "path": p, "exists": Path::new(p).exists() }))
                .collect();
            Ok(Value::Array(out))
        }
        "resolvePath" => {
            let raw = ctx.param_str("path").unwrap_or_default();
            let resolved = std::fs::canonicalize(raw)
                .unwrap_or_else(|_| PathBuf::from(raw))
                .to_string_lossy()
                .into_owned();
            Ok(Value::String(resolved))
        }
        "ensureConversationWorkspace" => {
            let path = crate::workspace::default_conversation_workspace()
                .unwrap_or_else(|| ctx.bridge.current_workspace());
            let created = !path.exists();
            let _ = std::fs::create_dir_all(&path);
            Ok(json!({
                "path": path.to_string_lossy(),
                "created": created,
                "workspacePurpose": "conversation",
            }))
        }
        "createDefaultWorkspace" => {
            let path = crate::workspace::default_conversation_workspace()
                .unwrap_or_else(|| ctx.bridge.current_workspace());
            let _ = std::fs::create_dir_all(&path);
            Ok(json!({ "path": path.to_string_lossy() }))
        }
        "createScratchWorkspace" => {
            let name = ctx.param_str("name").unwrap_or("scratch");
            let base = crate::workspace::default_conversation_workspace()
                .unwrap_or_else(|| ctx.bridge.current_workspace());
            let safe: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            let path = base.join(safe);
            let _ = std::fs::create_dir_all(&path);
            Ok(json!({ "path": path.to_string_lossy() }))
        }
        "readTextFile" => {
            let path_str = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let offset = ctx.param_u64("offset").unwrap_or(0) as usize;
            let length = ctx.param_u64("length").unwrap_or(512 * 1024) as usize;
            let bytes = std::fs::read(path_str).map_err(|e| RpcError::internal(e.to_string()))?;
            let total = bytes.len();
            let start = offset.min(total);
            let end = start.saturating_add(length).min(total);
            let slice = &bytes[start..end];
            let content = String::from_utf8_lossy(slice).into_owned();
            Ok(json!({
                "path": path_str,
                "content": content,
                "truncated": end < total,
                "totalBytes": total,
                "offset": start,
                "bytesRead": slice.len(),
                "isBinary": slice.contains(&0),
            }))
        }
        "readMediaPreview" | "readBinaryPreview" => {
            let path_str = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let max_bytes = ctx.param_u64("maxBytes").unwrap_or(8 * 1024 * 1024) as usize;
            let bytes = std::fs::read(path_str).map_err(|e| RpcError::internal(e.to_string()))?;
            let truncated = bytes.len() > max_bytes;
            let take = bytes.len().min(max_bytes);
            let mime = crate::embedded_assets::mime_for_path(path_str);
            Ok(json!({
                "path": path_str,
                "mediaType": mime,
                "mimeType": mime,
                "dataBase64": BASE64_STANDARD.encode(&bytes[..take]),
                "size": bytes.len(),
                "totalBytes": bytes.len(),
                "truncated": truncated,
            }))
        }
        "readFileRange" => {
            let path_str = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let offset = ctx.param_u64("offset").unwrap_or(0) as usize;
            let length = ctx.param_u64("length").unwrap_or(64 * 1024) as usize;
            let bytes = std::fs::read(path_str).map_err(|e| RpcError::internal(e.to_string()))?;
            let start = offset.min(bytes.len());
            let end = start.saturating_add(length).min(bytes.len());
            Ok(json!({
                "__nibiBytesBase64": BASE64_STANDARD.encode(&bytes[start..end]),
            }))
        }
        "searchWorkspaceFiles" => {
            let root = ctx
                .param_str("rootPath")
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let query = ctx.param_str("query").unwrap_or_default();
            let limit = ctx.param_u64("limit").unwrap_or(100) as usize;
            let hits = crate::files::search_workspace_files(&root, query, limit);
            let items: Vec<Value> = hits
                .into_iter()
                .map(|hit| {
                    let abs = root.join(&hit.relative);
                    json!({
                        "path": abs.to_string_lossy(),
                        "relativePath": hit.relative,
                        "name": abs.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                        "type": if hit.is_dir { "directory" } else { "file" },
                        "isDirectory": hit.is_dir,
                    })
                })
                .collect();
            Ok(Value::Array(items))
        }
        "listWorkspaceFilesLength" => {
            let root = ctx
                .param_str("rootPath")
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let packed = get_or_build_packed_workspace_files(&root);
            Ok(json!(packed.encode_utf16().count()))
        }
        "listWorkspaceFilesRange" => {
            let root = ctx
                .param_str("rootPath")
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let offset = ctx.param_u64("offset").unwrap_or(0) as usize;
            let length = ctx.param_u64("length").unwrap_or(4_000_000) as usize;
            let packed = get_or_build_packed_workspace_files(&root);
            let units: Vec<u16> = packed.encode_utf16().skip(offset).take(length).collect();
            Ok(Value::String(String::from_utf16_lossy(&units)))
        }
        "readWorkspaceFileSearchIgnore" => {
            let root = ctx.param_str("rootPath").map(PathBuf::from).unwrap_or(ws);
            let file = root.join(".nibiignore");
            if let Ok(content) = std::fs::read_to_string(&file) {
                Ok(json!({ "content": content, "source": "file" }))
            } else {
                Ok(json!({
                    "content": build_default_nibiignore_template(&root),
                    "source": "template",
                }))
            }
        }
        "applyWorkspaceFileSearchIgnoreTransform" => {
            let root = ctx.param_str("rootPath").map(PathBuf::from).unwrap_or(ws);
            let transform = ctx.param_str("transform").unwrap_or("reset-defaults");
            let content = apply_nibiignore_transform(&root, transform);
            Ok(json!({ "content": content }))
        }
        "writeWorkspaceFileSearchIgnore" => {
            let root = ctx.param_str("rootPath").map(PathBuf::from).unwrap_or(ws);
            let content = ctx
                .arg(0)
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            std::fs::write(root.join(".nibiignore"), content)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            invalidate_workspace_files_cache(&root);
            Ok(Value::Null)
        }
        "readDesignSourceFile" => {
            let workspace_path = ctx
                .param_str("workspacePath")
                .map(PathBuf::from)
                .unwrap_or(ws);
            let path = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let content =
                crate::browser_design::read_design_source_file(&workspace_path, Path::new(path))
                    .map_err(RpcError::internal)?;
            Ok(json!({ "content": content }))
        }
        "writeDesignSourceFile" => {
            let workspace_path = ctx
                .param_str("workspacePath")
                .map(PathBuf::from)
                .unwrap_or(ws);
            let path = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let expected = ctx.param_str("expectedContent").unwrap_or_default();
            let content = ctx.param_str("content").unwrap_or_default();
            let written = crate::browser_design::write_design_source_file(
                &workspace_path,
                Path::new(path),
                expected,
                content,
            )
            .map_err(RpcError::internal)?;
            Ok(json!({ "written": written }))
        }
        _ => Ok(Value::Null),
    }
}

fn read_dir_entries(dir: &Path, include_hidden: bool) -> Result<Vec<Value>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("读取目录失败：{e}"))?;
    let mut rows = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !include_hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let size = meta.as_ref().map_or(0, |m| m.len());
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        rows.push((
            !is_dir,
            name.to_ascii_lowercase(),
            json!({
                "name": name,
                "path": path.to_string_lossy(),
                "type": if is_dir { "directory" } else { "file" },
                "isSymbolicLink": false,
                "isDirectory": is_dir,
                "size": size,
                "mtimeMs": mtime,
            }),
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(rows.into_iter().map(|(_, _, val)| val).collect())
}

fn dispatch_media_preview_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let path = ctx
        .param_str("path")
        .or_else(|| ctx.arg_str(0))
        .unwrap_or_default();
    let encoded_path = percent_encode_query_value(path);
    let url = format!(
        "{}/media?path={}&token={}",
        ctx.bridge.media_origin(),
        encoded_path,
        ctx.bridge.token()
    );
    match method {
        "prepare" | "prepareLocalMediaPreview" | "getPreviewUrl" => Ok(json!({
            "url": url,
            "mimeType": crate::embedded_assets::mime_for_path(path),
        })),
        _ => Ok(json!({ "url": url })),
    }
}

fn normalize_path_key(raw: &str) -> String {
    raw.replace('\\', "/").trim_end_matches('/').to_owned()
}

fn path_matches_ignored(norm: &str, ignored: &str) -> bool {
    norm == ignored
        || norm
            .strip_prefix(ignored)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn any_path_matches_ignored(ignored_list: &[String], norm: &str) -> bool {
    ignored_list
        .iter()
        .any(|ignored| path_matches_ignored(norm, ignored))
}

fn collect_git_ignored_paths(ws: &Path, requested_paths: &[String]) -> Vec<String> {
    let args = ["status", "--ignored", "--porcelain"];
    let Ok(output) = crate::git::run_git_with_env(ws, &args, &[]) else {
        return Vec::new();
    };
    let repo_root = crate::git::resolve_repository(ws)
        .map(|repo| repo.repo_root)
        .unwrap_or_else(|_| ws.to_path_buf());

    let mut ignored_rel = Vec::new();
    let mut ignored_abs = Vec::new();
    for line in output.lines() {
        let Some(rest) = line.strip_prefix("!! ") else {
            continue;
        };
        let cleaned = rest.trim().trim_matches('"');
        if cleaned.is_empty() {
            continue;
        }
        let rel = normalize_path_key(cleaned);
        if rel.is_empty() {
            continue;
        }
        let abs = normalize_path_key(&repo_root.join(&rel).to_string_lossy());
        ignored_rel.push(rel);
        ignored_abs.push(abs);
    }

    if requested_paths.is_empty() {
        return ignored_rel;
    }

    let mut matched = Vec::new();
    for candidate in requested_paths {
        let norm = normalize_path_key(candidate);
        if any_path_matches_ignored(&ignored_abs, &norm)
            || any_path_matches_ignored(&ignored_rel, &norm)
        {
            matched.push(candidate.clone());
        }
    }
    matched
}

fn dispatch_git_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    match method {
        "getRepositorySummary" => Ok(build_git_repository_summary(&ws)),
        "getWorkspaceRepositoryInfo" => {
            let is_repo = crate::git::load_status(&ws).is_ok();
            Ok(json!({
                "workspacePath": ws.to_string_lossy(),
                "kind": if is_repo { "main-tree" } else { "not-repository" },
                "isGitAvailable": true,
            }))
        }
        "getLocalBranches" => {
            let status = crate::git::load_status(&ws).unwrap_or_default();
            let branches = crate::git::load_branches(&ws).unwrap_or_default();
            let current = branches.iter().find(|b| b.current).map(|b| b.name.clone());
            let items: Vec<Value> = branches
                .into_iter()
                .map(|b| {
                    json!({
                        "name": b.name,
                        "isCurrent": b.current,
                        "upstreamName": Value::Null,
                        "commitHash": Value::Null,
                        "commitTimestampMs": Value::Null,
                    })
                })
                .collect();
            Ok(json!({
                "headRefType": if status.detached { "detached" } else { "branch" },
                "currentBranchName": current,
                "branches": items,
            }))
        }
        "getCommitGraph" => {
            let max_count = ctx
                .param_u64("maxCount")
                .or_else(|| ctx.param_u64("limit"))
                .unwrap_or(60) as usize;
            let skip = ctx.param_u64("skip").unwrap_or(0) as usize;
            let (commits, has_more) =
                crate::git::load_commit_graph(&ws, max_count, skip).unwrap_or_default();
            let list: Vec<Value> = commits
                .into_iter()
                .map(|c| {
                    let refs: Vec<Value> = c
                        .refs
                        .into_iter()
                        .map(|r| {
                            let kind = match r.kind {
                                crate::git::GitRefKind::Branch => "branch",
                                crate::git::GitRefKind::Remote => "remote",
                                crate::git::GitRefKind::Tag => "tag",
                                crate::git::GitRefKind::Head => "head",
                            };
                            json!({ "name": r.name, "kind": kind })
                        })
                        .collect();
                    json!({
                        "hash": c.hash,
                        "parents": c.parents,
                        "refs": refs,
                        "subject": c.subject,
                        "authorName": c.author_name,
                        "authoredAtMs": c.authored_at_ms,
                    })
                })
                .collect();
            Ok(json!({ "commits": list, "hasMore": has_more }))
        }
        "getChanges" => {
            let source_id = ctx.param_str("sourceId");
            Ok(Value::Array(build_git_file_changes(&ws, source_id)))
        }
        "getIgnoredPaths" => {
            let requested = extract_string_array_param(ctx, "paths");
            Ok(json!(collect_git_ignored_paths(&ws, &requested)))
        }
        "getDiff" => {
            let path = ctx.param_str("path").unwrap_or_default();
            let staged = ctx
                .param_bool("staged")
                .unwrap_or_else(|| ctx.param_str("sourceId") == Some("staged"));
            let status = crate::git::load_status(&ws).unwrap_or_default();
            let change = status
                .changes
                .into_iter()
                .find(|c| c.path == path)
                .unwrap_or(crate::git::GitChange {
                    path: path.to_owned(),
                    orig_path: None,
                    index_status: if staged { 'M' } else { ' ' },
                    worktree_status: if staged { ' ' } else { 'M' },
                    staged,
                    unstaged: !staged,
                    untracked: false,
                    conflict: false,
                });
            let patch = crate::git::load_diff(&ws, &change, staged).unwrap_or_default();
            let availability = if patch.trim().is_empty() {
                "unavailable"
            } else {
                "patch"
            };
            Ok(json!({
                "path": path,
                "availability": availability,
                "patch": if patch.trim().is_empty() { Value::Null } else { Value::String(patch) },
                "beforeContent": Value::Null,
                "afterContent": Value::Null,
            }))
        }
        "getBranchComparison" => Ok(build_git_branch_comparison(&ws)),
        "stagePaths" => {
            let paths = extract_string_array_param(ctx, "paths");
            if paths.is_empty() {
                crate::git::stage_all(&ws).map_err(RpcError::internal)?;
            } else {
                for path in paths {
                    let change = synthetic_git_change(path, false);
                    crate::git::stage(&ws, &change).map_err(RpcError::internal)?;
                }
            }
            Ok(Value::Null)
        }
        "unstagePaths" => {
            let paths = extract_string_array_param(ctx, "paths");
            if paths.is_empty() {
                crate::git::unstage_all(&ws).map_err(RpcError::internal)?;
            } else {
                for path in paths {
                    let change = synthetic_git_change(path, true);
                    crate::git::unstage(&ws, &change).map_err(RpcError::internal)?;
                }
            }
            Ok(Value::Null)
        }
        "discardPaths" => {
            let paths = extract_string_array_param(ctx, "paths");
            let staged = ctx.param_bool("staged").unwrap_or(false);
            let status = crate::git::load_status(&ws).unwrap_or_default();
            let repo_root = crate::git::resolve_repository(&ws)
                .map(|r| r.repo_root)
                .unwrap_or_else(|_| ws.clone());
            for path in paths {
                let norm = normalize_path_key(&path);
                let matched = status
                    .changes
                    .iter()
                    .find(|c| c.path == path || normalize_path_key(&c.path) == norm)
                    .cloned();
                let change = matched.unwrap_or_else(|| {
                    let is_tracked = crate::git::run_git_with_env(
                        &repo_root,
                        &["ls-files", "--error-unmatch", "--", &norm],
                        &[],
                    )
                    .is_ok();
                    let mut synthetic = synthetic_git_change(norm.clone(), staged);
                    synthetic.untracked = !is_tracked;
                    synthetic
                });
                if change.untracked && !staged {
                    let target = repo_root.join(&change.path);
                    if std::fs::symlink_metadata(&target).is_ok() {
                        crate::files::delete_path(&target, &repo_root)
                            .map_err(RpcError::internal)?;
                    } else {
                        let _ = crate::git::run_git_with_env(
                            &repo_root,
                            &["clean", "-fd", "--", &change.path],
                            &[],
                        );
                    }
                } else {
                    crate::git::discard(&repo_root, &change, staged).map_err(RpcError::internal)?;
                }
            }
            Ok(Value::Null)
        }
        "generateCommitMessage" => handle_git_generate_commit_message(ctx, &ws),
        "commit" => {
            let message = ctx
                .param_str("message")
                .ok_or_else(|| RpcError::invalid_params("missing commit message"))?;
            let summary = crate::git::commit(&ws, message).map_err(RpcError::internal)?;
            Ok(json!({
                "commitHash": summary,
                "summary": build_git_repository_summary(&ws),
            }))
        }
        "push" => {
            let _output = crate::git::push(&ws).map_err(RpcError::internal)?;
            let summary = build_git_repository_summary(&ws);
            Ok(json!({
                "branchName": summary["branchName"],
                "trackingBranchName": summary["trackingBranchName"],
                "remoteName": "origin",
                "setUpstream": false,
                "summary": summary,
            }))
        }
        "switchBranch" => {
            let branch = ctx
                .param_str("targetBranchName")
                .or_else(|| ctx.param_str("branch"))
                .or_else(|| ctx.param_str("name"))
                .ok_or_else(|| RpcError::invalid_params("missing branch"))?;
            let _msg = crate::git::checkout_branch(&ws, branch).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "action": "switch",
                "branchName": branch,
                "didChange": true,
                "created": false,
                "summary": build_git_repository_summary(&ws),
                "issues": [],
            }))
        }
        "createBranchAndSwitch" => {
            let branch = ctx
                .param_str("branchName")
                .or_else(|| ctx.param_str("branch"))
                .or_else(|| ctx.param_str("name"))
                .ok_or_else(|| RpcError::invalid_params("missing branch"))?;
            let _msg = crate::git::create_branch(&ws, branch).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "action": "create-and-switch",
                "branchName": branch,
                "didChange": true,
                "created": true,
                "summary": build_git_repository_summary(&ws),
                "issues": [],
            }))
        }
        "refresh" => {
            let include_comparison = ctx.param_bool("includeBranchComparison").unwrap_or(false);
            Ok(json!({
                "summary": build_git_repository_summary(&ws),
                "identity": build_git_identity_json(&ws, ctx.bridge.snapshot_mode()),
                "unstagedChanges": build_git_file_changes(&ws, Some("unstaged")),
                "stagedChanges": build_git_file_changes(&ws, Some("staged")),
                "branchComparison": if include_comparison {
                    build_git_branch_comparison(&ws)
                } else {
                    Value::Null
                },
            }))
        }
        "getIdentity" => Ok(build_git_identity_json(&ws, ctx.bridge.snapshot_mode())),
        "listManagedWorktrees" => worktree_remote::list_managed_worktrees_for_git(ctx),
        _ => Ok(Value::Null),
    }
}

fn read_git_config_field(ws: &Path, key: &str) -> Option<(String, String)> {
    let scope_args = ["config", "--show-scope", "--get", key];
    if let Ok(output) = crate::git::run_git_with_env(ws, &scope_args, &[]) {
        let line = output.lines().next().unwrap_or_default().trim();
        if let Some((scope, value)) = line.split_once('\t') {
            let value = value.trim();
            if !value.is_empty() {
                return Some((value.to_owned(), scope.trim().to_owned()));
            }
        }
    }
    if let Ok(output) = crate::git::run_git_with_env(ws, &["config", "--get", key], &[]) {
        let value = output.trim();
        if !value.is_empty() {
            return Some((value.to_owned(), "local".to_owned()));
        }
    }
    None
}

fn handle_git_generate_commit_message(ctx: &RpcContext<'_>, ws: &Path) -> RpcResult {
    let include_unstaged = ctx.param_bool("includeUnstaged").unwrap_or(false);
    let status = crate::git::load_status(ws).unwrap_or_default();
    let mut diff = crate::git::staged_diff_for_prompt(ws).unwrap_or_default();
    if diff.trim().is_empty() && include_unstaged {
        let unstaged_diff =
            crate::git::run_git_with_env(ws, &["diff", "--no-color", "--no-ext-diff"], &[])
                .unwrap_or_default();
        diff = unstaged_diff.chars().take(12_000).collect();
    }

    let mut changed_paths: Vec<&str> = status
        .changes
        .iter()
        .filter(|c| c.staged || include_unstaged)
        .map(|c| c.path.as_str())
        .collect();
    if changed_paths.is_empty() {
        changed_paths = status.changes.iter().map(|c| c.path.as_str()).collect();
    }

    // 优先使用已连接的内核与用户已配置的默认模型生成提交信息（绝不冷启动内核）。
    let connected_kernel = ctx
        .bridge
        .host()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .kernel()
        .cloned();
    if let Some(kernel) = connected_kernel
        && (!diff.trim().is_empty() || !changed_paths.is_empty())
        && let Some((provider_id, model_id, reasoning)) = preferred_model_selection_from_settings()
    {
        let file_list = changed_paths
            .iter()
            .take(25)
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Write a concise single-line Conventional Commits message (<=72 chars) for these changes. \
             Return only the commit subject line without quotes or markdown.\n\n\
             Changed files:\n{file_list}\n\nDiff:\n{diff}"
        );
        let op_id = format!("git-commit-msg-{}", now_millis());
        let session_id = ctx
            .arg(0)
            .and_then(|v| v.get("conversationContext"))
            .and_then(|c| c.get("sessionId"))
            .and_then(Value::as_str);
        if let Ok(raw) = kernel.generate_text(
            ws,
            (&provider_id, &model_id, reasoning.as_deref()),
            &prompt,
            "git-commit-message",
            &op_id,
            session_id,
        ) {
            let cleaned = crate::git::clean_generated_commit_message(&raw);
            if !cleaned.is_empty() {
                return Ok(json!({
                    "message": cleaned,
                    "providerId": provider_id,
                    "model": model_id,
                }));
            }
        }
    }

    let message = summarize_git_changes_commit_message(&status, include_unstaged);
    Ok(json!({
        "message": message,
        "providerId": "local",
        "model": "git-diff-summary",
    }))
}

fn preferred_model_selection_from_settings() -> Option<(String, String, Option<String>)> {
    let settings = crate::settings::raw_json()?;
    let sel = settings
        .get("defaultModelSelection")
        .or_else(|| settings.get("preferredModelSelection"))
        .or_else(|| settings.get("modelSelection"))?;
    let provider_id = sel
        .get("providerId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let model_id = sel
        .get("modelId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let reasoning = sel
        .get("options")
        .and_then(|o| o.get("reasoningLevel"))
        .or_else(|| sel.get("reasoningLevel"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((provider_id, model_id, reasoning))
}

fn summarize_git_changes_commit_message(
    status: &crate::git::GitStatus,
    include_unstaged: bool,
) -> String {
    let mut relevant: Vec<&crate::git::GitChange> = status
        .changes
        .iter()
        .filter(|c| c.staged || include_unstaged)
        .collect();
    if relevant.is_empty() {
        relevant = status.changes.iter().collect();
    }
    if relevant.is_empty() {
        return "chore: update workspace".to_owned();
    }
    let all_docs = relevant.iter().all(|c| {
        let lower = c.path.to_ascii_lowercase();
        lower.ends_with(".md") || lower.starts_with("docs/")
    });
    let all_tests = relevant.iter().all(|c| {
        let lower = c.path.to_ascii_lowercase();
        lower.contains("test") || lower.contains("spec")
    });
    let all_added = relevant
        .iter()
        .all(|c| c.untracked || c.index_status == 'A');
    let prefix = if all_docs {
        "docs"
    } else if all_tests {
        "test"
    } else if all_added {
        "feat"
    } else {
        "chore"
    };

    if relevant.len() == 1 {
        let file = relevant[0].path.as_str();
        let verb = if relevant[0].untracked || relevant[0].index_status == 'A' {
            "add"
        } else if relevant[0].index_status == 'D' || relevant[0].worktree_status == 'D' {
            "remove"
        } else {
            "update"
        };
        return crate::git::clean_generated_commit_message(&format!("{prefix}: {verb} {file}"));
    }

    let names: Vec<&str> = relevant
        .iter()
        .take(3)
        .map(|c| c.path.rsplit('/').next().unwrap_or(c.path.as_str()))
        .collect();
    let suffix = if relevant.len() > 3 {
        format!(" and {} more", relevant.len() - 3)
    } else {
        String::new()
    };
    crate::git::clean_generated_commit_message(&format!(
        "{prefix}: update {}{suffix}",
        names.join(", ")
    ))
}

fn build_git_identity_json(ws: &Path, snapshot_mode: bool) -> Value {
    if snapshot_mode {
        return json!({
            "userName": "NIBI Snapshot",
            "userEmail": "snapshot@nibi.local",
            "nameSource": "local",
            "emailSource": "local",
            "scopeLabel": Value::Null,
        });
    }
    let name_entry = read_git_config_field(ws, "user.name");
    let email_entry = read_git_config_field(ws, "user.email");
    let (user_name, name_source) = match name_entry {
        Some((value, source)) => (Value::String(value), Some(source)),
        None => (Value::Null, None),
    };
    let (user_email, email_source) = match email_entry {
        Some((value, source)) => (Value::String(value), Some(source)),
        None => (Value::Null, None),
    };
    let scope_label = match (&name_source, &email_source) {
        (Some(ns), Some(es)) if ns == es => Value::String(ns.clone()),
        _ => Value::Null,
    };
    json!({
        "userName": user_name,
        "userEmail": user_email,
        "nameSource": name_source.map(Value::String).unwrap_or(Value::Null),
        "emailSource": email_source.map(Value::String).unwrap_or(Value::Null),
        "scopeLabel": scope_label,
    })
}

fn build_git_repository_summary(ws: &Path) -> Value {
    let ws_str = ws.to_string_lossy().into_owned();
    match crate::git::load_status(ws) {
        Ok(status) => {
            let repo = crate::git::resolve_repository(ws).ok();
            let repo_root = repo
                .as_ref()
                .map(|r| r.repo_root.to_string_lossy().into_owned())
                .unwrap_or_else(|| ws_str.clone());
            let ws_in_repo = repo
                .as_ref()
                .map(|r| r.workspace_in_repo_path.clone())
                .unwrap_or_else(|| ".".to_owned());
            json!({
                "workspacePath": ws_str,
                "repoRoot": repo_root,
                "workspaceInRepoPath": ws_in_repo,
                "autoRefreshWatchPaths": [],
                "branchName": status.branch,
                "trackingBranchName": status.upstream,
                "headRefType": if status.detached { "detached" } else { "branch" },
                "ahead": status.ahead,
                "behind": status.behind,
                "isDirty": !status.changes.is_empty(),
                "isGitAvailable": true,
                "isRepository": true,
            })
        }
        Err(_) => json!({
            "workspacePath": ws_str,
            "repoRoot": ws_str,
            "workspaceInRepoPath": ".",
            "autoRefreshWatchPaths": [],
            "branchName": Value::Null,
            "trackingBranchName": Value::Null,
            "headRefType": "branch",
            "ahead": 0,
            "behind": 0,
            "isDirty": false,
            "isGitAvailable": true,
            "isRepository": false,
        }),
    }
}

fn git_change_kind(ch: char, untracked: bool) -> &'static str {
    if untracked || ch == 'A' {
        "added"
    } else if ch == 'D' {
        "deleted"
    } else if ch == 'R' {
        "renamed"
    } else {
        "modified"
    }
}

fn build_git_file_changes(ws: &Path, source_id: Option<&str>) -> Vec<Value> {
    let status = crate::git::load_status(ws).unwrap_or_default();
    status
        .changes
        .into_iter()
        .filter(|c| match source_id {
            Some("staged") => c.staged,
            Some("unstaged") => c.unstaged || c.untracked || c.conflict,
            _ => true,
        })
        .map(|c| {
            let staged_view = source_id == Some("staged") || (source_id.is_none() && c.staged);
            let section = if c.conflict {
                "conflicted"
            } else if staged_view {
                "staged"
            } else if c.untracked {
                "untracked"
            } else {
                "unstaged"
            };
            let code_char = if staged_view {
                c.index_status
            } else {
                c.worktree_status
            };
            let kind = git_change_kind(code_char, c.untracked);
            json!({
                "path": c.path,
                "repoRelativePath": c.path,
                "workspaceRelativePath": c.path,
                "x": c.index_status.to_string(),
                "y": c.worktree_status.to_string(),
                "kind": kind,
                "section": section,
                "added": 0,
                "removed": 0,
                "isStaged": staged_view,
                "isUntracked": c.untracked,
                "isConflicted": c.conflict,
            })
        })
        .collect()
}

fn build_git_branch_comparison(ws: &Path) -> Value {
    match crate::git::load_comparison(ws).ok().flatten() {
        Some(comp) => {
            let changes: Vec<Value> = comp
                .files
                .into_iter()
                .map(|f| {
                    json!({
                        "path": f.path,
                        "repoRelativePath": f.path,
                        "workspaceRelativePath": f.path,
                        "kind": f.kind,
                        "section": "branch",
                        "added": f.added,
                        "removed": f.removed,
                        "isStaged": false,
                        "isUntracked": false,
                        "isConflicted": false,
                    })
                })
                .collect();
            json!({
                "baseRef": comp.base_ref,
                "headRef": comp.head_ref,
                "comparisonLabel": comp.label,
                "changes": changes,
            })
        }
        None => json!({
            "baseRef": Value::Null,
            "headRef": Value::Null,
            "comparisonLabel": Value::Null,
            "changes": [],
        }),
    }
}

fn dispatch_terminal_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let svc = ctx.bridge.terminal_service();
    match method {
        "create" => {
            let cols = ctx.param_u64("cols").unwrap_or(100) as u16;
            let rows = ctx.param_u64("rows").unwrap_or(28) as u16;
            let cwd = ctx.param_str("cwd");
            let info = svc.create(cols, rows, cwd).map_err(RpcError::internal)?;
            Ok(json!({
                "id": info.id,
                "shell": info.shell,
                "cwd": info.cwd,
                "fontFamily": info.font_family,
                "fontFamilySource": "default",
                "windowsPty": info.windows_pty.map(|w| json!({
                    "backend": w.backend,
                    "buildNumber": w.build_number,
                })),
            }))
        }
        "write" => {
            let id = ctx
                .param_str("id")
                .ok_or_else(|| RpcError::invalid_params("missing terminal id"))?;
            let data = ctx
                .arg(0)
                .and_then(|v| v.get("data"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            svc.write(id, data).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "resize" => {
            let id = ctx
                .param_str("id")
                .ok_or_else(|| RpcError::invalid_params("missing terminal id"))?;
            let cols = ctx.param_u64("cols").unwrap_or(100) as u16;
            let rows = ctx.param_u64("rows").unwrap_or(28) as u16;
            svc.resize(id, cols, rows).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "dispose" => {
            if let Some(id) = ctx.param_str("id") {
                svc.dispose(id);
            }
            Ok(Value::Null)
        }
        "listTerminalIdsUnderPath" => {
            let path = ctx.param_str("path").unwrap_or_default();
            Ok(json!(svc.list_ids_under_path(path)))
        }
        _ => Ok(Value::Null),
    }
}

fn dispatch_system_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "info" => {
            let home = crate::paths::ShellPaths::resolve()
                .map(|p| p.home().to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(json!({
                "platform": if cfg!(target_os = "windows") { "win32" } else { "linux" },
                "homedir": home,
                "arch": std::env::consts::ARCH,
                "os": std::env::consts::OS,
                "appVersion": crate::about::product_version(),
            }))
        }
        "listIntegratedTerminalShells" => {
            let shells: Vec<Value> = crate::settings::list_integrated_terminal_shell_options()
                .into_iter()
                .map(|opt| {
                    json!({
                        "dialect": opt.dialect,
                        "id": opt.id,
                        "label": opt.label,
                        "path": opt.path,
                        "source": opt.source,
                    })
                })
                .collect();
            Ok(Value::Array(shells))
        }
        "probeIntranet" => Ok(json!({ "reachable": false })),
        _ => Ok(Value::Null),
    }
}

fn dispatch_project_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    let mut index = crate::task_index::load_task_index(&ws);
    match method {
        "readDirectory" => {
            let dir_str = ctx.param_str("path").unwrap_or_default();
            let dir = if dir_str.is_empty() {
                ws
            } else {
                PathBuf::from(dir_str)
            };
            let include_hidden = ctx.param_bool("includeHidden").unwrap_or(false);
            let entries = read_dir_entries(&dir, include_hidden).map_err(RpcError::internal)?;
            Ok(json!({
                "path": dir.to_string_lossy(),
                "entries": entries,
            }))
        }
        "readProjects" => {
            let projects = index.projects().unwrap_or_default();
            Ok(Value::Array(
                projects.iter().map(virtual_project_to_json).collect(),
            ))
        }
        "readTree" => {
            let projects = index.projects().unwrap_or_default();
            let mut sessions = ctx
                .bridge
                .ensure_kernel()
                .ok()
                .flatten()
                .and_then(|k| k.list_sessions(&ws).ok())
                .unwrap_or_default();
            if sessions.is_empty() && ctx.bridge.snapshot_mode() {
                sessions = crate::visual_snapshot::demo_sessions();
            }
            let _ = index.sync_sessions(&sessions);
            let ws_str = ws.to_string_lossy().into_owned();
            let is_snapshot = ctx.bridge.snapshot_mode();
            let unread_id = crate::visual_snapshot::DEMO_SESSION_UNREAD_ID;
            let default_project_id = projects.first().map(|p| p.project_id.as_str());
            let tasks: Vec<Value> = sessions
                .iter()
                .map(|s| {
                    let project_id = if is_snapshot && s.id == unread_id {
                        None
                    } else {
                        default_project_id
                    };
                    project_task_json(&ws_str, s, &index, project_id)
                })
                .collect();
            Ok(json!({
                "projects": projects.iter().map(virtual_project_to_json).collect::<Vec<_>>(),
                "tasks": tasks,
            }))
        }
        "saveProject" => {
            let raw = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
            let roots = raw.get("roots").and_then(Value::as_array).map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item.as_str().map(str::to_owned).or_else(|| {
                            item.get("rootPath")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                    })
                    .collect::<Vec<_>>()
            });
            let input = crate::project_storage::SaveProjectInput {
                id: raw.get("id").and_then(Value::as_str).map(str::to_owned),
                restore_project_id: raw
                    .get("restoreProjectId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                name: raw.get("name").and_then(Value::as_str).map(str::to_owned),
                default_name: raw
                    .get("defaultName")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                roots,
                primary_root: raw
                    .get("primaryRoot")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                pinned: raw.get("pinned").and_then(Value::as_bool),
                host_id: raw.get("hostId").and_then(Value::as_str).map(str::to_owned),
            };
            let saved = index.save_project(&input).map_err(RpcError::internal)?;
            Ok(virtual_project_to_json(&saved))
        }
        "moveTask" => {
            let raw = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing moveTask params"))?;
            let project_id = raw
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let task_val = raw
                .get("task")
                .ok_or_else(|| RpcError::invalid_params("missing task"))?;
            let task_id = task_val
                .get("taskId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing task.taskId"))?;
            let workspace_path = task_val
                .get("workspacePath")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| ws.to_string_lossy().into_owned());
            let workspace_identity = task_val
                .get("workspaceIdentity")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let add_missing_root = raw
                .get("addMissingRoot")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let task_ref = crate::project_storage::TaskRef {
                workspace_path,
                workspace_identity,
                task_id: task_id.to_owned(),
            };
            index
                .move_task_to_project(&task_ref, project_id, add_missing_root)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "measureProjectData" => {
            let project_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("projectId"))
                .or_else(|| ctx.param_str("id"))
                .unwrap_or_default();
            let projects = index.projects().unwrap_or_default();
            let project = projects.iter().find(|p| p.project_id == project_id);
            let root_paths: Vec<String> = project
                .map(|p| p.roots.iter().map(|r| r.root_path.clone()).collect())
                .unwrap_or_else(|| vec![ws.to_string_lossy().into_owned()]);
            let session_ids = query_project_session_ids(project_id, &root_paths);
            let primary_root = root_paths
                .first()
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(measured) = kernel.storage_measure(&session_ids, &primary_root)
            {
                return Ok(normalize_project_measure_json(measured, &root_paths));
            }
            let sessions: Vec<Value> = session_ids
                .into_iter()
                .map(|sid| json!({ "sessionId": sid, "bytes": 0 }))
                .collect();
            let directories: Vec<Value> = root_paths
                .iter()
                .map(|root| measure_local_directory_data(Path::new(root)))
                .collect();
            Ok(json!({
                "sessions": sessions,
                "directories": directories,
            }))
        }
        "purgeProjectData" => {
            let raw = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
            let session_ids: Vec<String> = raw
                .get("sessionIds")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let directories: Vec<String> = raw
                .get("directories")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            item.as_str().map(str::to_owned).or_else(|| {
                                item.get("workspacePath")
                                    .or_else(|| item.get("path"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(purged) = kernel.storage_purge(&session_ids, &directories)
            {
                if let Some(deleted) = purged.get("deleted").and_then(Value::as_array) {
                    for entry in deleted {
                        if let Some(sid) = entry.get("sessionId").and_then(Value::as_str) {
                            let _ = index.forget(sid);
                        }
                    }
                }
                return Ok(normalize_project_purge_json(purged));
            }
            let running: BTreeSet<String> =
                query_running_task_ids_from_store(index.workspace_path())
                    .into_iter()
                    .collect();
            let mut deleted = Vec::new();
            let mut kept = Vec::new();
            for sid in session_ids {
                if running.contains(&sid) {
                    kept.push(json!({ "sessionId": sid, "reason": "running" }));
                } else {
                    let _ = index.forget(&sid);
                    deleted.push(json!({ "sessionId": sid, "bytes": 0 }));
                }
            }
            let mut checkpoints = Vec::new();
            for dir in directories {
                let cp_dir = Path::new(&dir).join(".nibi").join("checkpoints");
                let bytes = dir_bytes_recursive(&cp_dir);
                if cp_dir.is_dir() && std::fs::remove_dir_all(&cp_dir).is_ok() {
                    checkpoints.push(json!({ "workspacePath": dir, "bytes": bytes }));
                }
            }
            Ok(json!({
                "deleted": deleted,
                "kept": kept,
                "failed": [],
                "memory": [],
                "checkpoints": checkpoints,
            }))
        }
        "deleteProject" => {
            if let Some(id) = ctx.arg_str(0) {
                let _ = index.delete_project(id);
            }
            Ok(Value::Null)
        }
        "reorderProjects" => {
            if let Some(ids) = ctx.arg(0).and_then(Value::as_array) {
                let list: Vec<String> = ids
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let _ = index.reorder_projects(&list);
            }
            Ok(Value::Null)
        }
        "prepareSession" | "resolveSessionDirectories" => {
            let project_id = ctx.param_str("projectId").or_else(|| ctx.arg_str(0));
            if let Some(pid) = project_id
                && let Ok(projects) = index.projects()
                && let Some(project) = projects.into_iter().find(|p| p.project_id == pid)
            {
                let primary = project
                    .roots
                    .iter()
                    .find(|r| r.is_primary)
                    .or_else(|| project.roots.first())
                    .map(|r| r.root_path.clone())
                    .unwrap_or_else(|| ws.to_string_lossy().into_owned());
                let additional: Vec<String> = project
                    .roots
                    .into_iter()
                    .filter(|r| r.root_path != primary)
                    .map(|r| r.root_path)
                    .collect();
                return Ok(json!({
                    "workspacePath": primary,
                    "cwd": primary,
                    "projectId": project.project_id,
                    "additionalDirectories": additional,
                }));
            }
            let ws_str = ws.to_string_lossy().into_owned();
            Ok(json!({
                "workspacePath": ws_str,
                "cwd": ws_str,
                "projectId": Value::Null,
                "additionalDirectories": [],
            }))
        }
        "readProjectDataSupport" => Ok(json!({ "supported": true })),
        _ => Ok(Value::Null),
    }
}

fn virtual_project_to_json(project: &crate::project_storage::VirtualProject) -> Value {
    let roots: Vec<Value> = project
        .roots
        .iter()
        .map(|r| {
            json!({
                "rootPath": r.root_path,
                "position": r.position,
                "isPrimary": r.is_primary,
                "exists": Path::new(&r.root_path).is_dir(),
            })
        })
        .collect();
    let primary_ok = project
        .roots
        .iter()
        .find(|r| r.is_primary)
        .or_else(|| project.roots.first())
        .is_some_and(|r| Path::new(&r.root_path).is_dir());
    json!({
        "projectId": project.project_id,
        "id": project.project_id,
        "hostId": project.host_id,
        "name": project.name,
        "nameOverridden": project.name_overridden,
        "primaryRootStatus": if primary_ok { "available" } else { "missing" },
        "position": project.position,
        "pinned": project.pinned,
        "deleted": project.deleted,
        "roots": roots,
        "createdAt": project.created_at,
        "updatedAt": project.updated_at,
    })
}

fn dispatch_task_groups_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    let mut index = crate::task_index::load_task_index(&ws);
    match method {
        "read" => {
            let structure = index.group_structure().unwrap_or_default();
            let groups: Vec<Value> = structure
                .groups
                .into_iter()
                .map(|g| {
                    json!({
                        "id": g.id,
                        "title": g.title,
                        "color": g.color,
                        "createdAt": g.created_at,
                        "updatedAt": g.updated_at,
                    })
                })
                .collect();
            let members: Vec<Value> = structure
                .members
                .into_iter()
                .map(|m| {
                    json!({
                        "groupId": m.group_id,
                        "workspaceKey": m.workspace_key,
                        "taskId": m.task_id,
                        "sortOrder": m.sort_order,
                    })
                })
                .collect();
            let order: Vec<Value> = structure
                .order
                .into_iter()
                .map(|o| {
                    json!({
                        "type": o.node_type,
                        "key": o.node_key,
                        "sortOrder": o.sort_order,
                    })
                })
                .collect();
            Ok(json!({
                "groups": groups,
                "members": members,
                "order": order,
            }))
        }
        "save" => {
            let id = ctx.param_str("id");
            let title = ctx.param_str("title");
            let color = ctx.param_str("color");
            let saved = index
                .save_group(id, title, color)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "id": saved.id,
                "title": saved.title,
                "color": saved.color,
                "createdAt": saved.created_at,
                "updatedAt": saved.updated_at,
            }))
        }
        "ungroup" => {
            if let Some(id) = ctx.arg_str(0) {
                index.ungroup_tasks(id).map_err(RpcError::internal)?;
            }
            Ok(Value::Null)
        }
        "admit" => {
            let raw = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
            let facts: Vec<crate::task_groups::GroupTaskFact> = raw
                .get("tasks")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let task = parse_group_task_ref(item, &ws)?;
                            let record = index.task_record(&task.task_id).ok().flatten();
                            let archived = item
                                .get("archived")
                                .and_then(Value::as_bool)
                                .unwrap_or_else(|| record.as_ref().is_some_and(|r| r.archived));
                            let deleted = item
                                .get("deleted")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let created_at = item.get("createdAt").and_then(Value::as_i64);
                            let cron_automation_id = item
                                .get("cronAutomationId")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            Some(crate::task_groups::GroupTaskFact {
                                task,
                                cron_automation_id,
                                created_at,
                                archived,
                                deleted,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let placement = raw.get("placement").and_then(|p| {
                let task = parse_group_task_ref(p.get("task")?, &ws)?;
                let group_id = p.get("groupId").and_then(Value::as_str).map(str::to_owned);
                let creation_id = p
                    .get("creationId")
                    .and_then(Value::as_str)
                    .unwrap_or("local-creation")
                    .to_owned();
                Some(crate::task_groups::Placement {
                    task,
                    group_id,
                    creation_id,
                })
            });
            index
                .admit_group_tasks(&facts, placement.as_ref())
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "move" => {
            let raw = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing move params"))?;
            let node_val = raw
                .get("node")
                .ok_or_else(|| RpcError::invalid_params("missing node"))?;
            let node = parse_group_node(node_val, &ws)
                .ok_or_else(|| RpcError::invalid_params("invalid group node"))?;
            let source_group_id = raw
                .get("sourceGroupId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let group_id = raw
                .get("groupId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let anchor = raw.get("anchor").and_then(|a| {
                let anchor_node = parse_group_node(a.get("node")?, &ws)?;
                let side = match a.get("side").and_then(Value::as_str) {
                    Some("after") => crate::task_groups::AnchorSide::After,
                    _ => crate::task_groups::AnchorSide::Before,
                };
                Some((anchor_node, side))
            });
            let input = crate::task_groups::MoveGroupNode {
                node,
                source_group_id,
                group_id,
                anchor,
            };
            index.move_group_node(&input).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

fn dir_bytes_recursive(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        total = total.saturating_add(dir_bytes_recursive(&entry.path()));
    }
    total
}

fn measure_local_directory_data(root: &Path) -> Value {
    let memory_bytes = dir_bytes_recursive(&root.join(".nibi").join("memory"));
    let checkpoint_bytes = dir_bytes_recursive(&root.join(".nibi").join("checkpoints"));
    json!({
        "path": root.to_string_lossy(),
        "memoryBytes": memory_bytes,
        "checkpointBytes": checkpoint_bytes,
    })
}

fn query_project_session_ids(project_id: &str, root_paths: &[String]) -> Vec<String> {
    let Some(store) = open_task_store() else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut ids = Vec::new();
    if !project_id.is_empty()
        && crate::task_index::column_exists(&store.conn, "tasks", "project_id").unwrap_or(false)
    {
        for id in collect_task_id_rows(
            &store.conn,
            "SELECT task_id FROM tasks WHERE project_id = ?1 AND deleted = 0",
            params![project_id],
        ) {
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
    }
    for root in root_paths {
        for id in collect_task_id_rows(
            &store.conn,
            "SELECT task_id FROM tasks WHERE workspace_key = ?1 AND deleted = 0",
            params![root],
        ) {
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
    }
    ids
}

fn normalize_project_measure_json(raw: Value, root_paths: &[String]) -> Value {
    let sessions = raw
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let directories = raw
        .get("directories")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|entry| {
                    let path = entry
                        .get("path")
                        .or_else(|| entry.get("workspacePath"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    json!({
                        "path": path,
                        "memoryBytes": entry
                            .get("memoryBytes")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                        "checkpointBytes": entry
                            .get("checkpointBytes")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_else(|| {
            root_paths
                .iter()
                .map(|root| measure_local_directory_data(Path::new(root)))
                .collect()
        });
    json!({
        "sessions": sessions,
        "directories": directories,
    })
}

fn normalize_project_purge_json(raw: Value) -> Value {
    json!({
        "deleted": raw.get("deleted").cloned().unwrap_or_else(|| json!([])),
        "kept": raw.get("kept").cloned().unwrap_or_else(|| json!([])),
        "failed": raw.get("failed").cloned().unwrap_or_else(|| json!([])),
        "memory": raw.get("memory").cloned().unwrap_or_else(|| json!([])),
        "checkpoints": raw.get("checkpoints").cloned().unwrap_or_else(|| json!([])),
    })
}

fn parse_group_task_ref(
    val: &Value,
    default_ws: &Path,
) -> Option<crate::task_groups::GroupTaskRef> {
    let task_id = val
        .get("taskId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let host_id = val
        .get("hostId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_owned();
    let workspace_path = val
        .get("workspacePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_ws.to_string_lossy().into_owned());
    let workspace_identity = val
        .get("workspaceIdentity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(crate::task_groups::GroupTaskRef {
        host_id,
        workspace_path,
        workspace_identity,
        task_id,
    })
}

fn parse_group_node(val: &Value, default_ws: &Path) -> Option<crate::task_groups::GroupNode> {
    match val.get("type").and_then(Value::as_str) {
        Some("group") => {
            let group_id = val
                .get("groupId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_owned();
            Some(crate::task_groups::GroupNode::Group { group_id })
        }
        Some("task") => {
            let task = parse_group_task_ref(val.get("task")?, default_ws)?;
            Some(crate::task_groups::GroupNode::Task { task })
        }
        _ => None,
    }
}

fn dispatch_agent_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if let Some(res) = providers::try_dispatch_agent_method(ctx, method)
        .or_else(|| updater_share::try_dispatch_agent_method(ctx, method))
        .or_else(|| worktree_remote::try_dispatch_agent_method(ctx, method))
        .or_else(|| bots_cua_browser::try_dispatch_agent_method(ctx, method))
        .or_else(|| plugins_ext::try_dispatch_agent_method(ctx, method))
    {
        return res;
    }

    let ws = ctx.workspace_path();
    let kernel = ctx.bridge.ensure_kernel().ok().flatten();

    match method {
        "prepareStorage" => Ok(Value::Null),
        "getStorageStartupState" => Ok(json!({ "phase": "ready", "ready": true })),
        "initialize" => Ok(json!({
            "available": true,
            "version": crate::about::product_version(),
            "capabilities": kernel
                .as_ref()
                .and_then(|k| k.runtime_capabilities().ok())
                .unwrap_or_else(|| json!({ "worktreeCwd": true, "historyFirst": true })),
        })),
        "helloConversationV4" => Ok(json!({
            "kind": "hello",
            "protocolVersion": 3,
            "connectionId": "conn-local-1",
            "clientMode": "desktop-continuous",
            "deliveryProfile": "continuous",
            "serverTime": now_millis(),
            "capabilities": {
                "nativeDialogs": true,
                "localTerminal": true,
                "binaryFrames": false,
                "compression": "none",
                "historyFirst": true,
            },
            "auth": {},
        })),
        "initializeConversationV4" => Ok(Value::Null),
        "setConnectionFlowStateV4" => {
            if let Some(k) = &kernel {
                let params = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
                if let Ok(res) = k.update_connection_flow(params) {
                    return Ok(res);
                }
            }
            Ok(Value::Null)
        }
        "listSessions" => {
            let mut sessions = kernel
                .as_ref()
                .and_then(|k| k.list_sessions(&ws).ok())
                .unwrap_or_default();
            if sessions.is_empty() && ctx.bridge.snapshot_mode() {
                sessions = crate::visual_snapshot::demo_sessions();
            }
            let items: Vec<Value> = sessions
                .into_iter()
                .map(|s| {
                    json!({
                        "sessionId": s.id,
                        "id": s.id,
                        "title": s.title,
                        "phase": s.phase,
                        "lastActivityAt": s.last_activity_at,
                        "workspacePath": ws.to_string_lossy(),
                    })
                })
                .collect();
            Ok(Value::Array(items))
        }
        "createSession" => {
            if let Some(k) = &kernel {
                let id = k
                    .create_empty_session(&ws, &[])
                    .map_err(RpcError::internal)?;
                return Ok(json!({
                    "sessionId": id,
                    "workspacePath": ws.to_string_lossy(),
                    "phase": "idle",
                }));
            }
            Ok(json!({
                "sessionId": format!("local-sess-{}", now_millis()),
                "workspacePath": ws.to_string_lossy(),
                "phase": "idle",
            }))
        }
        "subscribeConversationV4" => {
            let session_id = ctx
                .param_str("topic")
                .and_then(|t| t.strip_prefix("conversation/"))
                .or_else(|| ctx.param_str("sessionId"))
                .unwrap_or_default();
            let use_demo_fixture = ctx.bridge.snapshot_mode()
                && (kernel.is_none()
                    || session_id.is_empty()
                    || crate::visual_snapshot::is_demo_session_id(session_id));
            if !use_demo_fixture && let Some(k) = &kernel {
                let ack = k
                    .subscribe_conversation(&ws, session_id, None)
                    .map_err(RpcError::internal)?;
                return Ok(json!({
                    "ack": {
                        "subscriptionId": ack.subscription_id,
                        "mode": ack.mode,
                        "logEpoch": ack.log_epoch,
                    },
                }));
            }
            let resolved_id = if session_id.is_empty() {
                crate::visual_snapshot::DEMO_SESSION_RICH_ID
            } else {
                session_id
            };
            let ordinal = ctx.bridge.next_frame_ordinal();
            let sub_id = format!("sub-{resolved_id}-{ordinal}");
            let topic = format!("conversation/{resolved_id}");
            let snapshot = crate::visual_snapshot::demo_conversation_snapshot_for(resolved_id);
            let wire_frame = build_complete_topic_wire_frame(
                ordinal,
                "initial",
                &topic,
                &sub_id,
                0,
                24,
                json!({
                    "kind": "snapshot",
                    "snapshot": snapshot,
                }),
            );
            ctx.bridge.push_service_event_delayed(
                20,
                "nibi-agent",
                "onDynamicConversationFrame",
                wire_frame,
                None,
            );
            Ok(json!({
                "ack": {
                    "subscriptionId": sub_id,
                    "mode": "snapshot",
                    "logEpoch": "snapshot-epoch-1",
                },
            }))
        }
        "unsubscribeConversationV4" => {
            if let Some(k) = &kernel {
                let session_id = ctx
                    .param_str("topic")
                    .and_then(|t| t.strip_prefix("conversation/"))
                    .or_else(|| ctx.param_str("sessionId"))
                    .unwrap_or_default();
                let sub_id = ctx.param_str("subscriptionId").unwrap_or_default();
                let _ = k.unsubscribe_conversation(session_id, sub_id);
            }
            Ok(Value::Null)
        }
        "resyncConversationV4" => {
            let sub_id = ctx
                .param_str("subscriptionId")
                .unwrap_or("sub-local-1")
                .to_owned();
            let session_id = ctx
                .param_str("topic")
                .and_then(|t| t.strip_prefix("conversation/"))
                .or_else(|| ctx.param_str("sessionId"))
                .or_else(|| {
                    sub_id
                        .strip_prefix("sub-")
                        .and_then(|rest| rest.rsplit_once('-').map(|(id, _)| id))
                })
                .unwrap_or(crate::visual_snapshot::DEMO_SESSION_RICH_ID);
            let use_demo_fixture = ctx.bridge.snapshot_mode()
                && (kernel.is_none() || crate::visual_snapshot::is_demo_session_id(session_id));
            if !use_demo_fixture && let Some(k) = &kernel {
                let ack = k
                    .resync_conversation(session_id, &sub_id, None, false)
                    .map_err(RpcError::internal)?;
                return Ok(json!({
                    "ack": {
                        "subscriptionId": ack.subscription_id,
                        "mode": ack.mode,
                        "logEpoch": ack.log_epoch,
                    },
                }));
            }
            let ordinal = ctx.bridge.next_frame_ordinal();
            let topic = format!("conversation/{session_id}");
            let snapshot = crate::visual_snapshot::demo_conversation_snapshot_for(session_id);
            let wire_frame = build_complete_topic_wire_frame(
                ordinal,
                "recovery",
                &topic,
                &sub_id,
                0,
                24,
                json!({
                    "kind": "snapshot",
                    "snapshot": snapshot,
                }),
            );
            ctx.bridge.push_service_event_delayed(
                20,
                "nibi-agent",
                "onDynamicConversationFrame",
                wire_frame,
                None,
            );
            Ok(json!({
                "ack": {
                    "subscriptionId": sub_id,
                    "mode": "snapshot",
                    "logEpoch": "snapshot-epoch-1",
                },
            }))
        }
        "conversationRowsRangeV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let before = ctx.param_u64("beforeRowId");
            let limit = ctx.param_u64("limit").unwrap_or(50);
            let use_demo_fixture = ctx.bridge.snapshot_mode()
                && (kernel.is_none() || crate::visual_snapshot::is_demo_session_id(session_id));
            if !use_demo_fixture && let Some(k) = &kernel {
                return k
                    .rows_range(session_id, before, limit)
                    .map_err(RpcError::internal);
            }
            Ok(json!({
                "rows": [],
                "atSeq": 24,
                "atRevision": 9,
                "atLogEpoch": "snapshot-epoch-1",
                "hasMore": false,
            }))
        }
        "sendConversationCommandV4" => {
            if let Some(k) = &kernel
                && let Some(params) = ctx.arg(0)
            {
                let cmd_id = params
                    .get("commandId")
                    .and_then(Value::as_str)
                    .unwrap_or("cmd-local");
                let session_id = params.get("sessionId").and_then(Value::as_str);
                let cmd_type = params
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("sendText");
                let payload = params.get("payload").cloned().unwrap_or_else(|| json!({}));
                let base_rev = params.get("baseRevision").and_then(Value::as_u64);
                let base_epoch = params.get("baseLogEpoch").and_then(Value::as_str);
                return k
                    .send_v4_command_raw(
                        cmd_id, session_id, cmd_type, payload, base_rev, base_epoch,
                    )
                    .map_err(RpcError::internal);
            }
            Ok(json!({ "status": "accepted" }))
        }
        "subscribeSessionsIndexV4" | "resyncSessionsIndexV4" => {
            let is_resync = method == "resyncSessionsIndexV4";
            if !ctx.bridge.snapshot_mode()
                && let Some(k) = &kernel
            {
                let ack = k
                    .subscribe_sessions_index(&ws)
                    .map_err(RpcError::internal)?;
                return Ok(json!({
                    "ack": {
                        "subscriptionId": ack.subscription_id,
                        "mode": ack.mode,
                        "logEpoch": ack.log_epoch,
                    },
                }));
            }
            let ws_id = ws.to_string_lossy().into_owned();
            let topic = ctx
                .param_str("topic")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("sessions-index/{ws_id}"));
            let ordinal = ctx.bridge.next_frame_ordinal();
            let sub_id = ctx
                .param_str("subscriptionId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("idx-local-{ordinal}"));
            let sessions: Vec<Value> = crate::visual_snapshot::demo_sessions()
                .into_iter()
                .map(|s| {
                    json!({
                        "sessionId": s.id,
                        "workspaceId": ws_id,
                        "title": s.title,
                        "titleSource": "custom",
                        "lastOutcome": "completed",
                        "phase": s.phase,
                        "sessionEnded": true,
                        "hasBackgroundWork": s.has_background_work,
                        "lastActivityAt": s.last_activity_at,
                        "createdAt": s.last_activity_at,
                    })
                })
                .collect();
            let wire_frame = build_complete_topic_wire_frame(
                ordinal,
                if is_resync { "recovery" } else { "initial" },
                &topic,
                &sub_id,
                0,
                1,
                json!({
                    "kind": "snapshot",
                    "snapshot": {
                        "protocolVersion": 1,
                        "workspaceId": ws_id,
                        "logEpoch": "idx-epoch-1",
                        "sessions": sessions,
                    },
                }),
            );
            ctx.bridge.push_service_event_delayed(
                20,
                "nibi-agent",
                "onDynamicSessionsIndexFrame",
                wire_frame,
                None,
            );
            Ok(json!({
                "ack": {
                    "subscriptionId": sub_id,
                    "mode": "snapshot",
                    "logEpoch": "idx-epoch-1",
                },
            }))
        }
        "subscribeWorkspaceConfigV4" | "resyncWorkspaceConfigV4" => {
            let ordinal = ctx.bridge.next_frame_ordinal();
            let sub_id = ctx
                .param_str("subscriptionId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("wcfg-local-{ordinal}"));
            Ok(json!({
                "ack": {
                    "subscriptionId": sub_id,
                    "mode": "snapshot",
                    "logEpoch": "wcfg-epoch-1",
                },
            }))
        }
        "unsubscribeSessionsIndexV4" | "unsubscribeWorkspaceConfigV4" => Ok(Value::Null),
        "readWorkspacePresentation" => {
            if let Some(k) = &kernel
                && let Ok(pres) = k.read_workspace_presentation(&ws)
            {
                return Ok(pres);
            }
            Ok(json!({
                "workspacePath": ws.to_string_lossy(),
                "commands": [],
                "skills": [],
            }))
        }
        "listMcpServerStatuses" => {
            if let Some(k) = &kernel
                && let Ok(res) = k.mcp_list(&ws, false)
            {
                return Ok(res);
            }
            Ok(json!({ "statuses": {} }))
        }
        "attachmentBeginV4" => handle_attachment_begin_v4(ctx, kernel.as_deref()),
        "attachmentChunkV4" => handle_attachment_chunk_v4(ctx, kernel.as_deref()),
        "attachmentCommitV4" => handle_attachment_commit_v4(ctx, kernel.as_deref()),
        "attachmentAbortV4" => handle_attachment_abort_v4(ctx, kernel.as_deref()),
        "attachmentPreviewSourceV4" => handle_attachment_preview_source_v4(ctx, kernel.as_deref()),
        "attachmentReadV4" => handle_attachment_read_v4(ctx, kernel.as_deref(), false),
        "conversationAttachmentReadV4" => handle_attachment_read_v4(ctx, kernel.as_deref(), true),
        "conversationAttachmentStatV4" => {
            handle_conversation_attachment_stat_v4(ctx, kernel.as_deref())
        }
        "conversationFileRewindPreviewV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let (row_id, entity_id) = extract_target_pair(ctx);
            let base_rev = ctx.param_u64("baseRevision").unwrap_or(0);
            let base_epoch = ctx.param_str("baseLogEpoch").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(preview) = k.conversation_file_rewind_preview(
                    session_id,
                    (row_id, entity_id),
                    base_rev,
                    base_epoch,
                )
            {
                return Ok(preview);
            }
            let _has_checkpoints = crate::git_checkpoint::GitCheckpointService::open_default()
                .ok()
                .and_then(|svc| svc.list_checkpoints(&ws).ok())
                .is_some_and(|list| !list.is_empty());
            Ok(json!({
                "canApply": false,
                "ignoredFiles": [],
                "safeFiles": [],
                "unsafeFiles": [],
            }))
        }
        "backgroundBashOutputV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let work_id = ctx.param_str("workId").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !work_id.is_empty()
                && let Ok(output) = k.background_bash_output(session_id, work_id)
            {
                return Ok(output);
            }
            Ok(json!({
                "kind": "unavailable",
                "workId": work_id,
                "code": "kernel_unavailable",
            }))
        }
        "conversationPlansV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(plans) = k.conversation_plans(session_id)
            {
                return Ok(plans);
            }
            Ok(json!({ "plans": [], "activePlanId": Value::Null }))
        }
        "conversationWorkflowRunsV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(runs) = k.conversation_workflow_runs(session_id)
            {
                return Ok(runs);
            }
            Ok(json!({ "runs": [] }))
        }
        "conversationWorkflowRunEventsV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let run_id = ctx.param_str("runId").unwrap_or_default();
            let after_seq = ctx.param_u64("afterSequence");
            let limit = ctx.param_u64("limit").unwrap_or(200);
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !run_id.is_empty()
                && let Ok(events) = k.workflow_run_events(session_id, run_id, after_seq, limit)
            {
                return Ok(events);
            }
            Ok(json!({ "events": [], "hasMore": false }))
        }
        "conversationWorkflowRunArtifactsV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let run_id = ctx.param_str("runId").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !run_id.is_empty()
                && let Ok(artifacts) = k.workflow_run_artifacts(session_id, run_id)
            {
                return Ok(artifacts);
            }
            Ok(json!({ "artifacts": [] }))
        }
        "conversationWorkflowRunArtifactReadV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let run_id = ctx.param_str("runId").unwrap_or_default();
            let artifact_id = ctx.param_str("artifactId").unwrap_or_default();
            let version = ctx.param_u64("version").unwrap_or(1);
            let offset = ctx.param_u64("offset").unwrap_or(0);
            let limit = ctx.param_u64("limit").unwrap_or(262_144);
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !run_id.is_empty()
                && !artifact_id.is_empty()
                && let Ok(data) = k.workflow_run_artifact_read(
                    session_id,
                    run_id,
                    artifact_id,
                    version,
                    offset,
                    limit,
                )
            {
                return Ok(data);
            }
            Ok(json!({
                "dataBase64": "",
                "totalBytes": 0,
                "nextOffset": Value::Null,
            }))
        }
        "conversationWorkflowRunArtifactDataV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let run_id = ctx.param_str("runId").unwrap_or_default();
            let artifact_id = ctx.param_str("artifactId").unwrap_or_default();
            let after_seq = ctx.param_u64("afterSequence");
            let limit = ctx.param_u64("limit").unwrap_or(200);
            let fields = extract_string_array_param(ctx, "fields");
            let field_slice = (!fields.is_empty()).then_some(fields.as_slice());
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !run_id.is_empty()
                && !artifact_id.is_empty()
                && let Ok(data) = k.workflow_run_artifact_data(
                    session_id,
                    run_id,
                    artifact_id,
                    after_seq,
                    limit,
                    field_slice,
                )
            {
                return Ok(data);
            }
            Ok(json!({ "rows": [], "hasMore": false }))
        }
        "conversationWorkflowRunWorkspaceV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let run_id = ctx.param_str("runId").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && !run_id.is_empty()
                && let Ok(ws_info) = k.workflow_run_workspace(session_id, run_id)
            {
                return Ok(ws_info);
            }
            Ok(json!({ "files": [] }))
        }
        "conversationFileChangesV4" => {
            let session_id = ctx.param_str("sessionId").unwrap_or_default();
            let (row_id, entity_id) = extract_target_pair(ctx);
            let base_rev = ctx.param_u64("baseRevision").unwrap_or(0);
            let base_epoch = ctx.param_str("baseLogEpoch").unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(changes) = k.conversation_file_changes(
                    session_id,
                    (row_id, entity_id),
                    base_rev,
                    base_epoch,
                )
            {
                return Ok(changes);
            }
            Ok(json!({ "files": [] }))
        }
        "listSessionSubagents" => {
            let session_id = ctx
                .param_str("sessionId")
                .or_else(|| ctx.param_str("taskId"))
                .unwrap_or_default();
            let ended_limit = ctx.param_u64("endedLimit").unwrap_or(50);
            let ended_cursor = ctx.param_str("endedCursor");
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(raw) = k.list_subagents(session_id, ended_limit, ended_cursor)
            {
                return Ok(normalize_session_subagents_json(raw));
            }
            Ok(empty_session_subagents_json())
        }
        "compactSession" => handle_compact_session(ctx, &ws, kernel.as_deref()),
        "goalSession" => handle_goal_session(ctx, &ws, kernel.as_deref()),
        "queryConversationCommandsV4" => {
            if let Some(k) = &kernel {
                let params = ctx.arg(0).cloned().unwrap_or_else(|| json!({}));
                if params.get("commands").is_some()
                    && let Ok(res) = k.request("v4/commands/query", params)
                {
                    return Ok(res);
                }
                let sid = ctx.param_str("sessionId").or_else(|| {
                    ctx.arg(0)
                        .and_then(|v| v.get("key"))
                        .and_then(|key| key.get("sessionId"))
                        .and_then(Value::as_str)
                });
                let cmd_id = ctx.param_str("commandId").or_else(|| {
                    ctx.arg(0)
                        .and_then(|v| v.get("key"))
                        .and_then(|key| key.get("commandId"))
                        .and_then(Value::as_str)
                });
                if let Some(command_id) = cmd_id
                    && let Ok(res) = k.request(
                        "v4/commands/query",
                        json!({
                            "commands": [{
                                "sessionId": sid,
                                "commandId": command_id,
                            }],
                        }),
                    )
                {
                    return Ok(res);
                }
            }
            Ok(json!({ "results": [] }))
        }
        "reconcileSessionsIndexV4" => {
            let session_ids = extract_string_array_param(ctx, "sessionIds");
            if let Some(k) = &kernel
                && let Ok(entries) = k.reconcile_sessions(&ws, &session_ids)
            {
                let sessions: Vec<Value> = entries
                    .into_iter()
                    .map(|entry| {
                        json!({
                            "sessionId": entry.session_id,
                            "exists": entry.exists,
                            "deleted": entry.deleted,
                        })
                    })
                    .collect();
                return Ok(json!({ "sessions": sessions }));
            }
            Ok(json!({ "sessions": [] }))
        }
        "releaseSessionsUnderDirectory" => {
            let dir = ctx
                .param_str("directory")
                .or_else(|| ctx.param_str("path"))
                .unwrap_or_default();
            if let Some(k) = &kernel
                && !dir.is_empty()
                && let Ok(res) = k.release_sessions_under_directory(dir)
            {
                return Ok(json!({
                    "released": res.released,
                    "busy": res.busy,
                }));
            }
            Ok(json!({ "released": [], "busy": [] }))
        }
        "getAppUsageStats" => dispatch_usage_stats_service(ctx, method),
        "getTaskTokenUsage" => {
            let session_id = ctx
                .param_str("sessionId")
                .or_else(|| ctx.param_str("taskId"))
                .unwrap_or_default();
            if let Some(k) = &kernel
                && !session_id.is_empty()
                && let Ok(usage) = k.conversation_usage(session_id)
            {
                return Ok(usage);
            }
            Ok(json!({
                "inputTokens": 0,
                "outputTokens": 0,
                "cacheReadTokens": 0,
                "cacheWriteTokens": 0,
            }))
        }
        "getWorkspaceRuntimeIdentity" => Ok(json!({
            "workspacePath": ws.to_string_lossy(),
            "runtimeId": "local-rust-host",
        })),
        "supportsConversationQuoteComment" | "supportsWorktreeCwd" => Ok(json!(true)),
        "supportsSessionData" => Ok(json!(true)),
        _ => Ok(Value::Null),
    }
}

fn open_task_store() -> Option<crate::task_index::TaskStore> {
    let paths = crate::paths::ShellPaths::resolve()?;
    let settings = crate::settings::raw_json();
    crate::task_index::TaskStore::open(&paths.tasks_index_sqlite(), settings.as_ref()).ok()
}

fn collect_task_id_rows<P: rusqlite::Params>(
    conn: &rusqlite::Connection,
    sql: &str,
    query_params: P,
) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(query_params, |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

fn has_cli_deleted_column(conn: &rusqlite::Connection) -> bool {
    crate::task_index::column_exists(conn, "tasks", "cli_deleted").unwrap_or(false)
}

fn tasks_cli_deleted_filter(conn: &rusqlite::Connection) -> &'static str {
    if has_cli_deleted_column(conn) {
        " AND COALESCE(cli_deleted, 0) = 0"
    } else {
        ""
    }
}

fn query_pinned_task_ids_from_store(workspace_key: Option<&str>) -> Vec<String> {
    let Some(store) = open_task_store() else {
        return Vec::new();
    };
    let cli_filter = tasks_cli_deleted_filter(&store.conn);
    match workspace_key {
        Some(ws_key) => {
            let sql = format!(
                "SELECT task_id FROM tasks \
                 WHERE workspace_key = ?1 AND deleted = 0 AND archived = 0 \
                 AND pinned = 1{cli_filter} \
                 ORDER BY updated_at DESC, task_id ASC"
            );
            collect_task_id_rows(&store.conn, &sql, params![ws_key])
        }
        None => {
            let sql = format!(
                "SELECT task_id FROM tasks \
                 WHERE deleted = 0 AND archived = 0 AND pinned = 1{cli_filter} \
                 ORDER BY updated_at DESC, task_id ASC"
            );
            collect_task_id_rows(&store.conn, &sql, [])
        }
    }
}

fn query_archived_task_ids_from_store(workspace_key: &str) -> Vec<String> {
    let Some(store) = open_task_store() else {
        return Vec::new();
    };
    let cli_filter = tasks_cli_deleted_filter(&store.conn);
    let sql = format!(
        "SELECT task_id FROM tasks \
         WHERE workspace_key = ?1 AND deleted = 0 AND archived = 1{cli_filter} \
         ORDER BY updated_at DESC, task_id ASC"
    );
    collect_task_id_rows(&store.conn, &sql, params![workspace_key])
}

fn query_deleted_task_ids_from_store(workspace_key: &str) -> Vec<String> {
    let Some(store) = open_task_store() else {
        return Vec::new();
    };
    let sql = if has_cli_deleted_column(&store.conn) {
        "SELECT task_id FROM tasks \
         WHERE workspace_key = ?1 AND (deleted = 1 OR COALESCE(cli_deleted, 0) = 1) \
         ORDER BY updated_at DESC, task_id ASC"
    } else {
        "SELECT task_id FROM tasks \
         WHERE workspace_key = ?1 AND deleted = 1 \
         ORDER BY updated_at DESC, task_id ASC"
    };
    collect_task_id_rows(&store.conn, sql, params![workspace_key])
}

fn query_running_task_ids_from_store(workspace_key: &str) -> Vec<String> {
    let Some(store) = open_task_store() else {
        return Vec::new();
    };
    let cli_filter = tasks_cli_deleted_filter(&store.conn);
    let sql = format!(
        "SELECT task_id FROM tasks \
         WHERE workspace_key = ?1 AND deleted = 0 AND archived = 0 \
         AND task_status = 'running'{cli_filter} \
         ORDER BY updated_at DESC, task_id ASC"
    );
    collect_task_id_rows(&store.conn, &sql, params![workspace_key])
}

fn rename_task_in_store(workspace_key: &str, task_id: &str, title: &str) {
    let Some(store) = open_task_store() else {
        return;
    };
    let updated_at = crate::task_index::now_millis();
    let _ = store.conn.execute(
        "UPDATE tasks SET title = ?1, title_overridden = 1, updated_at = ?2 \
         WHERE workspace_key = ?3 AND task_id = ?4 AND deleted = 0",
        params![title, updated_at, workspace_key, task_id],
    );
}

fn task_record_meta_json(
    record: &crate::task_index::TaskRecord,
    index: &crate::task_index::TaskIndex,
) -> Value {
    let summary = crate::model::SessionSummary {
        id: record.task_id.clone(),
        title: record.title.clone(),
        phase: "idle".to_owned(),
        pending_kind: None,
        pending_tool: None,
        has_background_work: false,
        last_activity_at: now_millis(),
    };
    task_meta_json(&record.workspace_path, &summary, index)
}

fn load_workspace_sessions(ctx: &RpcContext<'_>, ws: &Path) -> Vec<crate::model::SessionSummary> {
    let mut sessions = ctx
        .bridge
        .ensure_kernel()
        .ok()
        .flatten()
        .and_then(|k| k.list_sessions(ws).ok())
        .unwrap_or_default();
    if sessions.is_empty() && ctx.bridge.snapshot_mode() {
        sessions = crate::visual_snapshot::demo_sessions();
    }
    sessions
}

fn dispatch_task_controller_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if let Some(res) = providers::try_dispatch_controller_method(ctx, method)
        .or_else(|| updater_share::try_dispatch_controller_method(ctx, method))
        .or_else(|| worktree_remote::try_dispatch_controller_method(ctx, method))
        .or_else(|| bots_cua_browser::try_dispatch_controller_method(ctx, method))
        .or_else(|| plugins_ext::try_dispatch_controller_method(ctx, method))
    {
        return res;
    }

    let ws = ctx.workspace_path();
    let mut index = crate::task_index::load_task_index(&ws);
    match method {
        "initialize" => Ok(json!({
            "available": true,
            "version": crate::about::product_version(),
        })),
        "listTaskList" | "listTasks" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let kind = ctx.param_str("kind");
            let ws_str = ws.to_string_lossy().into_owned();
            let items: Vec<Value> = sessions
                .into_iter()
                .filter(|s| {
                    let pinned = index.is_pinned(&s.id);
                    let archived = index.is_archived(&s.id);
                    match kind {
                        Some("pinned") => pinned && !archived,
                        Some("archived") => archived,
                        Some("timeline") => !pinned && !archived,
                        Some("active") => !archived,
                        _ => true,
                    }
                })
                .map(|s| task_list_item_json(&ws_str, &s, &index))
                .collect();
            Ok(json!({
                "items": items,
                "total": items.len(),
                "hasMore": false,
            }))
        }
        "getTaskMeta" => {
            let task_id = ctx
                .arg(0)
                .and_then(|v| v.get("address"))
                .and_then(|a| a.get("taskId"))
                .and_then(Value::as_str)
                .or_else(|| ctx.param_str("taskId"))
                .unwrap_or_default();
            let ws_str = ws.to_string_lossy().into_owned();
            let sessions = load_workspace_sessions(ctx, &ws);
            if let Some(s) = sessions.into_iter().find(|s| s.id == task_id) {
                return Ok(task_meta_json(&ws_str, &s, &index));
            }
            if let Ok(Some(record)) = index.task_record(task_id) {
                return Ok(task_record_meta_json(&record, &index));
            }
            Ok(Value::Null)
        }
        "listPinnedTaskIds" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let scope_key = if ctx.param_str("workspacePath").is_some() {
                Some(index.workspace_path())
            } else {
                None
            };
            let mut seen = BTreeSet::new();
            let mut ids = Vec::new();
            for id in query_pinned_task_ids_from_store(scope_key) {
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
            for s in &sessions {
                let is_pinned = index.is_pinned(&s.id) && !index.is_archived(&s.id);
                if is_pinned && seen.insert(s.id.clone()) {
                    ids.push(s.id.clone());
                }
            }
            if ids.is_empty() && ctx.bridge.snapshot_mode() {
                ids.push(crate::visual_snapshot::DEMO_SESSION_PINNED_ID.to_owned());
            }
            Ok(json!(ids))
        }
        "listPinnedTasks" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let ws_str = ws.to_string_lossy().into_owned();
            let mut seen = BTreeSet::new();
            let mut items = Vec::new();
            for s in &sessions {
                let is_pinned = index.is_pinned(&s.id) && !index.is_archived(&s.id);
                if is_pinned && seen.insert(s.id.clone()) {
                    items.push(task_meta_json(&ws_str, s, &index));
                }
            }
            for id in query_pinned_task_ids_from_store(Some(index.workspace_path())) {
                if seen.insert(id.clone())
                    && let Ok(Some(record)) = index.task_record(&id)
                    && !record.archived
                {
                    items.push(task_record_meta_json(&record, &index));
                }
            }
            if items.is_empty()
                && ctx.bridge.snapshot_mode()
                && let Some(demo) = sessions
                    .iter()
                    .find(|s| s.id == crate::visual_snapshot::DEMO_SESSION_PINNED_ID)
            {
                items.push(task_meta_json(&ws_str, demo, &index));
            }
            Ok(Value::Array(items))
        }
        "listArchivedTaskIds" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let mut seen = BTreeSet::new();
            let mut ids = Vec::new();
            for id in query_archived_task_ids_from_store(index.workspace_path()) {
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
            for s in &sessions {
                if index.is_archived(&s.id) && seen.insert(s.id.clone()) {
                    ids.push(s.id.clone());
                }
            }
            Ok(json!(ids))
        }
        "listArchivedTasks" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let ws_str = ws.to_string_lossy().into_owned();
            let mut seen = BTreeSet::new();
            let mut items = Vec::new();
            for s in &sessions {
                if index.is_archived(&s.id) && seen.insert(s.id.clone()) {
                    items.push(task_meta_json(&ws_str, s, &index));
                }
            }
            for id in query_archived_task_ids_from_store(index.workspace_path()) {
                if seen.insert(id.clone())
                    && let Ok(Some(record)) = index.task_record(&id)
                {
                    items.push(task_record_meta_json(&record, &index));
                }
            }
            Ok(Value::Array(items))
        }
        "listDeletedTaskIds" => {
            let ids = query_deleted_task_ids_from_store(index.workspace_path());
            Ok(json!(ids))
        }
        "listActiveTaskIds" => {
            let sessions = load_workspace_sessions(ctx, &ws);
            let _ = index.sync_sessions(&sessions);
            let mut seen = BTreeSet::new();
            let mut ids = Vec::new();
            for s in &sessions {
                let is_running =
                    matches!(s.phase.as_str(), "running" | "prewarming") || s.has_background_work;
                if !index.is_archived(&s.id) && is_running && seen.insert(s.id.clone()) {
                    ids.push(s.id.clone());
                }
            }
            for id in query_running_task_ids_from_store(index.workspace_path()) {
                if seen.insert(id.clone()) {
                    ids.push(id);
                }
            }
            Ok(json!(ids))
        }
        "getTaskConfigOptions" | "getSessionConfigOptions" => Ok(json!([])),
        "subscribeControllerV4" | "resyncControllerV4" => {
            let topic = ctx
                .param_str("topic")
                .unwrap_or("controller/tasks-index")
                .to_owned();
            let ordinal = ctx.bridge.next_frame_ordinal();
            let sub_id = ctx
                .param_str("subscriptionId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("ctrl-{ordinal}"));
            let ws_str = ws.to_string_lossy().into_owned();
            let frame = if topic == "controller/workspaces" {
                json!({
                    "topic": "controller/workspaces",
                    "subscriptionId": sub_id,
                    "logEpoch": "ctrl-epoch-1",
                    "fromSeq": 0,
                    "toSeq": 1,
                    "sentAt": now_millis(),
                    "payload": {
                        "kind": "snapshot",
                        "snapshot": {
                            "protocolVersion": 1,
                            "logEpoch": "ctrl-epoch-1",
                            "workspaces": [
                                {
                                    "workspacePath": ws_str,
                                    "sourceAvailability": "online",
                                    "connectionState": "online",
                                },
                            ],
                        },
                    },
                })
            } else {
                let sessions = load_workspace_sessions(ctx, &ws);
                let _ = index.sync_sessions(&sessions);
                let rows: Vec<Value> = sessions
                    .iter()
                    .map(|s| controller_task_row_json(&ws_str, s, &index))
                    .collect();
                json!({
                    "topic": "controller/tasks-index",
                    "subscriptionId": sub_id,
                    "logEpoch": "ctrl-epoch-1",
                    "fromSeq": 0,
                    "toSeq": 1,
                    "sentAt": now_millis(),
                    "payload": {
                        "kind": "snapshot",
                        "snapshot": {
                            "protocolVersion": 1,
                            "logEpoch": "ctrl-epoch-1",
                            "tasks": rows,
                        },
                    },
                })
            };
            ctx.bridge.push_service_event_delayed(
                20,
                "window-controller",
                "onDynamicControllerFrame",
                frame,
                None,
            );
            Ok(json!({
                "ack": {
                    "subscriptionId": sub_id,
                    "mode": "snapshot",
                    "logEpoch": "ctrl-epoch-1",
                },
            }))
        }
        "unsubscribeControllerV4" => Ok(Value::Null),
        "mutateTask" => {
            if let Some(params) = ctx.arg(0)
                && let Some(task_id) = params
                    .get("address")
                    .and_then(|a| a.get("taskId"))
                    .and_then(Value::as_str)
                    .or_else(|| params.get("taskId").and_then(Value::as_str))
                && let Some(mutation) = params.get("mutation")
            {
                if index.task_record(task_id).ok().flatten().is_none() {
                    let sessions = load_workspace_sessions(ctx, &ws);
                    let _ = index.sync_sessions(&sessions);
                }
                match mutation.get("kind").and_then(Value::as_str) {
                    Some("pin") => {
                        let pinned = mutation
                            .get("pinned")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let _ = index.set_pinned(task_id, pinned);
                    }
                    Some("archive") => {
                        let archived = mutation
                            .get("archived")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let _ = index.set_archived(task_id, archived);
                    }
                    Some("delete" | "delete-archived") => {
                        let _ = index.forget(task_id);
                        if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                            let _ = kernel.delete_session(task_id);
                        }
                        return Ok(Value::Null);
                    }
                    Some("mark-read" | "markRead") => {
                        if let Some(expected) =
                            mutation.get("expectedUnreadAt").and_then(Value::as_i64)
                        {
                            let _ = index.clear_unread_if_matches(task_id, expected);
                        } else {
                            let _ = index.set_unread(task_id, false);
                        }
                    }
                    Some("mark-unread" | "markUnread" | "unread") => {
                        let unread = mutation
                            .get("unread")
                            .and_then(Value::as_bool)
                            .unwrap_or(true);
                        let _ = index.set_unread(task_id, unread);
                    }
                    Some("rename") => {
                        if let Some(title) = mutation
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            rename_task_in_store(index.workspace_path(), task_id, title);
                            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                                let _ = kernel.rename_session(task_id, title);
                            }
                        }
                    }
                    Some("open") => {
                        let ws_str = ws.to_string_lossy().into_owned();
                        ctx.bridge.push_platform_event(
                            "focusTab",
                            json!({
                                "sessionId": task_id,
                                "workspacePath": ws_str,
                            }),
                        );
                    }
                    Some("resume") => {
                        if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                            let _ = kernel.ensure_session_ready(task_id);
                        }
                    }
                    _ => {}
                }
                if let Ok(Some(record)) = index.task_record(task_id) {
                    return Ok(task_record_meta_json(&record, &index));
                }
            }
            Ok(Value::Null)
        }
        "deleteTask" => {
            let task_id = extract_task_id_param(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            let _ = index.forget(task_id);
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let _ = kernel.delete_session(task_id);
            }
            Ok(Value::Null)
        }
        "renameTask" => {
            let task_id = extract_task_id_param(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            let title = ctx
                .param_str("title")
                .ok_or_else(|| RpcError::invalid_params("missing title"))?;
            rename_task_in_store(index.workspace_path(), task_id, title);
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let _ = kernel.rename_session(task_id, title);
            }
            if let Ok(Some(mut record)) = index.task_record(task_id) {
                record.title = title.to_owned();
                return Ok(task_record_meta_json(&record, &index));
            }
            let summary = crate::model::SessionSummary {
                id: task_id.to_owned(),
                title: title.to_owned(),
                phase: "idle".to_owned(),
                pending_kind: None,
                pending_tool: None,
                has_background_work: false,
                last_activity_at: now_millis(),
            };
            Ok(task_meta_json(&ws.to_string_lossy(), &summary, &index))
        }
        "deleteArchivedTask" => {
            let Some(task_id) = extract_task_id_param(ctx) else {
                return Ok(json!(false));
            };
            if !index.is_archived(task_id) {
                return Ok(json!(false));
            }
            let _ = index.forget(task_id);
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let _ = kernel.delete_session(task_id);
            }
            Ok(json!(true))
        }
        "deleteArchivedTasks" => {
            let task_ids = extract_string_array_param(ctx, "taskIds");
            let mut deleted = Vec::new();
            let mut skipped = Vec::new();
            let mut failed = Vec::new();
            let kernel = ctx.bridge.ensure_kernel().ok().flatten();
            for task_id in task_ids {
                if !index.is_archived(&task_id) {
                    skipped.push(task_id);
                    continue;
                }
                match index.forget(&task_id) {
                    Ok(()) => {
                        if let Some(k) = &kernel {
                            let _ = k.delete_session(&task_id);
                        }
                        deleted.push(task_id);
                    }
                    Err(_) => failed.push(task_id),
                }
            }
            Ok(json!({
                "deletedTaskIds": deleted,
                "skippedTaskIds": skipped,
                "failedTaskIds": failed,
            }))
        }
        "previewArchivedTaskDeletion" => {
            let task_id = extract_task_id_param(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(raw) = kernel.deletion_preview(&ws, task_id)
                && let Ok(view) = crate::deletion::parse_deletion_preview(&raw)
            {
                return Ok(deletion_preview_to_json(task_id, &view));
            }
            if !index.is_archived(task_id) {
                let blocked = if index.task_record(task_id).ok().flatten().is_some() {
                    "changed"
                } else {
                    "not_found"
                };
                return Ok(json!({
                    "taskId": task_id,
                    "revision": "0",
                    "sessionIds": [],
                    "forks": [],
                    "retainedArtifacts": [],
                    "deletedFiles": 0,
                    "blockedReason": blocked,
                    "incomplete": false,
                    "completed": false,
                }));
            }
            Ok(json!({
                "taskId": task_id,
                "revision": format!("local-{}", now_millis()),
                "sessionIds": [task_id],
                "forks": [],
                "retainedArtifacts": [],
                "deletedFiles": 0,
                "incomplete": false,
                "completed": false,
            }))
        }
        "permanentlyDeleteArchivedTask" => {
            let task_id = extract_task_id_param(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            let revision = ctx.param_str("revision").unwrap_or("local-0");
            let operation_id = ctx.param_str("operationId").unwrap_or("op-local");
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(raw) = kernel.deletion_execute(&ws, task_id, revision, operation_id)
            {
                let view = crate::deletion::parse_deletion_execute(&raw);
                if view.status == "deleted" {
                    let _ = index.forget(task_id);
                }
                return Ok(deletion_execute_to_json(task_id, &view));
            }
            if !index.is_archived(task_id) {
                return Ok(json!({
                    "taskId": task_id,
                    "status": "blocked",
                    "sessionIds": [],
                    "retainedArtifacts": 0,
                    "reason": "not_found",
                }));
            }
            let _ = index.forget(task_id);
            Ok(json!({
                "taskId": task_id,
                "status": "deleted",
                "sessionIds": [task_id],
                "retainedArtifacts": 0,
            }))
        }
        "branchTaskFromPrompt" => {
            let source_task_id = ctx
                .param_str("sourceTaskId")
                .or_else(|| extract_task_id_param(ctx))
                .unwrap_or_default();
            let ws_str = ws.to_string_lossy().into_owned();
            let source_title = index
                .task_record(source_task_id)
                .ok()
                .flatten()
                .map(|r| r.title)
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Branched Task".to_owned());
            let new_title = format!("{source_title} (Branch)");
            let kernel = ctx.bridge.ensure_kernel().ok().flatten();
            let new_task_id = if let Some(k) = &kernel {
                k.request(
                    "session/fork",
                    json!({
                        "sessionId": source_task_id,
                        "workspace": { "workspacePath": ws_str },
                    }),
                )
                .ok()
                .and_then(|res| {
                    res.get("sessionId")
                        .or_else(|| res.get("taskId"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .or_else(|| k.create_empty_session(&ws, &[]).ok())
                .unwrap_or_else(|| format!("branch-{}", now_millis()))
            } else {
                format!("branch-{}", now_millis())
            };
            let summary = crate::model::SessionSummary {
                id: new_task_id.clone(),
                title: new_title,
                phase: "idle".to_owned(),
                pending_kind: None,
                pending_tool: None,
                has_background_work: false,
                last_activity_at: now_millis(),
            };
            let _ = index.sync_sessions(std::slice::from_ref(&summary));
            let meta = task_meta_json(&ws_str, &summary, &index);
            Ok(json!({
                "taskId": new_task_id,
                "meta": meta,
            }))
        }
        "compactSession" => {
            let kernel = ctx.bridge.ensure_kernel().ok().flatten();
            handle_compact_session(ctx, &ws, kernel.as_deref())
        }
        "goalSession" => {
            let kernel = ctx.bridge.ensure_kernel().ok().flatten();
            handle_goal_session(ctx, &ws, kernel.as_deref())
        }
        "getModelTrajectory" => {
            let task_id = extract_task_id_param(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing taskId"))?;
            let limit = ctx
                .param_u64("limit")
                .map(|v| v as usize)
                .unwrap_or(crate::trajectory::DEFAULT_TRAJECTORY_LIMIT);
            let Some(paths) = crate::paths::ShellPaths::resolve() else {
                return Ok(json!({
                    "taskId": task_id,
                    "available": false,
                    "records": [],
                    "sourceFiles": [],
                    "truncated": false,
                }));
            };
            let trajectory =
                crate::trajectory::read_model_trajectory(&paths.nibi_data_root(), task_id, limit)
                    .map_err(RpcError::internal)?;
            Ok(model_trajectory_to_json(&trajectory))
        }
        "setTaskPinned" => {
            if let Some(task_id) = ctx.param_str("taskId") {
                let pinned = ctx.param_bool("pinned").unwrap_or(false);
                let _ = index.set_pinned(task_id, pinned);
            }
            Ok(Value::Null)
        }
        "archiveTask" => {
            if let Some(task_id) = ctx.param_str("taskId") {
                let _ = index.set_archived(task_id, true);
            }
            Ok(Value::Null)
        }
        "unarchiveTask" => {
            if let Some(task_id) = ctx.param_str("taskId") {
                let _ = index.set_archived(task_id, false);
            }
            Ok(Value::Null)
        }
        "setTaskUnread" => {
            if let Some(task_id) = ctx.param_str("taskId") {
                let unread = ctx.param_bool("unread").unwrap_or(false);
                let _ = index.set_unread(task_id, unread);
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

fn dispatch_broadcast_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "send" => {
            if let Some(msg) = ctx.arg(0) {
                ctx.bridge
                    .push_service_event("broadcast", "onMessage", msg.clone(), None);
            }
            Ok(Value::Null)
        }
        "acquireClaim" | "claim" => {
            let key = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("key"))
                .unwrap_or("default");
            let result = ctx
                .bridge
                .broadcast_claims()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .acquire(key);
            Ok(result)
        }
        "tryClaim" => {
            let key = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("key"))
                .unwrap_or("default");
            let claimed = ctx
                .bridge
                .broadcast_claims()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .try_claim(key);
            Ok(json!(claimed))
        }
        "commitClaim" => {
            let key = ctx
                .param_str("key")
                .or_else(|| ctx.arg_str(0))
                .unwrap_or_default();
            let token = ctx
                .param_str("token")
                .or_else(|| ctx.arg_str(1))
                .unwrap_or_default();
            if !key.is_empty() && !token.is_empty() {
                ctx.bridge
                    .broadcast_claims()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .commit(key, token);
            }
            Ok(Value::Null)
        }
        "releaseClaim" | "release" => {
            let key = ctx
                .param_str("key")
                .or_else(|| ctx.arg_str(0))
                .unwrap_or_default();
            let token = ctx
                .param_str("token")
                .or_else(|| ctx.arg_str(1))
                .unwrap_or_default();
            if !key.is_empty() && !token.is_empty() {
                ctx.bridge
                    .broadcast_claims()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .release(key, token);
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

fn dispatch_usage_stats_service(ctx: &RpcContext<'_>, _method: &str) -> RpcResult {
    let raw_range = ctx.param_str("range").unwrap_or("30d");
    let range = match raw_range {
        "7d" | "30d" | "all" => raw_range,
        "90d" => "all",
        _ => "30d",
    };
    let time_zone = ctx.param_str("timeZone").unwrap_or("UTC");
    if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
        && let Ok(mut stats) = kernel.usage_stats(range)
        && stats.get("summary").is_some()
        && stats.get("heatmap").is_some()
    {
        if let Some(obj) = stats.as_object_mut() {
            obj.entry("range")
                .or_insert_with(|| Value::String(range.to_owned()));
            obj.entry("generatedAt")
                .or_insert_with(|| json!(now_millis()));
            obj.entry("timeZone")
                .or_insert_with(|| Value::String(time_zone.to_owned()));
            obj.entry("source")
                .or_insert_with(|| Value::String("agent-db".to_owned()));
            obj.entry("dailyModelUsage").or_insert_with(|| json!([]));
            obj.entry("models").or_insert_with(|| json!([]));
            obj.entry("tools").or_insert_with(|| json!([]));
        }
        return Ok(stats);
    }
    Ok(empty_app_usage_snapshot(range, time_zone))
}

fn empty_app_usage_snapshot(range: &str, time_zone: &str) -> Value {
    let _range_hint = crate::usage::UsageRange::Month.label();
    json!({
        "range": range,
        "generatedAt": now_millis(),
        "timeZone": time_zone,
        "source": "agent-db",
        "summary": {
            "totalTokens": 0,
            "inputTokens": 0,
            "outputTokens": 0,
            "reasoningTokens": 0,
            "cacheCreationTokens": 0,
            "cacheReadTokens": 0,
            "cacheHitRate": 0,
            "totalSessions": 0,
            "totalTurns": 0,
            "toolCallCount": 0,
            "toolErrorRate": 0,
            "modelErrorRate": 0,
            "avgTimeToFirstTokenMs": Value::Null,
            "avgTurnDurationMs": Value::Null,
            "activeDays": 0,
            "currentStreakDays": 0,
            "longestSessionMs": 0,
            "longestStreakDays": 0,
            "peakDayTokens": 0,
            "favoriteModel": Value::Null,
        },
        "heatmap": {
            "startDate": Value::Null,
            "endDate": Value::Null,
            "maxTokens": 0,
            "weeks": [],
        },
        "dailyModelUsage": [],
        "models": [],
        "tools": [],
    })
}

fn dispatch_oauth_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getProviders" => Ok(json!([])),
        "getActiveProvider"
        | "restoreCachedSession"
        | "restoreSession"
        | "pollPendingOAuth"
        | "handleCallback" => Ok(Value::Null),
        "restoreCachedSessionState" => Ok(json!({ "status": "signed_out" })),
        "getNibiMembershipStatus" => Ok(json!({
            "loggedIn": false,
            "membership": Value::Null,
        })),
        _ => Ok(Value::Null),
    }
}

// ── Shared File / OS / Framing / Task Helpers ────────────────────────────────

fn synthetic_git_change(path: String, staged: bool) -> crate::git::GitChange {
    crate::git::GitChange {
        path,
        orig_path: None,
        index_status: if staged { 'M' } else { ' ' },
        worktree_status: if staged { ' ' } else { 'M' },
        staged,
        unstaged: !staged,
        untracked: false,
        conflict: false,
    }
}

pub(crate) fn extract_string_array_param(ctx: &RpcContext<'_>, key: &str) -> Vec<String> {
    ctx.arg(0)
        .and_then(|v| v.get(key))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn open_external_url(raw: &str) -> Result<(), String> {
    let parsed = url::Url::parse(raw).map_err(|_| "无效的外部链接".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
        return Err("仅允许打开 http/https/mailto 外部链接".to_owned());
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", parsed.as_str()]);
        crate::platform::hide_console(&mut cmd);
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("打开外部链接失败：{e}"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(parsed.as_str())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("打开外部链接失败：{e}"))
    }
}

pub(crate) fn open_local_file_default_app(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", "", &path.to_string_lossy()]);
        crate::platform::hide_console(&mut cmd);
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("打开本地文件失败：{e}"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("打开本地文件失败：{e}"))
    }
}

pub(crate) fn command_exists(name: &str) -> bool {
    let check_cmd = if cfg!(target_os = "windows") {
        "where"
    } else {
        "which"
    };
    let mut cmd = Command::new(check_cmd);
    cmd.arg(name);
    crate::platform::hide_console(&mut cmd);
    cmd.output().is_ok_and(|o| o.status.success())
}

fn launch_editor(editor_id: &str, path: &str) -> Result<(), String> {
    let target = Path::new(path);
    let bin = match editor_id {
        "vscode" | "code" => "code",
        "cursor" => "cursor",
        "windsurf" => "windsurf",
        "zed" => "zed",
        "sublime" | "subl" => "subl",
        "idea" | "intellij" => "idea",
        "neovim" | "nvim" => "nvim",
        "explorer" | "finder" | "file-manager" => {
            return crate::platform::reveal_in_file_manager(target);
        }
        _ => return open_local_file_default_app(target),
    };
    let mut cmd = Command::new(bin);
    cmd.arg(path);
    crate::platform::hide_console(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("启动编辑器失败：{e}"))
}

fn percent_encode_query_value(raw: &str) -> String {
    let mut encoded = String::with_capacity(raw.len() + 16);
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

pub(crate) fn build_complete_topic_wire_frame(
    ordinal: u64,
    delivery_kind: &str,
    topic: &str,
    subscription_id: &str,
    from_seq: u64,
    to_seq: u64,
    payload: Value,
) -> Value {
    json!({
        "wireVersion": 3,
        "kind": "complete",
        "deliveryKind": delivery_kind,
        "logicalFrameId": format!("local-frame-{ordinal}"),
        "logicalFrameOrdinal": ordinal,
        "topic": topic,
        "subscriptionId": subscription_id,
        "frame": {
            "topic": topic,
            "subscriptionId": subscription_id,
            "fromSeq": from_seq,
            "toSeq": to_seq,
            "sentAt": now_millis(),
            "payload": payload,
        },
    })
}

fn map_persist_status(phase: &str) -> &'static str {
    match phase {
        "running" | "prewarming" => "running",
        "error" => "error",
        _ => "completed",
    }
}

fn map_live_status(phase: &str) -> &'static str {
    match phase {
        "running" | "prewarming" => "running",
        "error" => "error",
        "completedSuccess" | "completedInterrupted" => "completed",
        _ => "idle",
    }
}

pub(crate) fn task_meta_json(
    ws_str: &str,
    session: &crate::model::SessionSummary,
    index: &crate::task_index::TaskIndex,
) -> Value {
    let mut obj = Map::new();
    obj.insert("taskId".to_owned(), Value::String(session.id.clone()));
    obj.insert(
        "traceId".to_owned(),
        Value::String(format!("trace-{}", session.id)),
    );
    obj.insert("title".to_owned(), Value::String(session.title.clone()));
    obj.insert("workspacePath".to_owned(), Value::String(ws_str.to_owned()));
    obj.insert(
        "workspacePurpose".to_owned(),
        Value::String("project".to_owned()),
    );
    obj.insert("createdAt".to_owned(), json!(session.last_activity_at));
    obj.insert("updatedAt".to_owned(), json!(session.last_activity_at));
    obj.insert("mode".to_owned(), Value::String("build".to_owned()));
    obj.insert(
        "status".to_owned(),
        Value::String(map_persist_status(&session.phase).to_owned()),
    );
    if let Some(unread_at) = index.unread_at(&session.id)
        && unread_at >= 0
    {
        obj.insert("unreadAt".to_owned(), json!(unread_at as u64));
    }
    Value::Object(obj)
}

pub(crate) fn project_task_json(
    ws_str: &str,
    session: &crate::model::SessionSummary,
    index: &crate::task_index::TaskIndex,
    project_id: Option<&str>,
) -> Value {
    let mut base = task_meta_json(ws_str, session, index);
    if let Some(obj) = base.as_object_mut() {
        let project_val = match project_id {
            Some(id) => Value::String(id.to_owned()),
            None => Value::Null,
        };
        obj.insert("projectId".to_owned(), project_val);
        obj.insert("hostId".to_owned(), Value::String("local".to_owned()));
        obj.insert("pinned".to_owned(), json!(index.is_pinned(&session.id)));
        obj.insert("archived".to_owned(), json!(index.is_archived(&session.id)));
    }
    base
}

pub(crate) fn task_list_item_json(
    ws_str: &str,
    session: &crate::model::SessionSummary,
    index: &crate::task_index::TaskIndex,
) -> Value {
    let mut base = task_meta_json(ws_str, session, index);
    if let Some(obj) = base.as_object_mut() {
        obj.insert(
            "sourceAvailability".to_owned(),
            Value::String("online".to_owned()),
        );
        obj.insert(
            "liveStatus".to_owned(),
            Value::String(map_live_status(&session.phase).to_owned()),
        );
        obj.insert(
            "activity".to_owned(),
            json!({
                "phase": session.phase,
                "lastActivityAt": session.last_activity_at,
                "hasBackgroundWork": session.has_background_work,
            }),
        );
    }
    base
}

pub(crate) fn controller_task_row_json(
    ws_str: &str,
    session: &crate::model::SessionSummary,
    index: &crate::task_index::TaskIndex,
) -> Value {
    let pinned = index.is_pinned(&session.id);
    let archived = index.is_archived(&session.id);
    json!({
        "address": {
            "workspacePath": ws_str,
            "taskId": session.id,
        },
        "meta": task_meta_json(ws_str, session, index),
        "membership": {
            "pinned": pinned,
            "archived": archived,
            "active": !archived,
        },
        "sourceAvailability": "online",
        "liveStatus": map_live_status(&session.phase),
        "activity": {
            "phase": session.phase,
            "lastActivityAt": session.last_activity_at,
            "hasBackgroundWork": session.has_background_work,
        },
    })
}

pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ── V4 Attachment Staging, Task Operations, Subagents & Trajectory Helpers ──

struct StagedAttachment {
    file_name: String,
    mime: String,
    total_bytes: u64,
    checksum: Option<String>,
    chunks: BTreeMap<u64, Vec<u8>>,
}

struct CommittedAttachment {
    path: PathBuf,
    mime: String,
    total_bytes: u64,
}

#[derive(Default)]
struct HostAttachmentStore {
    staged: HashMap<(u64, String), StagedAttachment>,
    committed: HashMap<(u64, String), CommittedAttachment>,
}

fn host_attachment_store() -> &'static Mutex<HostAttachmentStore> {
    static STORE: OnceLock<Mutex<HostAttachmentStore>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HostAttachmentStore::default()))
}

fn extract_target_pair<'a>(ctx: &RpcContext<'a>) -> (u64, &'a str) {
    let target = ctx.arg(0).and_then(|v| v.get("target"));
    let row_id = target
        .and_then(|t| t.get("rowId"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let entity_id = target
        .and_then(|t| t.get("entityId"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    (row_id, entity_id)
}

fn extract_optional_attachment_target<'a>(ctx: &RpcContext<'a>) -> Option<(u64, &'a str, usize)> {
    let target = ctx.arg(0).and_then(|v| v.get("target"))?;
    let row_id = target.get("rowId").and_then(Value::as_u64)?;
    let entity_id = target.get("entityId").and_then(Value::as_str)?;
    let index = ctx.param_u64("attachmentIndex").unwrap_or(0) as usize;
    Some((row_id, entity_id, index))
}

fn handle_attachment_begin_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let upload_id = ctx
        .param_str("uploadId")
        .ok_or_else(|| RpcError::invalid_params("missing uploadId"))?;
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    let file_name = ctx.param_str("fileName").unwrap_or("attachment.bin");
    let raw_mime = ctx.param_str("mime").unwrap_or("application/octet-stream");
    let mime = crate::attachment_upload::normalize_mime_type(raw_mime, file_name);
    let total_bytes = ctx.param_u64("totalBytes").unwrap_or(0);
    let total_chunks = ctx.param_u64("totalChunks").unwrap_or(1);
    let checksum = ctx.param_str("checksum").unwrap_or_default();

    if let Some(k) = kernel
        && !session_id.is_empty()
        && let Ok(res) = k.attachment_begin(
            upload_id,
            session_id,
            file_name,
            &mime,
            total_bytes,
            total_chunks,
            checksum,
        )
    {
        return Ok(res);
    }

    let instance_id = ctx.bridge.instance_id();
    let mut store = host_attachment_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    store.staged.insert(
        (instance_id, upload_id.to_owned()),
        StagedAttachment {
            file_name: file_name.to_owned(),
            mime,
            total_bytes,
            checksum: (!checksum.is_empty()).then(|| checksum.to_owned()),
            chunks: BTreeMap::new(),
        },
    );
    Ok(json!({
        "uploadId": upload_id,
        "state": "staging",
        "nextChunkIndex": 0,
    }))
}

fn handle_attachment_chunk_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let upload_id = ctx
        .param_str("uploadId")
        .ok_or_else(|| RpcError::invalid_params("missing uploadId"))?;
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    let chunk_index = ctx.param_u64("chunkIndex").unwrap_or(0);
    let data_base64 = ctx.param_str("dataBase64").unwrap_or_default();

    if let Some(k) = kernel
        && !session_id.is_empty()
        && let Ok(res) = k.attachment_chunk(upload_id, session_id, chunk_index, data_base64)
    {
        return Ok(res);
    }

    let decoded = BASE64_STANDARD
        .decode(data_base64)
        .map_err(|e| RpcError::invalid_params(format!("invalid base64 chunk: {e}")))?;
    let instance_id = ctx.bridge.instance_id();
    let mut store = host_attachment_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let staged = store
        .staged
        .get_mut(&(instance_id, upload_id.to_owned()))
        .ok_or_else(|| RpcError::invalid_params("unknown uploadId"))?;
    staged.chunks.insert(chunk_index, decoded);
    Ok(json!({
        "uploadId": upload_id,
        "nextChunkIndex": chunk_index.saturating_add(1),
    }))
}

fn handle_attachment_commit_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let upload_id = ctx
        .param_str("uploadId")
        .ok_or_else(|| RpcError::invalid_params("missing uploadId"))?;
    let session_id = ctx.param_str("sessionId").unwrap_or_default();

    if let Some(k) = kernel
        && !session_id.is_empty()
        && let Ok(res) = k.attachment_commit(upload_id, session_id)
    {
        return Ok(res);
    }

    let instance_id = ctx.bridge.instance_id();
    let staged = {
        let mut store = host_attachment_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        store
            .staged
            .remove(&(instance_id, upload_id.to_owned()))
            .ok_or_else(|| RpcError::invalid_params("unknown uploadId"))?
    };

    let mut assembled = Vec::with_capacity(staged.total_bytes as usize);
    for (_, chunk) in staged.chunks {
        assembled.extend_from_slice(&chunk);
    }
    crate::attachment_upload::validate_upload_bytes(&assembled)
        .map_err(RpcError::invalid_params)?;

    if let Some(expected) = staged
        .checksum
        .as_deref()
        .and_then(|c| c.strip_prefix("sha256:"))
    {
        let digest = Sha256::digest(&assembled);
        let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(RpcError::invalid_params(
                "attachment sha256 checksum mismatch",
            ));
        }
    }

    let dir = crate::paths::ShellPaths::resolve()
        .map(|p| p.config_dir().join("attachments"))
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-attachments"));
    let _ = std::fs::create_dir_all(&dir);
    let safe_name: String = staged
        .file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe_id: String = upload_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let file_path = dir.join(format!("{safe_id}-{safe_name}"));
    std::fs::write(&file_path, &assembled).map_err(|e| RpcError::internal(e.to_string()))?;

    let reference = format!("att:{upload_id}");
    host_attachment_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .committed
        .insert(
            (instance_id, reference.clone()),
            CommittedAttachment {
                path: file_path,
                mime: staged.mime,
                total_bytes: assembled.len() as u64,
            },
        );
    Ok(json!({ "ref": reference }))
}

fn handle_attachment_abort_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let upload_id = ctx.param_str("uploadId").unwrap_or_default();
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    if let Some(k) = kernel
        && !session_id.is_empty()
        && !upload_id.is_empty()
    {
        let _ = k.attachment_abort(upload_id, session_id);
    }
    if !upload_id.is_empty() {
        host_attachment_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .staged
            .remove(&(ctx.bridge.instance_id(), upload_id.to_owned()));
    }
    Ok(Value::Null)
}

fn lookup_committed_attachment(
    instance_id: u64,
    reference: &str,
) -> Option<(PathBuf, String, u64)> {
    let store = host_attachment_store()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = store.committed.get(&(instance_id, reference.to_owned())) {
        return Some((entry.path.clone(), entry.mime.clone(), entry.total_bytes));
    }
    drop(store);
    let candidate = PathBuf::from(reference);
    if candidate.is_absolute() && candidate.is_file() {
        let len = std::fs::metadata(&candidate).ok()?.len();
        let mime = crate::embedded_assets::mime_for_path(reference).to_owned();
        return Some((candidate, mime, len));
    }
    None
}

fn handle_attachment_preview_source_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    let reference = ctx.param_str("ref").unwrap_or_default();
    let client_mode = ctx.param_str("clientMode").unwrap_or("desktop-continuous");
    let target = extract_optional_attachment_target(ctx);
    if let Some(k) = kernel
        && !session_id.is_empty()
        && !reference.is_empty()
        && let Ok(res) = k.attachment_preview_source(session_id, reference, target, client_mode)
    {
        return Ok(res);
    }
    if client_mode == "desktop-continuous"
        && let Some((path, mime, _)) =
            lookup_committed_attachment(ctx.bridge.instance_id(), reference)
        && mime.starts_with("video/")
    {
        return Ok(json!({
            "kind": "local_path",
            "path": path.to_string_lossy(),
            "mediaType": mime,
        }));
    }
    Ok(json!({ "kind": "chunked" }))
}

fn handle_attachment_read_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
    allow_any_mime: bool,
) -> RpcResult {
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    let reference = ctx
        .param_str("ref")
        .ok_or_else(|| RpcError::invalid_params("missing ref"))?;
    let offset = ctx.param_u64("offset").unwrap_or(0);
    let limit = ctx.param_u64("limit").unwrap_or(512 * 1024);

    if let Some(k) = kernel
        && !session_id.is_empty()
    {
        let kernel_res = if allow_any_mime {
            let (row_id, entity_id) = extract_target_pair(ctx);
            let idx = ctx.param_u64("attachmentIndex").unwrap_or(0) as usize;
            k.conversation_attachment_read(
                session_id,
                (row_id, entity_id),
                idx,
                reference,
                offset,
                limit,
            )
        } else {
            let target = extract_optional_attachment_target(ctx);
            k.attachment_read(session_id, reference, target, offset, limit)
        };
        if let Ok(res) = kernel_res {
            return Ok(res);
        }
    }

    let (path, mime, _) = lookup_committed_attachment(ctx.bridge.instance_id(), reference)
        .ok_or_else(|| RpcError::invalid_params("attachment not found"))?;
    if !allow_any_mime {
        let previewable = mime.starts_with("image/")
            || mime.starts_with("video/")
            || mime == "application/pdf"
            || mime.starts_with("text/plain");
        if !previewable {
            return Err(RpcError::invalid_params(
                "attachment mime is not previewable via attachmentReadV4",
            ));
        }
    }
    let bytes = std::fs::read(&path).map_err(|e| RpcError::internal(e.to_string()))?;
    let total = bytes.len();
    let start = (offset as usize).min(total);
    let end = start.saturating_add(limit as usize).min(total);
    let next_offset = if end < total { json!(end) } else { Value::Null };
    Ok(json!({
        "dataBase64": BASE64_STANDARD.encode(&bytes[start..end]),
        "mediaType": mime,
        "totalBytes": total,
        "nextOffset": next_offset,
    }))
}

fn handle_conversation_attachment_stat_v4(
    ctx: &RpcContext<'_>,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let session_id = ctx.param_str("sessionId").unwrap_or_default();
    let reference = ctx
        .param_str("ref")
        .ok_or_else(|| RpcError::invalid_params("missing ref"))?;
    if let Some(k) = kernel
        && !session_id.is_empty()
    {
        let (row_id, entity_id) = extract_target_pair(ctx);
        let idx = ctx.param_u64("attachmentIndex").unwrap_or(0) as usize;
        if let Ok(res) =
            k.conversation_attachment_stat(session_id, (row_id, entity_id), idx, reference)
        {
            return Ok(res);
        }
    }
    let (path, mime, total_bytes) =
        lookup_committed_attachment(ctx.bridge.instance_id(), reference)
            .ok_or_else(|| RpcError::invalid_params("attachment not found"))?;
    let mtime_ms = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    let mut out = json!({
        "mediaType": mime,
        "totalBytes": total_bytes,
    });
    if let Some(ms) = mtime_ms
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("mtimeMs".to_owned(), json!(ms));
    }
    Ok(out)
}

fn empty_session_subagents_json() -> Value {
    json!({
        "revision": 0,
        "childSessionIds": [],
        "running": [],
        "ended": {
            "total": 0,
            "items": [],
        },
    })
}

fn normalize_session_subagents_json(raw: Value) -> Value {
    if raw.get("revision").is_some()
        && raw.get("childSessionIds").is_some()
        && raw.get("running").is_some()
        && raw.get("ended").is_some()
    {
        return raw;
    }
    let child_ids = raw
        .get("childSessionIds")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let running = raw.get("running").cloned().unwrap_or_else(|| json!([]));
    let ended = raw
        .get("ended")
        .cloned()
        .unwrap_or_else(|| json!({ "total": 0, "items": [] }));
    json!({
        "revision": raw.get("revision").and_then(Value::as_u64).unwrap_or(0),
        "childSessionIds": child_ids,
        "running": running,
        "ended": ended,
    })
}

fn extract_task_id_param<'a>(ctx: &RpcContext<'a>) -> Option<&'a str> {
    ctx.arg(0)
        .and_then(|v| v.get("address"))
        .and_then(|a| a.get("taskId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ctx.param_str("taskId"))
        .or_else(|| ctx.param_str("sessionId"))
}

fn deletion_preview_to_json(task_id: &str, view: &crate::deletion::DeletionPreviewView) -> Value {
    let forks: Vec<Value> = view
        .forks
        .iter()
        .map(|f| json!({ "sessionId": f.session_id, "title": f.title }))
        .collect();
    let retained: Vec<Value> = view
        .retained_artifacts
        .iter()
        .map(|art| {
            let referrers: Vec<Value> = art
                .referrers
                .iter()
                .map(|r| json!({ "sessionId": r.session_id, "title": r.title }))
                .collect();
            json!({
                "sessionId": art.session_id,
                "artifactId": art.artifact_id,
                "fileName": art.file_name,
                "referrers": referrers,
            })
        })
        .collect();
    let mut out = json!({
        "taskId": task_id,
        "revision": view.revision,
        "sessionIds": view.session_ids,
        "forks": forks,
        "retainedArtifacts": retained,
        "deletedFiles": view.deleted_files,
        "incomplete": view.incomplete,
        "completed": view.completed,
    });
    if let Some(reason) = &view.blocked_reason
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("blockedReason".to_owned(), Value::String(reason.clone()));
    }
    out
}

fn deletion_execute_to_json(task_id: &str, view: &crate::deletion::DeletionExecuteView) -> Value {
    let mut out = json!({
        "taskId": task_id,
        "status": view.status,
        "sessionIds": view.session_ids,
        "retainedArtifacts": view.retained_artifacts,
    });
    if let Some(reason) = &view.reason
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("reason".to_owned(), Value::String(reason.clone()));
    }
    out
}

fn fallback_session_state_snapshot(session_id: &str, ws: &Path) -> Value {
    json!({
        "sessionId": session_id,
        "workspacePath": ws.to_string_lossy(),
        "status": "idle",
        "messages": [],
        "revision": 0,
    })
}

fn handle_compact_session(
    ctx: &RpcContext<'_>,
    ws: &Path,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let session_id = extract_task_id_param(ctx)
        .ok_or_else(|| RpcError::invalid_params("missing taskId/sessionId"))?;
    let input_id = ctx.param_str("inputId");
    let instructions = ctx.param_str("instructions");
    let expected_revision = ctx.param_u64("expectedRevision");

    if let Some(k) = kernel {
        let mut req_params = json!({ "sessionId": session_id });
        if let Some(obj) = req_params.as_object_mut() {
            if let Some(id) = input_id {
                obj.insert("inputId".to_owned(), Value::String(id.to_owned()));
            }
            if let Some(instr) = instructions {
                obj.insert("instructions".to_owned(), Value::String(instr.to_owned()));
            }
            if let Some(rev) = expected_revision {
                obj.insert("expectedRevision".to_owned(), json!(rev));
            }
        }
        let outcome = k
            .request("session/compact", req_params)
            .or_else(|_| k.compact_session(session_id));
        if let Ok(res) = outcome {
            if res.get("response").is_some() && res.get("snapshot").is_some() {
                return Ok(res);
            }
            let mut compact_obj = json!({ "state": "accepted" });
            if let Some(id) = input_id
                && let Some(obj) = compact_obj.as_object_mut()
            {
                obj.insert("inputId".to_owned(), Value::String(id.to_owned()));
            }
            if let Some(op_id) = res.get("operationId").and_then(Value::as_str)
                && let Some(obj) = compact_obj.as_object_mut()
            {
                obj.insert("operationId".to_owned(), Value::String(op_id.to_owned()));
            }
            return Ok(json!({
                "response": "Compaction started.",
                "snapshot": fallback_session_state_snapshot(session_id, ws),
                "compact": compact_obj,
            }));
        }
    }

    Ok(json!({
        "response": "Session compaction unavailable without active kernel.",
        "snapshot": fallback_session_state_snapshot(session_id, ws),
    }))
}

fn handle_goal_session(
    ctx: &RpcContext<'_>,
    ws: &Path,
    kernel: Option<&crate::kernel::KernelClient>,
) -> RpcResult {
    let session_id = extract_task_id_param(ctx)
        .ok_or_else(|| RpcError::invalid_params("missing taskId/sessionId"))?;
    let action = ctx.param_str("action").unwrap_or("show");
    let objective = ctx.param_str("objective").unwrap_or_default();
    let input_id = ctx.param_str("inputId");
    let expected_revision = ctx.param_u64("expectedRevision").unwrap_or(0);

    if let Some(k) = kernel {
        let mut req_params = json!({
            "sessionId": session_id,
            "action": action,
        });
        if let Some(obj) = req_params.as_object_mut() {
            if !objective.is_empty() {
                obj.insert("objective".to_owned(), Value::String(objective.to_owned()));
            }
            if let Some(id) = input_id {
                obj.insert("inputId".to_owned(), Value::String(id.to_owned()));
            }
            if expected_revision > 0 {
                obj.insert("expectedRevision".to_owned(), json!(expected_revision));
            }
        }
        let outcome = match action {
            "pause" => k
                .request("session/goal", req_params)
                .or_else(|_| k.pause_goal(session_id, expected_revision)),
            "resume" => k
                .request("session/goal", req_params)
                .or_else(|_| k.resume_goal(session_id, expected_revision)),
            "set" | "replace" => k.request("session/goal", req_params).or_else(|_| {
                k.send_goal_command(
                    session_id, objective, objective, None, None, None, None, None,
                )
            }),
            _ => k.request("session/goal", req_params),
        };
        if let Ok(res) = outcome {
            if res.get("response").is_some() && res.get("snapshot").is_some() {
                return Ok(res);
            }
            return Ok(json!({
                "response": format!("Goal action `{action}` processed."),
                "snapshot": fallback_session_state_snapshot(session_id, ws),
                "startedTurn": matches!(action, "set" | "replace" | "resume"),
            }));
        }
    }

    Ok(json!({
        "response": format!("Goal action `{action}` unavailable without active kernel."),
        "snapshot": fallback_session_state_snapshot(session_id, ws),
        "startedTurn": false,
    }))
}

fn trajectory_part_to_json(part: &crate::trajectory::TrajectoryPart) -> Value {
    match part {
        crate::trajectory::TrajectoryPart::Text { text } => {
            json!({ "kind": "text", "text": text })
        }
        crate::trajectory::TrajectoryPart::Reasoning { text } => {
            json!({ "kind": "reasoning", "text": text })
        }
        crate::trajectory::TrajectoryPart::ToolCall {
            tool_call_id,
            tool_name,
            input,
        } => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), Value::String("tool-call".to_owned()));
            if let Some(id) = tool_call_id {
                obj.insert("toolCallId".to_owned(), Value::String(id.clone()));
            }
            obj.insert("toolName".to_owned(), Value::String(tool_name.clone()));
            obj.insert("input".to_owned(), input.clone());
            Value::Object(obj)
        }
        crate::trajectory::TrajectoryPart::ToolResult {
            tool_call_id,
            tool_name,
            output,
        } => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), Value::String("tool-result".to_owned()));
            if let Some(id) = tool_call_id {
                obj.insert("toolCallId".to_owned(), Value::String(id.clone()));
            }
            if let Some(name) = tool_name {
                obj.insert("toolName".to_owned(), Value::String(name.clone()));
            }
            obj.insert("output".to_owned(), output.clone());
            Value::Object(obj)
        }
        crate::trajectory::TrajectoryPart::Image { media_type } => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), Value::String("image".to_owned()));
            if let Some(mt) = media_type {
                obj.insert("mediaType".to_owned(), Value::String(mt.clone()));
            }
            Value::Object(obj)
        }
        crate::trajectory::TrajectoryPart::Unknown { raw } => {
            json!({ "kind": "unknown", "raw": raw })
        }
    }
}

fn model_trajectory_to_json(trajectory: &crate::trajectory::ModelTrajectory) -> Value {
    let records: Vec<Value> = trajectory
        .records
        .iter()
        .map(|rec| {
            let messages: Vec<Value> = rec
                .messages
                .iter()
                .map(|msg| {
                    let parts: Vec<Value> = msg.parts.iter().map(trajectory_part_to_json).collect();
                    json!({ "role": msg.role, "parts": parts })
                })
                .collect();
            let mut model_obj = Map::new();
            if let Some(v) = &rec.model.model_id {
                model_obj.insert("modelId".to_owned(), Value::String(v.clone()));
            }
            if let Some(v) = &rec.model.provider_id {
                model_obj.insert("providerId".to_owned(), Value::String(v.clone()));
            }
            if let Some(v) = &rec.model.role {
                model_obj.insert("role".to_owned(), Value::String(v.clone()));
            }
            if let Some(v) = &rec.model.source {
                model_obj.insert("source".to_owned(), Value::String(v.clone()));
            }

            let mut call_source_obj = Map::new();
            call_source_obj.insert(
                "kind".to_owned(),
                Value::String(rec.call_source.kind.clone()),
            );
            if let Some(qs) = &rec.call_source.query_source {
                call_source_obj.insert("querySource".to_owned(), Value::String(qs.clone()));
            }

            let mut record_obj = Map::new();
            record_obj.insert(
                "requestId".to_owned(),
                Value::String(rec.request_id.clone()),
            );
            record_obj.insert("attempt".to_owned(), json!(rec.attempt));
            record_obj.insert(
                "startedAt".to_owned(),
                Value::String(rec.started_at.clone()),
            );
            if let Some(v) = &rec.completed_at {
                record_obj.insert("completedAt".to_owned(), Value::String(v.clone()));
            }
            if let Some(v) = rec.duration_ms {
                record_obj.insert("durationMs".to_owned(), json!(v));
            }
            if let Some(v) = &rec.turn_id {
                record_obj.insert("turnId".to_owned(), Value::String(v.clone()));
            }
            if let Some(v) = &rec.trace_id {
                record_obj.insert("traceId".to_owned(), Value::String(v.clone()));
            }
            record_obj.insert("callSource".to_owned(), Value::Object(call_source_obj));
            record_obj.insert("model".to_owned(), Value::Object(model_obj));
            record_obj.insert(
                "request".to_owned(),
                json!({
                    "messages": messages,
                    "toolNames": rec.tool_names,
                }),
            );

            if let Some(resp) = &rec.response {
                let tool_calls: Vec<Value> = resp
                    .tool_calls
                    .iter()
                    .map(trajectory_part_to_json)
                    .collect();
                let mut resp_obj = Map::new();
                if let Some(v) = &resp.finish_reason {
                    resp_obj.insert("finishReason".to_owned(), Value::String(v.clone()));
                }
                if let Some(v) = &resp.text {
                    resp_obj.insert("text".to_owned(), Value::String(v.clone()));
                }
                if let Some(v) = &resp.reasoning_text {
                    resp_obj.insert("reasoningText".to_owned(), Value::String(v.clone()));
                }
                resp_obj.insert("toolCalls".to_owned(), Value::Array(tool_calls));
                if let Some(usage) = &resp.usage {
                    let mut u = Map::new();
                    if let Some(v) = usage.input_tokens {
                        u.insert("inputTokens".to_owned(), json!(v));
                    }
                    if let Some(v) = usage.output_tokens {
                        u.insert("outputTokens".to_owned(), json!(v));
                    }
                    if let Some(v) = usage.total_tokens {
                        u.insert("totalTokens".to_owned(), json!(v));
                    }
                    if let Some(v) = usage.cache_read_tokens {
                        u.insert("cacheReadTokens".to_owned(), json!(v));
                    }
                    if let Some(v) = usage.reasoning_tokens {
                        u.insert("reasoningTokens".to_owned(), json!(v));
                    }
                    resp_obj.insert("usage".to_owned(), Value::Object(u));
                }
                if let Some(v) = &resp.response_id {
                    resp_obj.insert("responseId".to_owned(), Value::String(v.clone()));
                }
                if let Some(v) = &resp.model_id {
                    resp_obj.insert("modelId".to_owned(), Value::String(v.clone()));
                }
                record_obj.insert("response".to_owned(), Value::Object(resp_obj));
            }

            if let Some(err) = &rec.error {
                let mut err_obj = Map::new();
                err_obj.insert("name".to_owned(), Value::String(err.name.clone()));
                err_obj.insert("message".to_owned(), Value::String(err.message.clone()));
                if let Some(stack) = &err.stack {
                    err_obj.insert("stack".to_owned(), Value::String(stack.clone()));
                }
                record_obj.insert("error".to_owned(), Value::Object(err_obj));
            }
            Value::Object(record_obj)
        })
        .collect();

    json!({
        "taskId": trajectory.task_id,
        "available": trajectory.available,
        "records": records,
        "sourceFiles": trajectory.source_files,
        "truncated": trajectory.truncated,
    })
}

#[cfg(test)]
mod tests {
    use crate::rpc_bridge::RpcBridgeConfig;

    use super::*;

    fn test_bridge(ws: PathBuf, snapshot_mode: bool) -> std::sync::Arc<RpcBridge> {
        RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(ws),
            snapshot_mode,
            snapshot_scene: None,
            app_version: "4.3.0-test".to_owned(),
            device_id: "dev-rpc-mod-test".to_owned(),
            shell_sender: None,
        })
        .expect("start test bridge")
    }

    #[test]
    fn file_read_file_range_returns_base64_framed_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "nibi-rpc-file-range-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file = dir.join("sample.pdf");
        std::fs::write(&file, b"%PDF-1.7\nhello-world").expect("write sample");

        let bridge = test_bridge(dir.clone(), true);
        let args = vec![json!({
            "path": file.to_string_lossy(),
            "offset": 5,
            "length": 8,
        })];
        let ctx = RpcContext {
            bridge: &bridge,
            args: &args,
        };
        let res = dispatch_service(&ctx, "file", "readFileRange").expect("readFileRange");
        let b64 = res["__nibiBytesBase64"].as_str().expect("base64 field");
        let decoded = BASE64_STANDARD.decode(b64).expect("decode base64");
        assert_eq!(decoded, b"1.7\nhell");

        bridge.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagents_usage_and_broadcast_claims_match_wire_contracts() {
        let bridge = test_bridge(std::env::temp_dir(), true);

        let sub_args = vec![json!({ "sessionId": "sess-1" })];
        let sub_ctx = RpcContext {
            bridge: &bridge,
            args: &sub_args,
        };
        let subagents = dispatch_service(&sub_ctx, "nibi-agent", "listSessionSubagents")
            .expect("listSessionSubagents");
        assert_eq!(subagents["revision"], json!(0));
        assert!(subagents["childSessionIds"].is_array());
        assert!(subagents["running"].is_array());
        assert_eq!(subagents["ended"]["total"], json!(0));
        assert!(subagents["ended"]["items"].is_array());

        let usage_args = vec![json!({ "range": "7d", "timeZone": "UTC" })];
        let usage_ctx = RpcContext {
            bridge: &bridge,
            args: &usage_args,
        };
        let usage = dispatch_service(&usage_ctx, "usage-stats", "getAppUsageSnapshot")
            .expect("getAppUsageSnapshot");
        assert_eq!(usage["source"], json!("agent-db"));
        assert_eq!(usage["range"], json!("7d"));
        assert!(usage["summary"]["totalTokens"].is_number());
        assert!(usage["heatmap"]["weeks"].is_array());
        assert!(usage["dailyModelUsage"].is_array());
        assert!(usage["models"].is_array());
        assert!(usage["tools"].is_array());

        let claim_args = vec![json!("sync:test-key")];
        let claim_ctx = RpcContext {
            bridge: &bridge,
            args: &claim_args,
        };
        let acquired =
            dispatch_service(&claim_ctx, "broadcast", "acquireClaim").expect("acquireClaim");
        assert_eq!(acquired["status"], json!("acquired"));
        let lease = acquired["lease"].clone();
        let busy = dispatch_service(&claim_ctx, "broadcast", "acquireClaim").expect("busy claim");
        assert_eq!(busy["status"], json!("busy"));

        let commit_args = vec![lease];
        let commit_ctx = RpcContext {
            bridge: &bridge,
            args: &commit_args,
        };
        dispatch_service(&commit_ctx, "broadcast", "commitClaim").expect("commitClaim");
        let committed =
            dispatch_service(&claim_ctx, "broadcast", "acquireClaim").expect("committed claim");
        assert_eq!(committed["status"], json!("committed"));

        let about = about_info_json();
        assert!(about["version"].is_string());

        bridge.shutdown();
    }

    #[test]
    fn v4_attachment_staging_and_read_roundtrip() {
        let bridge = test_bridge(std::env::temp_dir(), true);
        let payload = b"hello v4 attachment";
        let digest = Sha256::digest(payload);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let checksum = format!("sha256:{hex}");

        let begin_args = vec![json!({
            "connectionId": "conn-1",
            "uploadId": "up-test-1",
            "sessionId": "sess-test-1",
            "fileName": "note.txt",
            "mime": "text/plain",
            "totalBytes": payload.len(),
            "totalChunks": 1,
            "checksum": checksum,
        })];
        let begin_res = dispatch_service(
            &RpcContext {
                bridge: &bridge,
                args: &begin_args,
            },
            "nibi-agent",
            "attachmentBeginV4",
        )
        .expect("begin");
        assert_eq!(begin_res["state"], json!("staging"));

        let chunk_args = vec![json!({
            "connectionId": "conn-1",
            "uploadId": "up-test-1",
            "sessionId": "sess-test-1",
            "chunkIndex": 0,
            "dataBase64": BASE64_STANDARD.encode(payload),
        })];
        let chunk_res = dispatch_service(
            &RpcContext {
                bridge: &bridge,
                args: &chunk_args,
            },
            "nibi-agent",
            "attachmentChunkV4",
        )
        .expect("chunk");
        assert_eq!(chunk_res["nextChunkIndex"], json!(1));

        let commit_args = vec![json!({
            "connectionId": "conn-1",
            "uploadId": "up-test-1",
            "sessionId": "sess-test-1",
        })];
        let commit_res = dispatch_service(
            &RpcContext {
                bridge: &bridge,
                args: &commit_args,
            },
            "nibi-agent",
            "attachmentCommitV4",
        )
        .expect("commit");
        let att_ref = commit_res["ref"].as_str().expect("ref").to_owned();

        let read_args = vec![json!({
            "sessionId": "sess-test-1",
            "ref": att_ref,
            "offset": 0,
            "limit": 1024,
        })];
        let read_res = dispatch_service(
            &RpcContext {
                bridge: &bridge,
                args: &read_args,
            },
            "nibi-agent",
            "attachmentReadV4",
        )
        .expect("read");
        let decoded = BASE64_STANDARD
            .decode(read_res["dataBase64"].as_str().expect("dataBase64"))
            .expect("decode");
        assert_eq!(decoded, payload);
        assert_eq!(read_res["nextOffset"], Value::Null);

        bridge.shutdown();
    }
}
