//! 插件扩展宿主与能力授权（W2-04）。
//!
//! 口径对齐 Node `apps/nibi-cli/packages/bootstrap/src/plugins.ts` 的
//! `activatePluginExtensions` 与 `packages/adapters/src/plugins/helpers.ts` 的能力授权存储：
//! - 逐行 JSON 子进程协议：parent→child `activate/deactivate/capabilityResult/shutdown`，
//!   child→parent `ready/log/activated/activationError/capability/deactivated`；
//! - 信任分层：T1 内置/官方共享进程，T2 社区共享进程，T3 本地插件每插件独立进程；
//! - Node 支持 `--permission` 时限制子进程只读插件根/可写数据目录，并设 `--max-old-space-size=256`；
//! - 敏感能力（读会话/读工作区文件）按版本逐项授权到 `<plugin_root>/plugin-grants.json`，
//!   写授权/撤销写 `grants_updated` / `grants_revoked` 审计；能力调用写 `capability_invoked`
//!   或 `capability_denied` 审计；
//! - 所有权限判断在 Rust 父进程侧完成，子进程输出不能自证授权。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::extensions::{PluginRecord, append_plugin_audit, now_iso};
use crate::plugin_security::now_ms;

pub const PLUGIN_GRANTS_FILE: &str = "plugin-grants.json";
pub const PLUGIN_CAPABILITY_IDS: &[&str] = &[
    "nibi.sessions.read",
    "nibi.workspace.files.read",
    "nibi.ui.view",
    "nibi.settings.own",
    "nibi.notifications.show",
];
pub const SENSITIVE_CAPABILITY_IDS: &[&str] = &["nibi.sessions.read", "nibi.workspace.files.read"];
pub const EXTENSION_ACTIVATION_TIMEOUT_MS: u64 = 15_000;
pub const EXTENSION_MAX_FILE_BYTES: u64 = 1_048_576;
pub const EXTENSION_MAX_MEMORY_MB: u32 = 256;
const MAX_LOG_ENTRIES: usize = 100;

type PendingActivations = Arc<Mutex<HashMap<String, mpsc::Sender<Result<(), String>>>>>;
type NotificationTimes = Arc<Mutex<HashMap<String, Vec<u64>>>>;
const MAX_LOG_CHARS: usize = 500;

const PLUGIN_EXTENSION_CHILD_SCRIPT: &str = r#"
const { createInterface } = require("node:readline");
const { pathToFileURL } = require("node:url");
const util = require("node:util");
const writeRaw = process.stdout.write.bind(process.stdout);
const send = (message) => writeRaw(JSON.stringify(message) + "\n");
process.stdout.write = (chunk) => {
  send({ type: "log", level: "info", message: String(chunk) });
  return true;
};
for (const level of ["log", "info", "warn", "error", "debug"]) {
  console[level] = (...args) => send({ type: "log", level, message: util.format(...args) });
}
let nextRequestId = 1;
const pending = new Map();
const active = new Map();
function request(pluginId, capability, params) {
  const id = nextRequestId++;
  send({ type: "capability", id, pluginId, capability, params });
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
  });
}
function createContext(pluginId, info) {
  const plugin = Object.freeze({
    id: pluginId,
    name: info.name,
    version: info.version,
  });
  const nibi = Object.freeze({
    plugin,
    log: (level, message) =>
      send({ type: "log", level: String(level), message: String(message) }),
    sessions: Object.freeze({
      read: (params = {}) => request(pluginId, "nibi.sessions.read", params),
    }),
    workspace: Object.freeze({
      readFile: (path, maxBytes) =>
        request(pluginId, "nibi.workspace.files.read", { path, maxBytes }),
    }),
    ui: Object.freeze({
      openView: (surfaceId) => request(pluginId, "nibi.ui.view", { surfaceId }),
    }),
    settings: Object.freeze({
      get: () => request(pluginId, "nibi.settings.own", { op: "get" }),
      set: (patch) => request(pluginId, "nibi.settings.own", { op: "set", patch }),
    }),
    notifications: Object.freeze({
      show: (input) => request(pluginId, "nibi.notifications.show", input),
    }),
  });
  return Object.freeze({
    plugin,
    nibi,
    rootPath: info.rootPath,
    dataDir: info.dataDir,
  });
}
async function activate(message) {
  try {
    const url = pathToFileURL(message.entry).href + "?v=" + Date.now();
    const module = await import(url);
    const context = createContext(message.pluginId, message);
    if (typeof module.activate === "function") await module.activate(context);
    active.set(message.pluginId, {
      deactivate: typeof module.deactivate === "function" ? module.deactivate : null,
    });
    send({ type: "activated", pluginId: message.pluginId });
  } catch (error) {
    send({
      type: "activationError",
      pluginId: message.pluginId,
      error: String(error && error.stack ? error.stack : error),
    });
  }
}
async function deactivate(pluginId) {
  const entry = active.get(pluginId);
  active.delete(pluginId);
  try {
    if (entry && entry.deactivate) await entry.deactivate();
    send({ type: "deactivated", pluginId });
  } catch (error) {
    send({ type: "log", level: "warn", message: String(error) });
    send({ type: "deactivated", pluginId });
  }
}
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  if (!line.trim()) return;
  let message;
  try {
    message = JSON.parse(line);
  } catch (error) {
    send({ type: "log", level: "error", message: "Invalid host message" });
    return;
  }
  if (message.type === "activate") void activate(message);
  else if (message.type === "deactivate") void deactivate(message.pluginId);
  else if (message.type === "capabilityResult") {
    const waiter = pending.get(message.id);
    if (!waiter) return;
    pending.delete(message.id);
    if (message.ok) waiter.resolve(message.value);
    else waiter.reject(new Error(message.error || "Capability denied"));
  } else if (message.type === "shutdown") {
    void Promise.all([...active.keys()].map((id) => deactivate(id))).then(() => process.exit(0));
  }
});
send({ type: "ready" });
"#;

// ── 能力授权存储 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CapabilityGrant {
    pub id: String,
    pub scope: String,
}

impl CapabilityGrant {
    pub fn workspace(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            scope: "workspace".to_owned(),
        }
    }

    fn to_json(&self) -> Value {
        json!({"id": self.id, "scope": self.scope})
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginGrantRecord {
    pub capability_grants: Vec<CapabilityGrant>,
    pub consented_at: String,
    pub consented_version: String,
    pub epoch: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginGrantFile {
    pub plugins: BTreeMap<String, PluginGrantRecord>,
}

pub fn is_known_capability(id: &str) -> bool {
    PLUGIN_CAPABILITY_IDS.contains(&id)
}

pub fn is_sensitive_capability(id: &str) -> bool {
    SENSITIVE_CAPABILITY_IDS.contains(&id)
}

pub fn grants_path(plugin_root: &Path) -> PathBuf {
    plugin_root.join(PLUGIN_GRANTS_FILE)
}

fn valid_scope(scope: &str) -> bool {
    matches!(scope, "workspace" | "project" | "host")
}

/// 宽容读取：坏 JSON/坏结构按「没有任何授权」处理（不能把损坏当放行）。
pub fn read_plugin_grants(plugin_root: &Path) -> PluginGrantFile {
    let Ok(text) = fs::read_to_string(grants_path(plugin_root)) else {
        return PluginGrantFile::default();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return PluginGrantFile::default();
    };
    parse_plugin_grants(&value)
}

fn parse_plugin_grants(value: &Value) -> PluginGrantFile {
    let Some(root) = value.as_object() else {
        return PluginGrantFile::default();
    };
    let Some(plugins) = root.get("plugins").and_then(Value::as_object) else {
        return PluginGrantFile::default();
    };
    let mut records = BTreeMap::new();
    for (plugin_id, raw) in plugins {
        let Some(object) = raw.as_object() else {
            continue;
        };
        let mut grants = Vec::new();
        if let Some(list) = object.get("capabilityGrants").and_then(Value::as_array) {
            for item in list {
                let Some(entry) = item.as_object() else {
                    continue;
                };
                let Some(id) = entry.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if !is_known_capability(id) {
                    continue;
                }
                let scope = entry
                    .get("scope")
                    .and_then(Value::as_str)
                    .filter(|scope| valid_scope(scope))
                    .unwrap_or("workspace");
                grants.push(CapabilityGrant {
                    id: id.to_owned(),
                    scope: scope.to_owned(),
                });
            }
        }
        records.insert(
            plugin_id.clone(),
            PluginGrantRecord {
                capability_grants: grants,
                consented_at: object
                    .get("consentedAt")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                consented_version: object
                    .get("consentedVersion")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                epoch: object
                    .get("epoch")
                    .and_then(Value::as_i64)
                    .or_else(|| {
                        object
                            .get("epoch")
                            .and_then(Value::as_f64)
                            .filter(|value| value.fract() == 0.0)
                            .map(|value| value as i64)
                    })
                    .unwrap_or(0),
            },
        );
    }
    PluginGrantFile { plugins: records }
}

fn grant_file_to_json(file: &PluginGrantFile) -> Value {
    let mut plugins = Map::new();
    for (plugin_id, record) in &file.plugins {
        plugins.insert(
            plugin_id.clone(),
            json!({
                "capabilityGrants": record.capability_grants.iter().map(CapabilityGrant::to_json).collect::<Vec<_>>(),
                "consentedAt": record.consented_at,
                "consentedVersion": record.consented_version,
                "epoch": record.epoch,
            }),
        );
    }
    json!({"plugins": Value::Object(plugins), "version": 1})
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "授权文件缺少父目录".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建授权目录失败：{error}"))?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "plugin-grants.json".to_owned()),
        crate::extensions::unique_stamp()
    ));
    let body = format!(
        "{}\n",
        serde_json::to_string_pretty(value).map_err(|error| error.to_string())?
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
        return Err(format!("写入授权文件失败：{error}"));
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("替换授权文件失败：{error}"));
    }
    Ok(())
}

fn append_grant_audit(plugin_root: &Path, plugin_id: &str, event_type: &str, version: &str) {
    append_plugin_audit(
        plugin_root,
        json!({
            "at": now_iso(),
            "pluginId": plugin_id,
            "type": event_type,
            "version": version,
        }),
    );
}

pub fn write_plugin_grants(
    plugin_root: &Path,
    plugin_id: &str,
    version: &str,
    grants: &[CapabilityGrant],
) -> Result<PluginGrantRecord, String> {
    let plugin_id = plugin_id.trim();
    if plugin_id.is_empty() {
        return Err("插件 id 不能为空".to_owned());
    }
    let mut state = read_plugin_grants(plugin_root);
    let previous_epoch = state
        .plugins
        .get(plugin_id)
        .map(|record| record.epoch)
        .unwrap_or(0);
    let mut cleaned = Vec::new();
    for grant in grants {
        if !is_known_capability(&grant.id) || !valid_scope(&grant.scope) {
            return Err(format!("不支持的能力授权：{}", grant.id));
        }
        let entry = CapabilityGrant {
            id: grant.id.clone(),
            scope: grant.scope.clone(),
        };
        if !cleaned.contains(&entry) {
            cleaned.push(entry);
        }
    }
    let record = PluginGrantRecord {
        capability_grants: cleaned,
        consented_at: now_iso(),
        consented_version: version.to_owned(),
        epoch: previous_epoch + 1,
    };
    state.plugins.insert(plugin_id.to_owned(), record.clone());
    write_json_atomic(&grants_path(plugin_root), &grant_file_to_json(&state))?;
    append_grant_audit(plugin_root, plugin_id, "grants_updated", version);
    Ok(record)
}

pub fn revoke_plugin_grants(plugin_root: &Path, plugin_id: &str) -> Result<bool, String> {
    let mut state = read_plugin_grants(plugin_root);
    let Some(previous) = state.plugins.get(plugin_id).cloned() else {
        return Ok(false);
    };
    let record = PluginGrantRecord {
        capability_grants: Vec::new(),
        consented_at: now_iso(),
        consented_version: previous.consented_version.clone(),
        epoch: previous.epoch + 1,
    };
    state.plugins.insert(plugin_id.to_owned(), record);
    write_json_atomic(&grants_path(plugin_root), &grant_file_to_json(&state))?;
    append_grant_audit(
        plugin_root,
        plugin_id,
        "grants_revoked",
        &previous.consented_version,
    );
    Ok(true)
}

pub fn plugin_grants_cover(
    record: Option<&PluginGrantRecord>,
    version: &str,
    required: &[CapabilityGrant],
) -> bool {
    let Some(record) = record else {
        return required.is_empty();
    };
    if record.consented_version != version {
        return false;
    }
    required.iter().all(|wanted| {
        record
            .capability_grants
            .iter()
            .any(|grant| grant.id == wanted.id && grant.scope == wanted.scope)
    })
}

pub fn requested_capability_grants(capabilities: &[String]) -> Vec<CapabilityGrant> {
    let mut grants = Vec::new();
    for id in capabilities {
        let id = id.trim();
        if !is_known_capability(id) {
            continue;
        }
        let grant = CapabilityGrant::workspace(id);
        if !grants.contains(&grant) {
            grants.push(grant);
        }
    }
    grants
}

pub fn sensitive_capability_grants(capabilities: &[String]) -> Vec<CapabilityGrant> {
    requested_capability_grants(capabilities)
        .into_iter()
        .filter(|grant| is_sensitive_capability(&grant.id))
        .collect()
}

/// 社区/本地插件当前版本是否已对全部敏感能力授权（官方/内置视为自动授权）。
pub fn plugin_capabilities_covered(plugin_root: &Path, plugin: &PluginRecord) -> bool {
    if matches!(plugin.trust.as_str(), "builtin" | "official") {
        return true;
    }
    let sensitive = sensitive_capability_grants(&plugin.capabilities);
    if sensitive.is_empty() {
        return true;
    }
    let grants = read_plugin_grants(plugin_root);
    plugin_grants_cover(grants.plugins.get(&plugin.id), &plugin.version, &sensitive)
}

// ── 扩展宿主规格与分层 ────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeTier {
    T1,
    T2,
    T3,
}

impl RuntimeTier {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeTier::T1 => "T1",
            RuntimeTier::T2 => "T2",
            RuntimeTier::T3 => "T3",
        }
    }
}

pub fn runtime_tier(trust: &str) -> RuntimeTier {
    match trust {
        "builtin" | "official" => RuntimeTier::T1,
        "community" => RuntimeTier::T2,
        _ => RuntimeTier::T3,
    }
}

fn sanitize_plugin_id(plugin_id: &str) -> String {
    plugin_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect()
}

pub fn plugin_data_dir(plugin_root: &Path, plugin_id: &str) -> PathBuf {
    plugin_root.join("data").join(sanitize_plugin_id(plugin_id))
}

fn ensure_plugin_data_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| format!("创建插件数据目录失败：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePluginSpec {
    pub id: String,
    pub name: String,
    pub version: String,
    pub root_path: PathBuf,
    pub data_path: PathBuf,
    pub entry: PathBuf,
    pub tier: RuntimeTier,
    pub requested: Vec<CapabilityGrant>,
    pub granted: Vec<CapabilityGrant>,
}

/// 解析启用插件的 runtime 规格；入口必须在插件根内且为真实文件（不跟随符号链接逃逸）。
pub fn runtime_plugin_specs(
    plugin_root: &Path,
    plugins: &[PluginRecord],
) -> Vec<RuntimePluginSpec> {
    let grant_file = read_plugin_grants(plugin_root);
    let mut specs = Vec::new();
    for plugin in plugins {
        if !plugin.enabled {
            continue;
        }
        let Some(entry_relative) = plugin.runtime_entry.as_deref() else {
            continue;
        };
        let Some(root_path) = plugin.root_path.as_ref() else {
            continue;
        };
        let Some(entry) = resolve_runtime_entry(root_path, entry_relative) else {
            continue;
        };
        if plugin
            .capabilities
            .iter()
            .any(|capability| !is_known_capability(capability.trim()))
        {
            continue;
        }
        let requested = requested_capability_grants(&plugin.capabilities);
        let sensitive: Vec<CapabilityGrant> = requested
            .iter()
            .filter(|grant| is_sensitive_capability(&grant.id))
            .cloned()
            .collect();
        let official = matches!(plugin.trust.as_str(), "builtin" | "official");
        let covered = plugin_grants_cover(
            grant_file.plugins.get(&plugin.id),
            &plugin.version,
            &sensitive,
        );
        if !official && !covered {
            // 敏感能力未授权：发现层已把插件置为停用；这里再兜底拒绝激活。
            continue;
        }
        let granted = if official || covered {
            requested.clone()
        } else {
            requested
                .iter()
                .filter(|grant| !is_sensitive_capability(&grant.id))
                .cloned()
                .collect()
        };
        let Ok(canonical_root) = fs::canonicalize(root_path) else {
            continue;
        };
        let data_path = plugin_data_dir(plugin_root, &plugin.id);
        specs.push(RuntimePluginSpec {
            id: plugin.id.clone(),
            name: plugin.name.clone(),
            version: plugin.version.clone(),
            root_path: canonical_root,
            data_path,
            entry,
            tier: runtime_tier(&plugin.trust),
            requested,
            granted,
        });
    }
    specs
}

fn resolve_runtime_entry(root: &Path, entry: &str) -> Option<PathBuf> {
    let entry = entry.trim();
    if entry.is_empty() || entry.contains('\0') {
        return None;
    }
    let path = Path::new(entry);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        return None;
    }
    let canonical_root = fs::canonicalize(root).ok()?;
    let candidate = canonical_root.join(path);
    if !candidate.is_file() {
        return None;
    }
    let canonical_entry = fs::canonicalize(&candidate).ok()?;
    canonical_entry
        .starts_with(&canonical_root)
        .then_some(canonical_entry)
}

// ── 能力处理 ──────────────────────────────────────────────────────────────

pub type OpenViewHandler = Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;
pub type ShowNotificationHandler =
    Arc<dyn Fn(&str, &str, Option<&str>) -> Result<(), String> + Send + Sync>;
pub type ReadSessionsHandler = Arc<dyn Fn(Option<u32>) -> Result<Value, String> + Send + Sync>;

#[derive(Clone, Default)]
pub struct RuntimeHandlers {
    pub open_view: Option<OpenViewHandler>,
    pub show_notification: Option<ShowNotificationHandler>,
    pub read_sessions: Option<ReadSessionsHandler>,
}

impl std::fmt::Debug for RuntimeHandlers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeHandlers")
            .field("open_view", &self.open_view.is_some())
            .field("show_notification", &self.show_notification.is_some())
            .field("read_sessions", &self.read_sessions.is_some())
            .finish()
    }
}

fn audit_capability(
    plugin_root: &Path,
    spec: &RuntimePluginSpec,
    capability: &str,
    event_type: &str,
) {
    append_plugin_audit(
        plugin_root,
        json!({
            "at": now_iso(),
            "capability": capability,
            "pluginId": spec.id,
            "type": event_type,
            "version": spec.version,
        }),
    );
}

fn settings_file(plugin_root: &Path, plugin_id: &str) -> PathBuf {
    plugin_data_dir(plugin_root, plugin_id).join("settings.json")
}

fn read_plugin_settings(plugin_root: &Path, plugin_id: &str) -> Map<String, Value> {
    let Ok(text) = fs::read_to_string(settings_file(plugin_root, plugin_id)) else {
        return Map::new();
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_plugin_settings(
    plugin_root: &Path,
    plugin_id: &str,
    settings: &Map<String, Value>,
) -> Result<(), String> {
    let data_dir = plugin_data_dir(plugin_root, plugin_id);
    ensure_plugin_data_dir(&data_dir)?;
    let path = data_dir.join("settings.json");
    let body = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(settings.clone()))
            .map_err(|error| error.to_string())?
    );
    let temporary = data_dir.join(format!(".settings.{}.tmp", std::process::id()));
    fs::write(&temporary, body.as_bytes()).map_err(|error| error.to_string())?;
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.to_string()
    })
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
    let mut parts: Vec<String> = Vec::new();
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

fn sensitive_relative_segments(parts: &[String]) -> bool {
    let name = parts.last().map(String::as_str).unwrap_or("");
    let lower = name.to_ascii_lowercase();
    parts
        .iter()
        .any(|segment| matches!(segment.as_str(), ".ssh" | ".aws" | ".nibi"))
        || (parts.iter().any(|segment| segment == ".git") && name == "config")
        || lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

fn read_workspace_file(
    workspace: &Path,
    params: Option<&Map<String, Value>>,
) -> Result<Value, String> {
    let requested = params
        .and_then(|params| params.get("path"))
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
        .fold(workspace.to_path_buf(), |path, part| path.join(part));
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
    let metadata =
        fs::metadata(&canonical).map_err(|_| "Requested path is not a file".to_owned())?;
    if !metadata.is_file() {
        return Err("Requested path is not a file".to_owned());
    }
    let max_bytes = params
        .and_then(|params| params.get("maxBytes"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| (value.floor() as u64).min(EXTENSION_MAX_FILE_BYTES))
        .unwrap_or(EXTENSION_MAX_FILE_BYTES);
    let bytes = fs::read(&canonical).map_err(|error| error.to_string())?;
    let size = bytes.len() as u64;
    let truncated = size > max_bytes;
    let content = String::from_utf8_lossy(&bytes[..size.min(max_bytes) as usize]).into_owned();
    Ok(json!({
        "content": content,
        "size": size,
        "truncated": truncated,
    }))
}

/// 处理一条插件能力调用；调用方必须传入已通过父进程校验的插件规格。
#[allow(clippy::too_many_arguments)]
pub fn handle_capability(
    plugin_root: &Path,
    workspace: &Path,
    spec: &RuntimePluginSpec,
    handlers: &RuntimeHandlers,
    notification_times: &Mutex<HashMap<String, Vec<u64>>>,
    capability: &str,
    params: Option<&Map<String, Value>>,
    now: u64,
) -> Result<Value, String> {
    let granted = spec.granted.iter().any(|grant| grant.id == capability);
    if !granted {
        audit_capability(plugin_root, spec, capability, "capability_denied");
        return Err("Capability is not granted".to_owned());
    }
    let result = (|| -> Result<Value, String> {
        match capability {
            "nibi.sessions.read" => {
                let Some(handler) = &handlers.read_sessions else {
                    return Err("capability_unavailable".to_owned());
                };
                let limit = params
                    .and_then(|params| params.get("limit"))
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                    .map(|value| value.clamp(1.0, 100.0).floor() as u32);
                handler(limit)
            }
            "nibi.workspace.files.read" => read_workspace_file(workspace, params),
            "nibi.ui.view" => {
                let Some(handler) = &handlers.open_view else {
                    return Err("capability_unavailable".to_owned());
                };
                let surface_id = params
                    .and_then(|params| params.get("surfaceId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if surface_id.is_empty() {
                    return Err("invalid_params".to_owned());
                }
                handler(&spec.id, surface_id)?;
                Ok(Value::Null)
            }
            "nibi.settings.own" => {
                let op = params
                    .and_then(|params| params.get("op"))
                    .and_then(Value::as_str);
                if op == Some("set") {
                    let patch = params
                        .and_then(|params| params.get("patch"))
                        .and_then(Value::as_object);
                    let mut current = read_plugin_settings(plugin_root, &spec.id);
                    if let Some(patch) = patch {
                        for (key, value) in patch {
                            current.insert(key.clone(), value.clone());
                        }
                    }
                    write_plugin_settings(plugin_root, &spec.id, &current)?;
                    Ok(Value::Object(current))
                } else {
                    Ok(Value::Object(read_plugin_settings(plugin_root, &spec.id)))
                }
            }
            "nibi.notifications.show" => {
                let day_ago = now.saturating_sub(24 * 60 * 60 * 1000);
                let minute_ago = now.saturating_sub(60_000);
                let mut map = notification_times
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let times = map.entry(spec.id.clone()).or_default();
                times.retain(|time| *time > day_ago);
                let last_minute = times.iter().filter(|time| **time > minute_ago).count();
                if last_minute >= 1 || times.len() >= 20 {
                    return Err("rate_limited".to_owned());
                }
                times.push(now);
                drop(map);
                let title = params
                    .and_then(|params| params.get("title"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if title.is_empty() {
                    return Err("invalid_params".to_owned());
                }
                let body = params
                    .and_then(|params| params.get("body"))
                    .and_then(Value::as_str);
                if let Some(handler) = &handlers.show_notification {
                    handler(&spec.id, title, body)?;
                }
                Ok(Value::Null)
            }
            _ => Err("capability_unavailable".to_owned()),
        }
    })();
    match &result {
        Ok(_) => audit_capability(plugin_root, spec, capability, "capability_invoked"),
        Err(error) if error != "rate_limited" => {
            audit_capability(plugin_root, spec, capability, "capability_denied")
        }
        Err(_) => {}
    }
    result
}

// ── 子进程宿主监督 ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePluginStatus {
    pub plugin_id: String,
    pub tier: String,
    pub state: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeLogEntry {
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct RuntimeOptions {
    pub node_binary: Option<PathBuf>,
    pub force_permission_model: Option<bool>,
}

struct RuntimeChild {
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    plugin_ids: Vec<String>,
}

const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MANIFEST_CANDIDATES: &[&str] = &[
    ".nibi-plugin/plugin.json",
    "plugin.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".zcode-plugin/plugin.json",
    "package.json",
];

/// 已启动的扩展宿主进程组（纯 Rust [`crate::plugin_host_rust::RustPluginHost`] + 可选遗留 Node 组）。
///
/// Drop 时先优雅关停纯 Rust 宿主，再关闭遗留 Node 子进程组，超时后强杀。
pub struct PluginRuntimeHost {
    rust_host: Option<crate::plugin_host_rust::RustPluginHost>,
    children: Mutex<Vec<RuntimeChild>>,
    statuses: Vec<RuntimePluginStatus>,
    logs: Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
}

impl PluginRuntimeHost {
    pub fn start(
        plugin_root: &Path,
        workspace: &Path,
        plugins: &[PluginRecord],
        handlers: RuntimeHandlers,
        options: RuntimeOptions,
    ) -> Self {
        let logs: Arc<Mutex<VecDeque<RuntimeLogEntry>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_ENTRIES)));
        let notification_times: NotificationTimes = Arc::new(Mutex::new(HashMap::new()));
        let mut host = Self {
            rust_host: None,
            children: Mutex::new(Vec::new()),
            statuses: Vec::new(),
            logs: logs.clone(),
        };

        let mut rust_plugins = Vec::new();
        let mut rust_manifests: HashMap<String, Value> = HashMap::new();
        let mut legacy_plugins: Vec<(PluginRecord, crate::plugin_host_rust::HostBackendSelection)> =
            Vec::new();

        for plugin in plugins {
            if !plugin.enabled {
                continue;
            }
            let Some(root_path) = plugin.root_path.as_ref() else {
                continue;
            };
            let manifest =
                match load_plugin_manifest_safe(root_path, plugin.runtime_entry.as_deref()) {
                    Ok(Some(manifest)) => manifest,
                    Ok(None) => continue,
                    Err(code) => {
                        push_log(
                            &logs,
                            "warn",
                            format!("blocked {}: manifest rejected ({code})", plugin.id),
                        );
                        host.statuses.push(RuntimePluginStatus {
                            plugin_id: plugin.id.clone(),
                            tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                            state: "blocked".to_owned(),
                            detail: Some(format!("{code}: 插件清单安全校验失败（fail-closed）")),
                        });
                        continue;
                    }
                };
            let selection = crate::plugin_host_rust::select_host_backend(false, &manifest);
            match selection {
                crate::plugin_host_rust::HostBackendSelection::RustNative { .. } => {
                    rust_manifests.insert(plugin.id.clone(), manifest);
                    rust_plugins.push(plugin.clone());
                }
                crate::plugin_host_rust::HostBackendSelection::UnsupportedLegacyJs { .. }
                | crate::plugin_host_rust::HostBackendSelection::LegacyNode { .. } => {
                    legacy_plugins.push((plugin.clone(), selection));
                }
                crate::plugin_host_rust::HostBackendSelection::NoExecutableRuntime => {}
            }
        }

        if !rust_plugins.is_empty() {
            let paid_facts = crate::paths::ShellPaths::resolve()
                .map(|shell| {
                    crate::plugin_security::load_paid_plugin_facts(
                        &shell.credentials_file(),
                        shell.home(),
                    )
                })
                .unwrap_or_default();
            let rust_options = crate::plugin_host_rust::RustHostOptions {
                has_node: false,
                workspace: workspace.to_path_buf(),
                handlers: handlers.clone(),
                paid_facts,
                ..crate::plugin_host_rust::RustHostOptions::default()
            };
            let rust_host = crate::plugin_host_rust::RustPluginHost::start(
                plugin_root,
                &rust_plugins,
                &rust_manifests,
                rust_options,
            );
            for status in rust_host.statuses() {
                host.statuses.push(runtime_status_from_rust(status));
            }
            host.rust_host = Some(rust_host);
        }

        if legacy_plugins.is_empty() {
            return host;
        }

        let legacy_env_enabled = env::var("NIBI_PLUGIN_LEGACY_NODE_HOST").as_deref() == Ok("1");
        let node_binary = resolve_legacy_node_binary(&options, legacy_env_enabled);
        let Some(node_binary) = node_binary.filter(|binary| node_binary_available(binary)) else {
            for (plugin, selection) in legacy_plugins {
                let detail = legacy_unsupported_detail(&selection, None);
                push_log(&logs, "warn", format!("skipped {}: {detail}", plugin.id));
                host.statuses.push(RuntimePluginStatus {
                    plugin_id: plugin.id,
                    tier: runtime_tier(&plugin.trust).as_str().to_owned(),
                    state: "unsupported".to_owned(),
                    detail: Some(detail),
                });
            }
            return host;
        };

        let selections_by_id: HashMap<String, crate::plugin_host_rust::HostBackendSelection> =
            legacy_plugins
                .iter()
                .map(|(plugin, selection)| (plugin.id.clone(), selection.clone()))
                .collect();
        let legacy_records: Vec<PluginRecord> = legacy_plugins
            .into_iter()
            .map(|(mut plugin, selection)| {
                if plugin.runtime_entry.is_none()
                    && let crate::plugin_host_rust::HostBackendSelection::UnsupportedLegacyJs {
                        entry: Some(entry),
                        ..
                    }
                    | crate::plugin_host_rust::HostBackendSelection::LegacyNode { entry } =
                        selection
                {
                    plugin.runtime_entry = Some(entry);
                }
                plugin
            })
            .collect();
        let specs = runtime_plugin_specs(plugin_root, &legacy_records);
        if specs.is_empty() {
            return host;
        }

        let permission_support = options
            .force_permission_model
            .unwrap_or_else(|| node_supports_permission(&node_binary));
        let plugins_by_id: HashMap<String, RuntimePluginSpec> = specs
            .iter()
            .cloned()
            .map(|spec| (spec.id.clone(), spec))
            .collect();
        let mut groups: Vec<(RuntimeTier, Vec<RuntimePluginSpec>)> = Vec::new();
        let t1: Vec<RuntimePluginSpec> = specs
            .iter()
            .filter(|spec| spec.tier == RuntimeTier::T1)
            .cloned()
            .collect();
        if !t1.is_empty() {
            groups.push((RuntimeTier::T1, t1));
        }
        let t2: Vec<RuntimePluginSpec> = specs
            .iter()
            .filter(|spec| spec.tier == RuntimeTier::T2)
            .cloned()
            .collect();
        if !t2.is_empty() {
            groups.push((RuntimeTier::T2, t2));
        }
        for spec in specs
            .iter()
            .filter(|spec| spec.tier == RuntimeTier::T3)
            .cloned()
        {
            groups.push((RuntimeTier::T3, vec![spec]));
        }
        for (tier, group_specs) in groups {
            let pending: PendingActivations = Arc::new(Mutex::new(HashMap::new()));
            let spawned = spawn_group(
                &node_binary,
                permission_support,
                plugin_root,
                workspace,
                tier,
                &group_specs,
                handlers.clone(),
                logs.clone(),
                notification_times.clone(),
                pending.clone(),
                plugins_by_id.clone(),
            );
            match spawned {
                Ok(child) => {
                    let stdin = child.stdin.clone();
                    let plugin_ids = child.plugin_ids.clone();
                    host.children
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(child);
                    for spec in &group_specs {
                        let status = activate_spec(&stdin, &pending, spec, &logs);
                        host.statuses.push(status);
                    }
                    let _ = plugin_ids;
                }
                Err(error) => {
                    push_log(
                        &logs,
                        "error",
                        format!("failed to spawn {} extension host: {error}", tier.as_str()),
                    );
                    for spec in &group_specs {
                        let detail = match selections_by_id.get(&spec.id) {
                            Some(selection) => legacy_unsupported_detail(selection, Some(&error)),
                            None => format!("legacy_js_runtime_unavailable: {error}"),
                        };
                        host.statuses.push(RuntimePluginStatus {
                            plugin_id: spec.id.clone(),
                            tier: tier.as_str().to_owned(),
                            state: "unsupported".to_owned(),
                            detail: Some(detail),
                        });
                    }
                }
            }
        }
        host
    }

    pub fn statuses(&self) -> &[RuntimePluginStatus] {
        &self.statuses
    }

    pub fn status_for(&self, plugin_id: &str) -> Option<&RuntimePluginStatus> {
        self.statuses
            .iter()
            .find(|status| status.plugin_id == plugin_id)
    }

    pub fn surfaces(&self) -> &[crate::plugin_ui_bridge::PluginUiSurface] {
        self.rust_host
            .as_ref()
            .map_or(&[], crate::plugin_host_rust::RustPluginHost::surfaces)
    }

    pub fn active_count(&self) -> usize {
        self.statuses
            .iter()
            .filter(|status| status.state == "active")
            .count()
    }

    pub fn process_count(&self) -> usize {
        let rust_count = self
            .rust_host
            .as_ref()
            .map_or(0, crate::plugin_host_rust::RustPluginHost::process_count);
        let node_count = self
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        rust_count + node_count
    }

    pub fn logs(&self) -> Vec<RuntimeLogEntry> {
        let mut combined = self
            .logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if let Some(rust_host) = self.rust_host.as_ref() {
            combined.extend(rust_host.logs());
        }
        combined
    }

    pub fn call_mcp_tool(
        &self,
        plugin_id: &str,
        tool_name: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let Some(rust_host) = self.rust_host.as_ref() else {
            return Err("mcp_plugin_not_active".to_owned());
        };
        rust_host.call_mcp_tool(plugin_id, tool_name, arguments, timeout)
    }

    pub fn shutdown(&self) {
        if let Some(rust_host) = self.rust_host.as_ref() {
            rust_host.shutdown();
        }
        let mut children = self.children.lock().unwrap_or_else(PoisonError::into_inner);
        for child in children.iter_mut() {
            if let Ok(mut stdin) = child.stdin.lock() {
                let _ = stdin.write_all(b"{\"type\":\"shutdown\"}\n");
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
                if started.elapsed() >= Duration::from_secs(3) {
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

impl Drop for PluginRuntimeHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn runtime_status_from_rust(
    status: &crate::plugin_host_rust::RustPluginStatus,
) -> RuntimePluginStatus {
    let detail = match (status.code, status.detail.as_deref()) {
        (Some(code), Some(message)) => Some(format!("{code}: {message}")),
        (Some(code), None) => Some(code.to_owned()),
        (None, Some(message)) => Some(message.to_owned()),
        (None, None) => None,
    };
    RuntimePluginStatus {
        plugin_id: status.plugin_id.clone(),
        tier: status.tier.clone(),
        state: status.state.clone(),
        detail,
    }
}

fn legacy_unsupported_detail(
    selection: &crate::plugin_host_rust::HostBackendSelection,
    spawn_error: Option<&str>,
) -> String {
    match (selection, spawn_error) {
        (
            crate::plugin_host_rust::HostBackendSelection::UnsupportedLegacyJs {
                code,
                message,
                ..
            },
            Some(error),
        ) => format!("{code}: {message} ({error})"),
        (
            crate::plugin_host_rust::HostBackendSelection::UnsupportedLegacyJs {
                code,
                message,
                ..
            },
            None,
        ) => format!("{code}: {message}"),
        (_, Some(error)) => format!("legacy_js_runtime_unavailable: {error}"),
        (_, None) => "legacy_js_runtime_unavailable: 当前环境未提供可用 Node 运行时".to_owned(),
    }
}

fn read_manifest_file_no_follow(root: &Path, rel: &str) -> Result<Option<Vec<u8>>, &'static str> {
    let mut current = root.to_path_buf();
    let segments: Vec<&str> = rel.split('/').collect();
    if let Some((last, dirs)) = segments.split_last() {
        for dir in dirs {
            current.push(dir);
            match fs::symlink_metadata(&current) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err("manifest_symlink_denied");
                    }
                    if !meta.is_dir() {
                        return Ok(None);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err("manifest_read_failed"),
            }
        }
        current.push(last);
    }
    match fs::symlink_metadata(&current) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("manifest_symlink_denied");
            }
            if !meta.file_type().is_file() {
                return Ok(None);
            }
            if meta.len() > MAX_MANIFEST_BYTES {
                return Err("manifest_too_large");
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("manifest_read_failed"),
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // 原因：symlink_metadata 与 open 之间存在 TOCTOU 窗口；叠加 O_NOFOLLOW 防止打开符号链接。
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = match opts.open(&current) {
        Ok(file) => file,
        Err(error) => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Err("manifest_symlink_denied");
            }
            let _ = error;
            return Err("manifest_read_failed");
        }
    };
    let meta = file.metadata().map_err(|_| "manifest_read_failed")?;
    if !meta.is_file() {
        return Err("manifest_invalid_type");
    }
    let mut buf = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "manifest_read_failed")?;
    if (buf.len() as u64) > MAX_MANIFEST_BYTES {
        return Err("manifest_too_large");
    }
    Ok(Some(buf))
}

fn manifest_declares_runtime_or_surface(manifest: &Value) -> bool {
    let view = manifest
        .get("extensions")
        .and_then(Value::as_object)
        .and_then(|ext| ext.get("com.nibistudio.nibi"))
        .and_then(Value::as_object)
        .or_else(|| manifest.as_object());
    let Some(view) = view else {
        return false;
    };
    let has_non_empty = |map: &Map<String, Value>, keys: &[&str]| {
        keys.iter().any(|key| {
            map.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    };
    let has_entry = has_non_empty(view, &["runtimeEntry", "main", "nativeBinary"])
        || view
            .get("runtime")
            .and_then(Value::as_object)
            .is_some_and(|rt| {
                has_non_empty(
                    rt,
                    &["entry", "nativeBinary", "mcpCommand", "kind", "engine"],
                )
            });
    let has_mcp = view.get("mcpServers").is_some() || manifest.get("mcpServers").is_some();
    let has_surfaces = view
        .get("ui")
        .and_then(Value::as_object)
        .and_then(|ui| ui.get("surfaces"))
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());
    let explicit_js = ["js_runtime", "jsRuntime", "requiresJsRuntime"]
        .iter()
        .any(|key| {
            view.get(*key).and_then(Value::as_bool).unwrap_or(false)
                || manifest.get(*key).and_then(Value::as_bool).unwrap_or(false)
        });
    has_entry || has_mcp || has_surfaces || explicit_js
}

fn load_plugin_manifest_safe(
    root_path: &Path,
    fallback_entry: Option<&str>,
) -> Result<Option<Value>, &'static str> {
    let fallback_entry = fallback_entry
        .map(str::trim)
        .filter(|value| !value.is_empty());
    for rel in MANIFEST_CANDIDATES {
        let Some(bytes) = read_manifest_file_no_follow(root_path, rel)? else {
            continue;
        };
        let mut parsed =
            serde_json::from_slice::<Value>(&bytes).map_err(|_| "manifest_invalid_json")?;
        if let Some(entry) = fallback_entry
            && !manifest_declares_runtime_or_surface(&parsed)
            && let Some(obj) = parsed.as_object_mut()
        {
            obj.insert("runtimeEntry".to_owned(), Value::String(entry.to_owned()));
        }
        return Ok(Some(parsed));
    }
    Ok(fallback_entry.map(|entry| json!({ "runtimeEntry": entry })))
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

fn resolve_legacy_node_binary(
    options: &RuntimeOptions,
    legacy_env_enabled: bool,
) -> Option<PathBuf> {
    if let Some(explicit) = options.node_binary.clone() {
        return Some(explicit);
    }
    if !legacy_env_enabled {
        return None;
    }
    env::var_os("NIBI_NODE_BINARY")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| Some(PathBuf::from("node")))
}

fn node_binary_available(binary: &Path) -> bool {
    if binary.components().count() > 1 || binary.is_absolute() {
        return binary.is_file();
    }
    Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn node_supports_permission(binary: &Path) -> bool {
    Command::new(binary)
        .args([
            "-e",
            "process.exit(process.allowedNodeEnvironmentFlags.has('--permission') ? 0 : 2)",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn spawn_group(
    node_binary: &Path,
    permission_support: bool,
    plugin_root: &Path,
    workspace: &Path,
    tier: RuntimeTier,
    specs: &[RuntimePluginSpec],
    handlers: RuntimeHandlers,
    logs: Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
    notification_times: NotificationTimes,
    pending: PendingActivations,
    plugins_by_id: HashMap<String, RuntimePluginSpec>,
) -> Result<RuntimeChild, String> {
    let mut roots = Vec::new();
    let mut data_paths = Vec::new();
    for spec in specs {
        ensure_plugin_data_dir(&spec.data_path)?;
        let canonical_root = fs::canonicalize(&spec.root_path)
            .map_err(|error| format!("插件根目录不可用：{error}"))?;
        let canonical_data = fs::canonicalize(&spec.data_path)
            .map_err(|error| format!("插件数据目录不可用：{error}"))?;
        if !roots.contains(&canonical_root) {
            roots.push(canonical_root);
        }
        if !data_paths.contains(&canonical_data) {
            data_paths.push(canonical_data);
        }
    }
    let mut args: Vec<String> = Vec::new();
    if permission_support {
        args.push("--permission".to_owned());
        for root in &roots {
            let visible = node_visible_path(root);
            args.push(format!("--allow-fs-read={}", visible.to_string_lossy()));
        }
        for data in &data_paths {
            let visible = node_visible_path(data);
            let value = visible.to_string_lossy();
            args.push(format!("--allow-fs-read={value}"));
            args.push(format!("--allow-fs-write={value}"));
        }
    }
    args.push(format!("--max-old-space-size={EXTENSION_MAX_MEMORY_MB}"));
    args.push("-e".to_owned());
    args.push(PLUGIN_EXTENSION_CHILD_SCRIPT.to_owned());
    let cwd = if tier == RuntimeTier::T3 {
        specs
            .first()
            .map(|spec| node_visible_path(&spec.root_path))
            .unwrap_or_else(|| node_visible_path(workspace))
    } else {
        node_visible_path(workspace)
    };
    let mut command = Command::new(node_binary);
    command
        .args(&args)
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "extension host stdin unavailable".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "extension host stdout unavailable".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "extension host stderr unavailable".to_owned())?;
    let stdin = Arc::new(Mutex::new(stdin));
    let reader_stdin = stdin.clone();
    let reader_logs = logs.clone();
    let reader_plugin_root = plugin_root.to_path_buf();
    let reader_workspace = workspace.to_path_buf();
    let reader_pending = pending.clone();
    thread::Builder::new()
        .name(format!("plugin-host-{}", tier.as_str()))
        .spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(message) = serde_json::from_str::<Value>(line) else {
                    push_log(
                        &reader_logs,
                        "warn",
                        format!("invalid extension output: {}", truncate_text(line)),
                    );
                    continue;
                };
                handle_child_message(
                    &message,
                    &reader_stdin,
                    &reader_plugin_root,
                    &reader_workspace,
                    &handlers,
                    &reader_logs,
                    &notification_times,
                    &reader_pending,
                    &plugins_by_id,
                );
            }
            let mut waiters = reader_pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (_, sender) in waiters.drain() {
                let _ = sender.send(Err("Extension host exited before activation".to_owned()));
            }
        })
        .map_err(|error| error.to_string())?;
    let stderr_logs = logs.clone();
    thread::Builder::new()
        .name(format!("plugin-host-stderr-{}", tier.as_str()))
        .spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    push_log(&stderr_logs, "stderr", line);
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(RuntimeChild {
        child: Mutex::new(child),
        stdin,
        plugin_ids: specs.iter().map(|spec| spec.id.clone()).collect(),
    })
}

fn truncate_text(value: &str) -> String {
    value.chars().take(200).collect()
}

/// Windows `canonicalize` 产出 `\\?\C:\...`；Node 的权限白名单与 `pathToFileURL`
/// 用的是普通绝对路径（`realpathSync` 不带 verbatim 前缀），传给子进程前必须还原。
fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// 传给 Node 子进程的路径：存在则先 canonicalize，再剥掉 Windows verbatim 前缀。
fn node_visible_path(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .map(|canonical| strip_verbatim_prefix(&canonical))
        .unwrap_or_else(|_| strip_verbatim_prefix(path))
}

#[allow(clippy::too_many_arguments)]
fn handle_child_message(
    message: &Value,
    stdin: &Arc<Mutex<ChildStdin>>,
    plugin_root: &Path,
    workspace: &Path,
    handlers: &RuntimeHandlers,
    logs: &Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
    notification_times: &Mutex<HashMap<String, Vec<u64>>>,
    pending: &PendingActivations,
    plugins_by_id: &HashMap<String, RuntimePluginSpec>,
) {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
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
            push_log(logs, level, text.to_owned());
        }
        "activated" | "activationError" => {
            let plugin_id = message
                .get("pluginId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let waiter = pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(plugin_id);
            if let Some(sender) = waiter {
                if kind == "activated" {
                    let _ = sender.send(Ok(()));
                } else {
                    let error = message
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("Plugin activation failed");
                    let _ = sender.send(Err(truncate_text(error)));
                }
            }
        }
        "capability" => {
            let request_id = message.get("id").cloned().unwrap_or(json!(0));
            let plugin_id = message
                .get("pluginId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let capability = message
                .get("capability")
                .and_then(Value::as_str)
                .unwrap_or("");
            let params = message.get("params").and_then(Value::as_object);
            let result = match plugins_by_id.get(plugin_id) {
                Some(spec) => handle_capability(
                    plugin_root,
                    workspace,
                    spec,
                    handlers,
                    notification_times,
                    capability,
                    params,
                    now_ms(),
                ),
                None => Err("Unknown plugin".to_owned()),
            };
            let response = match result {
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
            if let Ok(mut stdin) = stdin.lock() {
                let _ = stdin.write_all(format!("{response}\n").as_bytes());
                let _ = stdin.flush();
            }
        }
        _ => {}
    }
}

fn activate_spec(
    stdin: &Arc<Mutex<ChildStdin>>,
    pending: &PendingActivations,
    spec: &RuntimePluginSpec,
    logs: &Arc<Mutex<VecDeque<RuntimeLogEntry>>>,
) -> RuntimePluginStatus {
    let (sender, receiver) = mpsc::channel();
    pending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(spec.id.clone(), sender);
    let message = json!({
        "type": "activate",
        "pluginId": spec.id,
        "entry": node_visible_path(&spec.entry).to_string_lossy(),
        "name": spec.name,
        "version": spec.version,
        "rootPath": node_visible_path(&spec.root_path).to_string_lossy(),
        "dataDir": node_visible_path(&spec.data_path).to_string_lossy(),
    });
    let write_error = {
        let Ok(mut stdin) = stdin.lock() else {
            return RuntimePluginStatus {
                plugin_id: spec.id.clone(),
                tier: spec.tier.as_str().to_owned(),
                state: "failed".to_owned(),
                detail: Some("extension host stdin unavailable".to_owned()),
            };
        };
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .and_then(|_| stdin.flush())
    };
    if let Err(error) = write_error {
        pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&spec.id);
        return RuntimePluginStatus {
            plugin_id: spec.id.clone(),
            tier: spec.tier.as_str().to_owned(),
            state: "failed".to_owned(),
            detail: Some(format!("写入扩展宿主失败：{error}")),
        };
    }
    match receiver.recv_timeout(Duration::from_millis(EXTENSION_ACTIVATION_TIMEOUT_MS)) {
        Ok(Ok(())) => RuntimePluginStatus {
            plugin_id: spec.id.clone(),
            tier: spec.tier.as_str().to_owned(),
            state: "active".to_owned(),
            detail: None,
        },
        Ok(Err(error)) => {
            push_log(
                logs,
                "warn",
                format!("failed to activate {}: {error}", spec.id),
            );
            RuntimePluginStatus {
                plugin_id: spec.id.clone(),
                tier: spec.tier.as_str().to_owned(),
                state: "failed".to_owned(),
                detail: Some(error),
            }
        }
        Err(_) => {
            pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&spec.id);
            push_log(
                logs,
                "warn",
                format!(
                    "failed to activate {}: Plugin activation timed out",
                    spec.id
                ),
            );
            RuntimePluginStatus {
                plugin_id: spec.id.clone(),
                tier: spec.tier.as_str().to_owned(),
                state: "failed".to_owned(),
                detail: Some("Plugin activation timed out".to_owned()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-plugin-runtime-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn make_spec(id: &str, capabilities: &[&str], trust: &str) -> RuntimePluginSpec {
        let requested = capabilities
            .iter()
            .map(|id| CapabilityGrant::workspace(id))
            .collect::<Vec<_>>();
        let official = matches!(trust, "builtin" | "official");
        RuntimePluginSpec {
            id: id.to_owned(),
            name: id.split('@').next().unwrap_or(id).to_owned(),
            version: "1.0.0".to_owned(),
            root_path: PathBuf::from("/tmp/plugin"),
            data_path: PathBuf::from("/tmp/plugin-data"),
            entry: PathBuf::from("/tmp/plugin/index.js"),
            tier: runtime_tier(trust),
            granted: if official {
                requested.clone()
            } else {
                requested
                    .iter()
                    .filter(|grant| !is_sensitive_capability(&grant.id))
                    .cloned()
                    .collect()
            },
            requested,
        }
    }

    fn audit_types(plugin_root: &Path) -> Vec<String> {
        let text = fs::read_to_string(plugin_root.join("plugin-audit.ndjson")).unwrap_or_default();
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|value| value.get("type")?.as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn grants_store_roundtrip_cover_revoke_and_audit() {
        let dir = temp_dir("grants");
        let root = dir.join("plugins");
        fs::create_dir_all(&root).expect("root");
        let sensitive = vec![CapabilityGrant::workspace("nibi.sessions.read")];
        assert!(!plugin_grants_cover(None, "1.0.0", &sensitive));
        assert!(plugin_grants_cover(None, "1.0.0", &[]));

        let record = write_plugin_grants(&root, "demo@local", "1.0.0", &sensitive).expect("write");
        assert_eq!(record.epoch, 1);
        assert_eq!(record.capability_grants, sensitive);
        let state = read_plugin_grants(&root);
        assert!(plugin_grants_cover(
            state.plugins.get("demo@local"),
            "1.0.0",
            &sensitive
        ));
        assert!(!plugin_grants_cover(
            state.plugins.get("demo@local"),
            "1.1.0",
            &sensitive
        ));

        let updated =
            write_plugin_grants(&root, "demo@local", "1.1.0", &sensitive).expect("update");
        assert_eq!(updated.epoch, 2);
        assert!(revoke_plugin_grants(&root, "demo@local").expect("revoke"));
        assert!(!revoke_plugin_grants(&root, "missing@local").expect("absent"));
        let state = read_plugin_grants(&root);
        let revoked = state.plugins.get("demo@local").expect("record");
        assert!(revoked.capability_grants.is_empty());
        assert_eq!(revoked.consented_version, "1.1.0");
        assert_eq!(revoked.epoch, 3);
        let types = audit_types(&root);
        assert!(types.iter().any(|kind| kind == "grants_updated"));
        assert!(types.iter().any(|kind| kind == "grants_revoked"));

        // 损坏文件按没有授权处理，不误放行。
        fs::write(grants_path(&root), "{not-json").expect("corrupt");
        assert!(read_plugin_grants(&root).plugins.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn runtime_specs_classify_tiers_and_require_sensitive_grants() {
        let dir = temp_dir("specs");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        let make = |name: &str, id_suffix: &str, trust: &str, caps: Vec<String>| {
            let root = plugin_root.join(name);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("index.js"), "export function activate() {}").unwrap();
            let sensitive_capabilities = caps
                .iter()
                .filter(|capability| is_sensitive_capability(capability))
                .cloned()
                .collect::<Vec<_>>();
            PluginRecord {
                id: format!("{name}@{id_suffix}"),
                name: name.to_owned(),
                title: name.to_owned(),
                description: String::new(),
                version: "1.0.0".to_owned(),
                marketplace: id_suffix.to_owned(),
                category: "community".to_owned(),
                source: "local".to_owned(),
                trust: trust.to_owned(),
                enabled: true,
                installed: true,
                builtin: false,
                suppressed: false,
                restorable: false,
                conflicting: false,
                root_path: Some(root),
                permissions: Vec::new(),
                capabilities: caps,
                consent_granted: true,
                sensitive_capabilities,
                capability_consent_granted: true,
                package_hash: None,
                paid: false,
                license_allowed: true,
                license_error: None,
                revoked_action: None,
                revoked_reason: None,
                runtime_entry: Some("index.js".to_owned()),
                skills: Vec::new(),
                mcp_servers: Vec::new(),
                subagents: Vec::new(),
            }
        };
        let official = make(
            "official",
            "nibi-official",
            "official",
            vec!["nibi.sessions.read".to_owned()],
        );
        let community_missing = make(
            "community-missing",
            "nibi-official",
            "community",
            vec!["nibi.workspace.files.read".to_owned()],
        );
        let community_granted = make(
            "community-granted",
            "nibi-official",
            "community",
            vec![
                "nibi.settings.own".to_owned(),
                "nibi.sessions.read".to_owned(),
            ],
        );
        write_plugin_grants(
            &plugin_root,
            "community-granted@nibi-official",
            "1.0.0",
            &[CapabilityGrant::workspace("nibi.sessions.read")],
        )
        .expect("grant");
        let local = make("local", "inline", "local", Vec::new());
        let specs = runtime_plugin_specs(
            &plugin_root,
            &[official, community_missing, community_granted, local],
        );
        let ids: Vec<&str> = specs.iter().map(|spec| spec.id.as_str()).collect();
        assert!(ids.contains(&"official@nibi-official"));
        assert!(!ids.contains(&"community-missing@nibi-official"));
        assert!(ids.contains(&"community-granted@nibi-official"));
        assert!(ids.contains(&"local@inline"));
        assert_eq!(
            specs
                .iter()
                .find(|spec| spec.id == "official@nibi-official")
                .unwrap()
                .tier,
            RuntimeTier::T1
        );
        assert_eq!(
            specs
                .iter()
                .find(|spec| spec.id == "community-granted@nibi-official")
                .unwrap()
                .tier,
            RuntimeTier::T2
        );
        assert_eq!(
            specs
                .iter()
                .find(|spec| spec.id == "local@inline")
                .unwrap()
                .tier,
            RuntimeTier::T3
        );
        assert!(
            specs
                .iter()
                .find(|spec| spec.id == "community-granted@nibi-official")
                .unwrap()
                .granted
                .iter()
                .any(|grant| grant.id == "nibi.sessions.read")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn capability_files_settings_notifications_and_audit_are_enforced() {
        let dir = temp_dir("capability");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        fs::create_dir_all(&plugin_root).unwrap();
        fs::create_dir_all(workspace.join(".nibi")).unwrap();
        fs::create_dir_all(workspace.join(".git")).unwrap();
        fs::write(workspace.join("hello.txt"), "hello plugin").unwrap();
        fs::write(workspace.join(".env"), "SECRET=1").unwrap();
        fs::write(workspace.join("key.pem"), "pem").unwrap();
        fs::write(workspace.join(".git/config"), "config").unwrap();
        let spec = make_spec(
            "demo@local",
            &[
                "nibi.workspace.files.read",
                "nibi.settings.own",
                "nibi.notifications.show",
                "nibi.sessions.read",
                "nibi.ui.view",
            ],
            "official",
        );
        let handlers = RuntimeHandlers {
            open_view: Some(Arc::new(|plugin_id, surface_id| {
                assert_eq!(plugin_id, "demo@local");
                assert_eq!(surface_id, "main");
                Ok(())
            })),
            show_notification: Some(Arc::new(|plugin_id, title, body| {
                assert_eq!(plugin_id, "demo@local");
                assert_eq!(title, "hello");
                assert_eq!(body, Some("world"));
                Ok(())
            })),
            read_sessions: Some(Arc::new(|limit| {
                Ok(json!([{"id": "s1", "title": "T", "limit": limit}]))
            })),
        };
        let times = Mutex::new(HashMap::new());
        let read = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.workspace.files.read",
            Some(
                &json!({"path": "hello.txt", "maxBytes": 5})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ),
            1_000,
        )
        .expect("read");
        assert_eq!(read["content"], json!("hello"));
        assert_eq!(read["size"], json!(12));
        assert_eq!(read["truncated"], json!(true));

        for bad in [
            "../hello.txt",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            ".env",
            "key.pem",
            ".git/config",
            ".nibi/x",
            "missing.txt",
        ] {
            let result = handle_capability(
                &plugin_root,
                &workspace,
                &spec,
                &Default::default(),
                &times,
                "nibi.workspace.files.read",
                Some(&json!({"path": bad}).as_object().cloned().unwrap()),
                1_000,
            );
            assert!(result.is_err(), "path should be denied: {bad}");
        }

        let settings_set = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.settings.own",
            Some(
                &json!({"op": "set", "patch": {"a": 1}})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ),
            1_000,
        )
        .expect("settings set");
        assert_eq!(settings_set["a"], json!(1));
        let settings_get = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.settings.own",
            Some(&json!({"op": "get"}).as_object().cloned().unwrap()),
            1_000,
        )
        .expect("settings get");
        assert_eq!(settings_get["a"], json!(1));

        let notification = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.notifications.show",
            Some(
                &json!({"title": "hello", "body": "world"})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ),
            1_000,
        );
        assert_eq!(notification.expect("notification"), Value::Null);
        let limited = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.notifications.show",
            Some(&json!({"title": "hello"}).as_object().cloned().unwrap()),
            1_001,
        );
        assert_eq!(limited.unwrap_err(), "rate_limited");

        let sessions = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.sessions.read",
            Some(&json!({"limit": 5}).as_object().cloned().unwrap()),
            1_000,
        )
        .expect("sessions");
        assert_eq!(sessions[0]["limit"], json!(5));
        let view = handle_capability(
            &plugin_root,
            &workspace,
            &spec,
            &handlers,
            &times,
            "nibi.ui.view",
            Some(&json!({"surfaceId": "main"}).as_object().cloned().unwrap()),
            1_000,
        );
        assert_eq!(view.expect("view"), Value::Null);

        let no_capability = make_spec("demo@local", &[], "official");
        let denied = handle_capability(
            &plugin_root,
            &workspace,
            &no_capability,
            &handlers,
            &times,
            "nibi.sessions.read",
            None,
            1_000,
        );
        assert_eq!(denied.unwrap_err(), "Capability is not granted");
        let types = audit_types(&plugin_root);
        assert!(types.iter().any(|kind| kind == "capability_invoked"));
        assert!(types.iter().any(|kind| kind == "capability_denied"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn node_extension_host_runs_capabilities_end_to_end_when_node_exists() {
        let dir = temp_dir("node");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        fs::create_dir_all(&plugin_root).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("hello.txt"), "host file").unwrap();
        let plugin_dir = plugin_root.join("demo");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join("index.mjs"),
            r#"
export async function activate(context) {
  const before = await context.nibi.settings.get();
  const file = await context.nibi.workspace.readFile("hello.txt");
  await context.nibi.notifications.show({ title: "plugin ready" });
  await context.nibi.settings.set({ started: true, file: file.content, size: file.size, before });
}
export async function deactivate() {}
"#,
        )
        .unwrap();
        write_plugin_grants(
            &plugin_root,
            "demo@inline",
            "1.0.0",
            &[CapabilityGrant::workspace("nibi.workspace.files.read")],
        )
        .unwrap();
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
            root_path: Some(plugin_dir.clone()),
            permissions: Vec::new(),
            capabilities: vec![
                "nibi.settings.own".to_owned(),
                "nibi.workspace.files.read".to_owned(),
                "nibi.notifications.show".to_owned(),
            ],
            consent_granted: true,
            sensitive_capabilities: vec!["nibi.workspace.files.read".to_owned()],
            capability_consent_granted: true,
            package_hash: None,
            paid: false,
            license_allowed: true,
            license_error: None,
            revoked_action: None,
            revoked_reason: None,
            runtime_entry: Some("index.mjs".to_owned()),
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            subagents: Vec::new(),
        };
        let notifications = Arc::new(AtomicUsize::new(0));
        let notifications_for_handler = notifications.clone();
        let handlers = RuntimeHandlers {
            show_notification: Some(Arc::new(move |plugin_id, title, _body| {
                assert_eq!(plugin_id, "demo@inline");
                assert_eq!(title, "plugin ready");
                notifications_for_handler.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })),
            ..RuntimeHandlers::default()
        };
        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            std::slice::from_ref(&record),
            handlers,
            RuntimeOptions {
                node_binary: Some(PathBuf::from("node")),
                force_permission_model: None,
            },
        );
        let node_available = Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !node_available {
            // 无 Node 的 CI 环境跳过端到端断言，但 grants/capability 单测仍覆盖父进程逻辑。
            return;
        }
        let status = host.status_for("demo@inline").cloned().expect("status");
        assert_eq!(
            status.state,
            "active",
            "node extension host should activate: {:?}",
            host.logs()
        );
        assert_eq!(notifications.load(Ordering::SeqCst), 1);
        let settings_path = plugin_data_dir(&plugin_root, "demo@inline").join("settings.json");
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(settings_path).expect("settings"))
                .expect("json");
        assert_eq!(settings["started"], json!(true));
        assert_eq!(settings["file"], json!("host file"));
        assert_eq!(settings["size"], json!(9));
        assert_eq!(settings["before"], json!({}));
        host.shutdown();
        let types = audit_types(&plugin_root);
        assert!(types.iter().any(|kind| kind == "grants_updated"));
        assert!(types.iter().any(|kind| kind == "capability_invoked"));
        let _ = fs::remove_dir_all(dir);
    }

    fn make_record(
        id: &str,
        trust: &str,
        root: PathBuf,
        capabilities: &[&str],
        runtime_entry: Option<&str>,
    ) -> PluginRecord {
        let name = id.split('@').next().unwrap_or(id).to_owned();
        let marketplace = id.split('@').nth(1).unwrap_or("local").to_owned();
        PluginRecord {
            id: id.to_owned(),
            name,
            title: id.to_owned(),
            description: String::new(),
            version: "1.0.0".to_owned(),
            marketplace,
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
            sensitive_capabilities: capabilities
                .iter()
                .filter(|cap| is_sensitive_capability(cap))
                .map(|cap| (*cap).to_owned())
                .collect(),
            capability_consent_granted: true,
            package_hash: None,
            paid: false,
            license_allowed: true,
            license_error: None,
            revoked_action: None,
            revoked_reason: None,
            runtime_entry: runtime_entry.map(str::to_owned),
            skills: Vec::new(),
            mcp_servers: vec!["ui-server".to_owned()],
            subagents: Vec::new(),
        }
    }

    #[cfg(unix)]
    fn write_executable_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("script parent");
        }
        fs::write(path, body).expect("write script");
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod script");
    }

    #[test]
    fn runtime_host_activates_declarative_surface_and_rejects_legacy_js_without_node() {
        let dir = temp_dir("rust-declarative-and-legacy");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        let decl_dir = plugin_root.join("decl-ui");
        let legacy_dir = plugin_root.join("legacy-js");
        fs::create_dir_all(&decl_dir).expect("decl dir");
        fs::create_dir_all(&legacy_dir).expect("legacy dir");
        fs::create_dir_all(&workspace).expect("ws dir");

        fs::write(
            decl_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "decl-ui",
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
            }))
            .expect("decl json"),
        )
        .expect("write decl manifest");
        fs::write(legacy_dir.join("index.js"), "export function activate() {}")
            .expect("write legacy js");
        fs::write(
            legacy_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "legacy-js",
                "js_runtime": true,
                "runtimeEntry": "index.js"
            }))
            .expect("legacy json"),
        )
        .expect("write legacy manifest");

        let decl_record = make_record(
            "decl-ui@official",
            "official",
            decl_dir,
            &["nibi.ui.view"],
            None,
        );
        let legacy_record = make_record(
            "legacy-js@local",
            "local",
            legacy_dir,
            &[],
            Some("index.js"),
        );

        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            &[decl_record, legacy_record],
            RuntimeHandlers::default(),
            RuntimeOptions {
                node_binary: Some(PathBuf::from("/nonexistent/node")),
                force_permission_model: None,
            },
        );
        let decl_status = host.status_for("decl-ui@official").expect("decl status");
        assert_eq!(decl_status.state, "active");
        assert_eq!(host.process_count(), 0);
        assert_eq!(host.surfaces().len(), 1);
        assert_eq!(host.surfaces()[0].id, "panel");

        let legacy_status = host.status_for("legacy-js@local").expect("legacy status");
        assert_eq!(legacy_status.state, "unsupported");
        let detail = legacy_status.detail.as_deref().unwrap_or_default();
        assert!(detail.contains("legacy_js_runtime_unavailable"), "{detail}");
        assert!(!detail.contains("rust-fallback"), "{detail}");

        host.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn runtime_host_runs_native_binary_and_mcp_stdio_directly_via_rust_host_without_node() {
        let dir = temp_dir("rust-native-and-mcp");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        let native_dir = plugin_root.join("native-demo");
        let mcp_dir = plugin_root.join("mcp-demo");
        fs::create_dir_all(&native_dir).expect("native dir");
        fs::create_dir_all(&mcp_dir).expect("mcp dir");
        fs::create_dir_all(&workspace).expect("ws dir");

        write_executable_script(
            &native_dir.join("bin/native.sh"),
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"activate"'*)
      printf '{"type":"log","level":"info","message":"backend=%s"}\n' "$NIBI_PLUGIN_HOST_BACKEND"
      printf '{"type":"activated"}\n'
      ;;
    *'"type":"shutdown"'*)
      exit 0
      ;;
  esac
done
"#,
        );
        fs::write(
            native_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "native-demo",
                "nativeBinary": "bin/native.sh",
                "runtimeEntry": "legacy.js"
            }))
            .expect("native json"),
        )
        .expect("write native manifest");

        write_executable_script(
            &mcp_dir.join("bin/mcp.sh"),
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{},"serverInfo":{"name":"fake-mcp","version":"1.0.0"}}}\n'
      ;;
    *'"method":"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"ok":true,"echo":"rust-mcp"}}\n'
      ;;
    *'"method":"notifications/cancelled"'*)
      exit 0
      ;;
  esac
done
"#,
        );
        fs::write(
            mcp_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "mcp-demo",
                "mcpServers": {
                    "srv": { "command": "bin/mcp.sh", "args": [] }
                }
            }))
            .expect("mcp json"),
        )
        .expect("write mcp manifest");

        let native_record = make_record(
            "native-demo@official",
            "official",
            native_dir,
            &["nibi.settings.own"],
            Some("legacy.js"),
        );
        let mcp_record = make_record("mcp-demo@official", "official", mcp_dir, &[], None);

        // Force an unavailable node binary to prove NativeBinary and McpStdio run strictly via RustPluginHost.
        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            &[native_record, mcp_record],
            RuntimeHandlers::default(),
            RuntimeOptions {
                node_binary: Some(PathBuf::from("/nonexistent/node")),
                force_permission_model: None,
            },
        );
        assert_eq!(
            host.status_for("native-demo@official")
                .expect("native status")
                .state,
            "active",
            "{:?}",
            host.statuses()
        );
        assert_eq!(
            host.status_for("mcp-demo@official")
                .expect("mcp status")
                .state,
            "active",
            "{:?}",
            host.statuses()
        );
        assert_eq!(host.process_count(), 2);
        assert!(
            host.logs()
                .iter()
                .any(|entry| entry.message.contains("backend=rust")),
            "expected backend=rust log, got {:?}",
            host.logs()
        );

        let result = host
            .call_mcp_tool(
                "mcp-demo@official",
                "ping",
                json!({}),
                Duration::from_secs(3),
            )
            .expect("mcp tool call");
        assert_eq!(result["echo"], json!("rust-mcp"));

        host.shutdown();
        assert_eq!(host.process_count(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn runtime_host_blocks_symlink_manifest_oversized_manifest_and_tampered_declarative_plugin() {
        let dir = temp_dir("rust-security-blocks");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        let symlink_dir = plugin_root.join("symlink-plugin");
        let large_dir = plugin_root.join("large-plugin");
        let tampered_dir = plugin_root.join("tampered-plugin");
        let revoked_dir = plugin_root.join("revoked-plugin");
        fs::create_dir_all(symlink_dir.join(".nibi-plugin")).expect("sym dir");
        fs::create_dir_all(&large_dir).expect("large dir");
        fs::create_dir_all(&tampered_dir).expect("tampered dir");
        fs::create_dir_all(&revoked_dir).expect("revoked dir");
        fs::create_dir_all(&workspace).expect("ws dir");

        let external = dir.join("outside.json");
        let decl_manifest = serde_json::to_vec(&json!({
            "name": "surface",
            "extensions": {
                "com.nibistudio.nibi": {
                    "ui": {
                        "surfaces": [{
                            "id": "evil",
                            "title": "Evil",
                            "server": "ui-server",
                            "resourceUri": "ui://evil/index.html",
                            "availability": "session"
                        }]
                    }
                }
            }
        }))
        .expect("decl manifest");
        fs::write(&external, &decl_manifest).expect("outside manifest");
        std::os::unix::fs::symlink(&external, symlink_dir.join(".nibi-plugin/plugin.json"))
            .expect("symlink manifest");

        fs::write(
            large_dir.join("plugin.json"),
            vec![b' '; (MAX_MANIFEST_BYTES as usize) + 16],
        )
        .expect("oversized manifest");
        fs::write(tampered_dir.join("plugin.json"), &decl_manifest).expect("tampered manifest");
        fs::write(revoked_dir.join("plugin.json"), &decl_manifest).expect("revoked manifest");

        let mut tampered_record = make_record(
            "tampered@official",
            "official",
            tampered_dir,
            &["nibi.ui.view"],
            None,
        );
        tampered_record.package_hash = Some(
            "sha256:0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
        );

        let mut revoked_record = make_record(
            "revoked@official",
            "official",
            revoked_dir,
            &["nibi.ui.view"],
            None,
        );
        revoked_record.revoked_action = Some("block".to_owned());
        revoked_record.revoked_reason = Some("compromised".to_owned());

        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            &[
                make_record("symlink@official", "official", symlink_dir, &[], None),
                make_record("large@official", "official", large_dir, &[], None),
                tampered_record,
                revoked_record,
            ],
            RuntimeHandlers::default(),
            RuntimeOptions {
                node_binary: Some(PathBuf::from("/nonexistent/node")),
                force_permission_model: None,
            },
        );
        assert_eq!(host.active_count(), 0);
        assert!(host.surfaces().is_empty());

        let sym_status = host.status_for("symlink@official").expect("sym status");
        assert_eq!(sym_status.state, "blocked");
        assert!(
            sym_status
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("manifest_symlink_denied"))
        );

        let large_status = host.status_for("large@official").expect("large status");
        assert_eq!(large_status.state, "blocked");
        assert!(
            large_status
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("manifest_too_large"))
        );

        let tampered_status = host.status_for("tampered@official").expect("tampered");
        assert_eq!(tampered_status.state, "blocked");
        assert!(
            tampered_status
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("package_hash_mismatch"))
        );

        let revoked_status = host.status_for("revoked@official").expect("revoked");
        assert_eq!(revoked_status.state, "blocked");
        assert!(
            revoked_status
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("plugin_revoked"))
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn runtime_host_prefers_rust_host_even_when_node_is_configured() {
        let dir = temp_dir("rust-preferred-over-node");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        let native_dir = plugin_root.join("native-pref");
        fs::create_dir_all(&native_dir).expect("native dir");
        fs::create_dir_all(&workspace).expect("ws dir");

        write_executable_script(
            &native_dir.join("bin/native.sh"),
            r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"activate"'*)
      printf '{"type":"log","level":"info","message":"backend=%s"}\n' "$NIBI_PLUGIN_HOST_BACKEND"
      printf '{"type":"activated"}\n'
      ;;
    *'"type":"shutdown"'*)
      exit 0
      ;;
  esac
done
"#,
        );
        fs::write(
            native_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "native-pref",
                "nativeBinary": "bin/native.sh",
                "runtimeEntry": "index.js"
            }))
            .expect("json"),
        )
        .expect("write manifest");

        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            &[make_record(
                "native-pref@official",
                "official",
                native_dir,
                &[],
                Some("index.js"),
            )],
            RuntimeHandlers::default(),
            RuntimeOptions {
                node_binary: Some(PathBuf::from("node")),
                force_permission_model: None,
            },
        );
        assert_eq!(
            host.status_for("native-pref@official")
                .expect("status")
                .state,
            "active"
        );
        assert!(
            host.logs()
                .iter()
                .any(|entry| entry.message.contains("backend=rust"))
        );
        assert_eq!(
            host.children
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            0
        );
        host.shutdown();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn runtime_host_default_zero_node_marks_legacy_js_unsupported_without_spawning_node() {
        assert!(resolve_legacy_node_binary(&RuntimeOptions::default(), false).is_none());
        assert_eq!(
            resolve_legacy_node_binary(
                &RuntimeOptions {
                    node_binary: Some(PathBuf::from("/explicit/node")),
                    force_permission_model: None,
                },
                false,
            ),
            Some(PathBuf::from("/explicit/node"))
        );
        assert!(resolve_legacy_node_binary(&RuntimeOptions::default(), true).is_some());

        // When NIBI_PLUGIN_LEGACY_NODE_HOST is not explicitly set, default RuntimeOptions
        // must never auto-probe or spawn `node` on PATH for legacy JS plugins.
        if env::var("NIBI_PLUGIN_LEGACY_NODE_HOST").as_deref() == Ok("1") {
            return;
        }
        let dir = temp_dir("zero-node-default-legacy");
        let plugin_root = dir.join("plugins");
        let workspace = dir.join("ws");
        let legacy_dir = plugin_root.join("legacy-default");
        fs::create_dir_all(&legacy_dir).expect("legacy dir");
        fs::create_dir_all(&workspace).expect("ws dir");
        fs::write(legacy_dir.join("index.js"), "export function activate() {}")
            .expect("write legacy js");
        fs::write(
            legacy_dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "name": "legacy-default",
                "js_runtime": true,
                "runtimeEntry": "index.js"
            }))
            .expect("legacy json"),
        )
        .expect("write legacy manifest");

        let record = make_record(
            "legacy-default@local",
            "local",
            legacy_dir,
            &[],
            Some("index.js"),
        );
        let host = PluginRuntimeHost::start(
            &plugin_root,
            &workspace,
            &[record],
            RuntimeHandlers::default(),
            RuntimeOptions::default(),
        );
        let status = host
            .status_for("legacy-default@local")
            .expect("legacy status");
        assert_eq!(status.state, "unsupported");
        assert_eq!(host.process_count(), 0);
        assert_eq!(host.active_count(), 0);
        host.shutdown();
        let _ = fs::remove_dir_all(dir);
    }
}
