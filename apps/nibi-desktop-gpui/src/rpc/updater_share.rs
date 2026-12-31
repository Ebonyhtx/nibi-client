//! 更新器、预装工具、会话分享与反馈相关 RPC 分发模块。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Map, Value, json};

use crate::feedback::{
    AttachmentKind, CreateFeedbackInput, CreateTicketOptions, FeedbackAttachment, FeedbackClient,
    FeedbackComment, FeedbackDeviceInfo, FeedbackListQuery, FeedbackReporter, FeedbackTicketDetail,
    FeedbackTicketEvent, FeedbackTicketStore, FeedbackTicketSummary, Module, NIBI_ACCESS_TOKEN_KEY,
    Severity, TicketStatus, TicketType, build_feedback_title, build_github_issue_url,
    current_device_snapshot, feedback_root_dir, resolve_feedback_api_base_url,
};
use crate::feedback_archive::{
    COMPACT_MAX_TOTAL_BYTES, FeedbackArchiveSource, MAX_TOTAL_BYTES, cleanup_prepared_archive,
    create_feedback_diagnostic_archive, default_full_sources, prepare_feedback_log_archive,
};
use crate::feedback_submit::{
    FeedbackSubmissionRequest, FeedbackSubmissionResult, prepare_screenshot_from_bytes,
    run_feedback_submission, upload_log_archive_for_ticket, validate_screenshot_source_size,
};
use crate::http::{HttpRequest, HttpTransport, ReqwestTransport};
use crate::kernel::KernelClient;
use crate::logging::redact_feedback_text;
use crate::paths::ShellPaths;
use crate::preinstalled_tools::{
    CurlDownloadTransport, DownloadEvent, DownloadPhase, InstallOptions, ShimSource,
    current_env_pairs, host_arch, host_platform, install_preinstalled_tool, prepare_download,
    read_state, remove_tool_entries, resolve_release_from_env,
};
use crate::rpc::{RpcContext, RpcError, RpcResult, load_settings_json, now_millis};
use crate::rpc_bridge::{RpcBridge, ShellCommand};
use crate::share::{
    AccessMode, ArtifactBytesReader, ImportedShareEntry, LocalExportFormat, PublicProjection,
    SHARE_CONTEXT_FORMATTER_VERSION, SHARE_SCHEMA_VERSION, ShareApi, ShareCapabilities, ShareError,
    ShareIntegrity, SharePublishLimits, artifact_set_sha256, available_product_turns,
    build_public_projection, client_request_id, complete_share_import, export_projection_html,
    export_projection_markdown, format_shared_context_v1, load_import_index_entry,
    localize_share_url, projection_sha256, publish_projection_with_progress,
    resolve_share_api_origin, resolve_share_web_origin, sha256_hex, sha256_json, share_import_root,
    stage_share_import, uuid_token, valid_share_code, verify_integrity,
};
use crate::update_install::{
    InstallHandoffOutcome, InstallHandoffPlan, execute_install_handoff, plan_install_handoff,
};
use crate::updater::{
    CheckTrigger, DEV_AUTO_UPDATE_VERSION_ENV, DownloadError, InstallHandoffState,
    ManualCheckResult, PostUpdateReleaseNotes, ReleaseChannel, UpdateEffect, UpdatePhase,
    UpdateRuntimeConfig, UpdateStateMachine, UpdateTarget, detect_linux_package_kind,
    download_and_verify_update_package, fetch_update_manifest, parse_semver,
};

const LOCAL_SHARE_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_SHARE_ROWS_PAGES: usize = 40;
const SHARE_ATTACHMENT_CHUNK_BYTES: u64 = 512 * 1024;
const SHARE_ATTACHMENT_MAX_BYTES: u64 = 20 * 1024 * 1024;

struct UpdaterRuntime {
    state: Mutex<UpdateStateMachine>,
    active_download_cancel: Mutex<Option<(u64, Arc<AtomicBool>)>>,
    shutdown: AtomicBool,
}

struct FeedbackRuntime {
    create_cancels: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    upload_cancels: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
}

static UPDATER_RUNTIMES: OnceLock<Mutex<BTreeMap<u64, Arc<UpdaterRuntime>>>> = OnceLock::new();
static FEEDBACK_RUNTIMES: OnceLock<Mutex<BTreeMap<u64, Arc<FeedbackRuntime>>>> = OnceLock::new();

fn updater_runtimes() -> &'static Mutex<BTreeMap<u64, Arc<UpdaterRuntime>>> {
    UPDATER_RUNTIMES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn feedback_runtimes() -> &'static Mutex<BTreeMap<u64, Arc<FeedbackRuntime>>> {
    FEEDBACK_RUNTIMES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn env_flag_truthy(name: &str) -> bool {
    std::env::var(name).ok().is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

fn now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn is_headless_dialogs_env() -> bool {
    env_flag_truthy("CI") || env_flag_truthy("NIBI_HEADLESS_DIALOGS")
}

fn resolve_config_dir() -> PathBuf {
    ShellPaths::resolve()
        .map(|paths| paths.config_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-desktop-gpui").join("v2"))
}

fn resolve_feedback_paths() -> (PathBuf, PathBuf, PathBuf) {
    if let Some(paths) = ShellPaths::resolve() {
        return (
            paths.config_dir().to_path_buf(),
            paths.cli_root(),
            paths.storage_root().to_path_buf(),
        );
    }
    let root = std::env::temp_dir().join("nibi-desktop-gpui");
    (root.join("v2"), root.join("cli"), root)
}

fn write_bytes_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建目录失败（{}）：{error}", parent.display()))?;
    }
    let parent = target
        .parent()
        .ok_or_else(|| "目标路径缺少父目录".to_owned())?;
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let temp = parent.join(format!(".{file_name}.tmp-{}", uuid_token()));
    fs::write(&temp, bytes).map_err(|error| format!("写入临时文件失败：{error}"))?;
    if let Err(rename_err) = fs::rename(&temp, target) {
        if target.exists() {
            let _ = fs::remove_file(target);
            fs::rename(&temp, target).map_err(|error| {
                let _ = fs::remove_file(&temp);
                format!("替换目标文件失败：{error}")
            })?;
        } else {
            let _ = fs::remove_file(&temp);
            return Err(format!("提交目标文件失败：{rename_err}"));
        }
    }
    Ok(())
}

// ── 跨 Worker 契约与分发入口 ─────────────────────────────────────────────────

/// 由 `webview_shell.rs` 在托盘「检查更新」动作上调用。
pub(crate) fn trigger_update_check(bridge: &Arc<RpcBridge>) {
    let bridge_clone = Arc::clone(bridge);
    let _ = std::thread::Builder::new()
        .name("nibi-update-check".to_owned())
        .spawn(move || {
            let _ = run_update_check(bridge_clone.as_ref(), CheckTrigger::Manual);
        });
}

pub(crate) fn try_dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "checkForUpdates" => Some(handle_check_for_updates(ctx)),
        "getUpdateState" => Some(handle_get_update_state(ctx)),
        "downloadUpdate" => Some(handle_download_update(ctx)),
        "cancelUpdateDownload" => Some(handle_cancel_update_download(ctx)),
        "quitAndInstallUpdate" => Some(handle_quit_and_install_update(ctx)),
        "openUpdateStatusWindow" => Some(handle_open_update_status_window(ctx)),
        "getAutoUpdatePreferences" => Some(handle_get_auto_update_preferences()),
        "setAutoDownloadAndInstallUpdates" => {
            Some(handle_set_auto_download_and_install_updates(ctx))
        }
        "skipUpdateVersion" => Some(handle_skip_update_version(ctx)),
        "acknowledgePostUpdateReleaseNotes" => {
            Some(handle_acknowledge_post_update_release_notes(ctx))
        }
        "getPreinstalledToolsState" => Some(Ok(load_preinstalled_tools_json())),
        "removePreinstalledToolEntry" => Some(handle_remove_preinstalled_tool_entry(ctx)),
        "downloadPreinstalledTool" => Some(handle_download_preinstalled_tool(ctx)),
        "installPreinstalledTool" => Some(handle_install_preinstalled_tool(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_desktop_command(
    ctx: &RpcContext<'_>,
    command: &str,
) -> Option<RpcResult> {
    match command {
        "checkForUpdates" => Some(handle_check_for_updates(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_service(
    ctx: &RpcContext<'_>,
    service: &str,
    method: &str,
) -> Option<RpcResult> {
    match service {
        "conversation-share" => Some(dispatch_share_service(ctx, method)),
        "feedback" => Some(dispatch_feedback_service(ctx, method)),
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

// ── 1. GitHub Releases 自动更新器 ────────────────────────────────────────────

fn updater_enabled() -> bool {
    !env_flag_truthy("NIBI_AUTO_UPDATE_DISABLED")
}

fn effective_current_version(bridge: &RpcBridge) -> String {
    if let Ok(raw) = std::env::var(DEV_AUTO_UPDATE_VERSION_ENV) {
        let trimmed = raw.trim();
        if parse_semver(trimmed).is_some() {
            return trimmed.to_owned();
        }
    }
    let bridge_ver = bridge.app_version().trim();
    if !bridge_ver.is_empty() && parse_semver(bridge_ver).is_some() {
        return bridge_ver.to_owned();
    }
    crate::about::product_version().to_owned()
}

fn settings_custom_update_feed_url() -> Option<String> {
    let settings = load_settings_json();
    for key in ["updateFeedUrl", "customUpdateFeedUrl", "autoUpdateFeedUrl"] {
        if let Some(raw) = settings.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn resolve_update_runtime_config(bridge: &RpcBridge) -> UpdateRuntimeConfig {
    let mut config = UpdateRuntimeConfig::from_process(Some(bridge.device_id().to_owned()));
    config.current_version = effective_current_version(bridge);
    if config.feed_url_override.is_none() {
        config.feed_url_override = settings_custom_update_feed_url();
    }
    config
}

fn updater_runtime_for_bridge(bridge: &RpcBridge) -> Arc<UpdaterRuntime> {
    let instance_id = bridge.instance_id();
    let created = {
        let mut map = updater_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = map.get(&instance_id) {
            return Arc::clone(existing);
        }
        let settings = crate::settings::load_settings();
        let current_version = effective_current_version(bridge);
        let mut sm = UpdateStateMachine::new(
            current_version,
            updater_enabled(),
            settings.receive_preview_updates,
            settings.auto_download_and_install_updates,
            settings.skipped_electron_update_versions,
        );
        let hydrate_effects =
            sm.hydrate_pending_release_notes(settings.pending_post_update_release_notes);
        for effect in hydrate_effects {
            if matches!(effect, UpdateEffect::ClearPendingReleaseNotes) {
                let _ = crate::settings::update_pending_post_update_release_notes(None);
            }
        }
        let runtime = Arc::new(UpdaterRuntime {
            state: Mutex::new(sm),
            active_download_cancel: Mutex::new(None),
            shutdown: AtomicBool::new(false),
        });
        map.insert(instance_id, Arc::clone(&runtime));
        runtime
    };

    let rt_hook = Arc::clone(&created);
    bridge.register_shutdown_hook(move || {
        rt_hook.shutdown.store(true, Ordering::Release);
        if let Some((_, cancel)) = rt_hook
            .active_download_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            cancel.store(true, Ordering::Release);
        }
        updater_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&instance_id);
    });

    created
}

fn release_notes_to_json(notes: &PostUpdateReleaseNotes) -> Value {
    serde_json::to_value(notes).unwrap_or(Value::Null)
}

fn update_state_payload(sm: &UpdateStateMachine) -> Value {
    match &sm.phase {
        UpdatePhase::Idle => json!({
            "kind": "idle",
            "enabled": sm.can_use_updater,
        }),
        UpdatePhase::Checking => json!({
            "kind": "checking",
            "enabled": sm.can_use_updater,
        }),
        UpdatePhase::UpdateAvailable(target) => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("update-available"));
            obj.insert("enabled".to_owned(), json!(sm.can_use_updater));
            obj.insert("version".to_owned(), json!(target.version));
            obj.insert("channel".to_owned(), json!(target.channel.as_str()));
            if let Some(notes) = &target.release_notes {
                obj.insert("releaseNotes".to_owned(), release_notes_to_json(notes));
            }
            Value::Object(obj)
        }
        UpdatePhase::DownloadProgress(dl) => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("download-progress"));
            obj.insert("enabled".to_owned(), json!(sm.can_use_updater));
            obj.insert("progress".to_owned(), json!(dl.percent.to_string()));
            if let Some(transferred) = dl.transferred_bytes {
                obj.insert("transferredBytes".to_owned(), json!(transferred));
            }
            if let Some(total) = dl.total_bytes {
                obj.insert("totalBytes".to_owned(), json!(total));
            }
            if let Some(version) = &dl.version {
                obj.insert("version".to_owned(), json!(version));
            }
            obj.insert("channel".to_owned(), json!(dl.channel.as_str()));
            if let Some(notes) = &dl.release_notes {
                obj.insert("releaseNotes".to_owned(), release_notes_to_json(notes));
            }
            Value::Object(obj)
        }
        UpdatePhase::UpdateDownloaded(ready) => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("update-downloaded"));
            obj.insert("enabled".to_owned(), json!(sm.can_use_updater));
            obj.insert("version".to_owned(), json!(ready.version));
            obj.insert("channel".to_owned(), json!(ready.channel.as_str()));
            if let Some(notes) = &ready.release_notes {
                obj.insert("releaseNotes".to_owned(), release_notes_to_json(notes));
            }
            Value::Object(obj)
        }
    }
}

fn check_result_payload(result: &ManualCheckResult, sm: &UpdateStateMachine) -> Option<Value> {
    match result {
        ManualCheckResult::UpToDate { current_version } => Some(json!({
            "kind": "up-to-date",
            "currentVersion": current_version,
        })),
        ManualCheckResult::Available { version, channel } => {
            let mut obj = Map::new();
            obj.insert("kind".to_owned(), json!("available"));
            obj.insert("version".to_owned(), json!(version));
            obj.insert("channel".to_owned(), json!(channel.as_str()));
            let notes = match &sm.phase {
                UpdatePhase::UpdateAvailable(t) if t.version == *version => {
                    t.release_notes.as_ref()
                }
                UpdatePhase::DownloadProgress(dl)
                    if dl.version.as_deref() == Some(version.as_str()) =>
                {
                    dl.release_notes.as_ref()
                }
                _ => sm
                    .active_target
                    .as_ref()
                    .filter(|t| t.version == *version)
                    .and_then(|t| t.release_notes.as_ref()),
            };
            if let Some(notes) = notes {
                obj.insert("releaseNotes".to_owned(), release_notes_to_json(notes));
            }
            Some(Value::Object(obj))
        }
        ManualCheckResult::Ready { version } => Some(json!({
            "kind": "ready",
            "version": version,
        })),
        ManualCheckResult::AlreadyChecking => None,
        ManualCheckResult::AlreadyDownloading { version, percent } => Some(json!({
            "kind": "already-downloading",
            "version": version,
            "progress": percent.to_string(),
        })),
        ManualCheckResult::DevSkipped => Some(json!({
            "kind": "dev-skipped",
        })),
        ManualCheckResult::Error(message) => Some(json!({
            "kind": "error",
            "message": message,
        })),
    }
}

fn apply_persistence_effect(effect: &UpdateEffect) {
    match effect {
        UpdateEffect::PersistSkippedVersion { channel, version } => {
            let _ = crate::settings::update_skipped_update_version(*channel, version.as_deref());
        }
        UpdateEffect::PersistPendingReleaseNotes(notes) => {
            let _ = crate::settings::update_pending_post_update_release_notes(Some(notes));
        }
        UpdateEffect::ClearPendingReleaseNotes => {
            let _ = crate::settings::update_pending_post_update_release_notes(None);
        }
        _ => {}
    }
}

fn handle_get_update_state(ctx: &RpcContext<'_>) -> RpcResult {
    let rt = updater_runtime_for_bridge(ctx.bridge);
    let sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(update_state_payload(&sm))
}

fn handle_check_for_updates(ctx: &RpcContext<'_>) -> RpcResult {
    let trigger = match ctx.param_str("trigger") {
        Some("poll" | "background") => CheckTrigger::Poll,
        Some("startup") => CheckTrigger::Startup,
        _ if ctx.param_bool("background") == Some(true) => CheckTrigger::Poll,
        _ => CheckTrigger::Manual,
    };
    run_update_check(ctx.bridge, trigger)
}

fn run_update_check(bridge: &RpcBridge, trigger: CheckTrigger) -> RpcResult {
    let rt = updater_runtime_for_bridge(bridge);
    if rt.shutdown.load(Ordering::Acquire) || bridge.is_shutting_down() {
        return Ok(Value::Null);
    }

    let config = resolve_update_runtime_config(bridge);
    let settings = crate::settings::load_settings();

    let (effects, initial_state_payload, sync_result_payload) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        sm.current_version = config.current_version.clone();
        sm.can_use_updater = updater_enabled();
        sm.auto_download = settings.auto_download_and_install_updates;
        if !matches!(sm.phase, UpdatePhase::DownloadProgress(_)) && !sm.check_in_flight {
            sm.channel = ReleaseChannel::from_preview_flag(settings.receive_preview_updates);
        }
        let effects = sm.request_check(trigger);
        let state_payload = update_state_payload(&sm);
        let sync_res = effects.iter().find_map(|effect| match effect {
            UpdateEffect::ManualCheckCompleted(res) => check_result_payload(res, &sm),
            _ => None,
        });
        (effects, state_payload, sync_res)
    };

    for effect in &effects {
        apply_persistence_effect(effect);
    }
    bridge.push_platform_event("updateStateChanged", initial_state_payload);

    if let Some(payload) = sync_result_payload {
        bridge.push_platform_event("updateCheckResult", payload.clone());
        return Ok(payload);
    }

    let fetch = effects.into_iter().find_map(|effect| match effect {
        UpdateEffect::FetchManifest {
            check_id, channel, ..
        } => Some((check_id, channel)),
        _ => None,
    });
    let Some((check_id, channel)) = fetch else {
        return Ok(Value::Null);
    };

    let transport = ReqwestTransport;
    let manifest_result = fetch_update_manifest(&transport, &config, channel);
    let manifest_err = manifest_result.as_ref().err().cloned();

    if rt.shutdown.load(Ordering::Acquire) || bridge.is_shutting_down() {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = sm.on_manifest_result(check_id, Err("shutdown".to_owned()), now_ms_i64());
        return Ok(Value::Null);
    }

    let (post_effects, next_state_payload, result_payload) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let post_effects = sm.on_manifest_result(check_id, manifest_result, now_ms_i64());
        let next_state = update_state_payload(&sm);
        let manual_payload = post_effects.iter().find_map(|effect| match effect {
            UpdateEffect::ManualCheckCompleted(res) => check_result_payload(res, &sm),
            _ => None,
        });
        let derived_payload = manual_payload.unwrap_or_else(|| {
            if let Some(err) = &manifest_err {
                json!({
                    "kind": "error",
                    "message": err,
                })
            } else {
                match &sm.phase {
                    UpdatePhase::UpdateAvailable(target) => {
                        let res = ManualCheckResult::Available {
                            version: target.version.clone(),
                            channel: target.channel,
                        };
                        check_result_payload(&res, &sm).unwrap_or(Value::Null)
                    }
                    UpdatePhase::DownloadProgress(dl) => json!({
                        "kind": "downloading",
                        "version": dl.version.clone().unwrap_or_default(),
                    }),
                    UpdatePhase::UpdateDownloaded(ready) => json!({
                        "kind": "ready",
                        "version": ready.version,
                    }),
                    UpdatePhase::Idle | UpdatePhase::Checking => json!({
                        "kind": "up-to-date",
                        "currentVersion": sm.current_version,
                    }),
                }
            }
        });
        (post_effects, next_state, derived_payload)
    };

    for effect in &post_effects {
        apply_persistence_effect(effect);
    }
    bridge.push_platform_event("updateStateChanged", next_state_payload);
    bridge.push_platform_event("updateCheckResult", result_payload.clone());

    for effect in post_effects {
        if let UpdateEffect::StartDownload {
            download_id,
            target,
        } = effect
        {
            let _ = execute_download_effect(bridge, &rt, download_id, target);
        }
    }

    Ok(result_payload)
}

fn handle_download_update(ctx: &RpcContext<'_>) -> RpcResult {
    let rt = updater_runtime_for_bridge(ctx.bridge);
    let (effects, initial_state_payload, already_ready_version, already_downloading) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let UpdatePhase::UpdateDownloaded(ready) = &sm.phase
            && !ready.restored_from_pending
            && ready.local_path.is_some()
        {
            (
                Vec::new(),
                update_state_payload(&sm),
                Some(ready.version.clone()),
                false,
            )
        } else if matches!(sm.phase, UpdatePhase::DownloadProgress(_)) {
            (Vec::new(), update_state_payload(&sm), None, true)
        } else {
            let effects = sm.request_download();
            let payload = update_state_payload(&sm);
            (effects, payload, None, false)
        }
    };

    if let Some(version) = already_ready_version {
        ctx.bridge
            .push_platform_event("updateStateChanged", initial_state_payload);
        ctx.bridge
            .push_platform_event("updateReady", Value::String(version));
        return Ok(Value::Null);
    }
    if already_downloading {
        return Ok(Value::Null);
    }

    let start = effects.into_iter().find_map(|effect| match effect {
        UpdateEffect::StartDownload {
            download_id,
            target,
        } => Some((download_id, target)),
        _ => None,
    });
    let Some((download_id, target)) = start else {
        return Err(RpcError::invalid_params("当前没有可下载的更新"));
    };

    ctx.bridge
        .push_platform_event("updateStateChanged", initial_state_payload);
    execute_download_effect(ctx.bridge, &rt, download_id, target)?;
    Ok(Value::Null)
}

fn execute_download_effect(
    bridge: &RpcBridge,
    rt: &Arc<UpdaterRuntime>,
    download_id: u64,
    target: UpdateTarget,
) -> Result<(), RpcError> {
    let cancel_flag = Arc::new(AtomicBool::new(
        rt.shutdown.load(Ordering::Acquire) || bridge.is_shutting_down(),
    ));
    {
        let mut guard = rt
            .active_download_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some((download_id, Arc::clone(&cancel_flag)));
    }

    let config_dir = resolve_config_dir();
    let dl_result = download_and_verify_update_package(
        &config_dir,
        &target.version,
        &target.file,
        &cancel_flag,
        |sample| {
            if rt.shutdown.load(Ordering::Acquire) || bridge.is_shutting_down() {
                cancel_flag.store(true, Ordering::Release);
                return;
            }
            let payload = {
                let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
                sm.on_download_progress(download_id, sample);
                update_state_payload(&sm)
            };
            bridge.push_platform_event("updateStateChanged", payload);
        },
    );

    {
        let mut guard = rt
            .active_download_cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.as_ref().is_some_and(|(id, _)| *id == download_id) {
            *guard = None;
        }
    }

    let outcome_err = match &dl_result {
        Ok(_) | Err(DownloadError::Cancelled) => None,
        Err(error) => Some(error.to_string()),
    };

    let (effects, final_state_payload, ready_version) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let effects = sm.on_download_finished(download_id, dl_result);
        let payload = update_state_payload(&sm);
        let ready = match &sm.phase {
            UpdatePhase::UpdateDownloaded(pkg)
                if !pkg.restored_from_pending && pkg.local_path.is_some() =>
            {
                Some(pkg.version.clone())
            }
            _ => None,
        };
        (effects, payload, ready)
    };

    for effect in &effects {
        apply_persistence_effect(effect);
    }
    bridge.push_platform_event("updateStateChanged", final_state_payload);

    if outcome_err.is_none()
        && let Some(version) = ready_version
    {
        bridge.push_platform_event("updateReady", Value::String(version));
    }

    // 结算状态机产生的 PostDownloadRecheck，避免 check_in_flight 悬空阻止后续检查。
    for effect in effects {
        if let UpdateEffect::FetchManifest {
            check_id, channel, ..
        } = effect
        {
            settle_post_download_recheck(bridge, rt, check_id, channel);
        }
    }

    if let Some(message) = outcome_err {
        return Err(RpcError::internal(message));
    }
    Ok(())
}

fn settle_post_download_recheck(
    bridge: &RpcBridge,
    rt: &Arc<UpdaterRuntime>,
    check_id: u64,
    channel: ReleaseChannel,
) {
    let recheck_res = if rt.shutdown.load(Ordering::Acquire) || bridge.is_shutting_down() {
        Err("shutdown".to_owned())
    } else {
        let config = resolve_update_runtime_config(bridge);
        let transport = ReqwestTransport;
        fetch_update_manifest(&transport, &config, channel)
    };
    let (effects, changed_state) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let before = update_state_payload(&sm);
        let effects = sm.on_manifest_result(check_id, recheck_res, now_ms_i64());
        let after = update_state_payload(&sm);
        let changed = (before != after).then_some(after);
        (effects, changed)
    };
    for effect in &effects {
        apply_persistence_effect(effect);
    }
    if let Some(payload) = changed_state {
        bridge.push_platform_event("updateStateChanged", payload);
    }
}

fn handle_cancel_update_download(ctx: &RpcContext<'_>) -> RpcResult {
    let rt = updater_runtime_for_bridge(ctx.bridge);
    if let Some((_, cancel)) = rt
        .active_download_cancel
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        cancel.store(true, Ordering::Release);
    }
    let state_payload = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let effects = sm.cancel_download();
        for effect in effects {
            if let UpdateEffect::FetchManifest { check_id, .. } = effect {
                let _ = sm.on_manifest_result(
                    check_id,
                    Err("download-cancelled".to_owned()),
                    now_ms_i64(),
                );
            }
        }
        update_state_payload(&sm)
    };
    ctx.bridge
        .push_platform_event("updateStateChanged", state_payload);
    Ok(Value::Null)
}

fn handle_quit_and_install_update(ctx: &RpcContext<'_>) -> RpcResult {
    let rt = updater_runtime_for_bridge(ctx.bridge);
    let ready = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let effects = sm.request_install().map_err(RpcError::invalid_params)?;
        if effects.is_empty() {
            return Ok(Value::Null);
        }
        let mut found = None;
        for effect in effects {
            match effect {
                UpdateEffect::ExecuteInstallHandoff(pkg) => found = Some(pkg),
                UpdateEffect::FetchManifest { check_id, .. } => {
                    let _ = sm.on_manifest_result(
                        check_id,
                        Err("pending-recheck-required".to_owned()),
                        now_ms_i64(),
                    );
                }
                _ => {}
            }
        }
        let Some(pkg) = found else {
            return Err(RpcError::invalid_params("当前没有可安装的已校验更新包"));
        };
        pkg
    };

    let linux_kind = detect_linux_package_kind();
    if env_flag_truthy("NIBI_UPDATE_DRY_RUN_INSTALL") {
        let plan = match plan_install_handoff(ready.local_path.as_deref(), false, linux_kind) {
            Ok(plan) => plan,
            Err(error) => {
                let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = sm.on_install_handoff_failed(error.clone(), false);
                return Err(RpcError::internal(error));
            }
        };
        let plan_label = match &plan {
            InstallHandoffPlan::LaunchAndExit => "launch-and-exit",
            InstallHandoffPlan::RevealManual(_) => "reveal-manual",
        };
        let receipt = json!({
            "dryRun": true,
            "version": ready.version,
            "channel": ready.channel.as_str(),
            "packagePath": ready
                .local_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            "plan": plan_label,
            "recordedAt": now_millis(),
        });
        let receipt_path = resolve_config_dir()
            .join("updates")
            .join("last-install-handoff.json");
        if let Ok(bytes) = serde_json::to_vec_pretty(&receipt) {
            let _ = write_bytes_atomic(&receipt_path, &bytes);
        }
        {
            let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
            sm.install_state = InstallHandoffState::Idle;
        }
        return Ok(receipt);
    }

    let dev_relaunch = resolve_update_runtime_config(ctx.bridge).is_dev_relaunch_mode()
        && ready.local_path.is_none();
    let plan = match plan_install_handoff(ready.local_path.as_deref(), dev_relaunch, linux_kind) {
        Ok(plan) => plan,
        Err(error) => {
            let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = sm.on_install_handoff_failed(error.clone(), false);
            return Err(RpcError::internal(error));
        }
    };

    if matches!(plan, InstallHandoffPlan::LaunchAndExit) {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        sm.mark_installing();
    }

    match execute_install_handoff(ready.local_path.as_deref(), dev_relaunch, linux_kind) {
        Ok(InstallHandoffOutcome::ExitToComplete) => {
            ctx.bridge.send_shell_command(ShellCommand::CloseWindow);
            Ok(Value::Null)
        }
        Ok(InstallHandoffOutcome::ManualActionRequired(_)) => {
            let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
            sm.install_state = InstallHandoffState::Idle;
            Ok(Value::Null)
        }
        Err(error) => {
            let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = sm.on_install_handoff_failed(error.clone(), false);
            Err(RpcError::internal(error))
        }
    }
}

fn handle_open_update_status_window(ctx: &RpcContext<'_>) -> RpcResult {
    ctx.bridge
        .send_shell_command(ShellCommand::OpenChildWindow("update-status".to_owned()));
    Ok(Value::Null)
}

fn handle_get_auto_update_preferences() -> RpcResult {
    let settings = crate::settings::load_settings();
    Ok(json!({
        "autoDownloadAndInstallUpdates": settings.auto_download_and_install_updates,
        "receivePreviewUpdates": settings.receive_preview_updates,
    }))
}

fn handle_set_auto_download_and_install_updates(ctx: &RpcContext<'_>) -> RpcResult {
    let enabled = ctx
        .arg(0)
        .and_then(Value::as_bool)
        .or_else(|| ctx.param_bool("enabled"))
        .unwrap_or(false);
    crate::settings::update_field("autoDownloadAndInstallUpdates", Some(json!(enabled)))
        .map_err(RpcError::internal)?;
    let rt = updater_runtime_for_bridge(ctx.bridge);
    {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        sm.auto_download = enabled;
    }
    ctx.bridge
        .push_platform_event("settingsChanged", load_settings_json());
    Ok(Value::Null)
}

fn handle_skip_update_version(ctx: &RpcContext<'_>) -> RpcResult {
    let version = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("version"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少要跳过的版本号"))?;

    let rt = updater_runtime_for_bridge(ctx.bridge);
    let (effects, channel, state_payload) = {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        let channel = sm.channel;
        let effects = sm.skip_version(version);
        if effects.is_empty() {
            sm.skipped_versions.insert(channel, version.to_owned());
        }
        (effects, channel, update_state_payload(&sm))
    };

    if effects.is_empty() {
        let _ = crate::settings::update_skipped_update_version(channel, Some(version));
    } else {
        for effect in &effects {
            if let UpdateEffect::CancelActiveDownload { download_id } = effect {
                let guard = rt
                    .active_download_cancel
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some((active_id, cancel)) = guard.as_ref()
                    && *active_id == *download_id
                {
                    cancel.store(true, Ordering::Release);
                }
            }
            apply_persistence_effect(effect);
        }
    }

    ctx.bridge
        .push_platform_event("updateStateChanged", state_payload);
    Ok(Value::Null)
}

fn handle_acknowledge_post_update_release_notes(ctx: &RpcContext<'_>) -> RpcResult {
    let version = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("version"))
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let rt = updater_runtime_for_bridge(ctx.bridge);
    {
        let mut sm = rt.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(version) = version {
            let _ = sm.acknowledge_post_update_notes(version);
        } else {
            sm.pending_post_update_notes = None;
        }
    }
    let _ = crate::settings::update_pending_post_update_release_notes(None);
    Ok(Value::Null)
}

// ── 2. 预装工具（Preinstalled Tools） ────────────────────────────────────────

fn preinstalled_tools_fallback_json() -> Value {
    json!({
        "binDir": "",
        "catalogAvailable": false,
        "cdnConfigured": false,
        "tools": Value::Null,
        "installable": [],
        "unmanagedEntryNames": [],
    })
}

fn load_preinstalled_tools_json() -> Value {
    if let Some(paths) = ShellPaths::resolve() {
        let release = resolve_release_from_env(&current_env_pairs());
        if let Ok(state) = read_state(&paths.nibi_data_root(), release) {
            return state.to_json();
        }
    }
    preinstalled_tools_fallback_json()
}

fn handle_remove_preinstalled_tool_entry(ctx: &RpcContext<'_>) -> RpcResult {
    let tool_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("toolId"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少 toolId"))?;
    let paths = ShellPaths::resolve().ok_or_else(|| RpcError::internal("无法解析用户数据目录"))?;
    let release = resolve_release_from_env(&current_env_pairs());
    remove_tool_entries(&paths.nibi_data_root(), release, tool_id, host_platform())
        .map_err(RpcError::internal)
}

fn handle_download_preinstalled_tool(ctx: &RpcContext<'_>) -> RpcResult {
    let tool_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("toolId"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少 toolId"))?;
    let paths = ShellPaths::resolve().ok_or_else(|| RpcError::internal("无法解析用户数据目录"))?;
    let env = current_env_pairs();
    let release = resolve_release_from_env(&env);
    let transport = CurlDownloadTransport;
    let bridge = ctx.bridge;
    let result = prepare_download(
        &paths.nibi_data_root(),
        release,
        tool_id,
        &env,
        &transport,
        &mut |event| {
            let payload = match event {
                DownloadEvent::Phase { phase, total_bytes } => {
                    let mut obj = Map::new();
                    obj.insert("toolId".to_owned(), json!(tool_id));
                    obj.insert("phase".to_owned(), json!(phase.as_str()));
                    if let Some(total) = total_bytes {
                        obj.insert("totalBytes".to_owned(), json!(total));
                    }
                    Value::Object(obj)
                }
                DownloadEvent::Bytes { bytes, total_bytes } => json!({
                    "toolId": tool_id,
                    "phase": DownloadPhase::Downloading.as_str(),
                    "bytes": bytes,
                    "totalBytes": total_bytes,
                }),
            };
            bridge.push_platform_event("preinstalledToolInstallProgress", payload);
        },
    )
    .map_err(|failure| RpcError::internal(failure.message))?;
    Ok(result.to_json())
}

fn handle_install_preinstalled_tool(ctx: &RpcContext<'_>) -> RpcResult {
    let tool_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("toolId"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少 toolId"))?;
    let Some(paths) = ShellPaths::resolve() else {
        return Ok(json!({
            "status": "failed",
            "failure": {
                "phase": "builtin-catalog",
                "message": "无法解析用户数据目录",
            },
        }));
    };
    let env = current_env_pairs();
    let release = resolve_release_from_env(&env);
    let data_root = paths.nibi_data_root();
    let transport = CurlDownloadTransport;
    let bridge = ctx.bridge;
    let mut on_progress = |payload: Value| {
        bridge.push_platform_event("preinstalledToolInstallProgress", payload);
    };
    let outcome = install_preinstalled_tool(InstallOptions {
        data_root: &data_root,
        release,
        tool_id,
        env: &env,
        platform: host_platform(),
        arch: host_arch(),
        shim_source: ShimSource::Auto,
        transport: &transport,
        progress: &mut on_progress,
    });
    Ok(outcome)
}

// ── 3. 会话分享（conversation-share） ────────────────────────────────────────

fn resolve_effective_share_api_origin() -> String {
    let settings = load_settings_json();
    for key in ["shareApiOrigin", "customShareEndpoint", "shareEndpointUrl"] {
        if let Some(raw) = settings.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim().trim_end_matches('/');
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return trimmed.to_owned();
            }
        }
    }
    resolve_share_api_origin()
}

fn resolve_effective_share_web_origin(api_origin: &str) -> String {
    let from_env = resolve_share_web_origin();
    if !from_env.is_empty() {
        return from_env;
    }
    api_origin
        .strip_suffix("/api/v1")
        .unwrap_or(api_origin)
        .trim_end_matches('/')
        .to_owned()
}

fn load_access_token() -> Option<String> {
    crate::credentials::load_credential(NIBI_ACCESS_TOKEN_KEY)
        .ok()
        .flatten()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn default_allowed_artifacts_json() -> Value {
    json!([
        {
            "type": "pdf",
            "extensions": ["pdf"],
            "mime_types": ["application/pdf"],
        },
        {
            "type": "pptx",
            "extensions": ["pptx"],
            "mime_types": [
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ],
        },
        {
            "type": "docx",
            "extensions": ["docx"],
            "mime_types": [
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ],
        },
        {
            "type": "xlsx",
            "extensions": ["xlsx"],
            "mime_types": [
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ],
        },
        {
            "type": "image",
            "extensions": ["png", "jpg", "jpeg", "webp", "gif"],
            "mime_types": [
                "image/png",
                "image/jpeg",
                "image/webp",
                "image/gif",
            ],
        },
        {
            "type": "html",
            "extensions": ["html", "htm"],
            "mime_types": ["text/html"],
        },
        {
            "type": "md",
            "extensions": ["md", "markdown"],
            "mime_types": ["text/markdown"],
        },
        {
            "type": "text",
            "extensions": ["txt", "json", "csv", "log"],
            "mime_types": ["text/plain", "application/json", "text/csv"],
        },
    ])
}

fn share_capabilities_to_json(caps: &ShareCapabilities, remote_enabled: bool) -> Value {
    json!({
        "schema_version": caps.schema_version,
        "access_modes": caps
            .access_modes
            .iter()
            .map(|mode| mode.as_str())
            .collect::<Vec<_>>(),
        "allowed_artifacts": caps.allowed_artifacts,
        "content_block_versions": caps.content_block_versions,
        "ttl_ms": caps.ttl_ms,
        "max_rows": caps.max_rows,
        "max_payload_bytes": caps.max_payload_bytes,
        "max_artifact_count": caps.max_artifact_count,
        "max_artifact_bytes": caps.max_artifact_bytes,
        "max_total_artifact_bytes": caps.max_total_artifact_bytes,
        "localHtmlExport": true,
        "localMarkdownExport": true,
        "remoteShareEnabled": remote_enabled,
    })
}

fn local_share_capabilities_json(remote_enabled: bool) -> Value {
    let limits = SharePublishLimits::default();
    json!({
        "schema_version": SHARE_SCHEMA_VERSION,
        "access_modes": ["private", "public_readonly", "public_importable"],
        "allowed_artifacts": default_allowed_artifacts_json(),
        "content_block_versions": {},
        "ttl_ms": LOCAL_SHARE_TTL_MS,
        "max_rows": limits.max_rows,
        "max_payload_bytes": limits.max_payload_bytes,
        "max_artifact_count": limits.max_artifact_count,
        "max_artifact_bytes": limits.max_artifact_bytes,
        "max_total_artifact_bytes": limits.max_total_artifact_bytes,
        "localHtmlExport": true,
        "localMarkdownExport": true,
        "remoteShareEnabled": remote_enabled,
    })
}

fn dispatch_share_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getCapabilities" => handle_share_get_capabilities(),
        "preflight" => handle_share_preflight(ctx),
        "publish" | "create" | "createShare" => handle_share_publish(ctx),
        "importShare" | "import" => handle_share_import(ctx),
        "getImportedConversation" => handle_share_get_imported_conversation(ctx),
        "getPreview" | "preview" => handle_share_get_preview(ctx),
        "getContinuation" | "continuation" => handle_share_get_continuation(ctx),
        "exportHtml" | "exportLocalHtml" | "exportConversationHtml" => {
            handle_share_local_export(ctx, LocalExportFormat::Html)
        }
        "exportMarkdown" | "exportLocalMarkdown" | "exportConversationMarkdown" => {
            handle_share_local_export(ctx, LocalExportFormat::Markdown)
        }
        "exportLocal" | "export" => {
            let format = match ctx
                .param_str("format")
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("md" | "markdown") => LocalExportFormat::Markdown,
                _ => LocalExportFormat::Html,
            };
            handle_share_local_export(ctx, format)
        }
        "list" | "listShares" => handle_share_list(ctx),
        "revoke" | "revokeShare" | "deleteShare" => handle_share_revoke(ctx),
        _ => Err(RpcError::invalid_params(format!(
            "Unknown conversation-share method: {method}"
        ))),
    }
}

fn handle_share_get_capabilities() -> RpcResult {
    let api_origin = resolve_effective_share_api_origin();
    let remote_enabled = !api_origin.is_empty();
    if remote_enabled {
        let token = load_access_token();
        if token.is_some() {
            let transport = ReqwestTransport;
            let api = ShareApi::new(&transport, api_origin.as_str(), token);
            if let Ok(caps) = api.capabilities() {
                return Ok(share_capabilities_to_json(&caps, true));
            }
        }
    }
    Ok(local_share_capabilities_json(remote_enabled))
}

struct ShareArtifactReader {
    workspace: PathBuf,
    session_id: String,
    kernel: Option<Arc<KernelClient>>,
}

impl ShareArtifactReader {
    fn new(workspace: PathBuf, session_id: String, kernel: Option<Arc<KernelClient>>) -> Self {
        Self {
            workspace,
            session_id,
            kernel,
        }
    }

    fn read_via_kernel_attachment(
        &self,
        row: &Value,
        reference: &str,
        index: usize,
    ) -> Result<Vec<u8>, String> {
        let Some(kernel) = &self.kernel else {
            return Err("当前内核未连接，无法读取会话附件".to_owned());
        };
        let row_id = row["rowId"].as_u64().unwrap_or(0);
        let entity_id = row["entityId"].as_str().unwrap_or_default();
        let mut data = Vec::new();
        let mut offset = 0u64;
        loop {
            let remaining = SHARE_ATTACHMENT_MAX_BYTES.saturating_sub(data.len() as u64);
            if remaining == 0 {
                return Err("附件超过 20 MiB 分享上限".to_owned());
            }
            let limit = remaining.min(SHARE_ATTACHMENT_CHUNK_BYTES);
            let resp = kernel.conversation_attachment_read(
                &self.session_id,
                (row_id, entity_id),
                index,
                reference,
                offset,
                limit,
            )?;
            let encoded = resp["dataBase64"]
                .as_str()
                .ok_or_else(|| "附件读取响应缺少 dataBase64".to_owned())?;
            let chunk = BASE64_STANDARD
                .decode(encoded)
                .map_err(|error| format!("附件 base64 解码失败：{error}"))?;
            data.extend_from_slice(&chunk);
            match resp.get("nextOffset").and_then(Value::as_u64) {
                Some(next) if next > offset => offset = next,
                _ => break,
            }
        }
        Ok(data)
    }

    fn read_workspace_file(&self, candidate: &str) -> Result<Vec<u8>, String> {
        let rel = Path::new(candidate);
        let resolved = if rel.is_absolute() {
            rel.to_path_buf()
        } else {
            self.workspace.join(rel)
        };
        let canonical_ws = fs::canonicalize(&self.workspace)
            .map_err(|error| format!("无法规范化工作区路径：{error}"))?;
        let canonical_file = fs::canonicalize(&resolved)
            .map_err(|error| format!("无法读取产物文件（{candidate}）：{error}"))?;
        if !canonical_file.starts_with(&canonical_ws) {
            return Err("产物路径位于工作区之外，已拒绝读取".to_owned());
        }
        let metadata = fs::metadata(&canonical_file)
            .map_err(|error| format!("读取产物元信息失败：{error}"))?;
        if metadata.len() > SHARE_ATTACHMENT_MAX_BYTES {
            return Err("产物文件超过 20 MiB 分享上限".to_owned());
        }
        fs::read(&canonical_file).map_err(|error| format!("读取产物文件失败：{error}"))
    }
}

impl ArtifactBytesReader for ShareArtifactReader {
    fn read_attachment(
        &mut self,
        row: &Value,
        attachment: &Value,
        index: usize,
    ) -> Result<Vec<u8>, String> {
        if let Some(encoded) = attachment
            .get("dataBase64")
            .or_else(|| attachment.get("bytesBase64"))
            .and_then(Value::as_str)
        {
            return BASE64_STANDARD
                .decode(encoded)
                .map_err(|error| format!("附件 base64 无效：{error}"));
        }
        if let Some(local_path) = attachment
            .get("localPath")
            .or_else(|| attachment.get("path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return self.read_workspace_file(local_path);
        }
        let reference = attachment["ref"].as_str().unwrap_or_default();
        self.read_via_kernel_attachment(row, reference, index)
    }

    fn read_artifact(&mut self, row: &Value) -> Result<Vec<u8>, String> {
        if let Some(encoded) = row
            .get("dataBase64")
            .or_else(|| row.get("bytesBase64"))
            .and_then(Value::as_str)
        {
            return BASE64_STANDARD
                .decode(encoded)
                .map_err(|error| format!("产物 base64 无效：{error}"));
        }
        if let Some(source_path) = row
            .get("workspaceRelativePath")
            .or_else(|| row.get("path"))
            .or_else(|| row.get("filePath"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return self.read_workspace_file(source_path);
        }
        if let Some(reference) = row["ref"].as_str() {
            return self.read_via_kernel_attachment(row, reference, 0);
        }
        Err("产物缺少可读取的文件路径或引用".to_owned())
    }
}

fn synthesize_rows_from_messages(messages: &[Value]) -> Vec<Value> {
    let mut rows = Vec::new();
    let base_ts = now_millis();
    let mut row_id = 1u64;
    let mut turn_num = 0usize;
    let mut current_turn_id = String::new();
    let mut current_product_turn = String::new();

    for msg in messages {
        let role = msg
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .trim()
            .to_ascii_lowercase();
        let text = msg
            .get("text")
            .or_else(|| msg.get("content"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if current_product_turn.is_empty() || role == "user" {
            turn_num += 1;
            current_turn_id = format!("turn-{turn_num}");
            current_product_turn = format!("pt-{turn_num}");
            rows.push(json!({
                "rowId": row_id,
                "turnId": current_turn_id,
                "entityId": format!("entity-{row_id}"),
                "productTurnId": current_product_turn,
                "createdAt": base_ts + row_id,
                "createdAtSeq": row_id,
                "kind": "turnHeader",
                "origin": "userInput",
                "state": "completedSuccess",
                "startedAt": base_ts + row_id,
            }));
            row_id += 1;
        }
        match role.as_str() {
            "user" => {
                rows.push(json!({
                    "rowId": row_id,
                    "turnId": current_turn_id,
                    "entityId": format!("entity-{row_id}"),
                    "productTurnId": current_product_turn,
                    "createdAt": base_ts + row_id,
                    "createdAtSeq": row_id,
                    "kind": "userInput",
                    "origin": "realUser",
                    "text": text,
                }));
                row_id += 1;
            }
            "reasoning" | "thinking" => {
                rows.push(json!({
                    "rowId": row_id,
                    "turnId": current_turn_id,
                    "entityId": format!("entity-{row_id}"),
                    "productTurnId": current_product_turn,
                    "createdAt": base_ts + row_id,
                    "createdAtSeq": row_id,
                    "kind": "reasoning",
                    "text": text,
                }));
                row_id += 1;
            }
            _ => {
                rows.push(json!({
                    "rowId": row_id,
                    "turnId": current_turn_id,
                    "entityId": format!("entity-{row_id}"),
                    "productTurnId": current_product_turn,
                    "createdAt": base_ts + row_id,
                    "createdAtSeq": row_id,
                    "kind": "assistantText",
                    "text": text,
                }));
                row_id += 1;
            }
        }
    }
    rows
}

fn normalize_raw_v4_rows(raw_rows: &[Value]) -> Vec<Value> {
    let base_ts = now_millis();
    let mut normalized = Vec::with_capacity(raw_rows.len() + 1);
    let mut has_turn_header: BTreeSet<String> = BTreeSet::new();
    let mut seen_turns: Vec<(String, String)> = Vec::new();

    for (index, item) in raw_rows.iter().enumerate() {
        let mut row = item.clone();
        if let Some(obj) = row.as_object_mut() {
            let row_id = obj
                .get("rowId")
                .and_then(Value::as_u64)
                .unwrap_or((index + 1) as u64);
            let product_turn = obj
                .get("productTurnId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("pt-1")
                .to_owned();
            let turn_id = obj
                .get("turnId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("turn-1")
                .to_owned();
            obj.entry("rowId".to_owned())
                .or_insert_with(|| json!(row_id));
            obj.entry("turnId".to_owned())
                .or_insert_with(|| json!(turn_id));
            obj.entry("entityId".to_owned())
                .or_insert_with(|| json!(format!("entity-{row_id}")));
            obj.entry("productTurnId".to_owned())
                .or_insert_with(|| json!(product_turn));
            obj.entry("createdAt".to_owned())
                .or_insert_with(|| json!(base_ts + row_id));
            obj.entry("createdAtSeq".to_owned())
                .or_insert_with(|| json!(row_id));
            if obj.get("kind").and_then(Value::as_str) == Some("turnHeader") {
                has_turn_header.insert(product_turn);
            } else if !seen_turns.iter().any(|(pt, _)| pt == &product_turn) {
                seen_turns.push((product_turn, turn_id));
            }
        }
        normalized.push(row);
    }

    let mut headers = Vec::new();
    for (idx, (product_turn, turn_id)) in seen_turns.into_iter().enumerate() {
        if !has_turn_header.contains(&product_turn) {
            let header_row_id = 900_000 + idx as u64;
            headers.push(json!({
                "rowId": header_row_id,
                "turnId": turn_id,
                "entityId": format!("entity-header-{idx}"),
                "productTurnId": product_turn,
                "createdAt": base_ts,
                "createdAtSeq": idx as u64,
                "kind": "turnHeader",
                "origin": "userInput",
                "state": "completedSuccess",
                "startedAt": base_ts,
            }));
        }
    }
    headers.extend(normalized);
    headers
}

type ShareRowsBundle = (Vec<Value>, u64, String, Option<Arc<KernelClient>>);

fn load_conversation_rows_for_share(ctx: &RpcContext<'_>) -> Result<ShareRowsBundle, RpcError> {
    if let Some(arg0) = ctx.arg(0) {
        if let Some(raw_rows) = arg0.get("rows").and_then(Value::as_array) {
            return Ok((
                normalize_raw_v4_rows(raw_rows),
                arg0.get("revision").and_then(Value::as_u64).unwrap_or(1),
                arg0.get("logEpoch")
                    .and_then(Value::as_str)
                    .unwrap_or("local-epoch-1")
                    .to_owned(),
                ctx.bridge.ensure_kernel().ok().flatten(),
            ));
        }
        if let Some(messages) = arg0
            .get("messages")
            .or_else(|| arg0.get("turns"))
            .and_then(Value::as_array)
        {
            return Ok((
                synthesize_rows_from_messages(messages),
                1,
                "local-epoch-1".to_owned(),
                ctx.bridge.ensure_kernel().ok().flatten(),
            ));
        }
    }

    let session_id = ctx
        .param_str("sessionId")
        .ok_or_else(|| RpcError::invalid_params("缺少 sessionId 或会话消息内容"))?;

    if ctx.bridge.snapshot_mode() && crate::visual_snapshot::is_demo_session_id(session_id) {
        let snapshot = crate::visual_snapshot::demo_conversation_snapshot_for(session_id);
        let rows = snapshot["rows"]["window"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let revision = snapshot["revision"].as_u64().unwrap_or(1);
        let log_epoch = snapshot["logEpoch"]
            .as_str()
            .unwrap_or("snapshot-epoch-1")
            .to_owned();
        return Ok((rows, revision, log_epoch, None));
    }

    let kernel = ctx
        .bridge
        .ensure_kernel()
        .map_err(RpcError::internal)?
        .ok_or_else(|| RpcError::internal("内核未就绪，无法读取会话记录"))?;

    let mut all_rows: BTreeMap<u64, Value> = BTreeMap::new();
    let mut before_row_id: Option<u64> = None;
    let mut revision = 1u64;
    let mut log_epoch = "local-epoch-1".to_owned();

    for _ in 0..MAX_SHARE_ROWS_PAGES {
        let page = kernel
            .rows_range(session_id, before_row_id, 500)
            .map_err(RpcError::internal)?;
        if let Some(rev) = page.get("atRevision").and_then(Value::as_u64) {
            revision = rev;
        }
        if let Some(epoch) = page.get("atLogEpoch").and_then(Value::as_str) {
            log_epoch = epoch.to_owned();
        }
        let rows = page["rows"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            break;
        }
        let mut min_row_id = u64::MAX;
        for row in rows {
            if let Some(id) = row["rowId"].as_u64() {
                min_row_id = min_row_id.min(id);
                all_rows.insert(id, row);
            }
        }
        let has_more = page
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !has_more || min_row_id == u64::MAX || before_row_id == Some(min_row_id) {
            break;
        }
        before_row_id = Some(min_row_id);
    }

    Ok((
        all_rows.into_values().collect(),
        revision,
        log_epoch,
        Some(kernel),
    ))
}

fn select_product_turns(rows: &[Value], selection: Option<&Value>) -> Vec<String> {
    let available = available_product_turns(rows);
    let Some(sel) = selection else {
        return available;
    };
    match sel.get("kind").and_then(Value::as_str).unwrap_or("all") {
        "productTurns" => sel
            .get("productTurnIds")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or(available),
        "rowAnchors" => {
            let wanted: BTreeSet<u64> = sel
                .get("rowIds")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default();
            let mut turns = Vec::new();
            for row in rows {
                if let Some(row_id) = row["rowId"].as_u64()
                    && wanted.contains(&row_id)
                    && let Some(pt) = row["productTurnId"].as_str()
                    && !turns.iter().any(|existing| existing == pt)
                {
                    turns.push(pt.to_owned());
                }
            }
            turns
        }
        _ => available,
    }
}

fn share_error_to_issue(error: &ShareError, product_turn_id: Option<&str>) -> Value {
    let code = match error.kind {
        "limit_exceeded" => "payload_limit",
        "authentication_required" => "authentication_required",
        "feature_disabled" => "feature_disabled",
        "rate_limited" => "rate_limited",
        "unavailable" => "service_unavailable",
        "unsafe_structure" => "unsafe_url",
        _ => "invalid_conversation",
    };
    let mut obj = Map::new();
    obj.insert("code".to_owned(), json!(code));
    obj.insert(
        "scope".to_owned(),
        json!(if product_turn_id.is_some() {
            "turn"
        } else {
            "conversation"
        }),
    );
    if let Some(pt) = product_turn_id {
        obj.insert("productTurnId".to_owned(), json!(pt));
    }
    Value::Object(obj)
}

fn supported_artifact_types_camel() -> Value {
    let snake = default_allowed_artifacts_json();
    let items: Vec<Value> = snake
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|entry| {
            json!({
                "type": entry["type"],
                "extensions": entry["extensions"],
                "mimeTypes": entry["mime_types"],
            })
        })
        .collect();
    Value::Array(items)
}

fn handle_share_preflight(ctx: &RpcContext<'_>) -> RpcResult {
    let (rows, revision, log_epoch, kernel) = load_conversation_rows_for_share(ctx)?;
    let workspace = ctx.workspace_path();
    let session_id = ctx.param_str("sessionId").unwrap_or_default().to_owned();
    let selected = select_product_turns(&rows, ctx.arg(0).and_then(|v| v.get("selection")));
    let limits = SharePublishLimits::default();
    let caps = handle_share_get_capabilities()?;
    let capabilities_fingerprint = sha256_json(&caps);

    let mut blocking_issues = Vec::new();
    let mut skippable_warnings = Vec::new();
    let mut turn_results = Vec::new();

    if selected.is_empty() {
        blocking_issues.push(json!({
            "code": "no_shareable_content",
            "scope": "conversation",
        }));
    } else {
        let mut reader = ShareArtifactReader::new(workspace, session_id, kernel);
        for turn_id in &selected {
            let single = std::slice::from_ref(turn_id);
            let turn_rows: Vec<&Value> = rows
                .iter()
                .filter(|row| row["productTurnId"].as_str() == Some(turn_id.as_str()))
                .collect();
            let turn_fingerprint = sha256_json(&json!(turn_rows));
            match build_public_projection(&rows, single, &mut reader, &limits) {
                Ok(projection) => {
                    let warnings: Vec<Value> = projection
                        .warnings
                        .iter()
                        .map(|_| {
                            json!({
                                "code": "tool_presentation_unavailable",
                                "scope": "turn",
                                "productTurnId": turn_id,
                            })
                        })
                        .collect();
                    skippable_warnings.extend(warnings.clone());
                    turn_results.push(json!({
                        "productTurnId": turn_id,
                        "turnFingerprint": turn_fingerprint,
                        "rowBudget": {
                            "count": projection.rows.len(),
                            "limit": limits.max_rows,
                        },
                        "blockingIssues": [],
                        "skippableWarnings": warnings,
                        "deferredIssues": [],
                    }));
                }
                Err(error) => {
                    let issue = share_error_to_issue(&error, Some(turn_id));
                    blocking_issues.push(issue.clone());
                    turn_results.push(json!({
                        "productTurnId": turn_id,
                        "turnFingerprint": turn_fingerprint,
                        "rowBudget": {
                            "count": turn_rows.len(),
                            "limit": limits.max_rows,
                        },
                        "blockingIssues": [issue],
                        "skippableWarnings": [],
                        "deferredIssues": [],
                    }));
                }
            }
        }
    }

    Ok(json!({
        "revision": revision,
        "logEpoch": log_epoch,
        "capabilitiesFingerprint": capabilities_fingerprint,
        "blockingIssues": blocking_issues,
        "skippableWarnings": skippable_warnings,
        "deferredIssues": [],
        "supportedArtifactTypes": supported_artifact_types_camel(),
        "turnResults": turn_results,
    }))
}

fn sanitize_export_filename_stem(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '-'
            } else {
                ch
            }
        })
        .take(48)
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.']);
    if trimmed.is_empty() {
        "nibi-conversation".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn resolve_local_export_target(
    ctx: &RpcContext<'_>,
    title: &str,
    format: LocalExportFormat,
) -> Result<Option<(PathBuf, bool)>, RpcError> {
    if let Some(explicit) = ctx
        .param_str("outputPath")
        .or_else(|| ctx.param_str("filePath"))
        .or_else(|| ctx.param_str("path"))
        .or_else(|| ctx.arg_str(1))
    {
        let reveal = ctx.param_bool("reveal").unwrap_or(false);
        return Ok(Some((PathBuf::from(explicit), reveal)));
    }

    let interactive = ctx.param_bool("interactive").unwrap_or(false)
        && !ctx.bridge.snapshot_mode()
        && !is_headless_dialogs_env();
    let stem = sanitize_export_filename_stem(title);
    let default_name = format!("{stem}-{}.{}", now_ms_i64(), format.extension());

    if interactive {
        let (filter_label, ext) = match format {
            LocalExportFormat::Html => ("HTML Document", "html"),
            LocalExportFormat::Markdown => ("Markdown Document", "md"),
        };
        let picked = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(filter_label, &[ext])
            .save_file();
        return Ok(picked.map(|path| (path, true)));
    }

    let exports_dir = resolve_config_dir().join("exports");
    Ok(Some((exports_dir.join(default_name), false)))
}

fn handle_share_local_export(ctx: &RpcContext<'_>, format: LocalExportFormat) -> RpcResult {
    let (rows, _, _, kernel) = load_conversation_rows_for_share(ctx)?;
    let workspace = ctx.workspace_path();
    let session_id = ctx.param_str("sessionId").unwrap_or_default().to_owned();
    let title = ctx
        .param_str("title")
        .unwrap_or("NIBI Conversation")
        .to_owned();
    let selected = select_product_turns(&rows, ctx.arg(0).and_then(|v| v.get("selection")));
    let mut reader = ShareArtifactReader::new(workspace, session_id, kernel);
    let projection = build_public_projection(
        &rows,
        &selected,
        &mut reader,
        &SharePublishLimits::default(),
    )
    .map_err(|error| RpcError::invalid_params(error.message))?;

    let content = match format {
        LocalExportFormat::Html => export_projection_html(&title, &projection),
        LocalExportFormat::Markdown => export_projection_markdown(&title, &projection),
    };

    let Some((target, should_reveal)) = resolve_local_export_target(ctx, &title, format)? else {
        return Ok(json!({
            "success": false,
            "canceled": true,
        }));
    };

    write_bytes_atomic(&target, content.as_bytes()).map_err(RpcError::internal)?;
    if should_reveal && !ctx.bridge.snapshot_mode() && !is_headless_dialogs_env() {
        let _ = crate::platform::reveal_in_file_manager(&target);
    }

    let path_str = target.to_string_lossy().into_owned();
    Ok(json!({
        "success": true,
        "format": format.extension(),
        "path": path_str,
        "filePath": path_str,
        "bytes": content.len(),
        "sha256": sha256_hex(content.as_bytes()),
        "title": title,
        "rowCount": projection.rows.len(),
    }))
}

fn local_shares_root() -> PathBuf {
    resolve_config_dir().join("shares")
}

fn local_shares_index_path() -> PathBuf {
    local_shares_root().join("index.json")
}

fn load_local_shares_index() -> Vec<Value> {
    let Ok(raw) = fs::read_to_string(local_shares_index_path()) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    parsed["items"].as_array().cloned().unwrap_or_default()
}

fn save_local_shares_index(items: &[Value]) -> Result<(), String> {
    let payload = json!({
        "version": 1,
        "items": items,
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|error| format!("序列化本地分享索引失败：{error}"))?;
    write_bytes_atomic(&local_shares_index_path(), &bytes)
}

fn emit_share_publish_progress(
    bridge: &RpcBridge,
    operation_id: &str,
    phase: &str,
    completed: usize,
    total: usize,
) {
    if operation_id.is_empty() {
        return;
    }
    bridge.push_service_event(
        "conversation-share",
        "onDynamicPublishProgress",
        json!({
            "operationId": operation_id,
            "phase": phase,
            "completedArtifacts": completed,
            "totalArtifacts": total,
        }),
        Some(operation_id),
    );
}

fn emit_share_import_progress(
    bridge: &RpcBridge,
    operation_id: &str,
    phase: &str,
    completed: usize,
    total: usize,
) {
    if operation_id.is_empty() {
        return;
    }
    bridge.push_service_event(
        "conversation-share",
        "onDynamicImportProgress",
        json!({
            "operationId": operation_id,
            "phase": phase,
            "completedArtifacts": completed,
            "totalArtifacts": total,
        }),
        Some(operation_id),
    );
}

fn save_local_share_bundle(
    title: &str,
    access_mode: AccessMode,
    projection: &PublicProjection,
    explicit_output_path: Option<&Path>,
) -> Result<Value, RpcError> {
    let share_code = format!("local-{}", uuid_token().replace('-', ""));
    let share_id = format!("share-{}", uuid_token());
    let created_at = now_ms_i64();
    let expires_at = created_at + LOCAL_SHARE_TTL_MS;
    let bundle_dir = local_shares_root().join(&share_code);
    fs::create_dir_all(&bundle_dir).map_err(|error| RpcError::internal(error.to_string()))?;

    let html = export_projection_html(title, projection);
    let markdown = export_projection_markdown(title, projection);
    let html_path = explicit_output_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| bundle_dir.join("conversation.html"));
    let md_path = bundle_dir.join("conversation.md");
    write_bytes_atomic(&html_path, html.as_bytes()).map_err(RpcError::internal)?;
    write_bytes_atomic(&md_path, markdown.as_bytes()).map_err(RpcError::internal)?;

    let integrity = json!({
        "projection_sha256": projection_sha256(&projection.rows),
        "artifact_set_sha256": artifact_set_sha256(&projection.artifacts),
    });
    let share_url = url::Url::from_file_path(&html_path)
        .map(String::from)
        .unwrap_or_else(|_| format!("file://{}", html_path.to_string_lossy().replace('\\', "/")));

    let record_doc = json!({
        "schema_version": SHARE_SCHEMA_VERSION,
        "share_id": share_id,
        "share_code": share_code,
        "share_url": share_url,
        "title": title,
        "access_mode": access_mode.as_str(),
        "created_at": created_at,
        "expires_at": expires_at,
        "revoked": false,
        "localPath": html_path.to_string_lossy(),
        "markdownPath": md_path.to_string_lossy(),
        "rows": projection.rows,
        "artifacts": projection.artifacts,
        "integrity": integrity,
    });
    let doc_bytes = serde_json::to_vec_pretty(&record_doc)
        .map_err(|error| RpcError::internal(error.to_string()))?;
    write_bytes_atomic(&bundle_dir.join("share.json"), &doc_bytes).map_err(RpcError::internal)?;

    let mut items = load_local_shares_index();
    items.retain(|item| item["share_code"].as_str() != Some(share_code.as_str()));
    items.insert(
        0,
        json!({
            "share_id": share_id,
            "share_code": share_code,
            "share_url": share_url,
            "title": title,
            "access_mode": access_mode.as_str(),
            "created_at": created_at,
            "expires_at": expires_at,
            "revoked": false,
            "localPath": html_path.to_string_lossy(),
            "markdownPath": md_path.to_string_lossy(),
        }),
    );
    save_local_shares_index(&items).map_err(RpcError::internal)?;

    Ok(json!({
        "share_code": share_code,
        "share_url": share_url,
        "access_mode": access_mode.as_str(),
        "expires_at": expires_at,
        "localPath": html_path.to_string_lossy(),
        "markdownPath": md_path.to_string_lossy(),
    }))
}

fn handle_share_publish(ctx: &RpcContext<'_>) -> RpcResult {
    let operation_id = ctx
        .arg_str(1)
        .or_else(|| ctx.param_str("operationId"))
        .unwrap_or_default()
        .to_owned();
    let title = ctx
        .param_str("title")
        .unwrap_or("NIBI Conversation")
        .to_owned();
    let access_mode = ctx
        .param_str("accessMode")
        .or_else(|| ctx.param_str("access_mode"))
        .and_then(AccessMode::parse)
        .unwrap_or(AccessMode::PublicReadonly);
    let accepted_at = ctx
        .arg(0)
        .and_then(|v| v.get("disclosureAcceptedAt"))
        .and_then(Value::as_i64)
        .unwrap_or_else(now_ms_i64);
    let locale = ctx.param_str("locale").unwrap_or_default();

    emit_share_publish_progress(ctx.bridge, &operation_id, "collecting", 0, 0);

    let (rows, _, _, kernel) = load_conversation_rows_for_share(ctx)?;
    let workspace = ctx.workspace_path();
    let session_id = ctx.param_str("sessionId").unwrap_or_default().to_owned();
    let selected = select_product_turns(&rows, ctx.arg(0).and_then(|v| v.get("selection")));
    let mut reader = ShareArtifactReader::new(workspace, session_id, kernel);
    let limits = SharePublishLimits::default();
    let projection = build_public_projection(&rows, &selected, &mut reader, &limits)
        .map_err(|error| RpcError::invalid_params(error.message))?;

    let total_artifacts = projection.artifact_payloads.len();
    let api_origin = resolve_effective_share_api_origin();
    if !api_origin.is_empty() {
        let token = load_access_token();
        let transport = ReqwestTransport;
        let api = ShareApi::new(&transport, api_origin.as_str(), token);
        emit_share_publish_progress(ctx.bridge, &operation_id, "uploading", 0, total_artifacts);
        let bridge = ctx.bridge;
        let op_ref = operation_id.as_str();
        let mut completed = 0usize;
        let mut progress_cb = |step: &str| {
            if step.contains("上传产物") {
                completed = completed.saturating_add(1).min(total_artifacts);
                emit_share_publish_progress(
                    bridge,
                    op_ref,
                    "uploading",
                    completed,
                    total_artifacts,
                );
            } else if step.contains("确认发布") {
                emit_share_publish_progress(
                    bridge,
                    op_ref,
                    "checking",
                    total_artifacts,
                    total_artifacts,
                );
            }
        };
        let record = publish_projection_with_progress(
            &api,
            &title,
            access_mode,
            &projection,
            &limits,
            accepted_at,
            &mut progress_cb,
        )
        .map_err(|error| RpcError::internal(error.message))?;
        emit_share_publish_progress(
            ctx.bridge,
            &operation_id,
            "complete",
            total_artifacts,
            total_artifacts,
        );
        let localized_url = if locale.is_empty() {
            record.share_url
        } else {
            localize_share_url(
                &record.share_url,
                locale.to_ascii_lowercase().starts_with("zh"),
            )
        };
        return Ok(json!({
            "share_code": record.share_code,
            "share_url": localized_url,
            "access_mode": record.access_mode.as_str(),
            "expires_at": record.expires_at,
        }));
    }

    emit_share_publish_progress(ctx.bridge, &operation_id, "uploading", 0, total_artifacts);
    let explicit_path = ctx
        .param_str("outputPath")
        .or_else(|| ctx.param_str("filePath"))
        .map(PathBuf::from);
    let result =
        save_local_share_bundle(&title, access_mode, &projection, explicit_path.as_deref())?;
    emit_share_publish_progress(
        ctx.bridge,
        &operation_id,
        "complete",
        total_artifacts,
        total_artifacts,
    );
    Ok(result)
}

fn load_local_share_doc(share_code: &str) -> Result<Value, RpcError> {
    if !valid_share_code(share_code) {
        return Err(RpcError::invalid_params("分享码格式无效"));
    }
    let path = local_shares_root().join(share_code).join("share.json");
    let raw = fs::read_to_string(&path)
        .map_err(|_| RpcError::invalid_params(format!("未找到分享记录：{share_code}")))?;
    let doc: Value =
        serde_json::from_str(&raw).map_err(|error| RpcError::internal(error.to_string()))?;
    if doc.get("revoked").and_then(Value::as_bool) == Some(true) {
        return Err(RpcError::invalid_params("该分享已被撤销"));
    }
    Ok(doc)
}

fn handle_share_get_preview(ctx: &RpcContext<'_>) -> RpcResult {
    let share_code = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("shareCode"))
        .or_else(|| ctx.param_str("share_code"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少 shareCode"))?;

    let api_origin = resolve_effective_share_api_origin();
    if !api_origin.is_empty() {
        let transport = ReqwestTransport;
        let api = ShareApi::new(&transport, api_origin.as_str(), load_access_token());
        let preview = api
            .preview(share_code)
            .map_err(|error| RpcError::internal(error.message))?;
        let mut out = json!({
            "schema_version": preview.schema_version,
            "share": {
                "title": preview.share.title,
                "access_mode": preview.share.access_mode.as_str(),
                "created_at": preview.share.created_at,
                "expires_at": preview.share.expires_at,
            },
            "rows": preview.rows,
            "artifacts": preview.artifacts,
            "integrity": {
                "projection_sha256": preview.integrity.projection_sha256,
                "artifact_set_sha256": preview.integrity.artifact_set_sha256,
                "content_blocks_sha256": preview.integrity.content_blocks_sha256,
            },
            "unsupportedRowCount": preview.unsupported_row_count,
        });
        if let Some(blocks) = preview.content_blocks
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("content_blocks".to_owned(), Value::Array(blocks));
        }
        return Ok(out);
    }

    let doc = load_local_share_doc(share_code)?;
    let rows = doc["rows"].as_array().cloned().unwrap_or_default();
    let artifacts = doc["artifacts"].as_array().cloned().unwrap_or_default();
    let integrity = ShareIntegrity {
        projection_sha256: doc["integrity"]["projection_sha256"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        artifact_set_sha256: doc["integrity"]["artifact_set_sha256"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        content_blocks_sha256: None,
    };
    verify_integrity(&rows, None, &artifacts, &integrity)
        .map_err(|error| RpcError::internal(error.message))?;
    Ok(json!({
        "schema_version": SHARE_SCHEMA_VERSION,
        "share": {
            "title": doc["title"],
            "access_mode": doc["access_mode"],
            "created_at": doc["created_at"],
            "expires_at": doc["expires_at"],
        },
        "rows": rows,
        "artifacts": artifacts,
        "integrity": doc["integrity"],
        "unsupportedRowCount": 0,
    }))
}

fn handle_share_get_continuation(ctx: &RpcContext<'_>) -> RpcResult {
    let share_code = ctx
        .param_str("shareCode")
        .or_else(|| ctx.param_str("share_code"))
        .or_else(|| ctx.arg_str(0))
        .ok_or_else(|| RpcError::invalid_params("缺少 shareCode"))?;
    let req_id = ctx
        .param_str("clientRequestId")
        .map(str::to_owned)
        .unwrap_or_else(client_request_id);

    let api_origin = resolve_effective_share_api_origin();
    if !api_origin.is_empty() {
        let transport = ReqwestTransport;
        let api = ShareApi::new(&transport, api_origin.as_str(), load_access_token());
        let cont = api
            .continuation(share_code, &req_id)
            .map_err(|error| RpcError::internal(error.message))?;
        let mut out = json!({
            "schema_version": cont.schema_version,
            "import_grant_id": cont.import_grant_id,
            "import_grant_expires_at": cont.import_grant_expires_at,
            "share": {
                "share_id": cont.share.share_id,
                "title": cont.share.title,
                "access_mode": cont.share.access_mode.as_str(),
                "created_at": cont.share.created_at,
                "expires_at": cont.share.expires_at,
            },
            "rows": cont.rows,
            "rawRows": cont.raw_rows,
            "artifacts": cont.artifacts,
            "integrity": {
                "projection_sha256": cont.integrity.projection_sha256,
                "artifact_set_sha256": cont.integrity.artifact_set_sha256,
                "content_blocks_sha256": cont.integrity.content_blocks_sha256,
            },
            "unsupportedRowCount": cont.unsupported_row_count,
        });
        if let Some(blocks) = cont.content_blocks
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("content_blocks".to_owned(), Value::Array(blocks));
        }
        return Ok(out);
    }

    let doc = load_local_share_doc(share_code)?;
    let rows = doc["rows"].as_array().cloned().unwrap_or_default();
    let now = now_ms_i64();
    Ok(json!({
        "schema_version": SHARE_SCHEMA_VERSION,
        "import_grant_id": format!("local-grant-{}", uuid_token()),
        "import_grant_expires_at": now + 3_600_000,
        "share": {
            "share_id": doc["share_id"],
            "title": doc["title"],
            "access_mode": doc["access_mode"],
            "created_at": doc["created_at"],
            "expires_at": doc["expires_at"],
        },
        "rows": rows,
        "rawRows": rows,
        "artifacts": doc["artifacts"],
        "integrity": doc["integrity"],
        "unsupportedRowCount": 0,
    }))
}

fn handle_share_import(ctx: &RpcContext<'_>) -> RpcResult {
    let share_code = ctx
        .param_str("shareCode")
        .or_else(|| ctx.param_str("share_code"))
        .ok_or_else(|| RpcError::invalid_params("缺少 shareCode"))?;
    let operation_id = ctx
        .arg_str(1)
        .or_else(|| ctx.param_str("operationId"))
        .unwrap_or_default()
        .to_owned();
    let workspace = ctx
        .param_str("targetWorkspacePath")
        .map(PathBuf::from)
        .unwrap_or_else(|| ctx.bridge.current_workspace());
    let workspace_identity = ctx.param_str("targetWorkspaceIdentity").map(str::to_owned);
    let zh = ctx
        .param_str("locale")
        .is_none_or(|value| value.to_ascii_lowercase().starts_with("zh"));
    let req_id = ctx
        .param_str("clientRequestId")
        .map(str::to_owned)
        .unwrap_or_else(client_request_id);

    if let Some(existing) = load_import_index_entry(&workspace, share_code) {
        let context_id = format!("shared-context-{}", existing.share_id);
        let mut out = json!({
            "workspacePath": workspace.to_string_lossy(),
            "sessionId": existing.session_id,
            "contextId": context_id,
            "shareUrl": existing.share_url,
            "title": existing.share_code,
            "reused": true,
        });
        if let Some(identity) = workspace_identity
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("workspaceIdentity".to_owned(), json!(identity));
        }
        return Ok(out);
    }

    emit_share_import_progress(ctx.bridge, &operation_id, "downloading", 0, 0);
    let api_origin = resolve_effective_share_api_origin();
    if !api_origin.is_empty() {
        let web_origin = resolve_effective_share_web_origin(&api_origin);
        let transport = ReqwestTransport;
        let api = ShareApi::new(&transport, api_origin.as_str(), load_access_token());
        let staged = stage_share_import(&api, share_code, &workspace, &req_id, &web_origin)
            .map_err(|error| RpcError::internal(error.message))?;
        let total = staged.artifacts.len();
        emit_share_import_progress(ctx.bridge, &operation_id, "committing", total, total);
        let session_id = create_imported_session(
            ctx,
            &staged.import_create_params(&workspace.to_string_lossy(), "", zh),
        );
        complete_share_import(&workspace, &staged, &session_id).map_err(RpcError::internal)?;
        emit_share_import_progress(ctx.bridge, &operation_id, "complete", total, total);
        let mut out = json!({
            "workspacePath": workspace.to_string_lossy(),
            "sessionId": session_id,
            "contextId": staged.context_id,
            "shareUrl": staged.share_url,
            "title": staged.title,
            "reused": false,
        });
        if let Some(identity) = workspace_identity
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("workspaceIdentity".to_owned(), json!(identity));
        }
        return Ok(out);
    }

    let doc = load_local_share_doc(share_code)?;
    let share_id = doc["share_id"].as_str().unwrap_or("local-share").to_owned();
    let title = doc["title"].as_str().unwrap_or("共享会话").to_owned();
    let share_url = doc["share_url"].as_str().unwrap_or_default().to_owned();
    let rows = doc["rows"].as_array().cloned().unwrap_or_default();
    let artifacts = doc["artifacts"].as_array().cloned().unwrap_or_default();
    let context_id = format!("shared-context-{}", uuid_token());
    let formatted = format_shared_context_v1(&title, &rows, &[])
        .map_err(|error| RpcError::internal(error.message))?;

    emit_share_import_progress(ctx.bridge, &operation_id, "installing", 0, artifacts.len());
    let final_dir = share_import_root(&workspace).join(&share_id);
    fs::create_dir_all(&final_dir).map_err(|error| RpcError::internal(error.to_string()))?;
    let conv_doc = json!({
        "formatVersion": SHARE_CONTEXT_FORMATTER_VERSION,
        "shareId": share_id,
        "shareCode": share_code,
        "contextId": context_id,
        "shareUrl": share_url,
        "title": title,
        "markdown": formatted.markdown,
        "formatterVersion": SHARE_CONTEXT_FORMATTER_VERSION,
        "rawRows": rows,
        "rows": rows,
        "artifacts": artifacts,
        "integrity": doc["integrity"],
    });
    let conv_bytes = serde_json::to_vec_pretty(&conv_doc)
        .map_err(|error| RpcError::internal(error.to_string()))?;
    write_bytes_atomic(&final_dir.join("shared-conversation.json"), &conv_bytes)
        .map_err(RpcError::internal)?;

    emit_share_import_progress(
        ctx.bridge,
        &operation_id,
        "committing",
        artifacts.len(),
        artifacts.len(),
    );
    let session_id = format!("share-session-{}", uuid_token());
    let _ = crate::share::write_import_index_entry(
        &workspace,
        &ImportedShareEntry {
            share_id,
            share_code: share_code.to_owned(),
            session_id: session_id.clone(),
            share_url: share_url.clone(),
            imported_at: now_ms_i64(),
        },
    );
    emit_share_import_progress(
        ctx.bridge,
        &operation_id,
        "complete",
        artifacts.len(),
        artifacts.len(),
    );

    let mut out = json!({
        "workspacePath": workspace.to_string_lossy(),
        "sessionId": session_id,
        "contextId": context_id,
        "shareUrl": share_url,
        "title": title,
        "reused": false,
    });
    if let Some(identity) = workspace_identity
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("workspaceIdentity".to_owned(), json!(identity));
    }
    Ok(out)
}

fn create_imported_session(ctx: &RpcContext<'_>, create_params: &Value) -> String {
    if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
        && let Ok(resp) = kernel.call_rpc("session/create", create_params.clone())
        && let Some(id) = resp
            .get("sessionId")
            .or_else(|| resp.get("id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    {
        return id.to_owned();
    }
    format!("share-session-{}", uuid_token())
}

fn handle_share_get_imported_conversation(ctx: &RpcContext<'_>) -> RpcResult {
    let Some(context_id) = ctx.param_str("contextId") else {
        return Ok(Value::Null);
    };
    let workspace = ctx.workspace_path();
    let root = share_import_root(&workspace);
    let Ok(entries) = fs::read_dir(&root) else {
        return Ok(Value::Null);
    };
    for entry in entries.flatten() {
        let conv_path = entry.path().join("shared-conversation.json");
        let Ok(raw) = fs::read_to_string(&conv_path) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if doc["contextId"].as_str() != Some(context_id)
            && doc["shareId"].as_str() != Some(context_id)
        {
            continue;
        }
        let artifacts: Vec<Value> = doc["artifacts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|item| {
                let mut obj = Map::new();
                obj.insert(
                    "artifactId".to_owned(),
                    json!(
                        item["artifactId"]
                            .as_str()
                            .or_else(|| item["artifact_id"].as_str())
                            .unwrap_or_default()
                    ),
                );
                obj.insert(
                    "displayName".to_owned(),
                    json!(
                        item["displayName"]
                            .as_str()
                            .or_else(|| item["display_name"].as_str())
                            .unwrap_or("artifact")
                    ),
                );
                if let Some(mime) = item["mimeType"]
                    .as_str()
                    .or_else(|| item["mime_type"].as_str())
                {
                    obj.insert("mimeType".to_owned(), json!(mime));
                }
                if let Some(rel) = item["workspaceRelativePath"].as_str() {
                    obj.insert("workspaceRelativePath".to_owned(), json!(rel));
                }
                Value::Object(obj)
            })
            .collect();
        let mut out = json!({
            "shareId": doc["shareId"].as_str().unwrap_or_default(),
            "contextId": doc["contextId"].as_str().unwrap_or(context_id),
            "title": doc["title"].as_str().unwrap_or_default(),
            "rows": doc["rows"].as_array().cloned().unwrap_or_default(),
            "unsupportedRowCount": doc["unsupportedRowCount"].as_u64().unwrap_or(0),
            "artifacts": artifacts,
        });
        if let Some(blocks) = doc.get("content_blocks").and_then(Value::as_array)
            && let Some(obj) = out.as_object_mut()
        {
            obj.insert("contentBlocks".to_owned(), Value::Array(blocks.clone()));
        }
        return Ok(out);
    }
    Ok(Value::Null)
}

fn handle_share_list(ctx: &RpcContext<'_>) -> RpcResult {
    let include_revoked = ctx.param_bool("includeRevoked").unwrap_or(false);
    let items: Vec<Value> = load_local_shares_index()
        .into_iter()
        .filter(|item| include_revoked || item["revoked"].as_bool() != Some(true))
        .collect();
    Ok(json!({
        "items": items,
        "total": items.len(),
    }))
}

fn handle_share_revoke(ctx: &RpcContext<'_>) -> RpcResult {
    let share_code = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("shareCode"))
        .or_else(|| ctx.param_str("share_code"))
        .or_else(|| ctx.param_str("shareId"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少 shareCode"))?;

    let api_origin = resolve_effective_share_api_origin();
    if !api_origin.is_empty()
        && let Some(token) = load_access_token()
    {
        let transport = ReqwestTransport;
        let url = format!("{}/shares/{share_code}", api_origin.trim_end_matches('/'));
        let req = HttpRequest {
            method: "DELETE".to_owned(),
            url,
            headers: vec![
                ("Authorization".to_owned(), format!("Bearer {token}")),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body: None,
            multipart: Vec::new(),
            timeout_secs: 30,
        };
        let _ = transport.execute(&req);
    }

    if valid_share_code(share_code) {
        let dir = local_shares_root().join(share_code);
        if dir.is_dir() {
            let _ = fs::remove_dir_all(&dir);
        }
    }

    let mut items = load_local_shares_index();
    let mut found = false;
    for item in &mut items {
        if item["share_code"].as_str() == Some(share_code)
            || item["share_id"].as_str() == Some(share_code)
        {
            if let Some(obj) = item.as_object_mut() {
                obj.insert("revoked".to_owned(), json!(true));
            }
            found = true;
        }
    }
    if found {
        save_local_shares_index(&items).map_err(RpcError::internal)?;
    }

    Ok(json!({
        "success": true,
        "revoked": true,
        "shareCode": share_code,
    }))
}

// ── 4. 反馈中心与脱敏诊断归档（feedback） ────────────────────────────────────

fn feedback_runtime_for_bridge(bridge: &RpcBridge) -> Arc<FeedbackRuntime> {
    let instance_id = bridge.instance_id();
    let created = {
        let mut map = feedback_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = map.get(&instance_id) {
            return Arc::clone(existing);
        }
        let runtime = Arc::new(FeedbackRuntime {
            create_cancels: Mutex::new(BTreeMap::new()),
            upload_cancels: Mutex::new(BTreeMap::new()),
        });
        map.insert(instance_id, Arc::clone(&runtime));
        runtime
    };

    let rt_hook = Arc::clone(&created);
    bridge.register_shutdown_hook(move || {
        for flag in rt_hook
            .create_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
        {
            flag.store(true, Ordering::Release);
        }
        for flag in rt_hook
            .upload_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
        {
            flag.store(true, Ordering::Release);
        }
        feedback_runtimes()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&instance_id);
    });

    created
}

fn build_feedback_client<'a>(
    transport: &'a dyn HttpTransport,
    config_dir: &Path,
    api_base: String,
) -> FeedbackClient<'a> {
    FeedbackClient::new(transport, config_dir).with_api_base_url(api_base)
}

fn resolve_effective_feedback_api_base() -> String {
    let settings = load_settings_json();
    for key in [
        "feedbackApiBaseUrl",
        "feedbackApiBase",
        "customFeedbackEndpoint",
    ] {
        if let Some(raw) = settings.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim().trim_end_matches('/');
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return trimmed.to_owned();
            }
        }
    }
    resolve_feedback_api_base_url()
}

fn parse_attachment_kind(
    raw: Option<&str>,
    filename: &str,
    content_type: Option<&str>,
) -> AttachmentKind {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("log") => AttachmentKind::Log,
        Some("image") => AttachmentKind::Image,
        Some("other") => AttachmentKind::Other,
        _ => AttachmentKind::infer(filename, content_type),
    }
}

fn decode_binary_payload(obj: &Value) -> Result<Vec<u8>, RpcError> {
    if let Some(raw_b64) = obj
        .get("dataBase64")
        .or_else(|| obj.get("bytesBase64"))
        .and_then(Value::as_str)
    {
        let stripped = raw_b64
            .trim()
            .split_once(";base64,")
            .map(|(_, data)| data)
            .unwrap_or_else(|| raw_b64.trim());
        return BASE64_STANDARD
            .decode(stripped)
            .map_err(|error| RpcError::invalid_params(format!("无效的 base64 数据：{error}")));
    }

    if let Some(arr) = obj
        .get("data")
        .or_else(|| obj.get("bytes"))
        .and_then(Value::as_array)
    {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let byte = item
                .as_u64()
                .and_then(|v| u8::try_from(v).ok())
                .ok_or_else(|| RpcError::invalid_params("二进制数组包含非法字节"))?;
            out.push(byte);
        }
        return Ok(out);
    }

    if let Some(map) = obj
        .get("data")
        .or_else(|| obj.get("bytes"))
        .and_then(Value::as_object)
    {
        let mut indexed: Vec<(usize, u8)> = Vec::with_capacity(map.len());
        for (k, v) in map {
            let idx = k
                .parse::<usize>()
                .map_err(|_| RpcError::invalid_params("二进制对象键必须为数字索引"))?;
            let byte = v
                .as_u64()
                .and_then(|val| u8::try_from(val).ok())
                .ok_or_else(|| RpcError::invalid_params("二进制对象包含非法字节"))?;
            indexed.push((idx, byte));
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        return Ok(indexed.into_iter().map(|(_, byte)| byte).collect());
    }

    Err(RpcError::invalid_params(
        "缺少二进制附件载荷（dataBase64 / bytesBase64 / data）",
    ))
}

fn feedback_attachment_to_json(attachment: &FeedbackAttachment) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(attachment.id));
    obj.insert("kind".to_owned(), json!(attachment.kind.as_api()));
    obj.insert("filename".to_owned(), json!(attachment.filename));
    obj.insert("size".to_owned(), json!(attachment.size));
    if let Some(sha) = &attachment.sha256 {
        obj.insert("sha256".to_owned(), json!(sha));
    }
    obj.insert("redacted".to_owned(), json!(attachment.redacted));
    if let Some(ct) = &attachment.content_type {
        obj.insert("content_type".to_owned(), json!(ct));
    }
    if let Some(url) = &attachment.download_url {
        obj.insert("download_url".to_owned(), json!(url));
    }
    if let Some(url) = &attachment.preview_url {
        obj.insert("preview_url".to_owned(), json!(url));
    }
    obj.insert("created_at".to_owned(), json!(attachment.created_at));
    Value::Object(obj)
}

fn feedback_comment_to_json(comment: &FeedbackComment) -> Value {
    let attachments: Vec<Value> = comment
        .attachments
        .iter()
        .map(|att| {
            let mut obj = Map::new();
            obj.insert("id".to_owned(), json!(att.id));
            obj.insert("filename".to_owned(), json!(att.filename));
            obj.insert("size".to_owned(), json!(att.size));
            if let Some(ct) = &att.content_type {
                obj.insert("content_type".to_owned(), json!(ct));
            }
            if let Some(url) = &att.download_url {
                obj.insert("download_url".to_owned(), json!(url));
            }
            if let Some(url) = &att.preview_url {
                obj.insert("preview_url".to_owned(), json!(url));
            }
            Value::Object(obj)
        })
        .collect();
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(comment.id));
    if let Some(mid) = &comment.message_id {
        obj.insert("message_id".to_owned(), json!(mid));
    }
    if let Some(uid) = &comment.author_user_id {
        obj.insert("author_user_id".to_owned(), json!(uid));
    }
    if let Some(name) = &comment.author_display_name {
        obj.insert("author_display_name".to_owned(), json!(name));
    }
    obj.insert("body".to_owned(), json!(comment.body));
    obj.insert("attachments".to_owned(), Value::Array(attachments));
    obj.insert("is_staff".to_owned(), json!(comment.is_staff));
    obj.insert("created_at".to_owned(), json!(comment.created_at));
    Value::Object(obj)
}

fn feedback_event_to_json(event: &FeedbackTicketEvent) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(event.id));
    obj.insert("event_type".to_owned(), json!(event.event_type.as_api()));
    obj.insert("summary".to_owned(), json!(event.summary));
    if let Some(actor) = &event.actor_display_name {
        obj.insert("actor_display_name".to_owned(), json!(actor));
    }
    if let Some(payload) = &event.payload {
        obj.insert("payload".to_owned(), payload.clone());
    }
    obj.insert("created_at".to_owned(), json!(event.created_at));
    Value::Object(obj)
}

fn feedback_ticket_detail_to_json(detail: &FeedbackTicketDetail) -> Value {
    let mut value = serde_json::to_value(&detail.summary).unwrap_or_else(|_| json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert("description".to_owned(), json!(detail.description));
        if let Some(framework) = &detail.framework {
            obj.insert("framework".to_owned(), json!(framework));
        }
        if let Some(reporter) = &detail.reporter {
            obj.insert(
                "reporter".to_owned(),
                serde_json::to_value(reporter).unwrap_or(Value::Null),
            );
        }
        if let Some(device) = &detail.device {
            obj.insert(
                "device".to_owned(),
                serde_json::to_value(device).unwrap_or(Value::Null),
            );
        }
        obj.insert(
            "attachments".to_owned(),
            Value::Array(
                detail
                    .attachments
                    .iter()
                    .map(feedback_attachment_to_json)
                    .collect(),
            ),
        );
        obj.insert(
            "comments".to_owned(),
            Value::Array(
                detail
                    .comments
                    .iter()
                    .map(feedback_comment_to_json)
                    .collect(),
            ),
        );
        obj.insert(
            "events".to_owned(),
            Value::Array(detail.events.iter().map(feedback_event_to_json).collect()),
        );
        if let Some(lark) = &detail.lark_record_id {
            obj.insert("lark_record_id".to_owned(), json!(lark));
        }
    }
    value
}

fn parse_create_feedback_input(raw: &Value, device_mid: &str) -> CreateFeedbackInput {
    let description = raw
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| build_feedback_title(&description));
    let ticket_type = raw
        .get("type")
        .and_then(Value::as_str)
        .and_then(TicketType::parse)
        .unwrap_or_default();
    let severity = raw
        .get("severity")
        .and_then(Value::as_str)
        .and_then(Severity::parse);
    let module = raw
        .get("module")
        .and_then(Value::as_str)
        .and_then(Module::parse);
    let reporter = raw
        .get("reporter")
        .and_then(|value| serde_json::from_value::<FeedbackReporter>(value.clone()).ok());
    let mut device = raw
        .get("device")
        .and_then(|value| serde_json::from_value::<FeedbackDeviceInfo>(value.clone()).ok())
        .unwrap_or_else(current_device_snapshot);
    if device.device_mid.is_none() && !device_mid.is_empty() {
        device.device_mid = Some(device_mid.to_owned());
    }
    CreateFeedbackInput {
        title,
        description,
        ticket_type,
        severity,
        module,
        framework: raw
            .get("framework")
            .and_then(Value::as_str)
            .map(str::to_owned),
        source: raw.get("source").and_then(Value::as_str).map(str::to_owned),
        reporter,
        device: Some(device),
        contact: raw
            .get("contact")
            .and_then(Value::as_str)
            .map(str::to_owned),
        locale: raw.get("locale").and_then(Value::as_str).map(str::to_owned),
    }
}

fn local_ticket_detail_path(config_dir: &Path, ticket_id: &str) -> PathBuf {
    let safe_id: String = ticket_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    feedback_root_dir(config_dir)
        .join("tickets")
        .join(format!("{safe_id}.json"))
}

fn load_local_ticket_detail(config_dir: &Path, ticket_id: &str) -> Option<Value> {
    let path = local_ticket_detail_path(config_dir, ticket_id);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_local_ticket_detail(config_dir: &Path, ticket_id: &str, doc: &Value) -> Result<(), String> {
    let path = local_ticket_detail_path(config_dir, ticket_id);
    let bytes = serde_json::to_vec_pretty(doc)
        .map_err(|error| format!("序列化本地工单详情失败：{error}"))?;
    write_bytes_atomic(&path, &bytes)
}

fn dispatch_feedback_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getIssueUrl" | "getGithubIssueUrl" => handle_feedback_get_issue_url(ctx),
        "getDeviceSnapshot" => handle_feedback_get_device_snapshot(),
        "isLoggedIn" => handle_feedback_is_logged_in(),
        "prepareCompactLogArchive" | "exportDiagnostics" | "createLogArchive" => {
            handle_feedback_prepare_log_archive(ctx)
        }
        "cleanupPreparedLogArchive" => handle_feedback_cleanup_log_archive(ctx),
        "revealLogArchive" => handle_feedback_reveal_log_archive(ctx),
        "create" => handle_feedback_create(ctx, false),
        "submit" => handle_feedback_create(ctx, true),
        "cancelCreate" => handle_feedback_cancel_create(ctx),
        "list" | "listTickets" => handle_feedback_list(ctx),
        "get" | "getTicket" => handle_feedback_get(ctx),
        "comment" => handle_feedback_comment(ctx),
        "uploadAttachment" => handle_feedback_upload_attachment(ctx, false),
        "uploadAttachmentWithProgress" => handle_feedback_upload_attachment(ctx, true),
        "uploadAttachmentData" => handle_feedback_upload_attachment_data(ctx),
        "cancelUpload" => handle_feedback_cancel_upload(ctx),
        "attachLogsFromExport" => handle_feedback_attach_logs_from_export(ctx),
        _ => Err(RpcError::invalid_params(format!(
            "Unknown feedback method: {method}"
        ))),
    }
}

fn handle_feedback_get_issue_url(ctx: &RpcContext<'_>) -> RpcResult {
    let mut url = build_github_issue_url(
        crate::about::product_version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if let Some(title) = ctx.param_str("title") {
        let redacted = redact_feedback_text(title);
        if let Ok(mut parsed) = url::Url::parse(&url) {
            parsed.query_pairs_mut().append_pair("title", &redacted);
            url = parsed.to_string();
        }
    }
    Ok(json!({ "url": url }))
}

fn handle_feedback_get_device_snapshot() -> RpcResult {
    let mut snapshot = current_device_snapshot();
    let config_dir = resolve_config_dir();
    snapshot.device_mid = Some(crate::onboarding_record::ensure_device_mid(&config_dir));
    serde_json::to_value(snapshot).map_err(|error| RpcError::internal(error.to_string()))
}

fn handle_feedback_is_logged_in() -> RpcResult {
    let api_base = resolve_effective_feedback_api_base();
    if api_base.is_empty() {
        return Ok(Value::Bool(false));
    }
    let config_dir = resolve_config_dir();
    let transport = ReqwestTransport;
    let client = build_feedback_client(&transport, &config_dir, api_base);
    Ok(Value::Bool(client.is_logged_in()))
}

fn handle_feedback_prepare_log_archive(ctx: &RpcContext<'_>) -> RpcResult {
    let full = ctx.param_bool("full").unwrap_or(false);
    let progress_id = ctx.param_str("progressId").map(str::to_owned);
    let max_total_bytes = ctx.param_u64("maxTotalBytes").unwrap_or(if full {
        MAX_TOTAL_BYTES
    } else {
        COMPACT_MAX_TOTAL_BYTES
    });
    let (config_dir, cli_root, storage_root) = resolve_feedback_paths();
    let output_root = ctx
        .param_str("outputDir")
        .map(PathBuf::from)
        .unwrap_or_else(|| feedback_root_dir(&config_dir).join("logs"));
    let sources = if full {
        default_full_sources(&config_dir, &cli_root, &storage_root)
    } else {
        vec![FeedbackArchiveSource::diagnostic(
            config_dir.join("logs"),
            "logs",
        )]
    };

    let bridge = ctx.bridge;
    let archive = create_feedback_diagnostic_archive(
        &sources,
        &output_root,
        now_ms_i64(),
        max_total_bytes,
        |written, budget| {
            if let Some(pid) = progress_id.as_deref() {
                bridge.push_service_event(
                    "feedback",
                    "onDynamicUploadProgress",
                    json!({
                        "id": pid,
                        "phase": "preparing",
                        "uploadedBytes": written,
                        "totalBytes": budget,
                    }),
                    Some(pid),
                );
            }
        },
    )
    .map_err(RpcError::internal)?;

    Ok(json!({
        "path": archive.path.to_string_lossy(),
        "size": archive.size,
    }))
}

fn handle_feedback_cleanup_log_archive(ctx: &RpcContext<'_>) -> RpcResult {
    let Some(raw_path) = ctx.arg_str(0).or_else(|| ctx.param_str("path")) else {
        return Ok(Value::Null);
    };
    let path = Path::new(raw_path);
    if path.exists() || path.parent().is_some_and(Path::exists) {
        let _ = cleanup_prepared_archive(path);
    }
    Ok(Value::Null)
}

fn handle_feedback_reveal_log_archive(ctx: &RpcContext<'_>) -> RpcResult {
    let raw_path = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("path"))
        .ok_or_else(|| RpcError::invalid_params("缺少归档路径"))?;
    if !ctx.bridge.snapshot_mode() && !is_headless_dialogs_env() {
        let _ = crate::platform::reveal_in_file_manager(Path::new(raw_path));
    }
    Ok(Value::Null)
}

fn handle_feedback_create(ctx: &RpcContext<'_>, is_submit_alias: bool) -> RpcResult {
    let input_val = ctx
        .arg(0)
        .ok_or_else(|| RpcError::invalid_params("缺少反馈提交参数"))?;
    let operation_id = ctx
        .arg(1)
        .and_then(|v| v.get("operationId"))
        .and_then(Value::as_str)
        .or_else(|| ctx.param_str("operationId"))
        .map(str::to_owned);

    let (config_dir, cli_root, storage_root) = resolve_feedback_paths();
    let device_mid = crate::onboarding_record::ensure_device_mid(&config_dir);
    let ticket_input = parse_create_feedback_input(input_val, &device_mid);

    let rt = feedback_runtime_for_bridge(ctx.bridge);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Some(op_id) = &operation_id {
        rt.create_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(op_id.clone(), Arc::clone(&cancel_flag));
    }

    let api_base = resolve_effective_feedback_api_base();
    let result = if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, &config_dir, api_base);
        if is_submit_alias
            && (input_val.get("screenshots").is_some()
                || input_val.get("includeLogs").and_then(Value::as_bool) == Some(true))
        {
            let mut screenshots = Vec::new();
            if let Some(arr) = input_val.get("screenshots").and_then(Value::as_array) {
                for item in arr {
                    if let Ok(bytes) = decode_binary_payload(item) {
                        let name = item["filename"].as_str().unwrap_or("screenshot.png");
                        if let Ok(draft) = prepare_screenshot_from_bytes(name, &bytes) {
                            screenshots.push(draft);
                        }
                    }
                }
            }
            let req = FeedbackSubmissionRequest {
                ticket_input,
                screenshots,
                include_logs: input_val
                    .get("includeLogs")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                operation_id: operation_id.clone().unwrap_or_else(client_request_id),
            };
            match run_feedback_submission(
                &client,
                &req,
                &config_dir,
                &cli_root,
                &storage_root,
                &cancel_flag,
                &mut |_| {},
            ) {
                FeedbackSubmissionResult::Success { ticket_id }
                | FeedbackSubmissionResult::Partial { ticket_id, .. } => {
                    match client.get(&ticket_id) {
                        Ok(detail) => Ok(feedback_ticket_detail_to_json(&detail)),
                        Err(_) => Ok(json!({ "id": ticket_id })),
                    }
                }
                FeedbackSubmissionResult::Canceled => {
                    Err(RpcError::internal("Feedback submission canceled"))
                }
                FeedbackSubmissionResult::Failed { message, .. } => {
                    Err(RpcError::internal(message))
                }
            }
        } else {
            let options = CreateTicketOptions {
                idempotency_key: operation_id.clone(),
            };
            match client.create(&ticket_input, &options, Some(&cancel_flag)) {
                Ok(detail) => {
                    let store = FeedbackTicketStore::new(&config_dir);
                    let _ = store.record_detail(&device_mid, &detail);
                    Ok(feedback_ticket_detail_to_json(&detail))
                }
                Err(error) => Err(RpcError::internal(error.message)),
            }
        }
    } else {
        create_local_feedback_ticket(
            &config_dir,
            &cli_root,
            &storage_root,
            &device_mid,
            &ticket_input,
            input_val
                .get("includeLogs")
                .and_then(Value::as_bool)
                .unwrap_or(is_submit_alias),
            &cancel_flag,
        )
    };

    if let Some(op_id) = &operation_id {
        rt.create_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(op_id);
    }
    result
}

fn create_local_feedback_ticket(
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    device_mid: &str,
    input: &CreateFeedbackInput,
    include_logs: bool,
    cancel: &AtomicBool,
) -> RpcResult {
    if cancel.load(Ordering::Acquire) {
        return Err(RpcError::internal("Feedback creation canceled"));
    }
    let now = crate::extensions::now_iso();
    let ticket_id = format!("local-{}", uuid_token());
    let title = redact_feedback_text(&input.title);
    let description = redact_feedback_text(&input.description);

    let mut attachments = Vec::new();
    let mut diagnostic_archive_path: Option<String> = None;
    if include_logs {
        let output_root = feedback_root_dir(config_dir).join("logs");
        if let Ok(archive) = prepare_feedback_log_archive(
            config_dir,
            cli_root,
            storage_root,
            &output_root,
            true,
            now_ms_i64(),
            None,
        ) {
            let sha = fs::read(&archive.path).ok().map(|bytes| sha256_hex(&bytes));
            let filename = archive
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("nibi-diagnostic-logs.zip")
                .to_owned();
            diagnostic_archive_path = Some(archive.path.to_string_lossy().into_owned());
            attachments.push(FeedbackAttachment {
                id: 1,
                kind: AttachmentKind::Log,
                filename,
                size: archive.size,
                sha256: sha,
                redacted: true,
                content_type: Some("application/zip".to_owned()),
                download_url: None,
                preview_url: None,
                created_at: now.clone(),
            });
        }
    }

    let summary = FeedbackTicketSummary {
        id: ticket_id.clone(),
        title,
        ticket_type: input.ticket_type,
        severity: input.severity,
        module: input.module,
        status: TicketStatus::Submitted,
        assignee_id: None,
        assignee_display: None,
        reporter_display: input
            .reporter
            .as_ref()
            .and_then(|reporter| reporter.display_name.clone()),
        unread: Some(false),
        last_user_activity_at: Some(now.clone()),
        created_at: now.clone(),
        updated_at: now,
    };
    let detail = FeedbackTicketDetail {
        summary,
        description,
        framework: input.framework.clone(),
        reporter: input.reporter.clone(),
        device: input.device.clone(),
        attachments,
        comments: Vec::new(),
        events: Vec::new(),
        lark_record_id: None,
    };

    let store = FeedbackTicketStore::new(config_dir);
    let _ = store.record_detail(device_mid, &detail);

    let mut doc = feedback_ticket_detail_to_json(&detail);
    let issue_url = build_github_issue_url(
        crate::about::product_version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("issueUrl".to_owned(), json!(issue_url));
        if let Some(path) = diagnostic_archive_path {
            obj.insert("diagnosticArchivePath".to_owned(), json!(path));
        }
    }
    let _ = save_local_ticket_detail(config_dir, &ticket_id, &doc);
    Ok(doc)
}

fn handle_feedback_cancel_create(ctx: &RpcContext<'_>) -> RpcResult {
    let Some(op_id) = ctx.arg_str(0).or_else(|| ctx.param_str("operationId")) else {
        return Ok(Value::Null);
    };
    let rt = feedback_runtime_for_bridge(ctx.bridge);
    if let Some(flag) = rt
        .create_cancels
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(op_id)
    {
        flag.store(true, Ordering::Release);
    }
    Ok(Value::Null)
}

fn handle_feedback_list(ctx: &RpcContext<'_>) -> RpcResult {
    let query = FeedbackListQuery {
        mine: ctx.param_bool("mine"),
        status: ctx.param_str("status").map(TicketStatus::from_api),
        ticket_type: ctx.param_str("type").and_then(TicketType::parse),
        offset: ctx.param_u64("offset").map(|v| v as u32),
        limit: ctx.param_u64("limit").map(|v| v as u32),
    };
    let config_dir = resolve_config_dir();
    let api_base = resolve_effective_feedback_api_base();
    if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, &config_dir, api_base);
        if client.is_logged_in() {
            let result = client
                .list(&query)
                .map_err(|error| RpcError::internal(error.message))?;
            let items: Vec<Value> = result
                .items
                .iter()
                .filter_map(|item| serde_json::to_value(item).ok())
                .collect();
            return Ok(json!({
                "items": items,
                "total": result.total,
            }));
        }
    }

    let device_mid = crate::onboarding_record::ensure_device_mid(&config_dir);
    let store = FeedbackTicketStore::new(&config_dir);
    let summaries = store.list(&device_mid, &query);
    let items: Vec<Value> = summaries
        .iter()
        .filter_map(|item| serde_json::to_value(item).ok())
        .collect();
    Ok(json!({
        "items": items,
        "total": items.len(),
    }))
}

fn handle_feedback_get(ctx: &RpcContext<'_>) -> RpcResult {
    let id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少工单 id"))?;
    let config_dir = resolve_config_dir();
    let api_base = resolve_effective_feedback_api_base();
    if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, &config_dir, api_base);
        if client.is_logged_in() {
            let detail = client
                .get(id)
                .map_err(|error| RpcError::internal(error.message))?;
            return Ok(feedback_ticket_detail_to_json(&detail));
        }
    }

    if let Some(doc) = load_local_ticket_detail(&config_dir, id) {
        return Ok(doc);
    }

    let device_mid = crate::onboarding_record::ensure_device_mid(&config_dir);
    let store = FeedbackTicketStore::new(&config_dir);
    let summary = store
        .list(&device_mid, &FeedbackListQuery::default())
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| RpcError::invalid_params(format!("未找到反馈工单：{id}")))?;
    let detail = FeedbackTicketDetail {
        summary,
        description: String::new(),
        framework: None,
        reporter: None,
        device: None,
        attachments: Vec::new(),
        comments: Vec::new(),
        events: Vec::new(),
        lark_record_id: None,
    };
    Ok(feedback_ticket_detail_to_json(&detail))
}

fn handle_feedback_comment(ctx: &RpcContext<'_>) -> RpcResult {
    let id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少工单 id"))?;
    let body = ctx
        .arg_str(1)
        .or_else(|| ctx.param_str("body"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("评论内容不能为空"))?;

    let config_dir = resolve_config_dir();
    let api_base = resolve_effective_feedback_api_base();
    if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, &config_dir, api_base);
        if client.is_logged_in() {
            let comment = client
                .comment(id, body)
                .map_err(|error| RpcError::internal(error.message))?;
            return Ok(feedback_comment_to_json(&comment));
        }
    }

    let now = crate::extensions::now_iso();
    let comment = FeedbackComment {
        id: now_ms_i64(),
        message_id: Some(format!("msg-{}", uuid_token())),
        author_user_id: None,
        author_display_name: None,
        body: redact_feedback_text(body),
        attachments: Vec::new(),
        is_staff: false,
        created_at: now,
    };
    let comment_json = feedback_comment_to_json(&comment);
    if let Some(mut doc) = load_local_ticket_detail(&config_dir, id) {
        if let Some(comments) = doc.get_mut("comments").and_then(Value::as_array_mut) {
            comments.push(comment_json.clone());
        }
        let _ = save_local_ticket_detail(&config_dir, id, &doc);
    }
    Ok(comment_json)
}

fn emit_feedback_upload_progress(
    bridge: &RpcBridge,
    progress_id: Option<&str>,
    phase: &str,
    uploaded: u64,
    total: u64,
) {
    let Some(pid) = progress_id.filter(|value| !value.is_empty()) else {
        return;
    };
    bridge.push_service_event(
        "feedback",
        "onDynamicUploadProgress",
        json!({
            "id": pid,
            "phase": phase,
            "uploadedBytes": uploaded,
            "totalBytes": total,
        }),
        Some(pid),
    );
}

fn handle_feedback_upload_attachment(ctx: &RpcContext<'_>, with_progress: bool) -> RpcResult {
    let id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少工单 id"))?;
    let kind_raw = ctx.arg_str(1).or_else(|| ctx.param_str("kind"));
    let file_obj = ctx
        .arg(2)
        .or_else(|| ctx.arg(0).and_then(|v| v.get("file")))
        .ok_or_else(|| RpcError::invalid_params("缺少附件文件参数"))?;
    let file_path = file_obj
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("附件缺少 path"))?;
    let progress_id = if with_progress {
        ctx.arg_str(3)
            .or_else(|| ctx.param_str("progressId"))
            .map(str::to_owned)
    } else {
        None
    };

    let filename = file_obj
        .get("filename")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            Path::new(file_path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment.bin")
                .to_owned()
        });
    let content_type = file_obj
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream")
        .to_owned();
    let message_id = file_obj.get("messageId").and_then(Value::as_str);
    let kind = parse_attachment_kind(kind_raw, &filename, Some(&content_type));

    let rt = feedback_runtime_for_bridge(ctx.bridge);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Some(pid) = &progress_id {
        rt.upload_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(pid.clone(), Arc::clone(&cancel_flag));
    }

    emit_feedback_upload_progress(ctx.bridge, progress_id.as_deref(), "preparing", 0, 0);
    let data = fs::read(file_path).map_err(|error| {
        if let Some(pid) = &progress_id {
            rt.upload_cancels
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(pid);
        }
        RpcError::internal(format!("读取附件失败：{error}"))
    })?;
    let total = data.len() as u64;
    if total > kind.max_bytes() {
        if let Some(pid) = &progress_id {
            rt.upload_cancels
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(pid);
        }
        return Err(RpcError::invalid_params(format!(
            "附件超过上限（{} 字节）",
            kind.max_bytes()
        )));
    }

    emit_feedback_upload_progress(ctx.bridge, progress_id.as_deref(), "uploading", 0, total);
    let config_dir = resolve_config_dir();
    let res = persist_or_upload_feedback_attachment(
        &config_dir,
        id,
        kind,
        &filename,
        &content_type,
        &data,
        message_id,
        &cancel_flag,
    );

    if let Some(pid) = &progress_id {
        rt.upload_cancels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(pid);
    }

    match &res {
        Ok(_) => emit_feedback_upload_progress(
            ctx.bridge,
            progress_id.as_deref(),
            "complete",
            total,
            total,
        ),
        Err(_) if cancel_flag.load(Ordering::Acquire) => {
            emit_feedback_upload_progress(ctx.bridge, progress_id.as_deref(), "canceled", 0, total)
        }
        Err(_) => {}
    }
    res
}

fn handle_feedback_upload_attachment_data(ctx: &RpcContext<'_>) -> RpcResult {
    let id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少工单 id"))?;
    let kind_raw = ctx.arg_str(1).or_else(|| ctx.param_str("kind"));
    let file_obj = ctx
        .arg(2)
        .or_else(|| ctx.arg(0).and_then(|v| v.get("file")))
        .ok_or_else(|| RpcError::invalid_params("缺少附件数据参数"))?;
    let filename = file_obj
        .get("filename")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("attachment.bin");
    let content_type = file_obj
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("application/octet-stream");
    let message_id = file_obj.get("messageId").and_then(Value::as_str);
    let kind = parse_attachment_kind(kind_raw, filename, Some(content_type));

    let data = decode_binary_payload(file_obj)?;
    if kind == AttachmentKind::Image {
        validate_screenshot_source_size(data.len() as u64).map_err(RpcError::invalid_params)?;
    }
    if data.len() as u64 > kind.max_bytes() {
        return Err(RpcError::invalid_params(format!(
            "附件超过上限（{} 字节）",
            kind.max_bytes()
        )));
    }

    let config_dir = resolve_config_dir();
    let cancel = AtomicBool::new(false);
    persist_or_upload_feedback_attachment(
        &config_dir,
        id,
        kind,
        filename,
        content_type,
        &data,
        message_id,
        &cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn persist_or_upload_feedback_attachment(
    config_dir: &Path,
    ticket_id: &str,
    kind: AttachmentKind,
    filename: &str,
    content_type: &str,
    data: &[u8],
    message_id: Option<&str>,
    cancel: &AtomicBool,
) -> RpcResult {
    if cancel.load(Ordering::Acquire) {
        return Err(RpcError::internal("Upload canceled"));
    }
    let api_base = resolve_effective_feedback_api_base();
    if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, config_dir, api_base);
        if client.is_logged_in() {
            let attachment = client
                .upload_file(
                    ticket_id,
                    kind,
                    filename,
                    content_type,
                    data,
                    message_id,
                    Some(cancel),
                )
                .map_err(|error| RpcError::internal(error.message))?;
            return Ok(feedback_attachment_to_json(&attachment));
        }
    }

    let attachment = FeedbackAttachment {
        id: now_ms_i64(),
        kind,
        filename: filename.to_owned(),
        size: data.len() as u64,
        sha256: Some(sha256_hex(data)),
        redacted: kind == AttachmentKind::Log,
        content_type: Some(content_type.to_owned()),
        download_url: None,
        preview_url: None,
        created_at: crate::extensions::now_iso(),
    };
    let attachment_json = feedback_attachment_to_json(&attachment);
    if let Some(mut doc) = load_local_ticket_detail(config_dir, ticket_id) {
        if let Some(list) = doc.get_mut("attachments").and_then(Value::as_array_mut) {
            list.push(attachment_json.clone());
        }
        let _ = save_local_ticket_detail(config_dir, ticket_id, &doc);
    }
    Ok(attachment_json)
}

fn handle_feedback_cancel_upload(ctx: &RpcContext<'_>) -> RpcResult {
    let Some(progress_id) = ctx.arg_str(0).or_else(|| ctx.param_str("progressId")) else {
        return Ok(Value::Null);
    };
    let rt = feedback_runtime_for_bridge(ctx.bridge);
    if let Some(flag) = rt
        .upload_cancels
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(progress_id)
    {
        flag.store(true, Ordering::Release);
    }
    emit_feedback_upload_progress(ctx.bridge, Some(progress_id), "canceled", 0, 0);
    Ok(Value::Null)
}

fn handle_feedback_attach_logs_from_export(ctx: &RpcContext<'_>) -> RpcResult {
    let ticket_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("id"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_params("缺少工单 id"))?;
    let full = ctx
        .arg(1)
        .and_then(|v| v.get("full"))
        .and_then(Value::as_bool)
        .or_else(|| ctx.param_bool("full"))
        .unwrap_or(true);
    let (config_dir, cli_root, storage_root) = resolve_feedback_paths();

    let api_base = resolve_effective_feedback_api_base();
    if !api_base.is_empty() {
        let transport = ReqwestTransport;
        let client = build_feedback_client(&transport, &config_dir, api_base);
        if client.is_logged_in() {
            let cancel = AtomicBool::new(false);
            let attachment = upload_log_archive_for_ticket(
                &client,
                ticket_id,
                &config_dir,
                &cli_root,
                &storage_root,
                &cancel,
                &mut |_| {},
            )
            .map_err(|error| RpcError::internal(error.message))?;
            return Ok(feedback_attachment_to_json(&attachment));
        }
    }

    let output_root = feedback_root_dir(&config_dir).join("logs");
    let archive = prepare_feedback_log_archive(
        &config_dir,
        &cli_root,
        &storage_root,
        &output_root,
        full,
        now_ms_i64(),
        None,
    )
    .map_err(RpcError::internal)?;
    let bytes = fs::read(&archive.path).map_err(|error| RpcError::internal(error.to_string()))?;
    let filename = archive
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("nibi-diagnostic-logs.zip")
        .to_owned();
    let attachment = FeedbackAttachment {
        id: now_ms_i64(),
        kind: AttachmentKind::Log,
        filename,
        size: archive.size,
        sha256: Some(sha256_hex(&bytes)),
        redacted: true,
        content_type: Some("application/zip".to_owned()),
        download_url: None,
        preview_url: None,
        created_at: crate::extensions::now_iso(),
    };
    let mut attachment_json = feedback_attachment_to_json(&attachment);
    if let Some(obj) = attachment_json.as_object_mut() {
        obj.insert(
            "path".to_owned(),
            json!(archive.path.to_string_lossy().into_owned()),
        );
    }
    if let Some(mut doc) = load_local_ticket_detail(&config_dir, ticket_id) {
        if let Some(list) = doc.get_mut("attachments").and_then(Value::as_array_mut) {
            list.push(attachment_json.clone());
        }
        let _ = save_local_ticket_detail(&config_dir, ticket_id, &doc);
    }
    Ok(attachment_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{
        DownloadProgressState, ReadyUpdatePackage, ResolvedUpdateFile, parse_github_release_json,
    };

    #[test]
    fn preinstalled_tools_fallback_uses_null_when_catalog_unavailable() {
        let state = preinstalled_tools_fallback_json();
        assert_eq!(state["catalogAvailable"], json!(false));
        assert!(state["tools"].is_null());
        assert_eq!(state["installable"], json!([]));
    }

    #[test]
    fn update_state_payload_uses_numeric_string_progress_and_wire_fields() {
        let mut sm = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        assert_eq!(
            update_state_payload(&sm),
            json!({ "kind": "idle", "enabled": true })
        );

        sm.phase = UpdatePhase::DownloadProgress(DownloadProgressState {
            version: Some("4.5.0".to_owned()),
            channel: ReleaseChannel::Stable,
            percent: 42,
            transferred_bytes: Some(4_200_000),
            total_bytes: Some(10_000_000),
            verifying: false,
            release_date: None,
            release_notes: None,
        });
        let progress = update_state_payload(&sm);
        assert_eq!(progress["kind"], json!("download-progress"));
        assert_eq!(progress["progress"], json!("42"));
        assert_eq!(progress["transferredBytes"], json!(4_200_000));
        assert_eq!(progress["totalBytes"], json!(10_000_000));
        assert_eq!(progress["version"], json!("4.5.0"));

        sm.phase = UpdatePhase::UpdateDownloaded(ReadyUpdatePackage {
            version: "4.5.0".to_owned(),
            channel: ReleaseChannel::Stable,
            local_path: Some(PathBuf::from("/tmp/nibi.exe")),
            restored_from_pending: false,
            release_date: None,
            release_notes: None,
        });
        let downloaded = update_state_payload(&sm);
        assert_eq!(downloaded["kind"], json!("update-downloaded"));
        assert_eq!(downloaded["version"], json!("4.5.0"));
    }

    #[test]
    fn github_release_json_supports_direct_sha256_and_macos_assets() {
        let sha_hex = "a".repeat(64);
        let payload = json!({
            "tag_name": "v4.6.0",
            "published_at": "2026-12-30T00:00:00Z",
            "body": "# v4.6.0\n- Direct asset checksums",
            "assets": [
                {
                    "name": "NIBI-4.6.0-windows-x64-setup.exe",
                    "size": 1024,
                    "sha256": sha_hex,
                    "browser_download_url": "http://127.0.0.1:9999/nibi-win-x64-setup.exe",
                },
                {
                    "name": "NIBI-4.6.0-darwin-arm64.dmg",
                    "size": 2048,
                    "sha256": sha_hex,
                    "browser_download_url": "http://127.0.0.1:9999/nibi-darwin-arm64.dmg",
                },
            ],
        })
        .to_string();

        let win = parse_github_release_json(
            &payload,
            "windows-x86_64",
            ReleaseChannel::Stable,
            None,
            None,
            "4.5.0",
        )
        .expect("windows asset with direct sha256");
        assert_eq!(win.version, "4.6.0");
        assert_eq!(win.file.sha2.as_deref(), Some(sha_hex.as_str()));

        let mac = parse_github_release_json(
            &payload,
            "darwin-arm64",
            ReleaseChannel::Stable,
            None,
            None,
            "4.5.0",
        )
        .expect("macos asset");
        assert_eq!(mac.file.cache_filename, "NIBI-4.6.0-darwin-arm64.dmg");
    }

    #[test]
    fn share_capabilities_and_message_synthesis_match_contract() {
        let caps = local_share_capabilities_json(false);
        assert_eq!(caps["schema_version"], json!(1));
        assert_eq!(caps["localHtmlExport"], json!(true));
        assert_eq!(caps["localMarkdownExport"], json!(true));
        assert_eq!(caps["remoteShareEnabled"], json!(false));

        let rows = synthesize_rows_from_messages(&[
            json!({ "role": "user", "content": "Hello <world>" }),
            json!({ "role": "assistant", "content": "Hi there!" }),
        ]);
        let turns = available_product_turns(&rows);
        assert_eq!(turns.len(), 1);
        let mut reader = ShareArtifactReader::new(std::env::temp_dir(), "s1".to_owned(), None);
        let projection =
            build_public_projection(&rows, &turns, &mut reader, &SharePublishLimits::default())
                .expect("projection");
        let html = export_projection_html("Test <Share>", &projection);
        assert!(html.contains("&lt;world&gt;"));
        assert!(html.contains("Hi there!"));
        let md = export_projection_markdown("Test Share", &projection);
        assert!(md.contains("## User"));
        assert!(md.contains("Hi there!"));
    }

    #[test]
    fn decode_binary_payload_supports_base64_array_and_indexed_map() {
        let raw_b64 = json!({ "dataBase64": "aGVsbG8=" });
        let from_b64 = decode_binary_payload(&raw_b64).expect("base64");
        assert_eq!(from_b64, b"hello");

        let from_arr = decode_binary_payload(&json!({ "data": [104, 105] })).expect("array");
        assert_eq!(from_arr, b"hi");

        let from_map =
            decode_binary_payload(&json!({ "bytes": { "1": 66, "0": 65 } })).expect("map");
        assert_eq!(from_map, b"AB");
    }

    #[test]
    fn feedback_github_issue_url_and_resolved_file_smoke() {
        let url = build_github_issue_url("4.5.0", "linux", "x86_64");
        assert!(url.starts_with("https://github.com/Ebonyhtx/nibi-client/issues/new"));

        let file = ResolvedUpdateFile {
            url: "http://127.0.0.1:8080/app.exe".to_owned(),
            cache_filename: "app.exe".to_owned(),
            sha512: None,
            sha2: Some("b".repeat(64)),
            size: Some(128),
        };
        assert_eq!(file.cache_filename, "app.exe");
    }
}
