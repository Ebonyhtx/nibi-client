//! 插件、扩展资产（Skills/Commands/Subagents/Hooks/Memory/OutputStyle）、
//! 插件 UI 沙箱协议存储、应用控制导航、数据/项目/外部设置同步、工作流、
//! 资源/存储/网络监控、Gen-UI 与 Provider 下发目标 RPC 分发模块。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::app_control::{self, UI_TARGET};
use crate::data_sync::{self, ImportMode as DataSyncImportMode, SyncCategory, SyncItem};
use crate::deletion;
use crate::extensions::{self, ExtensionPaths, ExtensionScope, PluginMutation, PluginRecord};
use crate::external_import::{
    self, ExternalAgent, ImportCategory, ImportMode, ImportScope, ImportSelection,
};
use crate::http::ReqwestTransport;
use crate::paths::ShellPaths;
use crate::plugin_host_rust::{
    self, HostBackendSelection, PluginExecutionKind, SecurityGateContext,
};
use crate::plugin_runtime;
use crate::plugin_ui_bridge::{
    self, MCP_APPS_RESOURCE_URI_MAX_CHARS, MCP_APPS_UI_RESOURCE_SCHEME, OpenInstanceRequest,
    PluginUiBridge, PluginUiInstance, PluginUiScope, PluginUiSurface, PluginUiTitle,
    UiSubscription,
};
use crate::project_sync::{
    self, HttpProjectTransport, MergeConflictDetail, ProjectStatus, ProjectSummary,
    ProjectSyncClient, PullResult, ResolveConflictResult, UploadOutcome, VersionFileSet,
};
use crate::resource_monitor::{self, ResourceSampler, ResourceUsageSnapshot};
use crate::rpc::{RpcContext, RpcError, RpcResult, now_millis};
use crate::rpc_bridge::ShellCommand;
use crate::storage;
use crate::storage_catalog::{
    self, StorageCategoryId, StorageRootId, StorageRootSpec, StorageUsageSnapshot,
};
use crate::workflows;

const USER_AGENTS_MAX_BYTES: usize = 100 * 1024;
const MCP_APPS_HTML_MAX_BYTES: usize = 16 * 1024 * 1024;
const GEN_UI_HTML_MAX_BYTES: usize = 5_000_000;
const GEN_UI_STATE_MAX_BYTES: usize = 16 * 1024;
const GEN_UI_STATE_MAX_ENTRIES: usize = 100;
const APP_CONTROL_HISTORY_LIMIT: usize = 128;
const CREDENTIAL_PREFIX_V2: &str = "enc:v2:";
const CREDENTIAL_KEY_BYTES: usize = 32;
const CREDENTIAL_IV_BYTES: usize = 12;
const CREDENTIAL_TAG_BYTES: usize = 16;

const GEN_UI_STATIC_DOMAINS: &[&str] = &[
    "https://cdnjs.cloudflare.com",
    "https://esm.sh",
    "https://cdn.jsdelivr.net",
    "https://unpkg.com",
    "https://fonts.googleapis.com",
    "https://fonts.gstatic.com",
    "https://fonts.bunny.net",
];

const BASE64URL_NO_PAD: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

// ── 共享状态注册表（沙箱文档、Gen-UI 状态、应用导航、资源/存储采样） ────────

struct SandboxDocumentEntry {
    bridge_id: u64,
    init_id: u64,
    instance: PluginUiInstance,
    mime_type: String,
    csp_header: String,
    body_bytes: Vec<u8>,
    execution_active: bool,
}

#[derive(Default)]
struct PluginSandboxRegistry {
    next_sandbox_seq: u64,
    next_init_id: u64,
    idempotency: HashMap<String, String>,
    documents: HashMap<String, SandboxDocumentEntry>,
    app_tools: HashMap<String, Vec<Value>>,
    registered_bridges: BTreeSet<u64>,
}

static PLUGIN_SANDBOX_REGISTRY: OnceLock<Mutex<PluginSandboxRegistry>> = OnceLock::new();

fn sandbox_registry() -> &'static Mutex<PluginSandboxRegistry> {
    PLUGIN_SANDBOX_REGISTRY.get_or_init(|| Mutex::new(PluginSandboxRegistry::default()))
}

#[derive(Default)]
struct GenUiStateStore {
    entries: HashMap<(String, String), Value>,
}

static GEN_UI_STATE_STORE: OnceLock<Mutex<GenUiStateStore>> = OnceLock::new();

fn gen_ui_store() -> &'static Mutex<GenUiStateStore> {
    GEN_UI_STATE_STORE.get_or_init(|| Mutex::new(GenUiStateStore::default()))
}

#[derive(Default)]
struct AppControlNavStore {
    pending: BTreeMap<String, Value>,
    settled: BTreeMap<String, Value>,
    history: Vec<Value>,
}

static APP_CONTROL_NAV_STORE: OnceLock<Mutex<AppControlNavStore>> = OnceLock::new();

fn app_control_nav_store() -> &'static Mutex<AppControlNavStore> {
    APP_CONTROL_NAV_STORE.get_or_init(|| Mutex::new(AppControlNavStore::default()))
}

#[derive(Default)]
struct ResourceMonitorState {
    sampler: ResourceSampler,
    sampling_active: bool,
    observed_pids: BTreeSet<u32>,
}

static RESOURCE_MONITOR_STATE: OnceLock<Mutex<ResourceMonitorState>> = OnceLock::new();

fn resource_monitor_state() -> &'static Mutex<ResourceMonitorState> {
    RESOURCE_MONITOR_STATE.get_or_init(|| Mutex::new(ResourceMonitorState::default()))
}

#[derive(Default)]
struct BridgeStorageScanState {
    next_job_seq: u64,
    active_job_id: Option<String>,
    active_cancel: Option<Arc<AtomicBool>>,
    latest_snapshot: Option<StorageUsageSnapshot>,
}

static STORAGE_SCAN_STATES: OnceLock<Mutex<BTreeMap<u64, BridgeStorageScanState>>> =
    OnceLock::new();

fn storage_scan_states() -> &'static Mutex<BTreeMap<u64, BridgeStorageScanState>> {
    STORAGE_SCAN_STATES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

static APPLIED_PROVISIONING_SYNC_IDS: OnceLock<Mutex<BTreeMap<(PathBuf, String), String>>> =
    OnceLock::new();

fn applied_provisioning_sync_ids() -> &'static Mutex<BTreeMap<(PathBuf, String), String>> {
    APPLIED_PROVISIONING_SYNC_IDS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// 供 `embedded_assets.rs` 处理 `nibi-plugin-sandbox://` 自定义协议请求查询注册文档。
///
/// 返回 `(mime_type, csp_header, body_bytes)`。兼容以下 URI 形态：
/// - `nibi-plugin-sandbox://<sandboxId>/index.html`
/// - `nibi-plugin-sandbox://localhost/<sandboxId>/index.html`
/// - `http://nibi-plugin-sandbox.localhost/<sandboxId>/index.html`
/// - `/<sandboxId>/index.html` 或 `<sandboxId>`
pub(crate) fn lookup_plugin_sandbox_document(uri: &str) -> Option<(String, String, Vec<u8>)> {
    let sandbox_id = extract_sandbox_id_from_uri(uri)?;
    let guard = sandbox_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let entry = guard.documents.get(&sandbox_id)?;
    Some((
        entry.mime_type.clone(),
        entry.csp_header.clone(),
        entry.body_bytes.clone(),
    ))
}

fn extract_sandbox_id_from_uri(uri: &str) -> Option<String> {
    let without_query = uri.trim().split(['?', '#']).next().unwrap_or("");
    if without_query.is_empty() || without_query.contains('\\') || without_query.contains("..") {
        return None;
    }
    let candidate = if let Some(rest) = without_query.strip_prefix("nibi-plugin-sandbox://") {
        let mut parts = rest.split('/').filter(|s| !s.is_empty());
        let first = parts.next()?;
        if first.eq_ignore_ascii_case("localhost") {
            parts.next()?
        } else {
            first
        }
    } else if let Some(rest) = without_query
        .strip_prefix("http://nibi-plugin-sandbox.localhost/")
        .or_else(|| without_query.strip_prefix("https://nibi-plugin-sandbox.localhost/"))
    {
        rest.split('/').find(|s| !s.is_empty())?
    } else {
        without_query.split('/').find(|s| !s.is_empty())?
    };
    if is_valid_sandbox_id(candidate) {
        Some(candidate.to_owned())
    } else {
        None
    }
}

fn is_valid_sandbox_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn sandbox_shell_url(sandbox_id: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("http://nibi-plugin-sandbox.localhost/{sandbox_id}/index.html")
    } else {
        format!("nibi-plugin-sandbox://{sandbox_id}/index.html")
    }
}

fn ensure_sandbox_shutdown_hook(ctx: &RpcContext<'_>) {
    let bridge_id = ctx.bridge.instance_id();
    let should_register = {
        let mut guard = sandbox_registry()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.registered_bridges.insert(bridge_id)
    };
    if should_register {
        ctx.bridge.register_shutdown_hook(move || {
            let mut guard = sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let removed: BTreeSet<String> = guard
                .documents
                .iter()
                .filter(|(_, entry)| entry.bridge_id == bridge_id)
                .map(|(id, _)| id.clone())
                .collect();
            guard
                .documents
                .retain(|_, entry| entry.bridge_id != bridge_id);
            guard.idempotency.retain(|_, id| !removed.contains(id));
            guard.registered_bridges.remove(&bridge_id);
        });
    }
}

// ── 顶层 5 组 RPC 分发钩子 ──────────────────────────────────────────────────

pub(crate) fn try_dispatch_platform(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "getResourceUsageSnapshot" => Some(handle_get_resource_usage_snapshot(ctx)),
        "setResourceUsageSamplingActive" => Some(handle_set_resource_sampling_active(ctx)),
        "terminateResourceProcess" => Some(handle_terminate_resource_process(ctx)),
        "listLocalRuntimeChildProcesses" | "collectLocalRuntimeChildProcesses" => {
            Some(handle_collect_local_runtime_child_processes(ctx))
        }
        "storageStartScan" => Some(handle_storage_start_scan(ctx)),
        "storageCancelScan" => Some(handle_storage_cancel_scan(ctx)),
        "storageGetSnapshot" => Some(handle_storage_get_snapshot(ctx)),
        "storageClean" => Some(handle_storage_clean(ctx)),
        "storageRevealPath" => Some(handle_storage_reveal_path(ctx)),
        "getNetworkCaptureSnapshot" => Some(handle_get_network_capture_snapshot()),
        "clearNetworkCapture" => Some(handle_clear_network_capture()),
        "pluginSandboxOwnerWebContentsId" | "pluginSandboxGetOwnerWebContentsId" => {
            Some(Ok(json!(ctx.bridge.instance_id())))
        }
        "pluginSandboxDispose" => Some(handle_plugin_sandbox_dispose(ctx)),
        "pluginSandboxConsumeUserGesture" => Some(handle_plugin_sandbox_consume_user_gesture(ctx)),
        "pluginSandboxExecutionActive" | "pluginSandboxSetExecutionActive" => {
            Some(handle_plugin_sandbox_execution_active(ctx))
        }
        "pluginSandboxCopyImage" => Some(handle_plugin_sandbox_copy_image(ctx)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_desktop_command(
    ctx: &RpcContext<'_>,
    command: &str,
) -> Option<RpcResult> {
    match command {
        "openResourceManager" => {
            ctx.bridge
                .send_shell_command(ShellCommand::OpenChildWindow("resource-manager".to_owned()));
            Some(Ok(Value::Null))
        }
        _ => None,
    }
}

pub(crate) fn try_dispatch_service(
    ctx: &RpcContext<'_>,
    service: &str,
    method: &str,
) -> Option<RpcResult> {
    match service {
        "plugins" | "plugin-management" => Some(dispatch_plugins_service(ctx, service, method)),
        "skills" => Some(dispatch_skills_service(ctx, method)),
        "commands" => Some(dispatch_commands_service(ctx, method)),
        "subagents" => Some(dispatch_subagents_service(ctx, method)),
        "hooks" => Some(dispatch_hooks_service(ctx, method)),
        "memory" => Some(dispatch_memory_service(ctx, method)),
        "output-style" => Some(dispatch_output_style_service(ctx, method)),
        "settings-sync" => Some(dispatch_settings_sync_service(ctx, method)),
        "skill-sync" => Some(dispatch_skill_sync_service(ctx, method)),
        "mcp-sync" => Some(dispatch_mcp_sync_service(ctx, method)),
        "plugin-sync" => Some(dispatch_plugin_sync_service(ctx, method)),
        "plugin-ui-bridge" => Some(dispatch_plugin_ui_bridge_service(ctx, method)),
        "plugin-ui-sampling" => Some(dispatch_plugin_ui_sampling_service(ctx, method)),
        "plugin-ui-app-tools" => Some(dispatch_plugin_ui_app_tools_service(ctx, method)),
        "app-control-navigation" => Some(dispatch_app_control_navigation_service(ctx, method)),
        "project-sync" => Some(dispatch_project_sync_service(ctx, method)),
        "gen-ui" => Some(dispatch_gen_ui_service(ctx, method)),
        "window-project-changes" => Some(dispatch_window_project_changes_service(ctx, method)),
        "provider-provisioning-target" => {
            Some(dispatch_provider_provisioning_target_service(ctx, method))
        }
        "storage" => Some(dispatch_storage_service(ctx, method)),
        "network" => Some(dispatch_network_service(ctx, method)),
        "workflows" => Some(dispatch_workflows_method(ctx, method)),
        _ => None,
    }
}

pub(crate) fn try_dispatch_agent_method(ctx: &RpcContext<'_>, method: &str) -> Option<RpcResult> {
    match method {
        "listPlugins"
        | "getOverview"
        | "getPluginsOverview"
        | "getPluginsBootstrap"
        | "getPluginsAudit"
        | "addMarketplace"
        | "addPluginMarketplace"
        | "removeMarketplace"
        | "removePluginMarketplace"
        | "updatePluginMarketplace"
        | "refreshMarketplace"
        | "installPlugin"
        | "uninstallPlugin"
        | "updatePlugin"
        | "setPluginEnabled"
        | "restoreBuiltinPlugin"
        | "setPluginConsent"
        | "revokeCapabilityGrants"
        | "setPluginWorkspaceTrust"
        | "configurePlugin"
        | "resetPluginConfig"
        | "validatePlugin"
        | "describePlugin"
        | "cancelPluginOperation"
        | "getPluginReferenceCatalog"
        | "resolveSuggestedPluginReference" => {
            Some(dispatch_plugins_service(ctx, "plugin-management", method))
        }
        "listPluginUiSurfaces" => Some(handle_list_plugin_ui_surfaces_wrapped(ctx)),
        "listSavedWorkflows"
        | "getSavedWorkflow"
        | "saveWorkflow"
        | "saveSavedWorkflowFromRun"
        | "updateSavedWorkflowMeta"
        | "deleteWorkflow"
        | "deleteSavedWorkflow"
        | "moveSavedWorkflow"
        | "listSavedWorkflowRuns"
        | "findSavedWorkflowForRun" => Some(dispatch_workflows_method(ctx, method)),
        "getSkillReferenceCatalog" => Some(handle_get_skill_reference_catalog(ctx)),
        "listLocalRuntimeChildProcesses" | "collectLocalRuntimeChildProcesses" => {
            Some(handle_collect_local_runtime_child_processes(ctx))
        }
        _ => None,
    }
}

pub(crate) fn try_dispatch_controller_method(
    ctx: &RpcContext<'_>,
    method: &str,
) -> Option<RpcResult> {
    match method {
        "scanImportableClaudeSessions" | "listImportableSessions" => {
            Some(handle_scan_importable_claude_sessions(ctx))
        }
        "importClaudeSessions" => Some(handle_import_claude_sessions(ctx)),
        _ => None,
    }
}

// ── 通用基础辅助函数 ────────────────────────────────────────────────────────

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn random_hex(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    let rng = SystemRandom::new();
    if rng.fill(&mut bytes).is_err() {
        let seed = format!("{}-{}", std::process::id(), now_millis());
        return sha256_hex(seed.as_bytes())
            .chars()
            .take(byte_len * 2)
            .collect();
    }
    let mut out = String::with_capacity(byte_len * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn raw_param_str<'a>(ctx: &'a RpcContext<'_>, key: &str) -> Option<&'a str> {
    ctx.arg(0).and_then(|v| v.get(key)).and_then(Value::as_str)
}

fn resolve_workspace_dir(ctx: &RpcContext<'_>) -> PathBuf {
    if let Some(raw) = ctx
        .param_str("workspacePath")
        .or_else(|| ctx.param_str("rootPath"))
        .or_else(|| ctx.param_str("cwd"))
    {
        return PathBuf::from(raw);
    }
    ctx.bridge.current_workspace()
}

fn resolve_ext_paths(ctx: &RpcContext<'_>) -> Result<ExtensionPaths, RpcError> {
    let ws = resolve_workspace_dir(ctx);
    ExtensionPaths::resolve(&ws)
        .ok_or_else(|| RpcError::internal("extension directory unavailable"))
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("target path has no parent directory".to_owned());
    };
    fs::create_dir_all(parent)
        .map_err(|error| format!("create parent directory failed: {error}"))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let temp = parent.join(format!(".{file_name}.tmp-{}", extensions::unique_stamp()));
    if let Err(error) = fs::write(&temp, bytes) {
        let _ = fs::remove_file(&temp);
        return Err(format!("write temporary file failed: {error}"));
    }
    #[cfg(windows)]
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("commit file failed: {error}"));
    }
    Ok(())
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let mut text =
        serde_json::to_string_pretty(value).map_err(|error| format!("serialize json: {error}"))?;
    text.push('\n');
    write_bytes_atomic(path, text.as_bytes())
}

fn read_json_object_or_empty(path: &Path) -> Result<Map<String, Value>, String> {
    match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Map::new()),
        Ok(text) => serde_json::from_str::<Value>(&text)
            .map_err(|error| format!("invalid json ({}): {error}", path.display()))?
            .as_object()
            .cloned()
            .ok_or_else(|| format!("json root must be an object: {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("read json failed ({}): {error}", path.display())),
    }
}

fn parse_scope(raw: Option<&str>) -> ExtensionScope {
    match raw.map(str::trim) {
        Some("workspace" | "project") => ExtensionScope::Workspace,
        _ => ExtensionScope::User,
    }
}

fn scope_str(scope: ExtensionScope) -> &'static str {
    match scope {
        ExtensionScope::User => "user",
        ExtensionScope::Workspace => "workspace",
    }
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty() && segment != "." && segment != ".." && !segment.contains(['/', '\\', '\0'])
}

fn file_mtime_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn extract_string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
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

fn decode_wire_bytes(value: &Value) -> Result<Vec<u8>, String> {
    if let Some(b64) = value.get("__nibiBytesBase64").and_then(Value::as_str) {
        return BASE64_STANDARD
            .decode(b64)
            .map_err(|error| format!("invalid base64 payload: {error}"));
    }
    if let Some(b64) = value.as_str() {
        return BASE64_STANDARD
            .decode(b64)
            .map_err(|error| format!("invalid base64 payload: {error}"));
    }
    if let Some(arr) = value.as_array() {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let byte = item
                .as_u64()
                .filter(|v| *v <= 255)
                .ok_or_else(|| "byte array contains invalid byte".to_owned())?;
            out.push(byte as u8);
        }
        return Ok(out);
    }
    if let Some(obj) = value.as_object() {
        let mut indexed: Vec<(usize, u8)> = Vec::with_capacity(obj.len());
        for (k, v) in obj {
            let idx = k
                .parse::<usize>()
                .map_err(|_| "typed array object has non-numeric key".to_owned())?;
            let byte = v
                .as_u64()
                .filter(|n| *n <= 255)
                .ok_or_else(|| "typed array object has invalid byte".to_owned())?;
            indexed.push((idx, byte as u8));
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        return Ok(indexed.into_iter().map(|(_, b)| b).collect());
    }
    Err("unsupported binary payload encoding".to_owned())
}

// ── 1. Plugins & Plugin Management Full CRUD ───────────────────────────────

fn plugin_info_json(p: &PluginRecord, plugin_root: &Path) -> Value {
    let root_path = p
        .root_path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let marketplace = if p.marketplace.trim().is_empty() {
        "local"
    } else {
        p.marketplace.as_str()
    };
    let origin = match p.trust.as_str() {
        "builtin" | "official" | "community" | "local" => p.trust.as_str(),
        _ => "local",
    };
    let requested_caps: Vec<Value> = plugin_runtime::requested_capability_grants(&p.capabilities)
        .into_iter()
        .map(|g| json!({ "id": g.id, "scope": g.scope }))
        .collect();
    let grant_file = plugin_runtime::read_plugin_grants(plugin_root);
    let granted_caps: Vec<Value> = grant_file
        .plugins
        .get(&p.id)
        .map(|rec| {
            rec.capability_grants
                .iter()
                .map(|g| json!({ "id": g.id, "scope": g.scope }))
                .collect()
        })
        .unwrap_or_default();

    let mut components = Vec::new();
    if !p.subagents.is_empty() {
        components.push(json!({
            "kind": "agent",
            "items": p.subagents.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>(),
        }));
    }
    if !p.skills.is_empty() {
        components.push(json!({
            "kind": "skill",
            "items": p.skills.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>(),
        }));
    }
    if !p.mcp_servers.is_empty() {
        components.push(json!({
            "kind": "mcp",
            "items": p.mcp_servers.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>(),
        }));
    }

    json!({
        "id": p.id,
        "name": p.name,
        "title": p.title,
        "description": p.description,
        "version": p.version,
        "enabled": p.enabled,
        "source": p.source,
        "marketplace": marketplace,
        "origin": origin,
        "trust": p.trust,
        "skillCount": p.skills.len(),
        "skillRootCount": p.skills.len(),
        "commandRootCount": 0,
        "mcpServerNames": p.mcp_servers,
        "rootPath": root_path,
        "builtin": p.builtin,
        "installed": p.installed,
        "suppressed": p.suppressed,
        "restorable": p.restorable,
        "consentGranted": p.consent_granted,
        "permissions": {
            "requested": p.permissions,
            "required": p.permissions,
        },
        "capabilities": {
            "requested": requested_caps,
            "granted": granted_caps,
        },
        "components": components,
    })
}

fn installed_plugin_summary_json(p: &PluginRecord) -> Value {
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
        "builtin": p.builtin,
        "rootPath": p
            .root_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

fn build_plugins_list_payload(
    snap: Option<&extensions::ExtensionSnapshot>,
    plugin_root: Option<&Path>,
) -> Value {
    let fallback_root = PathBuf::new();
    let root = plugin_root.unwrap_or(&fallback_root);
    let plugins: Vec<Value> = snap
        .map(|s| {
            s.plugins
                .iter()
                .map(|p| plugin_info_json(p, root))
                .collect()
        })
        .unwrap_or_default();
    json!({
        "plugins": plugins,
        "diagnostics": [],
    })
}

fn build_plugins_overview_payload(snap: Option<&extensions::ExtensionSnapshot>) -> Value {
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
                        "refreshable": m.refreshable,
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
                        "installedVersion": mp.installed_version,
                        "installable": mp.installable,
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
                .filter(|p| !p.suppressed)
                .map(installed_plugin_summary_json)
                .collect()
        })
        .unwrap_or_default();
    let restorable_builtins: Vec<Value> = snap
        .map(|s| {
            s.plugins
                .iter()
                .filter(|p| p.restorable || p.suppressed)
                .map(|p| {
                    json!({
                        "id": p.id,
                        "name": p.name,
                        "marketplace": p.marketplace,
                        "description": p.description,
                        "version": p.version,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "marketplaces": marketplaces,
        "availablePlugins": available_plugins,
        "installedPlugins": installed_plugins,
        "restorableBuiltins": restorable_builtins,
        "diagnostics": [],
        "capability": {
            "supported": true,
        },
    })
}

fn find_plugin_record<'a>(
    plugins: &'a [PluginRecord],
    ctx: &RpcContext<'_>,
) -> Option<&'a PluginRecord> {
    if let Some(id) = ctx.param_str("pluginId") {
        if let Some(found) = plugins.iter().find(|p| p.id == id) {
            return Some(found);
        }
        if let Some(found) = plugins.iter().find(|p| p.name == id) {
            return Some(found);
        }
    }
    if let Some(name) = ctx
        .param_str("pluginName")
        .or_else(|| ctx.param_str("name"))
    {
        let market = ctx.param_str("marketplace");
        if let Some(market) = market {
            let full = format!("{name}@{market}");
            if let Some(found) = plugins
                .iter()
                .find(|p| p.id == full || (p.name == name && p.marketplace == market))
            {
                return Some(found);
            }
        }
        if let Some(found) = plugins.iter().find(|p| p.name == name) {
            return Some(found);
        }
    }
    None
}

fn extract_marketplace_source(ctx: &RpcContext<'_>) -> Option<String> {
    let raw = ctx.arg(0)?.get("source")?;
    if let Some(s) = raw.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_owned());
    }
    if let Some(obj) = raw.as_object() {
        for key in ["path", "url", "repo", "label", "value"] {
            if let Some(s) = obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(s.to_owned());
            }
        }
    }
    None
}

fn derive_marketplace_id(source: &str) -> String {
    let tail = source
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("custom-marketplace");
    let slug: String = tail
        .trim_end_matches(".json")
        .trim_end_matches(".git")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "custom-marketplace".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn emit_plugin_progress(ctx: &RpcContext<'_>, op_id: Option<&str>, stage: &str, percent: u32) {
    if let Some(op_id) = op_id {
        ctx.bridge.push_service_event(
            "plugin-management",
            "onDynamicPluginOperationProgress",
            json!({
                "operationId": op_id,
                "stage": stage,
                "progress": percent,
            }),
            Some(op_id),
        );
    }
}

fn dispatch_plugins_service(ctx: &RpcContext<'_>, service: &str, method: &str) -> RpcResult {
    let ws = resolve_workspace_dir(ctx);
    let ext_paths = ExtensionPaths::resolve(&ws);
    let snap = ext_paths
        .as_ref()
        .and_then(|paths| extensions::load_snapshot(paths, &[]).ok());
    let legacy_void = service == "plugins";

    match method {
        "listPlugins" => Ok(build_plugins_list_payload(
            snap.as_ref(),
            ext_paths.as_ref().map(ExtensionPaths::plugin_root),
        )),
        "getOverview" | "getPluginsOverview" => Ok(build_plugins_overview_payload(snap.as_ref())),
        "getPluginsBootstrap" => Ok(json!({
            "list": build_plugins_list_payload(
                snap.as_ref(),
                ext_paths.as_ref().map(ExtensionPaths::plugin_root),
            ),
            "overview": build_plugins_overview_payload(snap.as_ref()),
        })),
        "listUiSurfaces" => handle_list_plugin_ui_surfaces_wrapped(ctx),
        "installPlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let op_id = ctx.param_str("operationId");
            let (plugin_name, marketplace) = if let Some(plugin_id) = ctx.param_str("pluginId") {
                if let Some((name, market)) = plugin_id.split_once('@') {
                    (name.to_owned(), market.to_owned())
                } else {
                    (
                        plugin_id.to_owned(),
                        ctx.param_str("marketplace")
                            .unwrap_or(extensions::OFFICIAL_MARKETPLACE)
                            .to_owned(),
                    )
                }
            } else {
                let name = ctx
                    .param_str("pluginName")
                    .or_else(|| ctx.param_str("name"))
                    .ok_or_else(|| RpcError::invalid_params("missing pluginName"))?
                    .to_owned();
                let market = ctx
                    .param_str("marketplace")
                    .ok_or_else(|| RpcError::invalid_params("missing marketplace"))?
                    .to_owned();
                (name, market)
            };
            let accept_permissions = ctx.param_bool("acceptPermissions").unwrap_or(true);
            let dry_run = ctx.param_bool("dryRun").unwrap_or(false);
            if dry_run {
                return Ok(json!({
                    "installedPlugins": [],
                    "dependencyClosure": [],
                    "diagnostics": [],
                }));
            }
            emit_plugin_progress(ctx, op_id, "installing", 30);
            let outcome = extensions::install_marketplace_plugin(
                &paths,
                &marketplace,
                &plugin_name,
                accept_permissions,
            )
            .map_err(RpcError::internal)?;
            if let PluginMutation::ConsentRequired {
                permissions,
                capabilities,
            } = outcome
            {
                return Err(RpcError::invalid_params(format!(
                    "plugin consent required: permissions={permissions:?}, \
                     capabilities={capabilities:?}"
                )));
            }
            emit_plugin_progress(ctx, op_id, "completed", 100);
            if legacy_void {
                return Ok(Value::Null);
            }
            let updated = extensions::load_snapshot(&paths, &[]).ok();
            let plugin_id = format!("{plugin_name}@{marketplace}");
            let installed: Vec<Value> = updated
                .as_ref()
                .and_then(|s| s.plugins.iter().find(|p| p.id == plugin_id))
                .map(|p| vec![installed_plugin_summary_json(p)])
                .unwrap_or_else(|| {
                    vec![json!({
                        "id": plugin_id,
                        "name": plugin_name,
                        "marketplace": marketplace,
                        "enabled": true,
                        "scope": "user",
                    })]
                });
            Ok(json!({
                "installedPlugins": installed,
                "dependencyClosure": [],
                "diagnostics": [],
            }))
        }
        "uninstallPlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let current = snap
                .as_ref()
                .ok_or_else(|| RpcError::internal("failed to load plugin snapshot"))?;
            let plugin = find_plugin_record(&current.plugins, ctx)
                .ok_or_else(|| RpcError::invalid_params("plugin not found"))?;
            let remove_cache = ctx.param_bool("removeCache").unwrap_or(false);
            let removed_summary = installed_plugin_summary_json(plugin);
            extensions::uninstall_plugin(&paths, plugin, remove_cache)
                .map_err(RpcError::internal)?;
            if legacy_void {
                return Ok(Value::Null);
            }
            Ok(json!({
                "removedPlugin": removed_summary,
                "diagnostics": [],
            }))
        }
        "setPluginEnabled" => {
            let paths = resolve_ext_paths(ctx)?;
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            let accept_permissions = ctx.param_bool("acceptPermissions").unwrap_or(true);
            let current = snap
                .as_ref()
                .ok_or_else(|| RpcError::internal("failed to load plugin snapshot"))?;
            let plugin = find_plugin_record(&current.plugins, ctx)
                .ok_or_else(|| RpcError::invalid_params("plugin not found"))?;
            let plugin_id = plugin.id.clone();
            let outcome =
                extensions::set_plugin_enabled(&paths, plugin, enabled, accept_permissions)
                    .map_err(RpcError::internal)?;
            if let PluginMutation::ConsentRequired {
                permissions,
                capabilities,
            } = outcome
            {
                return Err(RpcError::invalid_params(format!(
                    "plugin consent required: permissions={permissions:?}, \
                     capabilities={capabilities:?}"
                )));
            }
            if legacy_void {
                return Ok(Value::Null);
            }
            let updated_snap = extensions::load_snapshot(&paths, &[]).ok();
            let info = updated_snap
                .as_ref()
                .and_then(|s| s.plugins.iter().find(|p| p.id == plugin_id))
                .map(|p| plugin_info_json(p, paths.plugin_root()))
                .unwrap_or_else(|| plugin_info_json(plugin, paths.plugin_root()));
            Ok(json!({
                "plugin": info,
                "enabled": enabled,
            }))
        }
        "restoreBuiltinPlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let plugin_id = ctx
                .param_str("pluginId")
                .ok_or_else(|| RpcError::invalid_params("missing pluginId"))?;
            let existing = snap
                .as_ref()
                .and_then(|s| s.plugins.iter().find(|p| p.id == plugin_id))
                .cloned();
            let record = existing.unwrap_or_else(|| {
                let (name, market) = plugin_id
                    .split_once('@')
                    .unwrap_or((plugin_id, extensions::OFFICIAL_MARKETPLACE));
                PluginRecord {
                    id: plugin_id.to_owned(),
                    name: name.to_owned(),
                    title: name.to_owned(),
                    description: String::new(),
                    version: "0.0.0".to_owned(),
                    marketplace: market.to_owned(),
                    category: "official".to_owned(),
                    source: "official".to_owned(),
                    trust: "builtin".to_owned(),
                    enabled: false,
                    installed: false,
                    builtin: true,
                    suppressed: true,
                    restorable: true,
                    conflicting: false,
                    root_path: None,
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
                    mcp_servers: Vec::new(),
                    subagents: Vec::new(),
                }
            });
            extensions::restore_builtin_plugin(&paths, &record).map_err(RpcError::internal)?;
            Ok(json!({
                "pluginId": plugin_id,
                "diagnostics": [],
            }))
        }
        "setPluginConsent" => {
            let paths = resolve_ext_paths(ctx)?;
            let plugin_id = ctx
                .param_str("pluginId")
                .ok_or_else(|| RpcError::invalid_params("missing pluginId"))?;
            let granted = ctx
                .param_bool("granted")
                .ok_or_else(|| RpcError::invalid_params("missing granted boolean"))?;
            let current = snap
                .as_ref()
                .ok_or_else(|| RpcError::internal("failed to load plugin snapshot"))?;
            let plugin = current
                .plugins
                .iter()
                .find(|p| p.id == plugin_id)
                .ok_or_else(|| RpcError::invalid_params("plugin not found"))?;
            let requested_grants =
                plugin_runtime::requested_capability_grants(&plugin.capabilities);
            let sensitive_grants =
                plugin_runtime::sensitive_capability_grants(&plugin.capabilities);
            let mut consents = extensions::read_plugin_consents(paths.plugin_root());
            let version = if plugin.version.trim().is_empty() {
                "0.0.0".to_owned()
            } else {
                plugin.version.clone()
            };
            if granted {
                let mut entry = json!({
                    "grantedAt": extensions::now_iso(),
                    "permissions": plugin.permissions,
                    "version": version,
                });
                if let Some(hash) = &plugin.package_hash {
                    entry["packageHash"] = json!(hash);
                }
                consents.insert(plugin.id.clone(), entry);
                extensions::write_plugin_consents(paths.plugin_root(), &consents)
                    .map_err(RpcError::internal)?;
                if !sensitive_grants.is_empty() {
                    plugin_runtime::write_plugin_grants(
                        paths.plugin_root(),
                        &plugin.id,
                        &version,
                        &sensitive_grants,
                    )
                    .map_err(RpcError::internal)?;
                }
                extensions::append_plugin_audit(
                    paths.plugin_root(),
                    json!({
                        "at": extensions::now_iso(),
                        "pluginId": plugin.id,
                        "type": "consent_granted",
                        "permissions": plugin.permissions,
                        "version": version,
                    }),
                );
            } else {
                consents.remove(&plugin.id);
                extensions::write_plugin_consents(paths.plugin_root(), &consents)
                    .map_err(RpcError::internal)?;
                let _ = extensions::revoke_plugin_capability_grants(&paths, &plugin.id);
                extensions::append_plugin_audit(
                    paths.plugin_root(),
                    json!({
                        "at": extensions::now_iso(),
                        "pluginId": plugin.id,
                        "type": "consent_revoked",
                        "permissions": plugin.permissions,
                        "version": version,
                    }),
                );
            }
            let requested_json: Vec<Value> = requested_grants
                .iter()
                .map(|g| json!({ "id": g.id, "scope": g.scope }))
                .collect();
            let granted_json: Vec<Value> = if granted {
                requested_json.clone()
            } else {
                Vec::new()
            };
            Ok(json!({
                "pluginId": plugin.id,
                "granted": granted,
                "permissions": plugin.permissions,
                "capabilities": {
                    "requested": requested_json,
                    "granted": granted_json,
                },
                "version": version,
            }))
        }
        "revokeCapabilityGrants" => {
            let paths = resolve_ext_paths(ctx)?;
            let plugin_id = ctx
                .param_str("pluginId")
                .ok_or_else(|| RpcError::invalid_params("missing pluginId"))?;
            let revoked = extensions::revoke_plugin_capability_grants(&paths, plugin_id)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "pluginId": plugin_id,
                "revoked": revoked,
            }))
        }
        "setPluginWorkspaceTrust" => {
            let paths = resolve_ext_paths(ctx)?;
            let plugin_root = ctx
                .param_str("pluginRoot")
                .ok_or_else(|| RpcError::invalid_params("missing pluginRoot"))?;
            let digest = ctx.param_str("declarationDigest").unwrap_or_default();
            let trusted = ctx
                .param_bool("trusted")
                .ok_or_else(|| RpcError::invalid_params("missing trusted boolean"))?;
            let digest_valid = digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if trusted && !digest_valid {
                return Ok(json!({
                    "accepted": false,
                    "reasonCode": "workspace_plugin_declaration_changed",
                }));
            }
            let store_path = paths
                .storage_root()
                .join("security")
                .join("workspace-plugin-trust-v1.json");
            let mut store = read_json_object_or_empty(&store_path).map_err(RpcError::internal)?;
            let entries = store
                .entry("entries".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entries.is_object() {
                *entries = Value::Object(Map::new());
            }
            if let Some(map) = entries.as_object_mut() {
                if trusted {
                    map.insert(
                        plugin_root.to_owned(),
                        json!({
                            "declarationDigest": digest,
                            "trustedAt": extensions::now_iso(),
                            "workspacePath": ws.to_string_lossy(),
                        }),
                    );
                } else {
                    map.remove(plugin_root);
                }
            }
            write_json_atomic(&store_path, &Value::Object(store)).map_err(RpcError::internal)?;
            Ok(json!({ "accepted": true }))
        }
        "addMarketplace" | "addPluginMarketplace" => {
            let paths = resolve_ext_paths(ctx)?;
            let source = extract_marketplace_source(ctx)
                .ok_or_else(|| RpcError::invalid_params("missing marketplace source"))?;
            let id = ctx
                .param_str("id")
                .or_else(|| ctx.param_str("marketplace"))
                .map(str::to_owned)
                .unwrap_or_else(|| derive_marketplace_id(&source));
            extensions::add_marketplace(&paths, &id, &source).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "id": id,
                "marketplace": id,
                "diagnostics": [],
            }))
        }
        "removeMarketplace" | "removePluginMarketplace" => {
            let paths = resolve_ext_paths(ctx)?;
            let id = ctx
                .param_str("marketplace")
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing marketplace id"))?;
            extensions::remove_marketplace(&paths, id).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "id": id,
                "marketplace": id,
                "diagnostics": [],
            }))
        }
        "updatePluginMarketplace" | "refreshMarketplace" => {
            let paths = resolve_ext_paths(ctx)?;
            let id = ctx
                .param_str("marketplace")
                .or_else(|| ctx.param_str("id"))
                .unwrap_or(extensions::OFFICIAL_MARKETPLACE);
            extensions::refresh_marketplace(&paths, id).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "id": id,
                "marketplace": id,
                "diagnostics": [],
            }))
        }
        "updatePlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let market = ctx
                .param_str("marketplace")
                .or_else(|| {
                    ctx.param_str("pluginId")
                        .and_then(|id| id.split_once('@').map(|(_, m)| m))
                })
                .unwrap_or(extensions::OFFICIAL_MARKETPLACE);
            let _ = extensions::refresh_marketplace(&paths, market);
            let mut installed = Vec::new();
            if let Some(plugin_id) = ctx.param_str("pluginId")
                && let Some((name, m)) = plugin_id.split_once('@')
            {
                let _ = extensions::install_marketplace_plugin(&paths, m, name, true);
                if let Ok(updated) = extensions::load_snapshot(&paths, &[])
                    && let Some(p) = updated.plugins.iter().find(|p| p.id == plugin_id)
                {
                    installed.push(installed_plugin_summary_json(p));
                }
            }
            Ok(json!({
                "installedPlugins": installed,
                "dependencyClosure": [],
                "diagnostics": [],
            }))
        }
        "configurePlugin" | "resetPluginConfig" => {
            let paths = resolve_ext_paths(ctx)?;
            let plugin_id = ctx
                .param_str("pluginId")
                .ok_or_else(|| RpcError::invalid_params("missing pluginId"))?;
            let scope = parse_scope(ctx.param_str("scope"));
            let config_path = match scope {
                ExtensionScope::User => paths.user_config_path(),
                ExtensionScope::Workspace => paths.workspace_config_path(),
            };
            let mut config = read_json_object_or_empty(&config_path).map_err(RpcError::internal)?;
            let plugins_obj = config
                .entry("plugins".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !plugins_obj.is_object() {
                *plugins_obj = Value::Object(Map::new());
            }
            if let Some(p_map) = plugins_obj.as_object_mut() {
                let options_root = p_map
                    .entry("options".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !options_root.is_object() {
                    *options_root = Value::Object(Map::new());
                }
                if let Some(opts_map) = options_root.as_object_mut() {
                    if method == "resetPluginConfig" {
                        opts_map.remove(plugin_id);
                    } else {
                        let entry = opts_map
                            .entry(plugin_id.to_owned())
                            .or_insert_with(|| Value::Object(Map::new()));
                        if !entry.is_object() {
                            *entry = Value::Object(Map::new());
                        }
                        if let Some(target) = entry.as_object_mut() {
                            if let Some(new_opts) = ctx
                                .arg(0)
                                .and_then(|v| v.get("options"))
                                .and_then(Value::as_object)
                            {
                                for (k, v) in new_opts {
                                    target.insert(k.clone(), v.clone());
                                }
                            }
                            for key in extract_string_list(
                                ctx.arg(0).and_then(|v| v.get("clearOptionKeys")),
                            ) {
                                target.remove(&key);
                            }
                        }
                    }
                }
            }
            write_json_atomic(&config_path, &Value::Object(config)).map_err(RpcError::internal)?;
            Ok(json!({
                "pluginId": plugin_id,
                "diagnostics": [],
            }))
        }
        "validatePlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let mut diagnostics = Vec::new();
            let mut runnable = Vec::new();
            let mut unsupported = Vec::new();
            if let Some(current) = snap.as_ref()
                && let Some(plugin) = find_plugin_record(&current.plugins, ctx)
            {
                let gate_ctx = SecurityGateContext::production(paths.plugin_root());
                match plugin_host_rust::verify_plugin_security_gate(plugin, &gate_ctx) {
                    Ok(_) => runnable.push(plugin.id.clone()),
                    Err(failure) => {
                        unsupported.push(plugin.id.clone());
                        diagnostics.push(json!({
                            "code": failure.code,
                            "severity": "error",
                            "message": failure.message,
                        }));
                    }
                }
            }
            Ok(json!({
                "ok": diagnostics.is_empty(),
                "diagnostics": diagnostics,
                "compatibility": {
                    "runnable": runnable,
                    "diagnosticOnly": [],
                    "unsupported": unsupported,
                },
            }))
        }
        "describePlugin" => {
            let paths = resolve_ext_paths(ctx)?;
            let current = snap
                .as_ref()
                .ok_or_else(|| RpcError::internal("failed to load plugin snapshot"))?;
            let plugin = find_plugin_record(&current.plugins, ctx)
                .ok_or_else(|| RpcError::invalid_params("plugin not found"))?;
            let info = plugin_info_json(plugin, paths.plugin_root());
            Ok(json!({
                "plugin": info,
                "components": info.get("components").cloned().unwrap_or_else(|| json!([])),
                "declaration": {
                    "permissions": {
                        "requested": plugin.permissions,
                        "required": plugin.permissions,
                    },
                },
                "diagnostics": [],
            }))
        }
        "cancelPluginOperation" => Ok(json!({ "cancelled": false })),
        "getPluginsAudit" => {
            let filter_id = ctx.param_str("pluginId");
            let limit = ctx.param_u64("limit").unwrap_or(50).clamp(1, 500) as usize;
            let items: Vec<Value> = ext_paths
                .as_ref()
                .map(|paths| {
                    extensions::read_plugin_audit(paths.plugin_root(), limit * 2)
                        .into_iter()
                        .filter(|r| filter_id.is_none_or(|id| r.plugin_id == id))
                        .take(limit)
                        .map(|r| {
                            json!({
                                "at": r.at,
                                "pluginId": r.plugin_id,
                                "type": r.event_type,
                                "permissions": r.permissions,
                                "version": r.version,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "events": items, "entries": items }))
        }
        "getPluginReferenceCatalog" => {
            let session_id = ctx.param_str("sessionId");
            if let Ok(Some(k)) = ctx.bridge.ensure_kernel()
                && let Ok(res) = k.plugin_reference_catalog(&ws, session_id)
            {
                return Ok(res);
            }
            let plugins: Vec<Value> = snap
                .as_ref()
                .map(|s| {
                    s.plugins
                        .iter()
                        .filter(|p| p.enabled && !p.suppressed)
                        .map(|p| {
                            json!({
                                "id": p.id,
                                "name": p.name,
                                "description": p.description,
                                "marketplace": p.marketplace,
                                "version": p.version,
                                "category": p.category,
                                "skills": p.skills,
                                "mcpServers": p.mcp_servers,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "plugins": plugins }))
        }
        "resolveSuggestedPluginReference" => {
            if let Ok(Some(k)) = ctx.bridge.ensure_kernel()
                && let Some(params) = ctx.arg(0)
                && let Ok(res) = k.resolve_suggested_plugin_reference(&ws, params.clone())
            {
                return Ok(res);
            }
            let requested = ctx
                .param_str("pluginId")
                .or_else(|| ctx.param_str("name"))
                .unwrap_or_default();
            let found = snap
                .as_ref()
                .and_then(|s| {
                    s.plugins
                        .iter()
                        .find(|p| p.id == requested || p.name == requested)
                })
                .map(installed_plugin_summary_json);
            Ok(json!({
                "resolved": found.is_some(),
                "plugin": found,
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported plugins method: {method}"
        ))),
    }
}

// ── 2. Skills / Commands / Subagents / Hooks / Memory / OutputStyle CRUD ───

fn skill_summary_json(sk: &extensions::SkillRecord) -> Value {
    let path_str = sk.path.to_string_lossy().into_owned();
    json!({
        "id": sk.id,
        "name": sk.name,
        "description": sk.description,
        "body": sk.content,
        "scope": scope_str(sk.scope),
        "enabled": sk.enabled,
        "path": path_str,
        "sourcePath": path_str,
    })
}

fn dispatch_skills_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let paths = resolve_ext_paths(ctx)?;
    let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;

    match method {
        "list" => {
            let mut items: Vec<Value> = snap.skills.iter().map(skill_summary_json).collect();
            for plugin in &snap.plugins {
                if !plugin.enabled {
                    continue;
                }
                for skill_name in &plugin.skills {
                    let skill_path = plugin
                        .root_path
                        .as_ref()
                        .map(|root| root.join("skills").join(skill_name).join("SKILL.md"))
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    items.push(json!({
                        "id": format!("plugin:{}:{skill_name}", plugin.id),
                        "name": skill_name,
                        "description": plugin.description,
                        "body": "",
                        "scope": "plugin",
                        "enabled": plugin.enabled,
                        "path": skill_path,
                        "pluginId": plugin.id,
                        "pluginName": plugin.name,
                    }));
                }
            }
            Ok(json!({
                "skills": items,
                "capability": { "userScopeAvailable": true },
                "diagnostics": [],
            }))
        }
        "createSkill" | "updateSkill" => {
            let cfg = ctx
                .arg(0)
                .and_then(|v| v.get("config"))
                .or_else(|| ctx.arg(0));
            let name = cfg
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing skill name"))?;
            let description = cfg
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let body = cfg
                .and_then(|v| v.get("body").or_else(|| v.get("content")))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope = parse_scope(
                ctx.param_str("scope")
                    .or_else(|| cfg.and_then(|v| v.get("scope")).and_then(Value::as_str)),
            );
            let existing_path = if method == "updateSkill" {
                ctx.param_str("oldFilePath")
                    .or_else(|| ctx.param_str("path"))
                    .map(PathBuf::from)
                    .or_else(|| {
                        let id = ctx.param_str("skillId")?;
                        snap.skills
                            .iter()
                            .find(|s| s.id == id || s.name == id)
                            .map(|s| s.path.clone())
                    })
            } else {
                None
            };
            extensions::upsert_skill(
                &paths,
                scope,
                existing_path.as_deref(),
                name,
                description,
                body,
            )
            .map_err(RpcError::internal)?;
            let updated = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let skill = updated
                .skills
                .iter()
                .find(|s| s.name == name && s.scope == scope)
                .or_else(|| updated.skills.iter().find(|s| s.name == name))
                .map(skill_summary_json)
                .unwrap_or_else(|| json!({ "name": name, "scope": scope_str(scope) }));
            Ok(json!({ "ok": true, "skill": skill }))
        }
        "deleteSkill" => {
            let target = resolve_skill_path(ctx, &snap.skills)?;
            extensions::delete_skill(&paths, &target).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setEnabled" | "setSkillEnabled" => {
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            let target = resolve_skill_path(ctx, &snap.skills)?;
            extensions::set_skill_enabled(&paths, &target, enabled).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "copyToCommon" => {
            let source_path = resolve_skill_path(ctx, &snap.skills)?;
            let source_dir = source_path
                .parent()
                .ok_or_else(|| RpcError::invalid_params("invalid skill path"))?;
            let folder_name = source_dir
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| is_safe_segment(n))
                .ok_or_else(|| RpcError::invalid_params("invalid skill directory name"))?;
            let common_root = paths
                .user_skills_roots()
                .into_iter()
                .next()
                .unwrap_or_else(|| paths.home().join(".nibi").join("skills"));
            let target_dir = common_root.join(folder_name);
            copy_dir_recursive(source_dir, &target_dir).map_err(RpcError::internal)?;
            let new_path = target_dir.join("SKILL.md");
            Ok(json!({ "newPath": new_path.to_string_lossy() }))
        }
        "removeFromCommon" => {
            let source_path = resolve_skill_path(ctx, &snap.skills)?;
            extensions::delete_skill(&paths, &source_path).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "buildPromptContext" => {
            let prompt = raw_param_str(ctx, "prompt").unwrap_or_default();
            Ok(json!({
                "prompt": prompt,
                "activatedSkillNames": [],
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported skills method: {method}"
        ))),
    }
}

fn resolve_skill_path(
    ctx: &RpcContext<'_>,
    skills: &[extensions::SkillRecord],
) -> Result<PathBuf, RpcError> {
    if let Some(raw) = ctx
        .param_str("sourcePath")
        .or_else(|| ctx.param_str("filePath"))
        .or_else(|| ctx.param_str("path"))
    {
        return Ok(PathBuf::from(raw));
    }
    let skill_id = ctx
        .param_str("skillId")
        .ok_or_else(|| RpcError::invalid_params("missing skillId or path"))?;
    if skill_id.starts_with("plugin:") {
        return Err(RpcError::invalid_params(
            "plugin-scoped skills cannot be mutated directly",
        ));
    }
    skills
        .iter()
        .find(|s| s.id == skill_id || s.name == skill_id)
        .map(|s| s.path.clone())
        .ok_or_else(|| RpcError::invalid_params(format!("skill not found: {skill_id}")))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|error| format!("create dir failed: {error}"))?;
    for entry in fs::read_dir(src).map_err(|error| format!("read dir failed: {error}"))? {
        let entry = entry.map_err(|error| format!("read dir entry failed: {error}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from).map_err(|error| format!("stat failed: {error}"))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if meta.is_file() {
            fs::copy(&from, &to).map_err(|error| format!("copy file failed: {error}"))?;
        }
    }
    Ok(())
}

fn command_summary_json(cmd: &extensions::CommandRecord, ws: &Path) -> Value {
    let file_path = cmd.path.to_string_lossy().into_owned();
    let (level, scope) = match cmd.scope {
        ExtensionScope::User => ("user", "global"),
        ExtensionScope::Workspace => ("project", "project"),
    };
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(cmd.id));
    obj.insert("name".to_owned(), json!(cmd.name));
    obj.insert("description".to_owned(), json!(cmd.description));
    if !cmd.argument_hint.is_empty() {
        obj.insert("argumentHint".to_owned(), json!(cmd.argument_hint));
    }
    obj.insert("prompt".to_owned(), json!(cmd.content));
    obj.insert("content".to_owned(), json!(cmd.content));
    obj.insert("enabled".to_owned(), json!(cmd.enabled));
    obj.insert("path".to_owned(), json!(file_path));
    obj.insert("filePath".to_owned(), json!(file_path));
    obj.insert("source".to_owned(), json!("user"));
    obj.insert("agentSource".to_owned(), json!("nibiAgent"));
    obj.insert(
        "location".to_owned(),
        json!({ "source": "nibi", "level": level }),
    );
    obj.insert("scope".to_owned(), json!(scope));
    if cmd.scope == ExtensionScope::Workspace {
        obj.insert("projectPath".to_owned(), json!(ws.to_string_lossy()));
    }
    Value::Object(obj)
}

fn dispatch_commands_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Commands, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    let ws = resolve_workspace_dir(ctx);
    let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;

    match method {
        "list" => {
            let items: Vec<Value> = snap
                .commands
                .iter()
                .map(|cmd| command_summary_json(cmd, &ws))
                .collect();
            Ok(json!({
                "commands": items,
                "userCommands": items,
                "pluginCommands": [],
                "capability": { "userScopeAvailable": true },
            }))
        }
        "writeCommandFile" | "createCommandFile" | "updateCommandFile" => {
            let cfg = ctx
                .arg(0)
                .and_then(|v| v.get("config"))
                .or_else(|| ctx.arg(0));
            let name = cfg
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing command name"))?;
            let prompt = cfg
                .and_then(|v| v.get("prompt").or_else(|| v.get("content")))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing command prompt"))?;
            let description = cfg
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let argument_hint = cfg
                .and_then(|v| v.get("argumentHint"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope = parse_scope(
                ctx.param_str("storageLevel")
                    .or_else(|| ctx.param_str("scope")),
            );
            let old_path = if method == "updateCommandFile" {
                ctx.param_str("oldFilePath")
                    .or_else(|| cfg.and_then(|v| v.get("filePath")).and_then(Value::as_str))
                    .map(PathBuf::from)
                    .or_else(|| {
                        let id = ctx.param_str("commandId")?;
                        snap.commands
                            .iter()
                            .find(|c| c.id == id || c.name == id)
                            .map(|c| c.path.clone())
                    })
            } else {
                None
            };
            extensions::upsert_command(
                &paths,
                scope,
                old_path.as_deref(),
                name,
                description,
                argument_hint,
                prompt,
            )
            .map_err(RpcError::internal)?;
            let updated = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let normalized = format!("/{}", name.trim().trim_start_matches('/'));
            let cmd = updated
                .commands
                .iter()
                .find(|c| c.name == normalized && c.scope == scope)
                .or_else(|| updated.commands.iter().find(|c| c.name == normalized))
                .map(|c| command_summary_json(c, &ws))
                .unwrap_or_else(|| json!({ "name": normalized, "prompt": prompt }));
            Ok(json!({ "command": cmd }))
        }
        "deleteCommandFile" => {
            let file_path = ctx
                .param_str("filePath")
                .map(PathBuf::from)
                .or_else(|| {
                    let id = ctx.param_str("commandId")?;
                    snap.commands
                        .iter()
                        .find(|c| c.id == id || c.name == id)
                        .map(|c| c.path.clone())
                })
                .ok_or_else(|| RpcError::invalid_params("missing command filePath"))?;
            extensions::delete_command(&paths, &file_path).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setCommandEnabled" => {
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            let file_path = ctx
                .param_str("filePath")
                .map(PathBuf::from)
                .or_else(|| {
                    let id = ctx.param_str("commandId")?;
                    snap.commands
                        .iter()
                        .find(|c| c.id == id || c.name == id)
                        .map(|c| c.path.clone())
                })
                .ok_or_else(|| RpcError::invalid_params("missing command filePath"))?;
            extensions::set_command_enabled(&paths, &file_path, enabled)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getPrimaryUserCommandsDirectory" => {
            let dir = paths
                .user_commands_roots()
                .into_iter()
                .next()
                .unwrap_or_else(|| paths.home().join(".nibi").join("commands"));
            let _ = fs::create_dir_all(&dir);
            Ok(json!({ "path": dir.to_string_lossy() }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported commands method: {method}"
        ))),
    }
}

fn subagent_summary_json(ag: &extensions::SubagentRecord, ws: &Path) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(ag.id));
    obj.insert("name".to_owned(), json!(ag.name));
    obj.insert("description".to_owned(), json!(ag.description));
    obj.insert("systemPrompt".to_owned(), json!(ag.system_prompt));
    obj.insert("path".to_owned(), json!(ag.path.to_string_lossy()));
    obj.insert("scope".to_owned(), json!(scope_str(ag.scope)));
    obj.insert("source".to_owned(), json!(ag.source));
    obj.insert("enabled".to_owned(), json!(ag.enabled));
    if ag.scope == ExtensionScope::Workspace {
        obj.insert("projectPath".to_owned(), json!(ws.to_string_lossy()));
    }
    Value::Object(obj)
}

fn parse_selection_fallback_mode(raw: Option<&Value>) -> &'static str {
    match raw.and_then(Value::as_str) {
        Some("fail") => "fail",
        Some("inherit") => "inherit",
        Some("capability") => "capability",
        _ => "capability",
    }
}

fn dispatch_subagents_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Subagents, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    let ws = resolve_workspace_dir(ctx);
    let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;

    match method {
        "list" => {
            let mode = ctx.param_str("mode").unwrap_or("allRuntimeScopes");
            let state = extensions::subagent_state(&paths).unwrap_or_default();
            let builtin_overrides = state
                .get("builtInModelSelectionOverrides")
                .and_then(Value::as_object);
            let plugin_overrides = state
                .get("pluginAgentModelSelectionOverrides")
                .and_then(Value::as_object);
            let disabled_ids: BTreeSet<String> = extract_string_list(state.get("disabledAgentIds"))
                .into_iter()
                .collect();

            let user_agents: Vec<Value> = snap
                .subagents
                .iter()
                .filter(|ag| mode != "settingsUserOnly" || ag.scope == ExtensionScope::User)
                .map(|ag| subagent_summary_json(ag, &ws))
                .collect();

            let mut plugin_agents = Vec::new();
            if mode != "settingsUserOnly" {
                for plugin in &snap.plugins {
                    if !plugin.enabled {
                        continue;
                    }
                    for name in &plugin.subagents {
                        let id = format!("plugin:{}:{}", plugin.id, name.to_lowercase());
                        let mut item = json!({
                            "id": id,
                            "name": name,
                            "description": plugin.description,
                            "systemPrompt": "",
                            "path": plugin
                                .root_path
                                .as_ref()
                                .map(|r| {
                                    r.join("agents")
                                        .join(format!("{name}.md"))
                                        .to_string_lossy()
                                        .into_owned()
                                })
                                .unwrap_or_default(),
                            "scope": "user",
                            "source": "plugin",
                            "enabled": !disabled_ids.contains(&id),
                            "readOnly": true,
                            "pluginId": plugin.id,
                            "pluginName": plugin.name,
                        });
                        if let Some(ov) = plugin_overrides.and_then(|m| m.get(&id))
                            && !ov.is_null()
                            && let Some(obj) = item.as_object_mut()
                        {
                            obj.insert("modelSelectionOverride".to_owned(), ov.clone());
                            obj.insert("modelSelection".to_owned(), ov.clone());
                        }
                        plugin_agents.push(item);
                    }
                }
            }

            let mut all_agents = Vec::new();
            if mode != "settingsUserOnly" {
                for (name, desc) in [
                    (
                        "general-purpose",
                        "General-purpose subagent for complex multi-step tasks",
                    ),
                    (
                        "Explore",
                        "Fast codebase exploration and read-only research subagent",
                    ),
                ] {
                    let id = format!("built-in:built-in:{}", name.to_lowercase());
                    let mut item = json!({
                        "id": id,
                        "name": name,
                        "description": desc,
                        "systemPrompt": "",
                        "path": "",
                        "scope": "built-in",
                        "source": "built-in",
                        "enabled": true,
                        "readOnly": true,
                    });
                    if let Some(ov) = builtin_overrides.and_then(|m| m.get(name))
                        && !ov.is_null()
                        && let Some(obj) = item.as_object_mut()
                    {
                        obj.insert("modelSelectionOverride".to_owned(), ov.clone());
                        obj.insert("modelSelection".to_owned(), ov.clone());
                    }
                    all_agents.push(item);
                }
            }
            all_agents.extend(user_agents.iter().cloned());
            all_agents.extend(plugin_agents.iter().cloned());

            Ok(json!({
                "agents": all_agents,
                "userAgents": user_agents,
                "pluginAgents": plugin_agents,
                "capability": { "userScopeAvailable": true },
                "diagnostics": [],
            }))
        }
        "setEnabled" => {
            let agent_id = ctx
                .param_str("agentId")
                .ok_or_else(|| RpcError::invalid_params("missing agentId"))?;
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            if let Some(ag) = snap
                .subagents
                .iter()
                .find(|a| a.id == agent_id || a.name == agent_id)
            {
                extensions::set_subagent_enabled(&paths, ag.scope, &ag.name, enabled)
                    .map_err(RpcError::internal)?;
                return Ok(Value::Null);
            }
            let mut state = extensions::subagent_state(&paths).map_err(RpcError::internal)?;
            let mut disabled: BTreeSet<String> = extract_string_list(state.get("disabledAgentIds"))
                .into_iter()
                .collect();
            if enabled {
                disabled.remove(agent_id);
            } else {
                disabled.insert(agent_id.to_owned());
            }
            state.insert(
                "disabledAgentIds".to_owned(),
                Value::Array(disabled.into_iter().map(Value::String).collect()),
            );
            extensions::write_subagent_state(&paths, &state).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setBuiltInModelOverride" => {
            let agent_name = ctx
                .param_str("agentName")
                .ok_or_else(|| RpcError::invalid_params("missing agentName"))?;
            if !matches!(agent_name, "general-purpose" | "Explore") {
                return Err(RpcError::invalid_params(format!(
                    "unsupported built-in subagent: {agent_name}"
                )));
            }
            let mut state = extensions::subagent_state(&paths).map_err(RpcError::internal)?;
            let overrides = state
                .entry("builtInModelSelectionOverrides".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !overrides.is_object() {
                *overrides = Value::Object(Map::new());
            }
            if let Some(map) = overrides.as_object_mut() {
                match ctx.arg(0).and_then(|v| v.get("modelSelection")) {
                    Some(selection) if !selection.is_null() => {
                        map.insert(agent_name.to_owned(), selection.clone());
                    }
                    _ => {
                        map.remove(agent_name);
                    }
                }
            }
            extensions::write_subagent_state(&paths, &state).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setPluginAgentModelOverride" => {
            let agent_id = ctx
                .param_str("agentId")
                .ok_or_else(|| RpcError::invalid_params("missing agentId"))?;
            let mut state = extensions::subagent_state(&paths).map_err(RpcError::internal)?;
            let overrides = state
                .entry("pluginAgentModelSelectionOverrides".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !overrides.is_object() {
                *overrides = Value::Object(Map::new());
            }
            if let Some(map) = overrides.as_object_mut() {
                match ctx.arg(0).and_then(|v| v.get("modelSelection")) {
                    Some(selection) if !selection.is_null() => {
                        map.insert(agent_id.to_owned(), selection.clone());
                    }
                    _ => {
                        map.remove(agent_id);
                    }
                }
            }
            extensions::write_subagent_state(&paths, &state).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getSelectionFallback" => {
            let state = extensions::subagent_state(&paths).unwrap_or_default();
            let mode = parse_selection_fallback_mode(state.get("selectionFallback"));
            Ok(json!({ "mode": mode }))
        }
        "setSelectionFallback" => {
            let mode = ctx
                .param_str("mode")
                .ok_or_else(|| RpcError::invalid_params("missing fallback mode"))?;
            if !matches!(mode, "fail" | "inherit" | "capability") {
                return Err(RpcError::invalid_params(format!(
                    "invalid selectionFallback mode: {mode}"
                )));
            }
            let mut state = extensions::subagent_state(&paths).map_err(RpcError::internal)?;
            state.insert(
                "selectionFallback".to_owned(),
                Value::String(mode.to_owned()),
            );
            extensions::write_subagent_state(&paths, &state).map_err(RpcError::internal)?;
            Ok(json!({ "mode": mode }))
        }
        "getPrimaryUserAgentsDirectory" => {
            let dir = paths.user_agents_root();
            let _ = fs::create_dir_all(&dir);
            Ok(json!({ "path": dir.to_string_lossy() }))
        }
        "createAgent" | "updateAgent" => {
            let cfg = ctx
                .arg(0)
                .and_then(|v| v.get("config"))
                .or_else(|| ctx.arg(0));
            let name = cfg
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing subagent name"))?;
            let description = cfg
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let prompt = cfg
                .and_then(|v| v.get("systemPrompt").or_else(|| v.get("prompt")))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let scope = parse_scope(ctx.param_str("scope"));
            let old_path = if method == "updateAgent" {
                ctx.param_str("oldFilePath").map(PathBuf::from).or_else(|| {
                    let id = ctx.param_str("agentId")?;
                    snap.subagents
                        .iter()
                        .find(|a| a.id == id || a.name == id)
                        .map(|a| a.path.clone())
                })
            } else {
                None
            };
            extensions::upsert_subagent(
                &paths,
                scope,
                old_path.as_deref(),
                name,
                description,
                prompt,
            )
            .map_err(RpcError::internal)?;
            let updated = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let agent = updated
                .subagents
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(name) && a.scope == scope)
                .or_else(|| {
                    updated
                        .subagents
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(name))
                })
                .map(|a| subagent_summary_json(a, &ws))
                .unwrap_or_else(|| json!({ "name": name, "scope": scope_str(scope) }));
            Ok(json!({ "agent": agent }))
        }
        "deleteAgent" => {
            let file_path = ctx
                .param_str("filePath")
                .map(PathBuf::from)
                .or_else(|| {
                    let id = ctx.param_str("agentId")?;
                    snap.subagents
                        .iter()
                        .find(|a| a.id == id || a.name == id)
                        .map(|a| a.path.clone())
                })
                .ok_or_else(|| RpcError::invalid_params("missing subagent filePath"))?;
            extensions::delete_subagent(&paths, &file_path).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported subagents method: {method}"
        ))),
    }
}

fn hook_record_json(h: &extensions::HookRecord) -> Value {
    let level = match h.scope {
        ExtensionScope::User => "user",
        ExtensionScope::Workspace => "project",
    };
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(h.id));
    obj.insert("event".to_owned(), json!(h.event));
    if !h.matcher.is_empty() {
        obj.insert("matcher".to_owned(), json!(h.matcher));
    }
    obj.insert("type".to_owned(), json!(h.hook_type));
    obj.insert("command".to_owned(), json!(h.command));
    obj.insert("enabled".to_owned(), json!(h.enabled));
    obj.insert("editable".to_owned(), json!(true));
    obj.insert(
        "location".to_owned(),
        json!({ "source": "nibi", "level": level }),
    );
    if let Some(raw_obj) = h.raw.as_object() {
        for key in ["args", "async", "shell", "statusMessage", "timeout"] {
            if let Some(v) = raw_obj.get(key) {
                obj.insert(key.to_owned(), v.clone());
            }
        }
    }
    Value::Object(obj)
}

fn write_hooks_group(config_path: &Path, hooks: &[Value]) -> Result<(), String> {
    let mut config = read_json_object_or_empty(config_path)?;
    let mut events_map: BTreeMap<String, Vec<(String, Vec<Value>)>> = BTreeMap::new();
    for hook in hooks {
        let Some(event) = hook
            .get("event")
            .and_then(Value::as_str)
            .filter(|e| extensions::HOOK_EVENTS.contains(e))
        else {
            continue;
        };
        let command = hook
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if command.is_empty() {
            continue;
        }
        let hook_type = hook
            .get("type")
            .and_then(Value::as_str)
            .filter(|t| matches!(*t, "command" | "process"))
            .unwrap_or("command");
        let matcher = hook
            .get("matcher")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let enabled = hook.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        let mut def = Map::new();
        def.insert("type".to_owned(), json!(hook_type));
        def.insert("command".to_owned(), json!(command));
        def.insert("enabled".to_owned(), json!(enabled));
        for key in ["args", "async", "shell", "statusMessage", "timeout"] {
            if let Some(v) = hook.get(key)
                && !v.is_null()
            {
                def.insert(key.to_owned(), v.clone());
            }
        }
        let groups = events_map.entry(event.to_owned()).or_default();
        if let Some((_, list)) = groups.iter_mut().find(|(m, _)| *m == matcher) {
            list.push(Value::Object(def));
        } else {
            groups.push((matcher, vec![Value::Object(def)]));
        }
    }
    let mut events_json = Map::new();
    for (event, groups) in events_map {
        let arr: Vec<Value> = groups
            .into_iter()
            .map(|(matcher, list)| {
                let mut g = Map::new();
                if !matcher.is_empty() {
                    g.insert("matcher".to_owned(), json!(matcher));
                }
                g.insert("hooks".to_owned(), Value::Array(list));
                Value::Object(g)
            })
            .collect();
        events_json.insert(event, Value::Array(arr));
    }
    let hooks_root = config
        .entry("hooks".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !hooks_root.is_object() {
        *hooks_root = Value::Object(Map::new());
    }
    if let Some(obj) = hooks_root.as_object_mut() {
        obj.insert("enabled".to_owned(), json!(true));
        obj.insert("events".to_owned(), Value::Object(events_json));
    }
    write_json_atomic(config_path, &Value::Object(config))
}

fn dispatch_hooks_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Hooks, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    let ws = resolve_workspace_dir(ctx);

    match method {
        "loadHooks" => {
            let scope = ctx.param_str("scope").unwrap_or("all");
            let mut records =
                extensions::load_hooks_from_config(&paths.user_config_path(), ExtensionScope::User)
                    .map_err(RpcError::internal)?;
            if scope != "user" {
                let ws_hooks = extensions::load_hooks_from_config(
                    &paths.workspace_config_path(),
                    ExtensionScope::Workspace,
                )
                .map_err(RpcError::internal)?;
                records.extend(ws_hooks);
            }
            let hooks_enabled = read_json_object_or_empty(&paths.user_config_path())
                .ok()
                .and_then(|c| {
                    c.get("hooks")
                        .and_then(|h| h.get("enabled"))
                        .and_then(Value::as_bool)
                })
                .unwrap_or(true);
            let items: Vec<Value> = records.iter().map(hook_record_json).collect();
            Ok(json!({
                "hooks": items,
                "hooksEnabled": hooks_enabled,
            }))
        }
        "saveHooks" => {
            let scope = ctx.param_str("scope").unwrap_or("all");
            let hooks = ctx
                .arg(0)
                .and_then(|v| v.get("hooks"))
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::invalid_params("missing hooks array"))?;
            let mut user_hooks = Vec::new();
            let mut ws_hooks = Vec::new();
            for hook in hooks {
                let level = hook
                    .get("location")
                    .and_then(|l| l.get("level"))
                    .and_then(Value::as_str)
                    .or_else(|| hook.get("storageLevel").and_then(Value::as_str));
                if scope != "user" && matches!(level, Some("project" | "workspace")) {
                    ws_hooks.push(hook.clone());
                } else {
                    user_hooks.push(hook.clone());
                }
            }
            write_hooks_group(&paths.user_config_path(), &user_hooks)
                .map_err(RpcError::internal)?;
            if scope != "user" && (!ws_hooks.is_empty() || paths.workspace_config_path().is_file())
            {
                write_hooks_group(&paths.workspace_config_path(), &ws_hooks)
                    .map_err(RpcError::internal)?;
            }
            Ok(Value::Null)
        }
        "upsertHook" => {
            let scope = parse_scope(ctx.param_str("scope"));
            let original_id = ctx.param_str("id").or_else(|| ctx.param_str("originalId"));
            let event = ctx
                .param_str("event")
                .ok_or_else(|| RpcError::invalid_params("missing hook event"))?;
            let matcher = ctx.param_str("matcher").unwrap_or_default();
            let hook_type = ctx.param_str("type").unwrap_or("command");
            let command = ctx
                .param_str("command")
                .ok_or_else(|| RpcError::invalid_params("missing hook command"))?;
            let enabled = ctx.param_bool("enabled").unwrap_or(true);
            extensions::upsert_hook(
                &paths,
                scope,
                original_id,
                event,
                matcher,
                hook_type,
                command,
                enabled,
            )
            .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "deleteHook" => {
            let scope = parse_scope(ctx.param_str("scope"));
            let hook_id = ctx
                .param_str("hookId")
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing hookId"))?;
            extensions::delete_hook(&paths, scope, hook_id).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setHookEnabled" => {
            let scope = parse_scope(ctx.param_str("scope"));
            let hook_id = ctx
                .param_str("hookId")
                .or_else(|| ctx.param_str("id"))
                .ok_or_else(|| RpcError::invalid_params("missing hookId"))?;
            let enabled = ctx
                .param_bool("enabled")
                .ok_or_else(|| RpcError::invalid_params("missing enabled boolean"))?;
            extensions::set_hook_enabled(&paths, scope, hook_id, enabled)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "grantWorkspaceHookTrust" => {
            if let Ok(Some(k)) = ctx.bridge.ensure_kernel()
                && let Ok(res) = k.grant_workspace_hook_trust(&ws, ctx.arg(0))
            {
                return Ok(res);
            }
            let bundle_digest = ctx
                .param_str("bundleDigest")
                .ok_or_else(|| RpcError::invalid_params("missing bundleDigest"))?;
            let decl_digest = ctx
                .param_str("hookDeclarationDigest")
                .ok_or_else(|| RpcError::invalid_params("missing hookDeclarationDigest"))?;
            let store_path = paths
                .storage_root()
                .join("security")
                .join("workspace-hook-trust-v1.json");
            let mut store = read_json_object_or_empty(&store_path).map_err(RpcError::internal)?;
            let grants = store
                .entry("grants".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !grants.is_object() {
                *grants = Value::Object(Map::new());
            }
            if let Some(map) = grants.as_object_mut() {
                let ws_key = ctx
                    .param_str("workspaceIdentity")
                    .map(str::to_owned)
                    .unwrap_or_else(|| ws.to_string_lossy().into_owned());
                map.insert(
                    format!("{ws_key}:{decl_digest}"),
                    json!({
                        "workspacePath": ws.to_string_lossy(),
                        "bundleDigest": bundle_digest,
                        "hookDeclarationDigest": decl_digest,
                        "grantedAt": extensions::now_iso(),
                    }),
                );
            }
            write_json_atomic(&store_path, &Value::Object(store)).map_err(RpcError::internal)?;
            Ok(json!({
                "granted": true,
                "accepted": true,
                "bundleDigest": bundle_digest,
                "hookDeclarationDigest": decl_digest,
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported hooks method: {method}"
        ))),
    }
}

fn memory_file_for_agent(paths: &ExtensionPaths, agent_id: Option<&str>) -> PathBuf {
    match agent_id.map(str::trim) {
        None | Some("" | "claude" | "nibi" | "default") => paths.user_memory_path(),
        Some(other) if is_safe_segment(other) => paths
            .user_memory_path()
            .parent()
            .map(|dir| dir.join(format!("{other}.md")))
            .unwrap_or_else(|| paths.user_memory_path()),
        Some(_) => paths.user_memory_path(),
    }
}

fn dispatch_memory_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let paths = resolve_ext_paths(ctx)?;
    match method {
        "loadMemory" => {
            let agent_id = ctx.param_str("agentId");
            let file = memory_file_for_agent(&paths, agent_id);
            let enabled = crate::settings::load_settings().memory_enabled;
            if file.is_file() {
                let content =
                    fs::read_to_string(&file).map_err(|e| RpcError::internal(e.to_string()))?;
                Ok(json!({
                    "memory": {
                        "content": content,
                        "enabled": enabled,
                    },
                }))
            } else {
                Ok(json!({ "memory": Value::Null }))
            }
        }
        "saveMemory" => {
            let agent_id = ctx.param_str("agentId");
            let cfg = ctx
                .arg(0)
                .and_then(|v| v.get("config"))
                .or_else(|| ctx.arg(0));
            let content = cfg
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing memory content"))?;
            let file = memory_file_for_agent(&paths, agent_id);
            if file == paths.user_memory_path() {
                extensions::save_user_memory(&paths, content).map_err(RpcError::internal)?;
            } else {
                write_bytes_atomic(&file, content.as_bytes()).map_err(RpcError::internal)?;
            }
            if let Some(enabled) = cfg.and_then(|v| v.get("enabled")).and_then(Value::as_bool) {
                let _ = crate::settings::update_field("memoryEnabled", Some(json!(enabled)));
            }
            Ok(Value::Null)
        }
        "clearMemory" => {
            let agent_id = ctx.param_str("agentId");
            let file = memory_file_for_agent(&paths, agent_id);
            if file.is_file() {
                let _ = fs::remove_file(&file);
            }
            Ok(Value::Null)
        }
        "getUserMemoryDirectory" => {
            let dir = paths
                .user_memory_path()
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| paths.home().join(".claude").join("memory"));
            let _ = fs::create_dir_all(&dir);
            Ok(json!({ "path": dir.to_string_lossy() }))
        }
        "listProjectMemories" => {
            let root = paths.project_memories_root();
            let mut workspaces = Vec::new();
            if let Ok(entries) = fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let ws_dir = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&ws_dir) else {
                        continue;
                    };
                    if !meta.is_dir() || meta.file_type().is_symlink() {
                        continue;
                    }
                    let Some(ws_id) = entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if !is_safe_segment(&ws_id) {
                        continue;
                    }
                    let mem_dir = ws_dir.join("memory");
                    let Ok(files_rd) = fs::read_dir(&mem_dir) else {
                        continue;
                    };
                    let mut files = Vec::new();
                    let mut max_updated = 0u64;
                    for file_entry in files_rd.flatten() {
                        let fpath = file_entry.path();
                        let Ok(fmeta) = fs::symlink_metadata(&fpath) else {
                            continue;
                        };
                        if !fmeta.is_file() || fmeta.file_type().is_symlink() {
                            continue;
                        }
                        let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                            continue;
                        };
                        if !is_safe_segment(&fname) || !fname.ends_with(".md") {
                            continue;
                        }
                        let updated_at = file_mtime_ms(&fpath);
                        max_updated = max_updated.max(updated_at);
                        let kind = if fname.eq_ignore_ascii_case("MEMORY.md") {
                            "index"
                        } else {
                            "item"
                        };
                        files.push(json!({
                            "name": fname,
                            "path": fpath.to_string_lossy(),
                            "kind": kind,
                            "size": fmeta.len(),
                            "updatedAt": updated_at,
                        }));
                    }
                    if !files.is_empty() {
                        workspaces.push(json!({
                            "id": ws_id,
                            "label": ws_id,
                            "updatedAt": max_updated,
                            "files": files,
                        }));
                    }
                }
            }
            Ok(Value::Array(workspaces))
        }
        "readProjectMemoryFile" => {
            let workspace_id = ctx
                .param_str("workspaceId")
                .ok_or_else(|| RpcError::invalid_params("missing workspaceId"))?;
            let file_name = ctx
                .param_str("fileName")
                .ok_or_else(|| RpcError::invalid_params("missing fileName"))?;
            if !is_safe_segment(workspace_id)
                || !is_safe_segment(file_name)
                || !file_name.ends_with(".md")
            {
                return Err(RpcError::invalid_params("invalid project memory path"));
            }
            let root = paths.project_memories_root();
            let target = root.join(workspace_id).join("memory").join(file_name);
            let meta = fs::symlink_metadata(&target)
                .map_err(|error| RpcError::internal(format!("memory file not found: {error}")))?;
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err(RpcError::invalid_params("invalid project memory file"));
            }
            let content =
                fs::read_to_string(&target).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({
                "content": content,
                "updatedAt": file_mtime_ms(&target),
            }))
        }
        "upsertProjectMemory" => {
            let workspace_id = ctx
                .param_str("workspaceId")
                .ok_or_else(|| RpcError::invalid_params("missing workspaceId"))?;
            let file_name = ctx
                .param_str("fileName")
                .ok_or_else(|| RpcError::invalid_params("missing fileName"))?;
            let original_name = ctx.param_str("originalName");
            let content = raw_param_str(ctx, "content").unwrap_or_default();
            extensions::upsert_project_memory(
                &paths,
                workspace_id,
                original_name,
                file_name,
                content,
            )
            .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "deleteProjectMemory" => {
            let workspace_id = ctx
                .param_str("workspaceId")
                .ok_or_else(|| RpcError::invalid_params("missing workspaceId"))?;
            let file_name = ctx
                .param_str("fileName")
                .ok_or_else(|| RpcError::invalid_params("missing fileName"))?;
            extensions::delete_project_memory(&paths, workspace_id, file_name)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported memory method: {method}"
        ))),
    }
}

fn dispatch_output_style_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let paths = resolve_ext_paths(ctx)?;
    match method {
        "listStyles" => {
            let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let items: Vec<Value> = snap
                .output_styles
                .into_iter()
                .map(|st| {
                    let mut obj = Map::new();
                    obj.insert("id".to_owned(), json!(st.id));
                    obj.insert("name".to_owned(), json!(st.name));
                    obj.insert("description".to_owned(), json!(st.description));
                    obj.insert("content".to_owned(), json!(st.content));
                    obj.insert("isBuiltIn".to_owned(), json!(st.is_builtin));
                    obj.insert("enabled".to_owned(), json!(true));
                    obj.insert("active".to_owned(), json!(st.active));
                    if let Some(p) = st.path {
                        obj.insert("filePath".to_owned(), json!(p.to_string_lossy()));
                    }
                    Value::Object(obj)
                })
                .collect();
            Ok(json!({ "styles": items }))
        }
        "addStyle" | "updateStyle" => {
            let cfg = ctx
                .arg(0)
                .and_then(|v| v.get("config"))
                .or_else(|| ctx.arg(0));
            let name = cfg
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| RpcError::invalid_params("missing output style name"))?;
            let description = cfg
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let content = cfg
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let original_id = if method == "updateStyle" {
                ctx.param_str("id")
            } else {
                None
            };
            extensions::upsert_output_style(&paths, original_id, name, description, content)
                .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "deleteStyle" => {
            let id = ctx
                .param_str("id")
                .ok_or_else(|| RpcError::invalid_params("missing style id"))?;
            extensions::delete_output_style(&paths, id).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "setActiveStyle" => {
            let style_id = ctx
                .param_str("styleId")
                .ok_or_else(|| RpcError::invalid_params("missing styleId"))?;
            extensions::set_active_output_style(&paths, style_id).map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getActiveStyle" => {
            let style_id = extensions::active_output_style_id(&paths);
            Ok(json!({ "styleId": style_id }))
        }
        "getUserStylesDirectory" => {
            let dir = paths.user_output_styles_dir();
            let _ = fs::create_dir_all(&dir);
            Ok(json!({ "path": dir.to_string_lossy() }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported output-style method: {method}"
        ))),
    }
}

// ── 3. Plugin UI Bridge, Sampling, App Tools & Sandbox Platform Port ───────

fn surface_to_json(surface: &PluginUiSurface) -> Value {
    let title = match &surface.title {
        PluginUiTitle::Text(text) => Value::String(text.clone()),
        PluginUiTitle::Localized(map) => {
            let mut obj = Map::new();
            for (k, v) in map {
                obj.insert(k.clone(), Value::String(v.clone()));
            }
            Value::Object(obj)
        }
    };
    let mut obj = Map::new();
    obj.insert("pluginId".to_owned(), json!(surface.plugin_id));
    obj.insert("pluginName".to_owned(), json!(surface.plugin_name));
    obj.insert("id".to_owned(), json!(surface.id));
    obj.insert("title".to_owned(), title);
    if let Some(icon) = &surface.icon {
        obj.insert("icon".to_owned(), json!(icon));
    }
    obj.insert("server".to_owned(), json!(surface.server));
    obj.insert("resourceUri".to_owned(), json!(surface.resource_uri));
    obj.insert("availability".to_owned(), json!(surface.availability));
    if let Some(slot) = &surface.slot {
        obj.insert("slot".to_owned(), json!(slot));
    }
    Value::Object(obj)
}

fn discover_plugin_ui_surfaces(ctx: &RpcContext<'_>) -> Vec<PluginUiSurface> {
    let ws = ctx.workspace_path();
    let Some(paths) = ExtensionPaths::resolve(&ws) else {
        return Vec::new();
    };
    let Ok(snap) = extensions::load_snapshot(&paths, &[]) else {
        return Vec::new();
    };
    let mut surfaces = plugin_ui_bridge::list_plugin_ui_surfaces(&snap.plugins);
    let mut seen: BTreeSet<(String, String)> = surfaces
        .iter()
        .map(|s| (s.plugin_id.clone(), s.id.clone()))
        .collect();
    // 零 Node 默认下结合 RustPluginHost 后端选择验证声明式面板
    for plugin in &snap.plugins {
        if !plugin.enabled {
            continue;
        }
        let Some(root) = plugin.root_path.as_ref() else {
            continue;
        };
        let Some(manifest_path) = extensions::PLUGIN_MANIFEST_PATHS
            .iter()
            .map(|rel| root.join(rel))
            .find(|p| p.is_file())
        else {
            continue;
        };
        let Ok(text) = fs::read_to_string(manifest_path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if matches!(
            plugin_host_rust::select_host_backend(false, &manifest),
            HostBackendSelection::RustNative {
                execution: PluginExecutionKind::DeclarativeSurface,
                ..
            }
        ) {
            for surface in plugin_ui_bridge::parse_manifest_ui_surfaces(
                &plugin.id,
                &plugin.name,
                &manifest,
                &plugin.mcp_servers,
            ) {
                if seen.insert((surface.plugin_id.clone(), surface.id.clone())) {
                    surfaces.push(surface);
                }
            }
        }
    }
    surfaces
}

fn handle_list_plugin_ui_surfaces_wrapped(ctx: &RpcContext<'_>) -> RpcResult {
    let surfaces: Vec<Value> = discover_plugin_ui_surfaces(ctx)
        .iter()
        .map(surface_to_json)
        .collect();
    Ok(json!({ "surfaces": surfaces }))
}

fn sanitize_csp_origins(raw: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(items) = raw.and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(domain) = item.as_str().map(str::trim) else {
            continue;
        };
        if domain.is_empty()
            || domain.len() > 256
            || domain.contains([';', '\r', '\n', ' ', '\t', '\'', '"'])
        {
            continue;
        }
        if domain.starts_with("https://")
            || domain.starts_with("http://")
            || domain.starts_with("wss://")
            || domain.starts_with("ws://")
        {
            out.push(domain.to_owned());
        } else if domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'*'))
        {
            out.push(format!("https://{domain}"));
        }
    }
    out
}

fn build_plugin_sandbox_csp(
    csp: Option<&Value>,
    relaxations: Option<&Value>,
    gen_ui: bool,
) -> String {
    let mut connect = sanitize_csp_origins(csp.and_then(|c| c.get("connectDomains")));
    let mut resources = sanitize_csp_origins(csp.and_then(|c| c.get("resourceDomains")));
    let frames = sanitize_csp_origins(csp.and_then(|c| c.get("frameDomains")));
    let base_uris = sanitize_csp_origins(csp.and_then(|c| c.get("baseUriDomains")));

    if gen_ui {
        for origin in GEN_UI_STATIC_DOMAINS {
            resources.push((*origin).to_owned());
            connect.push((*origin).to_owned());
        }
    }

    let mut script_src = vec!["'self'".to_owned(), "'unsafe-inline'".to_owned()];
    if relaxations
        .and_then(|r| r.get("unsafeEval"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        script_src.push("'unsafe-eval'".to_owned());
    }
    if relaxations
        .and_then(|r| r.get("wasmUnsafeEval"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        script_src.push("'wasm-unsafe-eval'".to_owned());
    }
    script_src.extend(resources.iter().cloned());

    let mut style_src = vec!["'self'".to_owned(), "'unsafe-inline'".to_owned()];
    style_src.extend(resources.iter().cloned());

    let mut img_src = vec!["'self'".to_owned(), "data:".to_owned(), "blob:".to_owned()];
    img_src.extend(resources.iter().cloned());

    let mut font_src = vec!["'self'".to_owned(), "data:".to_owned()];
    font_src.extend(resources);

    let connect_src = if connect.is_empty() {
        "'none'".to_owned()
    } else {
        connect.join(" ")
    };
    let frame_src = if frames.is_empty() {
        "'none'".to_owned()
    } else {
        frames.join(" ")
    };
    let base_uri = if base_uris.is_empty() {
        "'none'".to_owned()
    } else {
        base_uris.join(" ")
    };

    format!(
        "default-src 'none'; script-src {}; style-src {}; img-src {}; font-src {}; \
         connect-src {connect_src}; frame-src {frame_src}; object-src 'none'; \
         base-uri {base_uri}; form-action 'none'",
        script_src.join(" "),
        style_src.join(" "),
        img_src.join(" "),
        font_src.join(" "),
    )
}

fn parse_plugin_ui_scope(ctx: &RpcContext<'_>) -> Result<PluginUiScope, RpcError> {
    let ws = ctx.workspace_path();
    let session_id = ctx
        .param_str("sessionId")
        .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?
        .to_owned();
    let plugin_id = ctx
        .param_str("pluginId")
        .ok_or_else(|| RpcError::invalid_params("missing pluginId"))?
        .to_owned();
    let server_name = ctx
        .param_str("serverName")
        .ok_or_else(|| RpcError::invalid_params("missing serverName"))?
        .to_owned();
    Ok(PluginUiScope {
        workspace: ws,
        session_id,
        plugin_id,
        server_name,
    })
}

fn parse_plugin_ui_instance(ctx: &RpcContext<'_>) -> Result<PluginUiInstance, RpcError> {
    let val = ctx
        .arg(0)
        .and_then(|v| v.get("instance"))
        .ok_or_else(|| RpcError::invalid_params("missing instance"))?;
    PluginUiInstance::from_value(val).map_err(RpcError::invalid_params)
}

fn extract_html_and_meta_from_resource(
    result: &Value,
    resource_uri: &str,
) -> Result<(String, Option<Value>), String> {
    let contents = result
        .get("contents")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("ui resource response missing contents for {resource_uri}"))?;
    let item = contents
        .iter()
        .find(|entry| entry.get("uri").and_then(Value::as_str) == Some(resource_uri))
        .or_else(|| contents.first())
        .ok_or_else(|| format!("ui resource not found: {resource_uri}"))?;
    if let Some(mime) = item.get("mimeType").and_then(Value::as_str) {
        let lower = mime.to_ascii_lowercase();
        if !lower.starts_with("text/html") {
            return Err(format!("unsupported ui resource mimeType: {mime}"));
        }
    }
    let html = if let Some(text) = item.get("text").and_then(Value::as_str) {
        text.to_owned()
    } else if let Some(blob) = item.get("blob").and_then(Value::as_str) {
        let bytes = BASE64_STANDARD
            .decode(blob)
            .map_err(|error| format!("invalid ui resource base64 blob: {error}"))?;
        String::from_utf8(bytes).map_err(|error| format!("ui resource not valid UTF-8: {error}"))?
    } else {
        return Err(format!(
            "ui resource has neither text nor blob: {resource_uri}"
        ));
    };
    if html.len() > MCP_APPS_HTML_MAX_BYTES {
        return Err(format!(
            "ui resource exceeds maximum allowed size ({MCP_APPS_HTML_MAX_BYTES} bytes)"
        ));
    }
    let meta = item.get("_meta").cloned();
    Ok((html, meta))
}

fn load_local_declarative_ui_html(
    ws: &Path,
    plugin_id: &str,
    resource_uri: &str,
) -> Result<String, String> {
    let paths =
        ExtensionPaths::resolve(ws).ok_or_else(|| "extension directory unavailable".to_owned())?;
    let snap = extensions::load_snapshot(&paths, &[])?;
    let plugin = snap
        .plugins
        .iter()
        .find(|p| p.id == plugin_id && p.enabled)
        .ok_or_else(|| format!("enabled plugin not found: {plugin_id}"))?;
    let root = plugin
        .root_path
        .as_ref()
        .ok_or_else(|| format!("plugin has no local root: {plugin_id}"))?;
    let stripped = resource_uri
        .strip_prefix(MCP_APPS_UI_RESOURCE_SCHEME)
        .ok_or_else(|| "resourceUri must start with ui://".to_owned())?;
    let rel = stripped
        .split_once('/')
        .map(|(_, path)| path)
        .unwrap_or("index.html");
    let mut clean = PathBuf::new();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        if part == "." || part == ".." || part.contains('\\') {
            return Err("invalid ui:// relative path".to_owned());
        }
        clean.push(part);
    }
    let candidate = root.join(&clean);
    let canonical_root =
        fs::canonicalize(root).map_err(|error| format!("plugin root invalid: {error}"))?;
    let canonical_file =
        fs::canonicalize(&candidate).map_err(|error| format!("ui resource not found: {error}"))?;
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return Err("ui resource path escapes plugin root".to_owned());
    }
    let meta = fs::metadata(&canonical_file)
        .map_err(|error| format!("read ui resource metadata failed: {error}"))?;
    if meta.len() as usize > MCP_APPS_HTML_MAX_BYTES {
        return Err("ui resource exceeds maximum size".to_owned());
    }
    fs::read_to_string(&canonical_file).map_err(|error| format!("read ui resource failed: {error}"))
}

fn register_sandbox_document(
    ctx: &RpcContext<'_>,
    idempotency_key: &str,
    instance: PluginUiInstance,
    csp_header: String,
    html: String,
    partition: String,
    resource_meta: Option<Value>,
) -> Value {
    ensure_sandbox_shutdown_hook(ctx);
    let bridge_id = ctx.bridge.instance_id();
    let (sandbox_id, init_id) = {
        let mut guard = sandbox_registry()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.next_init_id = guard.next_init_id.saturating_add(1);
        let init_id = guard.next_init_id;
        let sandbox_id = if let Some(existing) = guard.idempotency.get(idempotency_key).cloned() {
            existing
        } else {
            guard.next_sandbox_seq = guard.next_sandbox_seq.saturating_add(1);
            let id = format!("sbx-{}-{}", bridge_id, guard.next_sandbox_seq);
            guard
                .idempotency
                .insert(idempotency_key.to_owned(), id.clone());
            id
        };
        guard.documents.insert(
            sandbox_id.clone(),
            SandboxDocumentEntry {
                bridge_id,
                init_id,
                instance: instance.clone(),
                mime_type: "text/html; charset=utf-8".to_owned(),
                csp_header,
                body_bytes: html.into_bytes(),
                execution_active: false,
            },
        );
        (sandbox_id, init_id)
    };
    let shell_url = sandbox_shell_url(&sandbox_id);
    let mut handle = json!({
        "instance": {
            "runtimeId": instance.runtime_id,
            "generation": instance.generation,
            "appIdentity": instance.app_identity,
            "token": instance.token,
        },
        "sandboxId": sandbox_id,
        "initId": init_id,
        "shellUrl": shell_url,
        "partition": partition,
    });
    if let Some(meta) = resource_meta
        && meta.as_object().is_some_and(|m| !m.is_empty())
        && let Some(obj) = handle.as_object_mut()
    {
        obj.insert("resourceMeta".to_owned(), meta);
    }
    handle
}

fn dispose_sandbox_entry(sandbox_id: &str, expected_init_id: Option<u64>) -> bool {
    let mut guard = sandbox_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let matches_init = match (guard.documents.get(sandbox_id), expected_init_id) {
        (Some(entry), Some(expected)) => entry.init_id == expected,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !matches_init {
        return false;
    }
    guard.documents.remove(sandbox_id);
    guard.idempotency.retain(|_, id| id != sandbox_id);
    true
}

fn handle_plugin_sandbox_dispose(ctx: &RpcContext<'_>) -> RpcResult {
    let sandbox_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sandboxId"))
        .ok_or_else(|| RpcError::invalid_params("missing sandboxId"))?;
    let init_id = ctx
        .arg(1)
        .and_then(Value::as_u64)
        .or_else(|| ctx.param_u64("initId"));
    let _ = dispose_sandbox_entry(sandbox_id, init_id);
    Ok(Value::Null)
}

fn handle_plugin_sandbox_consume_user_gesture(ctx: &RpcContext<'_>) -> RpcResult {
    let sandbox_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sandboxId"))
        .unwrap_or_default();
    let active = {
        let guard = sandbox_registry()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.documents.contains_key(sandbox_id)
    };
    Ok(json!(active))
}

fn handle_plugin_sandbox_execution_active(ctx: &RpcContext<'_>) -> RpcResult {
    let sandbox_id = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("sandboxId"))
        .unwrap_or_default();
    let init_id = ctx
        .arg(1)
        .and_then(Value::as_u64)
        .or_else(|| ctx.param_u64("initId"));
    let active = ctx
        .arg(2)
        .and_then(Value::as_bool)
        .or_else(|| ctx.param_bool("active"))
        .unwrap_or(false);
    let mut guard = sandbox_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = guard.documents.get_mut(sandbox_id)
        && init_id.is_none_or(|expected| entry.init_id == expected)
    {
        entry.execution_active = active;
    }
    Ok(Value::Null)
}

fn handle_plugin_sandbox_copy_image(ctx: &RpcContext<'_>) -> RpcResult {
    let sandbox_id = ctx
        .param_str("sandboxId")
        .or_else(|| ctx.arg_str(0))
        .ok_or_else(|| RpcError::invalid_params("missing sandboxId"))?;
    let init_id = ctx
        .param_u64("initId")
        .or_else(|| ctx.arg(1).and_then(Value::as_u64));
    let valid = {
        let guard = sandbox_registry()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.documents.get(sandbox_id).is_some_and(|entry| {
            let _ = entry.execution_active;
            init_id.is_none_or(|expected| entry.init_id == expected)
        })
    };
    if !valid {
        return Err(RpcError::invalid_params(
            "sandbox not found or stale initId",
        ));
    }
    Ok(Value::Null)
}

fn dispatch_plugin_ui_bridge_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "listSurfaces" => {
            let surfaces: Vec<Value> = discover_plugin_ui_surfaces(ctx)
                .iter()
                .map(surface_to_json)
                .collect();
            Ok(Value::Array(surfaces))
        }
        "prepareSandbox" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let scope_id = ctx
                .param_str("scopeId")
                .ok_or_else(|| RpcError::invalid_params("missing scopeId"))?
                .to_owned();
            let resource_uri = ctx
                .param_str("resourceUri")
                .ok_or_else(|| RpcError::invalid_params("missing resourceUri"))?
                .to_owned();
            if !resource_uri.starts_with(MCP_APPS_UI_RESOURCE_SCHEME)
                || resource_uri.chars().count() > MCP_APPS_RESOURCE_URI_MAX_CHARS
            {
                return Err(RpcError::invalid_params("invalid ui:// resourceUri"));
            }
            let owner_id = ctx
                .param_u64("ownerWebContentsId")
                .map(|v| v as i64)
                .filter(|v| *v > 0)
                .unwrap_or_else(|| ctx.bridge.instance_id() as i64);
            let tool_csp = ctx.arg(0).and_then(|v| v.get("csp"));
            let tool_prefers_border = ctx.param_bool("prefersBorder");

            let (instance, html, meta) = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let bridge = PluginUiBridge::new(kernel);
                let open_req = OpenInstanceRequest {
                    scope: scope.clone(),
                    scope_id: scope_id.clone(),
                    resource_uri: resource_uri.clone(),
                    owner_web_contents_id: owner_id,
                    account_context: ctx.param_str("accountContext").map(str::to_owned),
                };
                match bridge.open_instance(&open_req) {
                    Ok(inst) => match bridge.read_resource(&scope, &inst, &resource_uri) {
                        Ok(res) => match extract_html_and_meta_from_resource(&res, &resource_uri) {
                            Ok((html, meta)) => (inst, html, meta),
                            Err(err) => {
                                let _ = bridge.close_instance(&scope, &inst, false);
                                return Err(RpcError::internal(err));
                            }
                        },
                        Err(err) => {
                            let _ = bridge.close_instance(&scope, &inst, false);
                            return Err(RpcError::internal(err));
                        }
                    },
                    Err(err) => {
                        let fallback_html = load_local_declarative_ui_html(
                            &scope.workspace,
                            &scope.plugin_id,
                            &resource_uri,
                        )
                        .map_err(|_| RpcError::internal(err))?;
                        let inst = PluginUiInstance {
                            runtime_id: format!("local-plugin-{}", ctx.bridge.instance_id()),
                            generation: 1,
                            app_identity: sha256_hex(
                                format!("{}:{}", scope.plugin_id, scope.server_name).as_bytes(),
                            ),
                            token: random_hex(24),
                        };
                        (inst, fallback_html, None)
                    }
                }
            } else {
                let fallback_html = raw_param_str(ctx, "html")
                    .map(str::to_owned)
                    .map(Ok)
                    .unwrap_or_else(|| {
                        load_local_declarative_ui_html(
                            &scope.workspace,
                            &scope.plugin_id,
                            &resource_uri,
                        )
                    })
                    .map_err(RpcError::internal)?;
                let inst = PluginUiInstance {
                    runtime_id: format!("local-plugin-{}", ctx.bridge.instance_id()),
                    generation: 1,
                    app_identity: sha256_hex(
                        format!("{}:{}", scope.plugin_id, scope.server_name).as_bytes(),
                    ),
                    token: random_hex(24),
                };
                (inst, fallback_html, None)
            };

            let ui_meta = meta.as_ref().and_then(|m| m.get("ui")).or(meta.as_ref());
            let effective_csp = ui_meta.and_then(|m| m.get("csp")).or(tool_csp);
            let csp_relaxations = meta.as_ref().and_then(|m| m.get("nibi/csp"));
            let csp_header = build_plugin_sandbox_csp(effective_csp, csp_relaxations, false);

            let mut resource_meta = Map::new();
            if let Some(perms) = ui_meta.and_then(|m| m.get("permissions")) {
                resource_meta.insert("permissions".to_owned(), perms.clone());
            }
            if let Some(border) = ui_meta
                .and_then(|m| m.get("prefersBorder"))
                .and_then(Value::as_bool)
                .or(tool_prefers_border)
            {
                resource_meta.insert("prefersBorder".to_owned(), json!(border));
            }
            for key in ["heightHint", "minFrameHeight", "showInline"] {
                if let Some(val) = ui_meta.and_then(|m| m.get(key)) {
                    resource_meta.insert(key.to_owned(), val.clone());
                }
            }

            let ws_key = ctx
                .param_str("workspaceIdentity")
                .map(str::to_owned)
                .unwrap_or_else(|| scope.workspace.to_string_lossy().into_owned());
            let idemp_key = format!(
                "{owner_id}\0{ws_key}\0{}\0{}\0{scope_id}",
                scope.session_id, scope.plugin_id
            );
            let partition = format!(
                "persist:plugin-ui-{}",
                &sha256_hex(scope.server_name.as_bytes())[..16]
            );
            Ok(register_sandbox_document(
                ctx,
                &idemp_key,
                instance,
                csp_header,
                html,
                partition,
                (!resource_meta.is_empty()).then_some(Value::Object(resource_meta)),
            ))
        }
        "disposeSandbox" => handle_plugin_sandbox_dispose(ctx),
        "validateInstance" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let bridge = PluginUiBridge::new(kernel);
                if bridge.validate_instance(&scope, &instance).is_ok() {
                    return Ok(Value::Null);
                }
            }
            let exists_local = {
                let guard = sandbox_registry()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                guard.documents.values().any(|entry| {
                    entry.instance.runtime_id == instance.runtime_id
                        && entry.instance.token == instance.token
                })
            };
            if exists_local {
                Ok(Value::Null)
            } else {
                Err(RpcError::invalid_params("plugin UI instance is invalid"))
            }
        }
        "recycleInstance" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let bridge = PluginUiBridge::new(kernel);
                let closed = bridge
                    .close_instance(&scope, &instance, true)
                    .map_err(RpcError::internal)?;
                return Ok(json!(closed));
            }
            Ok(json!(false))
        }
        "closeInstance" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                let bridge = PluginUiBridge::new(kernel);
                let _ = bridge.close_instance(&scope, &instance, false);
            }
            let mut guard = sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let removed: BTreeSet<String> = guard
                .documents
                .iter()
                .filter(|(_, e)| {
                    e.instance.runtime_id == instance.runtime_id
                        && e.instance.token == instance.token
                })
                .map(|(k, _)| k.clone())
                .collect();
            guard.documents.retain(|k, _| !removed.contains(k));
            guard.idempotency.retain(|_, id| !removed.contains(id));
            Ok(Value::Null)
        }
        "callTool" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let tool_name = ctx
                .param_str("toolName")
                .ok_or_else(|| RpcError::invalid_params("missing toolName"))?;
            let call_id = ctx
                .param_str("callId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call-{}", now_millis()));
            let arguments = ctx
                .arg(0)
                .and_then(|v| v.get("arguments"))
                .cloned()
                .unwrap_or(Value::Null);
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable for plugin tool call"))?;
            PluginUiBridge::new(kernel)
                .call_tool(&scope, &instance, tool_name, &arguments, &call_id)
                .map_err(RpcError::internal)
        }
        "cancelToolCall" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let call_id = ctx
                .param_str("callId")
                .ok_or_else(|| RpcError::invalid_params("missing callId"))?;
            let cancelled = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                PluginUiBridge::new(kernel)
                    .cancel_call(&scope, &instance, call_id)
                    .unwrap_or(false)
            } else {
                false
            };
            Ok(json!({ "cancelled": cancelled }))
        }
        "readResource" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let uri = ctx
                .param_str("uri")
                .ok_or_else(|| RpcError::invalid_params("missing uri"))?;
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable"))?;
            PluginUiBridge::new(kernel)
                .read_resource_for_ui(&scope, &instance, uri)
                .map_err(RpcError::internal)
        }
        "listResources" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let cursor = ctx.param_str("cursor");
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable"))?;
            PluginUiBridge::new(kernel)
                .list_resources(&scope, &instance, cursor)
                .map_err(RpcError::internal)
        }
        "listResourceTemplates" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let cursor = ctx.param_str("cursor");
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable"))?;
            PluginUiBridge::new(kernel)
                .list_resource_templates(&scope, &instance, cursor)
                .map_err(RpcError::internal)
        }
        "subscribeResource" | "unsubscribeResource" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let scope_id = ctx
                .param_str("scopeId")
                .ok_or_else(|| RpcError::invalid_params("missing scopeId"))?
                .to_owned();
            let generation = ctx.param_u64("generation").unwrap_or(1);
            let uri = ctx
                .param_str("uri")
                .ok_or_else(|| RpcError::invalid_params("missing uri"))?;
            let sub = UiSubscription {
                scope,
                instance,
                scope_id,
                generation,
            };
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable"))?;
            let bridge = PluginUiBridge::new(kernel);
            if method == "subscribeResource" {
                bridge
                    .subscribe_resource(&sub, uri)
                    .map_err(RpcError::internal)?;
            } else {
                bridge
                    .unsubscribe_resource(&sub, uri)
                    .map_err(RpcError::internal)?;
            }
            Ok(Value::Null)
        }
        "projectSync" => handle_plugin_ui_project_sync(ctx),
        _ => Err(RpcError::invalid_params(format!(
            "unsupported plugin-ui-bridge method: {method}"
        ))),
    }
}

fn handle_plugin_ui_project_sync(ctx: &RpcContext<'_>) -> RpcResult {
    let scope = parse_plugin_ui_scope(ctx)?;
    let instance = parse_plugin_ui_instance(ctx)?;
    if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
        PluginUiBridge::new(kernel)
            .validate_instance(&scope, &instance)
            .map_err(RpcError::internal)?;
    }
    let req = ctx
        .arg(0)
        .and_then(|v| v.get("request"))
        .ok_or_else(|| RpcError::invalid_params("missing projectSync request"))?;
    let action = req
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid_params("missing projectSync action"))?;
    let origin = resolve_project_sync_origin();
    let token = project_sync::load_access_token().map_err(RpcError::internal)?;
    let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
    let client = ProjectSyncClient::with_server_url(&transport, &origin);
    match action {
        "list" => {
            let projects = client.list_projects().map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "projects",
                "projects": projects.iter().map(project_summary_json).collect::<Vec<_>>(),
            }))
        }
        "create" => {
            let name = req
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing project name"))?;
            let (project, invite_code) = client.create_project(name).map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "project",
                "project": project_summary_json(&project),
                "inviteCode": invite_code,
            }))
        }
        "join" => {
            let code = req
                .get("inviteCode")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing inviteCode"))?;
            let project = client.join_project(code).map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "project",
                "project": project_summary_json(&project),
            }))
        }
        "status" => {
            let project_id = req
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let status = client
                .project_status(project_id)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "status",
                "project": project_summary_json(&status.project),
                "headVersion": status.head_version,
                "members": status.members,
            }))
        }
        "version" => {
            let project_id = req
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let revision = req
                .get("revision")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::invalid_params("missing revision"))?;
            let version = client
                .get_version(project_id, revision)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "version",
                "version": version_file_set_json(&version),
            }))
        }
        "upload" => {
            let project_id = req
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let message = req.get("message").and_then(Value::as_str).unwrap_or("");
            let result = client
                .upload(&scope.workspace, project_id, message)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "upload",
                "result": upload_outcome_json(&result),
            }))
        }
        "pull" => {
            let project_id = req
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let result = client
                .pull(&scope.workspace, project_id)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "pull",
                "result": pull_result_json(&result),
            }))
        }
        "resolve" => {
            let project_id = req
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let revision = req
                .get("revision")
                .and_then(Value::as_u64)
                .ok_or_else(|| RpcError::invalid_params("missing revision"))?;
            let choices = parse_conflict_choices(req.get("choices"))?;
            let result = client
                .resolve_conflicts(&scope.workspace, project_id, revision, &choices)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "kind": "resolve",
                "result": resolve_conflict_result_json(&result),
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported projectSync action: {action}"
        ))),
    }
}

fn dispatch_plugin_ui_sampling_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "sample" | "createMessage" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let operation_id = ctx
                .param_str("operationId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("sample-{}", now_millis()));
            let request = ctx
                .arg(0)
                .and_then(|v| v.get("request"))
                .cloned()
                .or_else(|| ctx.arg(0).cloned())
                .ok_or_else(|| RpcError::invalid_params("missing sampling request"))?;
            let kernel = ctx
                .bridge
                .ensure_kernel()
                .map_err(RpcError::internal)?
                .ok_or_else(|| RpcError::internal("kernel unavailable for sampling"))?;
            PluginUiBridge::new(kernel)
                .sample(&scope, &instance, &operation_id, &request)
                .map_err(RpcError::internal)
        }
        "cancelSampling" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let operation_id = ctx
                .param_str("operationId")
                .ok_or_else(|| RpcError::invalid_params("missing operationId"))?;
            let cancelled = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                PluginUiBridge::new(kernel)
                    .cancel_sampling(&scope, &instance, operation_id)
                    .unwrap_or(false)
            } else {
                false
            };
            Ok(json!({ "cancelled": cancelled }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported plugin-ui-sampling method: {method}"
        ))),
    }
}

fn app_tools_scope_key(ctx: &RpcContext<'_>) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        ctx.param_str("sessionId").unwrap_or_default(),
        ctx.param_str("pluginId").unwrap_or_default(),
        ctx.param_str("scopeId").unwrap_or_default(),
        ctx.param_u64("generation").unwrap_or(0),
    )
}

fn dispatch_plugin_ui_app_tools_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "registerAppTools" | "registerTools" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let scope_id = ctx.param_str("scopeId").unwrap_or("default").to_owned();
            let generation = ctx.param_u64("generation").unwrap_or(1);
            let tools = ctx
                .arg(0)
                .and_then(|v| v.get("tools"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let exposed = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                PluginUiBridge::new(kernel)
                    .register_app_tools(&scope, &instance, &scope_id, generation, &tools)
                    .map_err(RpcError::internal)?
            } else {
                tools
                    .iter()
                    .filter_map(|t| {
                        let name = t.get("name")?.as_str()?;
                        let prefix = scope.plugin_id.replace(['@', '-', '.'], "_");
                        Some(json!({
                            "name": name,
                            "modelName": format!("{prefix}_{name}"),
                        }))
                    })
                    .collect()
            };
            let key = app_tools_scope_key(ctx);
            sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .app_tools
                .insert(key, exposed.clone());
            Ok(json!({ "tools": exposed }))
        }
        "unregisterAppTools" => {
            let key = app_tools_scope_key(ctx);
            let local_removed = sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .app_tools
                .remove(&key)
                .map(|v| v.len() as u64)
                .unwrap_or(0);
            if let Ok(scope) = parse_plugin_ui_scope(ctx)
                && let Ok(instance) = parse_plugin_ui_instance(ctx)
                && let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
            {
                let scope_id = ctx.param_str("scopeId").unwrap_or("default");
                let generation = ctx.param_u64("generation").unwrap_or(1);
                let removed = PluginUiBridge::new(kernel)
                    .unregister_app_tools(&scope, &instance, scope_id, generation)
                    .unwrap_or(local_removed);
                return Ok(json!({ "removed": removed }));
            }
            Ok(json!({ "removed": local_removed }))
        }
        "claimAppToolCall" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let scope_id = ctx
                .param_str("scopeId")
                .ok_or_else(|| RpcError::invalid_params("missing scopeId"))?;
            let generation = ctx.param_u64("generation").unwrap_or(1);
            let call_id = ctx
                .param_str("callId")
                .ok_or_else(|| RpcError::invalid_params("missing callId"))?;
            let accepted = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                PluginUiBridge::new(kernel)
                    .claim_app_tool_call(&scope, &instance, scope_id, generation, call_id)
                    .map_err(RpcError::internal)?
            } else {
                false
            };
            Ok(json!({ "accepted": accepted }))
        }
        "resolveAppToolCall" => {
            let scope = parse_plugin_ui_scope(ctx)?;
            let instance = parse_plugin_ui_instance(ctx)?;
            let scope_id = ctx
                .param_str("scopeId")
                .ok_or_else(|| RpcError::invalid_params("missing scopeId"))?;
            let generation = ctx.param_u64("generation").unwrap_or(1);
            let call_id = ctx
                .param_str("callId")
                .ok_or_else(|| RpcError::invalid_params("missing callId"))?;
            let result = ctx.arg(0).and_then(|v| v.get("result"));
            let error = ctx
                .arg(0)
                .and_then(|v| v.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str);
            let accepted = if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel() {
                PluginUiBridge::new(kernel)
                    .resolve_app_tool_call(
                        &scope, &instance, scope_id, generation, call_id, result, error,
                    )
                    .map_err(RpcError::internal)?
            } else {
                false
            };
            Ok(json!({ "accepted": accepted }))
        }
        "listTools" => {
            let key = app_tools_scope_key(ctx);
            let guard = sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let tools = guard
                .app_tools
                .get(&key)
                .cloned()
                .unwrap_or_else(|| guard.app_tools.values().flatten().cloned().collect());
            Ok(json!({ "tools": tools }))
        }
        "callTool" => dispatch_plugin_ui_bridge_service(ctx, "callTool"),
        _ => Err(RpcError::invalid_params(format!(
            "unsupported plugin-ui-app-tools method: {method}"
        ))),
    }
}

// ── 4. App Control Navigation ──────────────────────────────────────────────

fn dispatch_app_control_navigation_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "settleOpenSession" => {
            let request_id = ctx
                .param_str("requestId")
                .ok_or_else(|| RpcError::invalid_params("missing requestId"))?
                .to_owned();
            let ui_target = ctx.param_str("uiTarget").map(str::to_owned);
            let reason = ctx.param_str("reason").map(str::to_owned);
            let mut store = app_control_nav_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // 幂等：迟到或重复回执不得覆盖已结算结果
            if !store.settled.contains_key(&request_id) {
                store.pending.remove(&request_id);
                let settlement = json!({
                    "requestId": request_id,
                    "status": if ui_target.is_some() { "opened" } else { "unavailable" },
                    "uiTarget": ui_target.unwrap_or_else(|| UI_TARGET.to_owned()),
                    "reason": reason,
                    "settledAt": now_millis(),
                });
                store.settled.insert(request_id, settlement.clone());
                store.history.push(settlement);
                if store.history.len() > APP_CONTROL_HISTORY_LIMIT {
                    let overflow = store.history.len() - APP_CONTROL_HISTORY_LIMIT;
                    store.history.drain(0..overflow);
                }
            }
            Ok(Value::Null)
        }
        "openSession" | "navigate" => {
            let ws = ctx.workspace_path();
            let session_id = ctx
                .param_str("sessionId")
                .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?
                .to_owned();
            let request_id = ctx
                .param_str("requestId")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("nav-{}", now_millis()));
            let index = crate::task_index::load_task_index(&ws);
            let check = app_control::open_session_check(&index, &session_id);
            if matches!(check, Ok(app_control::OpenSessionCheck::Archived)) {
                return Ok(json!({
                    "status": "unavailable",
                    "reason": "session is archived",
                }));
            }
            let mut event = json!({
                "requestId": request_id,
                "sessionId": session_id,
                "workspacePath": ws.to_string_lossy(),
            });
            if let Some(obj) = event.as_object_mut() {
                if let Some(id) = ctx.param_str("workspaceIdentity") {
                    obj.insert("workspaceIdentity".to_owned(), json!(id));
                }
                if let Some(src) = ctx.param_str("sourceServerId") {
                    obj.insert("sourceServerId".to_owned(), json!(src));
                }
                if let Some(pid) = ctx.param_str("projectId") {
                    obj.insert("projectId".to_owned(), json!(pid));
                }
            }
            app_control_nav_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending
                .insert(request_id.clone(), event.clone());
            ctx.bridge.push_service_event(
                "app-control-navigation",
                "onDidOpenSession",
                event,
                None,
            );
            Ok(json!({
                "status": "opened",
                "requestId": request_id,
                "uiTarget": UI_TARGET,
            }))
        }
        "listPending" | "getPending" | "getHistory" | "getState" => {
            let store = app_control_nav_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let pending: Vec<Value> = store.pending.values().cloned().collect();
            Ok(json!({
                "pending": pending,
                "history": store.history,
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported app-control-navigation method: {method}"
        ))),
    }
}

// ── 5. Project Sync ────────────────────────────────────────────────────────

fn resolve_project_sync_origin() -> String {
    if let Ok(origin) = std::env::var("NIBI_PROJECT_SYNC_ORIGIN") {
        let trimmed = origin.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_end_matches('/').to_owned();
        }
    }
    if let Some(origin) = crate::settings::raw_json().and_then(|v| {
        v.get("projectSyncOrigin")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }) {
        return origin.trim_end_matches('/').to_owned();
    }
    project_sync::default_origin().to_owned()
}

fn conflict_detail_json(detail: &MergeConflictDetail) -> Value {
    json!({
        "path": detail.path,
        "reason": detail.reason,
        "baseSha": detail.base_sha,
        "headSha": detail.head_sha,
        "localSha": detail.local_sha,
    })
}

fn project_summary_json(summary: &ProjectSummary) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_owned(), json!(summary.id));
    obj.insert("name".to_owned(), json!(summary.name));
    obj.insert("role".to_owned(), json!(summary.role));
    obj.insert("headVersion".to_owned(), json!(summary.head_version));
    if let Some(members) = summary.members {
        obj.insert("members".to_owned(), json!(members));
    }
    if let Some(kind) = &summary.head_kind {
        obj.insert("headKind".to_owned(), json!(kind));
    }
    if !summary.head_conflicts.is_empty() {
        obj.insert(
            "headConflicts".to_owned(),
            Value::Array(
                summary
                    .head_conflicts
                    .iter()
                    .map(conflict_detail_json)
                    .collect(),
            ),
        );
    }
    Value::Object(obj)
}

fn project_status_json(status: &ProjectStatus) -> Value {
    json!({
        "project": project_summary_json(&status.project),
        "headVersion": status.head_version,
        "headKind": status.head_kind,
        "headConflicts": status
            .head_conflicts
            .iter()
            .map(conflict_detail_json)
            .collect::<Vec<_>>(),
        "members": status.members,
    })
}

fn version_file_set_json(version: &VersionFileSet) -> Value {
    json!({
        "revision": version.revision,
        "files": version.files,
        "deleted": version.deleted,
        "message": version.message,
        "parents": version.parents,
        "kind": version.kind,
        "conflicts": version
            .conflicts
            .iter()
            .map(conflict_detail_json)
            .collect::<Vec<_>>(),
    })
}

fn upload_outcome_json(outcome: &UploadOutcome) -> Value {
    match outcome {
        UploadOutcome::Committed {
            revision,
            uploaded_objects,
            reused_objects,
        } => json!({
            "kind": "committed",
            "revision": revision,
            "uploadedObjects": uploaded_objects,
            "reusedObjects": reused_objects,
        }),
        UploadOutcome::Merged {
            revision,
            base_version,
            parents,
            merged_paths,
            taken_remote_paths,
            taken_local_paths,
            pulled,
            pull_error,
        } => json!({
            "kind": "merged",
            "revision": revision,
            "baseVersion": base_version,
            "parents": parents,
            "mergedPaths": merged_paths,
            "takenRemotePaths": taken_remote_paths,
            "takenLocalPaths": taken_local_paths,
            "pulled": pulled,
            "pullError": pull_error,
        }),
        UploadOutcome::UpToDate {
            head_version,
            pulled,
            pull_error,
        } => json!({
            "kind": "up_to_date",
            "headVersion": head_version,
            "pulled": pulled,
            "pullError": pull_error,
        }),
        UploadOutcome::Conflict {
            head_version,
            draft_revision,
            conflicting_paths,
            conflicts,
            message,
        } => json!({
            "kind": "conflict",
            "headVersion": head_version,
            "draftRevision": draft_revision,
            "conflictingPaths": conflicting_paths,
            "conflicts": conflicts.iter().map(conflict_detail_json).collect::<Vec<_>>(),
            "message": message,
        }),
    }
}

fn pull_result_json(result: &PullResult) -> Value {
    json!({
        "revision": result.revision,
        "written": result.written,
        "removed": result.removed,
        "backupDir": result.backup_dir.as_ref().map(|p| p.to_string_lossy().into_owned()),
    })
}

fn resolve_conflict_result_json(result: &ResolveConflictResult) -> Value {
    json!({
        "kind": result.kind,
        "revision": result.revision,
        "resolved": result.resolved,
        "conflictsRemaining": result
            .conflicts_remaining
            .iter()
            .map(conflict_detail_json)
            .collect::<Vec<_>>(),
        "pulled": result.pulled,
        "pullError": result.pull_error,
    })
}

fn parse_conflict_choices(value: Option<&Value>) -> Result<BTreeMap<String, String>, RpcError> {
    let obj = value
        .and_then(Value::as_object)
        .ok_or_else(|| RpcError::invalid_params("missing conflict choices object"))?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        let choice = v
            .as_str()
            .ok_or_else(|| RpcError::invalid_params(format!("invalid choice for {k}")))?;
        out.insert(k.clone(), choice.to_owned());
    }
    Ok(out)
}

fn dispatch_project_sync_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let origin = resolve_project_sync_origin();
    let ws = ctx.workspace_path();
    match method {
        "listProjects" => {
            let Ok(token) = project_sync::load_access_token() else {
                if let Some(manifest) = project_sync::read_project_manifest(&ws) {
                    return Ok(json!([{
                        "id": manifest.project_id,
                        "name": ws
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| manifest.project_id.clone()),
                        "role": "owner",
                        "headVersion": manifest.base_version,
                    }]));
                }
                return Ok(json!([]));
            };
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let projects = client.list_projects().map_err(RpcError::internal)?;
            Ok(Value::Array(
                projects.iter().map(project_summary_json).collect(),
            ))
        }
        "createProject" => {
            let name = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("name"))
                .ok_or_else(|| RpcError::invalid_params("missing project name"))?;
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let (project, invite_code) = client.create_project(name).map_err(RpcError::internal)?;
            Ok(json!({
                "project": project_summary_json(&project),
                "inviteCode": invite_code,
            }))
        }
        "joinProject" => {
            let invite_code = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("inviteCode"))
                .ok_or_else(|| RpcError::invalid_params("missing inviteCode"))?;
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let project = client
                .join_project(invite_code)
                .map_err(RpcError::internal)?;
            Ok(project_summary_json(&project))
        }
        "init" => {
            let project_id = ctx
                .param_str("projectId")
                .or_else(|| ctx.arg_str(0))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("proj-{}", now_millis()));
            let (files, _) =
                project_sync::collect_workspace_files(&ws).map_err(RpcError::internal)?;
            let manifest = project_sync::ProjectManifest {
                project_id: project_id.clone(),
                server_url: origin,
                base_version: 0,
                base_files: files,
                updated_at: Some(extensions::now_iso()),
            };
            project_sync::write_project_manifest(&ws, &manifest).map_err(RpcError::internal)?;
            Ok(json!({
                "projectId": project_id,
                "baseVersion": 0,
            }))
        }
        "projectStatus" | "getStatus" => {
            let project_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("projectId"))
                .map(str::to_owned)
                .or_else(|| project_sync::read_project_manifest(&ws).map(|m| m.project_id));
            if let Some(pid) = project_id
                && let Ok(token) = project_sync::load_access_token()
            {
                let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
                let client = ProjectSyncClient::with_server_url(&transport, &origin);
                let status = client.project_status(&pid).map_err(RpcError::internal)?;
                return Ok(project_status_json(&status));
            }
            if let Some(manifest) = project_sync::read_project_manifest(&ws) {
                return Ok(json!({
                    "project": {
                        "id": manifest.project_id,
                        "name": ws
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| manifest.project_id.clone()),
                        "role": "owner",
                        "headVersion": manifest.base_version,
                    },
                    "headVersion": manifest.base_version,
                    "members": [],
                }));
            }
            Err(RpcError::invalid_params("project not initialized"))
        }
        "getVersion" => {
            let project_id = ctx
                .arg_str(0)
                .or_else(|| ctx.param_str("projectId"))
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let revision = ctx
                .arg(1)
                .and_then(Value::as_u64)
                .or_else(|| ctx.param_u64("revision"))
                .ok_or_else(|| RpcError::invalid_params("missing revision"))?;
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let version = client
                .get_version(project_id, revision)
                .map_err(RpcError::internal)?;
            Ok(version_file_set_json(&version))
        }
        "upload" | "push" => {
            let workspace_path = ctx
                .arg_str(0)
                .filter(|_| ctx.arg_str(1).is_some())
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let project_id = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("projectId"))
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let message = ctx
                .arg_str(2)
                .or_else(|| ctx.param_str("message"))
                .unwrap_or("");
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let outcome = client
                .upload(&workspace_path, project_id, message)
                .map_err(RpcError::internal)?;
            Ok(upload_outcome_json(&outcome))
        }
        "pull" => {
            let workspace_path = ctx
                .arg_str(0)
                .filter(|_| ctx.arg_str(1).is_some())
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let project_id = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("projectId"))
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let res = client
                .pull(&workspace_path, project_id)
                .map_err(RpcError::internal)?;
            Ok(pull_result_json(&res))
        }
        "resolveConflicts" | "resolveConflict" => {
            let workspace_path = ctx
                .arg_str(0)
                .filter(|_| ctx.arg_str(1).is_some())
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.clone());
            let project_id = ctx
                .arg_str(1)
                .or_else(|| ctx.param_str("projectId"))
                .ok_or_else(|| RpcError::invalid_params("missing projectId"))?;
            let revision = ctx
                .arg(2)
                .and_then(Value::as_u64)
                .or_else(|| ctx.param_u64("revision"))
                .ok_or_else(|| RpcError::invalid_params("missing revision"))?;
            let choices = parse_conflict_choices(
                ctx.arg(3)
                    .or_else(|| ctx.arg(0).and_then(|v| v.get("choices"))),
            )?;
            let token = project_sync::load_access_token().map_err(RpcError::internal)?;
            let transport = HttpProjectTransport::new(&ReqwestTransport, &origin, token);
            let client = ProjectSyncClient::with_server_url(&transport, &origin);
            let res = client
                .resolve_conflicts(&workspace_path, project_id, revision, &choices)
                .map_err(RpcError::internal)?;
            Ok(resolve_conflict_result_json(&res))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported project-sync method: {method}"
        ))),
    }
}

// ── 6. Unified Data-Sync Mixin + skill-sync / mcp-sync / plugin-sync ───────

fn is_data_sync_mixin_method(method: &str) -> bool {
    matches!(
        method,
        "listSyncItems"
            | "getSyncContentHashes"
            | "checkSyncWriteAccess"
            | "exportSyncItems"
            | "importSyncItems"
    )
}

fn sync_category_target_dir(paths: &ExtensionPaths, category: SyncCategory) -> PathBuf {
    match category {
        SyncCategory::Skills => paths
            .user_skills_roots()
            .into_iter()
            .next()
            .unwrap_or_else(|| paths.home().join(".nibi").join("skills")),
        SyncCategory::Commands => paths
            .user_commands_roots()
            .into_iter()
            .next()
            .unwrap_or_else(|| paths.home().join(".nibi").join("commands")),
        SyncCategory::Subagents => paths.user_agents_root(),
        SyncCategory::Plugins => paths.home().join(".nibi").join("plugins"),
        SyncCategory::Mcp | SyncCategory::Hooks => paths
            .user_config_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| paths.storage_root().join("cli")),
    }
}

fn probe_write_access(dir: &Path) -> Value {
    let dir_str = dir.to_string_lossy().into_owned();
    if let Err(error) = fs::create_dir_all(dir) {
        return json!({ "ok": false, "path": dir_str, "error": error.to_string() });
    }
    let marker = dir.join(format!(".nibi-write-probe-{}", extensions::unique_stamp()));
    match fs::write(&marker, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&marker);
            json!({ "ok": true, "path": dir_str })
        }
        Err(error) => json!({ "ok": false, "path": dir_str, "error": error.to_string() }),
    }
}

type GroupedZipEntries = BTreeMap<String, BTreeMap<String, Vec<u8>>>;

fn pack_items_zip_bytes(items: &[SyncItem]) -> Result<Vec<u8>, String> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for item in items {
            let prefix = item
                .meta
                .get("directoryName")
                .and_then(Value::as_str)
                .unwrap_or(&item.key);
            for (rel, bytes) in &item.files {
                let entry_name = format!("{prefix}/{rel}");
                writer
                    .start_file(&entry_name, options)
                    .map_err(|error| format!("zip entry start failed: {error}"))?;
                writer
                    .write_all(bytes)
                    .map_err(|error| format!("zip entry write failed: {error}"))?;
            }
        }
        writer
            .finish()
            .map_err(|error| format!("zip finish failed: {error}"))?;
    }
    Ok(cursor.into_inner())
}

fn unpack_zip_entries_by_prefix(bytes: &[u8]) -> Result<GroupedZipEntries, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("invalid zip archive: {error}"))?;
    let mut grouped: GroupedZipEntries = BTreeMap::new();
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|error| format!("zip read failed: {error}"))?;
        let name = entry
            .name()
            .map_err(|error| format!("zip name invalid: {error}"))?
            .replace('\\', "/");
        if entry.is_dir() || name.contains("..") {
            continue;
        }
        let Some((prefix, rel)) = name.split_once('/') else {
            continue;
        };
        if !is_safe_segment(prefix) || rel.is_empty() {
            continue;
        }
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|error| format!("zip entry read failed: {error}"))?;
        grouped
            .entry(prefix.to_owned())
            .or_default()
            .insert(rel.to_owned(), buf);
    }
    Ok(grouped)
}

fn dispatch_data_sync_mixin(
    ctx: &RpcContext<'_>,
    category: SyncCategory,
    method: &str,
) -> RpcResult {
    let paths = resolve_ext_paths(ctx)?;
    match method {
        "listSyncItems" => {
            let items = data_sync::export_items(&paths, category).map_err(RpcError::internal)?;
            let mapped: Vec<Value> = items
                .into_iter()
                .map(|item| {
                    let mut obj = Map::new();
                    obj.insert("key".to_owned(), json!(item.key));
                    obj.insert("name".to_owned(), json!(item.name));
                    obj.insert("enabled".to_owned(), json!(item.enabled));
                    obj.insert("contentHash".to_owned(), json!(item.hash));
                    if !item.files.is_empty() {
                        let total_bytes: usize = item.files.values().map(Vec::len).sum();
                        obj.insert(
                            "signature".to_owned(),
                            json!({
                                "fileCount": item.files.len(),
                                "totalBytes": total_bytes,
                            }),
                        );
                    }
                    if let Some(dir) = item.meta.get("directoryName").and_then(Value::as_str) {
                        obj.insert("directoryName".to_owned(), json!(dir));
                    }
                    Value::Object(obj)
                })
                .collect();
            Ok(json!({
                "items": mapped,
                "homeDir": paths.home().to_string_lossy(),
            }))
        }
        "getSyncContentHashes" => {
            let keys: BTreeSet<String> =
                extract_string_list(ctx.arg(0).and_then(|v| v.get("keys")))
                    .into_iter()
                    .collect();
            let items = data_sync::export_items(&paths, category).map_err(RpcError::internal)?;
            let mut hashes = Map::new();
            for item in items {
                if keys.is_empty() || keys.contains(&item.key) {
                    hashes.insert(item.key, Value::String(item.hash));
                }
            }
            Ok(json!({ "hashes": Value::Object(hashes) }))
        }
        "checkSyncWriteAccess" => {
            let dir = sync_category_target_dir(&paths, category);
            Ok(probe_write_access(&dir))
        }
        "exportSyncItems" => {
            let keys: BTreeSet<String> =
                extract_string_list(ctx.arg(0).and_then(|v| v.get("keys")))
                    .into_iter()
                    .collect();
            let items: Vec<SyncItem> = data_sync::export_items(&paths, category)
                .map_err(RpcError::internal)?
                .into_iter()
                .filter(|item| keys.is_empty() || keys.contains(&item.key))
                .collect();
            let home_dir = paths.home().to_string_lossy().into_owned();
            match category {
                SyncCategory::Skills | SyncCategory::Plugins => {
                    let archive = pack_items_zip_bytes(&items).map_err(RpcError::internal)?;
                    let list: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            let mut obj = json!({
                                "key": item.key,
                                "name": item.name,
                                "directoryName": item
                                    .meta
                                    .get("directoryName")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&item.key),
                                "enabled": item.enabled,
                            });
                            if let Some(pid) = item.meta.get("pluginId").and_then(Value::as_str)
                                && let Some(map) = obj.as_object_mut()
                            {
                                map.insert("pluginId".to_owned(), json!(pid));
                            }
                            obj
                        })
                        .collect();
                    Ok(json!({
                        "archive": archive,
                        "sourceHomeDir": home_dir,
                        "items": list,
                    }))
                }
                SyncCategory::Commands => {
                    let list: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            let rel = item
                                .meta
                                .get("relativePath")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let bytes = item.files.get(rel).cloned().unwrap_or_default();
                            json!({
                                "key": item.key,
                                "name": item.name,
                                "relativePath": rel,
                                "content": bytes,
                                "enabled": item.enabled,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "sourceHomeDir": home_dir,
                        "items": list,
                    }))
                }
                SyncCategory::Subagents => {
                    let list: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            let fname = item
                                .meta
                                .get("fileName")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let bytes = item.files.get(fname).cloned().unwrap_or_default();
                            json!({
                                "key": item.key,
                                "name": item.name,
                                "fileName": fname,
                                "content": bytes,
                                "enabled": item.enabled,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "sourceHomeDir": home_dir,
                        "items": list,
                        "builtInModelOverrides": [],
                    }))
                }
                SyncCategory::Hooks => {
                    let list: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            json!({
                                "key": item.key,
                                "event": item.meta.get("event").cloned().unwrap_or(Value::Null),
                                "matcher": item.meta.get("matcher").cloned().unwrap_or(Value::Null),
                                "definition": item
                                    .meta
                                    .get("definition")
                                    .cloned()
                                    .unwrap_or_else(|| json!({})),
                            })
                        })
                        .collect();
                    Ok(json!({
                        "sourceHomeDir": home_dir,
                        "rootEnabled": true,
                        "items": list,
                    }))
                }
                SyncCategory::Mcp => {
                    let list: Vec<Value> = items
                        .iter()
                        .map(|item| {
                            json!({
                                "key": item.key,
                                "name": item.name,
                                "enabled": item.enabled,
                                "config": item
                                    .meta
                                    .get("config")
                                    .cloned()
                                    .unwrap_or_else(|| json!({})),
                            })
                        })
                        .collect();
                    Ok(json!({
                        "sourceHomeDir": home_dir,
                        "items": list,
                    }))
                }
            }
        }
        "importSyncItems" => {
            let payload = ctx
                .arg(0)
                .and_then(|v| v.get("payload"))
                .ok_or_else(|| RpcError::invalid_params("missing payload"))?;
            let req_items = ctx
                .arg(0)
                .and_then(|v| v.get("items"))
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::invalid_params("missing items array"))?;
            let archive_files = payload
                .get("archive")
                .and_then(|v| decode_wire_bytes(v).ok())
                .and_then(|bytes| unpack_zip_entries_by_prefix(&bytes).ok())
                .unwrap_or_default();
            let payload_items = payload
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            let mut results = Vec::new();
            for req in req_items {
                let Some(key) = req.get("key").and_then(Value::as_str) else {
                    continue;
                };
                let mode = match req.get("mode").and_then(Value::as_str) {
                    Some("overwrite") => DataSyncImportMode::Overwrite,
                    _ => DataSyncImportMode::CreateOnly,
                };
                let expected_hash = req.get("expectedTargetHash").and_then(Value::as_str);
                let Some(src) = payload_items
                    .iter()
                    .find(|p| p.get("key").and_then(Value::as_str) == Some(key))
                else {
                    results.push(json!({
                        "key": key,
                        "status": "skipped",
                        "error": "item missing from payload",
                    }));
                    continue;
                };
                let existing = data_sync::current_item_hash(&paths, category, key)
                    .map_err(RpcError::internal)?;
                match (existing.as_deref(), mode) {
                    (Some(_), DataSyncImportMode::CreateOnly) => {
                        results.push(json!({ "key": key, "status": "skipped" }));
                        continue;
                    }
                    (Some(cur), DataSyncImportMode::Overwrite)
                        if expected_hash.is_some_and(|exp| exp != cur) =>
                    {
                        results.push(json!({
                            "key": key,
                            "status": "conflict",
                            "error": "target item changed before overwrite",
                        }));
                        continue;
                    }
                    _ => {}
                }
                let sync_item = build_sync_item_from_payload(category, src, &archive_files);
                match sync_item.and_then(|item| {
                    data_sync::apply_item(&paths, category, &item, existing.is_some())
                }) {
                    Ok(()) => {
                        let status = if existing.is_some() {
                            "updated"
                        } else {
                            "created"
                        };
                        results.push(json!({ "key": key, "status": status }));
                    }
                    Err(error) => {
                        results.push(json!({
                            "key": key,
                            "status": "failed",
                            "error": error,
                        }));
                    }
                }
            }
            Ok(json!({ "results": results }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported data-sync method: {method}"
        ))),
    }
}

fn build_sync_item_from_payload(
    category: SyncCategory,
    src: &Value,
    archive_files: &BTreeMap<String, BTreeMap<String, Vec<u8>>>,
) -> Result<SyncItem, String> {
    let key = src
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing key".to_owned())?
        .to_owned();
    let name = src
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&key)
        .to_owned();
    let enabled = src.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let mut files = BTreeMap::new();
    let meta = match category {
        SyncCategory::Skills | SyncCategory::Plugins => {
            let dir_name = src
                .get("directoryName")
                .and_then(Value::as_str)
                .unwrap_or(&key)
                .to_owned();
            if let Some(found) = archive_files.get(&dir_name) {
                files = found.clone();
            }
            let mut m = json!({ "directoryName": dir_name });
            if let Some(pid) = src.get("pluginId").and_then(Value::as_str) {
                m["pluginId"] = json!(pid);
            }
            m
        }
        SyncCategory::Commands => {
            let rel = src
                .get("relativePath")
                .and_then(Value::as_str)
                .ok_or_else(|| "command missing relativePath".to_owned())?;
            let content = src
                .get("content")
                .ok_or_else(|| "command missing content".to_owned())?;
            files.insert(rel.to_owned(), decode_wire_bytes(content)?);
            json!({ "relativePath": rel })
        }
        SyncCategory::Subagents => {
            let fname = src
                .get("fileName")
                .and_then(Value::as_str)
                .ok_or_else(|| "subagent missing fileName".to_owned())?;
            let content = src
                .get("content")
                .ok_or_else(|| "subagent missing content".to_owned())?;
            files.insert(fname.to_owned(), decode_wire_bytes(content)?);
            json!({ "fileName": fname })
        }
        SyncCategory::Mcp => {
            json!({ "config": src.get("config").cloned().unwrap_or_else(|| json!({})) })
        }
        SyncCategory::Hooks => json!({
            "event": src.get("event").cloned().unwrap_or(Value::Null),
            "matcher": src.get("matcher").cloned().unwrap_or(json!("")),
            "definition": src.get("definition").cloned().unwrap_or_else(|| json!({})),
        }),
    };
    let hash = data_sync::item_hash(&meta, &files);
    Ok(SyncItem {
        key,
        name,
        enabled,
        hash,
        meta,
        files,
    })
}

fn dispatch_skill_sync_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Skills, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    match method {
        "listLocalUserSkillCandidates" => {
            let items = data_sync::export_items(&paths, SyncCategory::Skills)
                .map_err(RpcError::internal)?;
            let candidates: Vec<Value> = items
                .into_iter()
                .map(|item| {
                    let bytes: usize = item.files.values().map(Vec::len).sum();
                    json!({
                        "id": item.key,
                        "name": item.name,
                        "directoryName": item
                            .meta
                            .get("directoryName")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                        "enabled": item.enabled,
                        "bytes": bytes,
                    })
                })
                .collect();
            Ok(json!({
                "candidates": candidates,
                "maxArchiveBytes": 20 * 1024 * 1024,
            }))
        }
        "listRemoteUserSkillStatuses" => {
            let existing = data_sync::export_items(&paths, SyncCategory::Skills)
                .map_err(RpcError::internal)?;
            let dir_names = extract_string_list(ctx.arg(0).and_then(|v| v.get("directoryNames")));
            let statuses: Vec<Value> = dir_names
                .into_iter()
                .map(|dir| {
                    let exists = existing.iter().any(|item| {
                        item.meta.get("directoryName").and_then(Value::as_str) == Some(dir.as_str())
                    });
                    json!({
                        "directoryName": dir,
                        "exists": exists,
                    })
                })
                .collect();
            Ok(json!({ "statuses": statuses }))
        }
        "exportSkillsArchive" => {
            let ids: BTreeSet<String> =
                extract_string_list(ctx.arg(0).and_then(|v| v.get("skillIds")))
                    .into_iter()
                    .map(|s| s.to_lowercase())
                    .collect();
            let items: Vec<SyncItem> = data_sync::export_items(&paths, SyncCategory::Skills)
                .map_err(RpcError::internal)?
                .into_iter()
                .filter(|item| ids.is_empty() || ids.contains(&item.key))
                .collect();
            let archive = pack_items_zip_bytes(&items).map_err(RpcError::internal)?;
            let skills: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "id": item.key,
                        "name": item.name,
                        "directoryName": item
                            .meta
                            .get("directoryName")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                    })
                })
                .collect();
            Ok(json!({
                "archive": archive,
                "archiveBytes": archive.len(),
                "skills": skills,
            }))
        }
        "checkRemoteUserSkillWriteAccess" => {
            dispatch_data_sync_mixin(ctx, SyncCategory::Skills, "checkSyncWriteAccess")
        }
        "importSkillsArchive" => {
            let raw = ctx
                .arg(0)
                .and_then(|v| v.get("archive"))
                .ok_or_else(|| RpcError::invalid_params("missing archive"))?;
            let bytes = decode_wire_bytes(raw).map_err(RpcError::invalid_params)?;
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let grouped = unpack_zip_entries_by_prefix(&bytes).map_err(RpcError::internal)?;
            let mut results = Vec::new();
            for (dir_name, files) in grouped {
                let key = dir_name.to_lowercase();
                let existing = data_sync::current_item_hash(&paths, SyncCategory::Skills, &key)
                    .map_err(RpcError::internal)?;
                if existing.is_some() && !overwrite {
                    results.push(json!({ "directoryName": dir_name, "status": "skipped" }));
                    continue;
                }
                let meta = json!({ "directoryName": dir_name });
                let hash = data_sync::item_hash(&meta, &files);
                let item = SyncItem {
                    key,
                    name: dir_name.clone(),
                    enabled: true,
                    hash,
                    meta,
                    files,
                };
                match data_sync::apply_item(&paths, SyncCategory::Skills, &item, existing.is_some())
                {
                    Ok(()) => {
                        results.push(json!({ "directoryName": dir_name, "status": "imported" }))
                    }
                    Err(error) => results.push(json!({
                        "directoryName": dir_name,
                        "status": "failed",
                        "error": error,
                    })),
                }
            }
            Ok(json!({ "results": results }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported skill-sync method: {method}"
        ))),
    }
}

fn dispatch_mcp_sync_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Mcp, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    let ws = resolve_workspace_dir(ctx);

    match method {
        "loadMcpFromUserDirectory" => {
            let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let servers: Vec<Value> = snap
                .mcp_servers
                .iter()
                .map(|srv| {
                    let mut obj = Map::new();
                    obj.insert("name".to_owned(), json!(srv.name));
                    obj.insert("scope".to_owned(), json!(scope_str(srv.scope)));
                    obj.insert("config".to_owned(), srv.config.clone());
                    obj.insert("enabled".to_owned(), json!(srv.enabled));
                    obj.insert("source".to_owned(), json!(srv.source));
                    obj.insert("path".to_owned(), json!(srv.path.to_string_lossy()));
                    if let Some(trust) = &srv.trust {
                        obj.insert(
                            "trust".to_owned(),
                            json!({
                                "declarationDigest": trust.declaration_digest,
                                "trusted": trust.trusted,
                                "declarationChanged": trust.declaration_changed,
                                "reviewable": trust.reviewable,
                                "storeCorrupt": trust.store_corrupt,
                                "transport": trust.transport,
                                "display": trust.display,
                            }),
                        );
                    }
                    Value::Object(obj)
                })
                .collect();
            Ok(json!({
                "servers": servers,
                "path": paths.user_config_path().to_string_lossy(),
                "trustStoreCorrupt": false,
            }))
        }
        "saveMcpToUserDirectory" => {
            let scope = parse_scope(ctx.param_str("scope"));
            if let Some(servers_map) = ctx
                .arg(0)
                .and_then(|v| v.get("servers"))
                .and_then(Value::as_object)
            {
                let mut config = read_json_object_or_empty(&paths.user_config_path())
                    .map_err(RpcError::internal)?;
                let mcp = config
                    .entry("mcp".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !mcp.is_object() {
                    *mcp = Value::Object(Map::new());
                }
                if let Some(mcp_obj) = mcp.as_object_mut() {
                    mcp_obj.insert("servers".to_owned(), Value::Object(servers_map.clone()));
                }
                write_json_atomic(&paths.user_config_path(), &Value::Object(config))
                    .map_err(RpcError::internal)?;
                return Ok(Value::Null);
            }
            if let Some(name) = ctx.param_str("name") {
                if ctx.param_bool("delete").unwrap_or(false) {
                    extensions::delete_mcp_server(&paths, scope, name)
                        .map_err(RpcError::internal)?;
                } else if let Some(cfg) = ctx.arg(0).and_then(|v| v.get("config")) {
                    let orig = ctx.param_str("originalName").or(Some(name));
                    extensions::upsert_mcp_server(&paths, scope, orig, name, cfg)
                        .map_err(RpcError::internal)?;
                } else if let Some(enabled) = ctx.param_bool("enabled") {
                    extensions::set_mcp_enabled(&paths, scope, name, enabled)
                        .map_err(RpcError::internal)?;
                }
            }
            Ok(Value::Null)
        }
        "decideWorkspaceMcpTrust" => {
            let name = ctx
                .param_str("name")
                .or_else(|| ctx.param_str("serverName"))
                .ok_or_else(|| RpcError::invalid_params("missing MCP server name"))?;
            let digest = ctx
                .param_str("declarationDigest")
                .ok_or_else(|| RpcError::invalid_params("missing declarationDigest"))?;
            let trusted = ctx
                .param_bool("trusted")
                .ok_or_else(|| RpcError::invalid_params("missing trusted boolean"))?;
            extensions::decide_workspace_mcp_trust(&paths, name, digest, trusted)
                .map_err(RpcError::internal)?;
            Ok(json!({
                "accepted": true,
                "name": name,
                "trusted": trusted,
                "declarationDigest": digest,
            }))
        }
        "listWorkspaceMcpServerStatuses" => {
            let connect = ctx.param_str("mode") == Some("connect");
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(res) = kernel.mcp_list(&ws, connect)
            {
                return Ok(res);
            }
            let snap = extensions::load_snapshot(&paths, &[]).map_err(RpcError::internal)?;
            let servers: Vec<Value> = snap
                .mcp_servers
                .into_iter()
                .map(|srv| {
                    json!({
                        "name": srv.name,
                        "status": if srv.enabled { "configured" } else { "disabled" },
                        "enabled": srv.enabled,
                        "source": srv.source,
                        "tools": [],
                    })
                })
                .collect();
            Ok(json!({ "servers": servers }))
        }
        "listLocalUserMcpCandidates" => {
            let items =
                data_sync::export_items(&paths, SyncCategory::Mcp).map_err(RpcError::internal)?;
            let candidates: Vec<Value> = items
                .into_iter()
                .map(|item| {
                    json!({
                        "id": item.key,
                        "name": item.name,
                        "enabled": item.enabled,
                        "config": item.meta.get("config").cloned().unwrap_or_else(|| json!({})),
                    })
                })
                .collect();
            Ok(json!({
                "candidates": candidates,
                "localHomeDir": paths.home().to_string_lossy(),
            }))
        }
        "listRemoteUserMcpStatuses" => {
            let existing =
                data_sync::export_items(&paths, SyncCategory::Mcp).map_err(RpcError::internal)?;
            let names = extract_string_list(ctx.arg(0).and_then(|v| v.get("names")));
            let statuses: Vec<Value> = names
                .into_iter()
                .map(|name| {
                    let key = name.to_lowercase();
                    let exists = existing.iter().any(|item| item.key == key);
                    json!({ "name": name, "exists": exists })
                })
                .collect();
            Ok(json!({
                "statuses": statuses,
                "remoteHomeDir": paths.home().to_string_lossy(),
            }))
        }
        "exportMcpServers" => {
            let ids: BTreeSet<String> =
                extract_string_list(ctx.arg(0).and_then(|v| v.get("serverIds")))
                    .into_iter()
                    .map(|s| s.to_lowercase())
                    .collect();
            let servers: Vec<Value> = data_sync::export_items(&paths, SyncCategory::Mcp)
                .map_err(RpcError::internal)?
                .into_iter()
                .filter(|item| ids.is_empty() || ids.contains(&item.key))
                .map(|item| {
                    json!({
                        "id": item.key,
                        "name": item.name,
                        "enabled": item.enabled,
                        "config": item.meta.get("config").cloned().unwrap_or_else(|| json!({})),
                    })
                })
                .collect();
            Ok(json!({
                "servers": servers,
                "localHomeDir": paths.home().to_string_lossy(),
            }))
        }
        "checkRemoteUserMcpWriteAccess" => {
            dispatch_data_sync_mixin(ctx, SyncCategory::Mcp, "checkSyncWriteAccess")
        }
        "importMcpServers" => {
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let servers = ctx
                .arg(0)
                .and_then(|v| v.get("servers"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut results = Vec::new();
            for server in servers {
                let Some(name) = server.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let key = name.trim().to_lowercase();
                let existing = data_sync::current_item_hash(&paths, SyncCategory::Mcp, &key)
                    .map_err(RpcError::internal)?;
                if existing.is_some() && !overwrite {
                    results.push(json!({ "name": name, "status": "skipped" }));
                    continue;
                }
                let meta = json!({
                    "config": server.get("config").cloned().unwrap_or_else(|| json!({})),
                });
                let files = BTreeMap::new();
                let item = SyncItem {
                    key,
                    name: name.to_owned(),
                    enabled: server
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                    hash: data_sync::item_hash(&meta, &files),
                    meta,
                    files,
                };
                match data_sync::apply_item(&paths, SyncCategory::Mcp, &item, existing.is_some()) {
                    Ok(()) => results.push(json!({ "name": name, "status": "imported" })),
                    Err(error) => {
                        results.push(json!({ "name": name, "status": "failed", "error": error }))
                    }
                }
            }
            Ok(json!({ "results": results }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported mcp-sync method: {method}"
        ))),
    }
}

fn dispatch_plugin_sync_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if is_data_sync_mixin_method(method) {
        return dispatch_data_sync_mixin(ctx, SyncCategory::Plugins, method);
    }
    let paths = resolve_ext_paths(ctx)?;
    match method {
        "listLocalUserPluginCandidates" => {
            let items = data_sync::export_items(&paths, SyncCategory::Plugins)
                .map_err(RpcError::internal)?;
            let candidates: Vec<Value> = items
                .into_iter()
                .map(|item| {
                    let bytes: usize = item.files.values().map(Vec::len).sum();
                    json!({
                        "pluginId": item
                            .meta
                            .get("pluginId")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                        "name": item.name,
                        "directoryName": item
                            .meta
                            .get("directoryName")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                        "enabled": item.enabled,
                        "bytes": bytes,
                    })
                })
                .collect();
            Ok(json!({
                "candidates": candidates,
                "maxArchiveBytes": 50 * 1024 * 1024,
            }))
        }
        "listRemoteUserPluginStatuses" => {
            let existing = data_sync::export_items(&paths, SyncCategory::Plugins)
                .map_err(RpcError::internal)?;
            let requested = ctx
                .arg(0)
                .and_then(|v| v.get("plugins"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let statuses: Vec<Value> = requested
                .into_iter()
                .filter_map(|p| {
                    let plugin_id = p.get("pluginId")?.as_str()?.to_owned();
                    let dir = p.get("directoryName").and_then(Value::as_str).unwrap_or("");
                    let key = plugin_id.to_lowercase();
                    let exists = existing.iter().any(|item| item.key == key);
                    Some(json!({
                        "pluginId": plugin_id,
                        "directoryName": dir,
                        "exists": exists,
                    }))
                })
                .collect();
            Ok(json!({ "statuses": statuses }))
        }
        "exportPluginsArchive" => {
            let ids: BTreeSet<String> =
                extract_string_list(ctx.arg(0).and_then(|v| v.get("pluginIds")))
                    .into_iter()
                    .map(|s| s.to_lowercase())
                    .collect();
            let items: Vec<SyncItem> = data_sync::export_items(&paths, SyncCategory::Plugins)
                .map_err(RpcError::internal)?
                .into_iter()
                .filter(|item| ids.is_empty() || ids.contains(&item.key))
                .collect();
            let archive = pack_items_zip_bytes(&items).map_err(RpcError::internal)?;
            let plugins: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "pluginId": item
                            .meta
                            .get("pluginId")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                        "name": item.name,
                        "directoryName": item
                            .meta
                            .get("directoryName")
                            .and_then(Value::as_str)
                            .unwrap_or(&item.key),
                    })
                })
                .collect();
            Ok(json!({
                "archive": archive,
                "archiveBytes": archive.len(),
                "plugins": plugins,
            }))
        }
        "checkRemoteUserPluginWriteAccess" => {
            dispatch_data_sync_mixin(ctx, SyncCategory::Plugins, "checkSyncWriteAccess")
        }
        "importPluginsArchive" => {
            let raw = ctx
                .arg(0)
                .and_then(|v| v.get("archive"))
                .ok_or_else(|| RpcError::invalid_params("missing archive"))?;
            let bytes = decode_wire_bytes(raw).map_err(RpcError::invalid_params)?;
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let grouped = unpack_zip_entries_by_prefix(&bytes).map_err(RpcError::internal)?;
            let mut results = Vec::new();
            for (dir_name, files) in grouped {
                let plugin_id = format!("{dir_name}@inline");
                let key = plugin_id.to_lowercase();
                let existing = data_sync::current_item_hash(&paths, SyncCategory::Plugins, &key)
                    .map_err(RpcError::internal)?;
                if existing.is_some() && !overwrite {
                    results.push(json!({ "pluginId": plugin_id, "status": "skipped" }));
                    continue;
                }
                let meta = json!({
                    "pluginId": plugin_id,
                    "directoryName": dir_name,
                });
                let hash = data_sync::item_hash(&meta, &files);
                let item = SyncItem {
                    key,
                    name: dir_name.clone(),
                    enabled: true,
                    hash,
                    meta,
                    files,
                };
                match data_sync::apply_item(
                    &paths,
                    SyncCategory::Plugins,
                    &item,
                    existing.is_some(),
                ) {
                    Ok(()) => results.push(json!({ "pluginId": plugin_id, "status": "imported" })),
                    Err(error) => results.push(json!({
                        "pluginId": plugin_id,
                        "status": "failed",
                        "error": error,
                    })),
                }
            }
            Ok(json!({ "results": results }))
        }
        "exportMarketplaceSourceArchive" => {
            let marketplace_id = ctx
                .param_str("marketplaceId")
                .ok_or_else(|| RpcError::invalid_params("missing marketplaceId"))?;
            let plugin_names = extract_string_list(ctx.arg(0).and_then(|v| v.get("pluginNames")));
            let dir = paths
                .plugin_root()
                .join("marketplaces")
                .join(marketplace_id);
            let mut cursor = Cursor::new(Vec::new());
            if dir.is_dir() {
                let mut writer = zip::ZipWriter::new(&mut cursor);
                let options = SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                let mut stack = vec![(dir.clone(), String::new())];
                while let Some((cur, rel_prefix)) = stack.pop() {
                    if let Ok(entries) = fs::read_dir(&cur) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            let name = entry.file_name().to_string_lossy().into_owned();
                            let rel = if rel_prefix.is_empty() {
                                name
                            } else {
                                format!("{rel_prefix}/{name}")
                            };
                            if path.is_dir() {
                                stack.push((path, rel));
                            } else if path.is_file()
                                && let Ok(data) = fs::read(&path)
                            {
                                let _ = writer.start_file(&rel, options);
                                let _ = writer.write_all(&data);
                            }
                        }
                    }
                }
                let _ = writer.finish();
            }
            let archive = cursor.into_inner();
            Ok(json!({
                "archive": archive,
                "archiveBytes": archive.len(),
                "marketplaceId": marketplace_id,
                "pluginNames": plugin_names,
            }))
        }
        "importMarketplaceSourceArchive" => {
            let raw = ctx
                .arg(0)
                .and_then(|v| v.get("archive"))
                .ok_or_else(|| RpcError::invalid_params("missing archive"))?;
            let bytes = decode_wire_bytes(raw).map_err(RpcError::invalid_params)?;
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let marketplace_id = ctx
                .param_str("marketplaceId")
                .unwrap_or("synced-marketplace");
            if !is_safe_segment(marketplace_id) {
                return Err(RpcError::invalid_params("invalid marketplaceId"));
            }
            let target = paths
                .plugin_root()
                .join("marketplaces")
                .join(marketplace_id);
            if target.exists() && !overwrite {
                return Ok(json!({
                    "marketplaceId": marketplace_id,
                    "path": target.to_string_lossy(),
                    "status": "skipped",
                }));
            }
            fs::create_dir_all(&target).map_err(|e| RpcError::internal(e.to_string()))?;
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
                .map_err(|error| RpcError::invalid_params(format!("invalid zip: {error}")))?;
            for idx in 0..archive.len() {
                let mut entry = archive
                    .by_index(idx)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                let name = entry
                    .name()
                    .map_err(|e| RpcError::internal(e.to_string()))?
                    .replace('\\', "/");
                if entry.is_dir() || name.contains("..") {
                    continue;
                }
                let dest = target.join(&name);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| RpcError::internal(e.to_string()))?;
                }
                let mut buf = Vec::new();
                entry
                    .read_to_end(&mut buf)
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                fs::write(&dest, &buf).map_err(|e| RpcError::internal(e.to_string()))?;
            }
            Ok(json!({
                "marketplaceId": marketplace_id,
                "path": target.to_string_lossy(),
                "status": "synced",
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported plugin-sync method: {method}"
        ))),
    }
}

// ── 7. Settings Sync & External Session Import ─────────────────────────────

fn user_agents_file_path() -> Result<PathBuf, RpcError> {
    let shell = ShellPaths::resolve()
        .ok_or_else(|| RpcError::internal("unable to resolve user data directory"))?;
    Ok(shell.nibi_data_root().join("AGENTS.md"))
}

fn claude_user_agents_source_path() -> Result<PathBuf, RpcError> {
    let shell = ShellPaths::resolve()
        .ok_or_else(|| RpcError::internal("unable to resolve home directory"))?;
    Ok(shell.home().join(".claude").join("CLAUDE.md"))
}

fn parse_external_agent(raw: &str) -> Option<ExternalAgent> {
    match raw.trim() {
        "claudeCode" => Some(ExternalAgent::ClaudeCode),
        "codexCli" => Some(ExternalAgent::CodexCli),
        "openCode" => Some(ExternalAgent::OpenCode),
        "openClaw" => Some(ExternalAgent::OpenClaw),
        "augment" => Some(ExternalAgent::Augment),
        "continue" => Some(ExternalAgent::Continue),
        "goose" => Some(ExternalAgent::Goose),
        "qwenCode" => Some(ExternalAgent::QwenCode),
        "qode" => Some(ExternalAgent::Qoder),
        "qodeCn" => Some(ExternalAgent::QoderCn),
        "windsurf" => Some(ExternalAgent::Windsurf),
        "trae" => Some(ExternalAgent::Trae),
        "traeCn" => Some(ExternalAgent::TraeCn),
        "kiroCli" => Some(ExternalAgent::KiroCli),
        "roo" => Some(ExternalAgent::RooCode),
        "codeBuddy" => Some(ExternalAgent::CodeBuddy),
        "agents" => Some(ExternalAgent::Agents),
        _ => None,
    }
}

fn discovery_item_json(item: &external_import::DiscoveryItem, category: ImportCategory) -> Value {
    let mut obj = Map::new();
    obj.insert("name".to_owned(), json!(item.name));
    obj.insert("path".to_owned(), json!(item.path));
    obj.insert("importable".to_owned(), json!(item.importable));
    if let Some(reason) = item.skip_reason {
        obj.insert("skipReason".to_owned(), json!(reason));
    }
    match category {
        ImportCategory::Skills | ImportCategory::Plugins => {
            if let Some(v) = &item.version {
                obj.insert("version".to_owned(), json!(v));
            }
        }
        ImportCategory::Commands => {
            if let Some(desc) = &item.description {
                obj.insert("description".to_owned(), json!(desc));
            }
            if let Some(hint) = &item.argument_hint {
                obj.insert("argumentHint".to_owned(), json!(hint));
            }
        }
        ImportCategory::McpServers => {}
    }
    Value::Object(obj)
}

fn category_items_field(category: ImportCategory) -> &'static str {
    match category {
        ImportCategory::Skills => "skills",
        ImportCategory::Commands => "commands",
        ImportCategory::Plugins => "plugins",
        ImportCategory::McpServers => "mcpServers",
    }
}

fn category_results_field(category: ImportCategory) -> &'static str {
    match category {
        ImportCategory::Skills => "skillResults",
        ImportCategory::Commands => "commandResults",
        ImportCategory::Plugins => "pluginResults",
        ImportCategory::McpServers => "mcpServerResults",
    }
}

fn dispatch_settings_sync_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "detect" | "discover" => {
            let paths = resolve_ext_paths(ctx)?;
            let requested_cats: Vec<ImportCategory> = {
                let raw = extract_string_list(ctx.arg(0).and_then(|v| v.get("categories")));
                if raw.is_empty() {
                    ImportCategory::ALL.to_vec()
                } else {
                    raw.iter()
                        .filter_map(|s| ImportCategory::parse(s))
                        .collect()
                }
            };
            let mut by_agent: BTreeMap<ExternalAgent, Vec<Value>> = BTreeMap::new();
            for category in requested_cats {
                let res =
                    external_import::discover(&paths, category).map_err(RpcError::internal)?;
                for agent_disc in res.agents {
                    let mut discovered_count = 0usize;
                    let mut importable_count = 0usize;
                    let mut skipped_count = 0usize;
                    let mut source_paths = Vec::new();
                    let mut source_roots = Vec::new();
                    for root in agent_disc.source_roots {
                        let root_disc = root.items.len();
                        let root_imp = root.items.iter().filter(|i| i.importable).count();
                        let root_skip = root_disc.saturating_sub(root_imp);
                        discovered_count += root_disc;
                        importable_count += root_imp;
                        skipped_count += root_skip;
                        source_paths.push(root.path.clone());
                        let items_json: Vec<Value> = root
                            .items
                            .iter()
                            .map(|i| discovery_item_json(i, category))
                            .collect();
                        let mut root_obj = Map::new();
                        root_obj.insert("scope".to_owned(), json!(root.scope.as_str()));
                        root_obj.insert("path".to_owned(), json!(root.path));
                        root_obj.insert("discoveredCount".to_owned(), json!(root_disc));
                        root_obj.insert("importableCount".to_owned(), json!(root_imp));
                        root_obj.insert("skippedCount".to_owned(), json!(root_skip));
                        root_obj.insert(
                            category_items_field(category).to_owned(),
                            Value::Array(items_json),
                        );
                        source_roots.push(Value::Object(root_obj));
                    }
                    by_agent.entry(agent_disc.agent).or_default().push(json!({
                        "category": category.as_str(),
                        "discoveredCount": discovered_count,
                        "importableCount": importable_count,
                        "skippedCount": skipped_count,
                        "sourcePaths": source_paths,
                        "sourceRoots": source_roots,
                        "selectedByDefault": importable_count > 0,
                    }));
                }
            }
            let agents: Vec<Value> = by_agent
                .into_iter()
                .map(|(agent, categories)| {
                    json!({
                        "agent": agent.as_str(),
                        "discovered": !categories.is_empty(),
                        "categories": categories,
                    })
                })
                .collect();
            Ok(json!({ "agents": agents }))
        }
        "importSelected" | "import" => {
            let paths = resolve_ext_paths(ctx)?;
            let raw_selections = ctx
                .arg(0)
                .and_then(|v| v.get("selections"))
                .and_then(Value::as_array)
                .ok_or_else(|| RpcError::invalid_params("missing selections array"))?;
            let mut selections = Vec::new();
            for raw in raw_selections {
                let Some(agent) = raw
                    .get("agent")
                    .and_then(Value::as_str)
                    .and_then(parse_external_agent)
                else {
                    continue;
                };
                let Some(category) = raw
                    .get("category")
                    .and_then(Value::as_str)
                    .and_then(ImportCategory::parse)
                else {
                    continue;
                };
                let source_scope = match raw.get("sourceScope").and_then(Value::as_str) {
                    Some("global") => Some(ImportScope::Global),
                    Some("project") => Some(ImportScope::Project),
                    _ => None,
                };
                let target_scope = match raw.get("targetScope").and_then(Value::as_str) {
                    Some("global") => Some(ImportScope::Global),
                    Some("project") => Some(ImportScope::Project),
                    _ => None,
                };
                let mode = match raw.get("importMode").and_then(Value::as_str) {
                    Some("symlink") => ImportMode::Symlink,
                    _ => ImportMode::Copy,
                };
                let path_key = match category {
                    ImportCategory::Skills => "skillPaths",
                    ImportCategory::Commands => "commandPaths",
                    ImportCategory::Plugins => "pluginPaths",
                    ImportCategory::McpServers => "mcpServerPaths",
                };
                let selected_paths = raw.get(path_key).and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<BTreeSet<_>>()
                });
                selections.push(ImportSelection {
                    agent,
                    category,
                    source_scope,
                    target_scope,
                    mode,
                    paths: selected_paths,
                });
            }
            let summary = external_import::import_selection(&paths, &selections);
            let task_results: Vec<Value> = summary
                .task_results
                .into_iter()
                .map(|task| {
                    let items: Vec<Value> = task
                        .items
                        .into_iter()
                        .map(|item| {
                            let mut obj = Map::new();
                            obj.insert("name".to_owned(), json!(item.name));
                            obj.insert("path".to_owned(), json!(item.path));
                            obj.insert("sourceScope".to_owned(), json!(item.source_scope.as_str()));
                            obj.insert("status".to_owned(), json!(item.status));
                            if let Some(reason) = item.skip_reason {
                                obj.insert("skipReason".to_owned(), json!(reason));
                            }
                            if let Some(ver) = item.version {
                                obj.insert("version".to_owned(), json!(ver));
                            }
                            Value::Object(obj)
                        })
                        .collect();
                    let mut task_obj = Map::new();
                    task_obj.insert("agent".to_owned(), json!(task.agent.as_str()));
                    task_obj.insert("category".to_owned(), json!(task.category.as_str()));
                    task_obj.insert("status".to_owned(), json!(task.status));
                    task_obj.insert("importedCount".to_owned(), json!(task.imported_count));
                    task_obj.insert("skippedCount".to_owned(), json!(task.skipped_count));
                    task_obj.insert("failedCount".to_owned(), json!(task.failed_count));
                    task_obj.insert(
                        category_results_field(task.category).to_owned(),
                        Value::Array(items),
                    );
                    Value::Object(task_obj)
                })
                .collect();
            Ok(json!({
                "successCount": summary.success_count,
                "skippedCount": summary.skipped_count,
                "failedCount": summary.failed_count,
                "taskResults": task_results,
            }))
        }
        "getFirstRunPromptState" => {
            if ctx.bridge.snapshot_mode() {
                return Ok(json!({ "handled": true }));
            }
            let handled = crate::settings::raw_json()
                .and_then(|v| {
                    v.get("settingsSyncFirstRunPromptHandled")
                        .and_then(Value::as_bool)
                })
                .unwrap_or(false);
            Ok(json!({ "handled": handled }))
        }
        "markFirstRunPromptHandled" => {
            crate::settings::update_field(
                "settingsSyncFirstRunPromptHandled",
                Some(Value::Bool(true)),
            )
            .map_err(RpcError::internal)?;
            Ok(Value::Null)
        }
        "getClaudeAgentsFileMigrationStatus" => {
            let source = claude_user_agents_source_path()?;
            let target = user_agents_file_path()?;
            let source_exists = source.is_file();
            let target_exists = target.is_file();
            let mut resp = json!({
                "sourcePath": source.to_string_lossy(),
                "targetPath": target.to_string_lossy(),
                "sourceExists": source_exists,
                "targetExists": target_exists,
                "supported": source_exists,
            });
            if !source_exists && let Some(obj) = resp.as_object_mut() {
                obj.insert(
                    "unavailableReason".to_owned(),
                    Value::String("missingSource".to_owned()),
                );
            }
            Ok(resp)
        }
        "copyClaudeAgentsFileToNibiAgentsFile" | "migrateClaudeAgentsFile" => {
            let source = claude_user_agents_source_path()?;
            let target = user_agents_file_path()?;
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let source_exists = source.is_file();
            let target_exists = target.is_file();
            if !source_exists {
                return Ok(json!({
                    "sourcePath": source.to_string_lossy(),
                    "targetPath": target.to_string_lossy(),
                    "status": "skipped",
                    "overwritten": false,
                    "skippedReason": "missingSource",
                }));
            }
            if target_exists && !overwrite {
                return Ok(json!({
                    "sourcePath": source.to_string_lossy(),
                    "targetPath": target.to_string_lossy(),
                    "status": "skipped",
                    "overwritten": false,
                    "skippedReason": "targetExists",
                }));
            }
            let content =
                fs::read_to_string(&source).map_err(|e| RpcError::internal(e.to_string()))?;
            if content.len() > USER_AGENTS_MAX_BYTES {
                return Err(RpcError::invalid_params(format!(
                    "CLAUDE.md exceeds {USER_AGENTS_MAX_BYTES} byte limit"
                )));
            }
            write_bytes_atomic(&target, content.as_bytes()).map_err(RpcError::internal)?;
            Ok(json!({
                "sourcePath": source.to_string_lossy(),
                "targetPath": target.to_string_lossy(),
                "status": "copied",
                "overwritten": target_exists,
            }))
        }
        "readUserAgentsFile" => {
            let target = user_agents_file_path()?;
            if target.is_file() {
                let content =
                    fs::read_to_string(&target).map_err(|e| RpcError::internal(e.to_string()))?;
                Ok(json!({
                    "path": target.to_string_lossy(),
                    "content": content,
                    "exists": true,
                }))
            } else {
                Ok(json!({
                    "path": target.to_string_lossy(),
                    "content": "",
                    "exists": false,
                }))
            }
        }
        "writeUserAgentsFile" => {
            let target = user_agents_file_path()?;
            let content = raw_param_str(ctx, "content")
                .ok_or_else(|| RpcError::invalid_params("missing content string"))?;
            if content.len() > USER_AGENTS_MAX_BYTES {
                return Err(RpcError::invalid_params(format!(
                    "AGENTS.md exceeds {} KiB limit",
                    USER_AGENTS_MAX_BYTES / 1024
                )));
            }
            write_bytes_atomic(&target, content.as_bytes()).map_err(RpcError::internal)?;
            Ok(json!({
                "path": target.to_string_lossy(),
                "bytes": content.len(),
            }))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported settings-sync method: {method}"
        ))),
    }
}

fn claude_home_candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(shell) = ShellPaths::resolve() {
        dirs.push(shell.home().to_path_buf());
        if shell.data_base() != shell.home() {
            dirs.push(shell.data_base().to_path_buf());
        }
    }
    dirs
}

fn handle_scan_importable_claude_sessions(ctx: &RpcContext<'_>) -> RpcResult {
    let home_dirs = claude_home_candidates();
    let workspace_filter = ctx.param_str("workspacePath").map(PathBuf::from);
    let modified_since = ctx.param_u64("modifiedSince");
    let limit = ctx.param_u64("limit").map(|v| v as usize);
    let found = external_import::scan_importable_claude_sessions(
        &home_dirs,
        workspace_filter.as_deref(),
        modified_since,
        limit,
    );
    let out: Vec<Value> = found
        .into_iter()
        .map(|item| {
            let mut obj = Map::new();
            obj.insert("provider".to_owned(), json!("claude"));
            obj.insert("sessionId".to_owned(), json!(item.session_id));
            obj.insert("workspacePath".to_owned(), json!(item.workspace_path));
            obj.insert(
                "sourcePath".to_owned(),
                json!(item.source_path.to_string_lossy()),
            );
            obj.insert("updatedAt".to_owned(), json!(item.updated_at));
            if let Some(created) = item.created_at {
                obj.insert("createdAt".to_owned(), json!(created));
            }
            if let Some(title) = item.preview_title {
                obj.insert("previewTitle".to_owned(), json!(title));
            }
            Value::Object(obj)
        })
        .collect();
    Ok(Value::Array(out))
}

fn handle_import_claude_sessions(ctx: &RpcContext<'_>) -> RpcResult {
    let session_ids = extract_string_list(ctx.arg(0).and_then(|v| v.get("sessionIds")));
    if session_ids.is_empty() {
        return Ok(json!({ "imported": [], "skipped": [], "failed": [] }));
    }
    let home_dirs = claude_home_candidates();
    let override_ws = ctx.param_str("workspacePath").map(str::to_owned);
    let all_candidates =
        external_import::scan_importable_claude_sessions(&home_dirs, None, None, None);
    let by_id: HashMap<String, external_import::ClaudeImportableSession> = all_candidates
        .into_iter()
        .map(|c| (c.session_id.clone(), c))
        .collect();
    let shell = ShellPaths::resolve();
    let kernel = ctx.bridge.ensure_kernel().ok().flatten();

    let mut imported = Vec::new();
    let mut skipped = Vec::new();
    let mut failed = Vec::new();

    for session_id in session_ids {
        let Some(candidate) = by_id.get(&session_id) else {
            skipped.push(json!({
                "provider": "claude",
                "sessionId": session_id,
                "reason": "not_found",
            }));
            continue;
        };
        let target_ws = override_ws
            .clone()
            .unwrap_or_else(|| candidate.workspace_path.clone());
        let messages = match external_import::parse_claude_session_messages(&candidate.source_path)
        {
            Ok(msgs) if !msgs.is_empty() => msgs,
            Ok(_) => {
                skipped.push(json!({
                    "provider": "claude",
                    "sessionId": session_id,
                    "reason": "empty_session",
                    "workspacePath": target_ws,
                }));
                continue;
            }
            Err(error) => {
                failed.push(json!({
                    "provider": "claude",
                    "sessionId": session_id,
                    "reason": error,
                    "workspacePath": target_ws,
                }));
                continue;
            }
        };
        let title = candidate.preview_title.clone().unwrap_or_else(|| {
            let short = &session_id[..session_id.len().min(8)];
            format!("Imported Claude session {short}")
        });
        let history_json: Vec<Value> = messages
            .iter()
            .map(|m| {
                json!({
                    "role": m.role,
                    "content": m.content,
                    "timestamp": m.timestamp.unwrap_or(candidate.updated_at),
                })
            })
            .collect();

        let task_id = if let Some(k) = &kernel
            && let Ok(created) = k.request(
                "session/create",
                json!({
                    "workspace": { "workspacePath": target_ws, "workspaceKey": target_ws },
                    "title": title,
                    "importedHistory": history_json,
                    "migrationSource": "claudeCode",
                }),
            )
            && let Some(id) = created
                .get("sessionId")
                .or_else(|| created.get("id"))
                .and_then(Value::as_str)
        {
            id.to_owned()
        } else {
            format!("claude-import-{session_id}")
        };

        if let Some(shell) = &shell {
            let ws_hash = &sha256_hex(target_ws.as_bytes())[..16];
            let snapshot_path = shell
                .config_dir()
                .join("sessions")
                .join(ws_hash)
                .join(format!("{task_id}.json"));
            let backup_payload = json!({
                "taskId": task_id,
                "title": title,
                "workspacePath": target_ws,
                "migrationSource": "claudeCode",
                "sourceSessionId": session_id,
                "createdAt": candidate.created_at.unwrap_or(candidate.updated_at),
                "updatedAt": candidate.updated_at,
                "messages": history_json,
            });
            if let Err(error) = write_json_atomic(&snapshot_path, &backup_payload) {
                failed.push(json!({
                    "provider": "claude",
                    "sessionId": session_id,
                    "reason": error,
                    "workspacePath": target_ws,
                }));
                continue;
            }
            let raw_backup = shell
                .config_dir()
                .join("agent-config")
                .join("claude")
                .join(ws_hash)
                .join(format!("{session_id}.jsonl"));
            if let Some(parent) = raw_backup.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(&candidate.source_path, &raw_backup);
        }

        let mut index = crate::task_index::load_task_index(Path::new(&target_ws));
        let summary = crate::model::SessionSummary {
            id: task_id.clone(),
            title,
            phase: "idle".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: candidate.updated_at,
        };
        let _ = index.sync_sessions(&[summary]);

        imported.push(json!({
            "provider": "claude",
            "sessionId": session_id,
            "taskId": task_id,
            "workspacePath": target_ws,
        }));
    }

    Ok(json!({
        "imported": imported,
        "skipped": skipped,
        "failed": failed,
    }))
}

// ── 8. Saved Workflows & Skill Reference Catalog ───────────────────────────

fn workflow_root_dir(ws: &Path, scope: &str) -> PathBuf {
    if scope == "global"
        && let Some(shell) = ShellPaths::resolve()
    {
        return shell.cli_root().join("workflows");
    }
    ws.join(".nibi").join("workflows")
}

fn scan_local_workflows(ws: &Path, scope: &str) -> Value {
    let scopes: Vec<&str> = if scope == "all" {
        vec!["project", "global"]
    } else if scope == "global" {
        vec!["global"]
    } else {
        vec!["project"]
    };
    let mut workflows_out = Vec::new();
    let mut invalid = Vec::new();
    let primary_dir = workflow_root_dir(
        ws,
        if scope == "global" {
            "global"
        } else {
            "project"
        },
    );

    for sc in scopes {
        let dir = workflow_root_dir(ws, sc);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_safe_segment(&name) {
                continue;
            }
            let meta_path = path.join("workflow.json");
            let Ok(text) = fs::read_to_string(&meta_path) else {
                invalid.push(json!({
                    "path": path.to_string_lossy(),
                    "reason": "missing workflow.json",
                }));
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&text) else {
                invalid.push(json!({
                    "path": meta_path.to_string_lossy(),
                    "reason": "invalid json",
                }));
                continue;
            };
            match workflows::parse_saved_workflow_meta(&val) {
                Ok(meta) => {
                    let mut obj = json!({
                        "name": name,
                        "description": meta.description,
                        "scope": sc,
                        "path": path.to_string_lossy(),
                    });
                    if let Some(map) = obj.as_object_mut() {
                        if let Some(when) = meta.when_to_use {
                            map.insert("whenToUse".to_owned(), json!(when));
                        }
                        if !meta.args.is_empty() {
                            map.insert(
                                "args".to_owned(),
                                workflows::saved_workflow_args_to_json(&meta.args),
                            );
                        }
                    }
                    workflows_out.push(obj);
                }
                Err(reason) => {
                    invalid.push(json!({
                        "path": meta_path.to_string_lossy(),
                        "reason": reason,
                    }));
                }
            }
        }
    }
    json!({
        "workflows": workflows_out,
        "invalid": invalid,
        "dir": primary_dir.to_string_lossy(),
    })
}

fn merge_kernel_workflows(local: &mut Value, res: &Value) {
    let mut seen: BTreeSet<String> = local
        .get("workflows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let extra = res
        .get("workflows")
        .or_else(|| res.get("entries"))
        .and_then(Value::as_array);
    if let Some(extra) = extra
        && let Some(dest) = local.get_mut("workflows").and_then(Value::as_array_mut)
    {
        for item in extra {
            if let Some(name) = item.get("name").and_then(Value::as_str)
                && !name.is_empty()
                && !seen.insert(name.to_owned())
            {
                continue;
            }
            dest.push(item.clone());
        }
    }
    if let Some(extra_invalid) = res.get("invalid").and_then(Value::as_array)
        && let Some(dest) = local.get_mut("invalid").and_then(Value::as_array_mut)
    {
        dest.extend_from_slice(extra_invalid);
    }
}

fn dispatch_workflows_method(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    let ws = resolve_workspace_dir(ctx);
    let scope = ctx.param_str("scope").unwrap_or("project");
    let kernel = ctx.bridge.ensure_kernel().ok().flatten();

    match method {
        "listSavedWorkflows" => {
            let mut local = scan_local_workflows(&ws, scope);
            if let Some(k) = &kernel
                && let Ok(res) = k.list_workflows(&ws, scope)
            {
                merge_kernel_workflows(&mut local, &res);
            }
            Ok(local)
        }
        "getSavedWorkflow" => {
            let name = ctx
                .param_str("name")
                .ok_or_else(|| RpcError::invalid_params("missing workflow name"))?;
            if let Some(k) = &kernel
                && let Ok(res) = k.get_workflow(&ws, name, scope)
                && res.get("ok").and_then(Value::as_bool) != Some(false)
            {
                return Ok(res);
            }
            if !is_safe_segment(name) {
                return Ok(json!({ "ok": false, "reason": "invalid_name" }));
            }
            let dir = workflow_root_dir(&ws, scope).join(name);
            let meta_path = dir.join("workflow.json");
            let script_path = dir.join("workflow.py");
            let Ok(meta_text) = fs::read_to_string(&meta_path) else {
                return Ok(json!({ "ok": false, "reason": "not_found" }));
            };
            let meta: Value = serde_json::from_str(&meta_text).unwrap_or_else(|_| json!({}));
            let script = fs::read_to_string(&script_path).unwrap_or_default();
            Ok(json!({
                "ok": true,
                "name": name,
                "path": dir.to_string_lossy(),
                "scope": scope,
                "meta": meta,
                "script": script,
            }))
        }
        "saveWorkflow" | "saveSavedWorkflowFromRun" => {
            let name = ctx
                .param_str("name")
                .ok_or_else(|| RpcError::invalid_params("missing workflow name"))?;
            let overwrite = ctx.param_bool("overwrite").unwrap_or(false);
            let meta = ctx
                .arg(0)
                .and_then(|v| v.get("meta"))
                .cloned()
                .unwrap_or_else(|| {
                    json!({
                        "description": ctx.param_str("description").unwrap_or(name),
                    })
                });
            let description = meta
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(name);
            if let Some(run_id) = ctx.param_str("runId")
                && let Some(k) = &kernel
                && let Ok(res) =
                    k.save_workflow_from_run(&ws, run_id, name, description, scope, overwrite)
            {
                return Ok(res);
            }
            if !is_safe_segment(name) {
                return Ok(json!({ "ok": false, "reason": "invalid_name" }));
            }
            let dir = workflow_root_dir(&ws, scope).join(name);
            let existed = dir.exists();
            if existed && !overwrite {
                return Ok(json!({
                    "ok": false,
                    "reason": "already_exists",
                    "path": dir.to_string_lossy(),
                }));
            }
            fs::create_dir_all(&dir).map_err(|e| RpcError::internal(e.to_string()))?;
            write_json_atomic(&dir.join("workflow.json"), &meta).map_err(RpcError::internal)?;
            if let Some(script) = raw_param_str(ctx, "script") {
                write_bytes_atomic(&dir.join("workflow.py"), script.as_bytes())
                    .map_err(RpcError::internal)?;
            }
            Ok(json!({
                "ok": true,
                "name": name,
                "scope": scope,
                "path": dir.to_string_lossy(),
                "overwritten": existed,
            }))
        }
        "updateSavedWorkflowMeta" => {
            let name = ctx
                .param_str("name")
                .ok_or_else(|| RpcError::invalid_params("missing workflow name"))?;
            let meta = ctx
                .arg(0)
                .and_then(|v| v.get("meta"))
                .ok_or_else(|| RpcError::invalid_params("missing workflow meta"))?;
            if let Some(k) = &kernel
                && let Ok(res) = k.update_workflow_meta(&ws, name, meta, scope)
                && res.get("ok").and_then(Value::as_bool) != Some(false)
            {
                return Ok(res);
            }
            if !is_safe_segment(name) {
                return Ok(json!({ "ok": false, "reason": "invalid_name" }));
            }
            let dir = workflow_root_dir(&ws, scope).join(name);
            let meta_path = dir.join("workflow.json");
            if !dir.is_dir() {
                return Ok(json!({ "ok": false, "reason": "not_found" }));
            }
            write_json_atomic(&meta_path, meta).map_err(RpcError::internal)?;
            Ok(json!({
                "ok": true,
                "path": meta_path.to_string_lossy(),
            }))
        }
        "deleteWorkflow" | "deleteSavedWorkflow" => {
            let name = ctx
                .param_str("name")
                .ok_or_else(|| RpcError::invalid_params("missing workflow name"))?;
            if let Some(k) = &kernel
                && let Ok(res) = k.delete_workflow(&ws, name, scope)
                && res.get("ok").and_then(Value::as_bool) != Some(false)
            {
                return Ok(res);
            }
            if !is_safe_segment(name) {
                return Ok(json!({ "ok": false, "reason": "invalid_name" }));
            }
            let root = workflow_root_dir(&ws, scope);
            let dir = root.join(name);
            if !dir.exists() {
                return Ok(json!({ "ok": false, "reason": "not_found" }));
            }
            fs::remove_dir_all(&dir).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({
                "ok": true,
                "path": dir.to_string_lossy(),
            }))
        }
        "moveSavedWorkflow" => {
            let name = ctx
                .param_str("name")
                .ok_or_else(|| RpcError::invalid_params("missing workflow name"))?;
            if let Some(k) = &kernel
                && let Ok(res) = k.move_workflow(&ws, name)
                && res.get("ok").and_then(Value::as_bool) != Some(false)
            {
                return Ok(res);
            }
            if !is_safe_segment(name) {
                return Ok(json!({ "ok": false, "reason": "invalid_name" }));
            }
            let from = workflow_root_dir(&ws, "project").join(name);
            let to = workflow_root_dir(&ws, "global").join(name);
            if !from.is_dir() {
                return Ok(json!({ "ok": false, "reason": "not_found" }));
            }
            if to.exists() {
                return Ok(json!({
                    "ok": false,
                    "reason": "already_exists",
                    "path": to.to_string_lossy(),
                }));
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| RpcError::internal(e.to_string()))?;
            }
            fs::rename(&from, &to).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({
                "ok": true,
                "from": from.to_string_lossy(),
                "to": to.to_string_lossy(),
            }))
        }
        "listSavedWorkflowRuns" => {
            let limit = ctx.param_u64("limit").unwrap_or(50).clamp(1, 500);
            if let Some(k) = &kernel
                && let Ok(res) = k.list_workflow_runs(&ws, scope, limit)
            {
                return Ok(res);
            }
            Ok(json!({ "runs": [] }))
        }
        "findSavedWorkflowForRun" => {
            let run_id = ctx.param_str("runId").unwrap_or_default();
            if !run_id.is_empty()
                && let Some(k) = &kernel
                && let Ok(res) = k.workflow_for_run(&ws, run_id)
            {
                return Ok(res);
            }
            let list = workflows::parse_workflow_list(&scan_local_workflows(&ws, "all"));
            let entry = list
                .workflows
                .into_iter()
                .find(|w| w.name == run_id)
                .map(|w| {
                    json!({
                        "name": w.name,
                        "description": w.description,
                        "whenToUse": w.when_to_use,
                        "scope": w.scope,
                        "path": w.path,
                    })
                });
            Ok(match entry {
                Some(entry) => json!({ "entry": entry }),
                None => json!({}),
            })
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported workflows method: {method}"
        ))),
    }
}

fn handle_get_skill_reference_catalog(ctx: &RpcContext<'_>) -> RpcResult {
    let ws = ctx.workspace_path();
    let session_id = ctx.param_str("sessionId");
    if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
        && let Ok(res) = kernel.skill_reference_catalog(&ws, session_id)
    {
        return Ok(res);
    }
    let Some(paths) = ExtensionPaths::resolve(&ws) else {
        return Ok(json!({ "skills": [] }));
    };
    let snap = extensions::load_snapshot(&paths, &[]).unwrap_or_default();
    let skills: Vec<Value> = snap
        .skills
        .into_iter()
        .filter(|sk| sk.enabled)
        .map(|sk| {
            json!({
                "id": sk.id,
                "name": sk.name,
                "description": sk.description,
                "scope": scope_str(sk.scope),
                "path": sk.path.to_string_lossy(),
            })
        })
        .collect();
    Ok(json!({ "skills": skills }))
}

// ── 9. Resource Monitor, Storage Catalog & Network Capture ─────────────────

fn resource_snapshot_json(snap: &ResourceUsageSnapshot) -> Value {
    let processes: Vec<Value> = snap
        .processes
        .iter()
        .map(|p| {
            json!({
                "pid": p.pid,
                "name": p.name,
                "category": p.category.as_str(),
                "groupKey": p.group_key,
                "groupLabel": p.group_label,
                "cpuPercent": p.cpu_percent,
                "memoryBytes": p.memory_bytes,
                "sampled": p.sampled,
            })
        })
        .collect();
    json!({
        "sampledAt": snap.sampled_at,
        "logicalCpuCount": snap.logical_cpu_count,
        "system": {
            "cpuPercent": snap.system.cpu_percent,
            "memoryTotalBytes": snap.system.memory_total_bytes,
            "memoryUsedBytes": snap.system.memory_used_bytes,
        },
        "app": {
            "cpuPercent": snap.app.cpu_percent,
            "memoryBytes": snap.app.memory_bytes,
        },
        "processes": processes,
    })
}

fn active_kernel_process_info(
    ctx: &RpcContext<'_>,
) -> (Option<u32>, Vec<crate::debug::ChildProcessEntry>) {
    let kernel = ctx
        .bridge
        .host()
        .lock()
        .ok()
        .and_then(|host| host.kernel().cloned());
    let Some(kernel) = kernel else {
        return (None, Vec::new());
    };
    let pid = kernel.child_pid();
    let children = kernel
        .child_processes()
        .ok()
        .map(|v| crate::debug::parse_child_processes(&v))
        .unwrap_or_default();
    (pid, children)
}

fn handle_get_resource_usage_snapshot(ctx: &RpcContext<'_>) -> RpcResult {
    let (kernel_pid, child_processes) = active_kernel_process_info(ctx);
    let mut state = resource_monitor_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut snap = state.sampler.sample(kernel_pid, &child_processes);
    if snap.processes.is_empty() {
        let self_pid = std::process::id();
        snap.processes.push(resource_monitor::ResourceUsageProcess {
            pid: self_pid,
            name: "nibi-desktop".to_owned(),
            category: resource_monitor::ResourceCategory::Base,
            group_key: "main".to_owned(),
            group_label: "main".to_owned(),
            cpu_percent: 0.0,
            memory_bytes: 0,
            sampled: true,
        });
    }
    state.observed_pids = snap.processes.iter().map(|p| p.pid).collect();
    let _ = state.sampling_active;
    Ok(resource_snapshot_json(&snap))
}

fn handle_set_resource_sampling_active(ctx: &RpcContext<'_>) -> RpcResult {
    let active = ctx
        .arg(0)
        .and_then(Value::as_bool)
        .or_else(|| ctx.param_bool("active"))
        .unwrap_or(false);
    {
        let mut state = resource_monitor_state()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.sampling_active = active;
    }
    if active && resource_monitor::network_capture_snapshot().is_err() {
        resource_monitor::start_network_capture(&resource_monitor::capture_id_for_now());
    }
    Ok(Value::Null)
}

fn handle_terminate_resource_process(ctx: &RpcContext<'_>) -> RpcResult {
    let pid = ctx
        .arg(0)
        .and_then(Value::as_u64)
        .or_else(|| ctx.param_u64("pid"))
        .ok_or_else(|| RpcError::invalid_params("missing pid"))? as u32;
    let (kernel_pid, _) = active_kernel_process_info(ctx);
    let mut protected = vec![std::process::id()];
    if let Some(kpid) = kernel_pid {
        protected.push(kpid);
    }
    let observed: std::collections::HashSet<u32> = resource_monitor_state()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .observed_pids
        .iter()
        .copied()
        .collect();
    resource_monitor::validate_terminate_target(pid, &protected, &observed)
        .map_err(RpcError::invalid_params)?;
    resource_monitor::terminate_process(pid).map_err(RpcError::internal)?;
    Ok(Value::Null)
}

fn handle_collect_local_runtime_child_processes(ctx: &RpcContext<'_>) -> RpcResult {
    let ws = ctx.workspace_path();
    let (kernel_pid, children) = active_kernel_process_info(ctx);
    let Some(pid) = kernel_pid else {
        return Ok(json!([]));
    };
    let child_rows: Vec<Value> = children
        .into_iter()
        .map(|entry| {
            json!({
                "pid": entry.pid,
                "serverName": entry.server_name,
                "mcpSource": entry.mcp_source,
                "pluginName": entry.plugin_name,
            })
        })
        .collect();
    Ok(json!([{
        "pid": pid,
        "provider": "nibi",
        "workspacePath": ws.to_string_lossy(),
        "children": child_rows,
    }]))
}

fn storage_snapshot_json(snap: &StorageUsageSnapshot) -> Value {
    let roots: Vec<Value> = snap
        .roots
        .iter()
        .map(|root| {
            let volume = root.volume.as_ref().map(|v| {
                json!({
                    "deviceId": v.device_id,
                    "mountPoint": v.mount_point,
                    "totalBytes": v.total_bytes,
                    "freeBytes": v.free_bytes,
                })
            });
            let categories: Vec<Value> = root
                .categories
                .iter()
                .map(|cat| {
                    let entries: Vec<Value> = cat
                        .entries
                        .iter()
                        .map(|e| {
                            json!({
                                "relativePath": e.relative_path,
                                "bytes": e.bytes,
                                "fileCount": e.file_count,
                            })
                        })
                        .collect();
                    json!({
                        "id": cat.id.as_str(),
                        "bytes": cat.bytes,
                        "fileCount": cat.file_count,
                        "cleanability": cat.cleanability.as_str(),
                        "entries": entries,
                    })
                })
                .collect();
            json!({
                "id": root.id.as_str(),
                "path": root.path,
                "volume": volume,
                "bytes": root.bytes,
                "fileCount": root.file_count,
                "categories": categories,
            })
        })
        .collect();
    let errors: Vec<Value> = snap
        .errors
        .iter()
        .map(|e| json!({ "path": e.path, "code": e.code }))
        .collect();
    let mut obj = Map::new();
    obj.insert("jobId".to_owned(), json!(snap.job_id));
    obj.insert("status".to_owned(), json!(snap.status.as_str()));
    obj.insert("startedAt".to_owned(), json!(snap.started_at));
    if let Some(finished) = snap.finished_at {
        obj.insert("finishedAt".to_owned(), json!(finished));
    }
    obj.insert("roots".to_owned(), Value::Array(roots));
    obj.insert("errors".to_owned(), Value::Array(errors));
    Value::Object(obj)
}

fn resolve_storage_root_specs() -> Result<Vec<StorageRootSpec>, RpcError> {
    let shell = ShellPaths::resolve()
        .ok_or_else(|| RpcError::internal("unable to resolve storage roots"))?;
    Ok(storage_catalog::resolve_storage_roots(
        shell.home(),
        shell.data_base(),
    ))
}

fn parse_storage_root_id(raw: &str) -> Option<StorageRootId> {
    match raw.trim() {
        "home" => Some(StorageRootId::Home),
        "dataBaseDir" => Some(StorageRootId::DataBaseDir),
        _ => None,
    }
}

fn parse_storage_category_id(raw: &str) -> Option<StorageCategoryId> {
    match raw.trim() {
        "sessionStore" => Some(StorageCategoryId::SessionStore),
        "subagentTranscripts" => Some(StorageCategoryId::SubagentTranscripts),
        "toolOutputs" => Some(StorageCategoryId::ToolOutputs),
        "modelTrajectory" => Some(StorageCategoryId::ModelTrajectory),
        "devTraces" => Some(StorageCategoryId::DevTraces),
        "logs" => Some(StorageCategoryId::Logs),
        "backups" => Some(StorageCategoryId::Backups),
        "exports" => Some(StorageCategoryId::Exports),
        "runtimes" => Some(StorageCategoryId::Runtimes),
        "config" => Some(StorageCategoryId::Config),
        "other" => Some(StorageCategoryId::Other),
        _ => None,
    }
}

fn cancel_active_storage_scan(bridge_id: u64, only_job_id: Option<&str>) {
    let mut map = storage_scan_states()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(state) = map.get_mut(&bridge_id)
        && only_job_id.is_none_or(|expected| state.active_job_id.as_deref() == Some(expected))
        && let Some(flag) = &state.active_cancel
    {
        flag.store(true, Ordering::Release);
    }
}

fn handle_storage_start_scan(ctx: &RpcContext<'_>) -> RpcResult {
    let roots = resolve_storage_root_specs()?;
    let bridge_id = ctx.bridge.instance_id();
    let started_at = resource_monitor::now_ms();
    let cancel = Arc::new(AtomicBool::new(false));
    let (job_id, should_register_hook) = {
        let mut map = storage_scan_states()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let is_new_bridge = !map.contains_key(&bridge_id);
        let state = map.entry(bridge_id).or_default();
        if let Some(prev) = &state.active_cancel {
            prev.store(true, Ordering::Release);
        }
        state.next_job_seq = state.next_job_seq.saturating_add(1);
        let job_id = format!("storage-scan-{bridge_id}-{}", state.next_job_seq);
        state.active_job_id = Some(job_id.clone());
        state.active_cancel = Some(Arc::clone(&cancel));
        state.latest_snapshot = Some(StorageUsageSnapshot {
            job_id: job_id.clone(),
            status: storage_catalog::StorageScanStatus::Scanning,
            started_at,
            finished_at: None,
            roots: roots
                .iter()
                .map(|r| storage_catalog::StorageRootUsage {
                    id: r.id,
                    path: r.path.display().to_string(),
                    volume: None,
                    bytes: 0,
                    file_count: 0,
                    categories: Vec::new(),
                })
                .collect(),
            errors: Vec::new(),
        });
        (job_id, is_new_bridge)
    };
    if should_register_hook {
        ctx.bridge.register_shutdown_hook(move || {
            cancel_active_storage_scan(bridge_id, None);
            storage_scan_states()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&bridge_id);
        });
    }
    let emitter = ctx.bridge.event_emitter();
    let bg_job_id = job_id.clone();
    let _ = std::thread::Builder::new()
        .name("nibi-storage-scan".to_owned())
        .spawn(move || {
            let final_snap = storage_catalog::run_storage_scan(
                &roots,
                &bg_job_id,
                started_at,
                &cancel,
                |progress| {
                    if emitter.is_shutting_down() {
                        cancel.store(true, Ordering::Release);
                        return;
                    }
                    {
                        let mut map = storage_scan_states()
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if let Some(state) = map.get_mut(&bridge_id)
                            && state.active_job_id.as_deref() == Some(bg_job_id.as_str())
                        {
                            state.latest_snapshot = Some(progress.clone());
                        }
                    }
                    emitter.push_platform_event(
                        "storageScanProgress",
                        storage_snapshot_json(progress),
                    );
                },
                Duration::from_millis(300),
            );
            let mut map = storage_scan_states()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(state) = map.get_mut(&bridge_id)
                && state.active_job_id.as_deref() == Some(bg_job_id.as_str())
            {
                state.latest_snapshot = Some(final_snap);
            }
        });
    Ok(json!({ "jobId": job_id }))
}

fn handle_storage_cancel_scan(ctx: &RpcContext<'_>) -> RpcResult {
    let job_id = ctx.arg_str(0).or_else(|| ctx.param_str("jobId"));
    cancel_active_storage_scan(ctx.bridge.instance_id(), job_id);
    Ok(Value::Null)
}

fn handle_storage_get_snapshot(ctx: &RpcContext<'_>) -> RpcResult {
    let bridge_id = ctx.bridge.instance_id();
    let map = storage_scan_states()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let snap = map
        .get(&bridge_id)
        .and_then(|s| s.latest_snapshot.as_ref())
        .map(storage_snapshot_json)
        .unwrap_or(Value::Null);
    Ok(snap)
}

fn handle_storage_clean(ctx: &RpcContext<'_>) -> RpcResult {
    let root_raw = ctx
        .param_str("rootId")
        .ok_or_else(|| RpcError::invalid_params("missing rootId"))?;
    let cat_raw = ctx
        .param_str("categoryId")
        .ok_or_else(|| RpcError::invalid_params("missing categoryId"))?;
    let root_id = parse_storage_root_id(root_raw)
        .ok_or_else(|| RpcError::invalid_params(format!("invalid rootId: {root_raw}")))?;
    let cat_id = parse_storage_category_id(cat_raw)
        .ok_or_else(|| RpcError::invalid_params(format!("invalid categoryId: {cat_raw}")))?;
    cancel_active_storage_scan(ctx.bridge.instance_id(), None);
    let roots = resolve_storage_root_specs()?;
    let root_spec = roots
        .iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| RpcError::invalid_params("requested storage root is not configured"))?;
    let result =
        storage_catalog::clean_storage_category(root_spec, cat_id, resource_monitor::now_ms())
            .map_err(RpcError::internal)?;
    let failures: Vec<Value> = result
        .failures
        .into_iter()
        .map(|f| json!({ "path": f.path, "code": f.code }))
        .collect();
    Ok(json!({
        "freedBytes": result.freed_bytes,
        "deletedCount": result.deleted_count,
        "skippedCount": result.skipped_count,
        "failures": failures,
    }))
}

fn handle_storage_reveal_path(ctx: &RpcContext<'_>) -> RpcResult {
    let raw = ctx
        .arg_str(0)
        .or_else(|| ctx.param_str("absolutePath"))
        .or_else(|| ctx.param_str("path"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing absolutePath"))?;
    let target = PathBuf::from(raw);
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(RpcError::invalid_params("invalid storage path"));
    }
    let canonical = fs::canonicalize(&target)
        .map_err(|error| RpcError::invalid_params(format!("path not found: {error}")))?;
    let roots = resolve_storage_root_specs()?;
    let allowed = roots.iter().any(|root| {
        fs::canonicalize(&root.path)
            .map(|canon_root| canonical.starts_with(&canon_root))
            .unwrap_or(false)
    });
    if !allowed {
        return Err(RpcError::invalid_params(
            "path is outside managed storage roots",
        ));
    }
    crate::platform::reveal_in_file_manager(&canonical).map_err(RpcError::internal)?;
    Ok(Value::Null)
}

fn dispatch_storage_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "startScan" | "storageStartScan" => handle_storage_start_scan(ctx),
        "cancelScan" | "storageCancelScan" => handle_storage_cancel_scan(ctx),
        "getSnapshot" | "storageGetSnapshot" => handle_storage_get_snapshot(ctx),
        "clean" | "storageClean" => handle_storage_clean(ctx),
        "revealPath" | "storageRevealPath" => handle_storage_reveal_path(ctx),
        "measure" => {
            let ws = ctx.workspace_path();
            let session_ids = extract_string_list(ctx.arg(0).and_then(|v| v.get("sessionIds")));
            let dirs = extract_string_list(ctx.arg(0).and_then(|v| v.get("directories")));
            let target_dir = dirs.first().map(PathBuf::from).unwrap_or(ws);
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(raw) = kernel.storage_measure(&session_ids, &target_dir)
            {
                let parsed = storage::parse_storage_measure(&raw);
                return Ok(json!({
                    "totalBytes": parsed.total_bytes(),
                    "sessions": parsed
                        .sessions
                        .into_iter()
                        .map(|s| json!({ "sessionId": s.session_id, "bytes": s.bytes }))
                        .collect::<Vec<_>>(),
                    "memory": parsed
                        .memory
                        .into_iter()
                        .map(|m| json!({ "workspacePath": m.workspace_path, "bytes": m.bytes }))
                        .collect::<Vec<_>>(),
                }));
            }
            Ok(json!({ "totalBytes": 0, "sessions": [], "memory": [] }))
        }
        "purge" => {
            let session_ids = extract_string_list(ctx.arg(0).and_then(|v| v.get("sessionIds")));
            let dirs = extract_string_list(ctx.arg(0).and_then(|v| v.get("directories")));
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(raw) = kernel.storage_purge(&session_ids, &dirs)
            {
                let parsed = storage::parse_storage_purge(&raw);
                return Ok(json!({
                    "deleted": parsed
                        .deleted
                        .into_iter()
                        .map(|s| json!({ "sessionId": s.session_id, "bytes": s.bytes }))
                        .collect::<Vec<_>>(),
                    "kept": parsed
                        .kept
                        .into_iter()
                        .map(|k| json!({ "sessionId": k.session_id, "reason": k.reason }))
                        .collect::<Vec<_>>(),
                    "failed": parsed
                        .failed
                        .into_iter()
                        .map(|f| json!({
                            "sessionId": f.session_id,
                            "workspacePath": f.workspace_path,
                            "code": f.code,
                        }))
                        .collect::<Vec<_>>(),
                    "memory": parsed
                        .memory
                        .into_iter()
                        .map(|m| json!({ "workspacePath": m.workspace_path, "bytes": m.bytes }))
                        .collect::<Vec<_>>(),
                }));
            }
            Ok(json!({ "deleted": [], "kept": [], "failed": [], "memory": [] }))
        }
        "previewDeletion" => {
            let ws = ctx.workspace_path();
            let session_id = ctx
                .param_str("sessionId")
                .or_else(|| ctx.param_str("taskId"))
                .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?;
            if let Ok(Some(kernel)) = ctx.bridge.ensure_kernel()
                && let Ok(raw) = kernel.deletion_preview(&ws, session_id)
                && let Ok(view) = deletion::parse_deletion_preview(&raw)
            {
                return Ok(json!({
                    "taskId": view.session_id,
                    "revision": view.revision,
                    "sessionIds": view.session_ids,
                    "deletedFiles": view.deleted_files,
                    "blockedReason": view.blocked_reason,
                    "incomplete": view.incomplete,
                    "completed": view.completed,
                }));
            }
            Ok(Value::Null)
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported storage method: {method}"
        ))),
    }
}

fn handle_get_network_capture_snapshot() -> RpcResult {
    let snap = match resource_monitor::network_capture_snapshot() {
        Ok(snap) => snap,
        Err(_) => {
            let id = resource_monitor::capture_id_for_now();
            resource_monitor::start_network_capture(&id);
            resource_monitor::network_capture_snapshot().unwrap_or(
                resource_monitor::NetworkCaptureSnapshot {
                    capture_id: id,
                    records: Vec::new(),
                    dropped: 0,
                },
            )
        }
    };
    let records: Vec<Value> = snap
        .records
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "timestamp": r.timestamp,
                "processType": r.process_type,
                "pid": r.pid,
                "method": r.method,
                "url": r.url,
            })
        })
        .collect();
    Ok(json!({
        "captureId": snap.capture_id,
        "records": records,
        "dropped": snap.dropped,
    }))
}

fn handle_clear_network_capture() -> RpcResult {
    let new_id = resource_monitor::capture_id_for_now();
    if resource_monitor::network_capture_snapshot().is_ok() {
        resource_monitor::clear_network_capture(&new_id);
    } else {
        resource_monitor::start_network_capture(&new_id);
    }
    Ok(Value::Null)
}

fn dispatch_network_service(_ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getSnapshot" | "getNetworkCaptureSnapshot" => handle_get_network_capture_snapshot(),
        "clear" | "clearNetworkCapture" => handle_clear_network_capture(),
        "getRuntimeEnv" => {
            let settings = crate::settings::load_settings();
            let env_pairs = crate::network::agent_network_env(&settings);
            let mut obj = Map::new();
            for (k, v) in env_pairs {
                obj.insert(k, Value::String(v));
            }
            Ok(Value::Object(obj))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported network method: {method}"
        ))),
    }
}

// ── 10. Gen-UI Service ─────────────────────────────────────────────────────

fn is_valid_gen_ui_html_path(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.contains(['\0', '\r', '\n'])
        || raw.split(['/', '\\']).any(|seg| seg == "..")
    {
        return false;
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return false;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(stem) = file_name.strip_suffix(".html") else {
        return false;
    };
    if stem.is_empty() || stem.starts_with('-') || stem.ends_with('-') || stem.contains("--") {
        return false;
    }
    stem.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn gen_ui_scope_key(target: &Value) -> Result<String, RpcError> {
    let ws = target
        .get("workspaceIdentity")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            target
                .get("workspacePath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| RpcError::invalid_params("missing workspacePath"))?;
    let session_id = target
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?;
    Ok(format!("{ws}\0{session_id}"))
}

fn dispatch_gen_ui_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "readDocument" => {
            let path_str = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing gen-ui document path"))?;
            if !is_valid_gen_ui_html_path(path_str) {
                return Err(RpcError::invalid_params(
                    "invalid gen-ui html path (expected absolute lowercase-hyphenated .html)",
                ));
            }
            let canonical = fs::canonicalize(path_str).map_err(|error| {
                RpcError::invalid_params(format!("document not found: {error}"))
            })?;
            let meta = fs::metadata(&canonical).map_err(|e| RpcError::internal(e.to_string()))?;
            if !meta.is_file() {
                return Err(RpcError::invalid_params("gen-ui path is not a file"));
            }
            if meta.len() as usize > GEN_UI_HTML_MAX_BYTES {
                return Err(RpcError::invalid_params(
                    "gen-ui document exceeds 5 MB limit",
                ));
            }
            let html =
                fs::read_to_string(&canonical).map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({
                "path": path_str,
                "html": html,
            }))
        }
        "prepareSandbox" => {
            let ws = resolve_workspace_dir(ctx);
            let session_id = ctx
                .param_str("sessionId")
                .ok_or_else(|| RpcError::invalid_params("missing sessionId"))?;
            let path = ctx
                .param_str("path")
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let html = raw_param_str(ctx, "html")
                .ok_or_else(|| RpcError::invalid_params("missing html"))?;
            if html.len() > GEN_UI_HTML_MAX_BYTES {
                return Err(RpcError::invalid_params("gen-ui html exceeds 5 MB limit"));
            }
            let owner_id = ctx
                .param_u64("ownerWebContentsId")
                .map(|v| v as i64)
                .filter(|v| *v > 0)
                .unwrap_or_else(|| ctx.bridge.instance_id() as i64);
            let instance_key = ctx.param_str("instanceKey").unwrap_or(path);
            let ws_key = ctx
                .param_str("workspaceIdentity")
                .map(str::to_owned)
                .unwrap_or_else(|| ws.to_string_lossy().into_owned());
            let idemp_key = format!("gen-ui\0{owner_id}\0{ws_key}\0{session_id}\0{instance_key}");
            let csp_header = build_plugin_sandbox_csp(None, None, true);
            let instance = PluginUiInstance {
                runtime_id: format!("gen-ui-{}", ctx.bridge.instance_id()),
                generation: 1,
                app_identity: sha256_hex(format!("gen-ui:{ws_key}:{session_id}:{path}").as_bytes()),
                token: random_hex(24),
            };
            Ok(register_sandbox_document(
                ctx,
                &idemp_key,
                instance,
                csp_header,
                html.to_owned(),
                "persist:gen-ui".to_owned(),
                None,
            ))
        }
        "getState" => {
            let target = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing gen-ui state target"))?;
            let scope_key = gen_ui_scope_key(target)?;
            let path = target
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing path"))?;
            let store = gen_ui_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            Ok(store
                .entries
                .get(&(scope_key, path.to_owned()))
                .cloned()
                .unwrap_or(Value::Null))
        }
        "setState" => {
            let input = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing setState input"))?;
            let target = input
                .get("target")
                .ok_or_else(|| RpcError::invalid_params("missing target"))?;
            let state = input
                .get("state")
                .ok_or_else(|| RpcError::invalid_params("missing state"))?;
            let scope_key = gen_ui_scope_key(target)?;
            let path = target
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid_params("missing target.path"))?;
            let normalized = json!({
                "modelContent": state.get("modelContent").cloned().unwrap_or(Value::Null),
                "privateContent": state.get("privateContent").cloned().unwrap_or(Value::Null),
            });
            let serialized = serde_json::to_string(&normalized)
                .map_err(|e| RpcError::internal(e.to_string()))?;
            if serialized.len() > GEN_UI_STATE_MAX_BYTES {
                return Err(RpcError::invalid_params(
                    "gen-ui widget state exceeds 16 KiB",
                ));
            }
            {
                let mut store = gen_ui_store()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let key = (scope_key.clone(), path.to_owned());
                if !store.entries.contains_key(&key) {
                    let scope_count = store
                        .entries
                        .keys()
                        .filter(|(sk, _)| *sk == scope_key)
                        .count();
                    if scope_count >= GEN_UI_STATE_MAX_ENTRIES {
                        return Err(RpcError::invalid_params(
                            "gen-ui widget state entry limit exceeded",
                        ));
                    }
                }
                store.entries.insert(key, normalized.clone());
            }
            ctx.bridge.push_service_event(
                "gen-ui",
                "onStateChanged",
                json!({
                    "target": target,
                    "state": normalized,
                }),
                None,
            );
            Ok(Value::Null)
        }
        "listState" => {
            let scope = ctx
                .arg(0)
                .ok_or_else(|| RpcError::invalid_params("missing gen-ui scope"))?;
            let scope_key = gen_ui_scope_key(scope)?;
            let store = gen_ui_store()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut entries: Vec<(String, Value)> = store
                .entries
                .iter()
                .filter(|((sk, _), _)| *sk == scope_key)
                .map(|((_, path), state)| (path.clone(), state.clone()))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let list: Vec<Value> = entries
                .into_iter()
                .map(|(path, state)| json!({ "path": path, "state": state }))
                .collect();
            Ok(Value::Array(list))
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported gen-ui method: {method}"
        ))),
    }
}

// ── 11. Window Project Changes ─────────────────────────────────────────────

fn dispatch_window_project_changes_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    match method {
        "getCapabilities" => Ok(json!({ "version": 1 })),
        "getSnapshot" | "getChanges" | "listChanges" => {
            let ws = ctx.workspace_path();
            match crate::git::load_status(&ws) {
                Ok(status) => {
                    let changes: Vec<Value> = status
                        .changes
                        .into_iter()
                        .map(|c| {
                            json!({
                                "path": c.path,
                                "origPath": c.orig_path,
                                "staged": c.staged,
                                "unstaged": c.unstaged,
                                "untracked": c.untracked,
                                "conflict": c.conflict,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "branch": status.branch,
                        "detached": status.detached,
                        "upstream": status.upstream,
                        "ahead": status.ahead,
                        "behind": status.behind,
                        "changes": changes,
                    }))
                }
                Err(_) => Ok(json!({
                    "branch": Value::Null,
                    "detached": false,
                    "upstream": Value::Null,
                    "ahead": 0,
                    "behind": 0,
                    "changes": [],
                })),
            }
        }
        _ => Err(RpcError::invalid_params(format!(
            "unsupported window-project-changes method: {method}"
        ))),
    }
}

// ── 12. Provider Provisioning Target (with AES-256-GCM enc:v2 & rollback) ──

fn load_or_create_v2_install_key(
    credentials_path: &Path,
) -> Result<[u8; CREDENTIAL_KEY_BYTES], String> {
    if let Ok(secret) = std::env::var("NIBI_CREDENTIAL_SECRET") {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            let digest = Sha256::digest(trimmed.as_bytes());
            let mut key = [0u8; CREDENTIAL_KEY_BYTES];
            key.copy_from_slice(&digest);
            return Ok(key);
        }
    }
    let parent = credentials_path.parent().unwrap_or_else(|| Path::new(""));
    let key_path = if parent.file_name().and_then(|n| n.to_str()) == Some("v2") {
        parent
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("machine")
            .join("credential-v2.key")
    } else {
        parent.join("credential-v2.key")
    };
    if let Ok(existing) = fs::read_to_string(&key_path) {
        let raw = existing.trim();
        if !raw.is_empty() {
            let bytes = BASE64URL_NO_PAD
                .decode(raw)
                .map_err(|_| "invalid credential install key format".to_owned())?;
            return bytes
                .try_into()
                .map_err(|_| "invalid credential install key length".to_owned());
        }
    }
    let mut key = [0u8; CREDENTIAL_KEY_BYTES];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| "failed to generate credential install key".to_owned())?;
    let encoded = BASE64URL_NO_PAD.encode(key);
    write_bytes_atomic(&key_path, encoded.as_bytes())?;
    Ok(key)
}

fn encrypt_credential_v2(credentials_path: &Path, plaintext: &str) -> Result<String, String> {
    let key_bytes = load_or_create_v2_install_key(credentials_path)?;
    let mut iv = [0u8; CREDENTIAL_IV_BYTES];
    SystemRandom::new()
        .fill(&mut iv)
        .map_err(|_| "failed to generate credential nonce".to_owned())?;
    let key = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map(LessSafeKey::new)
        .map_err(|_| "failed to initialize AES-256-GCM key".to_owned())?;
    let mut buffer = plaintext.as_bytes().to_vec();
    let tag = key
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut buffer)
        .map_err(|_| "credential encryption failed".to_owned())?;
    let tag_bytes = tag.as_ref();
    if tag_bytes.len() != CREDENTIAL_TAG_BYTES {
        return Err("unexpected AES-256-GCM tag length".to_owned());
    }
    Ok(format!(
        "{CREDENTIAL_PREFIX_V2}{}.{}.{}",
        BASE64URL_NO_PAD.encode(iv),
        BASE64URL_NO_PAD.encode(tag_bytes),
        BASE64URL_NO_PAD.encode(&buffer),
    ))
}

fn restore_file_backup(path: &Path, backup: &Option<Vec<u8>>) -> Result<(), String> {
    match backup {
        Some(bytes) => write_bytes_atomic(path, bytes),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("rollback remove failed: {error}")),
        },
    }
}

fn dispatch_provider_provisioning_target_service(ctx: &RpcContext<'_>, method: &str) -> RpcResult {
    if method != "apply" {
        return Err(RpcError::invalid_params(format!(
            "unsupported provider-provisioning-target method: {method}"
        )));
    }
    let envelope = ctx
        .arg(0)
        .ok_or_else(|| RpcError::invalid_params("missing provisioning envelope"))?;
    let schema_version = envelope
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let sync_id = envelope
        .get("syncId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RpcError::invalid_params("missing syncId"))?
        .to_owned();

    if !matches!(schema_version, 1 | 2) {
        return Ok(json!({
            "syncId": sync_id,
            "status": "unsupported",
            "personalProviderCount": 0,
            "credentialCount": 0,
            "errorMessage": format!("unsupported provisioning schemaVersion: {schema_version}"),
            "errorCode": "capability-unavailable",
            "rolledBack": false,
        }));
    }

    let Some(personal_config) = envelope.get("personalConfig").and_then(Value::as_object) else {
        return Err(RpcError::invalid_params("missing personalConfig"));
    };
    let provider_rules = personal_config
        .get("providerConfigRules")
        .and_then(|v| v.get("providerRules"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let credentials_arr = envelope
        .get("credentials")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if credentials_arr.len() > 256 {
        return Err(RpcError::invalid_params(
            "credentials exceeds maximum 256 entries",
        ));
    }
    if schema_version == 2
        && credentials_arr
            .iter()
            .any(|c| c.get("scope").and_then(Value::as_str) != Some("oauth-session"))
    {
        return Err(RpcError::invalid_params(
            "Provisioning v2 only accepts OAuth credentials",
        ));
    }

    let personal_provider_count = provider_rules.len();
    let credential_count = credentials_arr.len();

    let Some(shell) = ShellPaths::resolve() else {
        return Ok(json!({
            "syncId": sync_id,
            "status": "failed",
            "personalProviderCount": 0,
            "credentialCount": 0,
            "errorMessage": "config directory unavailable",
            "errorCode": "target-write-failed",
            "rolledBack": false,
        }));
    };

    let state_path = shell.config_dir().join("provider-provisioning-state.json");
    let sync_key = (state_path.clone(), sync_id.clone());
    let already_rev = applied_provisioning_sync_ids()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&sync_key)
        .cloned()
        .or_else(|| {
            read_json_object_or_empty(&state_path)
                .ok()
                .and_then(|m| m.get(&sync_id).and_then(Value::as_str).map(str::to_owned))
        });
    if let Some(rev) = already_rev {
        return Ok(json!({
            "syncId": sync_id,
            "status": "already-applied",
            "personalProviderCount": personal_provider_count,
            "credentialCount": credential_count,
            "configRevision": rev,
            "rolledBack": false,
        }));
    }

    let provider_path = shell.provider_config_file();
    let credentials_path = shell.credentials_file();
    let settings_path = shell.settings_file();

    let backup_provider = fs::read(&provider_path).ok();
    let backup_credentials = fs::read(&credentials_path).ok();
    let backup_settings = fs::read(&settings_path).ok();

    let apply_result: Result<String, String> = (|| {
        let mut provider_doc = read_json_object_or_empty(&provider_path)?;
        let next_rev = provider_doc
            .get("revision")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let rev_str = format!("rev-{next_rev}");
        provider_doc
            .entry("schemaVersion".to_owned())
            .or_insert_with(|| json!(1));
        provider_doc.insert("revision".to_owned(), json!(next_rev));
        provider_doc.insert("configRevision".to_owned(), json!(rev_str));
        provider_doc.insert("syncId".to_owned(), json!(sync_id));
        let config_val = provider_doc
            .entry("config".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !config_val.is_object() {
            *config_val = Value::Object(Map::new());
        }
        if let Some(config_obj) = config_val.as_object_mut() {
            if let Some(mut rules) = personal_config.get("providerConfigRules").cloned() {
                if let Some(arr) = rules.get_mut("providerRules").and_then(Value::as_array_mut) {
                    for rule in arr {
                        if let Some(access) = rule
                            .get_mut("config")
                            .and_then(|c| c.get_mut("access"))
                            .and_then(Value::as_object_mut)
                        {
                            access.remove("apiKey");
                        }
                    }
                }
                config_obj.insert("providerConfigRules".to_owned(), rules);
            }
            if let Some(model_rules) = personal_config.get("modelConfigRules") {
                config_obj.insert("modelConfigRules".to_owned(), model_rules.clone());
            }
            if let Some(order) = personal_config.get("providerOrder") {
                config_obj.insert("providerOrder".to_owned(), order.clone());
            }
            if let Some(default_sel) = personal_config.get("defaultModelSelection") {
                config_obj.insert("defaultModelSelection".to_owned(), default_sel.clone());
            }
        }
        write_json_atomic(&provider_path, &Value::Object(provider_doc))?;

        if !credentials_arr.is_empty() {
            let mut cred_doc = read_json_object_or_empty(&credentials_path)?;
            for entry in &credentials_arr {
                let Some(key) = entry
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let value = entry.get("value").and_then(Value::as_str).unwrap_or("");
                if value.is_empty() {
                    cred_doc.remove(key);
                } else {
                    let encrypted = encrypt_credential_v2(&credentials_path, value)?;
                    cred_doc.insert(key.to_owned(), Value::String(encrypted));
                }
            }
            write_json_atomic(&credentials_path, &Value::Object(cred_doc))?;
        }

        let mut setting_updates: Vec<(&str, Option<Value>)> = Vec::new();
        if let Some(default_sel) = personal_config.get("defaultModelSelection") {
            setting_updates.push(("defaultModelSelection", Some(default_sel.clone())));
        }
        if let Some(acct) = envelope.get("accountSettings").and_then(Value::as_object) {
            if let Some(domain) = acct.get("providerFamilyDomain") {
                setting_updates.push(("providerFamilyDomain", Some(domain.clone())));
            }
            if let Some(sels) = acct.get("providerFamilyConnectionSelections") {
                setting_updates.push(("providerFamilyConnectionSelections", Some(sels.clone())));
            }
        }
        if !setting_updates.is_empty() {
            let _ = crate::settings::update_fields(&setting_updates);
        }

        let mut state_doc = read_json_object_or_empty(&state_path).unwrap_or_default();
        state_doc.insert(sync_id.clone(), Value::String(rev_str.clone()));
        let _ = write_json_atomic(&state_path, &Value::Object(state_doc));

        Ok(rev_str)
    })();

    match apply_result {
        Ok(rev_str) => {
            applied_provisioning_sync_ids()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(sync_key, rev_str.clone());
            let connected_kernel = ctx
                .bridge
                .host()
                .lock()
                .ok()
                .and_then(|host| host.kernel().cloned());
            if let Some(kernel) = connected_kernel {
                let _ = kernel.refresh_provider_registry();
            }
            ctx.bridge.push_service_event(
                "provider-settings",
                "onDidChange",
                json!({ "syncId": sync_id, "configRevision": rev_str }),
                None,
            );
            ctx.bridge.push_service_event(
                "model-selection",
                "onDidChange",
                json!({ "syncId": sync_id, "configRevision": rev_str }),
                None,
            );
            Ok(json!({
                "syncId": sync_id,
                "status": "applied",
                "personalProviderCount": personal_provider_count,
                "credentialCount": credential_count,
                "configRevision": rev_str,
                "rolledBack": false,
            }))
        }
        Err(error) => {
            let rb1 = restore_file_backup(&provider_path, &backup_provider);
            let rb2 = restore_file_backup(&credentials_path, &backup_credentials);
            let rb3 = restore_file_backup(&settings_path, &backup_settings);
            let rolled_back = rb1.is_ok() && rb2.is_ok() && rb3.is_ok();
            let status = if rolled_back {
                "failed"
            } else {
                "rollback_failed"
            };
            Ok(json!({
                "syncId": sync_id,
                "status": status,
                "personalProviderCount": 0,
                "credentialCount": 0,
                "errorMessage": error,
                "errorCode": "target-write-failed",
                "rolledBack": rolled_back,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_sandbox_id_for_windows_linux_and_rejects_traversal() {
        assert_eq!(
            extract_sandbox_id_from_uri("http://nibi-plugin-sandbox.localhost/sbx-1-2/index.html")
                .as_deref(),
            Some("sbx-1-2")
        );
        assert_eq!(
            extract_sandbox_id_from_uri("nibi-plugin-sandbox://sbx-1-2/index.html?v=1").as_deref(),
            Some("sbx-1-2")
        );
        assert_eq!(
            extract_sandbox_id_from_uri("nibi-plugin-sandbox://localhost/sbx-1-2/index.html")
                .as_deref(),
            Some("sbx-1-2")
        );
        assert_eq!(
            extract_sandbox_id_from_uri("/sbx-1-2/index.html").as_deref(),
            Some("sbx-1-2")
        );
        assert!(
            extract_sandbox_id_from_uri("nibi-plugin-sandbox://../escape/index.html").is_none()
        );
        assert!(extract_sandbox_id_from_uri("nibi-plugin-sandbox://bad\\id/index.html").is_none());
    }

    #[test]
    fn sandbox_registry_lookup_and_init_id_scoped_dispose() {
        let sandbox_id = format!("sbx-unit-{}", extensions::unique_stamp());
        {
            let mut guard = sandbox_registry()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.documents.insert(
                sandbox_id.clone(),
                SandboxDocumentEntry {
                    bridge_id: 999_999,
                    init_id: 7,
                    instance: PluginUiInstance {
                        runtime_id: "rt-1".to_owned(),
                        generation: 1,
                        app_identity: "a".repeat(64),
                        token: "tok".to_owned(),
                    },
                    mime_type: "text/html; charset=utf-8".to_owned(),
                    csp_header: build_plugin_sandbox_csp(None, None, false),
                    body_bytes: b"<h1>ok</h1>".to_vec(),
                    execution_active: false,
                },
            );
        }

        let uri = format!("nibi-plugin-sandbox://{sandbox_id}/index.html");
        let (mime, csp, bytes) = lookup_plugin_sandbox_document(&uri).expect("registered");
        assert_eq!(mime, "text/html; charset=utf-8");
        assert!(csp.contains("default-src 'none'"));
        assert_eq!(bytes, b"<h1>ok</h1>");

        // Stale initId must NOT dispose newer registration.
        assert!(!dispose_sandbox_entry(&sandbox_id, Some(6)));
        assert!(lookup_plugin_sandbox_document(&uri).is_some());

        // Matching initId disposes cleanly.
        assert!(dispose_sandbox_entry(&sandbox_id, Some(7)));
        assert!(lookup_plugin_sandbox_document(&uri).is_none());
    }

    #[test]
    fn builds_strict_csp_and_rejects_injected_directives() {
        let csp = build_plugin_sandbox_csp(
            Some(&json!({
                "connectDomains": ["https://api.example.com", "bad; script-src *"],
                "resourceDomains": ["cdn.example.com"]
            })),
            Some(&json!({ "wasmUnsafeEval": true })),
            false,
        );
        assert!(csp.contains("connect-src https://api.example.com;"));
        assert!(csp.contains("https://cdn.example.com"));
        assert!(csp.contains("'wasm-unsafe-eval'"));
        assert!(!csp.contains("script-src *"));
        assert!(!csp.contains("'unsafe-eval'"));
    }

    #[test]
    fn validates_gen_ui_html_paths() {
        let base = std::env::temp_dir();
        let valid = base.join("my-widget-1.html");
        let traversal = format!("{}/../escape.html", base.display());
        let upper = base.join("UpperCase.html");
        let non_html = base.join("not-html.txt");
        assert!(is_valid_gen_ui_html_path(&valid.to_string_lossy()));
        assert!(!is_valid_gen_ui_html_path("relative/my-widget.html"));
        assert!(!is_valid_gen_ui_html_path(&traversal));
        assert!(!is_valid_gen_ui_html_path(&upper.to_string_lossy()));
        assert!(!is_valid_gen_ui_html_path(&non_html.to_string_lossy()));
    }

    #[test]
    fn encrypt_credential_v2_roundtrips_with_credentials_module() {
        let dir = std::env::temp_dir().join(format!(
            "nibi-provisioning-cred-test-{}",
            extensions::unique_stamp()
        ));
        let v2_dir = dir.join(".nibi").join("v2");
        fs::create_dir_all(&v2_dir).expect("mkdir");
        let cred_path = v2_dir.join("credentials.json");
        let encrypted =
            encrypt_credential_v2(&cred_path, "sample-oauth-value-123").expect("encrypt");
        assert!(encrypted.starts_with(CREDENTIAL_PREFIX_V2));
        write_json_atomic(&cred_path, &json!({ "oauth:nibi:access_token": encrypted }))
            .expect("write");

        let decrypted =
            crate::credentials::load_credential_at(&cred_path, "oauth:nibi:access_token", &dir)
                .expect("decrypt");
        assert_eq!(decrypted.as_deref(), Some("sample-oauth-value-123"));
        let _ = fs::remove_dir_all(&dir);
    }
}
