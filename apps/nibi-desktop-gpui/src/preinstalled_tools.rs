//! 预装工具管理引擎（W2-09 / AC-P1-16）。
//!
//! 移植旧桌面 `desktopPreinstalledTools*` 与 `@nibi/shared/preinstalled-tools` 的契约：
//! - 本地清单 `<数据根>/preinstalled-tools/<release>/catalog.json`（含 sha256 sidecar 与
//!   fail-safe：清单缺失/损坏一律按“归属未知”处理，绝不回收入口或目录）；
//! - 内置 catalog（随包静态资产 `assets/preinstalled_tools_catalog.json`）与可装区状态；
//! - CDN 下载事务（多候选、大小守卫、sha256、磁盘空间预检、失败分类、原子发布）；
//! - 安装事务（解包/占位改写/必备文件/发布/运行检查/入口/清单登记/回滚）；
//! - 入口撤下（Windows 运行中的 `.exe` 改名到 `.retired`）；
//! - 内核/会话环境注入（`NIBI_PREINSTALLED_TOOLS_AVAILABLE=1` + PATH 前置 bin）；
//! - 许可清单与数学建模插件工具识别。
//!
//! 状态权威：磁盘上的 catalog.json 与归档文件是唯一事实来源；本模块不缓存状态，
//! GPUI UI 每次打开或每次安装完成后重新读取快照。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const AVAILABLE_ENV: &str = "NIBI_PREINSTALLED_TOOLS_AVAILABLE";
pub const CDN_BASE_URL_ENV: &str = "NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL";
pub const ENTRY_SHIM_ENV: &str = "NIBI_PREINSTALLED_ENTRY_SHIM";
pub const DEFAULT_CDN_BASE_URL: &str = "https://dl.nibistudio.cn";
pub const CATALOG_FILE_NAME: &str = "catalog.json";
pub const CATALOG_CHECKSUM_SUFFIX: &str = ".sha256";
pub const CATALOG_SIGNATURE_SUFFIX: &str = ".sig";
pub const CATALOG_PUBLIC_KEY_PEM: &str = "";
pub const CATALOG_UNAVAILABLE_ERROR: &str =
    "预装工具清单不可用：工具归属未知，未回收任何入口或目录";
pub const SHIM_BINARY_NAME: &str = "nibi-preinstalled-entry-shim.exe";
pub const MATH_MODELING_PLUGIN_ID: &str = "math-modeling@nibi-official";

const BUILTIN_CATALOG_JSON: &str = include_str!("../assets/preinstalled_tools_catalog.json");
const LICENSES_JSON: &str = include_str!("../assets/preinstalled_tools_licenses.json");
const RETIRED_DIR: &str = ".retired";
const MAX_CHECK_OUTPUT_CHARS: usize = 8_000;
const MAX_TAR_PATH_BYTES: usize = 64 * 1024;

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn unique_token() -> String {
    let counter = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos:x}-{counter}", std::process::id())
}

fn log_warn(message: &str) {
    crate::logging::warn("preinstalled-tools", message);
}

fn log_info(message: &str) {
    crate::logging::info("preinstalled-tools", message);
}

// ── 发布身份与路径 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    Production,
    Preview,
    Development,
}

impl Release {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Preview => "preview",
            Self::Development => "development",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "production" => Some(Self::Production),
            "preview" => Some(Self::Preview),
            "development" => Some(Self::Development),
            _ => None,
        }
    }
}

/// `runtimeEnv`（`NIBI_RUNTIME_ENV`，缺省 production）+ 安装包身份（`NIBI_PRODUCT_FLAVOR`）。
pub fn resolve_release(runtime_env: Option<&str>, product_flavor: Option<&str>) -> Release {
    let runtime = runtime_env
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "production".to_owned());
    if runtime == "development" || runtime == "test" {
        return Release::Development;
    }
    if product_flavor
        .map(|value| value.trim().eq_ignore_ascii_case("preview"))
        .unwrap_or(false)
    {
        Release::Preview
    } else {
        Release::Production
    }
}

pub fn resolve_release_from_env(env: &[(String, String)]) -> Release {
    resolve_release(
        lookup_env(env, "NIBI_RUNTIME_ENV"),
        lookup_env(env, "NIBI_PRODUCT_FLAVOR"),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreinstalledPaths {
    pub root_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub tools_dir: PathBuf,
}

pub fn resolve_paths(data_root: &Path, release: Release) -> Result<PreinstalledPaths, String> {
    if !data_root.is_absolute() {
        return Err("预装工具数据根目录必须是绝对路径".to_owned());
    }
    let root_dir = data_root.join("preinstalled-tools").join(release.as_str());
    Ok(PreinstalledPaths {
        bin_dir: root_dir.join("bin"),
        tools_dir: root_dir.join("tools"),
        root_dir,
    })
}

pub fn preinstalled_tools_bin_dir(data_root: &Path, release: Release) -> PathBuf {
    data_root
        .join("preinstalled-tools")
        .join(release.as_str())
        .join("bin")
}

fn lookup_env<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .find(|(key, _)| key == name)
        .or_else(|| env.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

pub fn current_env_pairs() -> Vec<(String, String)> {
    std::env::vars().collect()
}

// ── 契约类型 ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryForm {
    Script,
    Shim,
}

impl EntryForm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Shim => "shim",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "script" => Ok(Self::Script),
            "shim" => Ok(Self::Shim),
            other => Err(format!("未知入口形态: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryEnvAction {
    Set,
    Default,
    Unset,
}

impl EntryEnvAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Set => "set",
            Self::Default => "default",
            Self::Unset => "unset",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "set" => Ok(Self::Set),
            "default" => Ok(Self::Default),
            "unset" => Ok(Self::Unset),
            other => Err(format!("未知环境动作: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryEnvSpec {
    pub name: String,
    pub action: EntryEnvAction,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub name: String,
    pub target: String,
    pub args: Vec<String>,
    pub env: Vec<EntryEnvSpec>,
    pub form: EntryForm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSpec {
    pub format: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTool {
    pub tool_id: String,
    pub display_name: String,
    pub version: String,
    pub install_dir: String,
    pub entries: Vec<CatalogEntry>,
    pub download: Option<ArchiveSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogFile {
    pub schema_version: u32,
    pub tools: Vec<CatalogTool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewriteSpec {
    pub path: String,
    pub placeholder: String,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeCheck {
    pub entry: String,
    pub args: Vec<String>,
    pub expected_output: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinResource {
    pub tool_id: String,
    pub display_name: String,
    pub resource_id: String,
    pub version: String,
    pub platforms: Vec<(String, String)>,
    pub binary_arch: String,
    pub installed_size_bytes: u64,
    pub required_files: Vec<String>,
    pub rewrite: Vec<RewriteSpec>,
    pub entries: Vec<CatalogEntry>,
    pub runtime_checks: Vec<RuntimeCheck>,
    pub download: ArchiveSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinTool {
    pub tool_id: String,
    pub display_name: String,
    pub resources: Vec<BuiltinResource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseEntry {
    pub tool_id: String,
    pub display_name: String,
    pub license: String,
    pub source_url: String,
    pub obligations: String,
}

// ── 纯工具函数 ─────────────────────────────────────────────────────────────────

pub fn host_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

pub fn host_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn is_valid_archive_path(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('\0')
        && !value.contains('\\')
        && !value.contains(':')
        && value
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn entry_files(name: &str, form: EntryForm) -> Vec<String> {
    match form {
        EntryForm::Script => vec![name.to_owned()],
        EntryForm::Shim => vec![format!("{name}.shim"), format!("{name}.exe")],
    }
}

pub fn entry_removal_files(name: &str, platform: &str) -> Vec<String> {
    if platform == "win32" {
        vec![
            name.to_owned(),
            format!("{name}.shim"),
            format!("{name}.exe"),
        ]
    } else {
        vec![name.to_owned()]
    }
}

// ── JSON 解析与校验 ────────────────────────────────────────────────────────────

fn require_object<'a>(value: &'a Value, label: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{label} 必须是对象"))
}

fn require_str(object: &Map<String, Value>, key: &str, label: &str) -> Result<String, String> {
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{label} 缺少字符串字段 {key}"))?;
    Ok(value.to_owned())
}

fn optional_str_array(object: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("字段 {key} 必须是字符串数组"))
            })
            .collect(),
        Some(_) => Err(format!("字段 {key} 必须是字符串数组")),
    }
}

fn parse_env_specs(value: Option<&Value>) -> Result<Vec<EntryEnvSpec>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| "env 必须是数组".to_owned())?;
    let mut specs = Vec::with_capacity(items.len());
    for item in items {
        let object = require_object(item, "env 条目")?;
        let name = require_str(object, "name", "env 条目")?;
        let action = EntryEnvAction::parse(&require_str(object, "action", "env 条目")?)?;
        let value = match object.get("value") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err("env 条目的 value 必须是字符串".to_owned()),
        };
        specs.push(EntryEnvSpec {
            name,
            action,
            value,
        });
    }
    Ok(specs)
}

fn parse_catalog_entries(value: &Value) -> Result<Vec<CatalogEntry>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "entries 必须是数组".to_owned())?;
    if items.is_empty() {
        return Err("entries 不能为空".to_owned());
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let object = require_object(item, "entry")?;
        let form = match object.get("form").and_then(Value::as_str) {
            Some(value) => EntryForm::parse(value)?,
            None => EntryForm::Script,
        };
        entries.push(CatalogEntry {
            name: require_str(object, "name", "entry")?,
            target: require_str(object, "target", "entry")?,
            args: optional_str_array(object, "args")?,
            env: parse_env_specs(object.get("env"))?,
            form,
        });
    }
    Ok(entries)
}

fn parse_archive_spec(value: &Value, label: &str) -> Result<ArchiveSpec, String> {
    let object = require_object(value, label)?;
    let format = require_str(object, "format", label)?;
    if format != "tar.gz" {
        return Err(format!("不支持的归档格式: {format}"));
    }
    let size_bytes = object
        .get("sizeBytes")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{label} 缺少正的 sizeBytes"))?;
    let sha256 = require_str(object, "sha256", label)?.to_ascii_lowercase();
    if !is_valid_sha256_hex(&sha256) {
        return Err(format!("{label} 的 sha256 不合法"));
    }
    let path = require_str(object, "path", label)?;
    if !is_valid_archive_path(&path) {
        return Err(format!("{label} 的下载路径不合法: {path}"));
    }
    Ok(ArchiveSpec {
        format,
        size_bytes,
        sha256,
        path,
    })
}

fn parse_catalog_tool(value: &Value) -> Result<CatalogTool, String> {
    let object = require_object(value, "本地清单工具")?;
    let entries = parse_catalog_entries(
        object
            .get("entries")
            .ok_or_else(|| "本地清单工具缺少 entries".to_owned())?,
    )?;
    let download = match object.get("download") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_archive_spec(value, "download")?),
    };
    Ok(CatalogTool {
        tool_id: require_str(object, "toolId", "本地清单工具")?,
        display_name: require_str(object, "displayName", "本地清单工具")?,
        version: require_str(object, "version", "本地清单工具")?,
        install_dir: require_str(object, "installDir", "本地清单工具")?,
        entries,
        download,
    })
}

pub fn parse_catalog_file(raw: &str) -> Result<CatalogFile, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("清单 JSON 无法解析: {error}"))?;
    let object = require_object(&value, "本地清单")?;
    let schema_version = object
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(|| "清单缺少 schemaVersion".to_owned())?;
    if schema_version != 1 {
        return Err(format!("不支持的清单 schemaVersion: {schema_version}"));
    }
    let tools_value = object
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| "清单 tools 必须是数组".to_owned())?;
    let tools = tools_value
        .iter()
        .map(parse_catalog_tool)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CatalogFile {
        schema_version: 1,
        tools,
    })
}

fn catalog_entry_to_json(entry: &CatalogEntry) -> Value {
    json!({
        "name": entry.name,
        "target": entry.target,
        "args": entry.args,
        "env": entry.env.iter().map(|spec| match &spec.value {
            Some(value) => json!({"name": spec.name, "action": spec.action.as_str(), "value": value}),
            None => json!({"name": spec.name, "action": spec.action.as_str()}),
        }).collect::<Vec<_>>(),
        "form": entry.form.as_str(),
    })
}

fn archive_spec_to_json(spec: &ArchiveSpec) -> Value {
    json!({
        "format": spec.format,
        "sizeBytes": spec.size_bytes,
        "sha256": spec.sha256,
        "path": spec.path,
    })
}

pub fn catalog_file_to_json(catalog: &CatalogFile) -> Value {
    json!({
        "schemaVersion": catalog.schema_version,
        "tools": catalog.tools.iter().map(|tool| {
            let mut object = json!({
                "toolId": tool.tool_id,
                "displayName": tool.display_name,
                "version": tool.version,
                "installDir": tool.install_dir,
                "entries": tool.entries.iter().map(catalog_entry_to_json).collect::<Vec<_>>(),
            });
            if let Some(download) = &tool.download {
                object["download"] = archive_spec_to_json(download);
            }
            object
        }).collect::<Vec<_>>(),
    })
}

pub fn serialize_catalog_file(catalog: &CatalogFile) -> String {
    let mut text = serde_json::to_string_pretty(&catalog_file_to_json(catalog))
        .unwrap_or_else(|_| "{}".to_owned());
    text.push('\n');
    text
}

pub fn parse_builtin_catalog(raw: &str) -> Result<Vec<BuiltinTool>, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| format!("内置 catalog JSON 无法解析: {error}"))?;
    let tools_value = value
        .as_array()
        .ok_or_else(|| "内置 catalog 必须是数组".to_owned())?;
    let mut tools = Vec::with_capacity(tools_value.len());
    for tool_value in tools_value {
        let object = require_object(tool_value, "内置工具")?;
        let resources_value = object
            .get("resources")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .ok_or_else(|| "内置工具缺少 resources".to_owned())?;
        let mut resources = Vec::with_capacity(resources_value.len());
        for resource_value in resources_value {
            let resource_object = require_object(resource_value, "内置资源")?;
            let platforms = resource_object
                .get("platforms")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| "内置资源缺少 platforms".to_owned())?
                .iter()
                .map(|platform| {
                    let platform = require_object(platform, "platform")?;
                    Ok((
                        require_str(platform, "platform", "platform")?,
                        require_str(platform, "arch", "platform")?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let rewrite = resource_object
                .get("rewrite")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            let item = require_object(item, "rewrite")?;
                            Ok(RewriteSpec {
                                path: require_str(item, "path", "rewrite")?,
                                placeholder: require_str(item, "placeholder", "rewrite")?,
                                mode: require_str(item, "mode", "rewrite")?,
                            })
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
                .transpose()?
                .unwrap_or_default();
            let runtime_checks = resource_object
                .get("runtimeChecks")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| "内置资源缺少 runtimeChecks".to_owned())?
                .iter()
                .map(|item| {
                    let item = require_object(item, "runtimeCheck")?;
                    let timeout_ms = item
                        .get("timeoutMs")
                        .and_then(Value::as_u64)
                        .filter(|value| *value > 0)
                        .ok_or_else(|| "runtimeCheck 缺少 timeoutMs".to_owned())?;
                    Ok(RuntimeCheck {
                        entry: require_str(item, "entry", "runtimeCheck")?,
                        args: optional_str_array(item, "args")?,
                        expected_output: require_str(item, "expectedOutput", "runtimeCheck")?,
                        timeout_ms,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let required_files = optional_str_array(resource_object, "requiredFiles")?;
            if required_files.is_empty() {
                return Err("内置资源 requiredFiles 不能为空".to_owned());
            }
            resources.push(BuiltinResource {
                tool_id: require_str(resource_object, "toolId", "内置资源")?,
                display_name: resource_object
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                resource_id: require_str(resource_object, "resourceId", "内置资源")?,
                version: require_str(resource_object, "version", "内置资源")?,
                platforms,
                binary_arch: require_str(resource_object, "binaryArch", "内置资源")?,
                installed_size_bytes: resource_object
                    .get("installedSizeBytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                required_files,
                rewrite,
                entries: parse_catalog_entries(
                    resource_object
                        .get("entries")
                        .ok_or_else(|| "内置资源缺少 entries".to_owned())?,
                )?,
                runtime_checks,
                download: parse_archive_spec(
                    resource_object
                        .get("download")
                        .ok_or_else(|| "内置资源缺少 download".to_owned())?,
                    "download",
                )?,
            });
        }
        tools.push(BuiltinTool {
            tool_id: require_str(object, "toolId", "内置工具")?,
            display_name: require_str(object, "displayName", "内置工具")?,
            resources,
        });
    }
    Ok(tools)
}

pub fn builtin_catalog() -> Option<&'static Vec<BuiltinTool>> {
    static CACHE: OnceLock<Option<Vec<BuiltinTool>>> = OnceLock::new();
    CACHE
        .get_or_init(|| match parse_builtin_catalog(BUILTIN_CATALOG_JSON) {
            Ok(tools) => Some(tools),
            Err(error) => {
                log_warn(&format!("内置 catalog 无法装配，安装已禁用: {error}"));
                None
            }
        })
        .as_ref()
}

pub fn match_builtin_resource<'a>(
    tool: &'a BuiltinTool,
    platform: &str,
    arch: &str,
) -> Option<&'a BuiltinResource> {
    tool.resources.iter().find(|resource| {
        resource
            .platforms
            .iter()
            .any(|(candidate, candidate_arch)| candidate == platform && candidate_arch == arch)
    })
}

// ── 许可清单 ───────────────────────────────────────────────────────────────────

pub fn parse_licenses(raw: &str) -> Result<Vec<LicenseEntry>, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("许可清单 JSON 无法解析: {error}"))?;
    let items = value
        .as_array()
        .ok_or_else(|| "许可清单必须是数组".to_owned())?;
    items
        .iter()
        .map(|item| {
            let object = require_object(item, "许可条目")?;
            Ok(LicenseEntry {
                tool_id: require_str(object, "toolId", "许可条目")?,
                display_name: require_str(object, "displayName", "许可条目")?,
                license: require_str(object, "license", "许可条目")?,
                source_url: require_str(object, "sourceUrl", "许可条目")?,
                obligations: require_str(object, "obligations", "许可条目")?,
            })
        })
        .collect()
}

pub fn licenses() -> Option<&'static Vec<LicenseEntry>> {
    static CACHE: OnceLock<Option<Vec<LicenseEntry>>> = OnceLock::new();
    CACHE
        .get_or_init(|| match parse_licenses(LICENSES_JSON) {
            Ok(entries) => Some(entries),
            Err(error) => {
                log_warn(&format!("许可清单无法装配: {error}"));
                None
            }
        })
        .as_ref()
}

pub fn license_for(tool_id: &str) -> Option<&'static LicenseEntry> {
    licenses().and_then(|entries| entries.iter().find(|entry| entry.tool_id == tool_id))
}

// ── 清单完整性、原子写与本地清单读取 ──────────────────────────────────────────

pub fn compute_catalog_checksum(content: &[u8]) -> String {
    sha256_hex(content)
}

pub fn verify_catalog_integrity(content: &[u8], sidecar: &str) -> Result<(), String> {
    let declared = sidecar.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&declared) {
        return Err("checksum sidecar 不是合法的 sha256 摘要".to_owned());
    }
    let actual = compute_catalog_checksum(content);
    if actual == declared {
        Ok(())
    } else {
        Err(format!("清单内容与 checksum sidecar 不一致 ({actual})"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureOutcome {
    Verified,
    Unavailable,
    Rejected,
}

/// 非对称签名验签骨架：公钥未配置时如实返回 `Unavailable`（调用方按无签名清单降级）。
pub fn verify_catalog_signature(
    _content: &[u8],
    _signature_base64: &str,
    public_key_pem: &str,
) -> SignatureOutcome {
    if public_key_pem.trim().is_empty() {
        return SignatureOutcome::Unavailable;
    }
    // 本仓尚未接入验签实现：配置了公钥也不能假装通过，按拒绝处理（fail-closed）。
    SignatureOutcome::Rejected
}

fn read_guard_file(root_dir: &Path, suffix: &str) -> Result<Option<String>, String> {
    let path = root_dir.join(format!("{CATALOG_FILE_NAME}{suffix}"));
    match fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "读取清单保护文件失败（{}）: {error}",
            path.display()
        )),
    }
}

fn verify_catalog_guards_once(root_dir: &Path, raw: &[u8]) -> Result<(), String> {
    let checksum = read_guard_file(root_dir, CATALOG_CHECKSUM_SUFFIX)?;
    if let Some(sidecar) = checksum.as_deref() {
        verify_catalog_integrity(raw, sidecar)?;
    }
    let signature = read_guard_file(root_dir, CATALOG_SIGNATURE_SUFFIX)?;
    if let Some(signature) = signature.as_deref() {
        match verify_catalog_signature(raw, signature, CATALOG_PUBLIC_KEY_PEM) {
            SignatureOutcome::Rejected => return Err("清单签名校验失败".to_owned()),
            SignatureOutcome::Unavailable => {
                log_warn("catalog signature present but public key not configured; degrading");
            }
            SignatureOutcome::Verified => {}
        }
    }
    Ok(())
}

/// 装配本地清单：`Ok(None)` = 文件不存在（从未登记）；`Err` = 存在但损坏/不可读/校验失败。
pub fn load_local_catalog(root_dir: &Path) -> Result<Option<CatalogFile>, String> {
    let catalog_path = root_dir.join(CATALOG_FILE_NAME);
    let raw = match fs::read(&catalog_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取本地清单失败: {error}")),
    };
    if let Err(first) = verify_catalog_guards_once(root_dir, &raw) {
        // 写方先写 catalog.json 再写 sidecar/sig：重读一次吸收跨文件更新的竞态窗口。
        let raw_retry = match fs::read(&catalog_path) {
            Ok(bytes) => bytes,
            Err(error) => return Err(format!("重读本地清单失败: {error}")),
        };
        if let Err(second) = verify_catalog_guards_once(root_dir, &raw_retry) {
            log_warn(&format!("本地清单校验失败（{first} / {second}）"));
            return Err(second);
        }
        let text =
            String::from_utf8(raw_retry).map_err(|error| format!("清单不是 UTF-8: {error}"))?;
        return parse_catalog_file(&text).map(Some);
    }
    let text = String::from_utf8(raw).map_err(|error| format!("清单不是 UTF-8: {error}"))?;
    parse_catalog_file(&text).map(Some)
}

pub fn atomic_write(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("创建目录失败（{}）: {error}", directory.display()))?;
    let temporary = directory.join(format!(".{name}-{}", unique_token()));
    let result = (|| -> Result<(), String> {
        fs::write(&temporary, bytes).map_err(|error| format!("写临时文件失败: {error}"))?;
        fs::rename(&temporary, directory.join(name))
            .map_err(|error| format!("原子替换失败: {error}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub fn write_catalog_with_integrity(root_dir: &Path, catalog: &CatalogFile) -> Result<(), String> {
    let content = serialize_catalog_file(catalog);
    write_catalog_text_with_integrity(root_dir, &content)
}

pub fn write_catalog_text_with_integrity(root_dir: &Path, content: &str) -> Result<(), String> {
    atomic_write(root_dir, CATALOG_FILE_NAME, content.as_bytes())?;
    let checksum = format!("{}\n", compute_catalog_checksum(content.as_bytes()));
    if let Err(error) = atomic_write(
        root_dir,
        &format!("{CATALOG_FILE_NAME}{CATALOG_CHECKSUM_SUFFIX}"),
        checksum.as_bytes(),
    ) {
        // sidecar 写失败时删掉旧 sidecar，按「无签名清单」降级，而不是留下失配校验值。
        log_warn(&format!(
            "写清单 checksum sidecar 失败，降级为无签名清单: {error}"
        ));
        let _ =
            fs::remove_file(root_dir.join(format!("{CATALOG_FILE_NAME}{CATALOG_CHECKSUM_SUFFIX}")));
    }
    Ok(())
}

// ── 状态快照 ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledEntryState {
    pub name: String,
    pub target: String,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledToolState {
    pub tool_id: String,
    pub display_name: String,
    pub version: String,
    pub install_dir: String,
    pub entries: Vec<InstalledEntryState>,
    pub entry_out_of_sync: bool,
    pub downloadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallableTool {
    pub tool_id: String,
    pub display_name: String,
    pub version: String,
    pub resource_id: String,
    pub status: String,
    pub download_size_bytes: u64,
    pub installed_size_bytes: u64,
}

impl InstallableTool {
    pub fn to_json(&self) -> Value {
        json!({
            "toolId": self.tool_id,
            "displayName": self.display_name,
            "version": self.version,
            "resourceId": self.resource_id,
            "status": self.status,
            "downloadSizeBytes": self.download_size_bytes,
            "installedSizeBytes": self.installed_size_bytes,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsState {
    pub bin_dir: String,
    pub catalog_available: bool,
    pub cdn_configured: bool,
    pub tools: Option<Vec<InstalledToolState>>,
    pub installable: Vec<InstallableTool>,
    pub unmanaged_entry_names: Vec<String>,
}

impl ToolsState {
    pub fn to_json(&self) -> Value {
        json!({
            "binDir": self.bin_dir,
            "catalogAvailable": self.catalog_available,
            "cdnConfigured": self.cdn_configured,
            "tools": self.tools.as_ref().map(|tools| tools.iter().map(|tool| json!({
                "toolId": tool.tool_id,
                "displayName": tool.display_name,
                "version": tool.version,
                "installDir": tool.install_dir,
                "entries": tool.entries.iter().map(|entry| json!({
                    "name": entry.name,
                    "target": entry.target,
                    "present": entry.present,
                })).collect::<Vec<_>>(),
                "entryOutOfSync": tool.entry_out_of_sync,
                "downloadable": tool.downloadable,
            })).collect::<Vec<_>>()),
            "installable": self.installable.iter().map(InstallableTool::to_json).collect::<Vec<_>>(),
            "unmanagedEntryNames": self.unmanaged_entry_names,
        })
    }
}

pub fn resolve_cdn_base_urls(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return vec![DEFAULT_CDN_BASE_URL.to_owned()];
    };
    let mut seen = BTreeSet::new();
    let mut urls = Vec::new();
    for candidate in raw.split(',') {
        let candidate = candidate.trim();
        if (candidate.starts_with("http://") || candidate.starts_with("https://"))
            && seen.insert(candidate.to_owned())
        {
            urls.push(candidate.to_owned());
        }
    }
    urls
}

pub fn compute_installable(
    catalog: Option<&CatalogFile>,
    builtin: &[BuiltinTool],
    platform: &str,
    arch: &str,
) -> Vec<InstallableTool> {
    let installed: BTreeMap<&str, &CatalogTool> = catalog
        .map(|catalog| {
            catalog
                .tools
                .iter()
                .map(|tool| (tool.tool_id.as_str(), tool))
                .collect()
        })
        .unwrap_or_default();
    let mut view = Vec::new();
    for tool in builtin {
        let Some(resource) = match_builtin_resource(tool, platform, arch) else {
            continue;
        };
        let record = installed.get(tool.tool_id.as_str());
        let status = match record {
            None => "install",
            Some(record) if record.version != resource.version => "update",
            Some(_) => "upToDate",
        };
        let display_name = if resource.display_name.trim().is_empty() {
            tool.display_name.clone()
        } else {
            resource.display_name.clone()
        };
        view.push(InstallableTool {
            tool_id: tool.tool_id.clone(),
            display_name,
            version: resource.version.clone(),
            resource_id: resource.resource_id.clone(),
            status: status.to_owned(),
            download_size_bytes: resource.download.size_bytes,
            installed_size_bytes: resource.installed_size_bytes,
        });
    }
    view
}

fn scan_bin_entry_names(bin_dir: &Path) -> BTreeSet<String> {
    let Ok(entries) = fs::read_dir(bin_dir) else {
        return BTreeSet::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        })
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.')).then_some(name)
        })
        .collect()
}

pub fn read_state_with_env(
    data_root: &Path,
    release: Release,
    env: &[(String, String)],
    platform: &str,
    arch: &str,
) -> Result<ToolsState, String> {
    let paths = resolve_paths(data_root, release)?;
    let catalog = match load_local_catalog(&paths.root_dir) {
        Ok(catalog) => catalog,
        Err(error) => {
            log_warn(&format!("本地清单不可用: {error}"));
            None
        }
    };
    let bin_entry_names = scan_bin_entry_names(&paths.bin_dir);
    let installable = builtin_catalog()
        .map(|builtin| compute_installable(catalog.as_ref(), builtin, platform, arch))
        .unwrap_or_default();
    let cdn_configured = !resolve_cdn_base_urls(lookup_env(env, CDN_BASE_URL_ENV)).is_empty();
    let Some(catalog) = catalog else {
        return Ok(ToolsState {
            bin_dir: paths.bin_dir.to_string_lossy().into_owned(),
            catalog_available: false,
            cdn_configured,
            tools: None,
            installable,
            unmanaged_entry_names: Vec::new(),
        });
    };
    let mut claimed = BTreeSet::new();
    let tools = catalog
        .tools
        .iter()
        .map(|tool| {
            let entries = tool
                .entries
                .iter()
                .map(|entry| {
                    let files = entry_files(&entry.name, entry.form);
                    for file in &files {
                        claimed.insert(file.clone());
                    }
                    InstalledEntryState {
                        name: entry.name.clone(),
                        target: entry.target.clone(),
                        present: files.iter().all(|file| bin_entry_names.contains(file)),
                    }
                })
                .collect::<Vec<_>>();
            InstalledToolState {
                tool_id: tool.tool_id.clone(),
                display_name: tool.display_name.clone(),
                version: tool.version.clone(),
                install_dir: tool.install_dir.clone(),
                entry_out_of_sync: entries.iter().any(|entry| !entry.present),
                entries,
                downloadable: tool.download.is_some(),
            }
        })
        .collect::<Vec<_>>();
    let unmanaged_entry_names = bin_entry_names
        .iter()
        .filter(|name| !claimed.contains(*name))
        .cloned()
        .collect();
    Ok(ToolsState {
        bin_dir: paths.bin_dir.to_string_lossy().into_owned(),
        catalog_available: true,
        cdn_configured,
        tools: Some(tools),
        installable,
        unmanaged_entry_names,
    })
}

pub fn read_state(data_root: &Path, release: Release) -> Result<ToolsState, String> {
    read_state_with_env(
        data_root,
        release,
        &current_env_pairs(),
        host_platform(),
        host_arch(),
    )
}

// ── 入口维护与移除 ─────────────────────────────────────────────────────────────

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("删除文件失败（{}）: {error}", path.display())),
    }
}

fn retire_preinstalled_executable(bin_dir: &Path, file: &str) -> Result<(), String> {
    let retired_dir = bin_dir.join(RETIRED_DIR);
    fs::create_dir_all(&retired_dir).map_err(|error| format!("创建 .retired 目录失败: {error}"))?;
    let lower = file.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    let retired = retired_dir.join(format!("{stem}-{}.exe", unique_token()));
    let source = bin_dir.join(file);
    match fs::rename(&source, &retired) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("撤下运行中的入口失败（{file}）: {error}")),
    }
    let _ = fs::remove_file(&retired);
    Ok(())
}

pub fn remove_entry_file(bin_dir: &Path, file: &str, platform: &str) -> Result<(), String> {
    if platform == "win32" && file.to_ascii_lowercase().ends_with(".exe") {
        return retire_preinstalled_executable(bin_dir, file);
    }
    remove_file_if_exists(&bin_dir.join(file))
}

pub fn clean_retired_entries(bin_dir: &Path) {
    let Ok(entries) = fs::read_dir(bin_dir.join(RETIRED_DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

pub fn remove_tool_entries(
    data_root: &Path,
    release: Release,
    tool_id: &str,
    platform: &str,
) -> Result<Value, String> {
    let paths = resolve_paths(data_root, release)?;
    let catalog = match load_local_catalog(&paths.root_dir) {
        Ok(Some(catalog)) => catalog,
        _ => return Err(CATALOG_UNAVAILABLE_ERROR.to_owned()),
    };
    let tool = catalog
        .tools
        .iter()
        .find(|candidate| candidate.tool_id == tool_id)
        .ok_or_else(|| format!("清单里没有这个工具：{tool_id}"))?;
    let mut removed_entry_names = Vec::new();
    for entry in &tool.entries {
        for file in entry_removal_files(&entry.name, platform) {
            remove_entry_file(&paths.bin_dir, &file, platform)?;
        }
        removed_entry_names.push(entry.name.clone());
    }
    clean_retired_entries(&paths.bin_dir);
    let remaining = CatalogFile {
        schema_version: catalog.schema_version,
        tools: catalog
            .tools
            .iter()
            .filter(|candidate| candidate.tool_id != tool_id)
            .cloned()
            .collect(),
    };
    if let Err(error) = write_catalog_with_integrity(&paths.root_dir, &remaining) {
        // 记录写失败不回滚已撤入口；状态里以 entryOutOfSync 如实呈现，重试幂等。
        log_warn(&format!("移除入口后更新本地清单失败: {error}"));
    }
    Ok(json!({
        "toolId": tool_id,
        "removedEntryNames": removed_entry_names,
    }))
}

// ── 下载事务 ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadErrorKind {
    Network,
    Interrupted,
    DiskSpace,
    Checksum,
    Catalog,
    Unsupported,
}

impl DownloadErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Interrupted => "interrupted",
            Self::DiskSpace => "disk-space",
            Self::Checksum => "checksum",
            Self::Catalog => "catalog",
            Self::Unsupported => "unsupported",
        }
    }

    fn depth(self) -> u8 {
        match self {
            Self::Network => 1,
            Self::Interrupted => 2,
            Self::Checksum => 3,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFailure {
    pub kind: DownloadErrorKind,
    pub message: String,
}

impl DownloadFailure {
    pub fn new(kind: DownloadErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPhase {
    Downloading,
    Verifying,
    Publishing,
}

impl DownloadPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Verifying => "verifying",
            Self::Publishing => "publishing",
        }
    }
}

pub trait DownloadTransport: Send + Sync {
    fn fetch(
        &self,
        url: &str,
        dest: &Path,
        max_size: u64,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<(), DownloadFailure>;
}

pub struct CurlDownloadTransport;

impl DownloadTransport for CurlDownloadTransport {
    fn fetch(
        &self,
        url: &str,
        dest: &Path,
        max_size: u64,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<(), DownloadFailure> {
        let mut command = Command::new("curl");
        command
            .args([
                "--fail",
                "--location",
                "--silent",
                "--show-error",
                "--header",
                "Accept-Encoding: identity",
                "--max-filesize",
                &max_size.to_string(),
                "--output",
            ])
            .arg(dest)
            .arg("--write-out")
            .arg("%{http_code}")
            .arg("--url")
            .arg(url);
        crate::network::apply_child_network_env(&mut command);
        crate::platform::hide_console(&mut command);
        let output = command.stdin(Stdio::null()).output().map_err(|error| {
            DownloadFailure::new(
                DownloadErrorKind::Network,
                format!("无法运行 curl: {error}"),
            )
        })?;
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if !output.status.success() {
            let code = output.status.code().unwrap_or(-1);
            let kind = if code == 63 {
                DownloadErrorKind::Checksum
            } else if stderr.contains("no space left") || stderr.contains("disk full") {
                DownloadErrorKind::DiskSpace
            } else if matches!(code, 18 | 56 | 92) {
                DownloadErrorKind::Interrupted
            } else {
                DownloadErrorKind::Network
            };
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(DownloadFailure::new(
                kind,
                if message.is_empty() {
                    format!("curl 退出码 {code}")
                } else {
                    message
                },
            ));
        }
        let status = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !status.starts_with('2') {
            return Err(DownloadFailure::new(
                DownloadErrorKind::Network,
                format!("下载响应不可用: {status}"),
            ));
        }
        if let Ok(metadata) = fs::metadata(dest) {
            on_bytes(metadata.len());
        }
        Ok(())
    }
}

pub fn join_download_url(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let encoded = path
        .split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    format!("{base}/{encoded}")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

pub fn check_disk_space_with(
    directory: &Path,
    needed: u64,
    available: impl FnOnce(&Path) -> io::Result<u64>,
) -> Result<(), DownloadFailure> {
    let available_bytes = available(directory).map_err(|error| {
        DownloadFailure::new(
            DownloadErrorKind::DiskSpace,
            format!("无法检查磁盘空间: {error}"),
        )
    })?;
    if available_bytes < needed {
        return Err(DownloadFailure::new(
            DownloadErrorKind::DiskSpace,
            "可用空间不足以同时容纳归档与展开文件",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn available_space(directory: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = directory
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    // SAFETY: wide is a valid NUL-terminated UTF-16 path and free is a writable u64.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        Ok(free)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn available_space(directory: &Path) -> io::Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(directory.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // SAFETY: path is a valid C string and statvfs is zero-initialized before the call.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::statvfs(path.as_ptr(), &mut stats) };
    if result == 0 {
        Ok((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, unix)))]
fn available_space(_directory: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}

pub fn check_disk_space_or(
    directory: &Path,
    archive_size: u64,
    installed_size: Option<u64>,
) -> Result<(), DownloadFailure> {
    let needed = archive_size.saturating_add(installed_size.unwrap_or(0));
    check_disk_space_with(directory, needed, available_space)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadResult {
    pub tool_id: String,
    pub version: String,
    pub archive_path: PathBuf,
    pub size_bytes: u64,
    pub sha256: String,
}

impl DownloadResult {
    pub fn to_json(&self) -> Value {
        json!({
            "toolId": self.tool_id,
            "version": self.version,
            "archivePath": self.archive_path.to_string_lossy(),
            "sizeBytes": self.size_bytes,
            "sha256": self.sha256,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadEvent {
    Phase {
        phase: DownloadPhase,
        total_bytes: Option<u64>,
    },
    Bytes {
        bytes: u64,
        total_bytes: u64,
    },
}

fn is_no_space_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(28) | Some(112) | Some(39))
}

fn verify_downloaded_file(path: &Path, archive: &ArchiveSpec) -> Result<(), DownloadFailure> {
    let metadata = fs::metadata(path).map_err(|error| {
        DownloadFailure::new(DownloadErrorKind::Network, format!("读取归档失败: {error}"))
    })?;
    if metadata.len() != archive.size_bytes {
        return Err(DownloadFailure::new(
            DownloadErrorKind::Checksum,
            "资源大小或 SHA-256 不匹配",
        ));
    }
    let digest = sha256_file(path).map_err(|error| {
        DownloadFailure::new(
            DownloadErrorKind::Network,
            format!("计算归档摘要失败: {error}"),
        )
    })?;
    if digest != archive.sha256 {
        return Err(DownloadFailure::new(
            DownloadErrorKind::Checksum,
            "资源大小或 SHA-256 不匹配",
        ));
    }
    Ok(())
}

pub fn download_archive(
    tool_id: &str,
    version: &str,
    archive: &ArchiveSpec,
    cdn_base_urls: &[String],
    tools_dir: &Path,
    transport: &dyn DownloadTransport,
    on_event: &mut dyn FnMut(DownloadEvent),
) -> Result<DownloadResult, DownloadFailure> {
    if cdn_base_urls.is_empty() {
        return Err(DownloadFailure::new(
            DownloadErrorKind::Network,
            "CDN 下载基址未配置（NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL）",
        ));
    }
    let urls = cdn_base_urls
        .iter()
        .map(|base| join_download_url(base, &archive.path))
        .collect::<Vec<_>>();
    let temporary = std::env::temp_dir().join(format!(
        "nibi-preinstalled-{tool_id}-{}.archive.tmp",
        unique_token()
    ));
    let _ = fs::remove_file(&temporary);
    let version_dir = tools_dir.join(tool_id);
    let published = version_dir.join(format!("{version}.tar.gz"));
    let mut deepest: Option<DownloadFailure> = None;
    let event_sink = std::cell::RefCell::new(&mut *on_event);
    let result = (|| -> Result<DownloadResult, DownloadFailure> {
        for url in &urls {
            let emit = |event: DownloadEvent| {
                let mut sink = event_sink.borrow_mut();
                sink(event);
            };
            emit(DownloadEvent::Phase {
                phase: DownloadPhase::Downloading,
                total_bytes: Some(archive.size_bytes),
            });
            emit(DownloadEvent::Bytes {
                bytes: 0,
                total_bytes: archive.size_bytes,
            });
            let candidate = (|| -> Result<DownloadResult, DownloadFailure> {
                let mut report_bytes = |bytes: u64| {
                    let mut sink = event_sink.borrow_mut();
                    sink(DownloadEvent::Bytes {
                        bytes,
                        total_bytes: archive.size_bytes,
                    });
                };
                transport.fetch(url, &temporary, archive.size_bytes, &mut report_bytes)?;
                emit(DownloadEvent::Phase {
                    phase: DownloadPhase::Verifying,
                    total_bytes: None,
                });
                verify_downloaded_file(&temporary, archive)?;
                emit(DownloadEvent::Phase {
                    phase: DownloadPhase::Publishing,
                    total_bytes: None,
                });
                fs::create_dir_all(&version_dir).map_err(|error| {
                    let kind = if is_no_space_error(&error) {
                        DownloadErrorKind::DiskSpace
                    } else {
                        DownloadErrorKind::Checksum
                    };
                    DownloadFailure::new(kind, format!("创建归档目录失败: {error}"))
                })?;
                remove_file_if_exists(&published)
                    .map_err(|error| DownloadFailure::new(DownloadErrorKind::Checksum, error))?;
                fs::rename(&temporary, &published).map_err(|error| {
                    let kind = if is_no_space_error(&error) {
                        DownloadErrorKind::DiskSpace
                    } else {
                        DownloadErrorKind::Checksum
                    };
                    DownloadFailure::new(kind, format!("发布归档失败: {error}"))
                })?;
                Ok(DownloadResult {
                    tool_id: tool_id.to_owned(),
                    version: version.to_owned(),
                    archive_path: published.clone(),
                    size_bytes: archive.size_bytes,
                    sha256: archive.sha256.clone(),
                })
            })();
            match candidate {
                Ok(result) => return Ok(result),
                Err(failure) => {
                    let _ = fs::remove_file(&temporary);
                    if failure.kind == DownloadErrorKind::DiskSpace {
                        return Err(failure);
                    }
                    if deepest
                        .as_ref()
                        .map(|current| failure.kind.depth() > current.kind.depth())
                        .unwrap_or(true)
                    {
                        deepest = Some(failure);
                    }
                }
            }
        }
        Err(deepest.unwrap_or_else(|| {
            DownloadFailure::new(DownloadErrorKind::Network, "没有可用的下载候选")
        }))
    })();
    let _ = fs::remove_file(&temporary);
    result
}

pub fn prepare_download(
    data_root: &Path,
    release: Release,
    tool_id: &str,
    env: &[(String, String)],
    transport: &dyn DownloadTransport,
    on_event: &mut dyn FnMut(DownloadEvent),
) -> Result<DownloadResult, DownloadFailure> {
    let paths = resolve_paths(data_root, release)
        .map_err(|message| DownloadFailure::new(DownloadErrorKind::Catalog, message))?;
    let catalog = match load_local_catalog(&paths.root_dir) {
        Ok(Some(catalog)) => catalog,
        _ => {
            return Err(DownloadFailure::new(
                DownloadErrorKind::Catalog,
                CATALOG_UNAVAILABLE_ERROR,
            ));
        }
    };
    let tool = catalog
        .tools
        .iter()
        .find(|candidate| candidate.tool_id == tool_id)
        .ok_or_else(|| {
            DownloadFailure::new(
                DownloadErrorKind::Catalog,
                format!("清单里没有这个工具：{tool_id}"),
            )
        })?;
    let archive = tool.download.as_ref().ok_or_else(|| {
        DownloadFailure::new(
            DownloadErrorKind::Catalog,
            format!("工具 {tool_id} 没有声明可下载归档（download 元数据缺失）"),
        )
    })?;
    fs::create_dir_all(&paths.tools_dir).map_err(|error| {
        DownloadFailure::new(
            DownloadErrorKind::DiskSpace,
            format!("创建工具目录失败: {error}"),
        )
    })?;
    check_disk_space_or(&paths.tools_dir, archive.size_bytes, None)?;
    let cdn = resolve_cdn_base_urls(lookup_env(env, CDN_BASE_URL_ENV));
    download_archive(
        &tool.tool_id,
        &tool.version,
        archive,
        &cdn,
        &paths.tools_dir,
        transport,
        on_event,
    )
}

// ── 解包（tar.gz） ─────────────────────────────────────────────────────────────

fn read_exact_or_eof<R: Read>(reader: &mut R, buffer: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = reader.read(&mut buffer[filled..])?;
        if read == 0 {
            if filled == 0 {
                return Ok(false);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated tar header",
            ));
        }
        filled += read;
    }
    Ok(true)
}

fn read_exact_bytes<R: Read>(reader: &mut R, length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn skip_bytes<R: Read>(reader: &mut R, length: u64) -> io::Result<()> {
    let mut remaining = length;
    let mut buffer = [0u8; 16 * 1024];
    while remaining > 0 {
        let chunk = remaining.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..chunk])?;
        remaining -= chunk as u64;
    }
    Ok(())
}

fn tar_field_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

fn parse_tar_octal(bytes: &[u8]) -> Result<u64, String> {
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim_matches(|character: char| character == '\0' || character == ' ');
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 8).map_err(|_| format!("tar 数字字段无法解析: {trimmed}"))
}

fn validate_archive_relative_path(raw: &str) -> Result<Vec<String>, String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') {
        return Err(format!("归档条目路径不合法: {raw}"));
    }
    let stripped = raw.strip_prefix("./").unwrap_or(raw);
    if stripped.starts_with('/') || stripped.contains(':') {
        return Err(format!("归档条目路径逃逸解包目录，已拒绝解包: {raw}"));
    }
    let mut components = Vec::new();
    for component in stripped.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return Err(format!("归档条目路径逃逸解包目录，已拒绝解包: {raw}"));
        }
        components.push(component.to_owned());
    }
    if components.is_empty() {
        return Err(format!("归档条目路径为空: {raw}"));
    }
    Ok(components)
}

fn parse_pax_records(data: &[u8]) -> BTreeMap<String, String> {
    let mut records = BTreeMap::new();
    let mut index = 0usize;
    while index < data.len() {
        let Some(space_offset) = data[index..].iter().position(|byte| *byte == b' ') else {
            break;
        };
        let length_text = String::from_utf8_lossy(&data[index..index + space_offset]);
        let Ok(length) = length_text.parse::<usize>() else {
            break;
        };
        if length == 0 || index + length > data.len() {
            break;
        }
        let record = &data[index + space_offset + 1..index + length];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(equals) = record.iter().position(|byte| *byte == b'=') {
            let key = String::from_utf8_lossy(&record[..equals]).into_owned();
            let value = String::from_utf8_lossy(&record[equals + 1..]).into_owned();
            records.insert(key, value);
        }
        index += length;
    }
    records
}

fn tar_checksum_valid(header: &[u8]) -> bool {
    let Ok(expected) = parse_tar_octal(&header[148..156]) else {
        return false;
    };
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                u64::from(b' ')
            } else {
                u64::from(*byte)
            }
        })
        .sum();
    sum == expected
}

fn unpack_tar_gz(archive_path: &Path, unpack_dir: &Path) -> Result<(), String> {
    let file = File::open(archive_path)
        .map_err(|error| format!("打开归档失败（{}）: {error}", archive_path.display()))?;
    let decoder = GzDecoder::new(file);
    let mut reader = io::BufReader::new(decoder);
    fs::create_dir_all(unpack_dir).map_err(|error| format!("创建解包目录失败: {error}"))?;
    let mut pending_long_name: Option<String> = None;
    let mut pending_pax: BTreeMap<String, String> = BTreeMap::new();
    let mut buffer = [0u8; 512];
    loop {
        let has_header = read_exact_or_eof(&mut reader, &mut buffer)
            .map_err(|error| format!("读取归档失败: {error}"))?;
        if !has_header {
            break;
        }
        if buffer.iter().all(|byte| *byte == 0) {
            break;
        }
        if !tar_checksum_valid(&buffer) {
            return Err("归档头校验和无效".to_owned());
        }
        let typeflag = buffer[156];
        let size = parse_tar_octal(&buffer[124..136])?;
        let padded = size
            .checked_add(511)
            .map(|value| value / 512 * 512)
            .ok_or_else(|| "归档条目大小溢出".to_owned())?;
        match typeflag {
            b'x' | b'g' => {
                if size > 1024 * 1024 {
                    return Err("归档扩展头过大".to_owned());
                }
                let data = read_exact_bytes(&mut reader, size as usize)
                    .map_err(|error| format!("读取归档扩展头失败: {error}"))?;
                skip_bytes(&mut reader, padded - size)
                    .map_err(|error| format!("跳过归档扩展头失败: {error}"))?;
                let records = parse_pax_records(&data);
                if typeflag == b'x' {
                    pending_pax.extend(records);
                }
                continue;
            }
            b'L' => {
                if size > MAX_TAR_PATH_BYTES as u64 {
                    return Err("归档长路径过大".to_owned());
                }
                let data = read_exact_bytes(&mut reader, size as usize)
                    .map_err(|error| format!("读取归档长路径失败: {error}"))?;
                skip_bytes(&mut reader, padded - size)
                    .map_err(|error| format!("跳过归档长路径填充失败: {error}"))?;
                pending_long_name = Some(tar_field_string(&data));
                continue;
            }
            b'K' | b'm' | b'a' | b'V' => {
                skip_bytes(&mut reader, padded)
                    .map_err(|error| format!("跳过归档扩展条目失败: {error}"))?;
                continue;
            }
            b'1' | b'2' | b'3' | b'4' | b'6' => {
                return Err("归档包含链接或设备条目，已拒绝解包".to_owned());
            }
            _ => {}
        }
        let header_name = tar_field_string(&buffer[0..100]);
        let prefix = tar_field_string(&buffer[345..500]);
        let full_name = if prefix.is_empty() {
            header_name
        } else {
            format!("{prefix}/{header_name}")
        };
        let raw_name = pending_long_name
            .take()
            .or_else(|| pending_pax.get("path").cloned())
            .unwrap_or(full_name);
        let effective_size = pending_pax
            .get("size")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(size);
        pending_pax.clear();
        let effective_padded = effective_size
            .checked_add(511)
            .map(|value| value / 512 * 512)
            .ok_or_else(|| "归档条目大小溢出".to_owned())?;
        let is_dir = typeflag == b'5' || raw_name.ends_with('/');
        let components = validate_archive_relative_path(&raw_name)?;
        let mut target = unpack_dir.to_path_buf();
        for component in &components {
            target.push(component);
        }
        if !target.starts_with(unpack_dir) {
            return Err(format!("归档条目路径逃逸解包目录，已拒绝解包: {raw_name}"));
        }
        if is_dir {
            fs::create_dir_all(&target)
                .map_err(|error| format!("创建归档目录失败（{}）: {error}", target.display()))?;
            if effective_size > 0 {
                skip_bytes(&mut reader, effective_padded)
                    .map_err(|error| format!("跳过归档目录数据失败: {error}"))?;
            }
            continue;
        }
        if typeflag != b'0' && typeflag != b'\0' && typeflag != b'7' {
            // 其他扩展类型不落到工作目录：跳过数据。
            skip_bytes(&mut reader, effective_padded)
                .map_err(|error| format!("跳过归档未知条目失败: {error}"))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("创建归档父目录失败（{}）: {error}", parent.display()))?;
        }
        let mut output = File::create(&target)
            .map_err(|error| format!("写入归档文件失败（{}）: {error}", target.display()))?;
        let mut remaining = effective_size;
        let mut chunk = [0u8; 64 * 1024];
        while remaining > 0 {
            let length = remaining.min(chunk.len() as u64) as usize;
            reader
                .read_exact(&mut chunk[..length])
                .map_err(|error| format!("读取归档内容失败: {error}"))?;
            output
                .write_all(&chunk[..length])
                .map_err(|error| format!("写入解包文件失败: {error}"))?;
            remaining -= length as u64;
        }
        drop(output);
        skip_bytes(&mut reader, effective_padded - effective_size)
            .map_err(|error| format!("跳过归档填充失败: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = parse_tar_octal(&buffer[100..108]).unwrap_or(0o644) as u32 & 0o777;
            let mode = if mode == 0 { 0o644 } else { mode };
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

// ── 占位符、环境动作与入口文件 ────────────────────────────────────────────────

pub fn file_url(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(String::from)
        .unwrap_or_else(|_| format!("file://{}", path.to_string_lossy().replace('\\', "/")))
}

pub fn expand_install_placeholders(
    value: &str,
    install_dir: &Path,
    check_temp_url: Option<&str>,
) -> String {
    let mut expanded = value.replace("${INSTALL_DIR_URL}", &file_url(install_dir));
    if let Some(check_temp_url) = check_temp_url {
        expanded = expanded.replace("${CHECK_TEMP_URL}", check_temp_url);
    }
    expanded.replace("${INSTALL_DIR}", &install_dir.to_string_lossy())
}

pub fn apply_entry_env_actions(
    base_env: &BTreeMap<String, String>,
    specs: &[EntryEnvSpec],
    install_dir: &Path,
    check_temp_url: Option<&str>,
) -> BTreeMap<String, String> {
    let mut env = base_env.clone();
    for spec in specs {
        match spec.action {
            EntryEnvAction::Unset => {
                env.remove(&spec.name);
            }
            EntryEnvAction::Set => {
                let value = expand_install_placeholders(
                    spec.value.as_deref().unwrap_or_default(),
                    install_dir,
                    check_temp_url,
                );
                env.insert(spec.name.clone(), value);
            }
            EntryEnvAction::Default => {
                if env
                    .get(&spec.name)
                    .map(|existing| existing.is_empty())
                    .unwrap_or(true)
                {
                    let value = expand_install_placeholders(
                        spec.value.as_deref().unwrap_or_default(),
                        install_dir,
                        check_temp_url,
                    );
                    env.insert(spec.name.clone(), value);
                }
            }
        }
    }
    env
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn build_entry_script(
    target: &str,
    args: &[String],
    env_specs: &[EntryEnvSpec],
    install_dir: &Path,
) -> String {
    let mut lines = vec!["#!/bin/sh".to_owned()];
    for spec in env_specs {
        let value = expand_install_placeholders(
            spec.value.as_deref().unwrap_or_default(),
            install_dir,
            None,
        );
        match spec.action {
            EntryEnvAction::Unset => lines.push(format!("unset {}", spec.name)),
            EntryEnvAction::Set => {
                lines.push(format!("export {}={}", spec.name, shell_quote(&value)))
            }
            EntryEnvAction::Default => lines.push(format!(
                "if [ -z \"${{{}:-}}\" ]; then export {}={}; fi",
                spec.name,
                spec.name,
                shell_quote(&value)
            )),
        }
    }
    let quoted_args = args
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let suffix = if quoted_args.is_empty() {
        String::new()
    } else {
        format!(" {quoted_args}")
    };
    lines.push(format!(
        "exec {}{} \"$@\"",
        shell_quote(&target.replace('\\', "/")),
        suffix
    ));
    let mut script = lines.join("\n");
    script.push('\n');
    script
}

pub fn build_shim_config(
    target: &str,
    args: &[String],
    env_specs: &[EntryEnvSpec],
    install_dir: &Path,
) -> String {
    let env = env_specs
        .iter()
        .map(|spec| match spec.action {
            EntryEnvAction::Unset => json!({"name": spec.name, "action": "unset"}),
            action => json!({
                "name": spec.name,
                "action": action.as_str(),
                "value": expand_install_placeholders(
                    spec.value.as_deref().unwrap_or_default(),
                    install_dir,
                    None,
                ),
            }),
        })
        .collect::<Vec<_>>();
    let mut text = serde_json::to_string_pretty(&json!({
        "schemaVersion": 1,
        "target": target,
        "args": args,
        "env": env,
    }))
    .unwrap_or_else(|_| "{}".to_owned());
    text.push('\n');
    text
}

// ── 运行检查 ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeCheckResult {
    pub entry: String,
    pub args: Vec<String>,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub output: String,
}

impl RuntimeCheckResult {
    pub fn to_json(&self) -> Value {
        json!({
            "entry": self.entry,
            "args": self.args,
            "ok": self.ok,
            "exitCode": self.exit_code,
            "timedOut": self.timed_out,
            "durationMs": self.duration_ms,
            "output": self.output,
        })
    }
}

fn truncate_check_output(output: String) -> String {
    if output.chars().count() <= MAX_CHECK_OUTPUT_CHARS {
        return output;
    }
    let truncated: String = output.chars().take(MAX_CHECK_OUTPUT_CHARS).collect();
    let omitted = output.len().saturating_sub(truncated.len());
    format!("{truncated}…(+{omitted} bytes)")
}

pub fn run_runtime_check(
    install_dir: &Path,
    entry: &CatalogEntry,
    check: &RuntimeCheck,
    check_temp_url: &str,
) -> RuntimeCheckResult {
    let started = Instant::now();
    let mut target = install_dir.to_path_buf();
    for component in entry.target.split('/') {
        target.push(component);
    }
    let args = check
        .args
        .iter()
        .map(|arg| expand_install_placeholders(arg, install_dir, Some(check_temp_url)))
        .collect::<Vec<_>>();
    let base_env: BTreeMap<String, String> = std::env::vars().collect();
    let child_env =
        apply_entry_env_actions(&base_env, &entry.env, install_dir, Some(check_temp_url));
    let mut command = Command::new(&target);
    command
        .args(&args)
        .current_dir(install_dir)
        .env_clear()
        .envs(&child_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::platform::hide_console(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return RuntimeCheckResult {
                entry: check.entry.clone(),
                args,
                ok: false,
                exit_code: None,
                timed_out: false,
                duration_ms: started.elapsed().as_millis() as u64,
                output: error.to_string(),
            };
        }
    };
    let stdout_reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let mut reader = stdout;
            let _ = reader.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr_reader = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let mut reader = stderr;
            let _ = reader.read_to_end(&mut buffer);
            buffer
        })
    });
    let deadline = Instant::now() + Duration::from_millis(check.timeout_ms);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break None,
        }
    };
    let mut output_bytes = Vec::new();
    if let Some(reader) = stdout_reader
        && let Ok(bytes) = reader.join()
    {
        output_bytes.extend_from_slice(&bytes);
    }
    if let Some(reader) = stderr_reader
        && let Ok(bytes) = reader.join()
    {
        output_bytes.extend_from_slice(&bytes);
    }
    let output = truncate_check_output(String::from_utf8_lossy(&output_bytes).into_owned());
    let exit_code = status.and_then(|status| status.code());
    RuntimeCheckResult {
        entry: check.entry.clone(),
        args,
        ok: !timed_out && exit_code == Some(0) && output.contains(&check.expected_output),
        exit_code,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
        output,
    }
}

// ── 安装事务 ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimSource {
    Auto,
    Disabled,
    Path(PathBuf),
}

pub fn resolve_entry_shim_path(
    env: &[(String, String)],
    exe_path: &Path,
    platform: &str,
) -> Option<PathBuf> {
    if platform != "win32" {
        return None;
    }
    if let Some(explicit) = lookup_env(env, ENTRY_SHIM_ENV) {
        let candidate = PathBuf::from(explicit);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let exe_dir = exe_path.parent()?;
    let mut candidates = vec![
        exe_dir
            .join("preinstalled-entry-shim")
            .join(SHIM_BINARY_NAME),
        exe_dir
            .join("resources")
            .join("preinstalled-entry-shim")
            .join(SHIM_BINARY_NAME),
    ];
    for ancestor in exe_dir.ancestors().take(6) {
        candidates.push(
            ancestor
                .join("packages")
                .join("desktop")
                .join("bundled-tools")
                .join("win32-x64")
                .join("preinstalled-entry-shim")
                .join(SHIM_BINARY_NAME),
        );
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

fn published_archive_matches(path: &Path, archive: &ArchiveSpec) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != archive.size_bytes {
        return false;
    }
    sha256_file(path)
        .map(|digest| digest == archive.sha256)
        .unwrap_or(false)
}

fn place_shim_executable(
    bin_dir: &Path,
    name: &str,
    shim_bytes: &[u8],
    platform: &str,
) -> Result<(), String> {
    fs::create_dir_all(bin_dir).map_err(|error| format!("创建入口目录失败: {error}"))?;
    let executable_name = format!("{name}.exe");
    let executable = bin_dir.join(&executable_name);
    if let Ok(existing) = fs::read(&executable)
        && existing == shim_bytes
    {
        return Ok(());
    }
    if executable.exists() {
        remove_entry_file(bin_dir, &executable_name, platform)?;
    }
    let temporary = bin_dir.join(format!(".{executable_name}-{}", unique_token()));
    let result = (|| -> Result<(), String> {
        fs::write(&temporary, shim_bytes)
            .map_err(|error| format!("写 shim 临时文件失败: {error}"))?;
        fs::rename(&temporary, &executable).map_err(|error| format!("放置入口 shim 失败: {error}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn prune_alternate_entry_forms(
    bin_dir: &Path,
    name: &str,
    keep_form: EntryForm,
    platform: &str,
) -> Result<(), String> {
    let stale = match keep_form {
        EntryForm::Shim => vec![name.to_owned()],
        EntryForm::Script => vec![format!("{name}.exe"), format!("{name}.shim")],
    };
    for file in stale {
        remove_entry_file(bin_dir, &file, platform)?;
    }
    Ok(())
}

fn rollback_published_install_dir(install_dir: &Path, displaced: Option<&Path>) {
    let _ = fs::remove_dir_all(install_dir);
    if let Some(displaced) = displaced {
        let _ = fs::rename(displaced, install_dir);
    }
}

fn publish_staged_install_dir(
    staging_dir: &Path,
    tool_dir: &Path,
    final_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    fs::create_dir_all(tool_dir).map_err(|error| format!("创建工具目录失败: {error}"))?;
    let mut displaced = None;
    if final_dir.exists() {
        let moved = tool_dir.join(format!(".replaced-{}", unique_token()));
        fs::rename(final_dir, &moved).map_err(|error| format!("移走旧安装目录失败: {error}"))?;
        displaced = Some(moved);
    }
    if let Err(error) = fs::rename(staging_dir, final_dir) {
        if let Some(moved) = displaced.as_ref() {
            let _ = fs::rename(moved, final_dir);
        }
        return Err(format!("发布安装目录失败: {error}"));
    }
    Ok(displaced)
}

#[derive(Debug)]
struct InstallFailure {
    phase: &'static str,
    kind: Option<String>,
    message: String,
}

impl InstallFailure {
    fn new(phase: &'static str, message: impl Into<String>) -> Self {
        Self {
            phase,
            kind: None,
            message: message.into(),
        }
    }

    fn with_kind(phase: &'static str, kind: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            phase,
            kind: kind.map(str::to_owned),
            message: message.into(),
        }
    }

    fn to_json(&self) -> Value {
        let mut failure = json!({"phase": self.phase, "message": self.message});
        if let Some(kind) = &self.kind {
            failure["kind"] = json!(kind);
        }
        json!({"status": "failed", "failure": failure})
    }
}

fn emit_install_progress(
    progress: &mut dyn FnMut(Value),
    tool_id: &str,
    phase: &str,
    bytes: Option<u64>,
    total_bytes: Option<u64>,
) {
    let mut value = json!({"toolId": tool_id, "phase": phase});
    if let Some(bytes) = bytes {
        value["bytes"] = json!(bytes);
    }
    if let Some(total_bytes) = total_bytes {
        value["totalBytes"] = json!(total_bytes);
    }
    progress(value);
}

pub struct InstallOptions<'a> {
    pub data_root: &'a Path,
    pub release: Release,
    pub tool_id: &'a str,
    pub env: &'a [(String, String)],
    pub platform: &'a str,
    pub arch: &'a str,
    pub shim_source: ShimSource,
    pub transport: &'a dyn DownloadTransport,
    pub progress: &'a mut dyn FnMut(Value),
}

pub fn install_preinstalled_tool(options: InstallOptions<'_>) -> Value {
    match install_inner(options) {
        Ok(result) => json!({"status": "ok", "result": result}),
        Err(failure) => failure.to_json(),
    }
}

fn install_inner(options: InstallOptions<'_>) -> Result<Value, InstallFailure> {
    let InstallOptions {
        data_root,
        release,
        tool_id,
        env,
        platform,
        arch,
        shim_source,
        transport,
        progress,
    } = options;
    let paths = resolve_paths(data_root, release)
        .map_err(|message| InstallFailure::new("builtin-catalog", message))?;
    let builtin = builtin_catalog().ok_or_else(|| {
        InstallFailure::new(
            "builtin-catalog",
            "内置 catalog 不可用：安装面未随包装配成功",
        )
    })?;
    let builtin_tool = builtin
        .iter()
        .find(|candidate| candidate.tool_id == tool_id)
        .ok_or_else(|| {
            InstallFailure::new(
                "builtin-catalog",
                format!("内置 catalog 里没有适配当前平台 ({platform}-{arch}) 的工具：{tool_id}"),
            )
        })?;
    let resource = match_builtin_resource(builtin_tool, platform, arch)
        .cloned()
        .ok_or_else(|| {
            InstallFailure::new(
                "builtin-catalog",
                format!("内置 catalog 里没有适配当前平台 ({platform}-{arch}) 的工具：{tool_id}"),
            )
        })?;
    if resource.download.format != "tar.gz" {
        return Err(InstallFailure::new(
            "builtin-catalog",
            format!(
                "资源 {} 的归档格式不支持: {}",
                resource.resource_id, resource.download.format
            ),
        ));
    }
    let tool_dir = paths.tools_dir.join(tool_id);
    let install_dir = tool_dir.join(&resource.resource_id);
    let existing_catalog = match load_local_catalog(&paths.root_dir) {
        Ok(catalog) => catalog,
        Err(error) => {
            return Err(InstallFailure::new(
                "local-catalog",
                format!(
                    "本地清单不可用：工具归属未知，安装已拒绝（未改动任何入口或目录）: {error}"
                ),
            ));
        }
    };
    let previous_record = existing_catalog
        .as_ref()
        .and_then(|catalog| catalog.tools.iter().find(|tool| tool.tool_id == tool_id))
        .cloned();
    fs::create_dir_all(&paths.tools_dir)
        .map_err(|error| InstallFailure::new("download", format!("创建工具目录失败: {error}")))?;
    check_disk_space_or(
        &paths.tools_dir,
        resource.download.size_bytes,
        Some(resource.installed_size_bytes),
    )
    .map_err(|failure| {
        InstallFailure::with_kind("download", Some(failure.kind.as_str()), failure.message)
    })?;
    let published_archive = tool_dir.join(format!("{}.tar.gz", resource.version));
    if published_archive_matches(&published_archive, &resource.download) {
        log_info(&format!("复用已发布归档 {tool_id} {}", resource.version));
    } else {
        let cdn = resolve_cdn_base_urls(lookup_env(env, CDN_BASE_URL_ENV));
        let mut on_event = |event: DownloadEvent| match event {
            DownloadEvent::Phase { phase, total_bytes } => {
                emit_install_progress(progress, tool_id, phase.as_str(), None, total_bytes)
            }
            DownloadEvent::Bytes { bytes, total_bytes } => emit_install_progress(
                progress,
                tool_id,
                DownloadPhase::Downloading.as_str(),
                Some(bytes),
                Some(total_bytes),
            ),
        };
        download_archive(
            tool_id,
            &resource.version,
            &resource.download,
            &cdn,
            &paths.tools_dir,
            transport,
            &mut on_event,
        )
        .map_err(|failure| {
            InstallFailure::with_kind("download", Some(failure.kind.as_str()), failure.message)
        })?;
    }

    emit_install_progress(progress, tool_id, "unpacking", None, None);
    let staging_dir = tool_dir.join(format!(".staging-{}", unique_token()));
    let unpack_dir = staging_dir.join("unpack");
    fs::create_dir_all(&unpack_dir).map_err(|error| {
        InstallFailure::new("unpack", format!("创建 staging 目录失败: {error}"))
    })?;
    let outcome = install_from_unpack(
        &StagedInstall {
            paths: &paths,
            tool_dir: &tool_dir,
            install_dir: &install_dir,
            unpack_dir: &unpack_dir,
            resource: &resource,
            tool_id,
            platform,
            env,
            shim_source: &shim_source,
            existing_catalog: existing_catalog.as_ref(),
            previous_record: previous_record.as_ref(),
        },
        progress,
    );
    let _ = fs::remove_dir_all(&staging_dir);
    outcome
}

struct StagedInstall<'a> {
    paths: &'a PreinstalledPaths,
    tool_dir: &'a Path,
    install_dir: &'a Path,
    unpack_dir: &'a Path,
    resource: &'a BuiltinResource,
    tool_id: &'a str,
    platform: &'a str,
    env: &'a [(String, String)],
    shim_source: &'a ShimSource,
    existing_catalog: Option<&'a CatalogFile>,
    previous_record: Option<&'a CatalogTool>,
}

fn install_from_unpack(
    staged: &StagedInstall<'_>,
    progress: &mut dyn FnMut(Value),
) -> Result<Value, InstallFailure> {
    let StagedInstall {
        paths,
        tool_dir,
        install_dir,
        unpack_dir,
        resource,
        tool_id,
        platform,
        env,
        shim_source,
        existing_catalog,
        previous_record,
    } = staged;
    unpack_tar_gz(
        &tool_dir.join(format!("{}.tar.gz", resource.version)),
        unpack_dir,
    )
    .map_err(|error| InstallFailure::new("unpack", error))?;

    for rewrite in &resource.rewrite {
        if rewrite.mode != "text" {
            return Err(InstallFailure::new(
                "rewrite",
                format!(
                    "本批未实现的 rewrite 模式: {} ({})",
                    rewrite.mode, rewrite.path
                ),
            ));
        }
        let mut target = unpack_dir.to_path_buf();
        for component in validate_archive_relative_path(&rewrite.path)
            .map_err(|error| InstallFailure::new("rewrite", error))?
        {
            target.push(component);
        }
        let content = fs::read_to_string(&target).map_err(|error| {
            InstallFailure::new(
                "rewrite",
                format!("读取改写目标失败（{}）: {error}", target.display()),
            )
        })?;
        let install_forward = install_dir.to_string_lossy().replace('\\', "/");
        let replaced = content.replace(&rewrite.placeholder, &install_forward);
        if replaced.contains(&rewrite.placeholder) {
            return Err(InstallFailure::new(
                "rewrite",
                format!("改写后占位符仍残留: {}", rewrite.path),
            ));
        }
        fs::write(&target, replaced).map_err(|error| {
            InstallFailure::new("rewrite", format!("写回改写目标失败: {error}"))
        })?;
    }

    let mut missing = Vec::new();
    for relative in &resource.required_files {
        let components = validate_archive_relative_path(relative)
            .map_err(|error| InstallFailure::new("required-files", error))?;
        let mut target = unpack_dir.to_path_buf();
        for component in components {
            target.push(component);
        }
        if !target.is_file() && !target.is_dir() {
            missing.push(relative.clone());
        }
    }
    if !missing.is_empty() {
        return Err(InstallFailure::new(
            "required-files",
            format!("解包后必备文件缺失: {}", missing.join(", ")),
        ));
    }

    emit_install_progress(progress, tool_id, "publishing", None, None);
    let displaced = publish_staged_install_dir(unpack_dir, tool_dir, install_dir)
        .map_err(|error| InstallFailure::new("publish", error))?;

    emit_install_progress(progress, tool_id, "checking", None, None);
    let check_temp_url = file_url(&tool_dir.join(format!("check-temp-{}", unique_token())));
    let mut results = Vec::new();
    for check in &resource.runtime_checks {
        let Some(entry) = resource
            .entries
            .iter()
            .find(|candidate| candidate.name == check.entry)
        else {
            rollback_published_install_dir(install_dir, displaced.as_deref());
            return Err(InstallFailure::new(
                "runtime-check",
                format!("运行检查引用了不存在的入口: {}", check.entry),
            ));
        };
        results.push(run_runtime_check(
            install_dir,
            entry,
            check,
            &check_temp_url,
        ));
    }
    let failed = results
        .iter()
        .filter(|result| !result.ok)
        .collect::<Vec<_>>();
    if !failed.is_empty() {
        rollback_published_install_dir(install_dir, displaced.as_deref());
        let detail = failed
            .iter()
            .map(|result| {
                let snippet: String = result.output.chars().take(2000).collect();
                format!(
                    "entry={} args={:?} exit={:?} timedOut={}\n输出片段: {}",
                    result.entry, result.args, result.exit_code, result.timed_out, snippet
                )
            })
            .collect::<Vec<_>>()
            .join("\n---\n");
        return Err(InstallFailure::new(
            "runtime-check",
            format!(
                "安装验收未通过 ({}/{}):\n{}",
                failed.len(),
                results.len(),
                detail
            ),
        ));
    }

    emit_install_progress(progress, tool_id, "registering", None, None);
    let resolved_shim = match shim_source {
        ShimSource::Auto => {
            let exe = std::env::current_exe().unwrap_or_default();
            resolve_entry_shim_path(env, &exe, platform)
        }
        ShimSource::Disabled => None,
        ShimSource::Path(path) => path.is_file().then(|| path.clone()),
    }
    .filter(|path| path.is_file());
    let form = if *platform == "win32" && resolved_shim.is_some() {
        EntryForm::Shim
    } else {
        EntryForm::Script
    };
    let shim_bytes = match (form, resolved_shim.as_ref()) {
        (EntryForm::Shim, Some(path)) => Some(fs::read(path).map_err(|error| {
            InstallFailure::new("entries", format!("读取入口 shim 失败: {error}"))
        })?),
        _ => None,
    };
    fs::create_dir_all(&paths.bin_dir)
        .map_err(|error| InstallFailure::new("entries", format!("创建入口目录失败: {error}")))?;
    let mut written_entries = Vec::new();
    for entry in &resource.entries {
        let mut target_path = install_dir.to_path_buf();
        for component in entry.target.split('/') {
            target_path.push(component);
        }
        let target = target_path.to_string_lossy().into_owned();
        let args = entry
            .args
            .iter()
            .map(|arg| expand_install_placeholders(arg, install_dir, None))
            .collect::<Vec<_>>();
        prune_alternate_entry_forms(&paths.bin_dir, &entry.name, form, platform)
            .map_err(|error| InstallFailure::new("entries", error))?;
        match form {
            EntryForm::Shim => {
                let config = build_shim_config(&target, &args, &entry.env, install_dir);
                atomic_write(
                    &paths.bin_dir,
                    &format!("{}.shim", entry.name),
                    config.as_bytes(),
                )
                .map_err(|error| InstallFailure::new("entries", error))?;
                place_shim_executable(
                    &paths.bin_dir,
                    &entry.name,
                    shim_bytes.as_deref().unwrap_or_default(),
                    platform,
                )
                .map_err(|error| InstallFailure::new("entries", error))?;
            }
            EntryForm::Script => {
                let script = build_entry_script(&target, &args, &entry.env, install_dir);
                atomic_write(&paths.bin_dir, &entry.name, script.as_bytes())
                    .map_err(|error| InstallFailure::new("entries", error))?;
                #[cfg(unix)]
                if *platform != "win32" {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(
                        paths.bin_dir.join(&entry.name),
                        fs::Permissions::from_mode(0o755),
                    );
                }
            }
        }
        written_entries.push(CatalogEntry {
            name: entry.name.clone(),
            target,
            args,
            env: entry.env.clone(),
            form,
        });
    }
    if let Some(previous) = previous_record {
        let stale = previous
            .entries
            .iter()
            .filter(|entry| {
                !resource
                    .entries
                    .iter()
                    .any(|candidate| candidate.name == entry.name)
            })
            .collect::<Vec<_>>();
        for entry in stale {
            for file in entry_removal_files(&entry.name, platform) {
                remove_entry_file(&paths.bin_dir, &file, platform)
                    .map_err(|error| InstallFailure::new("entries", error))?;
            }
        }
    }
    clean_retired_entries(&paths.bin_dir);

    let mut tools = existing_catalog
        .map(|catalog| {
            catalog
                .tools
                .iter()
                .filter(|candidate| candidate.tool_id != *tool_id)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let display_name = if resource.display_name.trim().is_empty() {
        builtin_catalog()
            .and_then(|catalog| catalog.iter().find(|tool| tool.tool_id == *tool_id))
            .map(|tool| tool.display_name.clone())
            .unwrap_or_else(|| tool_id.to_string())
    } else {
        resource.display_name.clone()
    };
    tools.push(CatalogTool {
        tool_id: tool_id.to_string(),
        display_name,
        version: resource.version.clone(),
        install_dir: install_dir.to_string_lossy().into_owned(),
        entries: written_entries.clone(),
        download: Some(resource.download.clone()),
    });
    let catalog = CatalogFile {
        schema_version: 1,
        tools,
    };
    write_catalog_with_integrity(&paths.root_dir, &catalog)
        .map_err(|error| InstallFailure::new("catalog-write", error))?;

    if let Ok(entries) = fs::read_dir(tool_dir) {
        let keep_dir = resource.resource_id.as_str();
        let keep_archive = format!("{}.tar.gz", resource.version);
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == keep_dir || name == keep_archive {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
    log_info(&format!(
        "已安装预装工具 {tool_id} {}（{} 入口）→ {}",
        resource.version,
        form.as_str(),
        install_dir.display()
    ));
    Ok(json!({
        "toolId": tool_id,
        "version": resource.version,
        "resourceId": resource.resource_id,
        "installDir": install_dir.to_string_lossy(),
        "entryNames": written_entries.iter().map(|entry| entry.name.clone()).collect::<Vec<_>>(),
        "entryForm": form.as_str(),
        "runtimeChecks": results.iter().map(RuntimeCheckResult::to_json).collect::<Vec<_>>(),
    }))
}

// ── 内核/会话环境 ──────────────────────────────────────────────────────────────

pub fn build_preinstalled_path(
    bin_dir: &Path,
    base_path: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    let mut parts = vec![bin_dir.as_os_str().to_os_string()];
    if let Some(base) = base_path {
        parts.extend(std::env::split_paths(base).map(|path| path.into_os_string()));
    }
    std::env::join_paths(parts).ok()
}

/// 给内核/Agent 子进程注入预装工具：哨兵 + PATH 前置 `<bin>`。
///
/// 只用于本机桌面内核；远端/独立 CLI 不调用。
pub fn apply_kernel_env(command: &mut Command, data_root: &Path, release: Release) {
    let bin_dir = preinstalled_tools_bin_dir(data_root, release);
    command.env(AVAILABLE_ENV, "1");
    let base_path = std::env::var_os("PATH");
    if let Some(path) = build_preinstalled_path(&bin_dir, base_path.as_deref()) {
        command.env("PATH", path);
        #[cfg(windows)]
        command.env_remove("Path");
    }
}

// ── 分组与数学建模插件识别 ────────────────────────────────────────────────────

pub struct BundleGroup<'a> {
    pub id: &'static str,
    pub title_key: &'static str,
    pub description_key: &'static str,
    pub tools: Vec<&'a InstallableTool>,
}

pub const DOCUMENT_TOOL_IDS: &[&str] = &["python", "qpdf", "pandoc", "poppler", "libreoffice"];
pub const MATH_TOOL_IDS: &[&str] = &["nibi-math-venv", "nibi-math-tex"];

pub fn group_installable_tools(installable: &[InstallableTool]) -> Vec<BundleGroup<'_>> {
    let mut groups = vec![
        BundleGroup {
            id: "documents",
            title_key: "preinstalledTools.bundleDocumentsTitle",
            description_key: "preinstalledTools.bundleDocumentsDescription",
            tools: installable
                .iter()
                .filter(|tool| DOCUMENT_TOOL_IDS.contains(&tool.tool_id.as_str()))
                .collect(),
        },
        BundleGroup {
            id: "math",
            title_key: "preinstalledTools.bundleMathTitle",
            description_key: "preinstalledTools.bundleMathDescription",
            tools: installable
                .iter()
                .filter(|tool| MATH_TOOL_IDS.contains(&tool.tool_id.as_str()))
                .collect(),
        },
    ];
    let others = installable
        .iter()
        .filter(|tool| {
            !DOCUMENT_TOOL_IDS.contains(&tool.tool_id.as_str())
                && !MATH_TOOL_IDS.contains(&tool.tool_id.as_str())
        })
        .collect::<Vec<_>>();
    if !others.is_empty() {
        groups.push(BundleGroup {
            id: "other",
            title_key: "preinstalledTools.bundleOtherTitle",
            description_key: "preinstalledTools.bundleOtherDescription",
            tools: others,
        });
    }
    groups.retain(|group| !group.tools.is_empty());
    groups
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleStatus {
    Ready,
    NotInstalled,
    Partial { installed: usize, total: usize },
    Update { count: usize },
}

pub fn bundle_status(tools: &[&InstallableTool]) -> BundleStatus {
    let total = tools.len();
    let ready = tools
        .iter()
        .filter(|tool| tool.status == "upToDate")
        .count();
    let updatable = tools.iter().filter(|tool| tool.status == "update").count();
    if updatable > 0 {
        BundleStatus::Update { count: updatable }
    } else if total > 0 && ready == total {
        BundleStatus::Ready
    } else if ready == 0 {
        BundleStatus::NotInstalled
    } else {
        BundleStatus::Partial {
            installed: ready,
            total,
        }
    }
}

pub fn format_megabytes(bytes: u64) -> String {
    let megabytes = bytes as f64 / (1024.0 * 1024.0);
    if megabytes >= 100.0 {
        format!("{megabytes:.0}")
    } else {
        format!("{megabytes:.1}")
    }
}

pub fn is_math_modeling_plugin_id(plugin_id: &str) -> bool {
    matches!(plugin_id.trim(), "math-modeling" | MATH_MODELING_PLUGIN_ID)
}

/// 数学建模插件依赖的预装工具组与工具 ID；其它插件返回空（不臆造关联）。
pub fn tool_ids_for_plugin(plugin_id: &str) -> &'static [&'static str] {
    if is_math_modeling_plugin_id(plugin_id) {
        MATH_TOOL_IDS
    } else {
        &[]
    }
}

pub fn missing_tools_for_plugin(plugin_id: &str, installable: &[InstallableTool]) -> Vec<String> {
    let tool_ids = tool_ids_for_plugin(plugin_id);
    installable
        .iter()
        .filter(|tool| tool_ids.contains(&tool.tool_id.as_str()) && tool.status != "upToDate")
        .map(|tool| tool.tool_id.clone())
        .collect()
}

// ── 测试 ───────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn temp_root(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("nibi-preinstalled-test-{label}-{}", unique_token()));
        fs::create_dir_all(&root).expect("create temp root");
        root
    }

    fn tar_header(name: &str, size: usize, mode: u32, typeflag: u8) -> [u8; 512] {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        let copied = name_bytes.len().min(100);
        header[..copied].copy_from_slice(&name_bytes[..copied]);
        let mode_text = format!("{mode:07o}\0");
        header[100..108].copy_from_slice(&mode_text.as_bytes()[..8]);
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_text = format!("{size:011o}\0");
        header[124..136].copy_from_slice(&size_text.as_bytes()[..12]);
        header[136..148].copy_from_slice(b"00000000000\0");
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u64 = header
            .iter()
            .enumerate()
            .map(|(index, byte)| {
                if (148..156).contains(&index) {
                    u64::from(b' ')
                } else {
                    u64::from(*byte)
                }
            })
            .sum();
        let checksum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(checksum.as_bytes());
        header
    }

    fn append_tar_entry(tar_bytes: &mut Vec<u8>, name: &str, data: &[u8], mode: u32) {
        tar_bytes.extend_from_slice(&tar_header(name, data.len(), mode, b'0'));
        tar_bytes.extend_from_slice(data);
        let padding = (512 - data.len() % 512) % 512;
        tar_bytes.extend(std::iter::repeat_n(0u8, padding));
    }

    fn build_tar_gz(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut tar_bytes = Vec::new();
        for (name, data, mode) in entries {
            append_tar_entry(&mut tar_bytes, name, data, *mode);
        }
        tar_bytes.extend_from_slice(&[0u8; 1024]);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar_bytes).expect("gzip write");
        encoder.finish().expect("gzip finish")
    }

    #[test]
    fn release_and_paths_match_contract() {
        assert_eq!(
            resolve_release(Some("development"), None),
            Release::Development
        );
        assert_eq!(resolve_release(Some("test"), None), Release::Development);
        assert_eq!(
            resolve_release(Some("production"), Some("preview")),
            Release::Preview
        );
        assert_eq!(resolve_release(None, None), Release::Production);
        let root = temp_root("paths");
        let paths = resolve_paths(&root, Release::Production).expect("paths");
        assert_eq!(
            paths.bin_dir,
            root.join("preinstalled-tools")
                .join("production")
                .join("bin")
        );
        assert!(resolve_paths(Path::new("relative"), Release::Production).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn builtin_catalog_and_licenses_are_valid() {
        let catalog = builtin_catalog().expect("builtin catalog");
        assert_eq!(catalog.len(), 7);
        let qpdf = catalog
            .iter()
            .find(|tool| tool.tool_id == "qpdf")
            .expect("qpdf");
        let resource = match_builtin_resource(qpdf, "win32", "x64").expect("win32 x64");
        assert_eq!(resource.version, "12.4.2");
        assert_eq!(resource.entries[0].name, "qpdf");
        assert!(match_builtin_resource(qpdf, "linux", "x64").is_none());
        let licenses = licenses().expect("licenses");
        assert_eq!(licenses.len(), catalog.len());
        for tool in catalog {
            assert!(license_for(&tool.tool_id).is_some());
        }
    }

    #[test]
    fn catalog_checksum_guard_and_fail_safe_reading() {
        let root = temp_root("catalog");
        let catalog = CatalogFile {
            schema_version: 1,
            tools: vec![CatalogTool {
                tool_id: "qpdf".to_owned(),
                display_name: "qpdf".to_owned(),
                version: "12.4.2".to_owned(),
                install_dir: root.join("install").to_string_lossy().into_owned(),
                entries: vec![CatalogEntry {
                    name: "qpdf".to_owned(),
                    target: root
                        .join("install")
                        .join("bin")
                        .join("qpdf.exe")
                        .to_string_lossy()
                        .into_owned(),
                    args: vec![],
                    env: vec![],
                    form: EntryForm::Script,
                }],
                download: None,
            }],
        };
        assert_eq!(load_local_catalog(&root).expect("missing"), None);
        write_catalog_with_integrity(&root, &catalog).expect("write");
        let loaded = load_local_catalog(&root).expect("load").expect("catalog");
        assert_eq!(loaded.tools.len(), 1);
        let sidecar = fs::read_to_string(root.join("catalog.json.sha256")).expect("sidecar");
        assert_eq!(
            sidecar.trim(),
            compute_catalog_checksum(&serialize_catalog_file(&catalog).into_bytes())
        );

        fs::write(root.join("catalog.json.sha256"), "0".repeat(64)).expect("tamper");
        assert!(
            load_local_catalog(&root).is_err(),
            "checksum mismatch must fail closed"
        );
        fs::write(root.join("catalog.json"), "{not json").expect("corrupt");
        let _ = fs::remove_file(root.join("catalog.json.sha256"));
        assert!(
            load_local_catalog(&root).is_err(),
            "corrupt catalog must fail closed"
        );
        let state =
            read_state_with_env(&root, Release::Production, &[], "win32", "x64").expect("state");
        assert!(!state.catalog_available);
        assert!(state.tools.is_none());
        assert!(state.unmanaged_entry_names.is_empty());
        assert!(!state.installable.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn state_reports_installable_and_entry_sync() {
        let root = temp_root("state");
        let paths = resolve_paths(&root, Release::Development).expect("paths");
        fs::create_dir_all(&paths.bin_dir).expect("bin");
        fs::write(paths.bin_dir.join("qpdf"), "#!/bin/sh\n").expect("entry");
        fs::write(paths.bin_dir.join("orphan.txt"), "x").expect("orphan");
        let install_dir = paths
            .tools_dir
            .join("qpdf")
            .join("qpdf-12.4.2-win32-x64-r1");
        let catalog = CatalogFile {
            schema_version: 1,
            tools: vec![CatalogTool {
                tool_id: "qpdf".to_owned(),
                display_name: "qpdf".to_owned(),
                version: "12.4.2".to_owned(),
                install_dir: install_dir.to_string_lossy().into_owned(),
                entries: vec![CatalogEntry {
                    name: "qpdf".to_owned(),
                    target: install_dir
                        .join("bin")
                        .join("qpdf.exe")
                        .to_string_lossy()
                        .into_owned(),
                    args: vec![],
                    env: vec![],
                    form: EntryForm::Script,
                }],
                download: None,
            }],
        };
        write_catalog_with_integrity(&paths.root_dir, &catalog).expect("write catalog");
        let state =
            read_state_with_env(&root, Release::Development, &[], "win32", "x64").expect("state");
        assert!(state.catalog_available);
        assert!(state.cdn_configured);
        assert_eq!(state.tools.as_ref().map(Vec::len), Some(1));
        let qpdf = state
            .installable
            .iter()
            .find(|tool| tool.tool_id == "qpdf")
            .expect("qpdf");
        assert_eq!(qpdf.status, "upToDate");
        let pandoc = state
            .installable
            .iter()
            .find(|tool| tool.tool_id == "pandoc")
            .expect("pandoc");
        assert_eq!(pandoc.status, "install");
        assert_eq!(state.unmanaged_entry_names, vec!["orphan.txt".to_owned()]);
        assert!(!state.tools.expect("tools")[0].entry_out_of_sync);

        // 版本不同 → update
        let mut outdated = catalog.clone();
        outdated.tools[0].version = "1.0.0".to_owned();
        write_catalog_with_integrity(&paths.root_dir, &outdated).expect("write");
        let state =
            read_state_with_env(&root, Release::Development, &[], "win32", "x64").expect("state");
        assert_eq!(
            state
                .installable
                .iter()
                .find(|tool| tool.tool_id == "qpdf")
                .map(|tool| tool.status.as_str()),
            Some("update")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remove_entries_is_fail_safe_and_prunes_catalog() {
        let root = temp_root("remove");
        let paths = resolve_paths(&root, Release::Production).expect("paths");
        fs::create_dir_all(&paths.bin_dir).expect("bin");
        fs::write(paths.bin_dir.join("qpdf"), "entry").expect("write");
        fs::write(paths.bin_dir.join("other"), "keep").expect("write");
        let err = remove_tool_entries(&root, Release::Production, "qpdf", "win32")
            .expect_err("no catalog");
        assert_eq!(err, CATALOG_UNAVAILABLE_ERROR);
        assert!(
            paths.bin_dir.join("qpdf").exists(),
            "fail-safe must not touch entries"
        );

        let install_dir = paths.tools_dir.join("qpdf");
        let catalog = CatalogFile {
            schema_version: 1,
            tools: vec![CatalogTool {
                tool_id: "qpdf".to_owned(),
                display_name: "qpdf".to_owned(),
                version: "12.4.2".to_owned(),
                install_dir: install_dir.to_string_lossy().into_owned(),
                entries: vec![CatalogEntry {
                    name: "qpdf".to_owned(),
                    target: "qpdf.exe".to_owned(),
                    args: vec![],
                    env: vec![],
                    form: EntryForm::Script,
                }],
                download: None,
            }],
        };
        write_catalog_with_integrity(&paths.root_dir, &catalog).expect("write");
        let result =
            remove_tool_entries(&root, Release::Production, "qpdf", "win32").expect("remove");
        assert_eq!(result["removedEntryNames"], json!(["qpdf"]));
        assert!(!paths.bin_dir.join("qpdf").exists());
        assert!(paths.bin_dir.join("other").exists());
        let reloaded = load_local_catalog(&paths.root_dir)
            .expect("load")
            .expect("catalog");
        assert!(reloaded.tools.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cdn_resolution_and_url_encoding() {
        assert_eq!(
            resolve_cdn_base_urls(None),
            vec![DEFAULT_CDN_BASE_URL.to_owned()]
        );
        assert_eq!(
            resolve_cdn_base_urls(Some(
                " https://a.example/ , http://b.example , https://a.example, file://x "
            )),
            vec![
                "https://a.example/".to_owned(),
                "http://b.example".to_owned(),
                "https://a.example".to_owned()
            ]
        );
        assert!(resolve_cdn_base_urls(Some("ftp://only")).is_empty());
        assert_eq!(
            join_download_url(
                "https://cdn.example///",
                "preinstalled-tools/x/a+b 1.tar.gz"
            ),
            "https://cdn.example/preinstalled-tools/x/a%2Bb%201.tar.gz"
        );
        assert!(is_valid_archive_path("preinstalled-tools/qpdf/a.tar.gz"));
        assert!(!is_valid_archive_path("../escape.tar.gz"));
        assert!(!is_valid_archive_path("preinstalled-tools\\a"));
        assert!(!is_valid_archive_path("C:/a"));
    }

    struct FakeTransport {
        responses: Vec<Result<Vec<u8>, DownloadFailure>>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl DownloadTransport for FakeTransport {
        fn fetch(
            &self,
            url: &str,
            dest: &Path,
            _max_size: u64,
            on_bytes: &mut dyn FnMut(u64),
        ) -> Result<(), DownloadFailure> {
            let index = {
                let mut calls = self.calls.lock().expect("calls");
                calls.push(url.to_owned());
                calls.len() - 1
            };
            match self.responses.get(index) {
                Some(Ok(bytes)) => {
                    fs::write(dest, bytes).map_err(|error| {
                        DownloadFailure::new(DownloadErrorKind::DiskSpace, error.to_string())
                    })?;
                    on_bytes(bytes.len() as u64);
                    Ok(())
                }
                Some(Err(failure)) => Err(failure.clone()),
                None => Err(DownloadFailure::new(
                    DownloadErrorKind::Network,
                    "no fixture",
                )),
            }
        }
    }

    #[test]
    fn download_transaction_retries_candidates_and_verifies() {
        let root = temp_root("download");
        let payload = b"archive-bytes".to_vec();
        let archive = ArchiveSpec {
            format: "tar.gz".to_owned(),
            size_bytes: payload.len() as u64,
            sha256: sha256_hex(&payload),
            path: "preinstalled-tools/demo/demo-r1.tar.gz".to_owned(),
        };
        let transport = FakeTransport {
            responses: vec![
                Err(DownloadFailure::new(DownloadErrorKind::Network, "offline")),
                Ok(payload.clone()),
            ],
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let mut events = Vec::new();
        let result = download_archive(
            "demo",
            "1.0.0",
            &archive,
            &[
                "https://a.example".to_owned(),
                "https://b.example".to_owned(),
            ],
            &root,
            &transport,
            &mut |event| events.push(event),
        )
        .expect("download");
        assert_eq!(result.archive_path, root.join("demo").join("1.0.0.tar.gz"));
        assert_eq!(fs::read(&result.archive_path).expect("read"), payload);
        assert_eq!(transport.calls.lock().expect("calls").len(), 2);
        assert!(events.iter().any(|event| matches!(
            event,
            DownloadEvent::Phase {
                phase: DownloadPhase::Verifying,
                ..
            }
        )));

        let bad_transport = FakeTransport {
            responses: vec![Ok(b"wrong".to_vec())],
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let failure = download_archive(
            "demo",
            "1.0.0",
            &archive,
            &["https://a.example".to_owned()],
            &root,
            &bad_transport,
            &mut |_| {},
        )
        .expect_err("checksum");
        assert_eq!(failure.kind, DownloadErrorKind::Checksum);

        let disk_transport = FakeTransport {
            responses: vec![Err(DownloadFailure::new(
                DownloadErrorKind::DiskSpace,
                "full",
            ))],
            calls: std::sync::Mutex::new(Vec::new()),
        };
        let failure = download_archive(
            "demo",
            "1.0.0",
            &archive,
            &[
                "https://a.example".to_owned(),
                "https://b.example".to_owned(),
            ],
            &root,
            &disk_transport,
            &mut |_| {},
        )
        .expect_err("disk");
        assert_eq!(failure.kind, DownloadErrorKind::DiskSpace);
        assert_eq!(
            disk_transport.calls.lock().expect("calls").len(),
            1,
            "disk-space is terminal"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn disk_space_precheck_uses_available_bytes() {
        let root = temp_root("space");
        assert!(check_disk_space_with(&root, 100, |_| Ok(100)).is_ok());
        let failure = check_disk_space_with(&root, 101, |_| Ok(100)).expect_err("too small");
        assert_eq!(failure.kind, DownloadErrorKind::DiskSpace);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn tar_extraction_rejects_traversal_and_links() {
        let root = temp_root("tar");
        let archive = root.join("safe.tar.gz");
        fs::write(
            &archive,
            build_tar_gz(&[
                ("top.txt", b"hello", 0o644),
                ("bin/tool.sh", b"#!/bin/sh\necho ok\n", 0o755),
            ]),
        )
        .expect("write archive");
        let unpack = root.join("unpack");
        unpack_tar_gz(&archive, &unpack).expect("unpack");
        assert_eq!(fs::read(unpack.join("top.txt")).expect("read"), b"hello");
        assert_eq!(
            fs::read(unpack.join("bin").join("tool.sh")).expect("read"),
            b"#!/bin/sh\necho ok\n"
        );

        // 手工构造 ../escape 条目
        let mut tar_bytes = Vec::new();
        {
            let mut header = [0u8; 512];
            let name = b"../escape.txt";
            header[..name.len()].copy_from_slice(name);
            header[100..107].copy_from_slice(b"0000644");
            header[124..135].copy_from_slice(b"00000000005");
            header[156] = b'0';
            let sum: u64 = header
                .iter()
                .enumerate()
                .map(|(index, byte)| {
                    if (148..156).contains(&index) {
                        u64::from(b' ')
                    } else {
                        u64::from(*byte)
                    }
                })
                .sum();
            let checksum = format!("{sum:06o}\0 ");
            header[148..156].copy_from_slice(checksum.as_bytes());
            tar_bytes.extend_from_slice(&header);
            let mut data = [0u8; 512];
            data[..5].copy_from_slice(b"hello");
            tar_bytes.extend_from_slice(&data);
            tar_bytes.extend_from_slice(&[0u8; 1024]);
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar_bytes).expect("gzip");
        let bad = root.join("bad.tar.gz");
        fs::write(&bad, encoder.finish().expect("finish")).expect("write");
        let error = unpack_tar_gz(&bad, &root.join("bad-unpack")).expect_err("escape");
        assert!(error.contains("逃逸"), "{error}");

        let mut link_tar = Vec::new();
        {
            let mut header = [0u8; 512];
            header[..5].copy_from_slice(b"link1");
            header[100..107].copy_from_slice(b"0000777");
            header[124..135].copy_from_slice(b"00000000000");
            header[156] = b'2';
            let sum: u64 = header
                .iter()
                .enumerate()
                .map(|(index, byte)| {
                    if (148..156).contains(&index) {
                        u64::from(b' ')
                    } else {
                        u64::from(*byte)
                    }
                })
                .sum();
            let checksum = format!("{sum:06o}\0 ");
            header[148..156].copy_from_slice(checksum.as_bytes());
            link_tar.extend_from_slice(&header);
            link_tar.extend_from_slice(&[0u8; 1024]);
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&link_tar).expect("gzip");
        let bad_link = root.join("link.tar.gz");
        fs::write(&bad_link, encoder.finish().expect("finish")).expect("write");
        let error = unpack_tar_gz(&bad_link, &root.join("link-unpack")).expect_err("link");
        assert!(error.contains("链接"), "{error}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn entry_script_shim_and_env_actions() {
        let install_dir = Path::new("/opt/nibi/python r1");
        let specs = vec![
            EntryEnvSpec {
                name: "PYTHONNOUSERSITE".to_owned(),
                action: EntryEnvAction::Set,
                value: Some("1".to_owned()),
            },
            EntryEnvSpec {
                name: "PIP_CONSTRAINT".to_owned(),
                action: EntryEnvAction::Set,
                value: Some("${INSTALL_DIR_URL}/constraints.txt".to_owned()),
            },
            EntryEnvSpec {
                name: "PYTHONHOME".to_owned(),
                action: EntryEnvAction::Unset,
                value: None,
            },
        ];
        let script = build_entry_script(
            "/opt/nibi/python r1/overlay/Scripts/python.exe",
            &["-I".to_owned(), "a'b".to_owned()],
            &specs,
            install_dir,
        );
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains("export PYTHONNOUSERSITE='1'"));
        assert!(script.contains("unset PYTHONHOME"));
        assert!(script.contains("'\\''"));
        assert!(script.contains(
            "exec '/opt/nibi/python r1/overlay/Scripts/python.exe' '-I' 'a'\\''b' \"$@\""
        ));

        let shim = build_shim_config(
            "C:\\tools\\python.exe",
            &["-I".to_owned()],
            &specs,
            Path::new("C:\\tools"),
        );
        let parsed: Value = serde_json::from_str(&shim).expect("shim json");
        assert_eq!(parsed["schemaVersion"], 1);
        assert_eq!(parsed["target"], "C:\\tools\\python.exe");
        assert_eq!(parsed["env"].as_array().expect("env").len(), 3);
        assert!(parsed["env"][2].get("value").is_none());
        assert!(
            parsed["env"][1]["value"]
                .as_str()
                .expect("value")
                .ends_with("/constraints.txt")
        );

        let base = BTreeMap::from([
            ("PYTHONHOME".to_owned(), "/old".to_owned()),
            ("EMPTY".to_owned(), String::new()),
        ]);
        let default_spec = vec![
            EntryEnvSpec {
                name: "EMPTY".to_owned(),
                action: EntryEnvAction::Default,
                value: Some("fallback".to_owned()),
            },
            EntryEnvSpec {
                name: "KEEP".to_owned(),
                action: EntryEnvAction::Default,
                value: Some("fallback".to_owned()),
            },
        ];
        let mut base_with_keep = base.clone();
        base_with_keep.insert("KEEP".to_owned(), "existing".to_owned());
        let applied = apply_entry_env_actions(&base_with_keep, &default_spec, install_dir, None);
        assert_eq!(applied.get("EMPTY").map(String::as_str), Some("fallback"));
        assert_eq!(applied.get("KEEP").map(String::as_str), Some("existing"));
    }

    #[test]
    fn placeholder_expansion_and_url_encoding() {
        let (dir, prefix_fragment, url_fragment) = if cfg!(windows) {
            (
                Path::new("C:\\Users\\测试 用户\\.nibi\\tools\\python r1"),
                "--prefix=C:\\Users\\测试 用户\\.nibi\\tools\\python r1",
                "--url=file:///C:/Users/",
            )
        } else {
            (
                Path::new("/Users/测试 用户/.nibi/tools/python r1"),
                "--prefix=/Users/测试 用户/.nibi/tools/python r1",
                "--url=file:///Users/",
            )
        };
        let expanded = expand_install_placeholders(
            "--prefix=${INSTALL_DIR} --url=${INSTALL_DIR_URL} --tmp=${CHECK_TEMP_URL}",
            dir,
            Some("file:///tmp/check"),
        );
        assert!(expanded.contains(prefix_fragment), "{expanded}");
        assert!(expanded.contains(url_fragment), "{expanded}");
        assert!(expanded.contains("--tmp=file:///tmp/check"), "{expanded}");
        assert!(expanded.contains("%E6%B5%8B%E8%AF%95") || expanded.contains("%e6%b5%8b%e8%af%95"));
        let spaced = std::env::temp_dir().join("nibi a b.txt");
        let url = file_url(&spaced);
        assert!(url.starts_with("file://"), "{url}");
        assert!(url.to_ascii_lowercase().contains("%20"), "{url}");
    }

    struct InstallFixture {
        root: PathBuf,
        data_root: PathBuf,
        payload: Vec<u8>,
        archive_spec: ArchiveSpec,
        target_name: &'static str,
        check_args: Vec<String>,
    }

    fn make_install_fixture(label: &str) -> InstallFixture {
        let root = temp_root(label);
        let data_root = root.join("data");
        fs::create_dir_all(&data_root).expect("data root");
        let (target_name, check_args, target_data): (&'static str, Vec<String>, Vec<u8>) =
            if cfg!(windows) {
                let system_root =
                    std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
                (
                    "check.exe",
                    vec!["/c".to_owned(), "echo nibi-tool-ok".to_owned()],
                    fs::read(Path::new(&system_root).join("System32").join("cmd.exe"))
                        .expect("read cmd.exe"),
                )
            } else {
                (
                    "check.sh",
                    Vec::new(),
                    b"#!/bin/sh\necho nibi-tool-ok\n".to_vec(),
                )
            };
        let target_key = format!("bin/{target_name}");
        let mut entries: Vec<(&str, &[u8], u32)> = vec![
            (
                "bin/resource.txt",
                b"placeholder=/__nibi_demo_install__\n",
                0o644,
            ),
            ("LICENSES/demo/COPYING", b"license\n", 0o644),
            ("skipped.txt", b"skip me\n", 0o644),
        ];
        entries.push((target_key.as_str(), target_data.as_slice(), 0o755));
        let payload = build_tar_gz(&entries);
        let archive_spec = ArchiveSpec {
            format: "tar.gz".to_owned(),
            size_bytes: payload.len() as u64,
            sha256: sha256_hex(&payload),
            path: "preinstalled-tools/demo/demo-r1.tar.gz".to_owned(),
        };
        InstallFixture {
            root,
            data_root,
            payload,
            archive_spec,
            target_name,
            check_args,
        }
    }

    #[test]
    fn install_transaction_runs_end_to_end_and_rolls_back_failed_checks() {
        let fixture = make_install_fixture("install");
        let paths = resolve_paths(&fixture.data_root, Release::Development).expect("paths");
        let target_name = fixture.target_name;
        let resource = BuiltinResource {
            tool_id: "demo".to_owned(),
            display_name: "Demo".to_owned(),
            resource_id: "demo-r1".to_owned(),
            version: "1.0.0".to_owned(),
            platforms: vec![("win32".to_owned(), "x64".to_owned())],
            binary_arch: "x64".to_owned(),
            installed_size_bytes: 1_048_576,
            required_files: vec![
                "bin/resource.txt".to_owned(),
                "LICENSES/demo/COPYING".to_owned(),
                format!("bin/{target_name}"),
            ],
            rewrite: vec![RewriteSpec {
                path: "bin/resource.txt".to_owned(),
                placeholder: "/__nibi_demo_install__".to_owned(),
                mode: "text".to_owned(),
            }],
            entries: vec![CatalogEntry {
                name: "demo-tool".to_owned(),
                target: format!("bin/{target_name}"),
                args: vec!["fixed".to_owned()],
                env: vec![EntryEnvSpec {
                    name: "DEMO_DIR".to_owned(),
                    action: EntryEnvAction::Set,
                    value: Some("${INSTALL_DIR}".to_owned()),
                }],
                form: EntryForm::Script,
            }],
            runtime_checks: vec![RuntimeCheck {
                entry: "demo-tool".to_owned(),
                args: fixture.check_args.clone(),
                expected_output: "nibi-tool-ok".to_owned(),
                timeout_ms: 15_000,
            }],
            download: fixture.archive_spec.clone(),
        };
        let tool_dir = paths.tools_dir.join("demo");
        fs::create_dir_all(&tool_dir).expect("tool dir");
        let published = tool_dir.join("1.0.0.tar.gz");
        fs::write(&published, &fixture.payload).expect("published archive");

        let placeholder = CatalogFile {
            schema_version: 1,
            tools: vec![CatalogTool {
                tool_id: "demo".to_owned(),
                display_name: "Demo".to_owned(),
                version: "0.9.0".to_owned(),
                install_dir: tool_dir.join("demo-r0").to_string_lossy().into_owned(),
                entries: vec![CatalogEntry {
                    name: "old-entry".to_owned(),
                    target: "old".to_owned(),
                    args: vec![],
                    env: vec![],
                    form: EntryForm::Script,
                }],
                download: Some(fixture.archive_spec.clone()),
            }],
        };
        write_catalog_with_integrity(&paths.root_dir, &placeholder).expect("catalog");
        let install_dir = tool_dir.join("demo-r1");
        let unpack_root = tool_dir.join("unpack-test");
        fs::create_dir_all(&unpack_root).expect("unpack root");
        let mut progress_log = Vec::new();
        {
            let mut progress = |value: Value| progress_log.push(value);
            let staged = StagedInstall {
                paths: &paths,
                tool_dir: &tool_dir,
                install_dir: &install_dir,
                unpack_dir: &unpack_root,
                resource: &resource,
                tool_id: "demo",
                platform: if cfg!(windows) { "win32" } else { "linux" },
                env: &[],
                shim_source: &ShimSource::Disabled,
                existing_catalog: Some(&placeholder),
                previous_record: placeholder.tools.first(),
            };
            let result = install_from_unpack(&staged, &mut progress).expect("install");
            assert_eq!(result["toolId"], "demo");
            assert_eq!(result["entryForm"], "script");
            assert_eq!(result["runtimeChecks"][0]["ok"], true);
        }
        let install_dir_str = install_dir.to_string_lossy().replace('\\', "/");
        let rewritten =
            fs::read_to_string(install_dir.join("bin").join("resource.txt")).expect("rewrite");
        assert_eq!(rewritten, format!("placeholder={install_dir_str}\n"));
        assert!(
            install_dir.join("skipped.txt").exists(),
            "unreferenced files stay inside install dir"
        );
        assert!(
            !paths.bin_dir.join("old-entry").exists(),
            "stale entries removed"
        );
        assert!(paths.bin_dir.join("demo-tool").is_file());
        let script = fs::read_to_string(paths.bin_dir.join("demo-tool")).expect("script");
        assert!(script.contains("export DEMO_DIR="));
        let catalog = load_local_catalog(&paths.root_dir)
            .expect("load")
            .expect("catalog");
        assert_eq!(catalog.tools.len(), 1);
        assert_eq!(catalog.tools[0].version, "1.0.0");
        assert_eq!(catalog.tools[0].entries[0].form, EntryForm::Script);
        assert!(
            progress_log
                .iter()
                .any(|event| event["phase"] == "registering")
        );

        let mut failing = resource.clone();
        failing.runtime_checks[0].expected_output = "definitely-missing-marker".to_owned();
        let catalog_before = load_local_catalog(&paths.root_dir)
            .expect("load")
            .expect("catalog");
        let unpack_fail_path = tool_dir.join(".unpack-fail-src");
        fs::create_dir_all(&unpack_fail_path).expect("unpack fail root");
        let mut progress = |_| {};
        let staged_fail = StagedInstall {
            paths: &paths,
            tool_dir: &tool_dir,
            install_dir: &install_dir,
            unpack_dir: &unpack_fail_path,
            resource: &failing,
            tool_id: "demo",
            platform: if cfg!(windows) { "win32" } else { "linux" },
            env: &[],
            shim_source: &ShimSource::Disabled,
            existing_catalog: Some(&catalog_before),
            previous_record: catalog_before.tools.first(),
        };
        let failure =
            install_from_unpack(&staged_fail, &mut progress).expect_err("runtime check fails");
        assert_eq!(failure.phase, "runtime-check");
        assert!(install_dir.is_dir(), "displaced old dir restored");
        let catalog_after = load_local_catalog(&paths.root_dir)
            .expect("load")
            .expect("catalog");
        assert_eq!(catalog_after, catalog_before);
        let _ = fs::remove_dir_all(&fixture.root);
    }

    #[test]
    fn math_plugin_recognition_and_groups() {
        let installable = vec![
            InstallableTool {
                tool_id: "python".to_owned(),
                display_name: "Python".to_owned(),
                version: "3.12.16".to_owned(),
                resource_id: "python-r1".to_owned(),
                status: "install".to_owned(),
                download_size_bytes: 1,
                installed_size_bytes: 2,
            },
            InstallableTool {
                tool_id: "nibi-math-venv".to_owned(),
                display_name: "Math Venv".to_owned(),
                version: "3.12.10".to_owned(),
                resource_id: "venv-r1".to_owned(),
                status: "install".to_owned(),
                download_size_bytes: 1,
                installed_size_bytes: 2,
            },
            InstallableTool {
                tool_id: "nibi-math-tex".to_owned(),
                display_name: "Math TeX".to_owned(),
                version: "2026".to_owned(),
                resource_id: "tex-r1".to_owned(),
                status: "upToDate".to_owned(),
                download_size_bytes: 1,
                installed_size_bytes: 2,
            },
            InstallableTool {
                tool_id: "custom".to_owned(),
                display_name: "Custom".to_owned(),
                version: "1".to_owned(),
                resource_id: "custom-r1".to_owned(),
                status: "install".to_owned(),
                download_size_bytes: 1,
                installed_size_bytes: 2,
            },
        ];
        let groups = group_installable_tools(&installable);
        assert_eq!(
            groups.iter().map(|group| group.id).collect::<Vec<_>>(),
            vec!["documents", "math", "other"]
        );
        assert_eq!(
            bundle_status(&groups[1].tools),
            BundleStatus::Partial {
                installed: 1,
                total: 2
            }
        );
        assert_eq!(bundle_status(&groups[0].tools), BundleStatus::NotInstalled);
        assert!(is_math_modeling_plugin_id("math-modeling"));
        assert!(is_math_modeling_plugin_id("math-modeling@nibi-official"));
        assert_eq!(
            tool_ids_for_plugin("math-modeling@nibi-official"),
            MATH_TOOL_IDS
        );
        assert!(tool_ids_for_plugin("design").is_empty());
        assert_eq!(
            missing_tools_for_plugin("math-modeling", &installable),
            vec!["nibi-math-venv".to_owned()]
        );
        assert_eq!(format_megabytes(5 * 1024 * 1024), "5.0");
        assert_eq!(format_megabytes(150 * 1024 * 1024), "150");
        let mut updated = installable.clone();
        updated[1].status = "update".to_owned();
        let groups = group_installable_tools(&updated);
        assert_eq!(
            bundle_status(&groups[1].tools),
            BundleStatus::Update { count: 1 }
        );
    }

    #[test]
    fn shim_path_resolution_and_kernel_path_prefix() {
        let root = temp_root("shim");
        let exe = root.join("app").join("nibi.exe");
        fs::create_dir_all(exe.parent().expect("parent")).expect("exe dir");
        let shim = root
            .join("app")
            .join("preinstalled-entry-shim")
            .join(SHIM_BINARY_NAME);
        fs::create_dir_all(shim.parent().expect("parent")).expect("shim dir");
        fs::write(&shim, b"MZ").expect("shim");
        assert_eq!(
            resolve_entry_shim_path(&[], &exe, "win32"),
            Some(shim.clone())
        );
        assert_eq!(resolve_entry_shim_path(&[], &exe, "darwin"), None);
        let env_shim = root.join("custom-shim.exe");
        fs::write(&env_shim, b"MZ").expect("env shim");
        assert_eq!(
            resolve_entry_shim_path(
                &[(
                    ENTRY_SHIM_ENV.to_owned(),
                    env_shim.to_string_lossy().into_owned()
                )],
                &exe,
                "win32"
            ),
            Some(env_shim)
        );

        let bin = root.join("bin");
        let base = if cfg!(windows) {
            std::ffi::OsString::from("C:\\Windows\\System32")
        } else {
            std::ffi::OsString::from("/usr/bin")
        };
        let path = build_preinstalled_path(&bin, Some(&base)).expect("path");
        let first = std::env::split_paths(&path).next().expect("first");
        assert_eq!(first, bin);
        let _ = fs::remove_dir_all(root);
    }
}
