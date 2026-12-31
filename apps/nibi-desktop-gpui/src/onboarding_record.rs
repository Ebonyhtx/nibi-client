//! Onboarding 完成记录（W2-07 / H19）：对齐 `docs/onboarding-record-spec.md` 的本地持久化阶段。
//!
//! - 独立 JSON 文件 `<config_dir>/onboarding-record.json`（v2：`deviceMid` / `entries` / `decisions`）；
//!   v1 读取时视为空 `decisions`，下一次业务写入自然落为 v2；损坏文件等价于"从未记录"。
//! - `deviceMid` 来自 `<config_dir>/telemetry-state.json`（与旧桌面同一文件与字段，缺失时生成 UUID 写回，
//!   只补 `deviceMid` 保留其它字段）。
//! - 触发判定（`should_onboard`）按「本机使用证据」三条来源任一命中即存量用户：tasks-index 任意行（含
//!   tombstone）、agent 会话库只读查询 `session` 表、旧版 `<config_dir>/sessions` 目录非空；读不了（非 ENOENT）
//!   一律上抛由 UI 保守判不弹。
//! - 登录认领：`claim_anonymous_record` 在该 userId 无条目/决策且存在匿名条目时把匿名条目移交给该 userId。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};

use crate::paths::ShellPaths;

pub const ONBOARDING_RECORD_FILE: &str = "onboarding-record.json";
pub const TELEMETRY_STATE_FILE: &str = "telemetry-state.json";
pub const ONBOARDING_OCCUPATIONS: &[&str] = &[
    "office",
    "developer",
    "independent",
    "infrastructure",
    "product",
    "design",
    "student",
    "creator",
    "operations",
    "marketing",
    "finance",
    "accounting",
    "legal",
    "other",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingRecordEntry {
    pub user_id: Option<String>,
    pub occupation: Option<String>,
    pub interface_mode: Option<String>,
    pub memory_enabled: Option<bool>,
    pub proactive_suggestions_enabled: Option<bool>,
    pub completed_at: String,
    pub upload_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingEntryInput {
    pub occupation: Option<String>,
    pub interface_mode: Option<String>,
    pub memory_enabled: Option<bool>,
    pub proactive_suggestions_enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingDecision {
    pub user_id: Option<String>,
    pub status: String,
    pub reason: String,
    pub decided_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardingRecordFile {
    pub version: u32,
    pub device_mid: String,
    pub entries: Vec<OnboardingRecordEntry>,
    pub decisions: Vec<OnboardingDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnboardingSettingsPatch {
    pub onboarding_occupation: String,
    pub proactive_suggestions_enabled: bool,
    pub memory_enabled: bool,
}

fn non_empty_string(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
        _ => Err("字段不是非空字符串".to_owned()),
    }
}

fn optional_bool(value: Option<&Value>) -> Result<Option<bool>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        _ => Err("字段不是布尔值".to_owned()),
    }
}

fn parse_entry(value: &Value) -> Result<OnboardingRecordEntry, String> {
    let Some(object) = value.as_object() else {
        return Err("entry 不是对象".to_owned());
    };
    let user_id = non_empty_string(object.get("userId"))?;
    let occupation = match object.get("occupation") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        _ => return Err("occupation 非法".to_owned()),
    };
    let interface_mode = match object.get("interfaceMode") {
        None | Some(Value::Null) => None,
        Some(Value::String(mode)) if mode == "coding" || mode == "office" => Some(mode.clone()),
        _ => return Err("interfaceMode 非法".to_owned()),
    };
    let memory_enabled = optional_bool(object.get("memoryEnabled"))?;
    let proactive_suggestions_enabled = optional_bool(object.get("proactiveSuggestionsEnabled"))?;
    let completed_at = object
        .get("completedAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "completedAt 非法".to_owned())?
        .to_owned();
    if object.get("uploadState").and_then(Value::as_str) != Some("pending") {
        return Err("uploadState 非法".to_owned());
    }
    Ok(OnboardingRecordEntry {
        user_id,
        occupation,
        interface_mode,
        memory_enabled,
        proactive_suggestions_enabled,
        completed_at,
        upload_state: "pending".to_owned(),
    })
}

fn parse_decision(value: &Value) -> Result<OnboardingDecision, String> {
    let Some(object) = value.as_object() else {
        return Err("decision 不是对象".to_owned());
    };
    let user_id = non_empty_string(object.get("userId"))?;
    let status = match object.get("status").and_then(Value::as_str) {
        Some(status @ ("dismissed" | "existing_local_user")) => status.to_owned(),
        _ => return Err("decision status 非法".to_owned()),
    };
    let reason = match object.get("reason").and_then(Value::as_str) {
        Some(reason @ ("user_closed" | "existing_local_task")) => reason.to_owned(),
        _ => return Err("decision reason 非法".to_owned()),
    };
    let decided_at = object
        .get("decidedAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "decidedAt 非法".to_owned())?
        .to_owned();
    Ok(OnboardingDecision {
        user_id,
        status,
        reason,
        decided_at,
    })
}

pub fn parse_record_file(text: &str) -> Option<OnboardingRecordFile> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let version = object.get("version").and_then(Value::as_u64)?;
    if version != 1 && version != 2 {
        return None;
    }
    let device_mid = object
        .get("deviceMid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_owned();
    let entries = object
        .get("entries")?
        .as_array()?
        .iter()
        .map(parse_entry)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let decisions: Vec<OnboardingDecision> = match (version, object.get("decisions")) {
        (1, _) => Vec::new(),
        (_, None) => Vec::new(),
        (_, Some(Value::Array(items))) => items
            .iter()
            .map(parse_decision)
            .collect::<Result<Vec<_>, _>>()
            .ok()?,
        _ => return None,
    };
    Some(OnboardingRecordFile {
        version: 2,
        device_mid,
        entries,
        decisions,
    })
}

pub fn entry_to_value(entry: &OnboardingRecordEntry) -> Value {
    json!({
        "userId": entry.user_id,
        "occupation": entry.occupation,
        "interfaceMode": entry.interface_mode,
        "memoryEnabled": entry.memory_enabled,
        "proactiveSuggestionsEnabled": entry.proactive_suggestions_enabled,
        "completedAt": entry.completed_at,
        "uploadState": entry.upload_state,
    })
}

fn decision_to_value(decision: &OnboardingDecision) -> Value {
    json!({
        "userId": decision.user_id,
        "status": decision.status,
        "reason": decision.reason,
        "decidedAt": decision.decided_at,
    })
}

pub fn serialize_record_file(file: &OnboardingRecordFile) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(&json!({
        "version": 2,
        "deviceMid": file.device_mid,
        "entries": file.entries.iter().map(entry_to_value).collect::<Vec<_>>(),
        "decisions": file.decisions.iter().map(decision_to_value).collect::<Vec<_>>(),
    }))
    .map_err(|error| error.to_string())
}

fn read_record_file(path: &Path) -> Option<OnboardingRecordFile> {
    let text = fs::read_to_string(path).ok()?;
    parse_record_file(&text)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("目标路径缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    let temp = parent.join(format!(
        ".{}.tmp-{}-{stamp}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("json"),
        std::process::id()
    ));
    fs::write(&temp, bytes).map_err(|error| format!("写入临时文件失败：{error}"))?;
    if path.exists() {
        fs::remove_file(path).map_err(|error| {
            let _ = fs::remove_file(&temp);
            format!("替换旧文件失败：{error}")
        })?;
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("提交文件失败：{error}")
    })
}

fn save_record_file(path: &Path, file: &OnboardingRecordFile) -> Result<(), String> {
    let bytes = serialize_record_file(file)?;
    atomic_write(path, &bytes)
}

fn create_file(device_mid: &str) -> OnboardingRecordFile {
    OnboardingRecordFile {
        version: 2,
        device_mid: device_mid.to_owned(),
        entries: Vec::new(),
        decisions: Vec::new(),
    }
}

fn has_identity_record(file: &OnboardingRecordFile, user_id: Option<&str>) -> bool {
    file.entries
        .iter()
        .any(|entry| entry.user_id.as_deref() == user_id)
        || file
            .decisions
            .iter()
            .any(|decision| decision.user_id.as_deref() == user_id)
}

// ── deviceMid ────────────────────────────────────────────────────────────────

/// 读取或生成设备 id：沿用 `<config_dir>/telemetry-state.json` 的 `deviceMid` 字段；
/// 已有合法值时不写盘，缺失时只补该字段并保留文件内其它字段。
pub fn ensure_device_mid(config_dir: &Path) -> String {
    let state_path = config_dir.join(TELEMETRY_STATE_FILE);
    let mut state: Map<String, Value> = fs::read_to_string(&state_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    if let Some(existing) = state
        .get("deviceMid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return existing.to_owned();
    }
    let generated = crate::share::uuid_token();
    state.insert("deviceMid".into(), json!(generated));
    if let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(state)) {
        let _ = atomic_write(&state_path, &bytes);
    }
    generated
}

// ── 记录读写 ─────────────────────────────────────────────────────────────────

pub fn record_file_path(config_dir: &Path) -> PathBuf {
    config_dir.join(ONBOARDING_RECORD_FILE)
}

pub fn read_records_at(path: &Path) -> Option<OnboardingRecordFile> {
    read_record_file(path)
}

fn now_iso() -> String {
    crate::extensions::now_iso()
}

pub fn append_record_at(
    path: &Path,
    device_mid: &str,
    user_id: Option<&str>,
    input: &OnboardingEntryInput,
    completed_at: &str,
) -> Result<(), String> {
    let existing = read_record_file(path);
    // 文件内的 deviceMid 是权威：调用方传不同值只沿用旧值。
    let mut file = existing.unwrap_or_else(|| create_file(device_mid));
    let entry = OnboardingRecordEntry {
        user_id: user_id.map(str::to_owned),
        occupation: input.occupation.clone(),
        interface_mode: input.interface_mode.clone(),
        memory_enabled: input.memory_enabled,
        proactive_suggestions_enabled: input.proactive_suggestions_enabled,
        completed_at: completed_at.to_owned(),
        upload_state: "pending".to_owned(),
    };
    // 校验与 zod schema 同口径后再写入：occupation / interfaceMode 非法直接拒绝。
    let parsed_value = entry_to_value(&entry);
    let entry = parse_entry(&parsed_value).map_err(|error| format!("引导记录校验失败：{error}"))?;
    if let Some(existing) = file
        .entries
        .iter_mut()
        .find(|item| item.user_id == entry.user_id)
    {
        *existing = entry;
    } else {
        file.entries.push(entry);
    }
    file.decisions
        .retain(|decision| decision.user_id != user_id.map(str::to_owned));
    save_record_file(path, &file)
}

pub fn append_record(
    config_dir: &Path,
    device_mid: &str,
    user_id: Option<&str>,
    input: &OnboardingEntryInput,
) -> Result<(), String> {
    append_record_at(
        &record_file_path(config_dir),
        device_mid,
        user_id,
        input,
        &now_iso(),
    )
}

pub fn claim_anonymous_record_at(path: &Path, user_id: Option<&str>) -> Result<(), String> {
    let Some(user_id) = user_id else {
        return Ok(());
    };
    let Some(mut file) = read_record_file(path) else {
        return Ok(());
    };
    if has_identity_record(&file, Some(user_id)) {
        return Ok(());
    }
    if let Some(index) = file
        .entries
        .iter()
        .rposition(|entry| entry.user_id.is_none())
    {
        file.entries[index].user_id = Some(user_id.to_owned());
        return save_record_file(path, &file);
    }
    if let Some(index) = file
        .decisions
        .iter()
        .rposition(|decision| decision.user_id.is_none())
    {
        file.decisions[index].user_id = Some(user_id.to_owned());
        return save_record_file(path, &file);
    }
    Ok(())
}

pub fn should_onboard_at(
    path: &Path,
    device_mid: &str,
    user_id: Option<&str>,
    has_existing_local_task: impl FnOnce() -> Result<bool, String>,
    decided_at: &str,
) -> Result<bool, String> {
    let file = read_record_file(path);
    if let Some(file) = &file
        && has_identity_record(file, user_id)
    {
        return Ok(false);
    }
    if !has_existing_local_task()? {
        return Ok(true);
    }
    let mut file = file.unwrap_or_else(|| create_file(device_mid));
    if has_identity_record(&file, user_id) {
        return Ok(false);
    }
    file.decisions.push(OnboardingDecision {
        user_id: user_id.map(str::to_owned),
        status: "existing_local_user".to_owned(),
        reason: "existing_local_task".to_owned(),
        decided_at: decided_at.to_owned(),
    });
    save_record_file(path, &file)?;
    Ok(false)
}

pub fn dismiss_onboarding_at(
    path: &Path,
    device_mid: &str,
    user_id: Option<&str>,
    decided_at: &str,
) -> Result<(), String> {
    let mut file = read_record_file(path).unwrap_or_else(|| create_file(device_mid));
    let current_user = user_id.map(str::to_owned);
    if file
        .entries
        .iter()
        .any(|entry| entry.user_id == current_user)
    {
        return Ok(());
    }
    let decision = OnboardingDecision {
        user_id: current_user.clone(),
        status: "dismissed".to_owned(),
        reason: "user_closed".to_owned(),
        decided_at: decided_at.to_owned(),
    };
    if let Some(existing) = file
        .decisions
        .iter_mut()
        .find(|item| item.user_id == current_user)
    {
        *existing = decision;
    } else {
        file.decisions.push(decision);
    }
    save_record_file(path, &file)
}

pub fn latest_entry_for<'a>(
    file: &'a OnboardingRecordFile,
    user_id: Option<&str>,
) -> Option<&'a OnboardingRecordEntry> {
    file.entries
        .iter()
        .rev()
        .find(|entry| entry.user_id.as_deref() == user_id)
}

pub fn get_latest_entry_at(path: &Path, user_id: Option<&str>) -> Option<OnboardingRecordEntry> {
    let file = read_record_file(path)?;
    latest_entry_for(&file, user_id).cloned()
}

/// 把当前用户最近一条作答回填成 settings 字段：跳过页记 null 按保守默认（职业 other、偏好关），
/// 未知职业值窄化为 other。
pub fn settings_patch_from_record(
    file: &OnboardingRecordFile,
    user_id: Option<&str>,
) -> Option<OnboardingSettingsPatch> {
    let latest = latest_entry_for(file, user_id)?;
    let occupation = latest
        .occupation
        .as_deref()
        .filter(|value| ONBOARDING_OCCUPATIONS.contains(value))
        .unwrap_or("other");
    Some(OnboardingSettingsPatch {
        onboarding_occupation: occupation.to_owned(),
        proactive_suggestions_enabled: latest.proactive_suggestions_enabled.unwrap_or(false),
        memory_enabled: latest.memory_enabled.unwrap_or(false),
    })
}

pub fn sync_settings_from_record_at(
    path: &Path,
    user_id: Option<&str>,
) -> Option<OnboardingSettingsPatch> {
    let file = read_record_file(path)?;
    settings_patch_from_record(&file, user_id)
}

pub fn update_record_preferences_at(
    path: &Path,
    user_id: Option<&str>,
    memory_enabled: Option<bool>,
    proactive_suggestions_enabled: Option<bool>,
) -> Result<(), String> {
    let Some(mut file) = read_record_file(path) else {
        return Ok(());
    };
    let Some(index) = file
        .entries
        .iter()
        .rposition(|entry| entry.user_id.as_deref() == user_id)
    else {
        return Ok(());
    };
    if let Some(value) = memory_enabled {
        file.entries[index].memory_enabled = Some(value);
    }
    if let Some(value) = proactive_suggestions_enabled {
        file.entries[index].proactive_suggestions_enabled = Some(value);
    }
    save_record_file(path, &file)
}

pub fn clear_records_at(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("删除引导记录失败：{error}")),
    }
}

// ── 本机使用证据（spec §4）────────────────────────────────────────────────────

/// 由进程环境/路径解析 agent 会话库位置（可注入测试）：
/// - env `NIBI_SESSION_DB_PATH` / `NIBI_SESSION_DB`（双别名并存按迭代顺序后者覆盖，与旧实现一致）；
/// - `<存储根>/cli/config.json` 的 `storage.sessionDbPath`（`~/` 展开、相对路径 → 未知跳过）；
/// - 默认 `<cliRoot>/db/db.sqlite`。
///
/// 返回 `Err` 表示配置读不出/解析坏（未知 ≠ 没有，调用方保守判不弹）；`Ok(None)` 表示无法确定。
pub fn resolve_agent_session_db_path(
    env: &[(String, String)],
    home: &Path,
    explicit_config_path: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    let mut from_env: Option<String> = None;
    for (key, value) in env {
        if key == "NIBI_SESSION_DB_PATH" || key == "NIBI_SESSION_DB" {
            from_env = Some(value.clone());
        }
    }
    if let Some(value) = from_env
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        return Ok(expand_mirrored_path(&value, home));
    }
    let storage_dir = env
        .iter()
        .rev()
        .find(|(key, _)| key == "NIBI_STORAGE_DIR")
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let cli_root = match storage_dir {
        Some(storage) => match expand_mirrored_path(&storage, home) {
            Some(path) => path.join("cli"),
            None => return Ok(None),
        },
        None => home.join(".nibi").join("cli"),
    };
    let config_path = explicit_config_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cli_root.join("config.json"));
    let raw = match fs::read_to_string(&config_path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Some(cli_root.join("db").join("db.sqlite")));
        }
        Err(error) => return Err(format!("读取 CLI 配置失败：{error}")),
    };
    let parsed: Value =
        serde_json::from_str(&raw).map_err(|error| format!("解析 CLI 配置失败：{error}"))?;
    let configured = parsed["storage"]["sessionDbPath"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match configured {
        Some(value) => Ok(expand_mirrored_path(value, home)),
        None => Ok(Some(cli_root.join("db").join("db.sqlite"))),
    }
}

fn expand_mirrored_path(value: &str, home: &Path) -> Option<PathBuf> {
    if let Some(rest) = value.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    let path = Path::new(value);
    path.is_absolute().then(|| path.to_path_buf())
}

fn stat_exists(path: &Path) -> Result<bool, String> {
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("读取路径状态失败：{error}")),
    }
}

fn sqlite_has_any_row(path: &Path, table: &str) -> Result<bool, String> {
    if !stat_exists(path)? {
        return Ok(false);
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)
        .map_err(|error| format!("打开 SQLite 失败：{error}"))?;
    let _ = connection.busy_timeout(std::time::Duration::from_millis(2000));
    let exists: i64 = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(|error| format!("查询表结构失败：{error}"))?;
    if exists == 0 {
        return Ok(false);
    }
    let found: i64 = connection
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} LIMIT 1)"),
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("查询记录失败：{error}"))?;
    Ok(found != 0)
}

fn dir_non_empty(path: &Path) -> Result<bool, String> {
    match fs::read_dir(path) {
        Ok(entries) => Ok(entries.flatten().next().is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("读取目录失败：{error}")),
    }
}

/// 本机使用证据：任一来源命中即存量用户；证据读取失败上抛。
pub fn has_existing_local_task(
    paths: &ShellPaths,
    env: &[(String, String)],
) -> Result<bool, String> {
    // 1) 设备全局 tasks-index（含 tombstone）。
    if sqlite_has_any_row(&paths.tasks_index_sqlite(), "tasks")? {
        return Ok(true);
    }
    // 2) agent 会话库只读查询 session 表至少一行。
    if let Some(db_path) = resolve_agent_session_db_path(env, paths.home(), None)?
        && sqlite_has_any_row(&db_path, "session")?
    {
        return Ok(true);
    }
    // 3) 旧版任务快照目录（<config_dir>/sessions，含 .deleted.json）非空。
    dir_non_empty(&paths.config_dir().join("sessions"))
}

fn process_env_pairs() -> Vec<(String, String)> {
    std::env::vars().collect()
}

/// 应用层使用：解析当前 shell 路径与当前登录用户，判定是否需要展示首次引导。
/// 证据读取失败返回 `Err`，调用方保守判"不需要引导"。
pub fn should_onboard_now(user_id: Option<&str>) -> Result<bool, String> {
    let Some(paths) = ShellPaths::resolve() else {
        return Err("找不到用户目录".to_owned());
    };
    let device_mid = ensure_device_mid(paths.config_dir());
    let env = process_env_pairs();
    should_onboard_at(
        &record_file_path(paths.config_dir()),
        &device_mid,
        user_id,
        || has_existing_local_task(&paths, &env),
        &now_iso(),
    )
}

pub fn append_record_now(
    user_id: Option<&str>,
    input: &OnboardingEntryInput,
) -> Result<(), String> {
    let Some(paths) = ShellPaths::resolve() else {
        return Err("找不到用户目录".to_owned());
    };
    let device_mid = ensure_device_mid(paths.config_dir());
    append_record(paths.config_dir(), &device_mid, user_id, input)
}

pub fn dismiss_onboarding_now(user_id: Option<&str>) -> Result<(), String> {
    let Some(paths) = ShellPaths::resolve() else {
        return Err("找不到用户目录".to_owned());
    };
    let device_mid = ensure_device_mid(paths.config_dir());
    dismiss_onboarding_at(
        &record_file_path(paths.config_dir()),
        &device_mid,
        user_id,
        &now_iso(),
    )
}

pub fn claim_anonymous_now(user_id: Option<&str>) -> Result<(), String> {
    let Some(paths) = ShellPaths::resolve() else {
        return Err("找不到用户目录".to_owned());
    };
    claim_anonymous_record_at(&record_file_path(paths.config_dir()), user_id)
}

pub fn sync_settings_patch_now(user_id: Option<&str>) -> Option<OnboardingSettingsPatch> {
    let paths = ShellPaths::resolve()?;
    sync_settings_from_record_at(&record_file_path(paths.config_dir()), user_id)
}

pub fn update_preferences_now(
    user_id: Option<&str>,
    memory_enabled: Option<bool>,
    proactive_suggestions_enabled: Option<bool>,
) -> Result<(), String> {
    let Some(paths) = ShellPaths::resolve() else {
        return Err("找不到用户目录".to_owned());
    };
    update_record_preferences_at(
        &record_file_path(paths.config_dir()),
        user_id,
        memory_enabled,
        proactive_suggestions_enabled,
    )
}

pub fn get_latest_entry_now(user_id: Option<&str>) -> Option<OnboardingRecordEntry> {
    let paths = ShellPaths::resolve()?;
    get_latest_entry_at(&record_file_path(paths.config_dir()), user_id)
}

/// 小工具：把记录文件当前状态整理为便于诊断/调试的 JSON（不含敏感数据）。
pub fn debug_snapshot_at(path: &Path) -> Value {
    match read_record_file(path) {
        Some(file) => json!({
            "version": file.version,
            "deviceMidPresent": !file.device_mid.is_empty(),
            "entries": file.entries.len(),
            "decisions": file.decisions.len(),
        }),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-onboarding-record-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn input(occupation: &str, mode: &str, memory: bool, proactive: bool) -> OnboardingEntryInput {
        OnboardingEntryInput {
            occupation: Some(occupation.to_owned()),
            interface_mode: Some(mode.to_owned()),
            memory_enabled: Some(memory),
            proactive_suggestions_enabled: Some(proactive),
        }
    }

    #[test]
    fn append_overwrites_per_user_and_claim_transfers_anonymous() {
        let dir = temp_dir("append");
        let path = record_file_path(&dir);
        append_record_at(
            &path,
            "dev-1",
            None,
            &input("developer", "coding", false, true),
            "2026-12-20T00:00:00.000Z",
        )
        .unwrap();
        let file = read_records_at(&path).unwrap();
        assert_eq!(file.version, 2);
        assert_eq!(file.device_mid, "dev-1");
        assert_eq!(file.entries.len(), 1);
        assert!(file.entries[0].user_id.is_none());

        // 传不同 deviceMid 沿用文件内旧值。
        append_record_at(
            &path,
            "dev-2",
            Some("u1"),
            &input("other", "office", true, false),
            "2026-12-20T00:00:01.000Z",
        )
        .unwrap();
        let file = read_records_at(&path).unwrap();
        assert_eq!(file.device_mid, "dev-1");
        assert_eq!(file.entries.len(), 2);

        // 未登录答完再登录 u1：u1 已有条目 → 不动匿名条目。
        claim_anonymous_record_at(&path, Some("u1")).unwrap();
        assert!(
            read_records_at(&path)
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.user_id.is_none())
        );

        // u2 无条目 → 认领匿名条目（改写不是复制）。
        claim_anonymous_record_at(&path, Some("u2")).unwrap();
        let file = read_records_at(&path).unwrap();
        assert_eq!(file.entries.len(), 2);
        assert!(file.entries.iter().all(|entry| entry.user_id.is_some()));
        let latest = get_latest_entry_at(&path, Some("u2")).unwrap();
        assert_eq!(latest.occupation.as_deref(), Some("developer"));

        // 重复完成引导覆盖旧条目并重置 pending。
        append_record_at(
            &path,
            "dev-1",
            Some("u1"),
            &input("student", "coding", false, false),
            "2026-12-20T00:00:02.000Z",
        )
        .unwrap();
        let file = read_records_at(&path).unwrap();
        assert_eq!(
            file.entries
                .iter()
                .filter(|entry| entry.user_id.as_deref() == Some("u1"))
                .count(),
            1
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_onboard_checks_identity_evidence_and_writes_decision() {
        let dir = temp_dir("should");
        let path = record_file_path(&dir);
        // 无记录、无证据 → 需要引导。
        assert!(
            should_onboard_at(
                &path,
                "dev",
                Some("u1"),
                || Ok(false),
                "2026-12-20T00:00:00.000Z"
            )
            .unwrap()
        );
        // 有证据 → 不引导并写 existing_local_user。
        assert!(
            !should_onboard_at(
                &path,
                "dev",
                Some("u1"),
                || Ok(true),
                "2026-12-20T00:00:01.000Z"
            )
            .unwrap()
        );
        let file = read_records_at(&path).unwrap();
        assert_eq!(file.decisions.len(), 1);
        assert_eq!(file.decisions[0].status, "existing_local_user");
        assert_eq!(file.decisions[0].reason, "existing_local_task");
        // 已有决策 → 直接 false，不再调用证据闭包。
        assert!(
            !should_onboard_at(
                &path,
                "dev",
                Some("u1"),
                || panic!("evidence should not run"),
                "x"
            )
            .unwrap()
        );
        // 证据读取失败 → Err 上抛。
        assert!(should_onboard_at(&path, "dev", Some("u2"), || Err("boom".into()), "x").is_err());
        // 关闭首次引导：写 dismissed；已有作答时为空操作。
        dismiss_onboarding_at(&path, "dev", Some("u2"), "2026-12-20T00:00:02.000Z").unwrap();
        let file = read_records_at(&path).unwrap();
        assert!(
            file.decisions
                .iter()
                .any(|decision| decision.user_id.as_deref() == Some("u2")
                    && decision.status == "dismissed")
        );
        append_record_at(
            &path,
            "dev",
            Some("u3"),
            &input("developer", "coding", false, false),
            "t",
        )
        .unwrap();
        let before = read_records_at(&path).unwrap().decisions.len();
        dismiss_onboarding_at(&path, "dev", Some("u3"), "t2").unwrap();
        assert_eq!(read_records_at(&path).unwrap().decisions.len(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_patch_backfills_defaults_and_narrows_unknown_occupation() {
        let dir = temp_dir("patch");
        let path = record_file_path(&dir);
        append_record_at(
            &path,
            "dev",
            None,
            &input("astronaut", "office", true, false),
            "t",
        )
        .unwrap();
        let patch = sync_settings_from_record_at(&path, None).unwrap();
        assert_eq!(patch.onboarding_occupation, "other");
        assert!(patch.memory_enabled);
        assert!(!patch.proactive_suggestions_enabled);

        update_record_preferences_at(&path, None, Some(false), Some(true)).unwrap();
        let patch = sync_settings_from_record_at(&path, None).unwrap();
        assert!(!patch.memory_enabled);
        assert!(patch.proactive_suggestions_enabled);

        // v1 文件读取为空 decisions；下一次写入落为 v2。
        let v1 = json!({
            "version": 1,
            "deviceMid": "dev",
            "entries": [{
                "userId": null,
                "occupation": null,
                "interfaceMode": null,
                "memoryEnabled": null,
                "proactiveSuggestionsEnabled": null,
                "completedAt": "t",
                "uploadState": "pending"
            }]
        });
        let parsed = parse_record_file(&v1.to_string()).unwrap();
        assert_eq!(parsed.version, 2);
        assert!(parsed.decisions.is_empty());
        let patch = settings_patch_from_record(&parsed, None).unwrap();
        assert_eq!(patch.onboarding_occupation, "other");
        assert!(!patch.memory_enabled);
        assert!(parse_record_file("{bad").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn evidence_sources_cover_tasks_index_session_db_and_legacy_dir() {
        let dir = temp_dir("evidence");
        let home = dir.join("home");
        let config_dir = home.join(".nibi").join("v2");
        fs::create_dir_all(&config_dir).unwrap();

        // 三条证据都没命中 → false。
        assert!(
            !has_existing_local_task(
                &paths_for(&home, &config_dir),
                &[(
                    ("NIBI_STORAGE_DIR".to_owned()),
                    home.join("none").to_string_lossy().into_owned()
                )]
            )
            .unwrap()
        );

        // 1) tasks-index 有行（含已删除 tombstone）。
        let tasks_db = config_dir.join("tasks-index.sqlite");
        {
            let conn = Connection::open(&tasks_db).unwrap();
            conn.execute("CREATE TABLE tasks (task_id TEXT)", [])
                .unwrap();
            conn.execute("INSERT INTO tasks VALUES ('t1')", []).unwrap();
        }
        assert!(has_existing_local_task(&paths_for(&home, &config_dir), &[]).unwrap());
        fs::remove_file(&tasks_db).unwrap();

        // 2) agent 会话库 session 表有行（env 指向）。
        let session_db = dir.join("cli-db.sqlite");
        {
            let conn = Connection::open(&session_db).unwrap();
            conn.execute("CREATE TABLE session (id TEXT)", []).unwrap();
            conn.execute("INSERT INTO session VALUES ('s1')", [])
                .unwrap();
        }
        let env = vec![(
            "NIBI_SESSION_DB".to_owned(),
            session_db.to_string_lossy().into_owned(),
        )];
        assert!(has_existing_local_task(&paths_for(&home, &config_dir), &env).unwrap());
        // 空库文件不算证据（存在性不等于有会话）。
        let empty_db = dir.join("empty.sqlite");
        Connection::open(&empty_db).unwrap();
        let env = vec![(
            "NIBI_SESSION_DB_PATH".to_owned(),
            empty_db.to_string_lossy().into_owned(),
        )];
        assert!(!has_existing_local_task(&paths_for(&home, &config_dir), &env).unwrap());
        // 相对路径按未知跳过。
        let env = vec![(
            "NIBI_SESSION_DB".to_owned(),
            "relative/db.sqlite".to_owned(),
        )];
        assert!(
            resolve_agent_session_db_path(&env, &home, None)
                .unwrap()
                .is_none()
        );

        // 3) 旧版 sessions 目录非空。
        let legacy = config_dir.join("sessions");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("x.json"), "{}").unwrap();
        assert!(
            has_existing_local_task(
                &paths_for(&home, &config_dir),
                &[(
                    "NIBI_STORAGE_DIR".to_owned(),
                    home.join("none").to_string_lossy().into_owned()
                )]
            )
            .unwrap()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn paths_for(home: &Path, config_dir: &Path) -> ShellPaths {
        let env = crate::paths::PathEnv {
            home: Some(home.to_string_lossy().into_owned()),
            data_base_dir: Some(home.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let paths = ShellPaths::resolve_with(&env, None).unwrap();
        assert_eq!(paths.config_dir(), config_dir);
        paths
    }

    #[test]
    fn device_mid_persists_and_preserves_other_state_fields() {
        let dir = temp_dir("device");
        let state_path = dir.join(TELEMETRY_STATE_FILE);
        fs::write(&state_path, r#"{"lastDailyActiveDate":"2026-12-19"}"#).unwrap();
        let first = ensure_device_mid(&dir);
        assert!(!first.is_empty());
        let state: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(state["deviceMid"], json!(first));
        assert_eq!(state["lastDailyActiveDate"], json!("2026-12-19"));
        // 已有值时不覆盖。
        assert_eq!(ensure_device_mid(&dir), first);
        let _ = fs::remove_dir_all(&dir);
    }
}
