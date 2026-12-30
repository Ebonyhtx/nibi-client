//! 纯 Rust JSON-RPC 2.0 业务与平台分发器。
//!
//! 覆盖全部 `domain: "platform"` 命令与全部 `domain: "service"` 频道（同时兼容标准
//! kebab-case `ServiceChannels` 名称与 camelCase 别名），直接由本仓纯 Rust 后端模块与
//! `KernelClient`（`nibi-rs app-server --stdio --surface desktop`）驱动。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::PoisonError;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Map, Value, json};

use crate::rpc_bridge::{ByoRelayRuntimeState, RpcBridge, ShellCommand};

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
    fn arg(&self, index: usize) -> Option<&'a Value> {
        self.args.get(index)
    }

    fn arg_str(&self, index: usize) -> Option<&'a str> {
        self.arg(index).and_then(Value::as_str)
    }

    fn param_str(&self, key: &str) -> Option<&'a str> {
        self.arg(0)
            .and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn workspace_path(&self) -> PathBuf {
        if let Some(raw) = self
            .param_str("workspacePath")
            .or_else(|| self.param_str("rootPath"))
            .or_else(|| self.param_str("cwd"))
            .or_else(|| self.param_str("path"))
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
        other => other,
    }
}

// ── Platform Domain Dispatch ─────────────────────────────────────────────────

pub fn dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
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
        "saveFile" => handle_save_file(ctx),
        "createTempTextAttachment" => handle_create_temp_text_attachment(ctx),
        "materializeWorkflowArtifactFile" => handle_materialize_artifact_file(ctx),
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
            let path = ctx
                .arg_str(0)
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            crate::platform::reveal_in_file_manager(Path::new(path)).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "openExternalFile" => {
            let path = ctx
                .arg_str(0)
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            open_local_file_default_app(Path::new(path)).map_err(RpcError::internal)?;
            Ok(Value::Null)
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
        "startWebRemoteControl" => handle_start_byo_relay(ctx),
        "stopWebRemoteControl" => handle_stop_byo_relay(ctx),
        "getWebRemoteControlStatus" => Ok(serialize_relay_status(
            &ctx.bridge
                .relay_state()
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )),
        "getUpdateState" => Ok(json!({
            "kind": "idle",
            "enabled": true,
            "currentVersion": crate::about::product_version(),
        })),
        "downloadUpdate" | "cancelUpdateDownload" | "openUpdateStatusWindow" => Ok(Value::Null),
        "quitAndInstallUpdate" => {
            ctx.bridge.send_shell_command(ShellCommand::CloseWindow);
            Ok(Value::Null)
        }
        "getAutoUpdatePreferences" => {
            let s = crate::settings::load_settings();
            Ok(json!({
                "autoDownloadAndInstallUpdates": s.auto_download_and_install_updates,
                "receivePreviewUpdates": s.receive_preview_updates,
            }))
        }
        "setAutoDownloadAndInstallUpdates" => {
            let enabled = ctx.arg(0).and_then(Value::as_bool).unwrap_or(false);
            let _ = crate::settings::update_field(
                "autoDownloadAndInstallUpdates",
                Some(json!(enabled)),
            );
            Ok(Value::Null)
        }
        "skipUpdateVersion" => {
            if let Some(version) = ctx.arg_str(0) {
                let _ = crate::settings::update_skipped_update_version(
                    crate::updater::ReleaseChannel::Stable,
                    Some(version),
                );
            }
            Ok(Value::Null)
        }
        "acknowledgePostUpdateReleaseNotes" => {
            let _ = crate::settings::update_pending_post_update_release_notes(None);
            Ok(Value::Null)
        }
        "getPreinstalledToolsState" => Ok(load_preinstalled_tools_json()),
        "removePreinstalledToolEntry" => {
            let tool_id = ctx.arg_str(0).unwrap_or_default();
            if let Some(paths) = crate::paths::ShellPaths::resolve() {
                let release = crate::preinstalled_tools::resolve_release_from_env(
                    &crate::preinstalled_tools::current_env_pairs(),
                );
                let _ = crate::preinstalled_tools::remove_tool_entries(
                    &paths.nibi_data_root(),
                    release,
                    tool_id,
                    crate::preinstalled_tools::host_platform(),
                );
            }
            Ok(load_preinstalled_tools_json())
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
        "getDesktopSessionActivity" => Ok(json!({ "runningAgentSessionCount": 0 })),
        "getNibiStdioTapDevState" => Ok(json!({
            "enabled": false,
            "visible": false,
            "logDir": "",
            "statePath": "",
        })),
        "getDeviceId" => Ok(Value::String(ctx.bridge.device_id().to_owned())),
        "resolveBrowserLocalPreviewUrl" => {
            let input = ctx.arg_str(0).unwrap_or_default();
            match ctx.bridge.preview_key().resolve_navigation(input) {
                Ok(url) => Ok(json!({ "success": true, "url": url })),
                Err(error) => Ok(json!({ "success": false, "error": error })),
            }
        }
        "getEmbeddedBrowserSitePermissions" => {
            let store = load_site_permission_store();
            Ok(site_permissions_to_json(&store))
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
                        let _ =
                            store.write(origin, perm, crate::browser::SitePermissionValue::Allow);
                    }
                    "deny" => {
                        let _ =
                            store.write(origin, perm, crate::browser::SitePermissionValue::Deny);
                    }
                    _ => {
                        let _ = store.remove(origin, perm);
                    }
                }
            }
            Ok(site_permissions_to_json(&store))
        }
        "clearEmbeddedBrowserSitePermissions" => {
            let mut store = load_site_permission_store();
            let _ = store.clear();
            Ok(site_permissions_to_json(&store))
        }
        "resetEmbeddedBrowserSitePermission" => {
            let mut store = load_site_permission_store();
            if let Some(origin) = ctx.param_str("origin") {
                let _ = store.remove_origin(origin);
            }
            Ok(site_permissions_to_json(&store))
        }
        "getInstalledEditors" => Ok(json!(detect_installed_editors())),
        "openInEditor" => {
            let editor_id = ctx.arg_str(0).unwrap_or("code");
            let path = ctx.arg_str(1).unwrap_or_default();
            let _ = launch_editor(editor_id, path);
            Ok(Value::Null)
        }
        "loadMcpFromUserDirectory" => {
            let ws = ctx.workspace_path();
            if let Some(ext) = crate::extensions::ExtensionPaths::resolve(&ws)
                && let Ok(snap) = crate::extensions::load_snapshot(&ext, &[])
            {
                let servers: Map<String, Value> = snap
                    .mcp_servers
                    .into_iter()
                    .map(|srv| {
                        (
                            srv.name,
                            json!({
                                "config": srv.config,
                                "enabled": srv.enabled,
                                "source": srv.source,
                            }),
                        )
                    })
                    .collect();
                return Ok(json!({ "mcpServers": Value::Object(servers) }));
            }
            Ok(json!({ "mcpServers": {} }))
        }
        "saveMcpToUserDirectory" => Ok(json!({ "success": true })),
        "isDockerAvailable" => Ok(json!(command_exists("docker"))),
        "listWSLDistros" | "listDockerContainers" | "listSSHConfigAliases" => Ok(json!([])),
        "notifyRendererReady"
        | "syncTelemetryContext"
        | "reportTelemetryEvent"
        | "reportArmsCustomEvent"
        | "reportLocalTtftBatch"
        | "reportRendererActionTraceBatch"
        | "reportRendererHeapSample"
        | "showTaskNotification"
        | "setShortcutRecordingActive"
        | "syncWebRemoteControlWorkspaces"
        | "notifyWebRemoteControlAuthStateChanged"
        | "registerOAuthState"
        | "completeOAuthFromWebview"
        | "setAuthWebviewTicket"
        | "log"
        | "cancelPendingRemoteConnection"
        | "disposeRemoteSession"
        | "resolveEmbeddedBrowserPermissionPrompt"
        | "browserViewScreenshotSurfaceReady" => Ok(Value::Null),
        "getRendererActionTraceConfig" => Ok(json!({ "enabled": false })),
        "browserViewRestoreTabs" => Ok(json!([])),
        "browserViewDetachGuest" => Ok(json!(false)),
        "importChromeBrowserData" | "clearEmbeddedBrowserData" => Ok(json!({ "ok": true })),
        "captureWindowScreenshot" | "getApplicationIcon" => Ok(Value::Null),
        _ => Ok(Value::Null),
    }
}

fn dispatch_desktop_command(ctx: &RpcContext<'_>, command: &str) -> RpcResult {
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
        "showAbout" => {
            let info = crate::about::AboutInfo::current();
            Ok(json!({
                "version": info.version,
                "commit": info.commit,
                "buildTime": info.build_time,
                "environment": info.environment,
                "copyrightYear": info.copyright_year,
            }))
        }
        "checkForUpdates" => {
            ctx.bridge.push_platform_event(
                "updateCheckResult",
                json!({
                    "kind": "up-to-date",
                    "currentVersion": crate::about::product_version(),
                }),
            );
            Ok(Value::Null)
        }
        "getCuaOsSupport" => Ok(json!({ "kind": "not-applicable" })),
        _ => Ok(Value::Null),
    }
}

// ── Service Domain Dispatch ──────────────────────────────────────────────────

pub fn dispatch_service(ctx: &RpcContext<'_>, raw_service: &str, method: &str) -> RpcResult {
    match canonical_service_name(raw_service) {
        "setting" => dispatch_setting_service(ctx, method),
        "credential" => dispatch_credential_service(ctx, method),
        "file" => dispatch_file_service(ctx, method),
        "file-watcher" => dispatch_file_watcher_service(ctx, method),
        "media-preview" => dispatch_media_preview_service(ctx, method),
        "git" => dispatch_git_service(ctx, method),
        "git-checkpoint" => dispatch_git_checkpoint_service(ctx, method),
        "managed-worktrees" => dispatch_managed_worktrees_service(ctx, method),
        "terminal" => dispatch_terminal_service(ctx, method),
        "system" => dispatch_system_service(ctx, method),
        "project" | "window-project" => dispatch_project_service(ctx, method),
        "task-groups" => dispatch_task_groups_service(ctx, method),
        "nibi-agent" | "nibi-session" => dispatch_agent_service(ctx, method),
        "nibi-task" | "window-controller" => dispatch_task_controller_service(ctx, method),
        "provider-settings" => dispatch_provider_settings_service(ctx, method),
        "model-selection" => dispatch_model_selection_service(ctx, method),
        "onboarding-record" => dispatch_onboarding_record_service(ctx, method),
        "broadcast" => dispatch_broadcast_service(ctx, method),
        "plugins" | "plugin-management" => dispatch_plugins_service(ctx, method),
        "skills" | "commands" | "subagents" | "hooks" | "memory" | "output-style"
        | "settings-sync" | "skill-sync" | "mcp-sync" | "plugin-sync" => {
            dispatch_extensions_service(ctx, canonical_service_name(raw_service), method)
        }
        "usage-stats" => dispatch_usage_stats_service(ctx, method),
        "bots" => dispatch_bots_service(ctx, method),
        "cua-permission" => dispatch_cua_permission_service(ctx, method),
        "conversation-share" => dispatch_share_service(ctx, method),
        "feedback" => dispatch_feedback_service(ctx, method),
        "oauth" => dispatch_oauth_service(ctx, method),
        "client-config" => Ok(json!({
            "fetchedAt": now_millis(),
            "configs": {},
        })),
        "client-scenes" => Ok(json!({ "scenes": [] })),
        "cloud-content" => Ok(json!({ "items": [] })),
        "marketing-touch" => Ok(json!({ "touches": [] })),
        "remote-projects" | "window-remote-projects" | "source-server-management" => {
            dispatch_remote_service(ctx, method)
        }
        "source-server-workspace" => Ok(json!({
            "workspacePath": ctx.workspace_path().to_string_lossy(),
            "workspaceIdentity": Value::Null,
        })),
        "prompt-attachment-transfer" => Ok(json!({ "staged": true })),
        "plugin-ui-bridge" => match method {
            "listSurfaces" => Ok(json!([])),
            _ => Ok(json!({ "ok": true, "items": [], "surfaces": [] })),
        },
        "gen-ui" => match method {
            "listState" => Ok(json!([])),
            _ => Ok(json!({ "ok": true, "items": [], "surfaces": [] })),
        },
        "project-sync" => match method {
            "listProjects" => Ok(json!([])),
            _ => Ok(json!({ "ok": true, "items": [], "surfaces": [] })),
        },
        "plugin-ui-sampling"
        | "plugin-ui-app-tools"
        | "app-control-navigation"
        | "provider-provisioning-target"
        | "window-project-changes"
        | "cua-pip-session" => Ok(json!({ "ok": true, "items": [], "surfaces": [] })),
        _ => Ok(Value::Null),
    }
}

fn load_settings_json() -> Value {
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

fn dispatch_credential_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "load" => {
            let key = ctx
                .arg_str(0)
                .ok_or_else(|| RpcError::invalid_params("missing credential key"))?;
            let val = crate::credentials::load_credential(key).map_err(RpcError::internal)?;
            Ok(val.map(Value::String).unwrap_or(Value::Null))
        }
        "save" | "delete" => Ok(Value::Null),
        _ => Ok(Value::Null),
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
            let include_hidden = ctx
                .arg(0)
                .and_then(|v| v.get("includeHidden"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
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
            let paths = ctx
                .arg(0)
                .and_then(|v| v.get("paths"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let out: Vec<Value> = paths
                .iter()
                .filter_map(Value::as_str)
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
            let offset = ctx
                .arg(0)
                .and_then(|v| v.get("offset"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let length = ctx
                .arg(0)
                .and_then(|v| v.get("length"))
                .and_then(Value::as_u64)
                .unwrap_or(512 * 1024) as usize;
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
            let max_bytes = ctx
                .arg(0)
                .and_then(|v| v.get("maxBytes"))
                .and_then(Value::as_u64)
                .unwrap_or(8 * 1024 * 1024) as usize;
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
            let offset = ctx
                .arg(0)
                .and_then(|v| v.get("offset"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let length = ctx
                .arg(0)
                .and_then(|v| v.get("length"))
                .and_then(Value::as_u64)
                .unwrap_or(64 * 1024) as usize;
            let bytes = std::fs::read(path_str).map_err(|e| RpcError::internal(e.to_string()))?;
            let start = offset.min(bytes.len());
            let end = start.saturating_add(length).min(bytes.len());
            Ok(json!(bytes[start..end]))
        }
        "searchWorkspaceFiles" => {
            let root = ctx
                .param_str("rootPath")
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let query = ctx.param_str("query").unwrap_or_default();
            let limit = ctx
                .arg(0)
                .and_then(|v| v.get("limit"))
                .and_then(Value::as_u64)
                .unwrap_or(100) as usize;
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
        "listWorkspaceFilesLength" => Ok(json!(0)),
        "listWorkspaceFilesRange" => Ok(Value::String(String::new())),
        "readWorkspaceFileSearchIgnore" => {
            let root = ctx.param_str("rootPath").map(PathBuf::from).unwrap_or(ws);
            let file = root.join(".nibiignore");
            if let Ok(content) = std::fs::read_to_string(&file) {
                Ok(json!({ "content": content, "source": "file" }))
            } else {
                Ok(json!({ "content": "node_modules/\ntarget/\n.git/\n", "source": "template" }))
            }
        }
        "applyWorkspaceFileSearchIgnoreTransform" => {
            Ok(json!({ "content": "node_modules/\ntarget/\n.git/\n" }))
        }
        "writeWorkspaceFileSearchIgnore" => {
            let root = ctx.param_str("rootPath").map(PathBuf::from).unwrap_or(ws);
            let content = ctx.param_str("content").unwrap_or_default();
            std::fs::write(root.join(".nibiignore"), content)
                .map_err(|e| RpcError::internal(e.to_string()))?;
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

fn dispatch_file_watcher_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "watch" => {
            let path = ctx
                .param_str("path")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.bridge.current_workspace());
            let id = ctx.bridge.register_watcher(path);
            Ok(json!({ "id": id }))
        }
        "unwatch" => {
            if let Some(id) = ctx.param_str("id") {
                ctx.bridge.unregister_watcher(id);
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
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
                .arg(0)
                .and_then(|v| v.get("maxCount").or_else(|| v.get("limit")))
                .and_then(Value::as_u64)
                .unwrap_or(60) as usize;
            let skip = ctx
                .arg(0)
                .and_then(|v| v.get("skip"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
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
        "getIgnoredPaths" => Ok(json!([])),
        "getDiff" => {
            let path = ctx.param_str("path").unwrap_or_default();
            let staged = ctx
                .arg(0)
                .and_then(|v| v.get("staged"))
                .and_then(Value::as_bool)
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
            for path in paths {
                let change = synthetic_git_change(path, false);
                crate::git::discard(&ws, &change, false).map_err(RpcError::internal)?;
            }
            Ok(Value::Null)
        }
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
            let include_comparison = ctx
                .arg(0)
                .and_then(|v| v.get("includeBranchComparison"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(json!({
                "summary": build_git_repository_summary(&ws),
                "identity": build_git_identity_json(),
                "unstagedChanges": build_git_file_changes(&ws, Some("unstaged")),
                "stagedChanges": build_git_file_changes(&ws, Some("staged")),
                "branchComparison": if include_comparison {
                    build_git_branch_comparison(&ws)
                } else {
                    Value::Null
                },
            }))
        }
        "getIdentity" => Ok(build_git_identity_json()),
        "listManagedWorktrees" => Ok(json!([])),
        _ => Ok(Value::Null),
    }
}

fn build_git_identity_json() -> Value {
    json!({
        "userName": "NIBI Snapshot",
        "userEmail": "snapshot@nibi.local",
        "nameSource": "local",
        "emailSource": "local",
        "scopeLabel": Value::Null,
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

fn dispatch_git_checkpoint_service(_ctx: &RpcContext<'_>, _method: &str) -> RpcResult {
    Ok(json!({ "checkpoints": [] }))
}

fn dispatch_managed_worktrees_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "list" | "listWorktrees" | "getGroups" | "listCreations" => Ok(json!([])),
        _ => Ok(Value::Null),
    }
}

fn dispatch_terminal_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let svc = ctx.bridge.terminal_service();
    match method {
        "create" => {
            let cols = ctx
                .arg(0)
                .and_then(|v| v.get("cols"))
                .and_then(Value::as_u64)
                .unwrap_or(100) as u16;
            let rows = ctx
                .arg(0)
                .and_then(|v| v.get("rows"))
                .and_then(Value::as_u64)
                .unwrap_or(28) as u16;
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
            let cols = ctx
                .arg(0)
                .and_then(|v| v.get("cols"))
                .and_then(Value::as_u64)
                .unwrap_or(100) as u16;
            let rows = ctx
                .arg(0)
                .and_then(|v| v.get("rows"))
                .and_then(Value::as_u64)
                .unwrap_or(28) as u16;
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
            let include_hidden = ctx
                .arg(0)
                .and_then(|v| v.get("includeHidden"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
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
        _ => Ok(Value::Null),
    }
}

fn dispatch_agent_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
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
        "initializeConversationV4" | "setConnectionFlowStateV4" => Ok(Value::Null),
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
            let before = ctx
                .arg(0)
                .and_then(|v| v.get("beforeRowId"))
                .and_then(Value::as_u64);
            let limit = ctx
                .arg(0)
                .and_then(|v| v.get("limit"))
                .and_then(Value::as_u64)
                .unwrap_or(50);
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
        "listSavedWorkflows" => {
            if let Some(k) = &kernel
                && let Ok(res) = k.list_workflows(&ws, "all")
            {
                return Ok(res);
            }
            Ok(json!({ "workflows": [] }))
        }
        "listPlugins"
        | "getPluginsOverview"
        | "getPluginsBootstrap"
        | "getPluginsAudit"
        | "addPluginMarketplace"
        | "removePluginMarketplace"
        | "updatePluginMarketplace" => dispatch_plugins_service(ctx, method),
        "conversationWorkflowRunsV4" | "listSavedWorkflowRuns" => Ok(json!({ "runs": [] })),
        "conversationPlansV4" => Ok(json!({
            "plans": [],
            "atSeq": 0,
            "atLogEpoch": "snapshot-epoch-1",
        })),
        "conversationFileChangesV4" => Ok(json!({
            "files": 0,
            "additions": 0,
            "deletions": 0,
            "state": "active",
            "items": [],
        })),
        "conversationWorkflowRunEventsV4" => Ok(json!({ "events": [], "hasMore": false })),
        "conversationWorkflowRunArtifactsV4" => Ok(json!({ "artifacts": [] })),
        "conversationWorkflowRunArtifactDataV4" => Ok(json!({ "items": [], "hasMore": false })),
        "conversationWorkflowRunWorkspaceV4" => Ok(json!({ "nodes": [] })),
        "queryConversationCommandsV4" => Ok(json!({ "results": [] })),
        "reconcileSessionsIndexV4" => Ok(json!({ "sessions": [] })),
        "listPluginUiSurfaces" => Ok(json!({ "surfaces": [] })),
        "findSavedWorkflowForRun" => Ok(json!({})),
        "getPluginReferenceCatalog" => Ok(json!({ "plugins": [] })),
        "getSkillReferenceCatalog" => Ok(json!({ "skills": [] })),
        "listSessionSubagents" => Ok(json!({ "subagents": [] })),
        "releaseSessionsUnderDirectory" => Ok(json!({ "released": [], "busy": [] })),
        "getAppUsageStats" => dispatch_usage_stats_service(ctx, method),
        "getTaskTokenUsage" => Ok(json!({
            "inputTokens": 0,
            "outputTokens": 0,
            "cacheReadTokens": 0,
            "cacheWriteTokens": 0,
        })),
        "getWorkspaceRuntimeIdentity" => Ok(json!({
            "workspacePath": ws.to_string_lossy(),
            "runtimeId": "local-rust-host",
        })),
        "supportsConversationQuoteComment" | "supportsWorktreeCwd" => Ok(json!(false)),
        "listAutomations"
        | "listAllAutomations"
        | "listAutomationRuns"
        | "readSessionMessages"
        | "readSessionEvents"
        | "listLocalRuntimeChildProcesses"
        | "collectLocalRuntimeChildProcesses" => Ok(json!([])),
        "supportsSessionData" => Ok(json!(true)),
        _ => Ok(Value::Null),
    }
}

fn dispatch_task_controller_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    let mut index = crate::task_index::load_task_index(&ws);
    match method {
        "initialize" => Ok(json!({
            "available": true,
            "version": crate::about::product_version(),
        })),
        "listTaskList" | "listTasks" => {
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
            if let Some(s) = sessions.into_iter().find(|s| s.id == task_id) {
                return Ok(task_meta_json(&ws_str, &s, &index));
            }
            Ok(Value::Null)
        }
        "listPinnedTaskIds" | "listPinnedTasks" => {
            if ctx.bridge.snapshot_mode() {
                return Ok(json!([crate::visual_snapshot::DEMO_SESSION_PINNED_ID]));
            }
            Ok(json!([]))
        }
        "listDeletedTaskIds"
        | "listActiveTaskIds"
        | "listArchivedTasks"
        | "listArchivedTaskIds"
        | "getTaskConfigOptions"
        | "getSessionConfigOptions"
        | "listImportableSessions"
        | "listCheckpoints" => Ok(json!([])),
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
                && let Some(mutation) = params.get("mutation")
            {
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
                    Some("mark-read") => {
                        let _ = index.set_unread(task_id, false);
                    }
                    Some("mark-unread") => {
                        let _ = index.set_unread(task_id, true);
                    }
                    _ => {}
                }
            }
            Ok(Value::Null)
        }
        "setTaskPinned" => {
            if let Some(task_id) = ctx.param_str("taskId") {
                let pinned = ctx
                    .arg(0)
                    .and_then(|v| v.get("pinned"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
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
                let unread = ctx
                    .arg(0)
                    .and_then(|v| v.get("unread"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let _ = index.set_unread(task_id, unread);
            }
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

fn dispatch_provider_settings_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getView" | "refresh" => Ok(default_provider_settings_view()),
        _ => Ok(default_provider_settings_view()),
    }
}

fn dispatch_model_selection_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getView" => Ok(default_model_selection_view()),
        _ => Ok(default_model_selection_view()),
    }
}

fn build_provider_api_config(api_type: &str, base_url: &str) -> Value {
    json!({
        "group": "standard-personal",
        "api": {
            "type": api_type,
            "baseUrl": base_url,
        },
        "access": {
            "type": "api-key",
            "apiKey": "",
        },
    })
}

fn build_registry_model_config(supports_image: bool) -> Value {
    let input_format = json!({
        "supportsText": true,
        "supportsImage": supports_image,
        "supportsVideo": false,
        "supportsAudio": false,
        "supportsPdf": true,
    });
    let properties = json!({
        "requiresMfjsToolSchema": false,
        "contextWindow": 200_000,
        "inputFormat": input_format,
        "outputFormat": { "supportsText": true },
        "supportsToolCall": true,
        "supportsJsonSchemaOutput": true,
        "supportsNativeWebSearch": false,
        "supportsMidConversationSystem": true,
    });
    let option_specs = json!({
        "reasoningLevel": {
            "values": ["off", "low", "medium", "high"],
            "map": "{}",
        },
        "maxOutputTokens": {
            "max": 64_000,
            "map": "{}",
        },
    });
    json!({
        "enabled": true,
        "properties": properties,
        "optionSpecs": option_specs,
    })
}

fn build_model_selection_entry(model_id: &str, supports_image: bool) -> Value {
    json!({
        "modelId": model_id,
        "config": build_registry_model_config(supports_image),
    })
}

fn build_settings_model_candidate(model_id: &str, supports_image: bool) -> Value {
    let model_config = build_registry_model_config(supports_image);
    json!({
        "kind": "candidate",
        "modelId": model_id,
        "builtin": false,
        "effectiveBuiltinConfig": model_config,
        "effectiveConfig": build_registry_model_config(supports_image),
        "enabled": true,
        "executable": true,
        "selectable": true,
        "issues": [],
    })
}

fn build_settings_provider(
    provider_id: &str,
    provider_name: &str,
    api_type: &str,
    base_url: &str,
    models: Vec<Value>,
) -> Value {
    json!({
        "providerId": provider_id,
        "providerName": provider_name,
        "enabled": true,
        "executable": true,
        "effectiveConfig": build_provider_api_config(api_type, base_url),
        "issues": [],
        "models": models,
    })
}

fn default_provider_settings_view() -> Value {
    let anthropic = build_settings_provider(
        "anthropic",
        "Anthropic (BYO Key)",
        "anthropic-messages",
        "https://api.anthropic.com",
        vec![build_settings_model_candidate("claude-sonnet-4-5", true)],
    );
    let openai = build_settings_provider(
        "openai",
        "OpenAI Compatible",
        "openai-responses",
        "https://api.openai.com/v1",
        vec![build_settings_model_candidate("gpt-5.4", true)],
    );
    let ollama = build_settings_provider(
        "ollama",
        "Local Ollama",
        "openai-chat-completions",
        "http://127.0.0.1:11434/v1",
        vec![build_settings_model_candidate("qwen3-coder:32b", false)],
    );
    json!({
        "revision": 1,
        "providerTemplates": [],
        "providerOrder": ["anthropic", "openai", "ollama"],
        "providers": [anthropic, openai, ollama],
    })
}

fn default_model_selection_view() -> Value {
    let anthropic = json!({
        "providerId": "anthropic",
        "providerName": "Anthropic (BYO Key)",
        "config": build_provider_api_config("anthropic-messages", "https://api.anthropic.com"),
        "models": [build_model_selection_entry("claude-sonnet-4-5", true)],
    });
    let openai = json!({
        "providerId": "openai",
        "providerName": "OpenAI Compatible",
        "config": build_provider_api_config("openai-responses", "https://api.openai.com/v1"),
        "models": [build_model_selection_entry("gpt-5.4", true)],
    });
    let ollama = json!({
        "providerId": "ollama",
        "providerName": "Local Ollama",
        "config": build_provider_api_config(
            "openai-chat-completions",
            "http://127.0.0.1:11434/v1",
        ),
        "models": [build_model_selection_entry("qwen3-coder:32b", false)],
    });
    let preferred = json!({
        "providerId": "anthropic",
        "modelId": "claude-sonnet-4-5",
        "options": { "reasoningLevel": "high" },
    });
    json!({
        "revision": 1,
        "providers": [anthropic, openai, ollama],
        "preferredSelection": preferred,
        "effectiveSelection": {
            "providerId": "anthropic",
            "modelId": "claude-sonnet-4-5",
            "options": { "reasoningLevel": "high" },
        },
    })
}

fn dispatch_onboarding_record_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "shouldOnboard" => Ok(json!(false)),
        "getLatestEntry" | "syncSettingsFromRecord" | "getRecords" => Ok(Value::Null),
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
        "claim" => Ok(json!({
            "acquired": true,
            "lease": {
                "key": ctx.param_str("key").unwrap_or("default"),
                "token": format!("lease-{}", now_millis()),
            }
        })),
        "release" => Ok(Value::Null),
        _ => Ok(Value::Null),
    }
}

fn build_plugins_list_payload(snap: Option<&crate::extensions::ExtensionSnapshot>) -> Value {
    let plugins: Vec<Value> = snap
        .map(|s| {
            s.plugins
                .iter()
                .map(|p| {
                    let root_path = p
                        .root_path
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let source = if p.marketplace.trim().is_empty() {
                        "local"
                    } else {
                        p.marketplace.as_str()
                    };
                    json!({
                        "id": p.id,
                        "name": p.name,
                        "description": p.description,
                        "version": p.version,
                        "enabled": p.enabled,
                        "source": source,
                        "marketplace": source,
                        "skillRootCount": p.skills.len(),
                        "commandRootCount": 0,
                        "mcpServerNames": p.mcp_servers,
                        "rootPath": root_path,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "plugins": plugins,
        "diagnostics": [],
    })
}

fn build_plugins_overview_payload(snap: Option<&crate::extensions::ExtensionSnapshot>) -> Value {
    let marketplaces: Vec<Value> = snap
        .map(|s| {
            s.marketplaces
                .iter()
                .map(|m| {
                    json!({
                        "id": m.id,
                        "name": m.name,
                        "source": {
                            "type": "local",
                            "label": m.source_label,
                        },
                        "description": m.description,
                        "pluginCount": m.plugin_count,
                        "isOfficial": m.is_builtin,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let available_plugins: Vec<Value> = snap
        .map(|s| {
            s.marketplace_plugins
                .iter()
                .map(|mp| {
                    json!({
                        "id": format!("{}@{}", mp.name, mp.marketplace),
                        "name": mp.name,
                        "marketplace": mp.marketplace,
                        "description": mp.description,
                        "version": mp.version,
                        "installed": mp.installed,
                        "paid": false,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let installed_plugins: Vec<Value> = snap
        .map(|s| {
            s.plugins
                .iter()
                .map(|p| {
                    let marketplace = if p.marketplace.trim().is_empty() {
                        "local"
                    } else {
                        p.marketplace.as_str()
                    };
                    json!({
                        "id": p.id,
                        "name": p.name,
                        "marketplace": marketplace,
                        "description": p.description,
                        "version": p.version,
                        "enabled": p.enabled,
                        "scope": "user",
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "marketplaces": marketplaces,
        "availablePlugins": available_plugins,
        "installedPlugins": installed_plugins,
        "restorableBuiltins": [],
        "diagnostics": [],
        "capability": {
            "supported": true,
        },
    })
}

fn dispatch_plugins_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    let ext_paths = crate::extensions::ExtensionPaths::resolve(&ws);
    let snap = ext_paths
        .as_ref()
        .and_then(|paths| crate::extensions::load_snapshot(paths, &[]).ok());
    match method {
        "listPlugins" => Ok(build_plugins_list_payload(snap.as_ref())),
        "getOverview" | "getPluginsOverview" => Ok(build_plugins_overview_payload(snap.as_ref())),
        "getPluginsBootstrap" => Ok(json!({
            "list": build_plugins_list_payload(snap.as_ref()),
            "overview": build_plugins_overview_payload(snap.as_ref()),
        })),
        "listUiSurfaces" => Ok(json!({ "surfaces": [] })),
        "addMarketplace" | "addPluginMarketplace" => {
            let Some(ext_paths) = ext_paths else {
                return Err(RpcError::internal("plugin directory unavailable"));
            };
            let source = ctx
                .param_str("source")
                .ok_or_else(|| RpcError::invalid_params("missing marketplace source"))?;
            let id = ctx.param_str("id").unwrap_or("custom-marketplace");
            crate::extensions::add_marketplace(&ext_paths, id, source)
                .map_err(RpcError::internal)?;
            Ok(json!({ "ok": true, "id": id }))
        }
        "removeMarketplace" | "removePluginMarketplace" => {
            let Some(ext_paths) = ext_paths else {
                return Err(RpcError::internal("plugin directory unavailable"));
            };
            let id = ctx
                .param_str("marketplace")
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing marketplace id"))?;
            crate::extensions::remove_marketplace(&ext_paths, id).map_err(RpcError::internal)?;
            Ok(json!({ "ok": true }))
        }
        "updatePluginMarketplace" | "refreshMarketplace" => {
            let Some(ext_paths) = ext_paths else {
                return Err(RpcError::internal("plugin directory unavailable"));
            };
            let id = ctx
                .param_str("marketplace")
                .or_else(|| ctx.param_str("id"))
                .unwrap_or(crate::extensions::OFFICIAL_MARKETPLACE);
            crate::extensions::refresh_marketplace(&ext_paths, id).map_err(RpcError::internal)?;
            Ok(json!({ "ok": true }))
        }
        "getPluginsAudit" => {
            let items: Vec<Value> = ext_paths
                .as_ref()
                .map(|paths| {
                    crate::extensions::read_plugin_audit(paths.plugin_root(), 50)
                        .into_iter()
                        .map(|r| {
                            json!({
                                "at": r.at,
                                "pluginId": r.plugin_id,
                                "type": r.event_type,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "events": items, "entries": items }))
        }
        "getPluginReferenceCatalog" => Ok(json!({ "plugins": [] })),
        _ => Ok(json!({ "ok": true })),
    }
}

fn dispatch_extensions_service(ctx: &RpcContext<'_>, service: &str, method: &str) -> RpcResult {
    let ws = ctx.workspace_path();
    let ext_paths = crate::extensions::ExtensionPaths::resolve(&ws);
    let snap = ext_paths
        .as_ref()
        .and_then(|paths| crate::extensions::load_snapshot(paths, &[]).ok());
    match (service, method) {
        ("skills", "list") => {
            let items: Vec<Value> = snap
                .map(|s| {
                    s.skills
                        .into_iter()
                        .map(|sk| {
                            json!({
                                "id": sk.id,
                                "name": sk.name,
                                "description": sk.description,
                                "body": sk.content,
                                "scope": "user",
                                "enabled": sk.enabled,
                                "path": sk.path.to_string_lossy(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({
                "skills": items,
                "capability": { "userScopeAvailable": true },
                "diagnostics": [],
            }))
        }
        ("commands", "list") => {
            let items: Vec<Value> = snap
                .map(|s| {
                    s.commands
                        .into_iter()
                        .map(|cmd| {
                            let file_path = cmd.path.to_string_lossy().into_owned();
                            json!({
                                "id": cmd.id,
                                "name": cmd.name,
                                "description": cmd.description,
                                "prompt": cmd.content,
                                "content": cmd.content,
                                "enabled": cmd.enabled,
                                "path": file_path,
                                "filePath": file_path,
                                "source": "user",
                                "agentSource": "nibiAgent",
                                "location": {
                                    "source": "nibi",
                                    "level": "user",
                                },
                                "scope": "global",
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({
                "commands": items,
                "userCommands": items,
                "pluginCommands": [],
                "capability": { "userScopeAvailable": true },
            }))
        }
        ("subagents", "list") => {
            let items: Vec<Value> = snap
                .map(|s| {
                    s.subagents
                        .into_iter()
                        .map(|ag| {
                            json!({
                                "id": ag.id,
                                "name": ag.name,
                                "description": ag.description,
                                "enabled": ag.enabled,
                                "path": ag.path.to_string_lossy(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({
                "agents": items,
                "capability": { "userScopeAvailable": true },
            }))
        }
        ("hooks", "loadHooks") => {
            let items: Vec<Value> = snap
                .map(|s| {
                    s.hooks
                        .into_iter()
                        .map(|h| {
                            json!({
                                "id": h.id,
                                "event": h.event,
                                "command": h.command,
                                "enabled": h.enabled,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({
                "hooks": items,
                "hooksEnabled": true,
            }))
        }
        ("output-style", "listStyles") => {
            let items: Vec<Value> = snap
                .map(|s| {
                    s.output_styles
                        .into_iter()
                        .map(|st| {
                            json!({
                                "id": st.id,
                                "name": st.name,
                                "description": st.description,
                                "active": st.active,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "styles": items }))
        }
        ("output-style", "getActiveStyle") => Ok(json!({ "styleId": Value::Null })),
        ("memory", "listProjectMemories") => Ok(json!([])),
        ("memory", "loadMemory") => Ok(json!({ "memory": Value::Null })),
        ("memory", "getUserMemoryDirectory") => {
            let dir = crate::paths::ShellPaths::resolve()
                .map(|p| p.config_dir().join("memory").to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(json!({ "path": dir }))
        }
        ("memory", _) => {
            let user_memory = snap
                .as_ref()
                .and_then(|s| s.memory.iter().find(|m| m.is_user_memory))
                .map(|m| m.content.clone())
                .unwrap_or_default();
            Ok(json!({
                "userMemory": user_memory,
                "workspaces": [],
            }))
        }
        ("settings-sync", "getFirstRunPromptState") => Ok(json!({ "handled": true })),
        ("settings-sync", "markFirstRunPromptHandled") => Ok(json!({ "ok": true })),
        ("settings-sync", "detect" | "discover") => Ok(json!({ "agents": [] })),
        ("settings-sync", "getClaudeAgentsFileMigrationStatus") => Ok(json!({
            "sourcePath": "",
            "targetPath": "",
            "sourceExists": false,
            "targetExists": false,
            "supported": false,
        })),
        ("settings-sync", "readUserAgentsFile") => {
            let path = crate::paths::ShellPaths::resolve()
                .map(|p| {
                    p.config_dir()
                        .join("AGENTS.md")
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_default();
            Ok(json!({
                "path": path,
                "content": "",
                "exists": false,
            }))
        }
        _ => Ok(json!({ "ok": true, "items": [] })),
    }
}

fn dispatch_usage_stats_service(ctx: &RpcContext<'_>, _method: &str) -> RpcResult {
    if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
        let range = ctx.param_str("range").unwrap_or("30d");
        if let Ok(stats) = kernel.usage_stats(range) {
            return Ok(stats);
        }
    }
    Ok(json!({
        "totalInputTokens": 0,
        "totalOutputTokens": 0,
        "sessions": 0,
        "daily": [],
    }))
}

fn dispatch_bots_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "listBots"
        | "list"
        | "getStorageIssues"
        | "listWorkspaceRefs"
        | "getUserConfigOptions"
        | "getBotStates" => Ok(json!([])),
        _ => Ok(json!({ "ok": true })),
    }
}

fn dispatch_cua_permission_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getStatus" => Ok(json!({
            "available": true,
            "platform": std::env::consts::OS,
            "grantOwner": "nibi-native-rust-broker",
            "accessibility": "granted",
            "screenRecording": "granted",
            "accessibilityProbeOk": true,
            "screenCaptureProbeOk": true,
        })),
        "restartHelper" => Ok(json!({ "ok": true })),
        _ => Ok(Value::Null),
    }
}

fn dispatch_share_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getCapabilities" => Ok(json!({
            "localHtmlExport": true,
            "localMarkdownExport": true,
            "remoteShareEnabled": false,
        })),
        _ => Ok(json!({ "ok": true })),
    }
}

fn dispatch_feedback_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "listTickets" => Ok(json!({ "items": [], "total": 0 })),
        "getIssueUrl" => {
            let url = crate::feedback::build_github_issue_url(
                crate::about::product_version(),
                std::env::consts::OS,
                std::env::consts::ARCH,
            );
            Ok(json!({ "url": url }))
        }
        _ => Ok(json!({ "ok": true })),
    }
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

fn dispatch_remote_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "readDirectory" => Ok(json!({ "hosts": [], "entries": [] })),
        "getSnapshot"
        | "connectProfile"
        | "confirmIdentityChange"
        | "disconnectSource"
        | "stopSource"
        | "restartSource"
        | "updateSource"
        | "renameSource"
        | "renameProfile"
        | "updateProfile"
        | "setPreferredProfile"
        | "removeProfile"
        | "removeSourceServer" => Ok(json!({
            "generation": 1,
            "profiles": [],
            "servers": [],
            "workspaceHistory": [],
            "states": [],
            "failedPathCount": 0,
            "abandonedPathCount": 0,
            "migrationCounts": [],
        })),
        "getSourceRunningTasks" => Ok(json!({ "available": false, "tasks": [] })),
        "list" | "listServers" | "listProfiles" | "readCache" => Ok(json!([])),
        "getRecentOperationLogs" => Ok(json!([])),
        _ => Ok(json!({ "ok": true })),
    }
}

// ── BYO-Relay Helpers ────────────────────────────────────────────────────────

fn handle_start_byo_relay(ctx: &RpcContext<'_>) -> RpcResult {
    let raw_relay_url = ctx
        .param_str("relayUrl")
        .or_else(|| ctx.param_str("serverUrl"))
        .map(str::to_owned)
        .or_else(|| {
            crate::settings::raw_json().and_then(|v| {
                v.get("byoRelayUrl")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
        })
        .unwrap_or_else(|| "wss://devbox.tailnet.ts.net".to_owned());

    let normalized_relay = crate::relay_v2::normalize_byo_relay_url(&raw_relay_url)
        .map_err(|e| RpcError::invalid_params(e.to_string()))?;
    let sid =
        crate::relay_v2::generate_device_sid().map_err(|e| RpcError::internal(e.to_string()))?;
    let pairing_ticket =
        crate::relay_v2::generate_pairing_code().map_err(|e| RpcError::internal(e.to_string()))?;
    let hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "nibi-desktop".to_owned());
    let qr_url = crate::relay_v2::build_byo_pairing_qr_url(
        &normalized_relay,
        ctx.bridge.app_version(),
        &sid,
        ctx.bridge.device_id(),
        &hostname,
        &pairing_ticket,
    )
    .map_err(|e| RpcError::internal(e.to_string()))?;

    let ws_path = ctx.workspace_path().to_string_lossy().into_owned();
    let expires_at = now_millis().saturating_add(10 * 60 * 1000);
    let session_id = format!("byo-{sid}");

    let next_state = ByoRelayRuntimeState {
        status: "running".to_owned(),
        session_id: Some(session_id.clone()),
        relay_url: Some(normalized_relay.clone()),
        qr_url: Some(qr_url.clone()),
        connect_url: Some(qr_url.clone()),
        workspace_path: Some(ws_path.clone()),
        expires_at: Some(expires_at),
        error: None,
    };
    let status_json = serialize_relay_status(&next_state);
    *ctx.bridge
        .relay_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = next_state;
    ctx.bridge
        .push_platform_event("webRemoteControlStatusChanged", status_json.clone());

    Ok(json!({
        "status": "running",
        "sessionId": session_id,
        "windowControlSessionId": session_id,
        "tokenKind": "window-pairing",
        "expiresAt": expires_at,
        "qrUrl": qr_url,
        "pairingQrUrl": qr_url,
        "connectUrl": qr_url,
        "relayUrl": normalized_relay,
        "workspacePath": ws_path,
    }))
}

fn handle_stop_byo_relay(ctx: &RpcContext<'_>) -> RpcResult {
    let next_state = ByoRelayRuntimeState {
        status: "idle".to_owned(),
        ..Default::default()
    };
    let status_json = serialize_relay_status(&next_state);
    *ctx.bridge
        .relay_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = next_state;
    ctx.bridge
        .push_platform_event("webRemoteControlStatusChanged", status_json);
    Ok(Value::Null)
}

fn serialize_relay_status(state: &ByoRelayRuntimeState) -> Value {
    json!({
        "status": if state.status.is_empty() { "idle" } else { state.status.as_str() },
        "sessionId": state.session_id,
        "windowControlSessionId": state.session_id,
        "relayUrl": state.relay_url,
        "qrUrl": state.qr_url,
        "pairingQrUrl": state.qr_url,
        "connectUrl": state.connect_url,
        "workspacePath": state.workspace_path,
        "expiresAt": state.expires_at,
        "mobileConnected": false,
        "error": state.error,
    })
}

// ── File / OS / Utility Helpers ──────────────────────────────────────────────

fn handle_save_file(ctx: &RpcContext<'_>) -> RpcResult {
    let suggested = ctx.param_str("suggestedName").unwrap_or("export.txt");
    let Some(target) = rfd::FileDialog::new().set_file_name(suggested).save_file() else {
        return Ok(json!({ "success": false, "canceled": true }));
    };
    if let Some(b64) = ctx.param_str("dataBase64") {
        let bytes = BASE64_STANDARD
            .decode(b64)
            .map_err(|e| RpcError::invalid_params(format!("invalid base64: {e}")))?;
        std::fs::write(&target, bytes).map_err(|e| RpcError::internal(e.to_string()))?;
    } else if let Some(text) = ctx.param_str("text") {
        std::fs::write(&target, text.as_bytes()).map_err(|e| RpcError::internal(e.to_string()))?;
    }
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
    let safe_name: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base_dir = crate::paths::ShellPaths::resolve()
        .map(|p| p.config_dir().join("tmp-attachments"))
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-tmp-attachments"));
    std::fs::create_dir_all(&base_dir).map_err(|e| RpcError::internal(e.to_string()))?;
    let file_path = base_dir.join(format!("{}-{safe_name}", now_millis()));
    std::fs::write(&file_path, text.as_bytes()).map_err(|e| RpcError::internal(e.to_string()))?;
    Ok(json!({
        "filename": safe_name,
        "localPath": file_path.to_string_lossy(),
        "mimeType": "text/plain",
        "sizeBytes": text.len(),
    }))
}

fn handle_materialize_artifact_file(ctx: &RpcContext<'_>) -> RpcResult {
    let run_id = ctx.param_str("runId").unwrap_or("run");
    let artifact_id = ctx.param_str("artifactId").unwrap_or("artifact");
    let version = ctx
        .arg(0)
        .and_then(|v| v.get("version"))
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let file_name = ctx.param_str("fileName").unwrap_or("artifact.bin");
    let base_dir = crate::paths::ShellPaths::resolve()
        .map(|p| {
            p.config_dir()
                .join("workflow-artifacts")
                .join(run_id)
                .join(format!("{artifact_id}-v{version}"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-artifacts"));
    std::fs::create_dir_all(&base_dir).map_err(|e| RpcError::internal(e.to_string()))?;
    let dest = base_dir.join(file_name);
    if let Some(b64) = ctx.param_str("bytesBase64")
        && let Ok(bytes) = BASE64_STANDARD.decode(b64)
    {
        std::fs::write(&dest, bytes).map_err(|e| RpcError::internal(e.to_string()))?;
    }
    Ok(json!({ "localPath": dest.to_string_lossy() }))
}

fn load_preinstalled_tools_json() -> Value {
    if let Some(paths) = crate::paths::ShellPaths::resolve() {
        let release = crate::preinstalled_tools::resolve_release_from_env(
            &crate::preinstalled_tools::current_env_pairs(),
        );
        if let Ok(state) = crate::preinstalled_tools::read_state(&paths.nibi_data_root(), release) {
            return state.to_json();
        }
    }
    json!({
        "binDir": "",
        "catalogAvailable": false,
        "cdnConfigured": false,
        "tools": [],
        "installable": [],
        "unmanagedEntryNames": [],
    })
}

fn load_site_permission_store() -> crate::browser::SitePermissionStore {
    let path = crate::paths::ShellPaths::resolve().map(|p| {
        p.config_dir()
            .join("browser")
            .join(crate::browser::SITE_PERMISSIONS_FILE)
    });
    crate::browser::SitePermissionStore::new(path)
}

fn site_permissions_to_json(store: &crate::browser::SitePermissionStore) -> Value {
    let mut root = Map::new();
    for (origin, perms) in &store.record {
        let mut inner = Map::new();
        for (perm, value) in perms {
            let label = match value {
                crate::browser::SitePermissionValue::Allow => "allow",
                crate::browser::SitePermissionValue::Deny => "deny",
            };
            inner.insert(perm.clone(), Value::String(label.to_owned()));
        }
        root.insert(origin.clone(), Value::Object(inner));
    }
    Value::Object(root)
}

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

fn extract_string_array_param(ctx: &RpcContext<'_>, key: &str) -> Vec<String> {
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

fn open_external_url(raw: &str) -> Result<(), String> {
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

fn open_local_file_default_app(path: &Path) -> Result<(), String> {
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

fn command_exists(name: &str) -> bool {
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

fn detect_installed_editors() -> Vec<Value> {
    let mut out = Vec::new();
    for (id, name, bin) in [
        ("vscode", "VS Code", "code"),
        ("cursor", "Cursor", "cursor"),
        ("zed", "Zed", "zed"),
    ] {
        if command_exists(bin) {
            out.push(json!({ "id": id, "name": name, "iconDataUrl": "" }));
        }
    }
    out
}

fn launch_editor(editor_id: &str, path: &str) -> Result<(), String> {
    let bin = match editor_id {
        "vscode" | "code" => "code",
        "cursor" => "cursor",
        "zed" => "zed",
        _ => return open_local_file_default_app(Path::new(path)),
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

fn build_complete_topic_wire_frame(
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

fn task_meta_json(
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

fn project_task_json(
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

fn task_list_item_json(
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

fn controller_task_row_json(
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

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
