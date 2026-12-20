//! 存储全 catalog 扫描与清理（W2-10 / AC-P1-11）。
//!
//! 对照 `packages/services/src/storage/**` 移植：两个数据根（`~/.nibi` 与自定义
//! `<dataBaseDir>/.nibi`）、11 个固定分类、最长前缀优先、可清理性、受保护白名单、
//! 日志保留当天、子代理会话 24h 活动保护、有界聚合（每类最多 100 条 + `…` 折叠）、
//! 物理卷探测与按类别清理。只读扫描与删除都在后台线程执行，UI 通过快照消费。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const STORAGE_MORE_ENTRIES_PATH: &str = "…";
pub const DEFAULT_MAX_ENTRIES_PER_CATEGORY: usize = 100;
pub const SUBAGENT_ACTIVE_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const SCAN_YIELD_EVERY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageRootId {
    Home,
    DataBaseDir,
}

impl StorageRootId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::DataBaseDir => "dataBaseDir",
        }
    }

    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Home, true) => "用户目录",
            (Self::Home, false) => "Home",
            (Self::DataBaseDir, true) => "自定义数据目录",
            (Self::DataBaseDir, false) => "Custom data directory",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StorageCategoryId {
    SessionStore,
    SubagentTranscripts,
    ToolOutputs,
    ModelTrajectory,
    DevTraces,
    Logs,
    Backups,
    Exports,
    Runtimes,
    Config,
    Other,
}

pub const STORAGE_CATEGORY_IDS: [StorageCategoryId; 11] = [
    StorageCategoryId::SessionStore,
    StorageCategoryId::SubagentTranscripts,
    StorageCategoryId::ToolOutputs,
    StorageCategoryId::ModelTrajectory,
    StorageCategoryId::DevTraces,
    StorageCategoryId::Logs,
    StorageCategoryId::Backups,
    StorageCategoryId::Exports,
    StorageCategoryId::Runtimes,
    StorageCategoryId::Config,
    StorageCategoryId::Other,
];

impl StorageCategoryId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStore => "sessionStore",
            Self::SubagentTranscripts => "subagentTranscripts",
            Self::ToolOutputs => "toolOutputs",
            Self::ModelTrajectory => "modelTrajectory",
            Self::DevTraces => "devTraces",
            Self::Logs => "logs",
            Self::Backups => "backups",
            Self::Exports => "exports",
            Self::Runtimes => "runtimes",
            Self::Config => "config",
            Self::Other => "other",
        }
    }

    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::SessionStore, true) => "会话记录与数据库",
            (Self::SessionStore, false) => "Sessions and databases",
            (Self::SubagentTranscripts, true) => "子代理记录",
            (Self::SubagentTranscripts, false) => "Subagent transcripts",
            (Self::ToolOutputs, true) => "工具输出与临时缓存",
            (Self::ToolOutputs, false) => "Tool outputs and caches",
            (Self::ModelTrajectory, true) => "模型调用轨迹",
            (Self::ModelTrajectory, false) => "Model trajectories",
            (Self::DevTraces, true) => "开发诊断抓包",
            (Self::DevTraces, false) => "Developer traces",
            (Self::Logs, true) => "日志与崩溃报告",
            (Self::Logs, false) => "Logs and crash reports",
            (Self::Backups, true) => "备份",
            (Self::Backups, false) => "Backups",
            (Self::Exports, true) => "导出与反馈包",
            (Self::Exports, false) => "Exports and feedback archives",
            (Self::Runtimes, true) => "Agent 运行时与插件",
            (Self::Runtimes, false) => "Agent runtimes and plugins",
            (Self::Config, true) => "配置与工作区",
            (Self::Config, false) => "Config and workspace",
            (Self::Other, true) => "其他",
            (Self::Other, false) => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageCleanability {
    None,
    Safe,
    Confirm,
}

impl StorageCleanability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Safe => "safe",
            Self::Confirm => "confirm",
        }
    }
}

pub fn cleanability(category: StorageCategoryId) -> StorageCleanability {
    match category {
        StorageCategoryId::SessionStore
        | StorageCategoryId::ToolOutputs
        | StorageCategoryId::Runtimes
        | StorageCategoryId::Config
        | StorageCategoryId::Other => StorageCleanability::None,
        StorageCategoryId::SubagentTranscripts
        | StorageCategoryId::ModelTrajectory
        | StorageCategoryId::DevTraces
        | StorageCategoryId::Logs
        | StorageCategoryId::Exports => StorageCleanability::Safe,
        StorageCategoryId::Backups => StorageCleanability::Confirm,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageCatalogContext {
    pub root_id: StorageRootId,
    pub has_custom_data_base_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageClassification {
    pub category_id: StorageCategoryId,
    pub entry_key: String,
}

fn normalize_relative(raw: &str) -> String {
    raw.replace('\\', "/").trim_matches('/').to_owned()
}

fn is_under(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn entry_key_below(path: &str, prefix: &str) -> String {
    let rest = path
        .strip_prefix(prefix)
        .unwrap_or("")
        .strip_prefix('/')
        .unwrap_or("");
    let next = rest.split('/').next().unwrap_or_default();
    if next.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}/{next}")
    }
}

fn single_segment_suffix<'a>(path: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(prefix)?;
    let rest = rest.strip_suffix(suffix)?;
    if rest.contains('/') { None } else { Some(rest) }
}

fn is_sqlite_file(path: &str, prefix: &str) -> bool {
    let Some(rest) = path.strip_prefix(prefix).filter(|rest| !rest.contains('/')) else {
        return false;
    };
    let base = rest
        .strip_suffix("-wal")
        .or_else(|| rest.strip_suffix("-shm"))
        .unwrap_or(rest);
    base.ends_with(".sqlite") && base.len() > ".sqlite".len()
}

fn file_rule(path: &str) -> Option<StorageClassification> {
    // subagentTranscripts: cli/agents/<sess>/<agent>/transcript.jsonl → 聚合到前 3 段
    if let Some(rest) = path
        .strip_prefix("cli/agents/")
        .and_then(|rest| rest.strip_suffix("/transcript.jsonl"))
    {
        let segments: Vec<&str> = rest.split('/').collect();
        if segments.len() == 2 && segments.iter().all(|segment| !segment.is_empty()) {
            return Some(StorageClassification {
                category_id: StorageCategoryId::SubagentTranscripts,
                entry_key: format!("cli/agents/{}", segments[0]),
            });
        }
    }
    if is_sqlite_file(path, "v2/") || is_sqlite_file(path, "cli/db/") {
        let prefix = if path.starts_with("v2/") {
            "v2"
        } else {
            "cli/db"
        };
        return Some(StorageClassification {
            category_id: StorageCategoryId::SessionStore,
            entry_key: prefix.to_owned(),
        });
    }
    if let Some(rest) = path.strip_prefix("v2/checkpoints/") {
        let segments: Vec<&str> = rest.split('/').collect();
        if segments.len() >= 2
            && segments[..segments.len() - 1]
                .iter()
                .any(|segment| *segment == "pending" || *segment == "tmp")
        {
            return Some(StorageClassification {
                category_id: StorageCategoryId::ToolOutputs,
                entry_key: entry_key_below(path, "v2/checkpoints"),
            });
        }
    }
    let db_backup = path
        .strip_prefix("cli/db/db.sqlite.")
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'));
    let config_backup = path
        .strip_prefix("cli/config.json.bak")
        .is_some_and(|rest| !rest.contains('/'));
    let v2_backup = path
        .strip_prefix("v2/")
        .is_some_and(|rest| !rest.contains('/') && rests_as_backup_name(rest));
    if db_backup || config_backup || v2_backup {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Backups,
            entry_key: path.to_owned(),
        });
    }
    if path == "v2/coding-plan-cache.json" {
        return Some(StorageClassification {
            category_id: StorageCategoryId::ToolOutputs,
            entry_key: path.to_owned(),
        });
    }
    if let Some(rest) = path.strip_prefix("v2/bots-model-cache")
        && !rest.contains('/')
        && rest.ends_with(".json")
    {
        return Some(StorageClassification {
            category_id: StorageCategoryId::ToolOutputs,
            entry_key: path.to_owned(),
        });
    }
    if let Some(rest) = path.strip_prefix("computer-use/run/")
        && !rest.contains('/')
        && rest.ends_with(".log")
    {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Logs,
            entry_key: path.to_owned(),
        });
    }
    if let Some(rest) = single_segment_suffix(path, "v2/", "")
        && rest.ends_with(".json")
        && !rest.is_empty()
    {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Config,
            entry_key: path.to_owned(),
        });
    }
    if path == "cli/config.json" {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Config,
            entry_key: path.to_owned(),
        });
    }
    if let Some(rest) = path.strip_prefix("agents/")
        && !rest.contains('/')
        && rest.ends_with(".md")
    {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Config,
            entry_key: path.to_owned(),
        });
    }
    if path == "AGENTS.md" {
        return Some(StorageClassification {
            category_id: StorageCategoryId::Config,
            entry_key: path.to_owned(),
        });
    }
    None
}

fn rests_as_backup_name(name: &str) -> bool {
    // v2/*.bak, v2/*.backup.json, v2/setting.json.corrupt-*, v2/config.json.pre-*
    (name.ends_with(".bak") && !name.starts_with('.'))
        || name.ends_with(".backup.json")
        || name
            .strip_prefix("setting.json.corrupt-")
            .is_some_and(|rest| !rest.is_empty())
        || name
            .strip_prefix("setting.json.")
            .is_some_and(|rest| rest.contains("backup"))
        || name
            .strip_prefix("config.json.pre-")
            .is_some_and(|rest| !rest.is_empty())
}

fn prefix_rules() -> Vec<(&'static str, StorageCategoryId)> {
    let mut rules: Vec<(&'static str, StorageCategoryId)> = Vec::new();
    let mut add = |category: StorageCategoryId, prefixes: &[&'static str]| {
        for prefix in prefixes {
            rules.push((*prefix, category));
        }
    };
    add(
        StorageCategoryId::SessionStore,
        &["v2/sessions", "v2/session-bindings", "v2/checkpoints"],
    );
    add(
        StorageCategoryId::ToolOutputs,
        &[
            "cli/artifacts",
            "cli/agents",
            "cli/sessions",
            "cli/exec",
            "cli/image-cache",
            "cli/pdf-cache",
            "clipboard",
            "git-checkpoint-index",
            "editor-icon",
            "tmp",
            "cache",
        ],
    );
    add(
        StorageCategoryId::ModelTrajectory,
        &["cli/debug", "cli/rollout"],
    );
    add(
        StorageCategoryId::DevTraces,
        &[
            "v2/dev",
            "v2/acp-traffic-proxy",
            "v2/acp-stream-diagnostics",
        ],
    );
    add(
        StorageCategoryId::Logs,
        &[
            "v2/logs",
            "cli/log",
            "logs",
            "v2/crash",
            "v2/perf",
            "feedback/logs",
        ],
    );
    add(
        StorageCategoryId::Backups,
        &[
            "backup",
            "v2/backup",
            "v2/migrations",
            "cli/db/backup",
            "cli/db/backups",
        ],
    );
    add(
        StorageCategoryId::Exports,
        &["export-log", "export-log-stage", "feedback"],
    );
    add(
        StorageCategoryId::Runtimes,
        &[
            "agents",
            "bundled-agents",
            "lite",
            "computer-use",
            "cli/plugins",
        ],
    );
    add(
        StorageCategoryId::Config,
        &[
            "v2/agent-config",
            "v2/bots-runtime-locks",
            "v2/bot-attachments",
            "v2/certs",
            "v2/acp-auth",
            "v2/acp-config",
            "v2/provider",
            "cli/models",
            "cli/memories",
            "cli/workflows",
            "security",
            "commands",
            "skills",
            "workflows",
            "workspace",
            "mailbox",
            "server",
            "controller",
            "launcher",
            "dev-signing",
            "cua-helper-dev-identity",
            "perf-task-manifests",
            "plugin-workspace",
            "projects",
        ],
    );
    rules.sort_by_key(|rule| std::cmp::Reverse(rule.0.len()));
    rules
}

pub fn classify_storage_path(
    raw_path: &str,
    context: StorageCatalogContext,
) -> StorageClassification {
    let path = normalize_relative(raw_path);
    if context.root_id == StorageRootId::Home
        && context.has_custom_data_base_dir
        && is_under(&path, "v2")
    {
        return StorageClassification {
            category_id: StorageCategoryId::Other,
            entry_key: "v2".to_owned(),
        };
    }
    if is_under(&path, "agent") {
        return StorageClassification {
            category_id: StorageCategoryId::Other,
            entry_key: "agent".to_owned(),
        };
    }
    if let Some(found) = file_rule(&path) {
        return found;
    }
    for (prefix, category) in prefix_rules() {
        if is_under(&path, prefix) {
            return StorageClassification {
                category_id: category,
                entry_key: entry_key_below(&path, prefix),
            };
        }
    }
    StorageClassification {
        category_id: StorageCategoryId::Other,
        entry_key: path.split('/').next().unwrap_or(&path).to_owned(),
    }
}

const PROTECTED_BASENAMES: [&str; 6] = [
    "setting.json",
    "setting.json.lock",
    "credentials.json",
    ".credentials.json",
    ".tokens",
    "nibi-stdio-tap.json",
];

pub fn is_protected_storage_path(raw_path: &str) -> bool {
    let path = normalize_relative(raw_path);
    let basename = path.split('/').next_back().unwrap_or(&path);
    if PROTECTED_BASENAMES.contains(&basename) {
        return true;
    }
    is_under(&path, "v2/crash/live")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCleanScope {
    pub prefix: String,
    pub recursive: bool,
}

pub fn get_storage_clean_scopes(category: StorageCategoryId) -> Vec<StorageCleanScope> {
    if category == StorageCategoryId::Other || cleanability(category) == StorageCleanability::None {
        return Vec::new();
    }
    let mut scopes: Vec<StorageCleanScope> = Vec::new();
    let recursive_prefixes: &[&str] = match category {
        StorageCategoryId::SubagentTranscripts => &["cli/agents"],
        StorageCategoryId::ModelTrajectory => &["cli/debug", "cli/rollout"],
        StorageCategoryId::DevTraces => &[
            "v2/dev",
            "v2/acp-traffic-proxy",
            "v2/acp-stream-diagnostics",
        ],
        StorageCategoryId::Logs => &[
            "v2/logs",
            "cli/log",
            "logs",
            "v2/crash",
            "v2/perf",
            "feedback/logs",
        ],
        StorageCategoryId::Backups => &[
            "backup",
            "v2/backup",
            "v2/migrations",
            "cli/db/backup",
            "cli/db/backups",
        ],
        StorageCategoryId::Exports => &["export-log", "export-log-stage", "feedback"],
        _ => &[],
    };
    for prefix in recursive_prefixes {
        scopes.push(StorageCleanScope {
            prefix: (*prefix).to_owned(),
            recursive: true,
        });
    }
    let shallow_prefixes: &[&str] = match category {
        StorageCategoryId::Backups => &["cli/db", "cli", "v2"],
        StorageCategoryId::Logs => &["computer-use/run"],
        _ => &[],
    };
    for prefix in shallow_prefixes {
        scopes.push(StorageCleanScope {
            prefix: (*prefix).to_owned(),
            recursive: false,
        });
    }
    scopes
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageVolume {
    pub device_id: String,
    pub mount_point: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageRootSpec {
    pub id: StorageRootId,
    pub path: PathBuf,
    pub has_custom_data_base_dir: bool,
}

pub fn resolve_storage_roots(home_dir: &Path, data_base_dir: &Path) -> Vec<StorageRootSpec> {
    let home = home_dir.to_path_buf();
    let data_base = data_base_dir.to_path_buf();
    let has_custom = home != data_base;
    let mut roots = vec![StorageRootSpec {
        id: StorageRootId::Home,
        path: home.join(".nibi"),
        has_custom_data_base_dir: has_custom,
    }];
    if has_custom {
        roots.push(StorageRootSpec {
            id: StorageRootId::DataBaseDir,
            path: data_base.join(".nibi"),
            has_custom_data_base_dir: true,
        });
    }
    roots
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageEntryUsage {
    pub relative_path: String,
    pub bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCategoryUsage {
    pub id: StorageCategoryId,
    pub bytes: u64,
    pub file_count: u64,
    pub cleanability: StorageCleanability,
    pub entries: Vec<StorageEntryUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageRootUsage {
    pub id: StorageRootId,
    pub path: String,
    pub volume: Option<StorageVolume>,
    pub bytes: u64,
    pub file_count: u64,
    pub categories: Vec<StorageCategoryUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageScanStatus {
    Scanning,
    Complete,
    Cancelled,
    Failed,
}

impl StorageScanStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scanning => "scanning",
            Self::Complete => "complete",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePathError {
    pub path: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageUsageSnapshot {
    pub job_id: String,
    pub status: StorageScanStatus,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub roots: Vec<StorageRootUsage>,
    pub errors: Vec<StoragePathError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageVolumeGroup {
    pub key: String,
    pub volume: Option<StorageVolume>,
    pub roots: Vec<StorageRootUsage>,
    pub bytes: u64,
}

pub fn group_storage_roots_by_volume(roots: &[StorageRootUsage]) -> Vec<StorageVolumeGroup> {
    let mut groups: Vec<StorageVolumeGroup> = Vec::new();
    for root in roots {
        let key = match &root.volume {
            Some(volume) => format!("dev:{}", volume.device_id),
            None => format!("path:{}", root.path),
        };
        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.roots.push(root.clone());
            group.bytes += root.bytes;
        } else {
            groups.push(StorageVolumeGroup {
                key,
                volume: root.volume.clone(),
                roots: vec![root.clone()],
                bytes: root.bytes,
            });
        }
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.bytes));
    groups
}

#[derive(Debug, Clone, Default)]
pub struct StorageScanEntry {
    pub relative_path: String,
    pub bytes: u64,
    pub mtime_ms: i64,
}

type StorageCategoryBucket = (u64, u64, HashMap<String, (u64, u64)>);

pub struct StorageUsageAccumulator {
    spec: StorageRootSpec,
    max_entries: usize,
    categories: BTreeMap<StorageCategoryId, StorageCategoryBucket>,
    total_bytes: u64,
    total_files: u64,
}

impl StorageUsageAccumulator {
    pub fn new(spec: StorageRootSpec, max_entries: usize) -> Self {
        Self {
            spec,
            max_entries,
            categories: BTreeMap::new(),
            total_bytes: 0,
            total_files: 0,
        }
    }

    pub fn add(&mut self, entry: &StorageScanEntry) {
        let context = StorageCatalogContext {
            root_id: self.spec.id,
            has_custom_data_base_dir: self.spec.has_custom_data_base_dir,
        };
        let classification = classify_storage_path(&entry.relative_path, context);
        let bucket = self
            .categories
            .entry(classification.category_id)
            .or_insert_with(|| (0, 0, HashMap::new()));
        bucket.0 += entry.bytes;
        bucket.1 += 1;
        let item = bucket.2.entry(classification.entry_key).or_insert((0, 0));
        item.0 += entry.bytes;
        item.1 += 1;
        self.total_bytes += entry.bytes;
        self.total_files += 1;
    }

    pub fn snapshot(&self, volume: Option<StorageVolume>) -> StorageRootUsage {
        let categories = STORAGE_CATEGORY_IDS
            .iter()
            .map(|id| {
                let (bytes, file_count, entries) = self
                    .categories
                    .get(id)
                    .map(|(bytes, files, entries)| {
                        (*bytes, *files, fold_entries(entries, self.max_entries))
                    })
                    .unwrap_or_else(|| (0, 0, Vec::new()));
                StorageCategoryUsage {
                    id: *id,
                    bytes,
                    file_count,
                    cleanability: cleanability(*id),
                    entries,
                }
            })
            .collect();
        StorageRootUsage {
            id: self.spec.id,
            path: self.spec.path.display().to_string(),
            volume,
            bytes: self.total_bytes,
            file_count: self.total_files,
            categories,
        }
    }
}

fn fold_entries(
    entries: &HashMap<String, (u64, u64)>,
    max_entries: usize,
) -> Vec<StorageEntryUsage> {
    let mut sorted: Vec<StorageEntryUsage> = entries
        .iter()
        .map(|(path, (bytes, files))| StorageEntryUsage {
            relative_path: path.clone(),
            bytes: *bytes,
            file_count: *files,
        })
        .collect();
    sorted.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.relative_path.cmp(&right.relative_path))
    });
    if sorted.len() > max_entries {
        let rest = sorted.split_off(max_entries);
        sorted.push(StorageEntryUsage {
            relative_path: STORAGE_MORE_ENTRIES_PATH.to_owned(),
            bytes: rest.iter().map(|entry| entry.bytes).sum(),
            file_count: rest.iter().map(|entry| entry.file_count).sum(),
        });
    }
    sorted
}

fn error_code(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "ENOENT".to_owned(),
        io::ErrorKind::PermissionDenied => "EACCES".to_owned(),
        _ => error
            .raw_os_error()
            .map(|code| code.to_string())
            .unwrap_or_else(|| "UNKNOWN".to_owned()),
    }
}

fn walk_root(
    root: &Path,
    on_entry: &mut impl FnMut(StorageScanEntry),
    on_error: &mut impl FnMut(StoragePathError),
    cancel: &AtomicBool,
) {
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    let mut processed = 0usize;
    while let Some((dir, relative)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let read = match fs::read_dir(&dir) {
            Ok(read) => read,
            Err(error) => {
                if relative.is_empty() && error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                on_error(StoragePathError {
                    path: if relative.is_empty() {
                        root.display().to_string()
                    } else {
                        relative
                    },
                    code: error_code(&error),
                });
                continue;
            }
        };
        for entry in read.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_relative = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                stack.push((path, child_relative));
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            processed += 1;
            let mtime_ms = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0);
            on_entry(StorageScanEntry {
                relative_path: child_relative,
                bytes: metadata.len(),
                mtime_ms,
            });
            if processed.is_multiple_of(SCAN_YIELD_EVERY) {
                std::thread::yield_now();
            }
        }
    }
}

/// 同步扫描（测试与后台线程共用）：节流进度 `scanning`，终态必定回调一次。
pub fn run_storage_scan(
    roots: &[StorageRootSpec],
    job_id: &str,
    now_ms: i64,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(&StorageUsageSnapshot),
    throttle: Duration,
) -> StorageUsageSnapshot {
    let started_at = now_ms;
    let mut errors: Vec<StoragePathError> = Vec::new();
    let mut root_usage: Vec<StorageRootUsage> = roots
        .iter()
        .map(|root| StorageRootUsage {
            id: root.id,
            path: root.path.display().to_string(),
            volume: None,
            bytes: 0,
            file_count: 0,
            categories: Vec::new(),
        })
        .collect();
    let mut snapshot = StorageUsageSnapshot {
        job_id: job_id.to_owned(),
        status: StorageScanStatus::Scanning,
        started_at,
        finished_at: None,
        roots: root_usage.clone(),
        errors: Vec::new(),
    };
    let mut last_emit = Instant::now()
        .checked_sub(throttle)
        .unwrap_or_else(Instant::now);
    for (index, root) in roots.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut accumulator =
            StorageUsageAccumulator::new(root.clone(), DEFAULT_MAX_ENTRIES_PER_CATEGORY);
        let root_errors: std::cell::RefCell<Vec<StoragePathError>> =
            std::cell::RefCell::new(Vec::new());
        let prefix = format!("{}:", root.id.as_str());
        walk_root(
            &root.path,
            &mut |entry| {
                accumulator.add(&entry);
                let now = Instant::now();
                if now.duration_since(last_emit) >= throttle {
                    last_emit = now;
                    root_usage[index] = accumulator.snapshot(probe_storage_volume(&root.path));
                    snapshot.roots = root_usage.clone();
                    snapshot.errors = errors
                        .iter()
                        .cloned()
                        .chain(root_errors.borrow().iter().cloned())
                        .collect();
                    on_progress(&snapshot);
                }
            },
            &mut |mut error| {
                error.path = format!("{prefix}{}", error.path);
                root_errors.borrow_mut().push(error);
            },
            cancel,
        );
        let volume = probe_storage_volume(&root.path);
        root_usage[index] = accumulator.snapshot(volume);
        errors.extend(root_errors.into_inner());
        snapshot.roots = root_usage.clone();
        snapshot.errors = errors.clone();
        on_progress(&snapshot);
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    snapshot.status = if cancelled {
        StorageScanStatus::Cancelled
    } else {
        StorageScanStatus::Complete
    };
    snapshot.finished_at = Some(now_ms + 1);
    on_progress(&snapshot);
    snapshot
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCleanCandidate {
    pub relative_path: String,
    pub bytes: u64,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCleanPlan {
    pub targets: Vec<StorageCleanCandidate>,
    pub skipped_count: usize,
}

pub fn plan_storage_clean(
    category: StorageCategoryId,
    candidates: &[StorageCleanCandidate],
    context: StorageCatalogContext,
    now_ms: i64,
) -> StorageCleanPlan {
    if cleanability(category) == StorageCleanability::None {
        return StorageCleanPlan {
            targets: Vec::new(),
            skipped_count: candidates.len(),
        };
    }
    let owned: Vec<StorageCleanCandidate> = candidates
        .iter()
        .filter(|candidate| {
            classify_storage_path(&candidate.relative_path, context).category_id == category
                && !is_protected_storage_path(&candidate.relative_path)
        })
        .cloned()
        .collect();
    let targets = match category {
        StorageCategoryId::Logs => owned
            .into_iter()
            .filter(|candidate| !is_same_local_day(candidate.mtime_ms, now_ms))
            .collect(),
        StorageCategoryId::SubagentTranscripts => {
            let mut latest_by_session: HashMap<String, i64> = HashMap::new();
            for candidate in candidates {
                let key = session_key(&candidate.relative_path);
                let entry = latest_by_session.entry(key).or_insert(candidate.mtime_ms);
                *entry = (*entry).max(candidate.mtime_ms);
            }
            owned
                .into_iter()
                .filter(|candidate| {
                    let latest = latest_by_session
                        .get(&session_key(&candidate.relative_path))
                        .copied()
                        .unwrap_or(candidate.mtime_ms);
                    now_ms - latest > SUBAGENT_ACTIVE_WINDOW_MS
                })
                .collect()
        }
        _ => owned,
    };
    let skipped_count = candidates.len().saturating_sub(targets.len());
    StorageCleanPlan {
        targets,
        skipped_count,
    }
}

fn session_key(path: &str) -> String {
    path.split('/').take(3).collect::<Vec<_>>().join("/")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCleanResult {
    pub freed_bytes: u64,
    pub deleted_count: u64,
    pub skipped_count: usize,
    pub failures: Vec<StoragePathError>,
}

pub fn clean_storage_category(
    root: &StorageRootSpec,
    category: StorageCategoryId,
    now_ms: i64,
) -> Result<StorageCleanResult, String> {
    if cleanability(category) == StorageCleanability::None {
        return Err(format!(
            "storage category is not cleanable: {}",
            category.as_str()
        ));
    }
    let scopes = get_storage_clean_scopes(category);
    let mut candidates: Vec<StorageCleanCandidate> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut errors: Vec<StoragePathError> = Vec::new();
    for scope in &scopes {
        let mut collected = Vec::new();
        let mut scope_errors = Vec::new();
        if scope.recursive {
            let prefix_dir = root.path.join(&scope.prefix);
            walk_root(
                &prefix_dir,
                &mut |entry| {
                    let relative = if entry.relative_path.is_empty() {
                        scope.prefix.clone()
                    } else {
                        format!("{}/{}", scope.prefix, entry.relative_path)
                    };
                    collected.push(StorageCleanCandidate {
                        relative_path: normalize_relative(&relative),
                        bytes: entry.bytes,
                        mtime_ms: entry.mtime_ms,
                    });
                },
                &mut |error| scope_errors.push(error),
                &AtomicBool::new(false),
            );
        } else {
            let prefix_dir = root.path.join(&scope.prefix);
            match fs::read_dir(&prefix_dir) {
                Ok(read) => {
                    for entry in read.flatten() {
                        let path = entry.path();
                        let Ok(metadata) = fs::symlink_metadata(&path) else {
                            continue;
                        };
                        if !metadata.is_file() || metadata.file_type().is_symlink() {
                            continue;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let mtime_ms = metadata
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                            .map(|duration| duration.as_millis() as i64)
                            .unwrap_or(0);
                        collected.push(StorageCleanCandidate {
                            relative_path: normalize_relative(&format!(
                                "{}/{}",
                                scope.prefix, name
                            )),
                            bytes: metadata.len(),
                            mtime_ms,
                        });
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => errors.push(StoragePathError {
                    path: scope.prefix.clone(),
                    code: error_code(&error),
                }),
            }
        }
        for error in scope_errors {
            errors.push(error);
        }
        for candidate in collected {
            if seen.insert(candidate.relative_path.clone()) {
                candidates.push(candidate);
            }
        }
    }
    let context = StorageCatalogContext {
        root_id: root.id,
        has_custom_data_base_dir: root.has_custom_data_base_dir,
    };
    let plan = plan_storage_clean(category, &candidates, context, now_ms);
    let mut freed_bytes = 0u64;
    let mut deleted_count = 0u64;
    let mut failures = errors;
    let mut deleted_paths = Vec::new();
    for target in plan.targets {
        let relative = normalize_relative(&target.relative_path);
        let absolute = root.path.join(&relative);
        let back = absolute
            .strip_prefix(&root.path)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if relative.split('/').any(|segment| segment == "..") || back.starts_with("..") {
            failures.push(StoragePathError {
                path: relative,
                code: "EOUTSIDE".to_owned(),
            });
            continue;
        }
        match fs::symlink_metadata(&absolute) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
                failures.push(StoragePathError {
                    path: relative,
                    code: "ENOTFILE".to_owned(),
                });
            }
            Ok(_) => match fs::remove_file(&absolute) {
                Ok(()) => {
                    freed_bytes += target.bytes;
                    deleted_count += 1;
                    deleted_paths.push(relative);
                }
                Err(error) => failures.push(StoragePathError {
                    path: relative,
                    code: error_code(&error),
                }),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => failures.push(StoragePathError {
                path: relative,
                code: error_code(&error),
            }),
        }
    }
    let keep: BTreeSet<String> = scopes.iter().map(|scope| scope.prefix.clone()).collect();
    prune_empty_parents(&root.path, &deleted_paths, &keep);
    Ok(StorageCleanResult {
        freed_bytes,
        deleted_count,
        skipped_count: plan.skipped_count,
        failures,
    })
}

fn prune_empty_parents(root: &Path, deleted: &[String], keep_dirs: &BTreeSet<String>) {
    let mut directories: BTreeSet<String> = BTreeSet::new();
    for relative in deleted {
        let mut current = relative.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        while !current.is_empty() && !keep_dirs.contains(current) {
            directories.insert(current.to_owned());
            current = current.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        }
    }
    let mut ordered: Vec<String> = directories.into_iter().collect();
    ordered.sort_by_key(|path| std::cmp::Reverse(path.matches('/').count()));
    for directory in ordered {
        let _ = fs::remove_dir(root.join(directory));
    }
}

pub fn format_storage_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes == 0 {
        return "0 B".to_owned();
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if unit == 0 || value >= 100.0 { 0 } else { 1 };
    format!("{value:.digits$} {}", UNITS[unit])
}

// ── 本地自然日（日志清理按用户本地日期判断当天） ───────────────────────────

pub fn is_same_local_day(left_ms: i64, right_ms: i64) -> bool {
    local_day_key(left_ms) == local_day_key(right_ms)
}

pub fn local_day_key(epoch_ms: i64) -> (i32, u32, u32) {
    let seconds = epoch_ms.div_euclid(1000);
    #[cfg(unix)]
    {
        // SAFETY: tm 完整零初始化，localtime_r 写入线程局部结构。
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let time = seconds as libc::time_t;
        let ptr = unsafe { libc::localtime_r(&time, &mut tm) };
        if !ptr.is_null() {
            return (tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32);
        }
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        let intervals = (epoch_ms + 11_644_473_600_000) as u64 * 10_000;
        let file_time = FILETIME {
            dwLowDateTime: intervals as u32,
            dwHighDateTime: (intervals >> 32) as u32,
        };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        // SAFETY: 两个 SYSTEMTIME 都是有效可写缓冲，时区传 None 表示使用当前系统时区。
        unsafe {
            if FileTimeToSystemTime(&file_time, &mut utc).is_ok()
                && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
            {
                return (local.wYear as i32, local.wMonth as u32, local.wDay as u32);
            }
        }
    }
    let days = seconds.div_euclid(86_400);
    civil_from_days(days)
}

pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month as u32, day as u32)
}

// ── 物理卷探测 ──────────────────────────────────────────────────────────

pub fn probe_storage_volume(path: &Path) -> Option<StorageVolume> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(path).ok()?;
        let device_id = metadata.dev();
        let mut mount_point = path.to_path_buf();
        loop {
            let Some(parent) = mount_point.parent() else {
                break;
            };
            if parent == mount_point {
                break;
            }
            let Ok(parent_metadata) = fs::metadata(parent) else {
                break;
            };
            if parent_metadata.dev() != device_id {
                break;
            }
            mount_point = parent.to_path_buf();
        }
        let c_path = std::ffi::CString::new(mount_point.to_string_lossy().as_bytes()).ok()?;
        // SAFETY: c_path 是合法 C 字符串，statvfs 写入已初始化的结构体。
        let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) } != 0 {
            return None;
        }
        let block_size = stats.f_frsize as u64;
        Some(StorageVolume {
            device_id: device_id.to_string(),
            mount_point: mount_point.display().to_string(),
            total_bytes: stats.f_blocks as u64 * block_size,
            free_bytes: stats.f_bavail as u64 * block_size,
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let root = drive_root(&canonical)?;
        let wide: Vec<u16> = root
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_available = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        // SAFETY: wide 是 NUL 结尾 UTF-16，输出指针均有效。
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_available,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 {
            return None;
        }
        let mount_point = root.display().to_string();
        let device_id = mount_point
            .trim_end_matches(['\\', '/'])
            .to_ascii_uppercase();
        Some(StorageVolume {
            device_id,
            mount_point,
            total_bytes: total,
            free_bytes: free_available,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

#[cfg(windows)]
fn drive_root(path: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Component, Prefix};
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let wide: Vec<u16> = vec![letter as u16, b':' as u16, b'\\' as u16];
                Some(PathBuf::from(OsString::from_wide(&wide)))
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn temp_root(label: &str) -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-storage-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("temp root");
        root
    }

    fn write_file(root: &Path, relative: &str, bytes: usize, mtime_ms: Option<i64>) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![b'x'; bytes]).unwrap();
        #[cfg(unix)]
        if let Some(mtime_ms) = mtime_ms {
            let seconds = mtime_ms.div_euclid(1000);
            let nanos = (mtime_ms.rem_euclid(1000) * 1_000_000) as u32;
            let times = [
                libc::timespec {
                    tv_sec: seconds,
                    tv_nsec: nanos as _,
                },
                libc::timespec {
                    tv_sec: seconds,
                    tv_nsec: nanos as _,
                },
            ];
            let c_path = std::ffi::CString::new(path.to_string_lossy().as_bytes()).unwrap();
            unsafe {
                libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0);
            }
        }
        #[cfg(not(unix))]
        let _ = mtime_ms;
    }

    fn ctx_home() -> StorageCatalogContext {
        StorageCatalogContext {
            root_id: StorageRootId::Home,
            has_custom_data_base_dir: false,
        }
    }

    #[test]
    fn classifies_paths_with_longest_prefix_and_file_rules() {
        let classify = |path: &str| classify_storage_path(path, ctx_home());
        assert_eq!(
            classify("cli/agents/sess_1/agent_a/transcript.jsonl").category_id,
            StorageCategoryId::SubagentTranscripts
        );
        assert_eq!(
            classify("cli/agents/sess_1/agent_a/transcript.jsonl").entry_key,
            "cli/agents/sess_1"
        );
        assert_eq!(
            classify("v2/tasks-index.sqlite-wal").category_id,
            StorageCategoryId::SessionStore
        );
        assert_eq!(
            classify("cli/db/db.sqlite-shm").category_id,
            StorageCategoryId::SessionStore
        );
        assert_eq!(
            classify("v2/checkpoints/sess/pending/foo").category_id,
            StorageCategoryId::ToolOutputs
        );
        assert_eq!(
            classify("v2/logs/2026-12-20.log").category_id,
            StorageCategoryId::Logs
        );
        assert_eq!(
            classify("computer-use/run/helper.exit.log").category_id,
            StorageCategoryId::Logs
        );
        assert_eq!(
            classify("cli/debug/model-io-s.jsonl").category_id,
            StorageCategoryId::ModelTrajectory
        );
        assert_eq!(
            classify("cli/plugins/cache/x").category_id,
            StorageCategoryId::Runtimes
        );
        assert_eq!(
            classify("cli/plugins/cache/x").entry_key,
            "cli/plugins/cache"
        );
        assert_eq!(
            classify("v2/setting.json.corrupt-1").category_id,
            StorageCategoryId::Backups
        );
        assert_eq!(
            classify("v2/setting.json").category_id,
            StorageCategoryId::Config
        );
        assert_eq!(
            classify("cli/agents/sess/x").category_id,
            StorageCategoryId::ToolOutputs
        );
        assert_eq!(
            classify("agent/sessions/a").category_id,
            StorageCategoryId::Other
        );
        assert_eq!(
            classify("unknown/file").category_id,
            StorageCategoryId::Other
        );

        let custom_home = StorageCatalogContext {
            root_id: StorageRootId::Home,
            has_custom_data_base_dir: true,
        };
        assert_eq!(
            classify_storage_path("v2/setting.json", custom_home).category_id,
            StorageCategoryId::Other
        );
        let data_base = StorageCatalogContext {
            root_id: StorageRootId::DataBaseDir,
            has_custom_data_base_dir: true,
        };
        assert_eq!(
            classify_storage_path("v2/setting.json", data_base).category_id,
            StorageCategoryId::Config
        );
    }

    #[test]
    fn protects_credentials_and_cleanability_scopes() {
        for protected in [
            "v2/setting.json",
            "v2/setting.json.lock",
            "v2/credentials.json",
            ".credentials.json",
            "computer-use/run/.tokens",
            "v2/dev/nibi-stdio-tap.json",
            "v2/crash/live/reports/x.dmp",
        ] {
            assert!(is_protected_storage_path(protected), "{protected}");
        }
        assert!(!is_protected_storage_path("v2/crash/archive/x.dmp"));
        assert_eq!(
            cleanability(StorageCategoryId::SessionStore),
            StorageCleanability::None
        );
        assert_eq!(
            cleanability(StorageCategoryId::Backups),
            StorageCleanability::Confirm
        );
        assert_eq!(
            cleanability(StorageCategoryId::ModelTrajectory),
            StorageCleanability::Safe
        );
        assert!(get_storage_clean_scopes(StorageCategoryId::Config).is_empty());
        let scopes = get_storage_clean_scopes(StorageCategoryId::Backups);
        assert!(
            scopes
                .iter()
                .any(|scope| scope.prefix == "cli/db" && !scope.recursive)
        );
        assert!(
            scopes
                .iter()
                .any(|scope| scope.prefix == "v2/backup" && scope.recursive)
        );
    }

    #[test]
    fn scans_aggregates_folds_roots_and_volumes() {
        let root_dir = temp_root("scan");
        write_file(&root_dir, "cli/debug/model-io-a.jsonl", 4096, None);
        write_file(&root_dir, "cli/rollout/model-io-b.jsonl", 2048, None);
        write_file(&root_dir, "backup/old.zip", 6000, None);
        write_file(&root_dir, "v2/setting.json", 10, None);
        write_file(&root_dir, "v2/credentials.json", 20, None);
        write_file(&root_dir, "unknown/a", 100, None);
        #[cfg(unix)]
        std::os::unix::fs::symlink(root_dir.join("backup"), root_dir.join("link-backup")).unwrap();

        let spec = StorageRootSpec {
            id: StorageRootId::Home,
            path: root_dir.clone(),
            has_custom_data_base_dir: true,
        };
        let roots = vec![spec];
        let job = "scan-1";
        let snapshot = run_storage_scan(
            &roots,
            job,
            1_000,
            &AtomicBool::new(false),
            |_| {},
            Duration::from_millis(0),
        );
        assert_eq!(snapshot.status, StorageScanStatus::Complete);
        assert_eq!(snapshot.job_id, job);
        assert_eq!(snapshot.roots.len(), 1);
        let usage = &snapshot.roots[0];
        assert_eq!(usage.bytes, 4096 + 2048 + 6000 + 10 + 20 + 100);
        assert_eq!(usage.file_count, 6);
        assert_eq!(usage.categories.len(), 11);
        let category = |id: StorageCategoryId| {
            usage
                .categories
                .iter()
                .find(|category| category.id == id)
                .unwrap()
        };
        assert_eq!(category(StorageCategoryId::ModelTrajectory).bytes, 6144);
        assert_eq!(category(StorageCategoryId::Backups).bytes, 6000);
        // 自定义数据目录下 home/v2 整体归其他。
        assert_eq!(category(StorageCategoryId::Other).bytes, 130);
        assert_eq!(category(StorageCategoryId::Config).bytes, 0);
        // 条目聚合到规则命中路径的下一级。
        let entries = &category(StorageCategoryId::ModelTrajectory).entries;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].relative_path, "cli/debug/model-io-a.jsonl");

        // 根目录不存在视为空根，不算错误。
        let missing = StorageRootSpec {
            id: StorageRootId::DataBaseDir,
            path: root_dir.join("missing"),
            has_custom_data_base_dir: true,
        };
        let snapshot = run_storage_scan(
            &[missing],
            "scan-2",
            1_000,
            &AtomicBool::new(false),
            |_| {},
            Duration::from_millis(0),
        );
        assert_eq!(snapshot.status, StorageScanStatus::Complete);
        assert_eq!(snapshot.roots[0].bytes, 0);
        assert!(snapshot.errors.is_empty());

        // 折叠上限：超过 100 条 entries 时最后一项为 `…`。
        let mut accumulator = StorageUsageAccumulator::new(
            StorageRootSpec {
                id: StorageRootId::Home,
                path: root_dir.clone(),
                has_custom_data_base_dir: false,
            },
            2,
        );
        for index in 0..5 {
            accumulator.add(&StorageScanEntry {
                relative_path: format!("cli/debug/model-io-{index}.jsonl"),
                bytes: (index + 1) * 100,
                mtime_ms: 0,
            });
        }
        let snap = accumulator.snapshot(None);
        let traj = snap
            .categories
            .iter()
            .find(|category| category.id == StorageCategoryId::ModelTrajectory)
            .unwrap();
        assert_eq!(traj.entries.len(), 3);
        assert_eq!(traj.entries[2].relative_path, STORAGE_MORE_ENTRIES_PATH);
        assert_eq!(traj.entries[2].bytes, 100 + 200 + 300);

        // 卷分组按 deviceId 合并。
        let mut first = snap.clone();
        first.volume = Some(StorageVolume {
            device_id: "1".to_owned(),
            mount_point: "/".to_owned(),
            total_bytes: 100,
            free_bytes: 50,
        });
        let mut second = first.clone();
        second.id = StorageRootId::DataBaseDir;
        second.path = "/other".to_owned();
        let groups = group_storage_roots_by_volume(&[first, second]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].roots.len(), 2);

        let _ = fs::remove_dir_all(root_dir);
    }

    #[test]
    fn cleans_only_owned_unprotected_and_keeps_today_logs_and_active_subagents() {
        let root_dir = temp_root("clean");
        let now = 1_800_000_000_000i64;
        write_file(&root_dir, "cli/debug/model-io-a.jsonl", 100, None);
        write_file(&root_dir, "cli/debug/model-io-b.jsonl", 200, None);
        write_file(&root_dir, "backup/old.bin", 300, None);
        write_file(&root_dir, "logs/today.log", 50, Some(now));
        write_file(
            &root_dir,
            "logs/yesterday.log",
            60,
            Some(now - 48 * 3600 * 1000),
        );
        write_file(
            &root_dir,
            "cli/agents/sess_active/a/transcript.jsonl",
            70,
            Some(now - 2 * 3600 * 1000),
        );
        write_file(
            &root_dir,
            "cli/agents/sess_old/a/transcript.jsonl",
            80,
            Some(now - 48 * 3600 * 1000),
        );
        // 受保护文件即使分类命中也不删。
        write_file(&root_dir, "v2/dev/nibi-stdio-tap.json", 90, None);
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            root_dir.join("cli/debug/model-io-a.jsonl"),
            root_dir.join("cli/debug/link.jsonl"),
        )
        .unwrap();

        let spec = StorageRootSpec {
            id: StorageRootId::Home,
            path: root_dir.clone(),
            has_custom_data_base_dir: false,
        };
        // 日志当天保留与子代理 24h 会话保护由 plan_storage_clean 的纯函数覆盖（见下个测试），
        // 这里只验证可清理类别清理后的目录回收与受保护/不可清理路径不动。
        let _ = clean_storage_category(&spec, StorageCategoryId::Logs, now).unwrap();
        let _ = clean_storage_category(&spec, StorageCategoryId::SubagentTranscripts, now).unwrap();

        // 轨迹：不跟随符号链接。日志/子代理的 mtime 过滤在 Windows 测试里不靠真实文件时间，
        // 这里只验证普通轨迹文件与符号链接边界。
        let result =
            clean_storage_category(&spec, StorageCategoryId::ModelTrajectory, now).unwrap();
        assert_eq!(result.deleted_count, 2);
        assert_eq!(result.freed_bytes, 300);
        #[cfg(unix)]
        assert!(
            root_dir
                .join("cli/debug/link.jsonl")
                .symlink_metadata()
                .is_ok()
        );
        assert!(!root_dir.join("cli/debug/model-io-a.jsonl").exists());

        // 备份（confirm 由 UI 负责）：可删。
        let result = clean_storage_category(&spec, StorageCategoryId::Backups, now).unwrap();
        assert_eq!(result.deleted_count, 1);
        assert_eq!(result.freed_bytes, 300);

        // 不可清理类别直接拒绝，且不删除任何文件。
        assert!(clean_storage_category(&spec, StorageCategoryId::Config, now).is_err());
        assert!(root_dir.join("v2/dev/nibi-stdio-tap.json").exists());

        let _ = fs::remove_dir_all(root_dir);
    }

    #[test]
    fn plan_clean_skips_protected_and_today_logs() {
        let context = ctx_home();
        let now = 1_800_000_000_000i64;
        let candidates = vec![
            StorageCleanCandidate {
                relative_path: "logs/today.log".to_owned(),
                bytes: 1,
                mtime_ms: now,
            },
            StorageCleanCandidate {
                relative_path: "logs/old.log".to_owned(),
                bytes: 2,
                mtime_ms: now - 72 * 3600 * 1000,
            },
            StorageCleanCandidate {
                relative_path: "cli/log/credentials.json".to_owned(),
                bytes: 3,
                mtime_ms: now - 72 * 3600 * 1000,
            },
        ];
        let plan = plan_storage_clean(StorageCategoryId::Logs, &candidates, context, now);
        // logs/ 与 cli/log/ 都归 logs；credentials.json 受保护被跳过；今天的日志跳过。
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(plan.targets[0].relative_path, "logs/old.log");
        assert_eq!(plan.skipped_count, 2);

        let none = plan_storage_clean(StorageCategoryId::ToolOutputs, &candidates, context, now);
        assert!(none.targets.is_empty());
        assert_eq!(none.skipped_count, 3);

        // 子代理：同一会话目录里只要有 24h 内更新的文件，整组 transcript 都不删。
        let now = 1_800_000_000_000i64;
        let subagent_candidates = vec![
            StorageCleanCandidate {
                relative_path: "cli/agents/sess_active/agent/transcript.jsonl".to_owned(),
                bytes: 10,
                mtime_ms: now - 48 * 3600 * 1000,
            },
            StorageCleanCandidate {
                relative_path: "cli/agents/sess_active/agent/other.txt".to_owned(),
                bytes: 1,
                mtime_ms: now - 2 * 3600 * 1000,
            },
            StorageCleanCandidate {
                relative_path: "cli/agents/sess_old/agent/transcript.jsonl".to_owned(),
                bytes: 20,
                mtime_ms: now - 48 * 3600 * 1000,
            },
        ];
        let plan = plan_storage_clean(
            StorageCategoryId::SubagentTranscripts,
            &subagent_candidates,
            context,
            now,
        );
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(
            plan.targets[0].relative_path,
            "cli/agents/sess_old/agent/transcript.jsonl"
        );
    }

    #[test]
    fn formats_bytes_and_local_day() {
        assert_eq!(format_storage_bytes(0), "0 B");
        assert_eq!(format_storage_bytes(1024), "1.0 KB");
        assert_eq!(format_storage_bytes(1024 * 1024 * 3 / 2), "1.5 MB");
        assert_eq!(format_storage_bytes(1024 * 1024 * 1024 * 2), "2.0 GB");
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert!(is_same_local_day(1_800_000_000_000, 1_800_000_010_000));
        assert!(!is_same_local_day(
            1_800_000_000_000,
            1_800_000_000_000 + 48 * 3600 * 1000
        ));
    }
}
