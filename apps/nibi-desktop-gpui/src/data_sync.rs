//! 六类数据同步（W2-07）：skills / mcp / commands / hooks / subagents / inline plugins 的
//! 本地导出导入包（`.nibi-sync.zip`）。与旧桌面 `data-sync` 的服务端 push 契约保持一致：
//! - `createOnly` 遇到同名目标返回 `conflict`；`overwrite` 必须携带导出时哈希并在导入前
//!   重算目标哈希，不一致返回 `conflict`；
//! - 只处理请求中的 key，**永不删除目标端独有条目**；
//! - 新建项写入导出时的启用态，覆盖项保留目标端启用态；
//! - 单条失败隔离为 `failed`，配置 JSON 损坏时拒绝覆盖。
//!
//! 旧桌面的远端 Source 设备通道需要远程工作区/attachment（W3-04/W3-06），本轮提供同语义
//! 归档导出/导入以及逐项结果摘要，UI 在设置「数据同步」分区调用。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::extensions::{
    ExtensionPaths, ExtensionScope, HOOK_EVENTS, PLUGIN_MANIFEST_PATHS, load_snapshot,
};

pub const SYNC_FORMAT_VERSION: u32 = 1;
pub const SYNC_ARCHIVE_EXTENSION: &str = "nibi-sync.zip";
const MAX_ARCHIVE_BYTES: u64 = 200 * 1024 * 1024;
const MAX_ITEM_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ENTRY_COUNT: usize = 20_000;
const SKILL_MAX_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncCategory {
    Skills,
    Mcp,
    Commands,
    Hooks,
    Subagents,
    Plugins,
}

impl SyncCategory {
    pub const ALL: [Self; 6] = [
        Self::Skills,
        Self::Mcp,
        Self::Commands,
        Self::Hooks,
        Self::Subagents,
        Self::Plugins,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Mcp => "mcp",
            Self::Commands => "commands",
            Self::Hooks => "hooks",
            Self::Subagents => "subagents",
            Self::Plugins => "plugins",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Skills => "技能（Skills）",
            Self::Mcp => "MCP 服务器",
            Self::Commands => "斜杠命令（Commands）",
            Self::Hooks => "钩子（Hooks）",
            Self::Subagents => "子代理（Subagents）",
            Self::Plugins => "内联插件（Plugins）",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "skills" => Some(Self::Skills),
            "mcp" => Some(Self::Mcp),
            "commands" => Some(Self::Commands),
            "hooks" => Some(Self::Hooks),
            "subagents" => Some(Self::Subagents),
            "plugins" => Some(Self::Plugins),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    CreateOnly,
    Overwrite,
}

impl ImportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateOnly => "createOnly",
            Self::Overwrite => "overwrite",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncItem {
    pub key: String,
    pub name: String,
    pub enabled: bool,
    pub hash: String,
    pub meta: Value,
    pub files: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItemResult {
    pub category: SyncCategory,
    pub key: String,
    pub name: String,
    pub status: &'static str,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportSummary {
    pub items: Vec<ImportItemResult>,
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
    pub conflicts: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportSummary {
    pub path: PathBuf,
    pub total_items: usize,
    pub per_category: BTreeMap<String, usize>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn canonical_json(value: &Value) -> String {
    crate::share::canonical_json(value)
}

pub(crate) fn item_hash(meta: &Value, files: &BTreeMap<String, Vec<u8>>) -> String {
    let file_hashes = files
        .iter()
        .map(|(path, bytes)| (path.clone(), Value::String(sha256_hex(bytes))))
        .collect::<Map<String, Value>>();
    let payload = json!({"meta": meta, "files": Value::Object(file_hashes)});
    sha256_hex(canonical_json(&payload).as_bytes())
}

fn read_config(paths: &ExtensionPaths) -> Result<Map<String, Value>, String> {
    read_json_object(&paths.user_config_path())
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>, String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            if text.trim().is_empty() {
                return Ok(Map::new());
            }
            let value: Value = serde_json::from_str(&text)
                .map_err(|error| format!("配置文件损坏，拒绝修改 {}：{error}", path.display()))?;
            value
                .as_object()
                .cloned()
                .ok_or_else(|| format!("配置文件不是 JSON 对象：{}", path.display()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("读取配置失败 {}：{error}", path.display())),
    }
}

fn write_json_object(path: &Path, object: &Map<String, Value>) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("配置路径缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let bytes = serde_json::to_vec_pretty(&Value::Object(object.clone()))
        .map_err(|error| error.to_string())?;
    let temp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config"),
        unique_token()
    ));
    fs::write(&temp, bytes).map_err(|error| format!("写入配置临时文件失败：{error}"))?;
    if path.exists() {
        fs::remove_file(path).map_err(|error| format!("替换旧配置失败：{error}"))?;
    }
    fs::rename(&temp, path).map_err(|error| format!("提交配置失败：{error}"))
}

fn unique_token() -> String {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    format!("{}-{stamp}", std::process::id())
}

fn sanitize_segment(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    if trimmed.contains(['/', '\\', ':', '\0']) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn safe_relative_path(value: &str) -> Option<PathBuf> {
    if value.is_empty() || value.starts_with('/') || value.contains('\\') || value.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in value.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\0') {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn collect_files_recursive(
    root: &Path,
    dir: &Path,
    relative_prefix: &str,
    skip_dir: &[&str],
    depth: usize,
    max_bytes: u64,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<u64, String> {
    if depth > 12 {
        return Err("目录层级过深".to_owned());
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("读取目录失败 {}：{error}", dir.display())),
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if metadata.is_dir() {
            if skip_dir.contains(&name.as_str()) {
                continue;
            }
            let child_prefix = if relative_prefix.is_empty() {
                name.clone()
            } else {
                format!("{relative_prefix}/{name}")
            };
            total += collect_files_recursive(
                root,
                &path,
                &child_prefix,
                skip_dir,
                depth + 1,
                max_bytes,
                out,
            )?;
        } else if metadata.is_file() {
            let relative = if relative_prefix.is_empty() {
                name.clone()
            } else {
                format!("{relative_prefix}/{name}")
            };
            let bytes = fs::read(&path).map_err(|error| format!("读取文件失败：{error}"))?;
            total += bytes.len() as u64;
            if total > max_bytes {
                return Err("单项内容超过体积上限".to_owned());
            }
            out.insert(relative, bytes);
        }
        if total > max_bytes {
            return Err("单项内容超过体积上限".to_owned());
        }
        let _ = root;
    }
    Ok(total)
}

fn manifest_plugin_info(root: &Path) -> Option<(String, String)> {
    for relative in PLUGIN_MANIFEST_PATHS {
        let path = root.join(relative);
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let object = value.as_object()?;
        let ext = object
            .get("extensions")
            .and_then(Value::as_object)
            .and_then(|extensions| {
                extensions
                    .get("dev.nibi.ext")
                    .or_else(|| extensions.get("com.nibistudio.nibi"))
            })
            .and_then(Value::as_object);
        let name = ext
            .and_then(|ext| ext.get("name"))
            .or_else(|| object.get("name"))
            .and_then(Value::as_str)?
            .trim();
        if name.is_empty() {
            return None;
        }
        let version = ext
            .and_then(|ext| ext.get("version"))
            .or_else(|| object.get("version"))
            .and_then(Value::as_str)
            .unwrap_or("0.0.0");
        return Some((name.to_owned(), version.to_owned()));
    }
    None
}

fn user_skills_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("skills")
}

fn user_commands_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("commands")
}

fn user_plugins_root(paths: &ExtensionPaths) -> PathBuf {
    paths.home().join(".nibi").join("plugins")
}

fn user_agents_root(paths: &ExtensionPaths) -> PathBuf {
    paths.storage_root().join("agents")
}

fn agents_state_path(paths: &ExtensionPaths) -> PathBuf {
    paths.storage_root().join("v2").join("agents-state.json")
}

pub(crate) fn export_items(
    paths: &ExtensionPaths,
    category: SyncCategory,
) -> Result<Vec<SyncItem>, String> {
    match category {
        SyncCategory::Skills => export_skills(paths),
        SyncCategory::Commands => export_commands(paths),
        SyncCategory::Mcp => export_mcp(paths),
        SyncCategory::Hooks => export_hooks(paths),
        SyncCategory::Subagents => export_subagents(paths),
        SyncCategory::Plugins => export_plugins(paths),
    }
}

fn export_skills(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let snapshot = load_snapshot(paths, &[])?;
    let config = read_config(paths)?;
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for skill in snapshot
        .skills
        .into_iter()
        .filter(|skill| skill.scope == ExtensionScope::User)
    {
        let key = skill.name.trim().to_lowercase();
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let dir = skill
            .path
            .parent()
            .ok_or_else(|| "技能路径缺少父目录".to_owned())?;
        let mut files = BTreeMap::new();
        collect_files_recursive(dir, dir, "", &[], 0, SKILL_MAX_BYTES, &mut files)?;
        if files.is_empty() {
            continue;
        }
        let directory_name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| key.clone());
        let meta = json!({"directoryName": directory_name});
        let enabled = config
            .get("skills")
            .and_then(Value::as_object)
            .and_then(|map| map.get(&normalized_path_key(&skill.path)))
            .and_then(|value| value.get("enable"))
            .and_then(Value::as_bool)
            .unwrap_or(skill.enabled);
        let hash = item_hash(&meta, &files);
        items.push(SyncItem {
            key,
            name: skill.name,
            enabled,
            hash,
            meta,
            files,
        });
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn export_commands(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let snapshot = load_snapshot(paths, &[])?;
    let config = read_config(paths)?;
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for command in snapshot
        .commands
        .into_iter()
        .filter(|command| command.scope == ExtensionScope::User)
    {
        let relative = command
            .path
            .strip_prefix(user_commands_root(paths))
            .ok()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| command.file_name.clone());
        if safe_relative_path(&relative).is_none() {
            continue;
        }
        // 与旧桌面 commandDataSync 对齐：key 取相对路径去 .md 后转小写，避免把本机绝对路径写进同步包。
        let key = format!(
            "/{}",
            relative
                .trim_end_matches(".md")
                .trim_end_matches(".MD")
                .trim_start_matches('/')
                .to_lowercase()
        );
        if key == "/" || !seen.insert(key.clone()) {
            continue;
        }
        let Ok(bytes) = fs::read(&command.path) else {
            continue;
        };
        let mut files = BTreeMap::new();
        files.insert(relative.clone(), bytes);
        let meta = json!({"relativePath": relative});
        let enabled = config
            .get("command")
            .and_then(Value::as_object)
            .and_then(|map| map.get(&normalized_path_key(&command.path)))
            .and_then(|value| value.get("enable"))
            .and_then(Value::as_bool)
            .unwrap_or(command.enabled);
        let hash = item_hash(&meta, &files);
        items.push(SyncItem {
            key,
            name: command.name,
            enabled,
            hash,
            meta,
            files,
        });
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn export_mcp(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let snapshot = load_snapshot(paths, &[])?;
    let mut items = Vec::new();
    for server in snapshot
        .mcp_servers
        .into_iter()
        .filter(|server| server.scope == ExtensionScope::User)
    {
        let key = server.name.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        let meta = json!({"config": server.config});
        let hash = item_hash(&meta, &BTreeMap::new());
        items.push(SyncItem {
            key,
            name: server.name,
            enabled: server.enabled,
            hash,
            meta,
            files: BTreeMap::new(),
        });
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn export_hooks(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let snapshot = load_snapshot(paths, &[])?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for hook in snapshot
        .hooks
        .into_iter()
        .filter(|hook| hook.scope == ExtensionScope::User)
    {
        // 使用内容派生的稳定 key，而非 `user:event:matcherIndex:hookIndex` 索引。
        let key = hook_matcher_key(&hook.event, &hook.matcher, &hook.raw);
        if !seen.insert(key.clone()) {
            continue;
        }
        let meta = json!({
            "event": hook.event,
            "matcher": hook.matcher,
            "definition": hook.raw,
        });
        let hash = item_hash(&meta, &BTreeMap::new());
        items.push(SyncItem {
            key,
            name: format!("{} · {}", hook.event, hook.command),
            enabled: hook.enabled,
            hash,
            meta,
            files: BTreeMap::new(),
        });
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn export_subagents(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let snapshot = load_snapshot(paths, &[])?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for agent in snapshot
        .subagents
        .into_iter()
        .filter(|agent| agent.scope == ExtensionScope::User)
    {
        let key = agent.name.trim().to_lowercase();
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let Ok(bytes) = fs::read(&agent.path) else {
            continue;
        };
        let file_name = agent
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{key}.md"));
        let mut files = BTreeMap::new();
        files.insert(file_name.clone(), bytes);
        let meta = json!({"fileName": file_name});
        let hash = item_hash(&meta, &files);
        items.push(SyncItem {
            key,
            name: agent.name,
            enabled: agent.enabled,
            hash,
            meta,
            files,
        });
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn export_plugins(paths: &ExtensionPaths) -> Result<Vec<SyncItem>, String> {
    let config = read_config(paths)?;
    let dirs = config
        .get("plugins")
        .and_then(Value::as_object)
        .and_then(|plugins| plugins.get("dirs"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let enabled_map = config
        .get("plugins")
        .and_then(Value::as_object)
        .and_then(|plugins| plugins.get("enabledPlugins"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for dir_value in dirs {
        let Some(dir) = dir_value.as_str() else {
            continue;
        };
        let dir = PathBuf::from(dir);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let root = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&root) else {
                continue;
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            let Some((plugin_name, _version)) = manifest_plugin_info(&root) else {
                continue;
            };
            let plugin_id = format!("{plugin_name}@inline");
            let key = plugin_id.to_lowercase();
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            let mut files = BTreeMap::new();
            collect_files_recursive(
                &root,
                &root,
                "",
                &["data", "node_modules", ".git"],
                0,
                MAX_ITEM_BYTES,
                &mut files,
            )?;
            if files.is_empty() {
                continue;
            }
            let directory_name = root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| plugin_name.clone());
            let meta = json!({
                "pluginId": plugin_id,
                "directoryName": directory_name,
            });
            let enabled = enabled_map
                .get(&plugin_id)
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let hash = item_hash(&meta, &files);
            items.push(SyncItem {
                key,
                name: plugin_name,
                enabled,
                hash,
                meta,
                files,
            });
        }
    }
    items.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(items)
}

fn normalized_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        raw.to_lowercase()
    } else {
        raw
    }
}

pub fn export_sync_archive(
    paths: &ExtensionPaths,
    categories: &[SyncCategory],
    destination: &Path,
) -> Result<ExportSummary, String> {
    let mut selected = categories.to_vec();
    selected.sort_by_key(|category| SyncCategory::ALL.iter().position(|item| item == category));
    selected.dedup();
    if selected.is_empty() {
        return Err("至少选择一个数据同步分类".to_owned());
    }
    let mut manifest_items = Map::new();
    let mut per_category = BTreeMap::new();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total_items = 0usize;
    for (category_index, category) in selected.iter().enumerate() {
        let items = export_items(paths, *category)?;
        per_category.insert(category.as_str().to_owned(), items.len());
        total_items += items.len();
        let mut manifest_list = Vec::new();
        for (item_index, item) in items.into_iter().enumerate() {
            let mut file_names = Vec::new();
            for (relative, bytes) in &item.files {
                let zip_name = format!("files/{}/{item_index}/{relative}", category.as_str());
                file_names.push(relative.clone());
                entries.push((zip_name, bytes.clone()));
            }
            manifest_list.push(json!({
                "key": item.key,
                "name": item.name,
                "enabled": item.enabled,
                "hash": item.hash,
                "meta": item.meta,
                "files": file_names,
            }));
        }
        manifest_items.insert(category.as_str().to_owned(), Value::Array(manifest_list));
        let _ = category_index;
    }
    let manifest = json!({
        "formatVersion": SYNC_FORMAT_VERSION,
        "exportedAt": now_ms(),
        "categories": selected.iter().map(|category| category.as_str()).collect::<Vec<_>>(),
        "items": Value::Object(manifest_items),
    });
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建导出目录失败：{error}"))?;
    }
    let file =
        fs::File::create(destination).map_err(|error| format!("创建导出文件失败：{error}"))?;
    let mut writer = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    writer
        .start_file("manifest.json", options)
        .map_err(|error| format!("写入 manifest 失败：{error}"))?;
    writer
        .write_all(
            serde_json::to_string_pretty(&manifest)
                .unwrap_or_default()
                .as_bytes(),
        )
        .map_err(|error| format!("写入 manifest 失败：{error}"))?;
    for (name, bytes) in entries {
        writer
            .start_file(&name, options)
            .map_err(|error| format!("写入导出条目失败：{error}"))?;
        writer
            .write_all(&bytes)
            .map_err(|error| format!("写入导出条目失败：{error}"))?;
    }
    writer
        .finish()
        .map_err(|error| format!("完成导出包失败：{error}"))?;
    Ok(ExportSummary {
        path: destination.to_path_buf(),
        total_items,
        per_category,
    })
}

fn read_archive_entries(source: &Path) -> Result<(Value, BTreeMap<String, Vec<u8>>), String> {
    let metadata = fs::metadata(source).map_err(|error| format!("读取导入文件失败：{error}"))?;
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err("导入包超过体积上限".to_owned());
    }
    let bytes = fs::read(source).map_err(|error| format!("读取导入文件失败：{error}"))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("导入包不是合法 zip：{error}"))?;
    if archive.len() > MAX_ENTRY_COUNT {
        return Err("导入包条目数量超过上限".to_owned());
    }
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut entries = BTreeMap::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("读取导入包条目失败：{error}"))?;
        let name = entry
            .name()
            .map_err(|error| format!("读取导入包条目名失败：{error}"))?
            .replace('\\', "/");
        if name == "manifest.json" {
            let mut buffer = Vec::new();
            entry
                .read_to_end(&mut buffer)
                .map_err(|error| format!("读取 manifest 失败：{error}"))?;
            manifest_bytes = Some(buffer);
            continue;
        }
        if safe_relative_path(&name).is_none() {
            return Err(format!("导入包包含非法路径：{name}"));
        }
        if entry.is_dir() {
            continue;
        }
        let mut buffer = Vec::new();
        entry
            .read_to_end(&mut buffer)
            .map_err(|error| format!("读取导入条目失败：{error}"))?;
        total += buffer.len() as u64;
        if total > MAX_ARCHIVE_BYTES || buffer.len() as u64 > MAX_ITEM_BYTES {
            return Err("导入包内容超过体积上限".to_owned());
        }
        entries.insert(name, buffer);
    }
    let manifest_bytes = manifest_bytes.ok_or_else(|| "导入包缺少 manifest.json".to_owned())?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("manifest.json 不是合法 JSON：{error}"))?;
    Ok((manifest, entries))
}

pub fn import_sync_archive(
    paths: &ExtensionPaths,
    source: &Path,
    categories: &[SyncCategory],
    mode: ImportMode,
) -> Result<ImportSummary, String> {
    let (manifest, entries) = read_archive_entries(source)?;
    let version = manifest["formatVersion"].as_u64().unwrap_or(0) as u32;
    if version == 0 || version > SYNC_FORMAT_VERSION {
        return Err("数据同步包版本不受支持".to_owned());
    }
    let selected: BTreeSet<SyncCategory> = if categories.is_empty() {
        SyncCategory::ALL.into_iter().collect()
    } else {
        categories.iter().copied().collect()
    };
    let mut summary = ImportSummary::default();
    let all_items = manifest
        .get("items")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for category in SyncCategory::ALL {
        if !selected.contains(&category) {
            continue;
        }
        let Some(items) = all_items.get(category.as_str()).and_then(Value::as_array) else {
            continue;
        };
        for item_value in items {
            let Some(key) = item_value["key"].as_str().map(str::to_owned) else {
                continue;
            };
            let name = item_value["name"].as_str().unwrap_or(&key).to_owned();
            let result = (|| -> Result<ImportItemResult, String> {
                let mut files = BTreeMap::new();
                if let Some(file_names) = item_value["files"].as_array() {
                    for file_name in file_names.iter().filter_map(Value::as_str) {
                        let zip_key = format!(
                            "files/{}/{}",
                            category.as_str(),
                            find_item_index(items, &key).unwrap_or(0)
                        );
                        let entry_name = format!("{zip_key}/{file_name}");
                        let bytes = entries
                            .get(&entry_name)
                            .cloned()
                            .ok_or_else(|| format!("导入包缺少条目：{entry_name}"))?;
                        files.insert(file_name.to_owned(), bytes);
                    }
                }
                let meta = item_value["meta"].clone();
                let item = SyncItem {
                    key: key.clone(),
                    name: name.clone(),
                    enabled: item_value["enabled"].as_bool().unwrap_or(true),
                    hash: item_value["hash"].as_str().unwrap_or_default().to_owned(),
                    meta,
                    files,
                };
                if item.hash != item_hash(&item.meta, &item.files) {
                    return Err("导入项哈希与清单不一致".to_owned());
                }
                let existing_hash = current_item_hash(paths, category, &item.key)?;
                let status = match (existing_hash.as_deref(), mode) {
                    (Some(_), ImportMode::CreateOnly) => {
                        return Ok(ImportItemResult {
                            category,
                            key: item.key.clone(),
                            name: item.name.clone(),
                            status: "conflict",
                            message: Some("目标已存在同名项".to_owned()),
                        });
                    }
                    (Some(current), ImportMode::Overwrite) if current != item.hash => {
                        return Ok(ImportItemResult {
                            category,
                            key: item.key.clone(),
                            name: item.name.clone(),
                            status: "conflict",
                            message: Some("目标内容哈希与导出时不一致".to_owned()),
                        });
                    }
                    (Some(_), ImportMode::Overwrite) => "updated",
                    (None, _) => "created",
                };
                apply_item(paths, category, &item, existing_hash.is_some())?;
                Ok(ImportItemResult {
                    category,
                    key: item.key.clone(),
                    name: item.name.clone(),
                    status,
                    message: None,
                })
            })();
            let result = match result {
                Ok(result) => result,
                Err(error) => ImportItemResult {
                    category,
                    key,
                    name,
                    status: "failed",
                    message: Some(error),
                },
            };
            match result.status {
                "created" => summary.created += 1,
                "updated" => summary.updated += 1,
                "skipped" => summary.skipped += 1,
                "conflict" => summary.conflicts += 1,
                _ => summary.failed += 1,
            }
            summary.items.push(result);
        }
    }
    Ok(summary)
}

fn find_item_index(items: &[Value], key: &str) -> Option<usize> {
    items
        .iter()
        .position(|item| item["key"].as_str() == Some(key))
}

pub(crate) fn current_item_hash(
    paths: &ExtensionPaths,
    category: SyncCategory,
    key: &str,
) -> Result<Option<String>, String> {
    let items = export_items(paths, category)?;
    Ok(items
        .into_iter()
        .find(|item| item.key == key)
        .map(|item| item.hash))
}

fn config_skill_enabled(config: &Map<String, Value>, path_key: &str) -> Option<bool> {
    config
        .get("skills")
        .and_then(Value::as_object)
        .and_then(|map| map.get(path_key))
        .and_then(|value| value.get("enable"))
        .and_then(Value::as_bool)
}

pub(crate) fn apply_item(
    paths: &ExtensionPaths,
    category: SyncCategory,
    item: &SyncItem,
    overwriting: bool,
) -> Result<(), String> {
    match category {
        SyncCategory::Skills => apply_skill(paths, item, overwriting),
        SyncCategory::Commands => apply_command(paths, item, overwriting),
        SyncCategory::Mcp => apply_mcp(paths, item, overwriting),
        SyncCategory::Hooks => apply_hook(paths, item, overwriting),
        SyncCategory::Subagents => apply_subagent(paths, item, overwriting),
        SyncCategory::Plugins => apply_plugin(paths, item, overwriting),
    }
}

fn apply_skill(paths: &ExtensionPaths, item: &SyncItem, overwriting: bool) -> Result<(), String> {
    let directory_name = item.meta["directoryName"]
        .as_str()
        .and_then(sanitize_segment)
        .unwrap_or_else(|| item.key.clone());
    if sanitize_segment(&directory_name).is_none() {
        return Err("技能目录名非法".to_owned());
    }
    if !item.files.keys().any(|path| path == "SKILL.md") {
        return Err("技能缺少 SKILL.md".to_owned());
    }
    let root = user_skills_root(paths);
    let target = root.join(&directory_name);
    let file = target.join("SKILL.md");
    let path_key = normalized_path_key(&file);
    let config = read_config(paths)?;
    let previous_enabled = if overwriting {
        config_skill_enabled(&config, &path_key).or(Some(true))
    } else {
        None
    };
    let staging = root.join(format!(".import-{}", unique_token()));
    let result = (|| -> Result<(), String> {
        for (relative, bytes) in &item.files {
            let relative_path = safe_relative_path(relative)
                .ok_or_else(|| format!("技能文件路径非法：{relative}"))?;
            let destination = staging.join(relative_path);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("创建技能目录失败：{error}"))?;
            }
            fs::write(&destination, bytes).map_err(|error| format!("写入技能文件失败：{error}"))?;
        }
        if target.exists() {
            fs::remove_dir_all(&target).map_err(|error| format!("替换旧技能失败：{error}"))?;
        }
        fs::create_dir_all(&root).map_err(|error| format!("创建技能根失败：{error}"))?;
        fs::rename(&staging, &target).map_err(|error| format!("提交技能失败：{error}"))?;
        let enabled = previous_enabled.unwrap_or(item.enabled);
        write_enabled_override(paths, "skills", &path_key, enabled)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

fn write_enabled_override(
    paths: &ExtensionPaths,
    section: &str,
    path_key: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut config = read_config(paths)?;
    let mut map = config
        .get(section)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if enabled {
        if let Some(existing) = map.get_mut(path_key).and_then(Value::as_object_mut) {
            existing.remove("enable");
            if existing.is_empty() {
                map.remove(path_key);
            }
        }
    } else {
        map.insert(path_key.to_owned(), json!({"enable": false}));
    }
    if map.is_empty() {
        config.remove(section);
    } else {
        config.insert(section.to_owned(), Value::Object(map));
    }
    write_json_object(&paths.user_config_path(), &config)
}

fn apply_command(paths: &ExtensionPaths, item: &SyncItem, overwriting: bool) -> Result<(), String> {
    let relative = item.meta["relativePath"]
        .as_str()
        .ok_or_else(|| "命令缺少 relativePath".to_owned())?;
    let relative_path = safe_relative_path(relative).ok_or_else(|| "命令路径非法".to_owned())?;
    if relative_path.extension().and_then(|ext| ext.to_str()) != Some("md") {
        return Err("命令必须是 .md 文件".to_owned());
    }
    let bytes = item
        .files
        .get(relative)
        .ok_or_else(|| "命令内容缺失".to_owned())?;
    let target = user_commands_root(paths).join(&relative_path);
    let path_key = normalized_path_key(&target);
    let config = read_config(paths)?;
    let previous_enabled = if overwriting {
        config
            .get("command")
            .and_then(Value::as_object)
            .and_then(|map| map.get(&path_key))
            .and_then(|value| value.get("enable"))
            .and_then(Value::as_bool)
            .or(Some(true))
    } else {
        None
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建命令目录失败：{error}"))?;
    }
    fs::write(&target, bytes).map_err(|error| format!("写入命令失败：{error}"))?;
    let enabled = previous_enabled.unwrap_or(item.enabled);
    write_enabled_override(paths, "command", &path_key, enabled)
}

fn apply_mcp(paths: &ExtensionPaths, item: &SyncItem, overwriting: bool) -> Result<(), String> {
    let name = sanitize_segment(&item.name).ok_or_else(|| "MCP 名称非法".to_owned())?;
    let config_value = item.meta["config"].clone();
    if !config_value.is_object() {
        return Err("MCP 配置缺失".to_owned());
    }
    let mut config = read_config(paths)?;
    let mcp = config
        .entry("mcp".to_owned())
        .or_insert_with(|| json!({"servers": {}}));
    let Some(mcp_object) = mcp.as_object_mut() else {
        return Err("配置中的 mcp 字段不是对象".to_owned());
    };
    let servers = mcp_object
        .entry("servers".to_owned())
        .or_insert_with(|| json!({}));
    let Some(servers) = servers.as_object_mut() else {
        return Err("配置中的 mcp.servers 不是对象".to_owned());
    };
    // 目标可能大小写与导出不同：按 key 小写匹配。
    let existing_name = servers
        .keys()
        .find(|existing| existing.trim().to_lowercase() == item.key)
        .cloned();
    let mut next = config_value;
    if overwriting
        && let Some(existing_name) = &existing_name
        && let Some(previous) = servers.get(existing_name)
    {
        if let (Some(previous_enabled), Some(next_object)) = (
            previous.get("enabled").and_then(Value::as_bool),
            next.as_object_mut(),
        ) {
            next_object.insert("enabled".to_owned(), json!(previous_enabled));
        } else if let Some(previous_enabled) = previous.get("enabled").cloned()
            && let Some(next_object) = next.as_object_mut()
        {
            next_object.insert("enabled".to_owned(), previous_enabled);
        }
    }
    let target_name = existing_name.unwrap_or(name);
    servers.insert(target_name, next);
    write_json_object(&paths.user_config_path(), &config)
}

fn hook_matcher_key(event: &str, matcher: &str, definition: &Value) -> String {
    // enabled 属于启用状态，不参与 key/hash，保证目标端开关变化后仍能按同一项覆盖。
    let mut comparable = definition.clone();
    if let Some(object) = comparable.as_object_mut() {
        object.remove("enabled");
    }
    let payload = json!({"event": event, "matcher": matcher, "definition": comparable});
    sha256_hex(canonical_json(&payload).as_bytes())
}

fn apply_hook(paths: &ExtensionPaths, item: &SyncItem, overwriting: bool) -> Result<(), String> {
    let event = item.meta["event"]
        .as_str()
        .filter(|event| HOOK_EVENTS.contains(event))
        .ok_or_else(|| "Hook 事件不受支持".to_owned())?;
    let matcher = item.meta["matcher"].as_str().unwrap_or_default();
    let definition = item.meta["definition"].clone();
    if !definition.is_object() {
        return Err("Hook 定义缺失".to_owned());
    }
    let mut config = read_config(paths)?;
    let hooks = config
        .entry("hooks".to_owned())
        .or_insert_with(|| json!({"events": {}, "enabled": true}));
    let Some(hooks_object) = hooks.as_object_mut() else {
        return Err("配置中的 hooks 字段不是对象".to_owned());
    };
    let events_value = hooks_object
        .entry("events".to_owned())
        .or_insert_with(|| json!({}));
    let Some(events_source) = events_value.as_object_mut() else {
        return Err("配置中的 hooks.events 不是对象".to_owned());
    };
    let event_items = events_source
        .entry(event.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Some(matchers) = event_items.as_array_mut() else {
        return Err("Hook 事件列表不是数组".to_owned());
    };
    let matcher_index = matchers.iter().position(|entry| {
        entry
            .get("matcher")
            .and_then(Value::as_str)
            .unwrap_or_default()
            == matcher
    });
    if overwriting {
        let key = item.key.as_str();
        let mut replaced = false;
        for entry in matchers.iter_mut() {
            let Some(list) = entry.get_mut("hooks").and_then(Value::as_array_mut) else {
                continue;
            };
            for slot in list.iter_mut() {
                if hook_matcher_key(event, matcher, slot) == key {
                    let mut next = definition.clone();
                    if let (Some(old_enabled), Some(next_object)) = (
                        slot.get("enabled").and_then(Value::as_bool),
                        next.as_object_mut(),
                    ) {
                        next_object.insert("enabled".to_owned(), json!(old_enabled));
                    }
                    *slot = next;
                    replaced = true;
                }
            }
        }
        if replaced {
            return write_json_object(&paths.user_config_path(), &config);
        }
    }
    let target = match matcher_index {
        Some(index) => &mut matchers[index],
        None => {
            let mut entry = Map::new();
            if !matcher.is_empty() {
                entry.insert("matcher".to_owned(), json!(matcher));
            }
            entry.insert("hooks".to_owned(), json!([]));
            matchers.push(Value::Object(entry));
            matchers.last_mut().expect("just pushed")
        }
    };
    let Some(target_object) = target.as_object_mut() else {
        return Err("Hook matcher 结构非法".to_owned());
    };
    let hooks_list = target_object
        .entry("hooks".to_owned())
        .or_insert_with(|| json!([]));
    let Some(hooks_list) = hooks_list.as_array_mut() else {
        return Err("Hook matcher.hooks 不是数组".to_owned());
    };
    hooks_list.push(definition);
    if item.enabled {
        hooks_object.insert("enabled".to_owned(), json!(true));
    }
    write_json_object(&paths.user_config_path(), &config)
}

fn subagent_state_ids(state: &Map<String, Value>) -> BTreeSet<String> {
    state
        .get("disabledAgentIds")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn subagent_agent_id(name: &str) -> String {
    format!("user:user:{}", name.trim().to_lowercase())
}

fn apply_subagent(
    paths: &ExtensionPaths,
    item: &SyncItem,
    overwriting: bool,
) -> Result<(), String> {
    let file_name = item.meta["fileName"]
        .as_str()
        .and_then(sanitize_segment)
        .unwrap_or_else(|| format!("{}.md", item.key));
    if !file_name.ends_with(".md") {
        return Err("子代理文件名必须为 .md".to_owned());
    }
    let bytes = item
        .files
        .get(&file_name)
        .ok_or_else(|| "子代理内容缺失".to_owned())?;
    let root = user_agents_root(paths);
    fs::create_dir_all(&root).map_err(|error| format!("创建子代理目录失败：{error}"))?;
    let target = root.join(&file_name);
    fs::write(&target, bytes).map_err(|error| format!("写入子代理失败：{error}"))?;
    let mut state = read_json_object(&agents_state_path(paths))?;
    let mut disabled = subagent_state_ids(&state);
    let id = subagent_agent_id(&item.name);
    let enabled = if overwriting {
        !disabled.contains(&id)
    } else {
        item.enabled
    };
    if enabled {
        disabled.remove(&id);
    } else {
        disabled.insert(id);
    }
    state.insert(
        "disabledAgentIds".to_owned(),
        Value::Array(disabled.into_iter().map(Value::String).collect()),
    );
    if state.get("selectionFallback").is_none() {
        state.insert("selectionFallback".to_owned(), json!("fail"));
    }
    write_json_object(&agents_state_path(paths), &state)?;
    Ok(())
}

fn apply_plugin(paths: &ExtensionPaths, item: &SyncItem, overwriting: bool) -> Result<(), String> {
    let directory_name = item.meta["directoryName"]
        .as_str()
        .and_then(sanitize_segment)
        .unwrap_or_else(|| item.key.replace(['@', ':', '/'], "_"));
    let plugin_id = item.meta["pluginId"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}@inline", item.name));
    let root = user_plugins_root(paths);
    let target = root.join(&directory_name);
    let backup_data = if overwriting {
        let data_dir = target.join("data");
        if data_dir.is_dir() {
            let temp = root.join(format!(".data-preserve-{}", unique_token()));
            fs::rename(&data_dir, &temp).ok();
            Some(temp)
        } else {
            None
        }
    } else {
        None
    };
    let staging = root.join(format!(".import-{}", unique_token()));
    let result = (|| -> Result<(), String> {
        for (relative, bytes) in &item.files {
            let relative_path = safe_relative_path(relative)
                .ok_or_else(|| format!("插件文件路径非法：{relative}"))?;
            let destination = staging.join(relative_path);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|error| format!("创建插件目录失败：{error}"))?;
            }
            fs::write(&destination, bytes).map_err(|error| format!("写入插件文件失败：{error}"))?;
        }
        fs::create_dir_all(&root).map_err(|error| format!("创建插件根失败：{error}"))?;
        if target.exists() {
            fs::remove_dir_all(&target).map_err(|error| format!("替换旧插件失败：{error}"))?;
        }
        fs::rename(&staging, &target).map_err(|error| format!("提交插件失败：{error}"))?;
        if let Some(data_dir) = &backup_data {
            let _ = fs::create_dir_all(target.join("data"));
            let _ = fs::rename(data_dir, target.join("data"));
        }
        let mut config = read_config(paths)?;
        let plugins = config
            .entry("plugins".to_owned())
            .or_insert_with(|| json!({"dirs": [], "enabledPlugins": {}}));
        let Some(plugins_object) = plugins.as_object_mut() else {
            return Err("配置中的 plugins 字段不是对象".to_owned());
        };
        let dirs_value = plugins_object
            .entry("dirs".to_owned())
            .or_insert_with(|| json!([]));
        let Some(dirs) = dirs_value.as_array_mut() else {
            return Err("plugins.dirs 不是数组".to_owned());
        };
        let root_string = root.to_string_lossy().into_owned();
        if !dirs
            .iter()
            .any(|entry| entry.as_str().map(PathBuf::from).is_some_and(|p| p == root))
            && root.exists()
        {
            dirs.push(json!(root_string));
        }
        let enabled_map = plugins_object
            .entry("enabledPlugins".to_owned())
            .or_insert_with(|| json!({}));
        let Some(enabled_map) = enabled_map.as_object_mut() else {
            return Err("plugins.enabledPlugins 不是对象".to_owned());
        };
        let enabled = if overwriting {
            enabled_map
                .get(&plugin_id)
                .and_then(Value::as_bool)
                .unwrap_or(item.enabled)
        } else {
            item.enabled
        };
        enabled_map.insert(plugin_id, json!(enabled));
        write_json_object(&paths.user_config_path(), &config)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
        if let Some(data_dir) = backup_data {
            let _ = fs::create_dir_all(target.join("data"));
            let _ = fs::rename(data_dir, target.join("data"));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(label: &str) -> (ExtensionPaths, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "nibi-data-sync-{label}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let home = root.join("home");
        let storage = home.join(".nibi");
        let workspace = root.join("workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&storage).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let paths = ExtensionPaths::from_roots(&home, &storage, &workspace);
        (paths, root)
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn export_import_round_trips_six_categories_and_keeps_target_only_items() {
        let (source, source_root) = temp_paths("source");
        write(
            &source.home().join(".nibi/skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\n---\n\nBody\n",
        );
        write(&source.home().join(".nibi/commands/review.md"), "Review it");
        write(
            &source.home().join(".nibi/plugins/local/plugin.json"),
            r#"{"name":"local","version":"1.0.0"}"#,
        );
        write(
            &source.home().join(".nibi/plugins/local/data/cache.txt"),
            "private",
        );
        write(
            &source.storage_root().join("agents/helper.md"),
            "---\nname: helper\ndescription: Help\n---\n\nHelp prompt\n",
        );
        write(
            &source.user_config_path(),
            r#"{
                "mcp": {"servers": {"docs": {"command": "node", "args": ["server.js"]}}},
                "hooks": {"enabled": true, "events": {"SessionStart": [{"matcher": "x", "hooks": [{"type": "command", "command": "echo hi", "enabled": true}]}]}},
                "plugins": {"dirs": [SERVER_PLUGIN_DIR], "enabledPlugins": {"local@inline": true}}
            }"#
            .replace("SERVER_PLUGIN_DIR", &json!(source.home().join(".nibi/plugins").to_string_lossy()).to_string())
            .as_str(),
        );

        let archive = source_root.join("sync.zip");
        let exported = export_sync_archive(&source, &SyncCategory::ALL, &archive).expect("export");
        assert_eq!(exported.total_items, 6);

        // 目标端已有独有条目，不应被删除。
        let (target, target_root) = temp_paths("target");
        write(&target.home().join(".nibi/commands/keep.md"), "Keep me");
        let imported = import_sync_archive(
            &target,
            &archive,
            &SyncCategory::ALL,
            ImportMode::CreateOnly,
        )
        .expect("import");
        assert_eq!(imported.failed, 0, "{:?}", imported.items);
        assert_eq!(imported.created, 6, "{:?}", imported.items);
        assert!(target.home().join(".nibi/commands/keep.md").is_file());
        assert!(target.home().join(".nibi/skills/demo/SKILL.md").is_file());
        assert!(target.home().join(".nibi/commands/review.md").is_file());
        assert!(
            target
                .home()
                .join(".nibi/plugins/local/plugin.json")
                .is_file()
        );
        assert!(
            !target
                .home()
                .join(".nibi/plugins/local/data/cache.txt")
                .exists()
        );
        assert!(target.storage_root().join("agents/helper.md").is_file());
        let target_config = read_config(&target).unwrap();
        assert_eq!(
            target_config["mcp"]["servers"]["docs"]["command"],
            json!("node")
        );
        assert!(target_config["hooks"]["events"]["SessionStart"].is_array());
        assert!(target_config["plugins"]["dirs"].as_array().unwrap().len() == 1);

        // createOnly 再导入全部冲突。
        let again = import_sync_archive(
            &target,
            &archive,
            &SyncCategory::ALL,
            ImportMode::CreateOnly,
        )
        .expect("again");
        assert_eq!(again.conflicts, 6);
        assert_eq!(again.created, 0);

        // 覆盖模式成功；修改目标技能后哈希不一致应冲突。
        let overwrite =
            import_sync_archive(&target, &archive, &SyncCategory::ALL, ImportMode::Overwrite)
                .expect("overwrite");
        assert_eq!(overwrite.updated, 6, "{:?}", overwrite.items);
        write(&target.home().join(".nibi/skills/demo/SKILL.md"), "changed");
        let drifted = import_sync_archive(
            &target,
            &archive,
            &[SyncCategory::Skills],
            ImportMode::Overwrite,
        )
        .expect("drift");
        assert_eq!(drifted.conflicts, 1);
        let _ = fs::remove_dir_all(source_root);
        let _ = fs::remove_dir_all(target_root);
    }

    #[test]
    fn import_rejects_bad_paths_and_hash_mismatch() {
        let (paths, root) = temp_paths("bad");
        let mut manifest = json!({
            "formatVersion": 1,
            "exportedAt": 1,
            "categories": ["skills"],
            "items": {"skills": [{
                "key": "x",
                "name": "x",
                "enabled": true,
                "hash": "bad",
                "meta": {"directoryName": "x"},
                "files": ["SKILL.md"]
            }]}
        });
        let archive_path = root.join("bad.zip");
        {
            let file = fs::File::create(&archive_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file("manifest.json", options).unwrap();
            writer
                .write_all(serde_json::to_string(&manifest).unwrap().as_bytes())
                .unwrap();
            writer
                .start_file("files/skills/0/SKILL.md", options)
                .unwrap();
            writer.write_all(b"# x").unwrap();
            writer.finish().unwrap();
        }
        let result = import_sync_archive(
            &paths,
            &archive_path,
            &[SyncCategory::Skills],
            ImportMode::CreateOnly,
        )
        .unwrap();
        assert_eq!(result.failed, 1);
        assert!(result.items[0].message.as_deref().unwrap().contains("哈希"));

        // 路径穿越条目直接拒绝整包。
        let bad_path_zip = root.join("escape.zip");
        {
            let file = fs::File::create(&bad_path_zip).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            writer.start_file("manifest.json", options).unwrap();
            manifest["items"]["skills"][0]["files"] = json!(["../escape.md"]);
            writer
                .write_all(serde_json::to_string(&manifest).unwrap().as_bytes())
                .unwrap();
            writer.start_file("../escape.md", options).unwrap();
            writer.write_all(b"x").unwrap();
            writer.finish().unwrap();
        }
        let error = import_sync_archive(
            &paths,
            &bad_path_zip,
            &[SyncCategory::Skills],
            ImportMode::CreateOnly,
        )
        .unwrap_err();
        assert!(error.contains("非法路径"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn overwrite_preserves_target_enabled_state_and_plugin_data() {
        let (source, source_root) = temp_paths("source2");
        write(
            &source.home().join(".nibi/skills/demo/SKILL.md"),
            "---
name: demo
description: d
---

Body
",
        );
        write(
            &source.home().join(".nibi/plugins/local/plugin.json"),
            r#"{"name":"local","version":"1.0.0"}"#,
        );
        write(
            &source.home().join(".nibi/plugins/local/data/keep.txt"),
            "cache",
        );
        write(
            &source.user_config_path(),
            &json!({"plugins": {"dirs": [source.home().join(".nibi/plugins").to_string_lossy()], "enabledPlugins": {"local@inline": true}}}).to_string(),
        );
        let archive = source_root.join("sync.zip");
        export_sync_archive(
            &source,
            &[SyncCategory::Skills, SyncCategory::Plugins],
            &archive,
        )
        .unwrap();
        let (target, target_root) = temp_paths("target2");
        let skill_content = "---
name: demo
description: d
---

Body
";
        write(
            &target.home().join(".nibi/skills/demo/SKILL.md"),
            skill_content,
        );
        write(
            &target.home().join(".nibi/plugins/local/plugin.json"),
            r#"{"name":"local","version":"1.0.0"}"#,
        );
        write(
            &target.home().join(".nibi/plugins/local/data/keep.txt"),
            "keep",
        );
        let skill_path = normalized_path_key(&target.home().join(".nibi/skills/demo/SKILL.md"));
        let mut config = read_config(&target).unwrap();
        config.insert(
            "skills".to_owned(),
            json!({skill_path.clone(): {"enable": false}}),
        );
        config.insert(
            "plugins".to_owned(),
            json!({"dirs": [target.home().join(".nibi/plugins").to_string_lossy()], "enabledPlugins": {"local@inline": false}}),
        );
        write_json_object(&target.user_config_path(), &config).unwrap();
        let summary = import_sync_archive(
            &target,
            &archive,
            &[SyncCategory::Skills, SyncCategory::Plugins],
            ImportMode::Overwrite,
        )
        .unwrap();
        assert_eq!(summary.updated, 2, "{:?}", summary.items);
        assert_eq!(summary.conflicts, 0, "{:?}", summary.items);
        let config = read_config(&target).unwrap();
        assert_eq!(config["skills"][&skill_path]["enable"], json!(false));
        assert_eq!(
            config["plugins"]["enabledPlugins"]["local@inline"],
            json!(false)
        );
        assert_eq!(
            fs::read_to_string(target.home().join(".nibi/plugins/local/data/keep.txt")).unwrap(),
            "keep"
        );
        let _ = fs::remove_dir_all(source_root);
        let _ = fs::remove_dir_all(target_root);
    }
}
