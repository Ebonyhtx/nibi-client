//! 纯 Rust 插件与扩展能力沙箱宿主（W3-08b）。
//!
//! 在无 Node 环境下提供零 Node 依赖的插件执行与父进程能力裁决：
//! - 支持三类纯 Rust 执行形态：`NativeBinary`（受限子进程 stdio NDJSON）、
//!   `McpStdio`（标准 MCP stdio JSON-RPC 桥）、`DeclarativeSurface`（仅解析
//!   `ui.surfaces[]` 声明式投影，不启动子进程）；
//! - 启动与执行前强制复用 [`crate::plugin_security`] 的内容签名、成对验签撤销快照、
//!   包内容 hash 与付费 License 门禁（fail-closed）；
//! - 子进程环境严格白名单清洗，拒绝透传 `NIBI_API_KEY`、`AWS_*`、`GITHUB_TOKEN`
//!   及带敏感后缀的 `NIBI_PLUGIN_*` 凭据，并调用 [`crate::platform::hide_console`]；
//! - 父进程 [`RustCapabilityBroker`] 唯一裁决 5 项能力，复核 `plugin-grants.json`
//!   逐版本敏感能力授权并写审计记录，绝不信任子进程自证字段；
//! - 无 Node 时通过 [`select_host_backend`] 自动选择纯 Rust 后端，仅对显式声明需要
//!   `js_runtime` 的遗留插件返回结构化提示而不崩溃。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::extensions::{PluginRecord, append_plugin_audit, now_iso, unique_stamp};
use crate::platform::{ProcessJob, hide_console};
use crate::plugin_runtime::{
    EXTENSION_ACTIVATION_TIMEOUT_MS, EXTENSION_MAX_FILE_BYTES, RuntimeHandlers, RuntimeLogEntry,
    RuntimeTier, is_known_capability, is_sensitive_capability, plugin_data_dir,
    plugin_grants_cover, read_plugin_grants, requested_capability_grants, runtime_tier,
};
use crate::plugin_security::{
    CONTENT_SIGNING_DEFAULT_KID, CONTENT_SIGNING_PUBLIC_KEYS, LICENSE_PUBLIC_KEYS,
    PLUGIN_PACKAGE_HASH_PREFIX, PaidPluginFacts, REVOCATIONS_FILE, REVOCATIONS_SIGNATURE_FILE,
    RevocationAction, RevocationDocument, compute_plugin_package_hash, evaluate_paid_plugin,
    evaluate_revocation, load_signed_revocations_with_keys, now_ms,
    verify_content_signature_with_keys,
};
use crate::plugin_ui_bridge::{PluginUiSurface, parse_manifest_ui_surfaces};

const MAX_LOG_ENTRIES: usize = 100;
const MAX_LOG_CHARS: usize = 500;
const MAX_PROTOCOL_LINE_BYTES: usize = 2 * 1024 * 1024;
const SHUTDOWN_GRACE_TIMEOUT: Duration = Duration::from_secs(3);
const NOTIFICATION_MINUTE_WINDOW_MS: u64 = 60_000;
const NOTIFICATION_MINUTE_LIMIT: usize = 1;
const NOTIFICATION_DAY_WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
const NOTIFICATION_DAY_LIMIT: usize = 20;
const ALLOWED_ENV_KEYS: &[&str] = &["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TERM"];
#[cfg(windows)]
const ALLOWED_WINDOWS_ENV_KEYS: &[&str] = &["SYSTEMROOT", "WINDIR", "COMSPEC"];
const SECRET_ENV_SUBSTRINGS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "KEY",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "AUTH",
    "COOKIE",
    "PRIVATE",
    "CERT",
    "SESSION",
];
const SESSION_METADATA_FIELDS: &[&str] = &[
    "id",
    "sessionId",
    "title",
    "status",
    "state",
    "workspacePath",
    "workspaceIdentity",
    "createdAt",
    "updatedAt",
    "archived",
    "model",
    "unreadCount",
    "messageCount",
];

// ── 执行形态与无 Node 后端选型 ────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginExecutionKind {
    NativeBinary,
    McpStdio,
    DeclarativeSurface,
}

impl PluginExecutionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NativeBinary => "native_binary",
            Self::McpStdio => "mcp_stdio",
            Self::DeclarativeSurface => "declarative_surface",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostBackendSelection {
    RustNative {
        execution: PluginExecutionKind,
        fallback_from_node: bool,
    },
    LegacyNode {
        entry: String,
    },
    UnsupportedLegacyJs {
        entry: Option<String>,
        code: &'static str,
        message: String,
    },
    NoExecutableRuntime,
}

fn manifest_view(raw: &Value) -> Option<&Map<String, Value>> {
    let object = raw.as_object()?;
    if let Some(extension) = object
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|extensions| extensions.get("com.nibistudio.nibi"))
        .and_then(Value::as_object)
    {
        return Some(extension);
    }
    Some(object)
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn looks_like_js_entry(entry: &str) -> bool {
    let lower = entry.trim().to_ascii_lowercase();
    lower.ends_with(".js")
        || lower.ends_with(".mjs")
        || lower.ends_with(".cjs")
        || lower.ends_with(".ts")
        || lower.ends_with(".mts")
        || lower.ends_with(".cts")
}

fn manifest_has_ui_surfaces(view: &Map<String, Value>) -> bool {
    view.get("ui")
        .and_then(Value::as_object)
        .and_then(|ui| ui.get("surfaces"))
        .and_then(Value::as_array)
        .is_some_and(|surfaces| !surfaces.is_empty())
}

fn manifest_has_mcp_servers(view: &Map<String, Value>, root: Option<&Map<String, Value>>) -> bool {
    let has_in = |map: &Map<String, Value>| match map.get("mcpServers") {
        Some(Value::Object(obj)) => !obj.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        _ => false,
    };
    has_in(view) || root.is_some_and(has_in)
}

fn manifest_native_binary(view: &Map<String, Value>) -> Option<String> {
    non_empty_str(view.get("nativeBinary")).or_else(|| {
        view.get("runtime")
            .and_then(Value::as_object)
            .and_then(|runtime| non_empty_str(runtime.get("nativeBinary")))
    })
}

fn manifest_runtime_kind(view: &Map<String, Value>) -> Option<String> {
    view.get("runtime")
        .and_then(Value::as_object)
        .and_then(|runtime| non_empty_str(runtime.get("kind")))
        .map(|kind| kind.to_ascii_lowercase())
}

fn manifest_runtime_engine(view: &Map<String, Value>) -> Option<String> {
    view.get("runtime")
        .and_then(Value::as_object)
        .and_then(|runtime| non_empty_str(runtime.get("engine")))
        .map(|engine| engine.to_ascii_lowercase())
}

fn manifest_explicit_js_runtime(
    view: &Map<String, Value>,
    root: Option<&Map<String, Value>>,
) -> bool {
    let flag = |map: &Map<String, Value>, key: &str| {
        map.get(key).and_then(Value::as_bool).unwrap_or(false)
    };
    if flag(view, "js_runtime")
        || flag(view, "jsRuntime")
        || flag(view, "requiresJsRuntime")
        || root.is_some_and(|map| {
            flag(map, "js_runtime") || flag(map, "jsRuntime") || flag(map, "requiresJsRuntime")
        })
    {
        return true;
    }
    if let Some(runtime) = view.get("runtime").and_then(Value::as_object)
        && (flag(runtime, "js_runtime")
            || flag(runtime, "jsRuntime")
            || flag(runtime, "requiresJsRuntime"))
    {
        return true;
    }
    matches!(
        manifest_runtime_kind(view).as_deref(),
        Some("js" | "node" | "javascript")
    ) || matches!(
        manifest_runtime_engine(view).as_deref(),
        Some("node" | "js")
    )
}

fn manifest_entry(view: &Map<String, Value>) -> Option<String> {
    non_empty_str(view.get("runtimeEntry"))
        .or_else(|| non_empty_str(view.get("main")))
        .or_else(|| {
            view.get("runtime")
                .and_then(Value::as_object)
                .and_then(|runtime| non_empty_str(runtime.get("entry")))
        })
}

/// 按环境是否具备 Node 与插件清单选择宿主后端。
///
/// 无 Node 时优先回退纯 Rust 宿主（`NativeBinary` / `McpStdio` / `DeclarativeSurface`）；
/// 仅对显式要求 `js_runtime`（或仅有 JS 入口且无纯 Rust 替代形态）的遗留插件返回
/// 结构化 [`HostBackendSelection::UnsupportedLegacyJs`]，避免崩溃或静默跳过安全门禁。
pub fn select_host_backend(has_node: bool, manifest: &Value) -> HostBackendSelection {
    let root = manifest.as_object();
    let Some(view) = manifest_view(manifest) else {
        return HostBackendSelection::NoExecutableRuntime;
    };
    let runtime_kind = manifest_runtime_kind(view);
    let entry = manifest_entry(view);
    let has_native = manifest_native_binary(view).is_some()
        || matches!(
            runtime_kind.as_deref(),
            Some("native" | "native_binary" | "native-binary")
        );
    let has_mcp = manifest_has_mcp_servers(view, root)
        || matches!(
            runtime_kind.as_deref(),
            Some("mcp" | "mcp_stdio" | "mcp-stdio")
        );
    let has_surfaces = manifest_has_ui_surfaces(view)
        || matches!(
            runtime_kind.as_deref(),
            Some("declarative" | "declarative_surface" | "declarative-surface")
        );
    let explicit_js = manifest_explicit_js_runtime(view, root);
    let js_entry = entry.as_deref().is_some_and(looks_like_js_entry);

    if has_native {
        return HostBackendSelection::RustNative {
            execution: PluginExecutionKind::NativeBinary,
            fallback_from_node: !has_node && (explicit_js || js_entry),
        };
    }
    if has_mcp && !explicit_js {
        return HostBackendSelection::RustNative {
            execution: PluginExecutionKind::McpStdio,
            fallback_from_node: !has_node && js_entry,
        };
    }
    if explicit_js || (js_entry && !has_surfaces) {
        if has_node {
            return HostBackendSelection::LegacyNode {
                entry: entry.unwrap_or_else(|| "index.js".to_owned()),
            };
        }
        return HostBackendSelection::UnsupportedLegacyJs {
            entry,
            code: "legacy_js_runtime_unavailable",
            message: "当前环境未提供 Node 运行时，该遗留插件显式依赖 js_runtime，已在纯 Rust 宿主下安全跳过（fail-closed）。".to_owned(),
        };
    }
    if has_surfaces {
        return HostBackendSelection::RustNative {
            execution: PluginExecutionKind::DeclarativeSurface,
            fallback_from_node: !has_node,
        };
    }
    if let Some(candidate) = entry
        && !looks_like_js_entry(&candidate)
    {
        return HostBackendSelection::RustNative {
            execution: PluginExecutionKind::NativeBinary,
            fallback_from_node: false,
        };
    }
    HostBackendSelection::NoExecutableRuntime
}

// ── 安全门禁（复用 plugin_security.rs 与 plugin-grants.json） ──────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityGateFailure {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityGatePass {
    pub package_hash: Option<String>,
    pub warning: Option<String>,
}

pub struct SecurityGateContext<'a> {
    pub plugin_root: &'a Path,
    pub revocation_keys: &'a [(&'a str, &'a str)],
    pub revocation_default_kid: &'a str,
    pub license_keys: &'a [(&'a str, &'a str)],
    pub paid_facts: &'a PaidPluginFacts,
    pub manifest_payload: Option<&'a [u8]>,
    pub manifest_signature: Option<&'a str>,
    pub now_ms: u64,
}

impl<'a> SecurityGateContext<'a> {
    pub fn production(plugin_root: &'a Path, paid_facts: &'a PaidPluginFacts) -> Self {
        Self {
            plugin_root,
            revocation_keys: CONTENT_SIGNING_PUBLIC_KEYS,
            revocation_default_kid: CONTENT_SIGNING_DEFAULT_KID,
            license_keys: LICENSE_PUBLIC_KEYS,
            paid_facts,
            manifest_payload: None,
            manifest_signature: None,
            now_ms: now_ms(),
        }
    }
}

fn gate_fail(code: &'static str, message: impl Into<String>) -> SecurityGateFailure {
    SecurityGateFailure {
        code,
        message: message.into(),
    }
}

fn normalize_sha256_hash(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    trimmed
        .strip_prefix(PLUGIN_PACKAGE_HASH_PREFIX)
        .unwrap_or(&trimmed)
        .to_owned()
}

fn snapshot_entry_present(path: &Path) -> Result<bool, SecurityGateFailure> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(gate_fail(
            "revocation_snapshot_invalid",
            format!("读取撤销快照元信息失败（fail-closed）：{error}"),
        )),
    }
}

fn load_revocations_fail_closed(
    plugin_root: &Path,
    keys: &[(&str, &str)],
    default_kid: &str,
) -> Result<Option<RevocationDocument>, SecurityGateFailure> {
    let rev_exists = snapshot_entry_present(&plugin_root.join(REVOCATIONS_FILE))?;
    let sig_exists = snapshot_entry_present(&plugin_root.join(REVOCATIONS_SIGNATURE_FILE))?;
    if !rev_exists && !sig_exists {
        return Ok(None);
    }
    load_signed_revocations_with_keys(plugin_root, keys, default_kid)
        .map(Some)
        .ok_or_else(|| {
            gate_fail(
                "revocation_snapshot_invalid",
                "撤销列表快照或签名校验失败，拒绝加载插件（fail-closed）",
            )
        })
}

fn revocation_needs_hash(document: &RevocationDocument, plugin_id: &str) -> bool {
    let plugin_id = plugin_id.trim();
    document
        .entries
        .iter()
        .any(|entry| entry.plugin_id == plugin_id && entry.sha256.is_some())
}

/// 在任何插件启动或投影前执行完整安全门禁校验（fail-closed）。
pub fn verify_plugin_security_gate(
    plugin: &PluginRecord,
    ctx: &SecurityGateContext<'_>,
) -> Result<SecurityGatePass, SecurityGateFailure> {
    if plugin.revoked_action.as_deref() == Some("block") {
        let reason = plugin.revoked_reason.as_deref().unwrap_or("插件已被撤销");
        return Err(gate_fail("plugin_revoked", reason.to_owned()));
    }

    if let Some(signature) = ctx.manifest_signature {
        let Some(payload) = ctx.manifest_payload else {
            return Err(gate_fail(
                "invalid_content_signature",
                "缺少签名载荷，拒绝验签放行（fail-closed）",
            ));
        };
        if !verify_content_signature_with_keys(
            payload,
            signature,
            ctx.revocation_keys,
            ctx.revocation_default_kid,
        ) {
            return Err(gate_fail(
                "invalid_content_signature",
                "插件内容签名校验失败，拒绝执行",
            ));
        }
    }

    if plugin
        .capabilities
        .iter()
        .any(|capability| !is_known_capability(capability.trim()))
    {
        return Err(gate_fail(
            "unknown_capability",
            "插件声明了未知能力 ID，拒绝加载",
        ));
    }

    let revocations = load_revocations_fail_closed(
        ctx.plugin_root,
        ctx.revocation_keys,
        ctx.revocation_default_kid,
    )?;

    let mut effective_hash = plugin.package_hash.clone();
    let should_hash = plugin.package_hash.is_some()
        || revocations
            .as_ref()
            .is_some_and(|doc| revocation_needs_hash(doc, &plugin.id));
    if should_hash {
        let Some(root_path) = plugin.root_path.as_ref() else {
            return Err(gate_fail(
                "package_hash_missing_root",
                "缺少插件根目录，无法校验包内容 hash",
            ));
        };
        let computed = compute_plugin_package_hash(root_path)
            .map_err(|error| gate_fail("package_hash_failed", error))?;
        if let Some(expected) = plugin.package_hash.as_deref()
            && normalize_sha256_hash(expected) != normalize_sha256_hash(&computed)
        {
            return Err(gate_fail(
                "package_hash_mismatch",
                "插件包内容 hash 与已登记指纹不一致，拒绝执行",
            ));
        }
        effective_hash = Some(computed);
    }

    let mut warning = plugin
        .revoked_action
        .as_deref()
        .filter(|action| *action == "warn")
        .map(|_| {
            plugin
                .revoked_reason
                .clone()
                .unwrap_or_else(|| "插件命中撤销警告".to_owned())
        });
    if let Some(matched) = evaluate_revocation(
        revocations.as_ref(),
        &plugin.id,
        Some(&plugin.version),
        effective_hash.as_deref(),
    ) {
        match matched.action {
            RevocationAction::Block => {
                return Err(gate_fail(
                    "plugin_revoked",
                    matched
                        .reason
                        .unwrap_or_else(|| format!("插件 {} 已被安全撤销", plugin.id)),
                ));
            }
            RevocationAction::Warn => {
                warning = matched
                    .reason
                    .or_else(|| Some(format!("插件 {} 命中撤销警告", plugin.id)));
            }
        }
    }

    if plugin.paid {
        let decision =
            evaluate_paid_plugin(ctx.paid_facts, &plugin.name, ctx.now_ms, ctx.license_keys);
        if !decision.allowed {
            return Err(gate_fail(
                decision.reason.unwrap_or("license_denied"),
                decision.message,
            ));
        }
    }

    let official = matches!(plugin.trust.as_str(), "builtin" | "official");
    if !official {
        let sensitive: Vec<_> = requested_capability_grants(&plugin.capabilities)
            .into_iter()
            .filter(|grant| is_sensitive_capability(&grant.id))
            .collect();
        if !sensitive.is_empty() {
            let grants = read_plugin_grants(ctx.plugin_root);
            if !plugin_grants_cover(grants.plugins.get(&plugin.id), &plugin.version, &sensitive) {
                return Err(gate_fail(
                    "sensitive_capabilities_not_granted",
                    "插件当前版本尚未取得全部敏感能力授权",
                ));
            }
        }
    }

    Ok(SecurityGatePass {
        package_hash: effective_hash,
        warning,
    })
}

// ── 环境变量清洗与受限子进程 ──────────────────────────────────────────────

fn is_secret_plugin_env_key(key: &str) -> bool {
    let Some(suffix) = key.strip_prefix("NIBI_PLUGIN_") else {
        return false;
    };
    let upper = suffix.to_ascii_uppercase();
    SECRET_ENV_SUBSTRINGS
        .iter()
        .any(|needle| upper.contains(needle))
}

fn is_allowed_passthrough_env(key: &str) -> bool {
    if ALLOWED_ENV_KEYS.contains(&key) {
        return true;
    }
    #[cfg(windows)]
    if ALLOWED_WINDOWS_ENV_KEYS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(key))
    {
        return true;
    }
    key.starts_with("NIBI_PLUGIN_") && !is_secret_plugin_env_key(key)
}

/// 严格按白名单清洗插件子进程环境变量。
///
/// 绝不透传 `NIBI_API_KEY`、`AWS_*`、`GITHUB_TOKEN` 等宿主凭据；
/// `NIBI_PLUGIN_*` 也剔除含 `TOKEN`/`KEY`/`SECRET`/`PASSWORD`/`AUTH` 等后缀的变量，
/// 并在清洗后由宿主覆盖写入受控身份变量。
pub fn sanitize_plugin_env(
    source_env: &[(String, String)],
    injected: &[(String, String)],
) -> BTreeMap<String, String> {
    let mut cleaned = BTreeMap::new();
    for (key, value) in source_env {
        if key.contains('\0') || value.contains('\0') {
            continue;
        }
        if is_allowed_passthrough_env(key) {
            cleaned.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in injected {
        if key.contains('\0') || value.contains('\0') {
            continue;
        }
        cleaned.insert(key.clone(), value.clone());
    }
    cleaned
}

fn resolve_contained_file(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = relative.trim();
    if relative.is_empty() || relative.contains('\0') {
        return Err("插件入口路径为空或含非法字符".to_owned());
    }
    let path = Path::new(relative);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        return Err("插件入口路径不得逃逸插件根目录".to_owned());
    }
    let canonical_root =
        fs::canonicalize(root).map_err(|error| format!("插件根目录不可用：{error}"))?;
    let canonical_entry = fs::canonicalize(canonical_root.join(path))
        .map_err(|error| format!("插件入口文件不可用：{error}"))?;
    if !canonical_entry.starts_with(&canonical_root) || !canonical_entry.is_file() {
        return Err("插件入口必须为插件根目录内的真实文件".to_owned());
    }
    Ok(canonical_entry)
}

fn ensure_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| format!("创建插件数据目录失败：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("设置插件数据目录权限失败：{error}"))?;
    }
    Ok(())
}

fn read_bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().map_err(|error| error.to_string())?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(pos) = available.iter().position(|byte| *byte == b'\n') {
            let chunk = &available[..pos];
            total = total.saturating_add(chunk.len());
            if total > limit {
                reader.consume(pos + 1);
                return Err("protocol_line_too_large".to_owned());
            }
            buf.extend_from_slice(chunk);
            reader.consume(pos + 1);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        let chunk_len = available.len();
        total = total.saturating_add(chunk_len);
        if total > limit {
            reader.consume(chunk_len);
            // 丢弃本行剩余字节，避免后续行解析错位。
            loop {
                let rest = reader.fill_buf().map_err(|error| error.to_string())?;
                if rest.is_empty() {
                    break;
                }
                if let Some(pos) = rest.iter().position(|byte| *byte == b'\n') {
                    reader.consume(pos + 1);
                    break;
                }
                let consumed = rest.len();
                reader.consume(consumed);
            }
            return Err("protocol_line_too_large".to_owned());
        }
        buf.extend_from_slice(available);
        reader.consume(chunk_len);
    }
}

// ── 父进程能力裁决（RustCapabilityBroker） ────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustPluginSpec {
    pub id: String,
    pub name: String,
    pub version: String,
    pub trust: String,
    pub tier: RuntimeTier,
    pub root_path: PathBuf,
    pub data_path: PathBuf,
    pub granted: Vec<String>,
}

impl RustPluginSpec {
    pub fn from_record(plugin_root: &Path, plugin: &PluginRecord) -> Result<Self, String> {
        let root_path = plugin
            .root_path
            .as_ref()
            .ok_or_else(|| "缺少插件根目录".to_owned())?;
        let canonical_root =
            fs::canonicalize(root_path).map_err(|error| format!("插件根目录不可用：{error}"))?;
        let granted = requested_capability_grants(&plugin.capabilities)
            .into_iter()
            .map(|grant| grant.id)
            .collect();
        Ok(Self {
            id: plugin.id.clone(),
            name: plugin.name.clone(),
            version: plugin.version.clone(),
            trust: plugin.trust.clone(),
            tier: runtime_tier(&plugin.trust),
            root_path: canonical_root,
            data_path: plugin_data_dir(plugin_root, &plugin.id),
            granted,
        })
    }

    pub fn is_official(&self) -> bool {
        matches!(self.trust.as_str(), "builtin" | "official")
    }
}

/// 纯 Rust 父进程能力裁决器；所有权限判断、文件边界、敏感文件拒绝、通知限流与审计均在此处完成。
pub struct RustCapabilityBroker {
    plugin_root: PathBuf,
    workspace: PathBuf,
    handlers: RuntimeHandlers,
    notification_times: Mutex<HashMap<String, VecDeque<u64>>>,
    settings_lock: Mutex<()>,
}

impl RustCapabilityBroker {
    pub fn new(plugin_root: PathBuf, workspace: PathBuf, handlers: RuntimeHandlers) -> Self {
        Self {
            plugin_root,
            workspace,
            handlers,
            notification_times: Mutex::new(HashMap::new()),
            settings_lock: Mutex::new(()),
        }
    }

    fn audit(&self, spec: &RustPluginSpec, capability: &str, event_type: &str) {
        append_plugin_audit(
            &self.plugin_root,
            json!({
                "at": now_iso(),
                "capability": capability,
                "pluginId": spec.id,
                "type": event_type,
                "version": spec.version,
                "hostBackend": "rust",
            }),
        );
    }

    fn check_capability_authorized(
        &self,
        spec: &RustPluginSpec,
        capability: &str,
    ) -> Result<(), String> {
        if !is_known_capability(capability) {
            return Err("Capability is unknown".to_owned());
        }
        if !spec.granted.iter().any(|granted| granted == capability) {
            return Err("Capability is not granted".to_owned());
        }
        // 非官方插件的敏感能力每次调用都复核 plugin-grants.json，确保撤销立即生效。
        if !spec.is_official() && is_sensitive_capability(capability) {
            let grants = read_plugin_grants(&self.plugin_root);
            let required = [crate::plugin_runtime::CapabilityGrant::workspace(
                capability,
            )];
            if !plugin_grants_cover(grants.plugins.get(&spec.id), &spec.version, &required) {
                return Err("Capability grant missing or revoked".to_owned());
            }
        }
        Ok(())
    }

    pub fn invoke(
        &self,
        spec: &RustPluginSpec,
        capability: &str,
        params: Option<&Map<String, Value>>,
        now_ms_value: u64,
    ) -> Result<Value, String> {
        if let Err(error) = self.check_capability_authorized(spec, capability) {
            self.audit(spec, capability, "capability_denied");
            return Err(error);
        }
        let result = match capability {
            "nibi.workspace.files.read" => read_workspace_file_sandboxed(&self.workspace, params),
            "nibi.sessions.read" => self.read_sessions_metadata(params),
            "nibi.settings.own" => self.handle_own_settings(spec, params),
            "nibi.notifications.show" => self.show_notification(spec, params, now_ms_value),
            "nibi.ui.view" => self.open_ui_view(spec, params),
            _ => Err("capability_unavailable".to_owned()),
        };
        match &result {
            Ok(_) => self.audit(spec, capability, "capability_invoked"),
            Err(error) if error != "rate_limited" => {
                self.audit(spec, capability, "capability_denied");
            }
            Err(_) => {}
        }
        result
    }

    fn read_sessions_metadata(&self, params: Option<&Map<String, Value>>) -> Result<Value, String> {
        let Some(handler) = &self.handlers.read_sessions else {
            return Err("capability_unavailable".to_owned());
        };
        let limit = params
            .and_then(|map| map.get("limit"))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(1.0, 100.0).floor() as u32);
        let raw = handler(limit)?;
        Ok(project_sessions_metadata(raw))
    }

    fn open_ui_view(
        &self,
        spec: &RustPluginSpec,
        params: Option<&Map<String, Value>>,
    ) -> Result<Value, String> {
        let Some(handler) = &self.handlers.open_view else {
            return Err("capability_unavailable".to_owned());
        };
        let surface_id = params
            .and_then(|map| map.get("surfaceId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if surface_id.is_empty() {
            return Err("invalid_params".to_owned());
        }
        handler(&spec.id, surface_id)?;
        Ok(Value::Null)
    }

    fn handle_own_settings(
        &self,
        spec: &RustPluginSpec,
        params: Option<&Map<String, Value>>,
    ) -> Result<Value, String> {
        let _guard = self
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let op = params
            .and_then(|map| map.get("op"))
            .and_then(Value::as_str)
            .unwrap_or("get");
        let data_dir = plugin_data_dir(&self.plugin_root, &spec.id);
        let settings_path = data_dir.join("settings.json");
        if fs::symlink_metadata(&settings_path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err("settings_path_symlink_denied".to_owned());
        }
        let mut current = read_settings_object(&settings_path);
        match op {
            "get" => Ok(Value::Object(current)),
            "set" => {
                let Some(patch) = params
                    .and_then(|map| map.get("patch"))
                    .and_then(Value::as_object)
                else {
                    return Err("invalid_params".to_owned());
                };
                for (key, value) in patch {
                    if !key.trim().is_empty() {
                        current.insert(key.clone(), value.clone());
                    }
                }
                write_settings_atomic(&data_dir, &settings_path, &current)?;
                Ok(Value::Object(current))
            }
            _ => Err("invalid_params".to_owned()),
        }
    }

    fn show_notification(
        &self,
        spec: &RustPluginSpec,
        params: Option<&Map<String, Value>>,
        now_ms_value: u64,
    ) -> Result<Value, String> {
        let title = params
            .and_then(|map| map.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        // 先校验参数再消费限流配额，避免空标题误消耗每分钟 1 次窗口。
        if title.is_empty() {
            return Err("invalid_params".to_owned());
        }
        let body = params
            .and_then(|map| map.get("body"))
            .and_then(Value::as_str);
        {
            let mut map = self
                .notification_times
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let times = map.entry(spec.id.clone()).or_default();
            times.retain(|&ts| now_ms_value.saturating_sub(ts) < NOTIFICATION_DAY_WINDOW_MS);
            let last_minute = times
                .iter()
                .filter(|&&ts| now_ms_value.saturating_sub(ts) < NOTIFICATION_MINUTE_WINDOW_MS)
                .count();
            if last_minute >= NOTIFICATION_MINUTE_LIMIT || times.len() >= NOTIFICATION_DAY_LIMIT {
                return Err("rate_limited".to_owned());
            }
            times.push_back(now_ms_value);
        }
        if let Some(handler) = &self.handlers.show_notification {
            handler(&spec.id, title, body)?;
        }
        Ok(Value::Null)
    }
}

fn project_session_object(object: &Map<String, Value>) -> Value {
    let mut projected = Map::new();
    for field in SESSION_METADATA_FIELDS {
        if let Some(value) = object.get(*field) {
            projected.insert((*field).to_owned(), value.clone());
        }
    }
    Value::Object(projected)
}

fn project_sessions_metadata(raw: Value) -> Value {
    match raw {
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .filter_map(|item| item.as_object().map(project_session_object))
                .collect(),
        ),
        Value::Object(mut obj) => {
            if let Some(items) = obj.remove("sessions").and_then(|v| match v {
                Value::Array(list) => Some(list),
                _ => None,
            }) {
                let sessions: Vec<Value> = items
                    .into_iter()
                    .filter_map(|item| item.as_object().map(project_session_object))
                    .collect();
                json!({ "sessions": sessions })
            } else {
                project_session_object(&obj)
            }
        }
        _ => json!([]),
    }
}

fn read_settings_object(path: &Path) -> Map<String, Value> {
    let Ok(text) = fs::read_to_string(path) else {
        return Map::new();
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_settings_atomic(
    data_dir: &Path,
    target_path: &Path,
    settings: &Map<String, Value>,
) -> Result<(), String> {
    ensure_private_dir(data_dir)?;
    let canonical_dir =
        fs::canonicalize(data_dir).map_err(|error| format!("插件数据目录不可用：{error}"))?;
    let temporary = canonical_dir.join(format!(".settings.{}.tmp", unique_stamp()));
    let body = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(settings.clone()))
            .map_err(|error| error.to_string())?
    );
    #[cfg(unix)]
    let write_result = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .and_then(|mut file| file.write_all(body.as_bytes()))
    };
    #[cfg(not(unix))]
    let write_result = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temporary)
        .and_then(|mut file| file.write_all(body.as_bytes()));
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("写入插件设置失败：{error}"));
    }
    if let Err(error) = fs::rename(&temporary, target_path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("替换插件设置失败：{error}"));
    }
    Ok(())
}

fn normalize_relative_request(requested: &str) -> Result<Vec<String>, String> {
    if requested.trim().is_empty()
        || requested.contains('\0')
        || Path::new(requested).is_absolute()
        || requested.starts_with('/')
        || requested.starts_with('\\')
        || requested.as_bytes().get(1) == Some(&b':')
    {
        return Err("Path escapes workspace roots".to_owned());
    }
    let mut parts = Vec::new();
    for part in requested.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("Path escapes workspace roots".to_owned());
                }
            }
            other => parts.push(other.to_owned()),
        }
    }
    if parts.is_empty() {
        return Err("Requested path is not a file".to_owned());
    }
    Ok(parts)
}

fn is_sensitive_ssh_key_name(lower: &str) -> bool {
    matches!(lower, "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa")
        || lower.starts_with("id_rsa.")
        || lower.starts_with("id_ed25519.")
        || lower.starts_with("id_ecdsa.")
        || lower.starts_with("id_dsa.")
}

fn sensitive_relative_segments(parts: &[String]) -> bool {
    let name = parts.last().map(String::as_str).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    parts.iter().any(|segment| {
        let seg_lower = segment.to_ascii_lowercase();
        matches!(seg_lower.as_str(), ".ssh" | ".aws" | ".nibi" | ".gnupg")
    }) || (parts
        .iter()
        .any(|segment| segment.eq_ignore_ascii_case(".git"))
        && matches!(lower.as_str(), "config" | "credentials"))
        || lower == ".env"
        || lower.starts_with(".env.")
        || is_sensitive_ssh_key_name(&lower)
        || lower == ".netrc"
        || lower == ".npmrc"
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
}

/// 在工作区 canonical 根目录边界内有界读取文件（上限 1 MiB，拒绝敏感文件与符号链接逃逸）。
pub fn read_workspace_file_sandboxed(
    workspace: &Path,
    params: Option<&Map<String, Value>>,
) -> Result<Value, String> {
    let requested = params
        .and_then(|map| map.get("path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let parts = normalize_relative_request(requested)?;
    if sensitive_relative_segments(&parts) {
        return Err("Sensitive file is not readable".to_owned());
    }
    let canonical_workspace =
        fs::canonicalize(workspace).map_err(|_| "Path escapes workspace roots".to_owned())?;
    let candidate = parts
        .iter()
        .fold(canonical_workspace.clone(), |path, part| path.join(part));
    let canonical =
        fs::canonicalize(&candidate).map_err(|_| "Requested path is not a file".to_owned())?;
    if !canonical.starts_with(&canonical_workspace) {
        return Err("Path escapes workspace roots".to_owned());
    }
    let relative: Vec<String> = canonical
        .strip_prefix(&canonical_workspace)
        .map(|path| {
            path.components()
                .filter_map(|component| match component {
                    Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    if sensitive_relative_segments(&relative) {
        return Err("Sensitive file is not readable".to_owned());
    }
    let file = File::open(&canonical).map_err(|_| "Requested path is not a file".to_owned())?;
    let metadata = file
        .metadata()
        .map_err(|_| "Requested path is not a file".to_owned())?;
    if !metadata.is_file() {
        return Err("Requested path is not a file".to_owned());
    }
    let max_bytes = params
        .and_then(|map| map.get("maxBytes"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| (value.floor() as u64).min(EXTENSION_MAX_FILE_BYTES))
        .unwrap_or(EXTENSION_MAX_FILE_BYTES);
    let mut buffer = Vec::new();
    let read_limit = max_bytes.saturating_add(1);
    file.take(read_limit)
        .read_to_end(&mut buffer)
        .map_err(|error| error.to_string())?;
    let size = metadata.len();
    let truncated = (buffer.len() as u64) > max_bytes || size > max_bytes;
    let slice_len = buffer.len().min(max_bytes as usize);
    let content = String::from_utf8_lossy(&buffer[..slice_len]).into_owned();
    Ok(json!({
        "content": content,
        "size": size,
        "truncated": truncated,
    }))
}

// ── 纯 Rust 插件宿主（RustPluginHost） ────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustPluginStatus {
    pub plugin_id: String,
    pub tier: String,
    pub execution: Option<PluginExecutionKind>,
    pub state: String,
    pub process_spawned: bool,
    pub code: Option<&'static str>,
    pub detail: Option<String>,
}

#[derive(Clone)]
pub struct RustHostOptions {
    pub has_node: bool,
    pub workspace: PathBuf,
    pub handlers: RuntimeHandlers,
    pub revocation_keys: &'static [(&'static str, &'static str)],
    pub revocation_default_kid: &'static str,
    pub license_keys: &'static [(&'static str, &'static str)],
    pub paid_facts: PaidPluginFacts,
    /// 可选清单签名映射（`plugin_id -> (raw_payload, signature)`）。
    ///
    /// 当前 [`PluginRecord`] 不携带清单签名字段；调用方若需在 `start()` 阶段强制验签，
    /// 须在此传入原始载荷与签名，或于调用前自行执行 [`verify_plugin_security_gate`]。
    pub manifest_signatures: HashMap<String, (Vec<u8>, String)>,
    pub now_ms_override: Option<u64>,
    pub extra_plugin_env: Vec<(String, String)>,
}

impl Default for RustHostOptions {
    fn default() -> Self {
        Self {
            has_node: false,
            workspace: PathBuf::from("."),
            handlers: RuntimeHandlers::default(),
            revocation_keys: CONTENT_SIGNING_PUBLIC_KEYS,
            revocation_default_kid: CONTENT_SIGNING_DEFAULT_KID,
            license_keys: LICENSE_PUBLIC_KEYS,
            paid_facts: PaidPluginFacts::default(),
            manifest_signatures: HashMap::new(),
            now_ms_override: None,
            extra_plugin_env: Vec::new(),
        }
    }
}

type RpcWaiters = Arc<Mutex<HashMap<u64, mpsc::Sender<Result<Value, String>>>>>;
type SpawnedPluginProcess = (Child, Arc<Mutex<ChildStdin>>, Option<ProcessJob>);

struct ManagedRustChild {
    plugin_id: String,
    execution: PluginExecutionKind,
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    _job: Option<ProcessJob>,
    next_rpc_id: Mutex<u64>,
    rpc_waiters: RpcWaiters,
}

/// 无 Node 依赖的纯 Rust 插件与扩展宿主。
pub struct RustPluginHost {
    broker: Arc<RustCapabilityBroker>,
    children: Mutex<Vec<ManagedRustChild>>,
    statuses: Vec<RustPluginStatus>,
    surfaces: Vec<PluginUiSurface>,
    logs: Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
}

impl RustPluginHost {
    pub fn start(
        plugin_root: &Path,
        plugins: &[PluginRecord],
        manifests_by_id: &HashMap<String, Value>,
        options: RustHostOptions,
    ) -> Self {
        let broker = Arc::new(RustCapabilityBroker::new(
            plugin_root.to_path_buf(),
            options.workspace.clone(),
            options.handlers.clone(),
        ));
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)));
        let mut statuses = Vec::new();
        let mut surfaces = Vec::new();
        let mut children = Vec::new();

        for plugin in plugins {
            if !plugin.enabled {
                continue;
            }
            let manifest = manifests_by_id
                .get(&plugin.id)
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (manifest_payload, manifest_signature) = options
                .manifest_signatures
                .get(&plugin.id)
                .map(|(payload, signature)| (Some(payload.as_slice()), Some(signature.as_str())))
                .unwrap_or((None, None));
            let gate_ctx = SecurityGateContext {
                plugin_root,
                revocation_keys: options.revocation_keys,
                revocation_default_kid: options.revocation_default_kid,
                license_keys: options.license_keys,
                paid_facts: &options.paid_facts,
                manifest_payload,
                manifest_signature,
                now_ms: options.now_ms_override.unwrap_or_else(now_ms),
            };
            let pass = match verify_plugin_security_gate(plugin, &gate_ctx) {
                Ok(pass) => pass,
                Err(failure) => {
                    push_log(
                        &logs,
                        "warn",
                        format!(
                            "blocked {}: {} ({})",
                            plugin.id, failure.message, failure.code
                        ),
                    );
                    statuses.push(RustPluginStatus {
                        plugin_id: plugin.id.clone(),
                        tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                        execution: None,
                        state: "blocked".to_owned(),
                        process_spawned: false,
                        code: Some(failure.code),
                        detail: Some(failure.message),
                    });
                    continue;
                }
            };
            if let Some(warning) = pass.warning {
                push_log(&logs, "warn", format!("warning {}: {warning}", plugin.id));
            }
            let selection = select_host_backend(options.has_node, &manifest);
            match selection {
                HostBackendSelection::RustNative {
                    execution: PluginExecutionKind::DeclarativeSurface,
                    ..
                } => {
                    let parsed = parse_manifest_ui_surfaces(
                        &plugin.id,
                        &plugin.name,
                        &manifest,
                        &plugin.mcp_servers,
                    );
                    surfaces.extend(parsed);
                    statuses.push(RustPluginStatus {
                        plugin_id: plugin.id.clone(),
                        tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                        execution: Some(PluginExecutionKind::DeclarativeSurface),
                        state: "active".to_owned(),
                        process_spawned: false,
                        code: None,
                        detail: None,
                    });
                }
                HostBackendSelection::RustNative {
                    execution: PluginExecutionKind::NativeBinary,
                    ..
                } => {
                    let status = self_start_native(
                        &broker,
                        &logs,
                        plugin,
                        &manifest,
                        &options,
                        plugin_root,
                        &mut children,
                    );
                    statuses.push(status);
                }
                HostBackendSelection::RustNative {
                    execution: PluginExecutionKind::McpStdio,
                    ..
                } => {
                    let status = self_start_mcp_stdio(
                        &broker,
                        &logs,
                        plugin,
                        &manifest,
                        &options,
                        plugin_root,
                        &mut children,
                    );
                    statuses.push(status);
                }
                HostBackendSelection::UnsupportedLegacyJs { code, message, .. } => {
                    push_log(&logs, "warn", format!("skipped {}: {message}", plugin.id));
                    statuses.push(RustPluginStatus {
                        plugin_id: plugin.id.clone(),
                        tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                        execution: None,
                        state: "unsupported".to_owned(),
                        process_spawned: false,
                        code: Some(code),
                        detail: Some(message),
                    });
                }
                HostBackendSelection::LegacyNode { entry } => {
                    statuses.push(RustPluginStatus {
                        plugin_id: plugin.id.clone(),
                        tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                        execution: None,
                        state: "delegated_legacy_node".to_owned(),
                        process_spawned: false,
                        code: None,
                        detail: Some(format!("Legacy Node entry: {entry}")),
                    });
                }
                HostBackendSelection::NoExecutableRuntime => {
                    statuses.push(RustPluginStatus {
                        plugin_id: plugin.id.clone(),
                        tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                        execution: None,
                        state: "skipped".to_owned(),
                        process_spawned: false,
                        code: None,
                        detail: Some("未声明可执行运行时或声明式 UI 面板".to_owned()),
                    });
                }
            }
        }

        Self {
            broker,
            children: Mutex::new(children),
            statuses,
            surfaces,
            logs,
        }
    }

    pub fn broker(&self) -> &Arc<RustCapabilityBroker> {
        &self.broker
    }

    pub fn statuses(&self) -> &[RustPluginStatus] {
        &self.statuses
    }

    pub fn status_for(&self, plugin_id: &str) -> Option<&RustPluginStatus> {
        self.statuses
            .iter()
            .find(|status| status.plugin_id == plugin_id)
    }

    pub fn surfaces(&self) -> &[PluginUiSurface] {
        &self.surfaces
    }

    pub fn active_count(&self) -> usize {
        self.statuses
            .iter()
            .filter(|status| status.state == "active")
            .count()
    }

    pub fn process_count(&self) -> usize {
        self.children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn logs(&self) -> Vec<RuntimeLogEntry> {
        self.logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// 对运行中的 `McpStdio` 插件发起标准 MCP `tools/call` 请求。
    pub fn call_mcp_tool(
        &self,
        plugin_id: &str,
        tool_name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if tool_name.trim().is_empty() {
            return Err("invalid_tool_name".to_owned());
        }
        let (stdin, waiters, request_id) = {
            let children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
            let child = children
                .iter()
                .find(|item| {
                    item.plugin_id == plugin_id && item.execution == PluginExecutionKind::McpStdio
                })
                .ok_or_else(|| "mcp_plugin_not_active".to_owned())?;
            let mut next = child
                .next_rpc_id
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let id = *next;
            *next = next.saturating_add(1);
            (child.stdin.clone(), child.rpc_waiters.clone(), id)
        };
        let (sender, receiver) = mpsc::channel();
        waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request_id, sender);
        let request = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        });
        let write_result = stdin
            .lock()
            .map_err(|_| "stdin_unavailable".to_owned())
            .and_then(|mut guard| {
                guard
                    .write_all(format!("{request}\n").as_bytes())
                    .and_then(|_| guard.flush())
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = write_result {
            waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&request_id);
            return Err(error);
        }
        match receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                waiters
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&request_id);
                Err("mcp_tool_call_timeout".to_owned())
            }
        }
    }

    pub fn shutdown(&self) {
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        for child in children.iter_mut() {
            let shutdown_frame = match child.execution {
                PluginExecutionKind::NativeBinary => "{\"type\":\"shutdown\"}\n",
                PluginExecutionKind::McpStdio => {
                    "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\"}\n"
                }
                PluginExecutionKind::DeclarativeSurface => continue,
            };
            if let Ok(mut stdin) = child.stdin.lock() {
                let _ = stdin.write_all(shutdown_frame.as_bytes());
                let _ = stdin.flush();
            }
            let started = Instant::now();
            loop {
                let exited = {
                    let mut process = child.child.lock().unwrap_or_else(PoisonError::into_inner);
                    matches!(process.try_wait(), Ok(Some(_)))
                };
                if exited {
                    break;
                }
                if started.elapsed() >= SHUTDOWN_GRACE_TIMEOUT {
                    let mut process = child.child.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = process.kill();
                    let _ = process.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        children.clear();
    }
}

impl Drop for RustPluginHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn push_log(logs: &Arc<Mutex<VecDeque<RuntimeLogEntry>>>, level: &str, message: String) {
    let message: String = message.chars().take(MAX_LOG_CHARS).collect();
    let mut guard = logs.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.len() >= MAX_LOG_ENTRIES {
        guard.pop_front();
    }
    guard.push_back(RuntimeLogEntry {
        level: level.to_owned(),
        message,
    });
}

fn host_injected_env(spec: &RustPluginSpec) -> Vec<(String, String)> {
    vec![
        ("NIBI_PLUGIN_ID".to_owned(), spec.id.clone()),
        ("NIBI_PLUGIN_VERSION".to_owned(), spec.version.clone()),
        (
            "NIBI_PLUGIN_ROOT".to_owned(),
            spec.root_path.to_string_lossy().into_owned(),
        ),
        (
            "NIBI_PLUGIN_DATA_DIR".to_owned(),
            spec.data_path.to_string_lossy().into_owned(),
        ),
        ("NIBI_PLUGIN_HOST_BACKEND".to_owned(), "rust".to_owned()),
    ]
}

fn spawn_sandboxed_process(
    executable: &Path,
    args: &[String],
    spec: &RustPluginSpec,
    extra_env: &[(String, String)],
) -> Result<SpawnedPluginProcess, String> {
    ensure_private_dir(&spec.data_path)?;
    let mut source_env: Vec<(String, String)> = env::vars().collect();
    source_env.extend(extra_env.iter().cloned());
    let sanitized = sanitize_plugin_env(&source_env, &host_injected_env(spec));

    let mut command = Command::new(executable);
    command
        .args(args)
        .current_dir(&spec.root_path)
        .env_clear()
        .envs(sanitized)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut command);

    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let job = ProcessJob::attach(&child);
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "plugin stdin unavailable".to_owned())?;
    Ok((child, Arc::new(Mutex::new(stdin)), job))
}

fn self_start_native(
    broker: &Arc<RustCapabilityBroker>,
    logs: &Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
    plugin: &PluginRecord,
    manifest: &Value,
    options: &RustHostOptions,
    plugin_root: &Path,
    children: &mut Vec<ManagedRustChild>,
) -> RustPluginStatus {
    let tier = runtime_tier(&plugin.trust).as_str().to_owned();
    let spec = match RustPluginSpec::from_record(plugin_root, plugin) {
        Ok(spec) => spec,
        Err(error) => {
            return RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::NativeBinary),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("invalid_plugin_root"),
                detail: Some(error),
            };
        }
    };
    let Some(view) = manifest_view(manifest) else {
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::NativeBinary),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("missing_manifest"),
            detail: Some("缺少有效插件清单".to_owned()),
        };
    };
    let Some(relative_bin) = manifest_native_binary(view).or_else(|| manifest_entry(view)) else {
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::NativeBinary),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("missing_native_binary"),
            detail: Some("清单未声明 nativeBinary 路径".to_owned()),
        };
    };
    let executable = match resolve_contained_file(&spec.root_path, &relative_bin) {
        Ok(path) => path,
        Err(error) => {
            return RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::NativeBinary),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("invalid_native_binary"),
                detail: Some(error),
            };
        }
    };
    let (mut child, stdin, job) =
        match spawn_sandboxed_process(&executable, &[], &spec, &options.extra_plugin_env) {
            Ok(spawned) => spawned,
            Err(error) => {
                return RustPluginStatus {
                    plugin_id: plugin.id.clone(),
                    tier,
                    execution: Some(PluginExecutionKind::NativeBinary),
                    state: "failed".to_owned(),
                    process_spawned: false,
                    code: Some("spawn_failed"),
                    detail: Some(error),
                };
            }
        };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::NativeBinary),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("stdout_unavailable"),
            detail: Some("插件 stdout 不可用".to_owned()),
        };
    };
    if let Some(stderr) = child.stderr.take() {
        let stderr_logs = logs.clone();
        let _ = thread::Builder::new()
            .name(format!("rust-plugin-stderr-{}", spec.tier.as_str()))
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_LOG_CHARS * 4) {
                    if !line.trim().is_empty() {
                        push_log(&stderr_logs, "stderr", line);
                    }
                }
            });
    }

    let (activated_tx, activated_rx) = mpsc::channel();
    let activated_tx = Arc::new(Mutex::new(Some(activated_tx)));
    let reader_activated = activated_tx.clone();
    let reader_broker = broker.clone();
    let reader_spec = spec.clone();
    let reader_stdin = stdin.clone();
    let reader_logs = logs.clone();
    let now_override = options.now_ms_override;
    let spawn_reader = thread::Builder::new()
        .name(format!("rust-plugin-{}", spec.tier.as_str()))
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let line = match read_bounded_line(&mut reader, MAX_PROTOCOL_LINE_BYTES) {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        push_log(
                            &reader_logs,
                            "warn",
                            format!("native plugin reader stopped: {error}"),
                        );
                        break;
                    }
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                    push_log(
                        &reader_logs,
                        "warn",
                        "invalid native plugin NDJSON".to_owned(),
                    );
                    continue;
                };
                match message.get("type").and_then(Value::as_str).unwrap_or("") {
                    "ready" => {}
                    "log" => {
                        let level = message
                            .get("level")
                            .and_then(Value::as_str)
                            .unwrap_or("info");
                        let text = message
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        push_log(&reader_logs, level, text.to_owned());
                    }
                    "activated" => {
                        if let Some(tx) = reader_activated
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                        {
                            let _ = tx.send(Ok(()));
                        }
                    }
                    "activationError" => {
                        let error = message
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Plugin activation failed");
                        if let Some(tx) = reader_activated
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                        {
                            let _ = tx.send(Err(error.to_owned()));
                        }
                    }
                    "capability" => {
                        let request_id = message.get("id").cloned().unwrap_or(json!(0));
                        let capability = message
                            .get("capability")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let params = message.get("params").and_then(Value::as_object);
                        let outcome = reader_broker.invoke(
                            &reader_spec,
                            capability,
                            params,
                            now_override.unwrap_or_else(now_ms),
                        );
                        let response = match outcome {
                            Ok(value) => json!({
                                "type": "capabilityResult",
                                "id": request_id,
                                "ok": true,
                                "value": value,
                            }),
                            Err(error) => json!({
                                "type": "capabilityResult",
                                "id": request_id,
                                "ok": false,
                                "error": error,
                            }),
                        };
                        if let Ok(mut guard) = reader_stdin.lock() {
                            let _ = guard.write_all(format!("{response}\n").as_bytes());
                            let _ = guard.flush();
                        }
                    }
                    _ => {}
                }
            }
            if let Some(tx) = reader_activated
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                let _ = tx.send(Err("Plugin exited before activation".to_owned()));
            }
        });
    if let Err(error) = spawn_reader {
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::NativeBinary),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("reader_thread_failed"),
            detail: Some(error.to_string()),
        };
    }

    let activate_msg = json!({
        "type": "activate",
        "pluginId": spec.id,
        "name": spec.name,
        "version": spec.version,
        "rootPath": spec.root_path.to_string_lossy(),
        "dataDir": spec.data_path.to_string_lossy(),
    });
    let write_ok = stdin.lock().ok().is_some_and(|mut guard| {
        guard
            .write_all(format!("{activate_msg}\n").as_bytes())
            .and_then(|_| guard.flush())
            .is_ok()
    });
    if !write_ok {
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::NativeBinary),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("stdin_write_failed"),
            detail: Some("无法发送激活指令到原生插件".to_owned()),
        };
    }
    match activated_rx.recv_timeout(Duration::from_millis(EXTENSION_ACTIVATION_TIMEOUT_MS)) {
        Ok(Ok(())) => {
            children.push(ManagedRustChild {
                plugin_id: spec.id.clone(),
                execution: PluginExecutionKind::NativeBinary,
                child: Mutex::new(child),
                stdin,
                _job: job,
                next_rpc_id: Mutex::new(1),
                rpc_waiters: Arc::new(Mutex::new(HashMap::new())),
            });
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::NativeBinary),
                state: "active".to_owned(),
                process_spawned: true,
                code: None,
                detail: None,
            }
        }
        Ok(Err(error)) => {
            let _ = child.kill();
            let _ = child.wait();
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::NativeBinary),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("activation_error"),
                detail: Some(error),
            }
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::NativeBinary),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("activation_timeout"),
                detail: Some("Plugin activation timed out".to_owned()),
            }
        }
    }
}

fn extract_mcp_stdio_command(manifest: &Value) -> Option<(String, Vec<String>)> {
    let view = manifest_view(manifest)?;
    if let Some(runtime) = view.get("runtime").and_then(Value::as_object)
        && let Some(command) = non_empty_str(runtime.get("mcpCommand"))
    {
        let args = runtime
            .get("mcpArgs")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        return Some((command, args));
    }
    let servers = view
        .get("mcpServers")
        .or_else(|| manifest.as_object().and_then(|root| root.get("mcpServers")))
        .and_then(Value::as_object)?;
    let (_, server) = servers.iter().next()?;
    let obj = server.as_object()?;
    let command = non_empty_str(obj.get("command"))?;
    let args = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Some((command, args))
}

fn self_start_mcp_stdio(
    broker: &Arc<RustCapabilityBroker>,
    logs: &Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
    plugin: &PluginRecord,
    manifest: &Value,
    options: &RustHostOptions,
    plugin_root: &Path,
    children: &mut Vec<ManagedRustChild>,
) -> RustPluginStatus {
    let tier = runtime_tier(&plugin.trust).as_str().to_owned();
    let spec = match RustPluginSpec::from_record(plugin_root, plugin) {
        Ok(spec) => spec,
        Err(error) => {
            return RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::McpStdio),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("invalid_plugin_root"),
                detail: Some(error),
            };
        }
    };
    let Some((command_str, args)) = extract_mcp_stdio_command(manifest) else {
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::McpStdio),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("missing_mcp_command"),
            detail: Some("MCP 插件未声明有效的 stdio command".to_owned()),
        };
    };
    let lower_cmd = command_str.to_ascii_lowercase();
    if !options.has_node
        && matches!(
            Path::new(&lower_cmd)
                .file_name()
                .and_then(|name| name.to_str()),
            Some("node" | "node.exe" | "npx" | "npx.cmd" | "npm" | "npm.cmd")
        )
    {
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::McpStdio),
            state: "unsupported".to_owned(),
            process_spawned: false,
            code: Some("legacy_js_runtime_unavailable"),
            detail: Some("当前环境无 Node，无法启动依赖 node/npx/npm 的遗留 MCP 命令".to_owned()),
        };
    }
    let has_path_or_drive = command_str.contains('/')
        || command_str.contains('\\')
        || Path::new(&command_str).is_absolute()
        || command_str.as_bytes().get(1) == Some(&b':');
    let command_path = if has_path_or_drive {
        match resolve_contained_file(&spec.root_path, &command_str) {
            Ok(path) => path,
            Err(error) => {
                return RustPluginStatus {
                    plugin_id: plugin.id.clone(),
                    tier,
                    execution: Some(PluginExecutionKind::McpStdio),
                    state: "failed".to_owned(),
                    process_spawned: false,
                    code: Some("invalid_mcp_command"),
                    detail: Some(error),
                };
            }
        }
    } else {
        PathBuf::from(&command_str)
    };
    let (mut child, stdin, job) =
        match spawn_sandboxed_process(&command_path, &args, &spec, &options.extra_plugin_env) {
            Ok(spawned) => spawned,
            Err(error) => {
                return RustPluginStatus {
                    plugin_id: plugin.id.clone(),
                    tier,
                    execution: Some(PluginExecutionKind::McpStdio),
                    state: "failed".to_owned(),
                    process_spawned: false,
                    code: Some("mcp_spawn_failed"),
                    detail: Some(error),
                };
            }
        };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::McpStdio),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("stdout_unavailable"),
            detail: Some("MCP stdout 不可用".to_owned()),
        };
    };
    if let Some(stderr) = child.stderr.take() {
        let stderr_logs = logs.clone();
        let _ = thread::Builder::new()
            .name(format!("rust-mcp-stderr-{}", spec.tier.as_str()))
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_LOG_CHARS * 4) {
                    if !line.trim().is_empty() {
                        push_log(&stderr_logs, "stderr", line);
                    }
                }
            });
    }
    let waiters: RpcWaiters = Arc::new(Mutex::new(HashMap::new()));
    let reader_waiters = waiters.clone();
    let reader_broker = broker.clone();
    let reader_spec = spec.clone();
    let reader_stdin = stdin.clone();
    let reader_logs = logs.clone();
    let now_override = options.now_ms_override;
    let spawn_reader = thread::Builder::new()
        .name(format!("rust-mcp-{}", spec.tier.as_str()))
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let line = match read_bounded_line(&mut reader, MAX_PROTOCOL_LINE_BYTES) {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        push_log(&reader_logs, "warn", format!("MCP reader stopped: {error}"));
                        break;
                    }
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
                    push_log(&reader_logs, "warn", "invalid MCP JSON-RPC line".to_owned());
                    continue;
                };
                if let Some(id) = message.get("id").and_then(Value::as_u64)
                    && (message.get("result").is_some() || message.get("error").is_some())
                {
                    let waiter = reader_waiters
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&id);
                    if let Some(sender) = waiter {
                        if let Some(error) = message.get("error") {
                            let msg = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("mcp_error");
                            let _ = sender.send(Err(msg.to_owned()));
                        } else {
                            let _ = sender
                                .send(Ok(message.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                    continue;
                }
                if message.get("method").and_then(Value::as_str) == Some("nibi/capability") {
                    let request_id = message.get("id").cloned().unwrap_or(Value::Null);
                    let params = message.get("params").and_then(Value::as_object);
                    let capability = params
                        .and_then(|map| map.get("capability"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let cap_params = params
                        .and_then(|map| map.get("params"))
                        .and_then(Value::as_object);
                    let outcome = reader_broker.invoke(
                        &reader_spec,
                        capability,
                        cap_params,
                        now_override.unwrap_or_else(now_ms),
                    );
                    if !request_id.is_null() {
                        let response = match outcome {
                            Ok(result) => json!({
                                "jsonrpc": "2.0",
                                "id": request_id,
                                "result": result,
                            }),
                            Err(error) => json!({
                                "jsonrpc": "2.0",
                                "id": request_id,
                                "error": { "code": -32000, "message": error },
                            }),
                        };
                        if let Ok(mut guard) = reader_stdin.lock() {
                            let _ = guard.write_all(format!("{response}\n").as_bytes());
                            let _ = guard.flush();
                        }
                    }
                }
            }
            let mut map = reader_waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (_, sender) in map.drain() {
                let _ = sender.send(Err("MCP process exited".to_owned()));
            }
        });
    if let Err(error) = spawn_reader {
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::McpStdio),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("reader_thread_failed"),
            detail: Some(error.to_string()),
        };
    }

    let (init_tx, init_rx) = mpsc::channel();
    waiters
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(1, init_tx);
    let init_request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "nibi-desktop-gpui", "version": env!("CARGO_PKG_VERSION") },
        }
    });
    let init_written = stdin.lock().ok().is_some_and(|mut guard| {
        guard
            .write_all(format!("{init_request}\n").as_bytes())
            .and_then(|_| guard.flush())
            .is_ok()
    });
    if !init_written {
        waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&1);
        let _ = child.kill();
        let _ = child.wait();
        return RustPluginStatus {
            plugin_id: plugin.id.clone(),
            tier,
            execution: Some(PluginExecutionKind::McpStdio),
            state: "failed".to_owned(),
            process_spawned: false,
            code: Some("mcp_init_write_failed"),
            detail: Some("无法写入 MCP initialize 请求".to_owned()),
        };
    }
    match init_rx.recv_timeout(Duration::from_millis(EXTENSION_ACTIVATION_TIMEOUT_MS)) {
        Ok(Ok(_)) => {
            if let Ok(mut guard) = stdin.lock() {
                let _ = guard
                    .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
                let _ = guard.flush();
            }
            children.push(ManagedRustChild {
                plugin_id: spec.id.clone(),
                execution: PluginExecutionKind::McpStdio,
                child: Mutex::new(child),
                stdin,
                _job: job,
                next_rpc_id: Mutex::new(2),
                rpc_waiters: waiters,
            });
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::McpStdio),
                state: "active".to_owned(),
                process_spawned: true,
                code: None,
                detail: None,
            }
        }
        Ok(Err(error)) => {
            let _ = child.kill();
            let _ = child.wait();
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::McpStdio),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("mcp_init_failed"),
                detail: Some(error),
            }
        }
        Err(_) => {
            waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&1);
            let _ = child.kill();
            let _ = child.wait();
            RustPluginStatus {
                plugin_id: plugin.id.clone(),
                tier,
                execution: Some(PluginExecutionKind::McpStdio),
                state: "failed".to_owned(),
                process_spawned: false,
                code: Some("mcp_init_timeout"),
                detail: Some("MCP initialize timed out".to_owned()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::plugin_runtime::{CapabilityGrant, revoke_plugin_grants, write_plugin_grants};

    const ED25519_SPKI_PREFIX: [u8; 12] = [
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!(
            "nibi-gpui-rust-plugin-host-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn test_keypair() -> Ed25519KeyPair {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("pkcs8");
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("keypair")
    }

    fn spki_base64(public_key: &[u8]) -> String {
        let mut der = ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(public_key);
        STANDARD.encode(der)
    }

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn sign_license(keypair: &Ed25519KeyPair, kid: &str, payload: Value) -> String {
        let header = URL_SAFE_NO_PAD
            .encode(serde_json::to_string(&json!({"alg": "Ed25519", "kid": kid})).expect("header"));
        let body = URL_SAFE_NO_PAD.encode(serde_json::to_string(&payload).expect("payload"));
        let input = format!("{header}.{body}");
        let sig = keypair.sign(input.as_bytes());
        format!("{header}.{body}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()))
    }

    fn sample_plugin(id: &str, trust: &str, root: PathBuf, capabilities: &[&str]) -> PluginRecord {
        let name = id.split('@').next().unwrap_or(id).to_owned();
        PluginRecord {
            id: id.to_owned(),
            name,
            title: id.to_owned(),
            description: String::new(),
            version: "1.0.0".to_owned(),
            marketplace: "local".to_owned(),
            category: "tools".to_owned(),
            source: "local".to_owned(),
            trust: trust.to_owned(),
            enabled: true,
            installed: true,
            builtin: trust == "builtin",
            suppressed: false,
            restorable: false,
            conflicting: false,
            root_path: Some(root),
            permissions: Vec::new(),
            capabilities: capabilities.iter().map(|cap| (*cap).to_owned()).collect(),
            consent_granted: true,
            sensitive_capabilities: Vec::new(),
            capability_consent_granted: true,
            package_hash: None,
            paid: false,
            license_allowed: true,
            license_error: None,
            revoked_action: None,
            revoked_reason: None,
            runtime_entry: None,
            skills: Vec::new(),
            mcp_servers: vec!["ui-server".to_owned()],
            subagents: Vec::new(),
        }
    }

    #[test]
    fn select_host_backend_falls_back_to_rust_without_node() {
        let native = json!({"nativeBinary": "bin/plugin"});
        assert_eq!(
            select_host_backend(false, &native),
            HostBackendSelection::RustNative {
                execution: PluginExecutionKind::NativeBinary,
                fallback_from_node: false,
            }
        );

        let mcp = json!({"mcpServers": {"srv": {"command": "bin/mcp"}}});
        assert_eq!(
            select_host_backend(false, &mcp),
            HostBackendSelection::RustNative {
                execution: PluginExecutionKind::McpStdio,
                fallback_from_node: false,
            }
        );

        let declarative = json!({
            "extensions": {
                "com.nibistudio.nibi": {
                    "ui": {
                        "surfaces": [{
                            "id": "panel",
                            "title": "Panel",
                            "server": "ui-server",
                            "resourceUri": "ui://panel/index.html",
                            "availability": "session"
                        }]
                    }
                }
            }
        });
        assert_eq!(
            select_host_backend(false, &declarative),
            HostBackendSelection::RustNative {
                execution: PluginExecutionKind::DeclarativeSurface,
                fallback_from_node: true,
            }
        );

        let legacy = json!({"js_runtime": true, "runtimeEntry": "dist/index.js"});
        match select_host_backend(false, &legacy) {
            HostBackendSelection::UnsupportedLegacyJs {
                entry,
                code,
                message,
            } => {
                assert_eq!(entry.as_deref(), Some("dist/index.js"));
                assert_eq!(code, "legacy_js_runtime_unavailable");
                assert!(message.contains("js_runtime"));
            }
            other => panic!("expected UnsupportedLegacyJs, got {other:?}"),
        }
        assert_eq!(
            select_host_backend(true, &legacy),
            HostBackendSelection::LegacyNode {
                entry: "dist/index.js".to_owned(),
            }
        );
    }

    #[test]
    fn env_sanitization_strips_secrets_and_preserves_allowlist() {
        let source = vec![
            ("PATH".to_owned(), "/usr/bin".to_owned()),
            ("LANG".to_owned(), "en_US.UTF-8".to_owned()),
            ("NIBI_PLUGIN_THEME".to_owned(), "mist".to_owned()),
            ("NIBI_PLUGIN_API_KEY".to_owned(), "should-strip".to_owned()),
            ("NIBI_PLUGIN_TOKEN".to_owned(), "should-strip".to_owned()),
            ("NIBI_API_KEY".to_owned(), "secret-api".to_owned()),
            ("AWS_ACCESS_KEY_ID".to_owned(), "aws-id".to_owned()),
            ("AWS_SECRET_ACCESS_KEY".to_owned(), "aws-secret".to_owned()),
            ("GITHUB_TOKEN".to_owned(), "gh-secret".to_owned()),
            ("NIBI_PLUGIN_HOST_BACKEND".to_owned(), "spoofed".to_owned()),
        ];
        let injected = vec![("NIBI_PLUGIN_HOST_BACKEND".to_owned(), "rust".to_owned())];
        let sanitized = sanitize_plugin_env(&source, &injected);

        assert_eq!(sanitized.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(
            sanitized.get("LANG").map(String::as_str),
            Some("en_US.UTF-8")
        );
        assert_eq!(
            sanitized.get("NIBI_PLUGIN_THEME").map(String::as_str),
            Some("mist")
        );
        assert_eq!(
            sanitized
                .get("NIBI_PLUGIN_HOST_BACKEND")
                .map(String::as_str),
            Some("rust")
        );
        assert!(!sanitized.contains_key("NIBI_API_KEY"));
        assert!(!sanitized.contains_key("AWS_ACCESS_KEY_ID"));
        assert!(!sanitized.contains_key("AWS_SECRET_ACCESS_KEY"));
        assert!(!sanitized.contains_key("GITHUB_TOKEN"));
        assert!(!sanitized.contains_key("NIBI_PLUGIN_API_KEY"));
        assert!(!sanitized.contains_key("NIBI_PLUGIN_TOKEN"));
    }

    #[test]
    fn workspace_read_enforces_realpath_sensitive_denylist_and_1mib_cap() {
        let dir = temp_dir("workspace-read");
        let workspace = dir.join("ws");
        let outside = dir.join("outside.txt");
        fs::create_dir_all(workspace.join(".git")).expect("git");
        fs::write(&outside, b"top-secret").expect("outside");
        fs::write(workspace.join("ok.txt"), b"hello-rust").expect("ok");
        fs::write(workspace.join(".env"), b"SECRET=1").expect("env");
        fs::write(workspace.join(".env.production"), b"SECRET=2").expect("env.prod");
        fs::write(workspace.join("id_rsa"), b"PRIVATE KEY").expect("id_rsa");
        fs::write(workspace.join(".git/config"), b"[core]").expect("git config");
        fs::write(
            workspace.join(".git/credentials"),
            b"https://user:pass@example",
        )
        .expect("git creds");

        let large_len = (EXTENSION_MAX_FILE_BYTES as usize) + 512;
        fs::write(workspace.join("large.bin"), vec![b'a'; large_len]).expect("large");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspace.join("escape-link.txt"))
                .expect("symlink outside");
            std::os::unix::fs::symlink(workspace.join(".env"), workspace.join("harmless.txt"))
                .expect("symlink env");
        }

        let ok = read_workspace_file_sandboxed(&workspace, json!({"path": "ok.txt"}).as_object())
            .expect("read ok");
        assert_eq!(ok["content"], json!("hello-rust"));
        assert_eq!(ok["truncated"], json!(false));

        for denied in [
            "../outside.txt",
            ".env",
            ".env.production",
            "id_rsa",
            ".git/config",
            ".git/credentials",
        ] {
            assert!(
                read_workspace_file_sandboxed(&workspace, json!({"path": denied}).as_object())
                    .is_err(),
                "expected deny for {denied}"
            );
        }

        #[cfg(unix)]
        {
            assert!(
                read_workspace_file_sandboxed(
                    &workspace,
                    json!({"path": "escape-link.txt"}).as_object()
                )
                .is_err()
            );
            assert!(
                read_workspace_file_sandboxed(
                    &workspace,
                    json!({"path": "harmless.txt"}).as_object()
                )
                .is_err()
            );
        }

        let large = read_workspace_file_sandboxed(
            &workspace,
            json!({"path": "large.bin", "maxBytes": EXTENSION_MAX_FILE_BYTES * 4}).as_object(),
        )
        .expect("read large");
        assert_eq!(large["truncated"], json!(true));
        assert_eq!(large["size"], json!(large_len as u64));
        assert_eq!(
            large["content"].as_str().map(str::len),
            Some(EXTENSION_MAX_FILE_BYTES as usize)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn broker_enforces_grants_metadata_projection_settings_and_notification_window() {
        let dir = temp_dir("broker");
        let plugin_root = dir.join("plugins");
        let pkg_dir = plugin_root.join("demo");
        let ws = dir.join("ws");
        fs::create_dir_all(&pkg_dir).expect("pkg");
        fs::create_dir_all(&ws).expect("ws");
        fs::write(ws.join("note.txt"), b"note").expect("note");

        let plugin = sample_plugin(
            "demo@community",
            "community",
            pkg_dir,
            &[
                "nibi.workspace.files.read",
                "nibi.sessions.read",
                "nibi.settings.own",
                "nibi.notifications.show",
            ],
        );
        let spec = RustPluginSpec::from_record(&plugin_root, &plugin).expect("spec");
        write_plugin_grants(
            &plugin_root,
            &plugin.id,
            &plugin.version,
            &[
                CapabilityGrant::workspace("nibi.workspace.files.read"),
                CapabilityGrant::workspace("nibi.sessions.read"),
            ],
        )
        .expect("grant");

        let notified = Arc::new(AtomicUsize::new(0));
        let notified_clone = notified.clone();
        let handlers = RuntimeHandlers {
            read_sessions: Some(Arc::new(|_limit| {
                Ok(json!({
                    "sessions": [{
                        "id": "s1",
                        "title": "Demo",
                        "status": "idle",
                        "messages": [{"role": "user", "content": "private transcript"}],
                        "transcript": "secret"
                    }]
                }))
            })),
            show_notification: Some(Arc::new(move |_id, _title, _body| {
                notified_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })),
            open_view: None,
        };
        let broker = RustCapabilityBroker::new(plugin_root.clone(), ws, handlers);

        // 会话读取仅返回元数据，剥离正文。
        let sessions = broker
            .invoke(
                &spec,
                "nibi.sessions.read",
                json!({"limit": 10}).as_object(),
                0,
            )
            .expect("sessions");
        assert_eq!(sessions["sessions"][0]["id"], json!("s1"));
        assert!(sessions["sessions"][0].get("messages").is_none());
        assert!(sessions["sessions"][0].get("transcript").is_none());

        // 撤销授权后下一次调用立即 fail-closed。
        revoke_plugin_grants(&plugin_root, &plugin.id).expect("revoke");
        assert!(
            broker
                .invoke(
                    &spec,
                    "nibi.workspace.files.read",
                    json!({"path": "note.txt"}).as_object(),
                    0,
                )
                .is_err()
        );

        // 插件自身设置命名空间原子合并。
        let first = broker
            .invoke(
                &spec,
                "nibi.settings.own",
                json!({"op": "set", "patch": {"a": 1}}).as_object(),
                0,
            )
            .expect("set a");
        assert_eq!(first["a"], json!(1));
        let merged = broker
            .invoke(
                &spec,
                "nibi.settings.own",
                json!({"op": "set", "patch": {"b": true}}).as_object(),
                0,
            )
            .expect("set b");
        assert_eq!(merged["a"], json!(1));
        assert_eq!(merged["b"], json!(true));

        // 空标题不消耗每分钟配额。
        assert_eq!(
            broker.invoke(
                &spec,
                "nibi.notifications.show",
                json!({"title": "   "}).as_object(),
                0,
            ),
            Err("invalid_params".to_owned())
        );
        // 1 分钟 1 条，24 小时 20 条。
        assert!(
            broker
                .invoke(
                    &spec,
                    "nibi.notifications.show",
                    json!({"title": "n0"}).as_object(),
                    0,
                )
                .is_ok()
        );
        assert_eq!(
            broker.invoke(
                &spec,
                "nibi.notifications.show",
                json!({"title": "n-dup"}).as_object(),
                30_000,
            ),
            Err("rate_limited".to_owned())
        );
        for index in 1..20u64 {
            assert!(
                broker
                    .invoke(
                        &spec,
                        "nibi.notifications.show",
                        json!({"title": format!("n{index}")}).as_object(),
                        index * 60_000,
                    )
                    .is_ok()
            );
        }
        assert_eq!(
            broker.invoke(
                &spec,
                "nibi.notifications.show",
                json!({"title": "n20"}).as_object(),
                20 * 60_000,
            ),
            Err("rate_limited".to_owned())
        );
        assert!(
            broker
                .invoke(
                    &spec,
                    "nibi.notifications.show",
                    json!({"title": "after-day"}).as_object(),
                    NOTIFICATION_DAY_WINDOW_MS,
                )
                .is_ok()
        );
        assert_eq!(notified.load(Ordering::SeqCst), 21);

        #[cfg(unix)]
        {
            let settings_path = plugin_data_dir(&plugin_root, &plugin.id).join("settings.json");
            let _ = fs::remove_file(&settings_path);
            std::os::unix::fs::symlink(plugin_root.join("missing-settings.json"), &settings_path)
                .expect("dangling settings symlink");
            assert_eq!(
                broker.invoke(
                    &spec,
                    "nibi.settings.own",
                    json!({"op": "get"}).as_object(),
                    NOTIFICATION_DAY_WINDOW_MS + 1,
                ),
                Err("settings_path_symlink_denied".to_owned())
            );
        }

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn security_gate_fails_closed_on_revocation_bad_sig_and_paid_license() {
        let dir = temp_dir("security-gate");
        let plugin_root = dir.join("plugins");
        let pkg_dir = plugin_root.join("paid-demo");
        fs::create_dir_all(&pkg_dir).expect("pkg");
        fs::write(pkg_dir.join("plugin.json"), b"{\"name\":\"paid-demo\"}").expect("manifest");

        let rev_key = test_keypair();
        let rev_spki = spki_base64(rev_key.public_key().as_ref());
        let rev_keys = [("k-test", rev_spki.as_str())];
        let lic_key = test_keypair();
        let lic_pub = STANDARD.encode(lic_key.public_key().as_ref());
        let lic_keys = [("lic-1", lic_pub.as_str())];

        let mut plugin = sample_plugin("paid-demo@market", "official", pkg_dir.clone(), &[]);
        plugin.paid = true;
        plugin.package_hash = Some(compute_plugin_package_hash(&pkg_dir).expect("hash"));

        let invalid_rev_ctx = SecurityGateContext {
            plugin_root: &plugin_root,
            revocation_keys: &rev_keys,
            revocation_default_kid: "k-test",
            license_keys: &lic_keys,
            paid_facts: &PaidPluginFacts::default(),
            manifest_payload: None,
            manifest_signature: None,
            now_ms: 1_800_000_000_000,
        };
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                plugin_root.join("nonexistent-target.json"),
                plugin_root.join(REVOCATIONS_FILE),
            )
            .expect("dangling rev symlink");
            assert_eq!(
                verify_plugin_security_gate(&plugin, &invalid_rev_ctx)
                    .expect_err("dangling rev")
                    .code,
                "revocation_snapshot_invalid"
            );
            fs::remove_file(plugin_root.join(REVOCATIONS_FILE)).expect("remove symlink");
        }

        // 篡改撤销文件但签名无效 -> fail-closed。
        fs::write(plugin_root.join(REVOCATIONS_FILE), b"{}").expect("rev");
        fs::write(
            plugin_root.join(REVOCATIONS_SIGNATURE_FILE),
            "k-test:deadbeef",
        )
        .expect("sig");
        assert_eq!(
            verify_plugin_security_gate(&plugin, &invalid_rev_ctx)
                .expect_err("bad rev")
                .code,
            "revocation_snapshot_invalid"
        );

        // 合法撤销列表命中 block -> fail-closed。
        let body = serde_json::to_vec(&json!({
            "revision": 1,
            "issuedAt": "2026-12-28T00:00:00Z",
            "entries": [{
                "pluginId": "paid-demo@market",
                "versions": ["=1.0.0"],
                "action": "block",
                "reason": "compromised"
            }]
        }))
        .expect("rev json");
        fs::write(plugin_root.join(REVOCATIONS_FILE), &body).expect("write rev");
        fs::write(
            plugin_root.join(REVOCATIONS_SIGNATURE_FILE),
            format!("k-test:{}", to_hex(rev_key.sign(&body).as_ref())),
        )
        .expect("write sig");
        assert_eq!(
            verify_plugin_security_gate(&plugin, &invalid_rev_ctx)
                .expect_err("revoked")
                .code,
            "plugin_revoked"
        );

        // 换用不包含当前插件的合法撤销快照后，检查 License 门禁。
        let clean_body = serde_json::to_vec(&json!({
            "revision": 2,
            "issuedAt": "2026-12-28T00:00:00Z",
            "entries": []
        }))
        .expect("clean rev");
        fs::write(plugin_root.join(REVOCATIONS_FILE), &clean_body).expect("write clean");
        fs::write(
            plugin_root.join(REVOCATIONS_SIGNATURE_FILE),
            format!("k-test:{}", to_hex(rev_key.sign(&clean_body).as_ref())),
        )
        .expect("write clean sig");
        assert_eq!(
            verify_plugin_security_gate(&plugin, &invalid_rev_ctx)
                .expect_err("no license")
                .code,
            "no_license"
        );

        // 有效 License + 合法内容签名 -> 通过。
        let now = 1_800_000_000_000u64;
        let token = sign_license(
            &lic_key,
            "lic-1",
            json!({
                "iss": "nibi-license",
                "sub": "u1",
                "uid": "u1",
                "dev": "d1",
                "plugins": ["paid-demo"],
                "exp": now / 1000 + 3600,
            }),
        );
        let facts = PaidPluginFacts {
            token,
            device_id: Some("d1".to_owned()),
            refusal: None,
            account_identity: Some("u1".to_owned()),
        };
        let manifest_bytes = b"{\"name\":\"paid-demo\"}";
        let manifest_sig = format!("k-test:{}", to_hex(rev_key.sign(manifest_bytes).as_ref()));
        let valid_ctx = SecurityGateContext {
            manifest_payload: Some(manifest_bytes),
            manifest_signature: Some(&manifest_sig),
            paid_facts: &facts,
            now_ms: now,
            ..invalid_rev_ctx
        };
        assert!(verify_plugin_security_gate(&plugin, &valid_ctx).is_ok());

        // 篡改包内容后 hash 不匹配 -> fail-closed。
        fs::write(pkg_dir.join("plugin.json"), b"{\"name\":\"tampered\"}").expect("tamper");
        assert_eq!(
            verify_plugin_security_gate(&plugin, &valid_ctx)
                .expect_err("tampered")
                .code,
            "package_hash_mismatch"
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn host_projects_declarative_surfaces_without_spawning_process() {
        let dir = temp_dir("declarative");
        let plugin_root = dir.join("plugins");
        let pkg_dir = plugin_root.join("ui-demo");
        fs::create_dir_all(&pkg_dir).expect("pkg");
        let plugin = sample_plugin("ui-demo@official", "official", pkg_dir, &["nibi.ui.view"]);
        let manifest = json!({
            "extensions": {
                "com.nibistudio.nibi": {
                    "ui": {
                        "surfaces": [{
                            "id": "overview",
                            "title": { "zh-CN": "概览", "en-US": "Overview" },
                            "server": "ui-server",
                            "resourceUri": "ui://overview/index.html",
                            "availability": "session",
                            "slot": "nav.primary"
                        }]
                    }
                }
            }
        });
        let legacy_plugin = sample_plugin(
            "legacy@official",
            "official",
            plugin_root.join("ui-demo"),
            &[],
        );
        let legacy_manifest = json!({"js_runtime": true, "runtimeEntry": "index.js"});

        let mut manifests = HashMap::new();
        manifests.insert(plugin.id.clone(), manifest);
        manifests.insert(legacy_plugin.id.clone(), legacy_manifest);

        let host = RustPluginHost::start(
            &plugin_root,
            &[plugin, legacy_plugin],
            &manifests,
            RustHostOptions {
                has_node: false,
                workspace: dir.clone(),
                ..RustHostOptions::default()
            },
        );
        assert_eq!(host.active_count(), 1);
        assert_eq!(host.process_count(), 0);
        assert_eq!(host.surfaces().len(), 1);
        assert_eq!(host.surfaces()[0].id, "overview");
        assert_eq!(host.surfaces()[0].title.display(Some("zh-CN")), "概览");
        let legacy_status = host.status_for("legacy@official").expect("legacy status");
        assert_eq!(legacy_status.state, "unsupported");
        assert_eq!(legacy_status.code, Some("legacy_js_runtime_unavailable"));
        let mut bad_sigs = HashMap::new();
        bad_sigs.insert(
            "ui-demo@official".to_owned(),
            (b"{}".to_vec(), "k1:deadbeef".to_owned()),
        );
        let blocked_host = RustPluginHost::start(
            &plugin_root,
            &[sample_plugin(
                "ui-demo@official",
                "official",
                plugin_root.join("ui-demo"),
                &["nibi.ui.view"],
            )],
            &manifests,
            RustHostOptions {
                has_node: false,
                workspace: dir.clone(),
                manifest_signatures: bad_sigs,
                ..RustHostOptions::default()
            },
        );
        let blocked = blocked_host
            .status_for("ui-demo@official")
            .expect("blocked status");
        assert_eq!(blocked.state, "blocked");
        assert_eq!(blocked.code, Some("invalid_content_signature"));
        assert_eq!(blocked_host.surfaces().len(), 0);
        let _ = fs::remove_dir_all(dir);
    }
}
