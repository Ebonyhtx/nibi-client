//! 原生壳扩展管理存储（W2-03）：插件、市场、MCP、Skills、Commands、Subagents、Hooks、
//! Memory、Output Styles 与用户级 AGENTS.md。
//!
//! 事实源仍是现有磁盘契约：`<storage_root>/cli/config.json`、工作区 `.nibi/config.json`、
//! `plugins/` 下的 `installed_plugins.json` / `known_marketplaces.json` / marketplace 快照 /
//! 同意与审计文件、以及用户级 `.nibi` / `.claude` / `.agents` 目录。所有 JSON 写入走
//! 同目录临时文件原子替换并保留未知字段；配置损坏时拒绝覆盖并返回错误。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::paths::ShellPaths;
use crate::resources::PluginCatalogEntry;

pub const OFFICIAL_MARKETPLACE: &str = "nibi-official";
/// 默认官方远程插件目录为空（内置能力离线可用；用户可按需添加自定义 HTTPS/GitHub/本地插件源）。
pub const DEFAULT_PLUGIN_CATALOG_URL: Option<&str> = None;
const MAX_REMOTE_MARKETPLACE_BYTES: usize = 4 * 1024 * 1024;
const REMOTE_MARKETPLACE_TIMEOUT_SECS: u64 = 15;
pub const DEFAULT_OFFICIAL_PLUGIN_IDS: &[&str] = &[
    "browser-use@nibi-official",
    "design@nibi-official",
    "documents@nibi-official",
    "pdf@nibi-official",
    "presentations@nibi-official",
    "spreadsheets@nibi-official",
    "node-repl-host@nibi-official",
    "skill-creator@nibi-official",
    "plugin-creator@nibi-official",
    "nibi-guide@nibi-official",
    "visualize@nibi-official",
];
pub const HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
];
const KNOWN_PERMISSIONS: &[&str] = &[
    "filesystem.read",
    "filesystem.write",
    "network",
    "process",
    "code",
    "full-access",
];
pub(crate) const PLUGIN_MANIFEST_PATHS: &[&str] = &[
    "plugin.json",
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".zcode-plugin/plugin.json",
];
const OUTPUT_STYLE_BUILTINS: &[(&str, &str, &str)] = &[
    (
        "default",
        "Default",
        "Completes coding tasks efficiently and provides concise responses",
    ),
    (
        "explanatory",
        "Explanatory",
        "Explains implementation choices and codebase patterns",
    ),
    (
        "learning",
        "Learning",
        "Pauses and asks you to write small pieces of code for hands-on practice",
    ),
];
const PERSONALIZATION_MAX_BYTES: usize = 100 * 1024;
const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;
const SKILL_FILE_NAME: &str = "SKILL.md";

const PLUGIN_AUDIT_TYPES: &[&str] = &[
    "capability_denied",
    "capability_invoked",
    "consent_granted",
    "consent_revoked",
    "consent_required",
    "grants_updated",
    "grants_revoked",
    "plugin_installed",
    "plugin_uninstalled",
    "plugin_enabled",
    "plugin_disabled",
    "plugin_updated",
    "plugin_restored",
    "plugin_revoked",
    "plugin_revocation_warning",
    "marketplace_added",
    "marketplace_removed",
    "marketplace_refreshed",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionScope {
    User,
    Workspace,
}

impl ExtensionScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "用户",
            Self::Workspace => "工作区",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::User => Self::Workspace,
            Self::Workspace => Self::User,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionKind {
    Plugin,
    Mcp,
    Skill,
    Command,
    Subagent,
    Hook,
    Memory,
    OutputStyle,
}

impl ExtensionKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Plugin => "插件",
            Self::Mcp => "MCP",
            Self::Skill => "技能",
            Self::Command => "命令",
            Self::Subagent => "子代理",
            Self::Hook => "钩子",
            Self::Memory => "记忆",
            Self::OutputStyle => "输出样式",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionPaths {
    home: PathBuf,
    storage_root: PathBuf,
    cli_root: PathBuf,
    plugin_root: PathBuf,
    workspace: PathBuf,
    credentials_file: Option<PathBuf>,
}

impl ExtensionPaths {
    pub fn resolve(workspace: &Path) -> Option<Self> {
        let shell = ShellPaths::resolve()?;
        let credentials_file = shell.credentials_file();
        let mut paths = Self::from_roots(shell.home(), shell.storage_root(), workspace);
        paths.credentials_file = Some(credentials_file);
        Some(paths)
    }

    pub fn from_roots(home: &Path, storage_root: &Path, workspace: &Path) -> Self {
        let cli_root = if storage_root.file_name().is_some_and(|name| name == "cli") {
            storage_root.to_path_buf()
        } else {
            storage_root.join("cli")
        };
        let plugin_root = cli_root.join("plugins");
        Self {
            home: home.to_path_buf(),
            storage_root: storage_root.to_path_buf(),
            cli_root,
            plugin_root,
            workspace: workspace.to_path_buf(),
            credentials_file: None,
        }
    }

    /// 测试/嵌入方指定 v2 `credentials.json` 位置（付费插件门禁事实来源）。
    pub fn with_credentials_file(mut self, path: PathBuf) -> Self {
        self.credentials_file = Some(path);
        self
    }

    pub fn credentials_file(&self) -> Option<&Path> {
        self.credentials_file.as_deref()
    }

    pub fn trust_store_path(&self) -> PathBuf {
        crate::mcp_trust::trust_store_path(&self.storage_root)
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn storage_root(&self) -> &Path {
        &self.storage_root
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn user_config_path(&self) -> PathBuf {
        self.cli_root.join("config.json")
    }

    pub fn workspace_config_path(&self) -> PathBuf {
        self.workspace.join(".nibi").join("config.json")
    }

    pub fn plugin_root(&self) -> &Path {
        &self.plugin_root
    }

    fn config_path(&self, scope: ExtensionScope) -> PathBuf {
        match scope {
            ExtensionScope::User => self.user_config_path(),
            ExtensionScope::Workspace => self.workspace_config_path(),
        }
    }

    pub(crate) fn user_skills_roots(&self) -> Vec<PathBuf> {
        vec![
            self.home.join(".nibi").join("skills"),
            self.home.join(".agents").join("skills"),
        ]
    }

    pub(crate) fn workspace_skills_roots(&self) -> Vec<PathBuf> {
        vec![
            self.workspace.join(".nibi").join("skills"),
            self.workspace.join(".agents").join("skills"),
        ]
    }

    pub(crate) fn user_commands_roots(&self) -> Vec<PathBuf> {
        vec![
            self.home.join(".nibi").join("commands"),
            self.home.join(".agents").join("commands"),
        ]
    }

    pub(crate) fn workspace_commands_roots(&self) -> Vec<PathBuf> {
        vec![
            self.workspace.join(".nibi").join("commands"),
            self.workspace.join(".agents").join("commands"),
        ]
    }

    pub(crate) fn user_agents_root(&self) -> PathBuf {
        self.storage_root.join("agents")
    }

    pub(crate) fn workspace_agents_root(&self) -> PathBuf {
        self.workspace.join(".nibi").join("agents")
    }

    pub(crate) fn agents_state_path(&self) -> PathBuf {
        self.storage_root.join("v2").join("agents-state.json")
    }

    pub(crate) fn user_output_styles_dir(&self) -> PathBuf {
        self.home.join(".claude").join("output-styles")
    }

    fn user_claude_settings_path(&self) -> PathBuf {
        self.home.join(".claude").join("settings.json")
    }

    pub(crate) fn user_memory_path(&self) -> PathBuf {
        self.home.join(".claude").join("memory").join("MEMORY.md")
    }

    pub(crate) fn project_memories_root(&self) -> PathBuf {
        self.cli_root.join("memories").join("projects")
    }

    pub(crate) fn personalization_path(&self) -> PathBuf {
        self.home.join(".nibi").join("AGENTS.md")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRecord {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub marketplace: String,
    pub category: String,
    pub source: String,
    pub trust: String,
    pub enabled: bool,
    pub installed: bool,
    pub builtin: bool,
    pub suppressed: bool,
    pub restorable: bool,
    pub conflicting: bool,
    pub root_path: Option<PathBuf>,
    pub permissions: Vec<String>,
    pub capabilities: Vec<String>,
    pub consent_granted: bool,
    pub sensitive_capabilities: Vec<String>,
    pub capability_consent_granted: bool,
    pub package_hash: Option<String>,
    pub paid: bool,
    pub revoked_action: Option<String>,
    pub revoked_reason: Option<String>,
    pub runtime_entry: Option<String>,
    pub skills: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub subagents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source_label: String,
    pub plugin_count: usize,
    pub is_builtin: bool,
    pub refreshable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplacePluginRecord {
    pub marketplace: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub paid: bool,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub installable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTrustState {
    pub declaration_digest: String,
    pub trusted: bool,
    pub declaration_changed: bool,
    pub reviewable: bool,
    pub store_corrupt: bool,
    pub transport: String,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpRecord {
    pub name: String,
    pub scope: ExtensionScope,
    pub config: Value,
    pub enabled: bool,
    pub source: String,
    pub path: PathBuf,
    pub trust: Option<McpTrustState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub content: String,
    pub path: PathBuf,
    pub scope: ExtensionScope,
    pub source: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub description: String,
    pub argument_hint: String,
    pub content: String,
    pub path: PathBuf,
    pub scope: ExtensionScope,
    pub source: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    pub path: PathBuf,
    pub scope: ExtensionScope,
    pub source: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookRecord {
    pub id: String,
    pub event: String,
    pub matcher: String,
    pub hook_type: String,
    pub command: String,
    pub enabled: bool,
    pub scope: ExtensionScope,
    pub indices: (usize, usize, usize),
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFileRecord {
    pub id: String,
    pub label: String,
    pub workspace_id: Option<String>,
    pub file_name: String,
    pub path: PathBuf,
    pub content: String,
    pub is_user_memory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputStyleRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub content: String,
    pub is_builtin: bool,
    pub active: bool,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginAuditRecord {
    pub at: String,
    pub event_type: String,
    pub plugin_id: String,
    pub permissions: Vec<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtensionSnapshot {
    pub plugins: Vec<PluginRecord>,
    pub marketplaces: Vec<MarketplaceRecord>,
    pub marketplace_plugins: Vec<MarketplacePluginRecord>,
    pub mcp_servers: Vec<McpRecord>,
    pub skills: Vec<SkillRecord>,
    pub commands: Vec<CommandRecord>,
    pub subagents: Vec<SubagentRecord>,
    pub hooks: Vec<HookRecord>,
    pub memory: Vec<MemoryFileRecord>,
    pub output_styles: Vec<OutputStyleRecord>,
    pub personalization: String,
    pub personalization_exists: bool,
    pub audit: Vec<PluginAuditRecord>,
    pub ui_surfaces: Vec<crate::plugin_ui_bridge::PluginUiSurface>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginMutation {
    Applied,
    ConsentRequired {
        permissions: Vec<String>,
        capabilities: Vec<String>,
    },
}

// ── 基础 IO / JSON / 时间 ─────────────────────────────────────────────────

pub(crate) fn unique_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

pub fn now_iso() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    iso_from_unix(seconds)
}

fn iso_from_unix(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = time / 3600;
    let minute = (time % 3600) / 60;
    let second = time % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

fn read_text_if_exists(path: &Path) -> Result<Option<String>, String> {
    match fs::metadata(path) {
        Ok(metadata) => {
            if metadata.len() > MAX_READ_BYTES {
                return Err(format!("文件过大，拒绝读取：{}", path.display()));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取 {} 失败：{error}", path.display())),
    }
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("读取 {} 失败：{error}", path.display())),
    }
}

fn write_text_atomic(path: &Path, content: &str) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("目标文件缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    let temp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config".to_owned()),
        unique_stamp()
    ));
    if let Err(error) = fs::write(&temp, content) {
        let _ = fs::remove_file(&temp);
        return Err(format!("写入 {} 失败：{error}", path.display()));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("替换 {} 失败：{error}", path.display()));
    }
    Ok(())
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    let mut serialized =
        serde_json::to_string_pretty(value).map_err(|error| format!("序列化配置失败：{error}"))?;
    serialized.push('\n');
    write_text_atomic(path, &serialized)
}

fn read_json_object_strict(path: &Path) -> Result<Map<String, Value>, String> {
    let Some(text) = read_text_if_exists(path)? else {
        return Ok(Map::new());
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("配置不是合法 JSON（{}）：{error}", path.display()))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| format!("配置根节点必须是 JSON 对象：{}", path.display()))
}

fn read_json_value_tolerant(path: &Path) -> Option<Value> {
    let text = read_text_if_exists(path).ok()??;
    serde_json::from_str(&text).ok()
}

fn update_json_object(
    path: &Path,
    update: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let mut current = read_json_object_strict(path)?;
    update(&mut current)?;
    write_json_atomic(path, &Value::Object(current))
}

fn object_or_insert<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !map.get(key).is_some_and(Value::is_object) {
        map.insert(key.to_owned(), Value::Object(Map::new()));
    }
    map.get_mut(key)
        .and_then(Value::as_object_mut)
        .expect("刚插入的对象")
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(text)) if !text.trim().is_empty() => vec![text.trim().to_owned()],
        _ => Vec::new(),
    }
}

fn bool_record(value: Option<&Value>) -> BTreeMap<String, bool> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| value.as_bool().map(|flag| (key.clone(), flag)))
                .collect()
        })
        .unwrap_or_default()
}

fn path_is_inside(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    relative.components().all(|component| {
        !matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    })
}

fn canonical_parent_inside(root: &Path, path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(root_canonical) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(parent_canonical) = fs::canonicalize(parent) else {
        return false;
    };
    parent_canonical.starts_with(&root_canonical)
}

fn is_valid_path_segment(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return false;
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return false;
    }
    Path::new(trimmed)
        .file_name()
        .is_some_and(|name| name == trimmed)
}

fn is_valid_identifier(value: &str) -> bool {
    let trimmed = value.trim();
    let mut chars = trimmed.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        && trimmed.len() <= 128
}

fn sanitize_segment(value: &str) -> String {
    let cleaned = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>();
    if cleaned.is_empty() {
        "plugin".to_owned()
    } else {
        cleaned
    }
}

fn normalized_path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn resolve_config_relative(raw: &str, home: &Path, base: &Path) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home.join(rest.trim_start_matches(['/', '\\']));
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

// ── 插件与市场 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct ManifestInfo {
    name: String,
    version: String,
    description: String,
    permissions: Vec<String>,
    capabilities: Vec<String>,
    has_code: bool,
    runtime_entry: Option<String>,
    paid: bool,
    has_hooks: bool,
    has_mcp: bool,
    skills: Vec<String>,
    mcp_servers: Vec<String>,
    subagents: Vec<String>,
}

fn flatten_manifest(raw: &Value) -> Option<&Map<String, Value>> {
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
        // 扩展字段优先；调用方继续读取顶层身份字段，见 read_manifest_in_root。
        return Some(extension);
    }
    Some(object)
}

fn safe_runtime_entry(root: &Path, entry: Option<&str>) -> Option<String> {
    let entry = entry?.trim();
    if entry.is_empty() {
        return None;
    }
    let normalized = entry.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let relative = parts.join("/");
    let path = root.join(&relative);
    if !path.is_file() || !canonical_parent_inside(root, &path) {
        return None;
    }
    Some(relative)
}

fn read_manifest_in_root(root: &Path) -> Option<ManifestInfo> {
    let manifest_path = PLUGIN_MANIFEST_PATHS
        .iter()
        .map(|relative| root.join(relative))
        .find(|path| path.is_file())?;
    let text = fs::read_to_string(&manifest_path).ok()?;
    let raw: Value = serde_json::from_str(&text).ok()?;
    let top = raw.as_object()?;
    let extension = flatten_manifest(&raw);
    let ext = extension?;
    let pick = |key: &str| -> Value {
        ext.get(key)
            .or_else(|| top.get(key))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let name = pick("name").as_str().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let version = pick("version")
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("0.0.0")
        .to_owned();
    let description = pick("description")
        .as_str()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let permissions = match pick("permissions") {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(name) => Some(name.clone()),
                Value::Object(object) => object
                    .get("name")
                    .or_else(|| object.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                _ => None,
            })
            .filter(|permission| KNOWN_PERMISSIONS.contains(&permission.as_str()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        _ => Vec::new(),
    };
    let capabilities = match pick("capabilities") {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .or_else(|| item.get("id").and_then(Value::as_str).map(str::to_owned))
            })
            .collect(),
        _ => Vec::new(),
    };
    let has_mcp = pick("mcpServers")
        .as_object()
        .is_some_and(|map| !map.is_empty())
        || root.join("mcp.json").is_file()
        || root.join(".mcp.json").is_file();
    let has_hooks = pick("hooks").is_object() || pick("hooks").is_array();
    let runtime = pick("runtime");
    let has_code = runtime.is_object();
    let runtime_entry = safe_runtime_entry(root, runtime.get("entry").and_then(Value::as_str));
    let paid = pick("paid").as_bool().unwrap_or(false);
    let skills = collect_skill_names(root);
    let mcp_servers = pick("mcpServers")
        .as_object()
        .map(|map| map.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    let subagents = collect_markdown_names(&root.join("agents"));
    Some(ManifestInfo {
        name,
        version,
        description,
        permissions,
        capabilities,
        has_code,
        runtime_entry,
        paid,
        has_hooks,
        has_mcp,
        skills,
        mcp_servers,
        subagents,
    })
}

fn collect_skill_names(root: &Path) -> Vec<String> {
    let mut skills_root = root.join("skills");
    if root.join(SKILL_FILE_NAME).is_file() {
        skills_root = root.to_path_buf();
    }
    let mut names = Vec::new();
    collect_skill_names_recursive(&skills_root, 0, &mut names);
    names.sort();
    names.dedup();
    names
}

fn collect_skill_names_recursive(dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == SKILL_FILE_NAME) && path.is_file() {
            if let Some(info) = parse_skill_file(&path) {
                out.push(info.name);
            }
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect_skill_names_recursive(&path, depth + 1, out);
        }
    }
}

fn collect_markdown_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            if let Ok(text) = fs::read_to_string(&path) {
                let parsed = parse_markdown_document(&text);
                let fallback = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = parsed.field("name").unwrap_or(fallback);
                if !name.trim().is_empty() {
                    names.push(name.trim().to_owned());
                }
            }
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            names.extend(collect_markdown_names(&path));
        }
    }
    names.sort();
    names.dedup();
    names
}

fn required_permissions(manifest: &ManifestInfo, trust: &str) -> Vec<String> {
    let mut required: BTreeSet<String> = manifest.permissions.iter().cloned().collect();
    if manifest.has_hooks || manifest.has_mcp {
        required.insert("process".to_owned());
    }
    if manifest.has_mcp {
        required.insert("network".to_owned());
    }
    if manifest.has_code {
        required.insert("code".to_owned());
    }
    if trust == "community" || trust == "local" {
        required.remove("full-access");
    }
    required.into_iter().collect()
}

fn consent_covers(
    consent: Option<&Value>,
    version: &str,
    required: &[String],
    package_hash: Option<&str>,
) -> bool {
    let Some(record) = consent.and_then(Value::as_object) else {
        return false;
    };
    if record.get("version").and_then(Value::as_str) != Some(version) {
        return false;
    }
    let granted = record
        .get("permissions")
        .map(|value| {
            string_array(Some(value))
                .into_iter()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    if !required
        .iter()
        .all(|permission| granted.contains(permission))
    {
        return false;
    }
    // 同意绑定包内容 hash：记录里有旧 hash 且与当前内容不同 → 同版本换了内容也必须重新确认。
    if let Some(package_hash) = package_hash
        && let Some(record_hash) = record.get("packageHash").and_then(Value::as_str)
        && record_hash != package_hash
    {
        return false;
    }
    true
}

pub(crate) fn read_plugin_consents(plugin_root: &Path) -> Map<String, Value> {
    read_json_value_tolerant(&plugin_root.join("plugin-consents.json"))
        .and_then(|value| value.get("plugins").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

pub(crate) fn write_plugin_consents(
    plugin_root: &Path,
    plugins: &Map<String, Value>,
) -> Result<(), String> {
    write_json_atomic(
        &plugin_root.join("plugin-consents.json"),
        &json!({"version": 1, "plugins": Value::Object(plugins.clone())}),
    )
}

pub fn read_plugin_audit(plugin_root: &Path, limit: usize) -> Vec<PluginAuditRecord> {
    let Ok(Some(text)) = read_text_if_exists(&plugin_root.join("plugin-audit.ndjson")) else {
        return Vec::new();
    };
    let mut events = text
        .lines()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            let at = value.get("at")?.as_str()?.trim().to_owned();
            let event_type = value.get("type")?.as_str()?.trim().to_owned();
            let plugin_id = value.get("pluginId")?.as_str()?.trim().to_owned();
            if at.is_empty()
                || plugin_id.is_empty()
                || !PLUGIN_AUDIT_TYPES.contains(&event_type.as_str())
            {
                return None;
            }
            Some(PluginAuditRecord {
                at,
                event_type,
                plugin_id,
                permissions: value
                    .get("permissions")
                    .map(|permissions| string_array(Some(permissions)))
                    .unwrap_or_default(),
                version: value
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect::<Vec<_>>();
    events.reverse();
    events.truncate(limit);
    events
}

pub(crate) fn append_plugin_audit(plugin_root: &Path, event: Value) {
    if fs::create_dir_all(plugin_root).is_err() {
        return;
    }
    let path = plugin_root.join("plugin-audit.ndjson");
    let line = format!("{event}\n");
    let mut existing = fs::read_to_string(&path).unwrap_or_default();
    existing.push_str(&line);
    let _ = write_text_atomic(&path, &existing);
}

#[derive(Debug, Clone)]
struct InstalledRecord {
    name: String,
    marketplace: String,
    version: String,
    install_path: String,
    package_hash: Option<String>,
    paid: bool,
}

fn valid_package_hash(value: &str) -> bool {
    let Some(hex) = value.strip_prefix(crate::plugin_security::PLUGIN_PACKAGE_HASH_PREFIX) else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn installed_plugins_state_path(paths: &ExtensionPaths) -> PathBuf {
    paths.plugin_root().join("installed_plugins.json")
}

fn read_installed_records(paths: &ExtensionPaths) -> Vec<InstalledRecord> {
    let Some(value) = read_json_value_tolerant(&installed_plugins_state_path(paths)) else {
        return Vec::new();
    };
    let Some(plugins) = value.get("plugins") else {
        return Vec::new();
    };
    match plugins {
        Value::Array(items) => items
            .iter()
            .filter(|item| item.get("state").and_then(Value::as_str) != Some("removed"))
            .filter_map(|item| {
                let object = item.as_object()?;
                let id = object.get("id")?.as_str()?.trim();
                let name = object.get("name")?.as_str()?.trim();
                let marketplace = object.get("marketplace")?.as_str()?.trim();
                if id.is_empty() || name.is_empty() || marketplace.is_empty() {
                    return None;
                }
                Some(InstalledRecord {
                    name: name.to_owned(),
                    marketplace: marketplace.to_owned(),
                    version: object
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("0.0.0")
                        .to_owned(),
                    install_path: object
                        .get("installPath")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    package_hash: object
                        .get("packageHash")
                        .and_then(Value::as_str)
                        .filter(|hash| valid_package_hash(hash))
                        .map(str::to_owned),
                    paid: object.get("paid").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect(),
        Value::Object(map) => map
            .iter()
            .filter_map(|(id, entry)| {
                if id.trim().is_empty() {
                    return None;
                }
                let (name, marketplace) = id.rsplit_once('@')?;
                let entries = match entry {
                    Value::Array(items) => items.iter().collect::<Vec<_>>(),
                    other => vec![other],
                };
                let item = entries.into_iter().find(|item| {
                    item.get("state").and_then(Value::as_str) != Some("removed")
                        && item
                            .get("installPath")
                            .and_then(Value::as_str)
                            .is_some_and(|path| !path.is_empty())
                })?;
                Some(InstalledRecord {
                    name: name.to_owned(),
                    marketplace: marketplace.to_owned(),
                    version: item
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("0.0.0")
                        .to_owned(),
                    install_path: item
                        .get("installPath")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    package_hash: item
                        .get("packageHash")
                        .and_then(Value::as_str)
                        .filter(|hash| valid_package_hash(hash))
                        .map(str::to_owned),
                    paid: item.get("paid").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn installed_root(paths: &ExtensionPaths, record: &InstalledRecord) -> PathBuf {
    if !record.install_path.is_empty() {
        return PathBuf::from(&record.install_path);
    }
    paths
        .plugin_root()
        .join("cache")
        .join(sanitize_segment(&record.marketplace))
        .join(sanitize_segment(&record.name))
        .join(sanitize_segment(&record.version))
}

fn user_plugin_config(
    config: &Map<String, Value>,
) -> (Vec<PathBuf>, BTreeMap<String, bool>, Vec<String>) {
    let plugins = config.get("plugins").and_then(Value::as_object);
    let dirs = plugins
        .and_then(|plugins| plugins.get("dirs"))
        .map(|value| string_array(Some(value)))
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let enabled = plugins
        .and_then(|plugins| plugins.get("enabledPlugins"))
        .map(|value| bool_record(Some(value)))
        .unwrap_or_default();
    let suppressed = plugins
        .and_then(|plugins| plugins.get("suppressedBuiltins"))
        .map(|value| string_array(Some(value)))
        .unwrap_or_default();
    (dirs, enabled, suppressed)
}

fn workspace_plugin_config(config: &Map<String, Value>) -> (Vec<PathBuf>, BTreeMap<String, bool>) {
    let plugins = config.get("plugins").and_then(Value::as_object);
    let dirs = plugins
        .and_then(|plugins| plugins.get("dirs"))
        .map(|value| string_array(Some(value)))
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let enabled = plugins
        .and_then(|plugins| plugins.get("enabledPlugins"))
        .map(|value| bool_record(Some(value)))
        .unwrap_or_default();
    (dirs, enabled)
}

fn scan_official_cache_roots(paths: &ExtensionPaths) -> Vec<PathBuf> {
    let cache = paths.plugin_root().join("cache").join(OFFICIAL_MARKETPLACE);
    let Ok(plugin_entries) = fs::read_dir(&cache) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for plugin_entry in plugin_entries.flatten() {
        let Ok(version_entries) = fs::read_dir(plugin_entry.path()) else {
            continue;
        };
        for version_entry in version_entries.flatten() {
            let path = version_entry.path();
            if path.is_dir() {
                roots.push(path);
            }
        }
    }
    roots.sort();
    roots
}

fn load_local_plugins(paths: &ExtensionPaths) -> Result<Vec<PluginRecord>, String> {
    let user_config = read_json_object_strict(&paths.user_config_path())?;
    let workspace_config = read_json_object_strict(&paths.workspace_config_path())?;
    let (user_dirs, user_enabled, suppressed) = user_plugin_config(&user_config);
    let (workspace_dirs, workspace_enabled) = workspace_plugin_config(&workspace_config);
    for dir in user_dirs.iter().chain(workspace_dirs.iter()) {
        // 目录只是待解析的配置值；解析失败留给 manifest 缺失处理。
        let _ = dir;
    }
    let consents = read_plugin_consents(paths.plugin_root());
    let capability_grants = crate::plugin_runtime::read_plugin_grants(paths.plugin_root());
    let installed = read_installed_records(paths);
    let revocations = crate::plugin_security::load_signed_revocations(paths.plugin_root());
    let mut records: Vec<PluginRecord> = Vec::new();
    let mut seen_ids = BTreeSet::new();

    let mut push_root = |root: PathBuf,
                         marketplace: String,
                         source: String,
                         trust: String,
                         installed_flag: bool,
                         version_override: Option<String>,
                         package_hash: Option<String>,
                         _paid_record: bool| {
        let Some(manifest) = read_manifest_in_root(&root) else {
            return;
        };
        let id = format!("{name}@{marketplace}", name = manifest.name);
        if !seen_ids.insert(id.clone()) {
            return;
        }
        let version = version_override.unwrap_or_else(|| manifest.version.clone());
        let workspace_override = workspace_enabled.get(&id).copied();
        let configured_enabled = workspace_override
            .or_else(|| user_enabled.get(&id).copied())
            .unwrap_or_else(|| {
                source == "inline"
                    || (marketplace == OFFICIAL_MARKETPLACE
                        && DEFAULT_OFFICIAL_PLUGIN_IDS.contains(&id.as_str()))
            });
        let required = required_permissions(&manifest, &trust);
        let matched = crate::plugin_security::evaluate_revocation(
            revocations.as_ref(),
            &id,
            Some(&version),
            package_hash.as_deref(),
        );
        let revoked_action = matched.as_ref().map(|entry| match entry.action {
            crate::plugin_security::RevocationAction::Block => "block".to_owned(),
            crate::plugin_security::RevocationAction::Warn => "warn".to_owned(),
        });
        let revoked_reason = matched.and_then(|entry| entry.reason);
        let revoked_block = revoked_action.as_deref() == Some("block");
        let _ = manifest.paid;
        let consent_granted = consent_covers(
            consents.get(&id),
            &version,
            &required,
            package_hash.as_deref(),
        );
        let sensitive_grants =
            crate::plugin_runtime::sensitive_capability_grants(&manifest.capabilities);
        let sensitive_capabilities = sensitive_grants
            .iter()
            .map(|grant| grant.id.clone())
            .collect::<Vec<_>>();
        let capability_consent_granted = matches!(trust.as_str(), "builtin" | "official")
            || crate::plugin_runtime::plugin_grants_cover(
                capability_grants.plugins.get(&id),
                &version,
                &sensitive_grants,
            );
        let is_builtin = source == "official" || source == "builtin";
        let suppressed_flag = suppressed.contains(&id);
        records.push(PluginRecord {
            id,
            title: manifest.name.clone(),
            name: manifest.name,
            description: manifest.description,
            version,
            marketplace: marketplace.clone(),
            category: if is_builtin {
                "official".to_owned()
            } else {
                "community".to_owned()
            },
            source,
            trust,
            enabled: configured_enabled
                && !suppressed_flag
                && !revoked_block
                && capability_consent_granted,
            installed: installed_flag,
            builtin: is_builtin,
            suppressed: suppressed_flag,
            restorable: is_builtin && suppressed_flag,
            conflicting: false,
            root_path: Some(root),
            permissions: required,
            capabilities: manifest.capabilities,
            consent_granted,
            sensitive_capabilities,
            capability_consent_granted,
            package_hash,
            paid: false,
            revoked_action,
            revoked_reason,
            runtime_entry: manifest.runtime_entry,
            skills: manifest.skills,
            mcp_servers: manifest.mcp_servers,
            subagents: manifest.subagents,
        });
    };

    for (dirs, is_workspace) in [(user_dirs, false), (workspace_dirs, true)] {
        for raw in dirs {
            let resolved = if raw.is_absolute() {
                raw
            } else {
                resolve_config_relative(
                    &raw.to_string_lossy(),
                    paths.home(),
                    if is_workspace {
                        &paths.workspace
                    } else {
                        &paths.cli_root
                    },
                )
            };
            push_root(
                resolved,
                "inline".to_owned(),
                "inline".to_owned(),
                "local".to_owned(),
                false,
                None,
                None,
                false,
            );
        }
    }
    for root in scan_official_cache_roots(paths) {
        push_root(
            root,
            OFFICIAL_MARKETPLACE.to_owned(),
            "official".to_owned(),
            "official".to_owned(),
            false,
            None,
            None,
            false,
        );
    }
    for record in &installed {
        let trust = if record.marketplace == OFFICIAL_MARKETPLACE {
            "official"
        } else {
            "community"
        };
        let root = installed_root(paths, record);
        push_root(
            root,
            record.marketplace.clone(),
            "cache".to_owned(),
            trust.to_owned(),
            true,
            Some(record.version.clone()),
            record.package_hash.clone(),
            record.paid,
        );
    }
    records.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(records)
}

/// 仅加载插件列表（启动时拉起扩展宿主用，不扫描技能/命令/钩子等其它分区）。
pub fn load_plugin_list(
    paths: &ExtensionPaths,
    catalog_plugins: &[PluginCatalogEntry],
) -> Result<Vec<PluginRecord>, String> {
    load_plugins(paths, catalog_plugins)
}

fn load_plugins(
    paths: &ExtensionPaths,
    catalog_plugins: &[PluginCatalogEntry],
) -> Result<Vec<PluginRecord>, String> {
    let mut local = load_local_plugins(paths)?;
    let user_config = read_json_object_strict(&paths.user_config_path())?;
    let workspace_config = read_json_object_strict(&paths.workspace_config_path())?;
    let (_, user_enabled, suppressed) = user_plugin_config(&user_config);
    let (_, workspace_enabled) = workspace_plugin_config(&workspace_config);
    let consents = read_plugin_consents(paths.plugin_root());
    let mut by_id: BTreeMap<String, PluginRecord> = local
        .drain(..)
        .map(|plugin| (plugin.id.clone(), plugin))
        .collect();
    for entry in catalog_plugins {
        let existing = by_id.get_mut(&entry.plugin_id);
        if let Some(existing) = existing {
            existing.title = entry.title().to_owned();
            existing.description = entry.description.clone();
            existing.category = entry.category.clone();
            existing.conflicting = entry.conflicting;
            existing.skills = entry.skill_names.clone();
            existing.mcp_servers = entry.mcp_servers.clone();
            existing.subagents = entry.subagent_names.clone();
            existing.enabled = existing.enabled && !existing.suppressed;
            continue;
        }
        let marketplace = entry.marketplace.clone();
        let suppressed_flag = suppressed.contains(&entry.plugin_id);
        let default_enabled = marketplace == OFFICIAL_MARKETPLACE
            && DEFAULT_OFFICIAL_PLUGIN_IDS.contains(&entry.plugin_id.as_str());
        let enabled = workspace_enabled
            .get(&entry.plugin_id)
            .or_else(|| user_enabled.get(&entry.plugin_id))
            .copied()
            .unwrap_or(default_enabled);
        let is_builtin = marketplace == OFFICIAL_MARKETPLACE;
        let trust = if is_builtin { "official" } else { "community" };
        let required = Vec::new();
        let consent_granted =
            consent_covers(consents.get(&entry.plugin_id), "0.0.0", &required, None);
        by_id.insert(
            entry.plugin_id.clone(),
            PluginRecord {
                id: entry.plugin_id.clone(),
                name: entry.name.clone(),
                title: entry.title().to_owned(),
                description: entry.description.clone(),
                version: "0.0.0".to_owned(),
                marketplace,
                category: entry.category.clone(),
                source: if is_builtin {
                    "official".to_owned()
                } else {
                    "catalog".to_owned()
                },
                trust: trust.to_owned(),
                enabled: enabled && !suppressed_flag,
                installed: false,
                builtin: is_builtin,
                suppressed: suppressed_flag,
                restorable: is_builtin && suppressed_flag,
                conflicting: entry.conflicting,
                root_path: None,
                permissions: required,
                capabilities: Vec::new(),
                consent_granted,
                sensitive_capabilities: Vec::new(),
                capability_consent_granted: true,
                package_hash: None,
                paid: false,
                revoked_action: None,
                revoked_reason: None,
                runtime_entry: None,
                skills: entry.skill_names.clone(),
                mcp_servers: entry.mcp_servers.clone(),
                subagents: entry.subagent_names.clone(),
            },
        );
    }
    for id in suppressed {
        if by_id.contains_key(&id) {
            if let Some(plugin) = by_id.get_mut(&id) {
                plugin.suppressed = true;
                plugin.restorable = plugin.builtin || plugin.marketplace == OFFICIAL_MARKETPLACE;
                plugin.enabled = false;
            }
            continue;
        }
        let (name, marketplace) = id.rsplit_once('@').unwrap_or((&id, ""));
        by_id.insert(
            id.clone(),
            PluginRecord {
                id: id.clone(),
                name: name.to_owned(),
                title: name.to_owned(),
                description: "已卸载的内置插件，可恢复".to_owned(),
                version: "0.0.0".to_owned(),
                marketplace: marketplace.to_owned(),
                category: "official".to_owned(),
                source: "official".to_owned(),
                trust: "official".to_owned(),
                enabled: false,
                installed: false,
                builtin: true,
                suppressed: true,
                restorable: true,
                conflicting: false,
                root_path: None,
                permissions: Vec::new(),
                capabilities: Vec::new(),
                consent_granted: false,
                sensitive_capabilities: Vec::new(),
                capability_consent_granted: false,
                package_hash: None,
                paid: false,
                revoked_action: None,
                revoked_reason: None,
                runtime_entry: None,
                skills: Vec::new(),
                mcp_servers: Vec::new(),
                subagents: Vec::new(),
            },
        );
    }
    Ok(by_id.into_values().collect())
}

fn update_plugin_enabled_config(path: &Path, plugin_id: &str, enabled: bool) -> Result<(), String> {
    update_json_object(path, |config| {
        let plugins = object_or_insert(config, "plugins");
        let map = object_or_insert(plugins, "enabledPlugins");
        map.insert(plugin_id.to_owned(), Value::Bool(enabled));
        if enabled
            && let Some(suppressed) = plugins
                .get_mut("suppressedBuiltins")
                .and_then(Value::as_array_mut)
        {
            suppressed.retain(|item| item.as_str() != Some(plugin_id));
        }
        Ok(())
    })
}

fn remove_plugin_enabled_override(path: &Path, plugin_id: &str) -> Result<(), String> {
    update_json_object(path, |config| {
        if let Some(plugins) = config.get_mut("plugins").and_then(Value::as_object_mut)
            && let Some(map) = plugins
                .get_mut("enabledPlugins")
                .and_then(Value::as_object_mut)
        {
            map.remove(plugin_id);
        }
        Ok(())
    })
}

pub fn set_plugin_enabled(
    paths: &ExtensionPaths,
    plugin: &PluginRecord,
    enabled: bool,
    accept_permissions: bool,
) -> Result<PluginMutation, String> {
    if enabled {
        if plugin.revoked_action.as_deref() == Some("block") {
            let suffix = plugin
                .revoked_reason
                .as_deref()
                .map(|reason| format!("：{reason}"))
                .unwrap_or_default();
            return Err(format!("插件 {} 已被撤销，不能启用{suffix}", plugin.id));
        }
        let revocations = crate::plugin_security::load_signed_revocations(paths.plugin_root());
        if let Some(matched) = crate::plugin_security::evaluate_revocation(
            revocations.as_ref(),
            &plugin.id,
            Some(&plugin.version),
            plugin.package_hash.as_deref(),
        ) && matched.action == crate::plugin_security::RevocationAction::Block
        {
            let suffix = matched
                .reason
                .map(|reason| format!("：{reason}"))
                .unwrap_or_default();
            return Err(format!("插件 {} 已被撤销，不能启用{suffix}", plugin.id));
        }
        let required = plugin.permissions.clone();
        let community = matches!(plugin.trust.as_str(), "community" | "local");
        let sensitive_grants =
            crate::plugin_runtime::sensitive_capability_grants(&plugin.capabilities);
        let sensitive_ids = sensitive_grants
            .iter()
            .map(|grant| grant.id.clone())
            .collect::<Vec<_>>();
        let consents = read_plugin_consents(paths.plugin_root());
        let permission_missing = community
            && !required.is_empty()
            && !consent_covers(
                consents.get(&plugin.id),
                &plugin.version,
                &required,
                plugin.package_hash.as_deref(),
            );
        let current_grants = crate::plugin_runtime::read_plugin_grants(paths.plugin_root());
        let capability_missing = community
            && !sensitive_grants.is_empty()
            && !crate::plugin_runtime::plugin_grants_cover(
                current_grants.plugins.get(&plugin.id),
                &plugin.version,
                &sensitive_grants,
            );
        if permission_missing || capability_missing {
            if !accept_permissions {
                return Ok(PluginMutation::ConsentRequired {
                    permissions: required,
                    capabilities: sensitive_ids,
                });
            }
            if permission_missing {
                let mut consents = read_plugin_consents(paths.plugin_root());
                let mut record = json!({
                    "grantedAt": now_iso(),
                    "permissions": required,
                    "version": plugin.version,
                });
                if let Some(hash) = &plugin.package_hash {
                    record["packageHash"] = json!(hash);
                }
                consents.insert(plugin.id.clone(), record);
                write_plugin_consents(paths.plugin_root(), &consents)?;
                append_plugin_audit(
                    paths.plugin_root(),
                    json!({
                        "at": now_iso(),
                        "permissions": required,
                        "pluginId": plugin.id,
                        "type": "consent_granted",
                        "version": plugin.version,
                    }),
                );
            }
            if capability_missing {
                crate::plugin_runtime::write_plugin_grants(
                    paths.plugin_root(),
                    &plugin.id,
                    &plugin.version,
                    &sensitive_grants,
                )?;
            }
        }
        remove_plugin_enabled_override(&paths.workspace_config_path(), &plugin.id)?;
        update_plugin_enabled_config(&paths.user_config_path(), &plugin.id, true)?;
        append_plugin_audit(
            paths.plugin_root(),
            json!({
                "at": now_iso(),
                "pluginId": plugin.id,
                "type": "plugin_enabled",
                "version": plugin.version,
            }),
        );
    } else {
        update_plugin_enabled_config(&paths.user_config_path(), &plugin.id, false)?;
        append_plugin_audit(
            paths.plugin_root(),
            json!({
                "at": now_iso(),
                "pluginId": plugin.id,
                "type": "plugin_disabled",
                "version": plugin.version,
            }),
        );
    }
    Ok(PluginMutation::Applied)
}

fn remove_plugin_config_entries(path: &Path, plugin_id: &str) -> Result<(), String> {
    update_json_object(path, |config| {
        if let Some(plugins) = config.get_mut("plugins").and_then(Value::as_object_mut) {
            for key in ["enabledPlugins", "options"] {
                if let Some(map) = plugins.get_mut(key).and_then(Value::as_object_mut) {
                    map.remove(plugin_id);
                }
            }
            if let Some(suppressed) = plugins
                .get_mut("suppressedBuiltins")
                .and_then(Value::as_array_mut)
            {
                suppressed.retain(|item| item.as_str() != Some(plugin_id));
            }
        }
        Ok(())
    })
}

fn add_suppressed_builtin(path: &Path, plugin_id: &str) -> Result<(), String> {
    update_json_object(path, |config| {
        let plugins = object_or_insert(config, "plugins");
        if !plugins
            .get("suppressedBuiltins")
            .is_some_and(Value::is_array)
        {
            plugins.insert("suppressedBuiltins".to_owned(), Value::Array(Vec::new()));
        }
        let suppressed = plugins
            .get_mut("suppressedBuiltins")
            .and_then(Value::as_array_mut)
            .expect("刚补齐的数组");
        if !suppressed
            .iter()
            .any(|item| item.as_str() == Some(plugin_id))
        {
            suppressed.push(Value::String(plugin_id.to_owned()));
        }
        Ok(())
    })
}

fn mark_installed_removed(paths: &ExtensionPaths, plugin_id: &str) -> Result<bool, String> {
    let path = installed_plugins_state_path(paths);
    let Some(mut value) = read_json_value_tolerant(&path) else {
        return Ok(false);
    };
    let removed_at = now_iso();
    let mut found = false;
    if let Some(items) = value.get_mut("plugins").and_then(Value::as_array_mut) {
        for item in items.iter_mut() {
            if item.get("id").and_then(Value::as_str) == Some(plugin_id)
                && item.get("state").and_then(Value::as_str) != Some("removed")
                && let Some(object) = item.as_object_mut()
            {
                object.insert("state".to_owned(), Value::String("removed".to_owned()));
                object.insert("removedAt".to_owned(), Value::String(removed_at.clone()));
                found = true;
            }
        }
    } else if let Some(map) = value.get_mut("plugins").and_then(Value::as_object_mut)
        && let Some(entry) = map.get_mut(plugin_id)
    {
        {
            let mut mark = |item: &mut Value| {
                if item.get("state").and_then(Value::as_str) != Some("removed")
                    && let Some(object) = item.as_object_mut()
                {
                    object.insert("state".to_owned(), Value::String("removed".to_owned()));
                    object.insert("removedAt".to_owned(), Value::String(removed_at.clone()));
                    found = true;
                }
            };
            match entry {
                Value::Array(items) => {
                    for item in items {
                        mark(item);
                    }
                }
                other => mark(other),
            }
        }
    }
    if found {
        write_json_atomic(&path, &value)?;
    }
    Ok(found)
}

pub fn uninstall_plugin(
    paths: &ExtensionPaths,
    plugin: &PluginRecord,
    delete_cache: bool,
) -> Result<(), String> {
    let removed_record = mark_installed_removed(paths, &plugin.id)?;
    let user_config = paths.user_config_path();
    if plugin.builtin || plugin.source == "official" {
        // 内置插件卸载：写抑制标记，保留官方 cache 以便离线恢复。
        remove_plugin_config_entries(&user_config, &plugin.id)?;
        add_suppressed_builtin(&user_config, &plugin.id)?;
    } else {
        remove_plugin_config_entries(&user_config, &plugin.id)?;
        if !removed_record {
            remove_plugin_enabled_override(&paths.workspace_config_path(), &plugin.id)?;
        }
    }
    if delete_cache && let Some(root) = &plugin.root_path {
        let cache_root = paths.plugin_root().join("cache");
        if path_is_inside(&cache_root, root) && canonical_parent_inside(&cache_root, root) {
            let _ = fs::remove_dir_all(root);
        }
    }
    let data_dir = paths
        .plugin_root()
        .join("data")
        .join(sanitize_segment(&plugin.id));
    if delete_cache
        && data_dir.is_dir()
        && canonical_parent_inside(&paths.plugin_root().join("data"), &data_dir)
    {
        let _ = fs::remove_dir_all(&data_dir);
    }
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": plugin.id,
            "type": "plugin_uninstalled",
            "version": plugin.version,
        }),
    );
    Ok(())
}

pub fn restore_builtin_plugin(paths: &ExtensionPaths, plugin: &PluginRecord) -> Result<(), String> {
    update_json_object(&paths.user_config_path(), |config| {
        if let Some(plugins) = config.get_mut("plugins").and_then(Value::as_object_mut)
            && let Some(suppressed) = plugins
                .get_mut("suppressedBuiltins")
                .and_then(Value::as_array_mut)
        {
            suppressed.retain(|item| item.as_str() != Some(plugin.id.as_str()));
        }
        Ok(())
    })?;
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": plugin.id,
            "type": "plugin_restored",
            "version": plugin.version,
        }),
    );
    Ok(())
}

// ── 插件市场源（本地目录/文件源完整可用；网络刷新留给后续） ─────────────────

fn known_marketplaces_path(paths: &ExtensionPaths) -> PathBuf {
    paths.plugin_root().join("known_marketplaces.json")
}

fn marketplace_cache_dir(paths: &ExtensionPaths, marketplace: &str) -> PathBuf {
    paths
        .plugin_root()
        .join("marketplaces")
        .join(sanitize_segment(marketplace))
}

fn read_known_marketplace_records(paths: &ExtensionPaths) -> Vec<Value> {
    let Some(value) = read_json_value_tolerant(&known_marketplaces_path(paths)) else {
        return Vec::new();
    };
    match value.get("marketplaces") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(map)) => map.values().cloned().collect(),
        _ => Vec::new(),
    }
}

fn write_known_marketplace_records(
    paths: &ExtensionPaths,
    records: &[Value],
) -> Result<(), String> {
    update_json_object(&known_marketplaces_path(paths), |config| {
        config.insert(
            "version".to_owned(),
            config.get("version").cloned().unwrap_or(json!(1)),
        );
        config.insert("marketplaces".to_owned(), Value::Array(records.to_vec()));
        Ok(())
    })
}

fn marketplace_source_label(source: Option<&Value>) -> String {
    let Some(source) = source else {
        return "内置".to_owned();
    };
    if let Some(text) = source.as_str() {
        return text.to_owned();
    }
    let kind = source
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match kind {
        "url" => source
            .get("url")
            .and_then(Value::as_str)
            .map(|url| format!("URL · {url}"))
            .unwrap_or_else(|| "URL".to_owned()),
        "github" => source
            .get("repo")
            .and_then(Value::as_str)
            .map(|repo| format!("GitHub · {repo}"))
            .unwrap_or_else(|| "GitHub".to_owned()),
        "git" => source
            .get("url")
            .and_then(Value::as_str)
            .map(|url| format!("Git · {url}"))
            .unwrap_or_else(|| "Git".to_owned()),
        "directory" => source
            .get("path")
            .and_then(Value::as_str)
            .map(|path| format!("目录 · {path}"))
            .unwrap_or_else(|| "目录".to_owned()),
        "file" => source
            .get("path")
            .and_then(Value::as_str)
            .map(|path| format!("清单文件 · {path}"))
            .unwrap_or_else(|| "清单文件".to_owned()),
        other => other.to_owned(),
    }
}

fn marketplace_is_refreshable(_paths: &ExtensionPaths, record: &Value) -> bool {
    if record.get("id").and_then(Value::as_str) == Some(OFFICIAL_MARKETPLACE) {
        return true;
    }
    match record.get("source").and_then(Value::as_object) {
        Some(source) => matches!(
            source.get("source").and_then(Value::as_str),
            Some("directory" | "file" | "url")
        ),
        None => matches!(
            record.get("source").and_then(Value::as_str),
            Some("directory" | "file" | "url")
        ),
    }
}

fn validate_marketplace_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let parsed =
        url::Url::parse(trimmed).map_err(|error| format!("插件市场 URL 格式无效：{error}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("插件市场 URL 禁止携带凭据".to_owned());
    }
    let is_loopback_http = parsed.scheme() == "http"
        && parsed
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1");
    if parsed.scheme() != "https" && !is_loopback_http {
        return Err("远程插件市场源仅支持 https://（测试回环允许 http://127.0.0.1）".to_owned());
    }
    Ok(parsed.to_string())
}

fn parse_remote_marketplace_bytes(bytes: &[u8]) -> Result<Value, String> {
    if bytes.is_empty() {
        return Err("远程市场清单响应为空".to_owned());
    }
    if bytes.len() > MAX_REMOTE_MARKETPLACE_BYTES {
        return Err("远程市场清单超过 4 MiB 上限".to_owned());
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("远程市场清单不是合法 JSON：{error}"))?;
    let manifest = value
        .get("manifest")
        .filter(|manifest| manifest.is_object())
        .cloned()
        .unwrap_or(value);
    if manifest.get("plugins").and_then(Value::as_array).is_none() {
        return Err("远程市场清单缺少 plugins 数组".to_owned());
    }
    Ok(manifest)
}

fn fetch_remote_marketplace_manifest(
    transport: &dyn crate::http::HttpTransport,
    urls: &[String],
) -> Result<Value, String> {
    let mut last_error = "未提供可用的远程插件市场 URL".to_owned();
    for raw_url in urls {
        let url = match validate_marketplace_url(raw_url) {
            Ok(url) => url,
            Err(error) => {
                last_error = error;
                continue;
            }
        };
        let request = crate::http::HttpRequest::get(&url)
            .header("Accept", "application/json")
            .timeout(REMOTE_MARKETPLACE_TIMEOUT_SECS);
        match transport.execute(&request) {
            Ok(response) if (200..300).contains(&response.status) => {
                match parse_remote_marketplace_bytes(&response.body) {
                    Ok(manifest) => return Ok(manifest),
                    Err(error) => last_error = error,
                }
            }
            Ok(response) => {
                last_error = format!("HTTP {} ({url})", response.status);
            }
            Err(error) => {
                last_error = format!("{error} ({url})");
            }
        }
    }
    Err(last_error)
}

fn default_official_marketplace_record() -> Value {
    json!({
        "id": OFFICIAL_MARKETPLACE,
        "name": OFFICIAL_MARKETPLACE,
        "description": "NIBI 本地内置能力目录（完全离线可用；可自行添加自定义 HTTPS/GitHub/本地插件源）。",
        "source": {
            "source": "local",
            "url": Value::Null,
            "fallbackUrls": [],
        },
        "pluginCount": 0,
        "addedAt": now_iso(),
    })
}

fn remote_urls_for_marketplace_record(_id: &str, record: &Value) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(source) = record.get("source").and_then(Value::as_object) {
        if let Some(primary) = source
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            urls.push(primary.to_owned());
        }
        if let Some(fallbacks) = source.get("fallbackUrls").and_then(Value::as_array) {
            for item in fallbacks {
                if let Some(url) = item
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    && !urls.iter().any(|existing| existing == url)
                {
                    urls.push(url.to_owned());
                }
            }
        }
    }
    urls
}

fn marketplace_manifest_value(paths: &ExtensionPaths, marketplace: &str) -> Option<Value> {
    let dir = marketplace_cache_dir(paths, marketplace);
    if let Some(value) = read_json_value_tolerant(&dir.join("marketplace.json")) {
        if value.get("plugins").is_some() {
            return Some(value);
        }
        if value
            .get("manifest")
            .is_some_and(|manifest| manifest.get("plugins").is_some())
        {
            return value.get("manifest").cloned();
        }
    }
    if marketplace == OFFICIAL_MARKETPLACE {
        let bundled = read_json_value_tolerant(&dir.join("bundled-marketplace.json"))?;
        if let Some(manifest) = bundled.get("manifest").filter(|value| value.is_object()) {
            return Some(manifest.clone());
        }
        if bundled.get("plugins").is_some() {
            return Some(bundled);
        }
        let cdn = read_json_value_tolerant(&dir.join("cdn-marketplace.json"))?;
        if cdn.get("plugins").is_some() {
            return Some(cdn);
        }
    }
    None
}

fn manifest_plugins(manifest: &Value) -> Vec<Value> {
    manifest
        .get("plugins")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn manifest_from_source_file(file: &Path) -> Result<(Value, Value), String> {
    let Some(text) = read_text_if_exists(file)? else {
        return Err(format!("市场清单不存在：{}", file.display()));
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("市场清单不是合法 JSON：{error}"))?;
    let manifest = value
        .get("manifest")
        .filter(|manifest| manifest.is_object())
        .cloned()
        .unwrap_or(value);
    if manifest.get("plugins").and_then(Value::as_array).is_none() {
        return Err("市场清单缺少 plugins 数组".to_owned());
    }
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "市场清单缺少 name".to_owned())?
        .to_owned();
    if !is_valid_identifier(&name) {
        return Err(format!("市场 id 不合法：{name}"));
    }
    Ok((manifest, json!(name)))
}

fn marketplace_manifest_for_dir(dir: &Path) -> Result<Value, String> {
    for relative in [
        "marketplace.json",
        ".claude-plugin/marketplace.json",
        ".zcode-plugin/marketplace.json",
    ] {
        let candidate = dir.join(relative);
        if candidate.is_file() {
            let (manifest, _) = manifest_from_source_file(&candidate)?;
            return Ok(manifest);
        }
    }
    Err(format!(
        "目录中没有 marketplace.json / .claude-plugin/marketplace.json：{}",
        dir.display()
    ))
}

fn local_marketplace_entry_source(
    paths: &ExtensionPaths,
    record: &Value,
    entry: &Value,
) -> Option<PathBuf> {
    let marketplace = record.get("id").and_then(Value::as_str)?;
    let source_value = entry.get("source");
    let source_kind = record
        .get("source")
        .and_then(Value::as_object)
        .and_then(|source| source.get("source").and_then(Value::as_str))
        .or_else(|| record.get("source").and_then(Value::as_str));
    let base = match source_kind {
        Some("directory" | "file") => {
            let raw = record
                .get("source")
                .and_then(Value::as_object)
                .and_then(|source| source.get("path").and_then(Value::as_str))
                .or_else(|| record.get("source").and_then(Value::as_str))
                .unwrap_or_default();
            let path = resolve_config_relative(raw, paths.home(), &paths.cli_root);
            if path.is_file() {
                path.parent().map(Path::to_path_buf)?
            } else {
                path
            }
        }
        _ => marketplace_cache_dir(paths, marketplace),
    };
    let raw_path = match source_value {
        Some(Value::String(value)) => {
            if matches!(value.as_str(), "filesystem" | "sea") {
                entry
                    .get("cachePath")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)?
            } else {
                resolve_config_relative(value, paths.home(), &base)
            }
        }
        Some(Value::Object(object)) => {
            let kind = object.get("source").and_then(Value::as_str);
            if !matches!(kind, Some("directory" | "file" | "path")) {
                return None;
            }
            let raw = object
                .get("path")
                .or_else(|| object.get("url"))
                .and_then(Value::as_str)?;
            resolve_config_relative(raw, paths.home(), &base)
        }
        _ => base
            .join("plugins")
            .join(entry.get("name").and_then(Value::as_str)?),
    };
    raw_path.is_dir().then_some(raw_path)
}

fn load_marketplace_state(
    paths: &ExtensionPaths,
    plugin_ids: &BTreeSet<String>,
) -> (Vec<MarketplaceRecord>, Vec<MarketplacePluginRecord>) {
    let mut known = read_known_marketplace_records(paths);
    let has_official = known
        .iter()
        .any(|record| record.get("id").and_then(Value::as_str) == Some(OFFICIAL_MARKETPLACE));
    if !has_official {
        known.insert(0, default_official_marketplace_record());
    }
    let installed_versions: BTreeMap<String, String> = read_installed_records(paths)
        .into_iter()
        .map(|record| {
            (
                format!("{}@{}", record.name, record.marketplace),
                record.version,
            )
        })
        .collect();
    let mut records = Vec::new();
    let mut entries_out = Vec::new();
    for record in &known {
        let Some(id) = record.get("id").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        if !is_valid_identifier(&id) {
            continue;
        }
        let manifest = marketplace_manifest_value(paths, &id);
        let entries = manifest.as_ref().map(manifest_plugins).unwrap_or_default();
        for entry in &entries {
            let Some(name) = entry.get("name").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            if !is_valid_identifier(&name) {
                continue;
            }
            let plugin_id = format!("{name}@{id}");
            let installable = local_marketplace_entry_source(paths, record, entry).is_some();
            entries_out.push(MarketplacePluginRecord {
                marketplace: id.clone(),
                name,
                description: entry
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                version: entry
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("0.0.0")
                    .to_owned(),
                paid: false,
                installed: plugin_ids.contains(&plugin_id),
                installed_version: installed_versions.get(&plugin_id).cloned(),
                installable,
            });
        }
        records.push(MarketplaceRecord {
            id: id.clone(),
            name: record
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned(),
            description: record
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            source_label: marketplace_source_label(record.get("source")),
            plugin_count: entries.len(),
            is_builtin: id == OFFICIAL_MARKETPLACE,
            refreshable: marketplace_is_refreshable(paths, record),
        });
    }
    records.sort_by(|left, right| left.id.cmp(&right.id));
    entries_out.sort_by(|left, right| {
        left.marketplace
            .cmp(&right.marketplace)
            .then_with(|| left.name.cmp(&right.name))
    });
    (records, entries_out)
}

pub fn add_marketplace(paths: &ExtensionPaths, id: &str, source_input: &str) -> Result<(), String> {
    add_marketplace_with_transport(paths, id, source_input, &crate::http::CurlTransport)
}

pub fn add_marketplace_with_transport(
    paths: &ExtensionPaths,
    id: &str,
    source_input: &str,
    transport: &dyn crate::http::HttpTransport,
) -> Result<(), String> {
    let id = id.trim();
    if !is_valid_identifier(id) {
        return Err(
            "市场 id 只能包含字母、数字、点、下划线和连字符，且以字母或数字开头".to_owned(),
        );
    }
    if id == OFFICIAL_MARKETPLACE {
        return Err("nibi-official 是内置市场，不能重复添加".to_owned());
    }
    let input = source_input.trim();
    if input.is_empty() {
        return Err("请输入 HTTPS URL、本地市场目录或 marketplace.json 路径".to_owned());
    }
    let (manifest, source) = if input.starts_with("http://") || input.starts_with("https://") {
        let normalized_url = validate_marketplace_url(input)?;
        let manifest = match fetch_remote_marketplace_manifest(
            transport,
            std::slice::from_ref(&normalized_url),
        ) {
            Ok(manifest) => manifest,
            Err(error) => {
                crate::logging::warn(
                    "extensions",
                    &format!(
                        "添加自定义插件市场 {id} 时拉取远程清单失败，已优雅降级为空清单（稍后可手动刷新）：{error}"
                    ),
                );
                json!({
                    "name": id,
                    "description": "",
                    "plugins": [],
                })
            }
        };
        (manifest, json!({"source": "url", "url": normalized_url}))
    } else {
        let raw_path = resolve_config_relative(input, paths.home(), &paths.workspace);
        if raw_path.is_dir() {
            let manifest = marketplace_manifest_for_dir(&raw_path)?;
            (
                manifest,
                json!({"source": "directory", "path": raw_path.to_string_lossy()}),
            )
        } else if raw_path.is_file() {
            let (manifest, _) = manifest_from_source_file(&raw_path)?;
            (
                manifest,
                json!({"source": "file", "path": raw_path.to_string_lossy()}),
            )
        } else {
            return Err(format!("市场源不存在：{}", raw_path.display()));
        }
    };
    let mut known = read_known_marketplace_records(paths);
    if known
        .iter()
        .any(|record| record.get("id").and_then(Value::as_str) == Some(id))
    {
        return Err(format!("市场已存在：{id}"));
    }
    let manifest_name = manifest
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if !manifest_name.is_empty() && manifest_name != id {
        return Err(format!(
            "市场清单 name「{manifest_name}」与填写的市场 id「{id}」不一致"
        ));
    }
    let plugin_count = manifest_plugins(&manifest).len();
    let cache_dir = marketplace_cache_dir(paths, id);
    fs::create_dir_all(&cache_dir).map_err(|error| format!("创建市场缓存目录失败：{error}"))?;
    let mut cached = manifest.clone();
    if let Some(object) = cached.as_object_mut() {
        object.insert("name".to_owned(), Value::String(id.to_owned()));
    }
    write_json_atomic(&cache_dir.join("marketplace.json"), &cached)?;
    known.push(json!({
        "id": id,
        "name": manifest.get("name").and_then(Value::as_str).unwrap_or(id),
        "description": manifest.get("description").and_then(Value::as_str).unwrap_or(""),
        "source": source,
        "addedAt": now_iso(),
        "lastUpdated": now_iso(),
        "pluginCount": plugin_count,
    }));
    write_known_marketplace_records(paths, &known)?;
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": format!("marketplace:{id}"),
            "type": "marketplace_added",
        }),
    );
    Ok(())
}

pub fn remove_marketplace(paths: &ExtensionPaths, id: &str) -> Result<(), String> {
    if id == OFFICIAL_MARKETPLACE {
        return Err("内置市场 nibi-official 不能删除".to_owned());
    }
    let mut known = read_known_marketplace_records(paths);
    let before = known.len();
    known.retain(|record| record.get("id").and_then(Value::as_str) != Some(id));
    if known.len() == before {
        return Err(format!("市场不存在：{id}"));
    }
    write_known_marketplace_records(paths, &known)?;
    let cache_dir = marketplace_cache_dir(paths, id);
    if cache_dir.is_dir()
        && canonical_parent_inside(&paths.plugin_root().join("marketplaces"), &cache_dir)
    {
        let _ = fs::remove_dir_all(&cache_dir);
    }
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": format!("marketplace:{id}"),
            "type": "marketplace_removed",
        }),
    );
    Ok(())
}

pub fn refresh_marketplace(paths: &ExtensionPaths, id: &str) -> Result<(), String> {
    refresh_marketplace_with_transport(paths, id, &crate::http::CurlTransport)
}

pub fn refresh_marketplace_with_transport(
    paths: &ExtensionPaths,
    id: &str,
    transport: &dyn crate::http::HttpTransport,
) -> Result<(), String> {
    let mut known = read_known_marketplace_records(paths);
    if id == OFFICIAL_MARKETPLACE
        && !known
            .iter()
            .any(|record| record.get("id").and_then(Value::as_str) == Some(OFFICIAL_MARKETPLACE))
    {
        known.insert(0, default_official_marketplace_record());
    }
    let record = known
        .iter_mut()
        .find(|record| record.get("id").and_then(Value::as_str) == Some(id))
        .ok_or_else(|| format!("市场不存在：{id}"))?;
    let source = record.get("source").cloned().unwrap_or(Value::Null);
    let source_kind = source
        .get("source")
        .and_then(Value::as_str)
        .or_else(|| source.as_str());
    let manifest = if source_kind == Some("url") {
        let urls = remote_urls_for_marketplace_record(id, record);
        if urls.is_empty() {
            return Ok(());
        }
        match fetch_remote_marketplace_manifest(transport, &urls) {
            Ok(manifest) => manifest,
            Err(error) => {
                // 网络不可达或 HTTP 404 时优雅降级为本地快照/已装列表，不报错崩溃。
                crate::logging::warn(
                    "extensions",
                    &format!("刷新插件市场 {id} 失败，保留本地快照/已装列表优雅降级：{error}"),
                );
                return Ok(());
            }
        }
    } else if id == OFFICIAL_MARKETPLACE && matches!(source_kind, None | Some("local")) {
        // 默认内置市场不绑定任何远程中心化目录，离线状态下直接保留内置能力与本地快照。
        return Ok(());
    } else {
        let raw_path = source
            .get("path")
            .and_then(Value::as_str)
            .or_else(|| source.as_str())
            .unwrap_or_default();
        let resolved = resolve_config_relative(raw_path, paths.home(), &paths.workspace);
        match source_kind {
            Some("directory") => marketplace_manifest_for_dir(&resolved)?,
            Some("file") => manifest_from_source_file(&resolved)?.0,
            _ => return Err(format!("不支持刷新该市场源类型：{id}")),
        }
    };
    let cache_dir = marketplace_cache_dir(paths, id);
    fs::create_dir_all(&cache_dir).map_err(|error| format!("创建市场缓存目录失败：{error}"))?;
    let mut cached = manifest.clone();
    if let Some(object) = cached.as_object_mut() {
        object.insert("name".to_owned(), Value::String(id.to_owned()));
    }
    write_json_atomic(&cache_dir.join("marketplace.json"), &cached)?;
    if let Some(object) = record.as_object_mut() {
        object.insert("lastUpdated".to_owned(), Value::String(now_iso()));
        object.insert(
            "pluginCount".to_owned(),
            json!(manifest_plugins(&manifest).len()),
        );
    }
    write_known_marketplace_records(paths, &known)?;
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": format!("marketplace:{id}"),
            "type": "marketplace_refreshed",
        }),
    );
    Ok(())
}

pub fn install_marketplace_plugin(
    paths: &ExtensionPaths,
    marketplace: &str,
    name: &str,
    accept_permissions: bool,
) -> Result<PluginMutation, String> {
    if !is_valid_identifier(marketplace) || !is_valid_identifier(name) {
        return Err("插件市场 id 或插件名不合法".to_owned());
    }
    let known = read_known_marketplace_records(paths);
    let record = known
        .iter()
        .find(|record| record.get("id").and_then(Value::as_str) == Some(marketplace))
        .ok_or_else(|| format!("市场不存在：{marketplace}"))?;
    let manifest = marketplace_manifest_value(paths, marketplace)
        .ok_or_else(|| format!("市场没有本地清单快照：{marketplace}"))?;
    let entry = manifest_plugins(&manifest)
        .into_iter()
        .find(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
        .ok_or_else(|| format!("市场清单中没有插件：{name}@{marketplace}"))?;
    let source_root = local_marketplace_entry_source(paths, record, &entry).ok_or_else(|| {
        "该插件源尚不支持本地安装（网络/签名/付费源归后续 W2-04 边界）".to_owned()
    })?;
    let source_manifest = read_manifest_in_root(&source_root)
        .ok_or_else(|| format!("插件源目录缺少合法 plugin.json：{}", source_root.display()))?;
    if source_manifest.name != name {
        return Err(format!(
            "插件清单 name「{}」与市场条目「{name}」不一致",
            source_manifest.name
        ));
    }
    let version = entry
        .get("version")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&source_manifest.version)
        .trim()
        .to_owned();
    let plugin_id = format!("{name}@{marketplace}");
    let trust = if marketplace == OFFICIAL_MARKETPLACE {
        "official"
    } else {
        "community"
    };
    let required = required_permissions(&source_manifest, trust);
    let _ = (entry.get("paid"), source_manifest.paid);
    let paid = false;
    let cache_root = paths.plugin_root().join("cache");
    let target = cache_root
        .join(sanitize_segment(marketplace))
        .join(sanitize_segment(name))
        .join(sanitize_segment(&version));
    fs::create_dir_all(target.parent().unwrap_or(&cache_root))
        .map_err(|error| format!("创建插件缓存目录失败：{error}"))?;
    let staging = target.with_file_name(format!(
        ".staging-{}-{}",
        sanitize_segment(&version),
        unique_stamp()
    ));
    copy_directory_tree(&source_root, &staging)?;
    let package_hash = match crate::plugin_security::compute_plugin_package_hash(&staging) {
        Ok(hash) => hash,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    let revocations = crate::plugin_security::load_signed_revocations(paths.plugin_root());
    let revocation = crate::plugin_security::evaluate_revocation(
        revocations.as_ref(),
        &plugin_id,
        Some(&version),
        Some(&package_hash),
    );
    if let Some(matched) = &revocation {
        match matched.action {
            crate::plugin_security::RevocationAction::Block => {
                let _ = fs::remove_dir_all(&staging);
                append_plugin_audit(
                    paths.plugin_root(),
                    json!({
                        "at": now_iso(),
                        "pluginId": plugin_id,
                        "type": "plugin_revoked",
                        "version": version,
                    }),
                );
                let suffix = matched
                    .reason
                    .as_deref()
                    .map(|reason| format!("：{reason}"))
                    .unwrap_or_default();
                return Err(format!("插件 {plugin_id} 已被撤销，不能安装或更新{suffix}"));
            }
            crate::plugin_security::RevocationAction::Warn => {
                append_plugin_audit(
                    paths.plugin_root(),
                    json!({
                        "at": now_iso(),
                        "pluginId": plugin_id,
                        "type": "plugin_revocation_warning",
                        "version": version,
                    }),
                );
            }
        }
    }
    let community = trust == "community";
    let sensitive_grants =
        crate::plugin_runtime::sensitive_capability_grants(&source_manifest.capabilities);
    let sensitive_ids = sensitive_grants
        .iter()
        .map(|grant| grant.id.clone())
        .collect::<Vec<_>>();
    let consents = read_plugin_consents(paths.plugin_root());
    let permission_missing = community
        && !required.is_empty()
        && !consent_covers(
            consents.get(&plugin_id),
            &version,
            &required,
            Some(&package_hash),
        );
    let current_grants = crate::plugin_runtime::read_plugin_grants(paths.plugin_root());
    let capability_missing = community
        && !sensitive_grants.is_empty()
        && !crate::plugin_runtime::plugin_grants_cover(
            current_grants.plugins.get(&plugin_id),
            &version,
            &sensitive_grants,
        );
    if permission_missing || capability_missing {
        if !accept_permissions {
            let _ = fs::remove_dir_all(&staging);
            return Ok(PluginMutation::ConsentRequired {
                permissions: required,
                capabilities: sensitive_ids,
            });
        }
        if permission_missing {
            let mut consents = read_plugin_consents(paths.plugin_root());
            consents.insert(
                plugin_id.clone(),
                json!({
                    "grantedAt": now_iso(),
                    "permissions": required,
                    "version": version,
                    "packageHash": package_hash,
                }),
            );
            if let Err(error) = write_plugin_consents(paths.plugin_root(), &consents) {
                let _ = fs::remove_dir_all(&staging);
                return Err(error);
            }
            append_plugin_audit(
                paths.plugin_root(),
                json!({
                    "at": now_iso(),
                    "permissions": required,
                    "pluginId": plugin_id,
                    "type": "consent_granted",
                    "version": version,
                }),
            );
        }
        if capability_missing
            && let Err(error) = crate::plugin_runtime::write_plugin_grants(
                paths.plugin_root(),
                &plugin_id,
                &version,
                &sensitive_grants,
            )
        {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    }
    if target.exists()
        && let Err(error) = fs::remove_dir_all(&target)
    {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("清理旧插件缓存失败：{error}"));
    }
    if let Err(error) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("启用插件缓存失败：{error}"));
    }
    let now = now_iso();
    let recorded_marketplace = marketplace.to_owned();
    let recorded_name = name.to_owned();
    let recorded_version = version.clone();
    let recorded_hash = package_hash.clone();
    let recorded_target = target.to_string_lossy().into_owned();
    let recorded_paid = paid;
    let recorded_id = plugin_id.clone();
    update_installed_records(paths, move |plugins| {
        let existing = plugins
            .iter_mut()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(recorded_id.as_str()));
        match existing {
            Some(item) => {
                if let Some(object) = item.as_object_mut() {
                    object.insert("name".to_owned(), Value::String(recorded_name));
                    object.insert(
                        "marketplace".to_owned(),
                        Value::String(recorded_marketplace),
                    );
                    object.insert("version".to_owned(), Value::String(recorded_version));
                    object.insert("installPath".to_owned(), Value::String(recorded_target));
                    object.insert("packageHash".to_owned(), Value::String(recorded_hash));
                    if recorded_paid {
                        object.insert("paid".to_owned(), Value::Bool(true));
                    }
                    object.insert("updatedAt".to_owned(), Value::String(now.clone()));
                    object.insert("state".to_owned(), Value::String("installed".to_owned()));
                    object.remove("removedAt");
                }
                if item.get("installedAt").and_then(Value::as_str).is_none()
                    && let Some(object) = item.as_object_mut()
                {
                    object.insert("installedAt".to_owned(), Value::String(now.clone()));
                }
            }
            None => {
                let mut record = json!({
                    "id": recorded_id,
                    "name": recorded_name,
                    "marketplace": recorded_marketplace,
                    "version": recorded_version,
                    "installPath": recorded_target,
                    "packageHash": recorded_hash,
                    "installedAt": now,
                    "updatedAt": now,
                    "scope": "user",
                });
                if recorded_paid {
                    record["paid"] = json!(true);
                }
                plugins.push(record);
            }
        }
    })?;
    update_plugin_enabled_config(&paths.user_config_path(), &plugin_id, true)?;
    append_plugin_audit(
        paths.plugin_root(),
        json!({
            "at": now_iso(),
            "pluginId": plugin_id,
            "type": "plugin_installed",
            "version": version,
        }),
    );
    Ok(PluginMutation::Applied)
}

fn update_installed_records(
    paths: &ExtensionPaths,
    update: impl FnOnce(&mut Vec<Value>),
) -> Result<(), String> {
    let path = installed_plugins_state_path(paths);
    let mut current = read_json_value_tolerant(&path).unwrap_or_else(|| json!({}));
    if !current.get("plugins").is_some_and(Value::is_array) {
        current = json!({"version": 1, "plugins": []});
    }
    let mut plugins = current
        .get("plugins")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    update(&mut plugins);
    current["plugins"] = Value::Array(plugins);
    if current.get("version").is_none() {
        current["version"] = json!(1);
    }
    write_json_atomic(&path, &current)
}

fn copy_directory_tree(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|error| format!("创建目录失败：{error}"))?;
    let entries = fs::read_dir(source)
        .map_err(|error| format!("读取插件源目录失败 {}：{error}", source.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == ".git" || name == "node_modules" {
            continue;
        }
        let source_path = entry.path();
        let target_path = target.join(&name);
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取插件源条目失败：{error}"))?;
        if file_type.is_file() {
            fs::copy(&source_path, &target_path)
                .map_err(|error| format!("复制插件文件失败：{error}"))?;
        } else if file_type.is_dir() {
            copy_directory_tree(&source_path, &target_path)?;
        }
        // 符号链接不跟随，避免把插件源之外的任意文件复制进缓存。
    }
    Ok(())
}

// ── MCP ───────────────────────────────────────────────────────────────────

fn mcp_servers_from_config(config: &Map<String, Value>) -> Map<String, Value> {
    config
        .get("mcp")
        .and_then(Value::as_object)
        .and_then(|mcp| mcp.get("servers"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn read_effective_mcp_map(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
) -> Result<(Map<String, Value>, String, PathBuf), String> {
    let (primary_path, fallback_path) = match scope {
        ExtensionScope::User => (
            paths.user_config_path(),
            paths.home().join(".agents").join("mcp.json"),
        ),
        ExtensionScope::Workspace => (
            paths.workspace_config_path(),
            paths.workspace.join(".agents").join("mcp.json"),
        ),
    };
    let primary = read_json_object_strict(&primary_path)?;
    let primary_servers = mcp_servers_from_config(&primary);
    if !primary_servers.is_empty() {
        return Ok((primary_servers, "nibi".to_owned(), primary_path));
    }
    if let Some(value) = read_json_value_tolerant(&fallback_path)
        && let Some(map) = value.get("mcpServers").and_then(Value::as_object)
        && !map.is_empty()
    {
        return Ok((map.clone(), "agents".to_owned(), fallback_path));
    }
    Ok((primary_servers, "nibi".to_owned(), primary_path))
}

fn load_mcp_servers(paths: &ExtensionPaths) -> Result<Vec<McpRecord>, String> {
    let mut records = Vec::new();
    for scope in [ExtensionScope::User, ExtensionScope::Workspace] {
        let (servers, source, path) = read_effective_mcp_map(paths, scope)?;
        for (name, config) in servers {
            let enabled = config
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    config
                        .get("enable")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                });
            records.push(McpRecord {
                name,
                scope,
                enabled,
                config: Value::Object(config.as_object().cloned().unwrap_or_default()),
                source: source.clone(),
                path: path.clone(),
                trust: None,
            });
        }
    }
    let workspace_identity = crate::mcp_trust::workspace_identity(&paths.workspace);
    let workspace_servers: Vec<(String, Value, bool)> = records
        .iter()
        .filter(|record| record.scope == ExtensionScope::Workspace)
        .map(|record| (record.name.clone(), record.config.clone(), record.enabled))
        .collect();
    if !workspace_servers.is_empty() {
        let inspection = crate::mcp_trust::inspect_workspace_mcp_trust(
            &paths.trust_store_path(),
            &workspace_identity,
            &paths.workspace,
            &workspace_servers,
        );
        for record in &mut records {
            if record.scope != ExtensionScope::Workspace {
                continue;
            }
            record.trust = Some(match inspection.reviews.get(&record.name) {
                Some(review) => McpTrustState {
                    declaration_digest: review.declaration_digest.clone(),
                    trusted: review.trusted,
                    declaration_changed: review.declaration_changed,
                    reviewable: true,
                    store_corrupt: inspection.store_corrupt,
                    transport: review.transport.clone(),
                    display: review.display.clone(),
                },
                None => McpTrustState {
                    declaration_digest: String::new(),
                    trusted: false,
                    declaration_changed: false,
                    reviewable: false,
                    store_corrupt: inspection.store_corrupt,
                    transport: String::new(),
                    display: String::new(),
                },
            });
        }
    }
    records.sort_by(|left, right| {
        (left.scope == ExtensionScope::Workspace)
            .cmp(&(right.scope == ExtensionScope::Workspace))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(records)
}

fn validate_mcp_config(config: &Value) -> Result<(), String> {
    let object = config
        .as_object()
        .ok_or_else(|| "MCP 配置必须是 JSON 对象".to_owned())?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            if object.get("command").is_some() {
                "stdio"
            } else {
                "http"
            }
        });
    match kind {
        "stdio" => {
            let command = object
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if command.is_empty() {
                return Err("stdio MCP 配置缺少 command".to_owned());
            }
        }
        "http" | "sse" | "streamableHttp" => {
            let url = object
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("HTTP/SSE MCP 配置需要 http:// 或 https:// 开头的 url".to_owned());
            }
        }
        other => return Err(format!("不支持的 MCP transport：{other}")),
    }
    for key in ["env", "headers"] {
        if let Some(value) = object.get(key) {
            let Some(map) = value.as_object() else {
                return Err(format!("{key} 必须是字符串键值对象"));
            };
            if map.values().any(|value| !value.is_string()) {
                return Err(format!("{key} 的值必须全部是字符串"));
            }
        }
    }
    if let Some(oauth) = object.get("oauth")
        && !oauth.is_object()
    {
        return Err("oauth 必须是 JSON 对象".to_owned());
    }
    if let Some(timeout) = object.get("timeoutMs")
        && !timeout.as_i64().is_some_and(|value| value > 0)
    {
        return Err("timeoutMs 必须是正整数".to_owned());
    }
    if let Some(enabled) = object.get("enabled")
        && !enabled.is_boolean()
    {
        return Err("enabled 必须是布尔值".to_owned());
    }
    Ok(())
}

fn update_mcp_servers_in_config(
    path: &Path,
    update: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    update_json_object(path, |config| {
        let mcp = object_or_insert(config, "mcp");
        if !mcp.get("servers").is_some_and(Value::is_object) {
            mcp.insert("servers".to_owned(), Value::Object(Map::new()));
        }
        let servers = mcp
            .get_mut("servers")
            .and_then(Value::as_object_mut)
            .expect("刚补齐的 servers");
        update(servers)
    })
}

pub fn upsert_mcp_server(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    original_name: Option<&str>,
    name: &str,
    config: &Value,
) -> Result<(), String> {
    let name = name.trim();
    if !is_valid_identifier(name) {
        return Err("MCP 服务器名只能包含字母、数字、点、下划线和连字符".to_owned());
    }
    validate_mcp_config(config)?;
    let path = paths.config_path(scope);
    update_mcp_servers_in_config(&path, |servers| {
        if let Some(original) = original_name
            && original != name
            && servers.contains_key(name)
        {
            return Err(format!("MCP 服务器已存在：{name}"));
        }
        if original_name.is_none() && servers.contains_key(name) {
            return Err(format!("MCP 服务器已存在：{name}"));
        }
        if let Some(original) = original_name
            && original != name
        {
            servers.remove(original);
        }
        servers.insert(name.to_owned(), config.clone());
        Ok(())
    })
}

pub fn delete_mcp_server(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    name: &str,
) -> Result<(), String> {
    let path = paths.config_path(scope);
    update_mcp_servers_in_config(&path, |servers| {
        if servers.remove(name).is_none() {
            return Err(format!("MCP 服务器不存在：{name}"));
        }
        Ok(())
    })
}

pub fn set_mcp_enabled(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    let path = paths.config_path(scope);
    update_mcp_servers_in_config(&path, |servers| {
        let Some(config) = servers.get_mut(name).and_then(Value::as_object_mut) else {
            return Err(format!("MCP 服务器不存在：{name}"));
        };
        config.insert("enabled".to_owned(), Value::Bool(enabled));
        config.remove("enable");
        Ok(())
    })
}

/// 撤销社区/本地插件的敏感能力授权（`plugin-grants.json` + `grants_revoked` 审计）。
/// 发现层会把仍配置启用的插件显示为停用；重新启用需再次同意当前版本能力。
pub fn revoke_plugin_capability_grants(
    paths: &ExtensionPaths,
    plugin_id: &str,
) -> Result<bool, String> {
    crate::plugin_runtime::revoke_plugin_grants(paths.plugin_root(), plugin_id)
}

/// 设置页对工作区 MCP 声明做信任/撤销决定（写入用户域 security/workspace-mcp-trust-v1.json）。
pub fn decide_workspace_mcp_trust(
    paths: &ExtensionPaths,
    name: &str,
    declaration_digest: &str,
    trusted: bool,
) -> Result<(), String> {
    let records = load_mcp_servers(paths)?;
    let servers: Vec<(String, Value, bool)> = records
        .iter()
        .filter(|record| record.scope == ExtensionScope::Workspace)
        .map(|record| (record.name.clone(), record.config.clone(), record.enabled))
        .collect();
    let workspace_identity = crate::mcp_trust::workspace_identity(&paths.workspace);
    crate::mcp_trust::decide_workspace_mcp_trust(
        &paths.trust_store_path(),
        &workspace_identity,
        &paths.workspace,
        &servers,
        name,
        declaration_digest,
        trusted,
        None,
    )
}

// ── Markdown frontmatter 读写 ──────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct MarkdownDocument {
    frontmatter_lines: Vec<String>,
    fields: BTreeMap<String, String>,
    body: String,
}

impl MarkdownDocument {
    fn field(&self, key: &str) -> Option<String> {
        self.fields
            .get(key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }
}

fn strip_yaml_scalar(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        let inner = &trimmed[1..trimmed.len() - 1];
        if trimmed.starts_with('"') {
            return serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| inner.to_owned());
        }
        return inner.replace("''", "'");
    }
    trimmed
        .split(" #")
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_owned()
}

fn parse_markdown_document(content: &str) -> MarkdownDocument {
    let normalized = content
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines = normalized.split('\n').collect::<Vec<_>>();
    if lines.first().map(|line| line.trim()) != Some("---") {
        return MarkdownDocument {
            body: normalized.trim().to_owned(),
            ..Default::default()
        };
    }
    let Some(end_index) = lines
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(index, line)| (line.trim() == "---").then_some(index))
    else {
        return MarkdownDocument {
            body: normalized.trim().to_owned(),
            ..Default::default()
        };
    };
    let frontmatter_lines = lines[1..end_index]
        .iter()
        .map(|line| (*line).to_owned())
        .collect::<Vec<_>>();
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut current_key: Option<String> = None;
    for line in &frontmatter_lines {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(key) = &current_key
                && let Some(existing) = fields.get_mut(key)
            {
                let continuation = line.trim();
                if !continuation.is_empty() {
                    if !existing.is_empty() {
                        existing.push(' ');
                    }
                    existing.push_str(continuation);
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            current_key = None;
            continue;
        };
        let key = key.trim().to_lowercase();
        if key.is_empty() {
            current_key = None;
            continue;
        }
        fields.insert(key.clone(), strip_yaml_scalar(value));
        current_key = Some(key);
    }
    let body = lines[end_index + 1..].join("\n").trim().to_owned();
    MarkdownDocument {
        frontmatter_lines,
        fields,
        body,
    }
}

fn yaml_quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{}\"", value.replace('"', "\\\"")))
}

fn compose_markdown_document(
    existing: Option<&str>,
    replace: &[&str],
    additions: &[(&str, String)],
    body: &str,
) -> String {
    let existing_doc = existing.map(parse_markdown_document);
    let mut preserved = Vec::new();
    if let Some(doc) = existing_doc {
        let mut skipping = false;
        for line in doc.frontmatter_lines {
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                if !skipping {
                    preserved.push(line);
                }
                continue;
            }
            if line.starts_with(' ') || line.starts_with('\t') {
                if !skipping {
                    preserved.push(line);
                }
                continue;
            }
            if let Some((key, _)) = line.split_once(':') {
                let key_lower = key.trim().to_lowercase();
                skipping = replace.iter().any(|wanted| *wanted == key_lower);
                if !skipping {
                    preserved.push(line);
                }
            } else {
                skipping = false;
                preserved.push(line);
            }
        }
    }
    for (key, value) in additions {
        if value.is_empty() {
            continue;
        }
        preserved.push(format!("{key}: {}", yaml_quote(value.trim())));
    }
    let body = body.trim();
    if preserved.is_empty() {
        body.to_owned()
    } else {
        let mut out = String::from("---\n");
        out.push_str(&preserved.join("\n"));
        out.push_str("\n---\n");
        if !body.is_empty() {
            out.push('\n');
            out.push_str(body);
            out.push('\n');
        }
        out
    }
}

// ── Skills ────────────────────────────────────────────────────────────────

struct ParsedSkill {
    name: String,
    description: String,
    content: String,
}

fn parse_skill_file(path: &Path) -> Option<ParsedSkill> {
    let text = fs::read_to_string(path).ok()?;
    let doc = parse_markdown_document(&text);
    let fallback = path
        .parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = doc.field("name").unwrap_or(fallback);
    if name.trim().is_empty() {
        return None;
    }
    Some(ParsedSkill {
        name: name.trim().to_owned(),
        description: doc.field("description").unwrap_or_default(),
        content: doc.body,
    })
}

fn skill_enabled_map(paths: &ExtensionPaths) -> Result<BTreeMap<String, bool>, String> {
    let config = read_json_object_strict(&paths.user_config_path())?;
    let mut result = BTreeMap::new();
    if let Some(skills) = config.get("skills").and_then(Value::as_object) {
        for (path, value) in skills {
            if let Some(enabled) = value.get("enable").and_then(Value::as_bool) {
                result.insert(path.clone(), enabled);
            }
        }
    }
    Ok(result)
}

fn scan_skill_root(
    root: &Path,
    scope: ExtensionScope,
    source: &str,
    depth: usize,
    out: &mut Vec<SkillRecord>,
) {
    if depth > 7 {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == SKILL_FILE_NAME) && path.is_file() {
            if let Some(parsed) = parse_skill_file(&path) {
                out.push(SkillRecord {
                    id: normalized_path_key(&path),
                    name: parsed.name,
                    description: parsed.description,
                    content: parsed.content,
                    path,
                    scope,
                    source: source.to_owned(),
                    enabled: true,
                });
            }
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan_skill_root(&path, scope, source, depth + 1, out);
        }
    }
}

fn load_skills(paths: &ExtensionPaths) -> Result<Vec<SkillRecord>, String> {
    let enabled_map = skill_enabled_map(paths)?;
    let mut skills = Vec::new();
    for (root, scope, source) in [
        (
            &paths.home().join(".nibi").join("skills"),
            ExtensionScope::User,
            "nibi",
        ),
        (
            &paths.home().join(".agents").join("skills"),
            ExtensionScope::User,
            "agents",
        ),
        (
            &paths.workspace.join(".nibi").join("skills"),
            ExtensionScope::Workspace,
            "nibi",
        ),
        (
            &paths.workspace.join(".agents").join("skills"),
            ExtensionScope::Workspace,
            "agents",
        ),
    ] {
        scan_skill_root(root, scope, source, 0, &mut skills);
    }
    for skill in &mut skills {
        let key = normalized_path_key(&skill.path);
        skill.enabled = enabled_map.get(&key).copied().unwrap_or(true);
    }
    skills.sort_by(|left, right| {
        (left.scope == ExtensionScope::Workspace)
            .cmp(&(right.scope == ExtensionScope::Workspace))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    skills.dedup_by(|left, right| left.id == right.id);
    Ok(skills)
}

fn allowed_skill_roots(paths: &ExtensionPaths) -> Vec<PathBuf> {
    paths
        .user_skills_roots()
        .into_iter()
        .chain(paths.workspace_skills_roots())
        .collect()
}

fn skill_scope_root(paths: &ExtensionPaths, scope: ExtensionScope) -> PathBuf {
    match scope {
        ExtensionScope::User => paths.home().join(".nibi").join("skills"),
        ExtensionScope::Workspace => paths.workspace.join(".nibi").join("skills"),
    }
}

pub fn upsert_skill(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    original_path: Option<&Path>,
    name: &str,
    description: &str,
    body: &str,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("技能名称不能为空".to_owned());
    }
    if name.len() > 128 {
        return Err("技能名称过长".to_owned());
    }
    let slug = sanitize_segment(&name.to_lowercase().replace(' ', "-"));
    if !is_valid_path_segment(&slug) {
        return Err("技能名称不能包含路径分隔符".to_owned());
    }
    let root = skill_scope_root(paths, scope);
    let dir = root.join(&slug);
    let file = dir.join(SKILL_FILE_NAME);
    let existing_text = original_path
        .filter(|path| path.is_file())
        .and_then(|path| fs::read_to_string(path).ok());
    if let Some(original) = original_path
        && original != file
        && file.exists()
    {
        return Err(format!("同名技能目录已存在：{}", dir.display()));
    }
    if original_path.is_none() && file.exists() {
        return Err(format!("技能已存在：{name}"));
    }
    let content = compose_markdown_document(
        existing_text.as_deref(),
        &["name", "description"],
        &[
            ("name", name.to_owned()),
            ("description", description.trim().to_owned()),
        ],
        body,
    );
    fs::create_dir_all(&dir).map_err(|error| format!("创建技能目录失败：{error}"))?;
    write_text_atomic(&file, &content)?;
    if let Some(original) = original_path
        && original != file
    {
        let allowed = allowed_skill_roots(paths);
        let root_match = allowed.iter().find(|root| path_is_inside(root, original));
        if let Some(root) = root_match {
            let old_dir = original.parent().unwrap_or(original);
            if old_dir != root && canonical_parent_inside(root, old_dir) {
                let _ = fs::remove_dir_all(old_dir);
            }
        }
    }
    Ok(())
}

pub fn delete_skill(paths: &ExtensionPaths, path: &Path) -> Result<(), String> {
    let allowed = allowed_skill_roots(paths);
    let root = allowed
        .iter()
        .find(|root| path_is_inside(root, path))
        .ok_or_else(|| "拒绝删除：技能路径不在受控技能根内".to_owned())?;
    if !canonical_parent_inside(root, path) {
        return Err("拒绝删除：技能路径越过受控根".to_owned());
    }
    let dir = path
        .parent()
        .ok_or_else(|| "技能路径缺少父目录".to_owned())?;
    if dir == root {
        return Err("拒绝删除技能根目录本身".to_owned());
    }
    match fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::remove_file(dir).map_err(|error| format!("删除技能链接失败：{error}"))?;
        }
        Ok(_) => {
            fs::remove_dir_all(dir).map_err(|error| format!("删除技能目录失败：{error}"))?;
        }
        Err(error) => return Err(format!("技能目录不可访问：{error}")),
    }
    set_skill_enabled(paths, path, true)?;
    Ok(())
}

pub fn set_skill_enabled(paths: &ExtensionPaths, path: &Path, enabled: bool) -> Result<(), String> {
    let key = normalized_path_key(path);
    update_json_object(&paths.user_config_path(), |config| {
        let mut map = config
            .get("skills")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if enabled {
            map.remove(&key);
        } else {
            map.insert(key.clone(), json!({"enable": false}));
        }
        if map.is_empty() {
            config.remove("skills");
        } else {
            config.insert("skills".to_owned(), Value::Object(map));
        }
        Ok(())
    })
}

// ── Commands ──────────────────────────────────────────────────────────────

fn command_enabled_overrides(paths: &ExtensionPaths) -> Result<BTreeMap<String, bool>, String> {
    let config = read_json_object_strict(&paths.user_config_path())?;
    let mut result = BTreeMap::new();
    if let Some(commands) = config.get("command").and_then(Value::as_object) {
        for (path, value) in commands {
            if let Some(enabled) = value.get("enable").and_then(Value::as_bool) {
                result.insert(path.clone(), enabled);
            }
        }
    }
    Ok(result)
}

fn scan_command_root(
    root: &Path,
    scope: ExtensionScope,
    source: &str,
    dir: &Path,
    depth: usize,
    out: &mut Vec<CommandRecord>,
) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") && path.is_file() {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let doc = parse_markdown_document(&text);
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let name = format!(
                "/{}",
                relative.trim_end_matches(".md").trim_end_matches(".MD")
            );
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(CommandRecord {
                id: normalized_path_key(&path),
                name,
                file_name,
                description: doc.field("description").unwrap_or_default(),
                argument_hint: doc
                    .field("argument-hint")
                    .or_else(|| doc.field("argument_hint"))
                    .unwrap_or_default(),
                content: doc.body,
                path,
                scope,
                source: source.to_owned(),
                enabled: true,
            });
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan_command_root(root, scope, source, &path, depth + 1, out);
        }
    }
}

fn load_commands(paths: &ExtensionPaths) -> Result<Vec<CommandRecord>, String> {
    let overrides = command_enabled_overrides(paths)?;
    let mut commands = Vec::new();
    for (root, scope, source) in [
        (
            &paths.home().join(".nibi").join("commands"),
            ExtensionScope::User,
            "nibi",
        ),
        (
            &paths.home().join(".agents").join("commands"),
            ExtensionScope::User,
            "agents",
        ),
        (
            &paths.workspace.join(".nibi").join("commands"),
            ExtensionScope::Workspace,
            "nibi",
        ),
        (
            &paths.workspace.join(".agents").join("commands"),
            ExtensionScope::Workspace,
            "agents",
        ),
    ] {
        scan_command_root(root, scope, source, root, 0, &mut commands);
    }
    for command in &mut commands {
        let key = command.path.to_string_lossy().into_owned();
        command.enabled = overrides.get(&key).copied().unwrap_or(true);
    }
    commands.sort_by(|left, right| {
        (left.scope == ExtensionScope::Workspace)
            .cmp(&(right.scope == ExtensionScope::Workspace))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    commands.dedup_by(|left, right| left.id == right.id);
    Ok(commands)
}

fn allowed_command_roots(paths: &ExtensionPaths) -> Vec<PathBuf> {
    paths
        .user_commands_roots()
        .into_iter()
        .chain(paths.workspace_commands_roots())
        .collect()
}

fn command_scope_root(paths: &ExtensionPaths, scope: ExtensionScope) -> PathBuf {
    match scope {
        ExtensionScope::User => paths.home().join(".nibi").join("commands"),
        ExtensionScope::Workspace => paths.workspace.join(".nibi").join("commands"),
    }
}

fn set_command_override_in_config(
    config: &mut Map<String, Value>,
    path_key: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut map = config
        .get("command")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if enabled {
        map.remove(path_key);
    } else {
        map.insert(path_key.to_owned(), json!({"enable": false}));
    }
    if map.is_empty() {
        config.remove("command");
    } else {
        config.insert("command".to_owned(), Value::Object(map));
    }
    Ok(())
}

pub fn upsert_command(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    original_path: Option<&Path>,
    name: &str,
    description: &str,
    argument_hint: &str,
    content: &str,
) -> Result<(), String> {
    let raw_name = name.trim().trim_start_matches('/');
    if raw_name.is_empty() {
        return Err("命令名称不能为空".to_owned());
    }
    let segments = raw_name.split('/').collect::<Vec<_>>();
    if segments
        .iter()
        .any(|segment| !is_valid_path_segment(segment))
    {
        return Err("命令名称包含非法路径段".to_owned());
    }
    if content.trim().is_empty() {
        return Err("命令提示词不能为空".to_owned());
    }
    let root = command_scope_root(paths, scope);
    let mut file = root;
    for segment in &segments {
        file.push(segment);
    }
    file.set_extension("md");
    if let Some(original) = original_path
        && original != file
        && file.exists()
    {
        return Err(format!("命令文件已存在：{}", file.display()));
    }
    if original_path.is_none() && file.exists() {
        return Err(format!("命令已存在：{name}"));
    }
    let existing_text = original_path
        .filter(|path| path.is_file())
        .and_then(|path| fs::read_to_string(path).ok());
    let rendered = compose_markdown_document(
        existing_text.as_deref(),
        &["description", "argument-hint", "argument_hint"],
        &[
            ("description", description.trim().to_owned()),
            ("argument-hint", argument_hint.trim().to_owned()),
        ],
        content,
    );
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建命令目录失败：{error}"))?;
    }
    write_text_atomic(&file, &rendered)?;
    let old_key = original_path.map(|path| path.to_string_lossy().into_owned());
    let new_key = file.to_string_lossy().into_owned();
    if let Some(original) = original_path
        && original != file
    {
        let allowed = allowed_command_roots(paths);
        if let Some(root) = allowed.iter().find(|root| path_is_inside(root, original))
            && canonical_parent_inside(root, original)
        {
            let _ = fs::remove_file(original);
        }
    }
    update_json_object(&paths.user_config_path(), |config| {
        if let Some(old) = &old_key
            && old != &new_key
        {
            set_command_override_in_config(config, old, true)?;
        }
        set_command_override_in_config(config, &new_key, true)
    })
}

pub fn delete_command(paths: &ExtensionPaths, path: &Path) -> Result<(), String> {
    let allowed = allowed_command_roots(paths);
    let root = allowed
        .iter()
        .find(|root| path_is_inside(root, path))
        .ok_or_else(|| "拒绝删除：命令路径不在受控命令根内".to_owned())?;
    if !canonical_parent_inside(root, path) {
        return Err("拒绝删除：命令路径越过受控根".to_owned());
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("删除命令文件失败：{error}")),
    }
    let key = path.to_string_lossy().into_owned();
    update_json_object(&paths.user_config_path(), |config| {
        set_command_override_in_config(config, &key, true)
    })
}

pub fn set_command_enabled(
    paths: &ExtensionPaths,
    path: &Path,
    enabled: bool,
) -> Result<(), String> {
    let key = path.to_string_lossy().into_owned();
    update_json_object(&paths.user_config_path(), |config| {
        set_command_override_in_config(config, &key, enabled)
    })
}

// ── Subagents ─────────────────────────────────────────────────────────────

pub(crate) fn subagent_state(paths: &ExtensionPaths) -> Result<Map<String, Value>, String> {
    let path = paths.agents_state_path();
    let mut state = read_json_object_strict(&path)?;
    if !state
        .get("builtInModelSelectionOverrides")
        .is_some_and(Value::is_object)
    {
        state.insert(
            "builtInModelSelectionOverrides".to_owned(),
            Value::Object(Map::new()),
        );
    }
    if !state
        .get("pluginAgentModelSelectionOverrides")
        .is_some_and(Value::is_object)
    {
        state.insert(
            "pluginAgentModelSelectionOverrides".to_owned(),
            Value::Object(Map::new()),
        );
    }
    if !state.get("disabledAgentIds").is_some_and(Value::is_array) {
        state.insert("disabledAgentIds".to_owned(), Value::Array(Vec::new()));
    }
    if state.get("selectionFallback").is_none() {
        state.insert(
            "selectionFallback".to_owned(),
            Value::String("fail".to_owned()),
        );
    }
    Ok(state)
}

pub(crate) fn write_subagent_state(
    paths: &ExtensionPaths,
    state: &Map<String, Value>,
) -> Result<(), String> {
    write_json_atomic(&paths.agents_state_path(), &Value::Object(state.clone()))
}

fn agent_state_id(scope: ExtensionScope, name: &str) -> String {
    let scope_name = match scope {
        ExtensionScope::User => "user",
        ExtensionScope::Workspace => "workspace",
    };
    format!("user:{scope_name}:{}", name.trim().to_lowercase())
}

fn scan_agent_root(
    scope: ExtensionScope,
    disabled: &BTreeSet<String>,
    dir: &Path,
    depth: usize,
    out: &mut Vec<SubagentRecord>,
) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") && path.is_file() {
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let doc = parse_markdown_document(&text);
            let fallback = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = doc.field("name").unwrap_or(fallback);
            if name.trim().is_empty() {
                continue;
            }
            let id = agent_state_id(scope, &name);
            let enabled = match scope {
                ExtensionScope::User => !disabled.contains(&id),
                ExtensionScope::Workspace => true,
            };
            out.push(SubagentRecord {
                id,
                name: name.trim().to_owned(),
                description: doc.field("description").unwrap_or_default(),
                system_prompt: doc.body,
                path,
                scope,
                source: "user".to_owned(),
                enabled,
            });
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan_agent_root(scope, disabled, &path, depth + 1, out);
        }
    }
}

fn load_subagents(paths: &ExtensionPaths) -> Result<Vec<SubagentRecord>, String> {
    let state = subagent_state(paths)?;
    let disabled = state
        .get("disabledAgentIds")
        .map(|value| {
            string_array(Some(value))
                .into_iter()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let mut agents = Vec::new();
    let user_root = paths.user_agents_root();
    let workspace_root = paths.workspace_agents_root();
    scan_agent_root(ExtensionScope::User, &disabled, &user_root, 0, &mut agents);
    scan_agent_root(
        ExtensionScope::Workspace,
        &disabled,
        &workspace_root,
        0,
        &mut agents,
    );
    agents.sort_by(|left, right| {
        (left.scope == ExtensionScope::Workspace)
            .cmp(&(right.scope == ExtensionScope::Workspace))
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(agents)
}

fn validate_subagent_config(name: &str, description: &str, prompt: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if !(3..=50).contains(&trimmed.len())
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    {
        return Err("子代理名称需为 3–50 位字母、数字或连字符".to_owned());
    }
    if trimmed.eq_ignore_ascii_case("general-purpose") || trimmed.eq_ignore_ascii_case("explore") {
        return Err(format!("子代理名称「{trimmed}」被内置代理保留"));
    }
    if description.trim().is_empty() {
        return Err("子代理描述不能为空".to_owned());
    }
    if prompt.trim().is_empty() {
        return Err("子代理系统提示词不能为空".to_owned());
    }
    Ok(())
}

pub fn upsert_subagent(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    original_path: Option<&Path>,
    name: &str,
    description: &str,
    prompt: &str,
) -> Result<(), String> {
    validate_subagent_config(name, description, prompt)?;
    let root = match scope {
        ExtensionScope::User => paths.user_agents_root(),
        ExtensionScope::Workspace => paths.workspace_agents_root(),
    };
    let file = root.join(format!("{}.md", name.trim().to_lowercase()));
    if let Some(original) = original_path
        && original != file
        && file.exists()
    {
        return Err(format!("子代理文件已存在：{}", file.display()));
    }
    if original_path.is_none() && file.exists() {
        return Err(format!("子代理已存在：{name}"));
    }
    let existing_text = original_path
        .filter(|path| path.is_file())
        .and_then(|path| fs::read_to_string(path).ok());
    let rendered = compose_markdown_document(
        existing_text.as_deref(),
        &["name", "description"],
        &[
            ("name", name.trim().to_owned()),
            ("description", description.trim().to_owned()),
        ],
        prompt,
    );
    fs::create_dir_all(&root).map_err(|error| format!("创建子代理目录失败：{error}"))?;
    write_text_atomic(&file, &rendered)?;
    let mut state = subagent_state(paths)?;
    let mut disabled = state
        .get("disabledAgentIds")
        .map(|value| {
            string_array(Some(value))
                .into_iter()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let mut changed = false;
    if let Some(original) = original_path
        && original != file
    {
        let old_doc = existing_text
            .as_deref()
            .map(parse_markdown_document)
            .unwrap_or_default();
        let old_name = old_doc
            .field("name")
            .unwrap_or_else(|| name.trim().to_owned());
        let old_id = agent_state_id(scope, &old_name);
        let new_id = agent_state_id(scope, name);
        if old_id != new_id && disabled.remove(&old_id) {
            disabled.insert(new_id);
            changed = true;
        }
        let allowed = [paths.user_agents_root(), paths.workspace_agents_root()];
        if let Some(root) = allowed.iter().find(|root| path_is_inside(root, original))
            && canonical_parent_inside(root, original)
        {
            let _ = fs::remove_file(original);
        }
    }
    if changed {
        state.insert(
            "disabledAgentIds".to_owned(),
            Value::Array(disabled.into_iter().map(Value::String).collect()),
        );
        write_subagent_state(paths, &state)?;
    }
    Ok(())
}

pub fn delete_subagent(paths: &ExtensionPaths, path: &Path) -> Result<(), String> {
    let allowed = [paths.user_agents_root(), paths.workspace_agents_root()];
    let root = allowed
        .iter()
        .find(|root| path_is_inside(root, path))
        .ok_or_else(|| "拒绝删除：子代理路径不在受控根内".to_owned())?;
    if !canonical_parent_inside(root, path) {
        return Err("拒绝删除：子代理路径越过受控根".to_owned());
    }
    let scope = if path_is_inside(&paths.user_agents_root(), path) {
        ExtensionScope::User
    } else {
        ExtensionScope::Workspace
    };
    let text = fs::read_to_string(path).ok();
    let name = text
        .as_deref()
        .map(parse_markdown_document)
        .and_then(|doc| doc.field("name"))
        .or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("删除子代理文件失败：{error}")),
    }
    let id = agent_state_id(scope, &name);
    let mut state = subagent_state(paths)?;
    let mut disabled = state
        .get("disabledAgentIds")
        .map(|value| {
            string_array(Some(value))
                .into_iter()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    if disabled.remove(&id) {
        state.insert(
            "disabledAgentIds".to_owned(),
            Value::Array(disabled.into_iter().map(Value::String).collect()),
        );
        write_subagent_state(paths, &state)?;
    }
    Ok(())
}

pub fn set_subagent_enabled(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    if scope != ExtensionScope::User {
        return Err("工作区子代理始终启用，不支持单独停用".to_owned());
    }
    let id = agent_state_id(scope, name);
    let mut state = subagent_state(paths)?;
    let mut disabled = state
        .get("disabledAgentIds")
        .map(|value| {
            string_array(Some(value))
                .into_iter()
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    if enabled {
        disabled.remove(&id);
    } else {
        disabled.insert(id);
    }
    state.insert(
        "disabledAgentIds".to_owned(),
        Value::Array(disabled.into_iter().map(Value::String).collect()),
    );
    write_subagent_state(paths, &state)
}

// ── Hooks ─────────────────────────────────────────────────────────────────

fn hook_event_valid(event: &str) -> bool {
    HOOK_EVENTS.contains(&event)
}

pub(crate) fn load_hooks_from_config(
    path: &Path,
    scope: ExtensionScope,
) -> Result<Vec<HookRecord>, String> {
    let config = read_json_object_strict(path)?;
    let Some(hooks_root) = config.get("hooks").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let root_enabled = hooks_root.get("enabled").and_then(Value::as_bool) != Some(false);
    let Some(events) = hooks_root.get("events").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let mut records = Vec::new();
    for event in HOOK_EVENTS {
        let Some(matchers) = events.get(*event).and_then(Value::as_array) else {
            continue;
        };
        for (mi, matcher) in matchers.iter().enumerate() {
            let matcher_text = matcher
                .get("matcher")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let Some(hooks) = matcher.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            for (hi, hook) in hooks.iter().enumerate() {
                let hook_type = hook
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("process")
                    .to_owned();
                let command = hook
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let declaration_enabled =
                    hook.get("enabled").and_then(Value::as_bool) != Some(false);
                let scope_prefix = match scope {
                    ExtensionScope::User => "user",
                    ExtensionScope::Workspace => "project",
                };
                records.push(HookRecord {
                    id: format!("{scope_prefix}:{event}:{mi}:{hi}"),
                    event: (*event).to_owned(),
                    matcher: matcher_text.clone(),
                    hook_type,
                    command,
                    enabled: root_enabled && declaration_enabled,
                    scope,
                    indices: (mi, hi, 0),
                    raw: hook.clone(),
                });
            }
        }
    }
    Ok(records)
}

fn prune_hook_containers(events: &mut Map<String, Value>) {
    let keys = events.keys().cloned().collect::<Vec<_>>();
    for event in keys {
        if let Some(matchers) = events.get_mut(&event).and_then(Value::as_array_mut) {
            matchers.retain(|matcher| {
                matcher
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|hooks| !hooks.is_empty())
            });
            if matchers.is_empty() {
                events.remove(&event);
            }
        }
    }
}

fn parse_hook_id(id: &str) -> Option<(usize, usize)> {
    let mut parts = id.split(':');
    let _scope = parts.next()?;
    let _event = parts.next()?;
    let mi = parts.next()?.parse::<usize>().ok()?;
    let hi = parts.next()?.parse::<usize>().ok()?;
    Some((mi, hi))
}

fn mutate_hooks_config(
    path: &Path,
    update: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    update_json_object(path, |config| {
        let hooks = object_or_insert(config, "hooks");
        if !hooks.get("events").is_some_and(Value::is_object) {
            hooks.insert("events".to_owned(), Value::Object(Map::new()));
        }
        let events = hooks
            .get_mut("events")
            .and_then(Value::as_object_mut)
            .expect("刚补齐的 events");
        update(events)?;
        prune_hook_containers(events);
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
pub fn upsert_hook(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    original_id: Option<&str>,
    event: &str,
    matcher: &str,
    hook_type: &str,
    command: &str,
    enabled: bool,
) -> Result<(), String> {
    if !hook_event_valid(event) {
        return Err(format!("不支持的 Hook 事件：{event}"));
    }
    if !matches!(hook_type, "command" | "process") {
        return Err("Hook 类型只能是 command 或 process".to_owned());
    }
    if command.trim().is_empty() {
        return Err("Hook 命令不能为空".to_owned());
    }
    let path = paths.config_path(scope);
    let matcher = matcher.trim();
    let mut raw = json!({"type": hook_type, "command": command.trim(), "enabled": enabled});
    if original_id.is_some()
        && let Some((_, _, _, _)) =
            original_id.and_then(|id| parse_hook_id(id).map(|(mi, hi)| (mi, hi, 0, 0)))
    {
        // 编辑时保留原 hook 的额外字段（args/timeout/statusMessage 等）。
        let existing = load_hooks_from_config(&path, scope)?;
        if let Some(record) = original_id.and_then(|id| existing.iter().find(|hook| hook.id == id))
        {
            raw = record.raw.clone();
            if let Some(object) = raw.as_object_mut() {
                object.insert("type".to_owned(), Value::String(hook_type.to_owned()));
                object.insert(
                    "command".to_owned(),
                    Value::String(command.trim().to_owned()),
                );
                object.insert("enabled".to_owned(), Value::Bool(enabled));
            }
        }
    }
    mutate_hooks_config(&path, |events| {
        if let Some(original_id) = original_id
            && let Some((mi, hi)) = parse_hook_id(original_id)
        {
            let old_event = original_id
                .split(':')
                .nth(1)
                .map(str::to_owned)
                .unwrap_or_default();
            if let Some(matchers) = events.get_mut(&old_event).and_then(Value::as_array_mut)
                && let Some(matcher_value) = matchers.get_mut(mi)
                && let Some(hooks) = matcher_value.get_mut("hooks").and_then(Value::as_array_mut)
                && hi < hooks.len()
            {
                hooks.remove(hi);
            }
        }
        if !events.get(event).is_some_and(Value::is_array) {
            events.insert(event.to_owned(), Value::Array(Vec::new()));
        }
        let matchers = events
            .get_mut(event)
            .and_then(Value::as_array_mut)
            .expect("刚补齐的 event 数组");
        let matcher_index = matchers.iter().position(|item| {
            item.get("matcher")
                .and_then(Value::as_str)
                .unwrap_or_default()
                == matcher
        });
        let target = match matcher_index {
            Some(index) => &mut matchers[index],
            None => {
                let mut entry = Map::new();
                if !matcher.is_empty() {
                    entry.insert("matcher".to_owned(), Value::String(matcher.to_owned()));
                }
                entry.insert("hooks".to_owned(), Value::Array(Vec::new()));
                matchers.push(Value::Object(entry));
                matchers.last_mut().expect("刚 push 的 matcher")
            }
        };
        if let Some(parent) = target.as_object_mut() {
            if !matcher.is_empty() {
                parent.insert("matcher".to_owned(), Value::String(matcher.to_owned()));
            }
            if !parent.get("hooks").is_some_and(Value::is_array) {
                parent.insert("hooks".to_owned(), Value::Array(Vec::new()));
            }
            if let Some(hooks) = parent.get_mut("hooks").and_then(Value::as_array_mut) {
                hooks.push(raw);
            }
        }
        Ok(())
    })?;
    if enabled {
        update_json_object(&path, |config| {
            let hooks = object_or_insert(config, "hooks");
            hooks.insert("enabled".to_owned(), Value::Bool(true));
            Ok(())
        })?;
    }
    Ok(())
}

pub fn delete_hook(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    hook_id: &str,
) -> Result<(), String> {
    let (mi, hi) = parse_hook_id(hook_id).ok_or_else(|| "Hook 标识不合法".to_owned())?;
    let event = hook_id
        .split(':')
        .nth(1)
        .ok_or_else(|| "Hook 标识缺少事件".to_owned())?
        .to_owned();
    let path = paths.config_path(scope);
    mutate_hooks_config(&path, |events| {
        let removed = events
            .get_mut(&event)
            .and_then(Value::as_array_mut)
            .and_then(|matchers| matchers.get_mut(mi))
            .and_then(|matcher| matcher.get_mut("hooks"))
            .and_then(Value::as_array_mut)
            .and_then(|hooks| (hi < hooks.len()).then(|| hooks.remove(hi)));
        if removed.is_none() {
            return Err("Hook 不存在".to_owned());
        }
        Ok(())
    })
}

pub fn set_hook_enabled(
    paths: &ExtensionPaths,
    scope: ExtensionScope,
    hook_id: &str,
    enabled: bool,
) -> Result<(), String> {
    let (mi, hi) = parse_hook_id(hook_id).ok_or_else(|| "Hook 标识不合法".to_owned())?;
    let event = hook_id
        .split(':')
        .nth(1)
        .ok_or_else(|| "Hook 标识缺少事件".to_owned())?
        .to_owned();
    let path = paths.config_path(scope);
    mutate_hooks_config(&path, |events| {
        let hook = events
            .get_mut(&event)
            .and_then(Value::as_array_mut)
            .and_then(|matchers| matchers.get_mut(mi))
            .and_then(|matcher| matcher.get_mut("hooks"))
            .and_then(Value::as_array_mut)
            .and_then(|hooks| hooks.get_mut(hi))
            .ok_or_else(|| "Hook 不存在".to_owned())?;
        if let Some(object) = hook.as_object_mut() {
            object.insert("enabled".to_owned(), Value::Bool(enabled));
        }
        Ok(())
    })?;
    if enabled {
        update_json_object(&path, |config| {
            let hooks = object_or_insert(config, "hooks");
            hooks.insert("enabled".to_owned(), Value::Bool(true));
            Ok(())
        })?;
    }
    Ok(())
}

// ── Memory / Personalization / Output Styles ──────────────────────────────

fn load_memory_files(paths: &ExtensionPaths) -> Result<Vec<MemoryFileRecord>, String> {
    let mut records = Vec::new();
    let user_path = paths.user_memory_path();
    if user_path.is_file() {
        let content =
            fs::read_to_string(&user_path).map_err(|error| format!("读取用户记忆失败：{error}"))?;
        records.push(MemoryFileRecord {
            id: "user:memory".to_owned(),
            label: "用户记忆 MEMORY.md".to_owned(),
            workspace_id: None,
            file_name: "MEMORY.md".to_owned(),
            path: user_path,
            content,
            is_user_memory: true,
        });
    }
    let root = paths.project_memories_root();
    let Ok(workspaces) = fs::read_dir(&root) else {
        return Ok(records);
    };
    let mut project_memories = Vec::new();
    for workspace_entry in workspaces.flatten() {
        let workspace_root = workspace_entry.path();
        let Ok(metadata) = fs::symlink_metadata(&workspace_root) else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let Some(workspace_id) = workspace_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_valid_path_segment(&workspace_id) {
            continue;
        }
        let memory_dir = workspace_root.join("memory");
        let Ok(dir_metadata) = fs::symlink_metadata(&memory_dir) else {
            continue;
        };
        if !dir_metadata.is_dir() || dir_metadata.file_type().is_symlink() {
            continue;
        }
        let Ok(files) = fs::read_dir(&memory_dir) else {
            continue;
        };
        for file_entry in files.flatten() {
            let file_path = file_entry.path();
            let Some(file_name) = file_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_valid_path_segment(&file_name) || !file_name.ends_with(".md") {
                continue;
            }
            let Ok(file_metadata) = fs::symlink_metadata(&file_path) else {
                continue;
            };
            if !file_metadata.is_file() || file_metadata.file_type().is_symlink() {
                continue;
            }
            let Ok(content) = fs::read_to_string(&file_path) else {
                continue;
            };
            project_memories.push(MemoryFileRecord {
                id: format!("project:{workspace_id}/{file_name}"),
                label: format!("{workspace_id} / {file_name}"),
                workspace_id: Some(workspace_id.clone()),
                file_name,
                path: file_path,
                content,
                is_user_memory: false,
            });
        }
    }
    project_memories.sort_by(|left, right| left.label.cmp(&right.label));
    records.extend(project_memories);
    Ok(records)
}

pub fn save_user_memory(paths: &ExtensionPaths, content: &str) -> Result<(), String> {
    write_text_atomic(&paths.user_memory_path(), content)
}

pub fn upsert_project_memory(
    paths: &ExtensionPaths,
    workspace_id: &str,
    original_name: Option<&str>,
    file_name: &str,
    content: &str,
) -> Result<(), String> {
    if !is_valid_path_segment(workspace_id) {
        return Err("工作区标识不合法".to_owned());
    }
    let file_name = file_name.trim();
    if !is_valid_path_segment(file_name) || !file_name.ends_with(".md") || file_name.len() > 128 {
        return Err("记忆文件名必须是安全的 .md 文件名".to_owned());
    }
    let root = paths.project_memories_root();
    let workspace_root = root.join(workspace_id);
    let memory_dir = workspace_root.join("memory");
    for dir in [&workspace_root, &memory_dir] {
        if let Ok(metadata) = fs::symlink_metadata(dir)
            && (!metadata.is_dir() || metadata.file_type().is_symlink())
        {
            return Err("项目记忆目录不是普通目录".to_owned());
        }
    }
    fs::create_dir_all(&memory_dir).map_err(|error| format!("创建项目记忆目录失败：{error}"))?;
    let target = memory_dir.join(file_name);
    if let Some(original) = original_name
        && original != file_name
        && memory_dir.join(original).exists()
    {
        return Err(format!("记忆文件已存在：{file_name}"));
    }
    if original_name.is_none() && target.exists() {
        return Err(format!("记忆文件已存在：{file_name}"));
    }
    write_text_atomic(&target, content)?;
    if let Some(original) = original_name
        && original != file_name
        && is_valid_path_segment(original)
    {
        let old = memory_dir.join(original);
        if old.is_file() && canonical_parent_inside(&root, &old) {
            let _ = fs::remove_file(old);
        }
    }
    Ok(())
}

pub fn delete_project_memory(
    paths: &ExtensionPaths,
    workspace_id: &str,
    file_name: &str,
) -> Result<(), String> {
    if !is_valid_path_segment(workspace_id) || !is_valid_path_segment(file_name) {
        return Err("项目记忆路径不合法".to_owned());
    }
    let root = paths.project_memories_root();
    let path = root.join(workspace_id).join("memory").join(file_name);
    if !canonical_parent_inside(&root, &path) {
        return Err("拒绝删除：项目记忆路径越过受控根".to_owned());
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {
            fs::remove_file(&path).map_err(|error| format!("删除项目记忆失败：{error}"))
        }
        Ok(_) => Err("拒绝删除：不是普通记忆文件".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("读取项目记忆失败：{error}")),
    }
}

fn load_personalization(paths: &ExtensionPaths) -> Result<(String, bool), String> {
    match read_text_if_exists(&paths.personalization_path())? {
        Some(content) => Ok((content, true)),
        None => Ok((String::new(), false)),
    }
}

pub fn save_personalization(paths: &ExtensionPaths, content: &str) -> Result<(), String> {
    if content.len() > PERSONALIZATION_MAX_BYTES {
        return Err(format!(
            "AGENTS.md 超过 {} KB 上限",
            PERSONALIZATION_MAX_BYTES / 1024
        ));
    }
    write_text_atomic(&paths.personalization_path(), content)
}

pub(crate) fn active_output_style_id(paths: &ExtensionPaths) -> String {
    read_json_value_tolerant(&paths.user_claude_settings_path())
        .and_then(|value| {
            value
                .get("outputStyle")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned())
}

fn load_output_styles(paths: &ExtensionPaths) -> Result<Vec<OutputStyleRecord>, String> {
    let active = active_output_style_id(paths);
    let mut styles = OUTPUT_STYLE_BUILTINS
        .iter()
        .map(|(id, name, description)| OutputStyleRecord {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            description: (*description).to_owned(),
            content: String::new(),
            is_builtin: true,
            active: active == *id,
            path: None,
        })
        .collect::<Vec<_>>();
    let mut custom = Vec::new();
    if let Ok(entries) = fs::read_dir(paths.user_output_styles_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "md") || !path.is_file() {
                continue;
            }
            let Some(stem) = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
            else {
                continue;
            };
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let (name, description, content) = parse_output_style_text(&text, &stem);
            let id = format!("custom-{stem}");
            custom.push(OutputStyleRecord {
                active: active == id,
                id,
                name,
                description,
                content,
                is_builtin: false,
                path: Some(path),
            });
        }
    }
    custom.sort_by(|left, right| left.name.cmp(&right.name));
    styles.extend(custom);
    Ok(styles)
}

fn output_style_slug(name: &str) -> String {
    let mut slug = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        "custom-style".to_owned()
    } else {
        slug
    }
}

pub fn upsert_output_style(
    paths: &ExtensionPaths,
    original_id: Option<&str>,
    name: &str,
    description: &str,
    content: &str,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("输出样式名称不能为空".to_owned());
    }
    let dir = paths.user_output_styles_dir();
    fs::create_dir_all(&dir).map_err(|error| format!("创建输出样式目录失败：{error}"))?;
    let filename = format!("{}.md", output_style_slug(name));
    let target = dir.join(&filename);
    let old_filename = original_id
        .and_then(|id| id.strip_prefix("custom-"))
        .map(|stem| format!("{stem}.md"));
    if let Some(old) = &old_filename
        && old != &filename
        && target.exists()
    {
        return Err(format!("输出样式文件已存在：{filename}"));
    }
    if original_id.is_none() && target.exists() {
        return Err(format!("输出样式已存在：{name}"));
    }
    let rendered = format!(
        "name: {}\ndescription: {}\n\n{}\n",
        name,
        description.trim(),
        content.trim()
    );
    write_text_atomic(&target, &rendered)?;
    if let Some(old) = old_filename
        && old != filename
    {
        let old_path = dir.join(old);
        if old_path.is_file() && canonical_parent_inside(&dir, &old_path) {
            let _ = fs::remove_file(old_path);
        }
    }
    Ok(())
}

pub fn delete_output_style(paths: &ExtensionPaths, id: &str) -> Result<(), String> {
    let stem = id
        .strip_prefix("custom-")
        .ok_or_else(|| "内置输出样式不能删除".to_owned())?;
    if !is_valid_path_segment(stem) {
        return Err("输出样式 id 不合法".to_owned());
    }
    let dir = paths.user_output_styles_dir();
    let path = dir.join(format!("{stem}.md"));
    if !canonical_parent_inside(&dir, &path) {
        return Err("拒绝删除：输出样式路径越过受控根".to_owned());
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("删除输出样式失败：{error}")),
    }
}

pub fn parse_output_style_text(content: &str, filename_stem: &str) -> (String, String, String) {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let mut name = String::new();
    let mut description = String::new();
    let mut body_lines = Vec::new();
    let mut in_header = true;
    for line in normalized.split('\n') {
        if in_header {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                in_header = false;
                continue;
            }
            if let Some(value) = trimmed.strip_prefix("name:") {
                name = value.trim().to_owned();
                continue;
            }
            if let Some(value) = trimmed.strip_prefix("description:") {
                description = value.trim().to_owned();
                continue;
            }
            in_header = false;
        }
        body_lines.push(line);
    }
    let name = if name.is_empty() {
        filename_stem.to_owned()
    } else {
        name
    };
    (name, description, body_lines.join("\n").trim().to_owned())
}

pub fn set_active_output_style(paths: &ExtensionPaths, style_id: &str) -> Result<(), String> {
    let style_id = style_id.trim();
    if style_id.is_empty() {
        return Err("输出样式 id 不能为空".to_owned());
    }
    update_json_object(&paths.user_claude_settings_path(), |config| {
        config.insert("outputStyle".to_owned(), Value::String(style_id.to_owned()));
        Ok(())
    })
}

// ── 汇总快照 ──────────────────────────────────────────────────────────────

pub fn load_snapshot(
    paths: &ExtensionPaths,
    catalog_plugins: &[PluginCatalogEntry],
) -> Result<ExtensionSnapshot, String> {
    let plugins = load_plugins(paths, catalog_plugins)?;
    let plugin_ids = plugins
        .iter()
        .map(|plugin| plugin.id.clone())
        .collect::<BTreeSet<_>>();
    let (marketplaces, marketplace_plugins) = load_marketplace_state(paths, &plugin_ids);
    let mcp_servers = load_mcp_servers(paths)?;
    let skills = load_skills(paths)?;
    let commands = load_commands(paths)?;
    let subagents = load_subagents(paths)?;
    let mut hooks = load_hooks_from_config(&paths.user_config_path(), ExtensionScope::User)?;
    hooks.extend(load_hooks_from_config(
        &paths.workspace_config_path(),
        ExtensionScope::Workspace,
    )?);
    let memory = load_memory_files(paths)?;
    let output_styles = load_output_styles(paths)?;
    let (personalization, personalization_exists) = load_personalization(paths)?;
    let audit = read_plugin_audit(paths.plugin_root(), 20);
    let ui_surfaces = crate::plugin_ui_bridge::list_plugin_ui_surfaces(&plugins);
    Ok(ExtensionSnapshot {
        plugins,
        marketplaces,
        marketplace_plugins,
        mcp_servers,
        skills,
        commands,
        subagents,
        hooks,
        memory,
        output_styles,
        personalization,
        personalization_exists,
        audit,
        ui_surfaces,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestEnv {
        dir: PathBuf,
        paths: ExtensionPaths,
    }

    impl TestEnv {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("nibi-gpui-extensions-{label}-{}", unique_stamp()));
            let home = dir.join("home");
            let storage = home.join(".nibi");
            let workspace = dir.join("workspace");
            fs::create_dir_all(&home).expect("home");
            fs::create_dir_all(&workspace).expect("workspace");
            fs::create_dir_all(storage.join("cli")).expect("cli root");
            Self {
                dir: dir.clone(),
                paths: ExtensionPaths::from_roots(&home, &storage, &workspace),
            }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn write_plugin(root: &Path, manifest: Value) {
        fs::create_dir_all(root).expect("plugin root");
        fs::write(
            root.join("plugin.json"),
            serde_json::to_string_pretty(&manifest).expect("manifest"),
        )
        .expect("write manifest");
    }

    #[test]
    fn plugin_toggle_consent_restore_and_audit() {
        let env = TestEnv::new("plugin");
        let plugin_root = env.paths.home().join("plugins").join("demo");
        write_plugin(
            &plugin_root,
            json!({
                "name": "demo",
                "version": "1.2.3",
                "description": "demo plugin",
                "permissions": ["filesystem.read", "network"],
                "mcpServers": {"demo": {"type": "stdio", "command": "echo"}}
            }),
        );
        fs::write(
            env.paths.user_config_path(),
            serde_json::to_string_pretty(&json!({
                "plugins": {"dirs": [plugin_root.to_string_lossy()]},
                "keepMe": {"x": 1}
            }))
            .expect("config"),
        )
        .expect("write config");

        let plugins = load_local_plugins(&env.paths).expect("plugins");
        assert_eq!(plugins.len(), 1);
        let plugin = &plugins[0];
        assert_eq!(plugin.id, "demo@inline");
        assert!(plugin.enabled);
        assert_eq!(
            plugin.permissions,
            vec!["filesystem.read", "network", "process"]
        );
        assert!(!plugin.consent_granted);

        let mutation =
            set_plugin_enabled(&env.paths, plugin, true, false).expect("consent required");
        assert_eq!(
            mutation,
            PluginMutation::ConsentRequired {
                permissions: plugin.permissions.clone(),
                capabilities: plugin.capabilities.clone(),
            }
        );

        let mutation = set_plugin_enabled(&env.paths, plugin, true, true).expect("enabled");
        assert_eq!(mutation, PluginMutation::Applied);
        let consents = read_plugin_consents(env.paths.plugin_root());
        assert!(consent_covers(
            consents.get("demo@inline"),
            "1.2.3",
            &plugin.permissions,
            None
        ));
        let config = read_json_object_strict(&env.paths.user_config_path()).expect("config");
        assert_eq!(
            config["plugins"]["enabledPlugins"]["demo@inline"],
            json!(true)
        );
        assert_eq!(config["keepMe"]["x"], json!(1));

        set_plugin_enabled(&env.paths, plugin, false, false).expect("disabled");
        let config = read_json_object_strict(&env.paths.user_config_path()).expect("config");
        assert_eq!(
            config["plugins"]["enabledPlugins"]["demo@inline"],
            json!(false)
        );

        let builtin = PluginRecord {
            id: "official@nibi-official".to_owned(),
            name: "official".to_owned(),
            title: "official".to_owned(),
            description: String::new(),
            version: "1.0.0".to_owned(),
            marketplace: OFFICIAL_MARKETPLACE.to_owned(),
            category: "official".to_owned(),
            source: "official".to_owned(),
            trust: "official".to_owned(),
            enabled: true,
            installed: false,
            builtin: true,
            suppressed: false,
            restorable: false,
            conflicting: false,
            root_path: None,
            permissions: Vec::new(),
            capabilities: Vec::new(),
            consent_granted: false,
            sensitive_capabilities: Vec::new(),
            capability_consent_granted: false,
            package_hash: None,
            paid: false,
            revoked_action: None,
            revoked_reason: None,
            runtime_entry: None,
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            subagents: Vec::new(),
        };
        uninstall_plugin(&env.paths, &builtin, false).expect("uninstall");
        let config = read_json_object_strict(&env.paths.user_config_path()).expect("config");
        assert_eq!(
            config["plugins"]["suppressedBuiltins"],
            json!(["official@nibi-official"])
        );
        let plugins = load_plugins(&env.paths, &[]).expect("plugins after uninstall");
        let suppressed = plugins
            .iter()
            .find(|plugin| plugin.id == "official@nibi-official")
            .expect("suppressed record");
        assert!(suppressed.suppressed);
        restore_builtin_plugin(&env.paths, suppressed).expect("restore");
        let config = read_json_object_strict(&env.paths.user_config_path()).expect("config");
        assert_eq!(config["plugins"]["suppressedBuiltins"], json!([]));
        let audit = read_plugin_audit(env.paths.plugin_root(), 20);
        assert!(
            audit
                .iter()
                .any(|event| event.event_type == "plugin_restored")
        );
        assert!(
            audit
                .iter()
                .any(|event| event.event_type == "plugin_uninstalled")
        );
    }

    #[test]
    fn local_marketplace_add_refresh_install_and_remove() {
        let env = TestEnv::new("market");
        let market_dir = env.paths.workspace().join("local-market");
        let plugin_src = market_dir.join("plugins").join("hello");
        write_plugin(
            &plugin_src,
            json!({
                "name": "hello",
                "version": "0.5.0",
                "description": "hello market plugin",
                "permissions": ["network"]
            }),
        );
        fs::create_dir_all(&market_dir).expect("market dir");
        fs::write(
            market_dir.join("marketplace.json"),
            serde_json::to_string_pretty(&json!({
                "name": "local-test",
                "description": "local test market",
                "plugins": [
                    {"name": "hello", "source": "./plugins/hello", "version": "0.5.0", "description": "hello"}
                ]
            }))
            .expect("manifest"),
        )
        .expect("write manifest");

        let source = market_dir.to_string_lossy().into_owned();
        add_marketplace(&env.paths, "local-test", &source).expect("add market");
        let (markets, entries) = load_marketplace_state(&env.paths, &BTreeSet::new());
        let market = markets
            .iter()
            .find(|market| market.id == "local-test")
            .expect("market");
        assert!(market.refreshable);
        assert_eq!(market.plugin_count, 1);
        assert!(
            entries
                .iter()
                .any(|entry| entry.name == "hello" && entry.installable)
        );

        let mutation = install_marketplace_plugin(&env.paths, "local-test", "hello", false)
            .expect("consent required");
        assert!(matches!(mutation, PluginMutation::ConsentRequired { .. }));
        let mutation =
            install_marketplace_plugin(&env.paths, "local-test", "hello", true).expect("installed");
        assert_eq!(mutation, PluginMutation::Applied);
        let installed = read_installed_records(&env.paths);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].name, "hello");
        assert_eq!(installed[0].marketplace, "local-test");
        let cache_root = env.paths.plugin_root().join("cache");
        assert!(path_is_inside(
            &cache_root,
            Path::new(&installed[0].install_path)
        ));
        assert!(
            Path::new(&installed[0].install_path)
                .join("plugin.json")
                .is_file()
        );

        let plugins = load_local_plugins(&env.paths).expect("plugins");
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.id == "hello@local-test")
            .expect("installed plugin record");
        assert!(plugin.installed);
        assert!(plugin.enabled);
        assert!(plugin.consent_granted);
        let installed_ids = BTreeSet::from(["hello@local-test".to_owned()]);
        let (_, entries) = load_marketplace_state(&env.paths, &installed_ids);
        let installed_entry = entries
            .iter()
            .find(|entry| entry.name == "hello")
            .expect("market entry");
        assert!(installed_entry.installed);
        assert_eq!(installed_entry.installed_version.as_deref(), Some("0.5.0"));

        write_plugin(
            &plugin_src,
            json!({
                "name": "hello",
                "version": "0.6.0",
                "description": "hello market plugin",
                "permissions": ["network"]
            }),
        );
        fs::write(
            market_dir.join("marketplace.json"),
            serde_json::to_string_pretty(&json!({
                "name": "local-test",
                "description": "local test market",
                "plugins": [
                    {"name": "hello", "source": "./plugins/hello", "version": "0.6.0", "description": "hello"}
                ]
            }))
            .expect("manifest"),
        )
        .expect("write manifest");
        refresh_marketplace(&env.paths, "local-test").expect("refresh updated");
        let mutation = install_marketplace_plugin(&env.paths, "local-test", "hello", false)
            .expect("new version consent required");
        assert!(matches!(mutation, PluginMutation::ConsentRequired { .. }));
        install_marketplace_plugin(&env.paths, "local-test", "hello", true).expect("updated");
        let installed = read_installed_records(&env.paths);
        assert_eq!(installed[0].version, "0.6.0");
        assert!(Path::new(&installed[0].install_path).ends_with("0.6.0"));
        let (_, entries) = load_marketplace_state(&env.paths, &installed_ids);
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.name == "hello")
                .and_then(|entry| entry.installed_version.as_deref()),
            Some("0.6.0")
        );
        remove_marketplace(&env.paths, "local-test").expect("remove");
        let (markets, _) = load_marketplace_state(&env.paths, &BTreeSet::new());
        assert!(!markets.iter().any(|market| market.id == "local-test"));
        assert!(remove_marketplace(&env.paths, OFFICIAL_MARKETPLACE).is_err());
    }

    #[test]
    fn mcp_crud_validates_and_preserves_config() {
        let env = TestEnv::new("mcp");
        fs::write(
            env.paths.user_config_path(),
            serde_json::to_string_pretty(&json!({"provider": {"keep": true}})).expect("config"),
        )
        .expect("write config");

        upsert_mcp_server(
            &env.paths,
            ExtensionScope::User,
            None,
            "alpha",
            &json!({"type": "stdio", "command": "npx", "args": ["-y", "alpha-mcp"], "env": {"A": "1"}}),
        )
        .expect("upsert");
        assert!(
            upsert_mcp_server(
                &env.paths,
                ExtensionScope::User,
                None,
                "bad",
                &json!({"type": "http", "url": "ftp://example.com"}),
            )
            .is_err()
        );
        let records = load_mcp_servers(&env.paths).expect("mcp");
        assert_eq!(records.len(), 1);
        assert!(records[0].enabled);
        set_mcp_enabled(&env.paths, ExtensionScope::User, "alpha", false).expect("disable");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        assert!(!records[0].enabled);
        assert_eq!(records[0].config["enabled"], json!(false));

        upsert_mcp_server(
            &env.paths,
            ExtensionScope::User,
            Some("alpha"),
            "beta",
            &json!({"type": "http", "url": "https://example.com/mcp", "oauth": {}}),
        )
        .expect("rename + update");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].name, "beta");
        delete_mcp_server(&env.paths, ExtensionScope::User, "beta").expect("delete");
        assert!(load_mcp_servers(&env.paths).expect("mcp").is_empty());
        let config = read_json_object_strict(&env.paths.user_config_path()).expect("config");
        assert_eq!(config["provider"]["keep"], json!(true));
    }

    #[test]
    fn skills_commands_subagents_crud_and_config_overrides() {
        let env = TestEnv::new("crud");

        upsert_skill(
            &env.paths,
            ExtensionScope::User,
            None,
            "Demo Skill",
            "skill description",
            "skill body",
        )
        .expect("create skill");
        let skills = load_skills(&env.paths).expect("skills");
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "Demo Skill");
        assert!(skills[0].enabled);
        set_skill_enabled(&env.paths, &skills[0].path, false).expect("disable skill");
        assert!(!load_skills(&env.paths).expect("skills")[0].enabled);
        upsert_skill(
            &env.paths,
            ExtensionScope::User,
            Some(&skills[0].path),
            "Demo Skill",
            "updated",
            "updated body",
        )
        .expect("update skill");
        let skills = load_skills(&env.paths).expect("skills");
        assert_eq!(skills[0].description, "updated");
        delete_skill(&env.paths, &skills[0].path).expect("delete skill");
        assert!(load_skills(&env.paths).expect("skills").is_empty());

        upsert_command(
            &env.paths,
            ExtensionScope::Workspace,
            None,
            "/review",
            "review code",
            "<file>",
            "Review this: $ARGUMENTS",
        )
        .expect("create command");
        let commands = load_commands(&env.paths).expect("commands");
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "/review");
        assert_eq!(commands[0].argument_hint, "<file>");
        set_command_enabled(&env.paths, &commands[0].path, false).expect("disable command");
        assert!(!load_commands(&env.paths).expect("commands")[0].enabled);
        upsert_command(
            &env.paths,
            ExtensionScope::Workspace,
            Some(&commands[0].path),
            "/review-two",
            "review two",
            "",
            "Prompt",
        )
        .expect("rename command");
        let commands = load_commands(&env.paths).expect("commands");
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "/review-two");
        delete_command(&env.paths, &commands[0].path).expect("delete command");
        assert!(load_commands(&env.paths).expect("commands").is_empty());

        upsert_subagent(
            &env.paths,
            ExtensionScope::User,
            None,
            "helper-agent",
            "helps",
            "You help.",
        )
        .expect("create subagent");
        let agents = load_subagents(&env.paths).expect("agents");
        assert_eq!(agents.len(), 1);
        assert!(agents[0].enabled);
        assert_eq!(agents[0].id, "user:user:helper-agent");
        set_subagent_enabled(&env.paths, ExtensionScope::User, "helper-agent", false)
            .expect("disable subagent");
        assert!(!load_subagents(&env.paths).expect("agents")[0].enabled);
        upsert_subagent(
            &env.paths,
            ExtensionScope::User,
            Some(&agents[0].path),
            "helper-agent",
            "updated",
            "Updated prompt.",
        )
        .expect("update subagent");
        delete_subagent(&env.paths, &agents[0].path).expect("delete subagent");
        assert!(load_subagents(&env.paths).expect("agents").is_empty());
        assert!(
            upsert_subagent(&env.paths, ExtensionScope::User, None, "Explore", "x", "y").is_err()
        );
    }

    #[test]
    fn hooks_memory_personalization_and_output_styles_crud() {
        let env = TestEnv::new("misc");
        upsert_hook(
            &env.paths,
            ExtensionScope::User,
            None,
            "PreToolUse",
            "Bash",
            "process",
            "echo hook",
            true,
        )
        .expect("add hook");
        let hooks = load_hooks_from_config(&env.paths.user_config_path(), ExtensionScope::User)
            .expect("hooks");
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].command, "echo hook");
        assert!(hooks[0].enabled);
        let hook_id = hooks[0].id.clone();
        set_hook_enabled(&env.paths, ExtensionScope::User, &hook_id, false).expect("toggle hook");
        let hooks = load_hooks_from_config(&env.paths.user_config_path(), ExtensionScope::User)
            .expect("hooks");
        assert!(!hooks[0].enabled);
        upsert_hook(
            &env.paths,
            ExtensionScope::User,
            Some(&hook_id),
            "PreToolUse",
            "Bash",
            "process",
            "echo updated",
            true,
        )
        .expect("edit hook");
        let hooks = load_hooks_from_config(&env.paths.user_config_path(), ExtensionScope::User)
            .expect("hooks");
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].command, "echo updated");
        delete_hook(&env.paths, ExtensionScope::User, &hooks[0].id).expect("delete hook");
        assert!(
            load_hooks_from_config(&env.paths.user_config_path(), ExtensionScope::User)
                .expect("hooks")
                .is_empty()
        );

        save_user_memory(&env.paths, "user memory").expect("user memory");
        upsert_project_memory(&env.paths, "proj-abc", None, "MEMORY.md", "project memory")
            .expect("project memory");
        let memory = load_memory_files(&env.paths).expect("memory");
        assert_eq!(memory.len(), 2);
        assert!(memory.iter().any(|file| file.content == "project memory"));
        delete_project_memory(&env.paths, "proj-abc", "MEMORY.md").expect("delete memory");
        assert_eq!(load_memory_files(&env.paths).expect("memory").len(), 1);

        save_personalization(&env.paths, "agents rules").expect("agents md");
        let (content, exists) = load_personalization(&env.paths).expect("load agents");
        assert!(exists);
        assert_eq!(content, "agents rules");
        assert!(
            save_personalization(&env.paths, &"x".repeat(PERSONALIZATION_MAX_BYTES + 1)).is_err()
        );

        upsert_output_style(&env.paths, None, "Concise", "short answers", "Be concise.")
            .expect("add style");
        let styles = load_output_styles(&env.paths).expect("styles");
        let custom = styles
            .iter()
            .find(|style| !style.is_builtin)
            .expect("custom style");
        assert_eq!(custom.name, "Concise");
        assert!(!custom.active);
        set_active_output_style(&env.paths, &custom.id).expect("activate style");
        let styles = load_output_styles(&env.paths).expect("styles");
        assert!(
            styles
                .iter()
                .any(|style| style.id == custom.id && style.active)
        );
        upsert_output_style(
            &env.paths,
            Some(&custom.id),
            "Concise",
            "updated description",
            "Be very concise.",
        )
        .expect("update style");
        assert_eq!(
            load_output_styles(&env.paths)
                .expect("styles")
                .iter()
                .find(|style| !style.is_builtin)
                .expect("custom")
                .description,
            "updated description"
        );
        delete_output_style(&env.paths, &custom.id).expect("delete style");
        assert!(
            !load_output_styles(&env.paths)
                .expect("styles")
                .iter()
                .any(|style| !style.is_builtin)
        );
    }
    #[test]
    fn marketplace_install_binds_package_hash_and_content_change_requires_consent() {
        let env = TestEnv::new("hash");
        let market_dir = env.paths.workspace().join("hash-market");
        let plugin_src = market_dir.join("plugins").join("hashy");
        write_plugin(
            &plugin_src,
            json!({
                "name": "hashy",
                "version": "1.0.0",
                "description": "hash plugin",
                "permissions": ["network"]
            }),
        );
        fs::create_dir_all(&market_dir).expect("market dir");
        fs::write(
            market_dir.join("marketplace.json"),
            serde_json::to_string_pretty(&json!({
                "name": "hash-market",
                "plugins": [{"name": "hashy", "source": "./plugins/hashy", "version": "1.0.0"}]
            }))
            .expect("manifest"),
        )
        .expect("write manifest");
        let source = market_dir.to_string_lossy().into_owned();
        add_marketplace(&env.paths, "hash-market", &source).expect("add market");
        let mutation =
            install_marketplace_plugin(&env.paths, "hash-market", "hashy", true).expect("install");
        assert_eq!(mutation, PluginMutation::Applied);
        let installed = read_installed_records(&env.paths);
        let first_hash = installed[0].package_hash.clone().expect("package hash");
        assert!(valid_package_hash(&first_hash));
        let consents = read_plugin_consents(env.paths.plugin_root());
        assert_eq!(
            consents
                .get("hashy@hash-market")
                .and_then(|value| value.get("packageHash"))
                .and_then(Value::as_str),
            Some(first_hash.as_str())
        );
        let plugins = load_local_plugins(&env.paths).expect("plugins");
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.id == "hashy@hash-market")
            .expect("plugin");
        assert_eq!(plugin.package_hash.as_deref(), Some(first_hash.as_str()));
        assert!(plugin.consent_granted);

        // 同版本内容变化：同意绑定旧包 hash，必须重新确认并刷新记录。
        fs::write(plugin_src.join("extra.txt"), "changed").expect("change content");
        let mutation = install_marketplace_plugin(&env.paths, "hash-market", "hashy", false)
            .expect("consent required");
        assert!(matches!(mutation, PluginMutation::ConsentRequired { .. }));
        install_marketplace_plugin(&env.paths, "hash-market", "hashy", true).expect("reinstall");
        let installed = read_installed_records(&env.paths);
        let second_hash = installed[0].package_hash.clone().expect("new hash");
        assert_ne!(first_hash, second_hash);
        let consents = read_plugin_consents(env.paths.plugin_root());
        assert_eq!(
            consents
                .get("hashy@hash-market")
                .and_then(|value| value.get("packageHash"))
                .and_then(Value::as_str),
            Some(second_hash.as_str())
        );
    }

    #[test]
    fn sensitive_capability_grants_and_security_gate_wiring() {
        let env = TestEnv::new("grants");
        let plugin_root = env.paths.home().join("plugins").join("runtime-demo");
        write_plugin(
            &plugin_root,
            json!({
                "name": "runtime-demo",
                "version": "2.0.0",
                "permissions": ["filesystem.read"],
                "capabilities": ["nibi.sessions.read", "nibi.settings.own"],
                "runtime": {"apiVersion": "1", "entry": "index.js"}
            }),
        );
        fs::write(
            plugin_root.join("index.js"),
            "export function activate() {}",
        )
        .expect("entry");
        fs::write(
            env.paths.user_config_path(),
            serde_json::to_string_pretty(&json!({
                "plugins": {"dirs": [plugin_root.to_string_lossy()]}
            }))
            .expect("config"),
        )
        .expect("write config");
        let plugins = load_local_plugins(&env.paths).expect("plugins");
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.id == "runtime-demo@inline")
            .expect("plugin");
        assert_eq!(plugin.sensitive_capabilities, vec!["nibi.sessions.read"]);
        assert!(!plugin.capability_consent_granted);
        assert_eq!(plugin.runtime_entry.as_deref(), Some("index.js"));
        assert!(plugin.permissions.contains(&"code".to_owned()));
        // 敏感能力未授权：即使配置默认启用，发现层也按停用呈现。
        assert!(!plugin.enabled);

        let mutation = set_plugin_enabled(&env.paths, plugin, true, false).expect("consent");
        match mutation {
            PluginMutation::ConsentRequired {
                permissions,
                capabilities,
            } => {
                assert!(permissions.contains(&"filesystem.read".to_owned()));
                assert_eq!(capabilities, vec!["nibi.sessions.read"]);
            }
            other => panic!("unexpected mutation: {other:?}"),
        }
        set_plugin_enabled(&env.paths, plugin, true, true).expect("accept");
        let plugins = load_local_plugins(&env.paths).expect("plugins");
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.id == "runtime-demo@inline")
            .expect("plugin");
        assert!(plugin.capability_consent_granted);
        assert!(plugin.enabled);
        let grants = crate::plugin_runtime::read_plugin_grants(env.paths.plugin_root());
        assert!(crate::plugin_runtime::plugin_grants_cover(
            grants.plugins.get("runtime-demo@inline"),
            "2.0.0",
            &[crate::plugin_runtime::CapabilityGrant::workspace(
                "nibi.sessions.read"
            )]
        ));

        assert!(
            revoke_plugin_capability_grants(&env.paths, "runtime-demo@inline").expect("revoke")
        );
        let plugins = load_local_plugins(&env.paths).expect("plugins");
        let plugin = plugins
            .iter()
            .find(|plugin| plugin.id == "runtime-demo@inline")
            .expect("plugin");
        assert!(!plugin.capability_consent_granted);
        assert!(!plugin.enabled);
        let audit = read_plugin_audit(env.paths.plugin_root(), 50);
        assert!(
            audit
                .iter()
                .any(|event| event.event_type == "grants_updated")
        );
        assert!(
            audit
                .iter()
                .any(|event| event.event_type == "grants_revoked")
        );

        // 手动构造 block 撤销记录：启用门禁在写配置前拒绝。
        let mut blocked = plugin.clone();
        blocked.revoked_action = Some("block".to_owned());
        blocked.revoked_reason = Some("security".to_owned());
        blocked.capability_consent_granted = true;
        let error = set_plugin_enabled(&env.paths, &blocked, true, true).expect_err("blocked");
        assert!(error.contains("已被撤销"), "unexpected error: {error}");
    }

    #[test]
    fn open_source_marketplace_installs_plugins_without_paid_license_gate() {
        let env = TestEnv::new("open-install");
        let market_dir = env.paths.workspace().join("community-market");
        let plugin_src = market_dir.join("plugins").join("pro");
        write_plugin(
            &plugin_src,
            json!({
                "name": "pro",
                "version": "1.0.0",
                "paid": true,
                "description": "community plugin"
            }),
        );
        fs::create_dir_all(&market_dir).expect("market dir");
        fs::write(
            market_dir.join("marketplace.json"),
            serde_json::to_string_pretty(&json!({
                "name": "community-market",
                "plugins": [{"name": "pro", "source": "./plugins/pro", "version": "1.0.0", "paid": true}]
            }))
            .expect("manifest"),
        )
        .expect("write manifest");
        let source = market_dir.to_string_lossy().into_owned();
        add_marketplace(&env.paths, "community-market", &source).expect("add market");
        let mutation = install_marketplace_plugin(&env.paths, "community-market", "pro", true)
            .expect("open-source build installs without paid license");
        assert_eq!(mutation, PluginMutation::Applied);
        let installed = read_installed_records(&env.paths);
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].name, "pro");
        assert_eq!(installed[0].marketplace, "community-market");
        assert!(
            installed[0]
                .package_hash
                .as_deref()
                .is_some_and(|h| h.starts_with("sha256:"))
        );
    }

    #[test]
    fn default_official_catalog_is_offline_and_custom_remote_source_supports_fallback() {
        use crate::http::{HttpRequest, HttpResponse, HttpTransport};
        use std::sync::Mutex;

        assert!(DEFAULT_PLUGIN_CATALOG_URL.is_none());

        const CUSTOM_PRIMARY_URL: &str = "https://plugins.example.org/catalog/marketplace.json";
        const CUSTOM_FALLBACK_URL: &str = "https://mirror.example.org/catalog/marketplace.json";

        struct ScriptedCatalogTransport {
            seen: Mutex<Vec<String>>,
            fallback_ok: bool,
        }

        impl HttpTransport for ScriptedCatalogTransport {
            fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
                self.seen.lock().unwrap().push(request.url.clone());
                if request.url == CUSTOM_PRIMARY_URL {
                    return Ok(HttpResponse {
                        status: 404,
                        headers: Vec::new(),
                        body: b"not found".to_vec(),
                    });
                }
                if self.fallback_ok && request.url == CUSTOM_FALLBACK_URL {
                    let body = serde_json::to_vec(&json!({
                        "name": "custom-source",
                        "plugins": [{
                            "name": "demo-catalog-plugin",
                            "version": "1.2.3",
                            "description": "from custom fallback mirror"
                        }]
                    }))
                    .unwrap();
                    return Ok(HttpResponse {
                        status: 200,
                        headers: Vec::new(),
                        body,
                    });
                }
                Err("offline".to_owned())
            }
        }

        // 默认官方市场不发起任何远程目录请求，离线安全返回。
        let official_env = TestEnv::new("catalog-default-offline");
        let official_transport = ScriptedCatalogTransport {
            seen: Mutex::new(Vec::new()),
            fallback_ok: true,
        };
        refresh_marketplace_with_transport(
            &official_env.paths,
            OFFICIAL_MARKETPLACE,
            &official_transport,
        )
        .expect("default official marketplace stays offline");
        assert!(official_transport.seen.lock().unwrap().is_empty());

        // 用户自定义 HTTPS 目录源支持主地址 404 回退到备用地址。
        let env = TestEnv::new("catalog-custom-fallback");
        write_known_marketplace_records(
            &env.paths,
            &[json!({
                "id": "custom-source",
                "name": "custom-source",
                "source": {
                    "source": "url",
                    "url": CUSTOM_PRIMARY_URL,
                    "fallbackUrls": [CUSTOM_FALLBACK_URL],
                },
                "pluginCount": 0,
            })],
        )
        .expect("seed custom remote marketplace");
        let fallback_transport = ScriptedCatalogTransport {
            seen: Mutex::new(Vec::new()),
            fallback_ok: true,
        };
        refresh_marketplace_with_transport(&env.paths, "custom-source", &fallback_transport)
            .expect("custom fallback succeeds");
        let seen = fallback_transport.seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            vec![
                CUSTOM_PRIMARY_URL.to_owned(),
                CUSTOM_FALLBACK_URL.to_owned()
            ]
        );
        let snap = load_snapshot(&env.paths, &[]).expect("snapshot");
        assert!(
            snap.marketplace_plugins
                .iter()
                .any(|p| p.name == "demo-catalog-plugin")
        );

        // 全部失败/离线时优雅降级不报错崩溃，保留本地快照或空列表。
        let offline_env = TestEnv::new("catalog-offline");
        write_known_marketplace_records(
            &offline_env.paths,
            &[json!({
                "id": "custom-source",
                "name": "custom-source",
                "source": {
                    "source": "url",
                    "url": CUSTOM_PRIMARY_URL,
                    "fallbackUrls": [CUSTOM_FALLBACK_URL],
                },
                "pluginCount": 0,
            })],
        )
        .expect("seed offline custom marketplace");
        let offline_transport = ScriptedCatalogTransport {
            seen: Mutex::new(Vec::new()),
            fallback_ok: false,
        };
        refresh_marketplace_with_transport(&offline_env.paths, "custom-source", &offline_transport)
            .expect("offline degrades gracefully");
        let empty_snap = load_snapshot(&offline_env.paths, &[]).expect("empty snapshot");
        assert!(empty_snap.marketplace_plugins.is_empty());
    }

    #[test]
    fn workspace_mcp_trust_decide_revoke_changed_and_corrupt_fail_closed() {
        let env = TestEnv::new("mcptrust");
        let workspace_config = env.paths.workspace_config_path();
        fs::create_dir_all(workspace_config.parent().unwrap()).expect("ws .nibi");
        fs::write(
            &workspace_config,
            serde_json::to_string_pretty(&json!({
                "mcp": {"servers": {
                    "alpha": {"type": "stdio", "command": "npx", "args": ["-y", "alpha"], "env": {"TOKEN": "secret"}}
                }}
            }))
            .expect("config"),
        )
        .expect("write config");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        let record = records.first().expect("workspace record");
        assert_eq!(record.scope, ExtensionScope::Workspace);
        let trust = record.trust.clone().expect("trust state");
        assert!(trust.reviewable);
        assert!(!trust.trusted);
        assert!(!trust.declaration_changed);
        assert!(trust.display.contains("alpha"));
        assert!(!trust.display.contains("secret"));

        decide_workspace_mcp_trust(&env.paths, "alpha", &trust.declaration_digest, true)
            .expect("trust");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        let trust = records[0].trust.clone().expect("trust");
        assert!(trust.trusted);
        assert!(!trust.declaration_changed);

        // 执行字段变化：旧授权立即失效，用旧摘要决策被拒绝。
        fs::write(
            &workspace_config,
            serde_json::to_string_pretty(&json!({
                "mcp": {"servers": {
                    "alpha": {"type": "stdio", "command": "npx", "args": ["-y", "alpha-v2"]}
                }}
            }))
            .expect("config"),
        )
        .expect("write config");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        let trust = records[0].trust.clone().expect("trust");
        assert!(!trust.trusted);
        assert!(trust.declaration_changed);
        assert!(
            decide_workspace_mcp_trust(&env.paths, "alpha", &trust.declaration_digest, true)
                .is_ok()
        );

        // 撤销信任后回到未信任；存储损坏时拒绝写入并保留原字节。
        let latest = load_mcp_servers(&env.paths).expect("mcp")[0]
            .trust
            .clone()
            .expect("trust");
        decide_workspace_mcp_trust(&env.paths, "alpha", &latest.declaration_digest, false)
            .expect("revoke");
        let trust = load_mcp_servers(&env.paths).expect("mcp")[0]
            .trust
            .clone()
            .expect("trust");
        assert!(!trust.trusted);
        // 旧的摘要记录仍留在存储里（与 Node 同口径）：读取结论仍是「声明已变化」。
        assert!(trust.declaration_changed);

        let store_path = env.paths.trust_store_path();
        fs::create_dir_all(store_path.parent().unwrap()).expect("security dir");
        fs::write(&store_path, b"{broken").expect("corrupt");
        let records = load_mcp_servers(&env.paths).expect("mcp");
        let trust = records[0].trust.clone().expect("trust");
        assert!(trust.store_corrupt);
        assert!(
            decide_workspace_mcp_trust(&env.paths, "alpha", &trust.declaration_digest, true)
                .is_err()
        );
        assert_eq!(fs::read(&store_path).expect("read"), b"{broken");
    }

    #[test]
    fn runtime_entry_stays_inside_plugin_root() {
        let env = TestEnv::new("entry");
        let root = env.paths.workspace().join("plugin");
        fs::create_dir_all(&root).expect("root");
        fs::write(root.join("index.js"), "").expect("entry");
        assert_eq!(
            safe_runtime_entry(&root, Some("index.js")).as_deref(),
            Some("index.js")
        );
        for bad in ["../index.js", "/etc/passwd", "C:\\evil.js", "missing.js"] {
            assert!(
                safe_runtime_entry(&root, Some(bad)).is_none(),
                "bad entry: {bad}"
            );
        }
        let manifest = json!({
            "name": "demo",
            "version": "1.0.0",
            "runtime": {"apiVersion": "1", "entry": "index.js"}
        });
        write_plugin(&root, manifest);
        let info = read_manifest_in_root(&root).expect("manifest");
        assert_eq!(info.runtime_entry.as_deref(), Some("index.js"));
        assert!(required_permissions(&info, "local").contains(&"code".to_owned()));
    }
}
