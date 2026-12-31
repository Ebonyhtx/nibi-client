//! 工作区 MCP 手动信任（W2-04）：声明摘要 v1、严格信任库与审核决策。
//!
//! 与 Node `packages/services/src/mcp-trust` 及 Rust 内核 `crates/ext/src/mcp/trust.rs`
//! 共用同一算法与同一份用户域文件 `<storage_root>/security/workspace-mcp-trust-v1.json`：
//! - Host 是唯一写入者；损坏存储拒绝改写（fail-closed）；
//! - 摘要覆盖工作区身份 + server 名 + 归一化执行配置；任一执行字段变化旧授权立即失效；
//! - 存储缺失 = 未授权；未知版本/多余键/重复记录 = 整份作废。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const WORKSPACE_MCP_TRUST_STORE_FILE: &str = "workspace-mcp-trust-v1.json";
pub const WORKSPACE_MCP_TRUST_STORE_SCHEMA_VERSION: u64 = 1;
const DIGEST_VERSION: u64 = 1;
const MAX_TRUST_STORE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMcpTrustRecord {
    pub workspace_identity: String,
    pub server_name: String,
    pub declaration_digest: String,
    pub granted_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceMcpTrustLoad {
    Missing,
    Records(Vec<WorkspaceMcpTrustRecord>),
    Corrupt,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CanonicalMcpConfig {
    pub transport: String,
    pub config: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMcpTrustReview {
    pub server_name: String,
    pub declaration_digest: String,
    pub configured_enabled: bool,
    pub transport: String,
    pub display: String,
    pub trusted: bool,
    pub declaration_changed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceMcpTrustInspection {
    pub reviews: BTreeMap<String, WorkspaceMcpTrustReview>,
    pub unreviewable: Vec<String>,
    pub store_corrupt: bool,
}

/// 用户域信任库路径：`<storage_root>/security/workspace-mcp-trust-v1.json`。
pub fn trust_store_path(storage_root: &Path) -> PathBuf {
    storage_root
        .join("security")
        .join(WORKSPACE_MCP_TRUST_STORE_FILE)
}

fn is_record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn string_map(value: Option<&Value>) -> Option<BTreeMap<String, String>> {
    let Some(value) = value else {
        return Some(BTreeMap::new());
    };
    if value.is_null() {
        return Some(BTreeMap::new());
    }
    let object = value.as_object()?;
    let mut result = BTreeMap::new();
    for (key, item) in object {
        result.insert(key.clone(), item.as_str()?.to_owned());
    }
    Some(result)
}

fn canonical_protocol(value: Option<&Value>) -> Option<&'static str> {
    match value {
        None => Some("auto"),
        Some(Value::Null) => Some("auto"),
        Some(Value::String(text)) if text == "auto" => Some("auto"),
        Some(Value::String(text)) if text == "legacy" => Some("legacy"),
        Some(Value::String(text)) if text == "2026-07-28" => Some("2026-07-28"),
        _ => None,
    }
}

fn text_field(object: &Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn canonical_oauth(value: Option<&Value>, transport: &str) -> Option<Option<Value>> {
    let Some(value) = value else {
        return Some(None);
    };
    if value.is_null() {
        return Some(None);
    }
    if transport == "stdio" {
        return None;
    }
    let object = value.as_object()?;
    let kind = object.get("type").and_then(Value::as_str);
    let mut result = BTreeMap::<String, Value>::new();
    match kind {
        Some("client_credentials") => {
            let client_id = text_field(object, "clientId")?;
            let client_secret = text_field(object, "clientSecret")?;
            result.insert("clientId".to_owned(), json!(client_id));
            if let Some(name) = text_field(object, "clientName") {
                result.insert("clientName".to_owned(), json!(name));
            }
            result.insert("clientSecret".to_owned(), json!(client_secret));
            if let Some(scope) = text_field(object, "scope") {
                result.insert("scope".to_owned(), json!(scope));
            }
            result.insert("type".to_owned(), json!("client_credentials"));
        }
        Some("authorization_code") => {
            for key in [
                "clientId",
                "clientName",
                "clientSecret",
                "redirectPath",
                "scope",
            ] {
                if let Some(item) = text_field(object, key) {
                    result.insert(key.to_owned(), json!(item));
                }
            }
            result.insert("type".to_owned(), json!("authorization_code"));
        }
        _ => return None,
    }
    Some(Some(serde_json::to_value(result).ok()?))
}

fn timeout_ms(value: Option<&Value>) -> Option<Option<u64>> {
    let Some(value) = value else {
        return Some(None);
    };
    if value.is_null() {
        return Some(None);
    }
    let number = value.as_f64()?;
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    Some(Some(number.ceil() as u64))
}

fn stable_map(entries: BTreeMap<String, Value>) -> Value {
    // BTreeMap 序列化时按键排序，嵌套对象也由构造时的有序 Map 产出。
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key, value);
    }
    Value::Object(map)
}

fn sorted_string_map(map: &BTreeMap<String, String>) -> Value {
    stable_map(
        map.iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect(),
    )
}

/// 归一化执行配置；无法归一化返回 None（该声明不可审核，按未信任处理）。
pub fn canonicalize_mcp_declaration(config: &Value) -> Option<CanonicalMcpConfig> {
    let mut raw = config.as_object()?.clone();
    if !raw.contains_key("env")
        && let Some(environment) = raw.remove("environment")
    {
        raw.insert("env".to_owned(), environment);
    }
    for key in [
        "environment",
        "enable",
        "enabled",
        "timeout",
        "startup_timeout_sec",
    ] {
        raw.remove(key);
    }
    let mut transport = raw.get("type").and_then(Value::as_str).map(str::to_owned);
    if transport.as_deref() == Some("remote") {
        transport = Some("http".to_owned());
    }
    if transport.is_none() {
        let has_command = raw
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty());
        let has_url = raw
            .get("url")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty());
        transport = Some(if has_command {
            "stdio".to_owned()
        } else if has_url {
            "http".to_owned()
        } else {
            return None;
        });
    }
    let kind = transport?;
    if !matches!(kind.as_str(), "stdio" | "http" | "sse") {
        return None;
    }
    if kind != "stdio" && !raw.contains_key("headers") && raw.contains_key("http_headers") {
        let headers = raw.remove("http_headers")?;
        raw.insert("headers".to_owned(), headers);
    }
    raw.remove("http_headers");
    let protocol = canonical_protocol(raw.get("protocolVersion"))?;
    let oauth = canonical_oauth(raw.get("oauth"), &kind)?;
    let always_load = match raw.get("alwaysLoad") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return None,
    };
    let timeout = timeout_ms(raw.get("timeoutMs"))?;
    let mut canonical = BTreeMap::<String, Value>::new();
    canonical.insert("alwaysLoad".to_owned(), json!(always_load));
    canonical.insert("oauth".to_owned(), oauth.unwrap_or(Value::Null));
    canonical.insert("protocolVersion".to_owned(), json!(protocol));
    canonical.insert(
        "timeoutMs".to_owned(),
        timeout.map_or(Value::Null, |value| json!(value)),
    );
    if kind == "stdio" {
        let command = raw.get("command").and_then(Value::as_str)?;
        if command.is_empty() {
            return None;
        }
        if raw.get("oauth").is_some_and(|value| !value.is_null()) {
            return None;
        }
        let args = match raw.get("args") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?,
            Some(_) => return None,
        };
        let env = string_map(raw.get("env"))?;
        let cwd = match raw.get("cwd") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(_) => return None,
        };
        canonical.insert("args".to_owned(), json!(args));
        canonical.insert("command".to_owned(), json!(command));
        canonical.insert(
            "cwd".to_owned(),
            cwd.map_or(Value::Null, |value| json!(value)),
        );
        canonical.insert("env".to_owned(), sorted_string_map(&env));
        canonical.insert("type".to_owned(), json!("stdio"));
    } else {
        let url = raw.get("url").and_then(Value::as_str)?;
        if url.is_empty() {
            return None;
        }
        let headers = string_map(raw.get("headers"))?;
        canonical.insert("headers".to_owned(), sorted_string_map(&headers));
        canonical.insert("type".to_owned(), json!(kind));
        canonical.insert("url".to_owned(), json!(url));
    }
    Some(CanonicalMcpConfig {
        transport: kind,
        config: stable_map(canonical),
    })
}

/// 工作区身份：`workspaceIdentity?.trim() || workspacePath`（本地桌面即工作区路径）。
pub fn workspace_identity(workspace_path: &Path) -> String {
    let text = workspace_path.to_string_lossy().trim().to_owned();
    if text.is_empty() {
        workspace_path.to_string_lossy().into_owned()
    } else {
        text
    }
}

pub fn compute_workspace_mcp_declaration_digest(
    workspace_identity: &str,
    server_name: &str,
    config: &Value,
) -> Option<String> {
    let canonical = canonicalize_mcp_declaration(config)?;
    let mut top = BTreeMap::<String, Value>::new();
    top.insert("config".to_owned(), canonical.config);
    top.insert("serverName".to_owned(), json!(server_name));
    top.insert("version".to_owned(), json!(DIGEST_VERSION));
    top.insert("workspaceIdentity".to_owned(), json!(workspace_identity));
    let text = serde_json::to_string(&top).ok()?;
    let digest = Sha256::digest(text.as_bytes());
    Some(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

// ── 严格信任库解析 / 读写 ─────────────────────────────────────────────────

fn valid_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_datetime(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    let fixed = bytes.len() >= 20
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19);
    let rest = &text.get(19..).unwrap_or("");
    fixed
        && match rest.strip_suffix('Z') {
            Some("") => true,
            Some(fraction) => fraction
                .strip_prefix('.')
                .is_some_and(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())),
            None => false,
        }
}

const RECORD_KEYS: [&str; 4] = [
    "workspaceIdentity",
    "serverName",
    "declarationDigest",
    "grantedAt",
];

fn parse_record(value: &Value) -> Option<WorkspaceMcpTrustRecord> {
    let object = is_record(value)?;
    if object.len() != RECORD_KEYS.len()
        || object
            .keys()
            .any(|key| !RECORD_KEYS.contains(&key.as_str()))
    {
        return None;
    }
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let workspace_identity = text("workspaceIdentity")?;
    let server_name = text("serverName")?;
    let declaration_digest = text("declarationDigest").filter(|text| valid_sha256(text))?;
    let granted_at = text("grantedAt").filter(|text| valid_datetime(text))?;
    Some(WorkspaceMcpTrustRecord {
        workspace_identity,
        server_name,
        declaration_digest,
        granted_at,
    })
}

/// 解析已 `JSON.parse` 的信任库对象；任何结构不符返回 None（整份作废）。
pub fn parse_workspace_mcp_trust_store_object(
    value: &Value,
) -> Option<Vec<WorkspaceMcpTrustRecord>> {
    let object = value.as_object()?;
    if object.len() != 2
        || object.get("schemaVersion").and_then(Value::as_u64)
            != Some(WORKSPACE_MCP_TRUST_STORE_SCHEMA_VERSION)
    {
        return None;
    }
    let records = object
        .get("records")?
        .as_array()?
        .iter()
        .map(parse_record)
        .collect::<Option<Vec<_>>>()?;
    let mut keys = BTreeSet::new();
    for record in &records {
        let key = (
            record.workspace_identity.clone(),
            record.server_name.clone(),
            record.declaration_digest.clone(),
        );
        if !keys.insert(key) {
            return None;
        }
    }
    Some(records)
}

pub fn parse_workspace_mcp_trust_store_content(
    content: &str,
) -> Option<Vec<WorkspaceMcpTrustRecord>> {
    let value: Value = serde_json::from_str(content).ok()?;
    parse_workspace_mcp_trust_store_object(&value)
}

pub fn read_workspace_mcp_trust_store(path: &Path) -> WorkspaceMcpTrustLoad {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return WorkspaceMcpTrustLoad::Missing;
        }
        Err(_) => return WorkspaceMcpTrustLoad::Corrupt,
    };
    if metadata.len() > MAX_TRUST_STORE_BYTES {
        return WorkspaceMcpTrustLoad::Corrupt;
    }
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(_) => return WorkspaceMcpTrustLoad::Corrupt,
    };
    match parse_workspace_mcp_trust_store_content(&content) {
        Some(records) => WorkspaceMcpTrustLoad::Records(records),
        None => WorkspaceMcpTrustLoad::Corrupt,
    }
}

fn unique_stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("信任库路径缺少父目录".to_owned());
    };
    fs::create_dir_all(parent).map_err(|error| format!("创建信任库目录失败：{error}"))?;
    let temp = parent.join(format!(".trust-{}.tmp", unique_stamp()));
    fs::write(&temp, content).map_err(|error| format!("写入信任库失败：{error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&temp, fs::Permissions::from_mode(0o600));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(format!("替换信任库失败：{error}"));
    }
    Ok(())
}

/// 写入一条信任/撤销决定：严格读取（损坏拒绝并保留原文件）→ 只改自己的记录 → 原子替换。
pub fn write_workspace_mcp_trust_decision(
    path: &Path,
    workspace_identity: &str,
    server_name: &str,
    declaration_digest: &str,
    trusted: bool,
    granted_at: Option<&str>,
) -> Result<(), String> {
    let existing = match read_workspace_mcp_trust_store(path) {
        WorkspaceMcpTrustLoad::Missing => Vec::new(),
        WorkspaceMcpTrustLoad::Records(records) => records,
        WorkspaceMcpTrustLoad::Corrupt => {
            return Err("workspace_mcp_trust_store_corrupt".to_owned());
        }
    };
    let mut records: Vec<WorkspaceMcpTrustRecord> = existing
        .into_iter()
        .filter(|record| {
            !(record.workspace_identity == workspace_identity
                && record.server_name == server_name
                && record.declaration_digest == declaration_digest)
        })
        .collect();
    if trusted {
        records.push(WorkspaceMcpTrustRecord {
            workspace_identity: workspace_identity.to_owned(),
            server_name: server_name.to_owned(),
            declaration_digest: declaration_digest.to_owned(),
            granted_at: granted_at
                .map(str::to_owned)
                .unwrap_or_else(crate::extensions::now_iso),
        });
    }
    let payload = json!({
        "schemaVersion": WORKSPACE_MCP_TRUST_STORE_SCHEMA_VERSION,
        "records": records.iter().map(|record| json!({
            "workspaceIdentity": record.workspace_identity,
            "serverName": record.server_name,
            "declarationDigest": record.declaration_digest,
            "grantedAt": record.granted_at,
        })).collect::<Vec<_>>(),
    });
    let content = serde_json::to_string_pretty(&payload)
        .map_err(|error| format!("序列化信任库失败：{error}"))?;
    write_atomic(path, &format!("{content}\n"))
}

// ── 审核投影与脱敏展示 ────────────────────────────────────────────────────

fn is_secret_flag(flag: &str) -> bool {
    let normalized = flag
        .trim_start_matches('-')
        .to_ascii_lowercase()
        .replace('_', "-");
    matches!(
        normalized.as_str(),
        "token"
            | "api-key"
            | "secret"
            | "password"
            | "passwd"
            | "auth"
            | "bearer"
            | "access-token"
            | "client-secret"
    )
}

fn sanitize_command_line(parts: &[String]) -> String {
    let mut output = Vec::with_capacity(parts.len());
    let mut redact_next = false;
    for part in parts {
        if redact_next {
            output.push("***".to_owned());
            redact_next = false;
            continue;
        }
        if let Some((flag, _)) = part.split_once('=')
            && is_secret_flag(flag)
        {
            output.push(format!("{flag}=***"));
            continue;
        }
        if is_secret_flag(part) {
            output.push(part.clone());
            redact_next = true;
            continue;
        }
        output.push(part.clone());
        if part.eq_ignore_ascii_case("bearer") && output.len() == 1 {
            redact_next = true;
        }
    }
    output.join(" ")
}

fn display_http_config(
    transport: &str,
    url: &str,
    headers: &BTreeMap<String, String>,
    oauth: &Value,
) -> String {
    let sanitized_url = if let Some((scheme, rest)) = url.split_once("://") {
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let tail = &rest[authority_end..];
        let tail = tail.split(['?', '#']).next().unwrap_or("");
        format!("{scheme}://{host}{tail}")
    } else {
        url.split(['?', '#']).next().unwrap_or(url).to_owned()
    };
    let header_names: Vec<&String> = headers.keys().collect();
    let oauth_type = oauth.get("type").and_then(Value::as_str);
    let display = json!({
        "type": transport,
        "url": sanitized_url,
        "headers": header_names,
        "oauth": oauth_type,
    });
    serde_json::to_string_pretty(&display).unwrap_or_else(|_| "{}".to_owned())
}

fn display_mcp_config(canonical: &CanonicalMcpConfig, workspace_path: &Path) -> String {
    let config = &canonical.config;
    if canonical.transport == "stdio" {
        let command = config
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = config
            .get("args")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut parts = Vec::with_capacity(args.len() + 1);
        parts.push(command.to_owned());
        parts.extend(args);
        let env_names: Vec<String> = config
            .get("env")
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        let cwd = config
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| workspace_path.to_string_lossy().into_owned());
        let display = json!({
            "command": sanitize_command_line(&parts),
            "cwd": cwd,
            "env": env_names,
        });
        return serde_json::to_string_pretty(&display).unwrap_or_else(|_| "{}".to_owned());
    }
    let url = config
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let headers = config
        .get("headers")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let oauth = config.get("oauth").unwrap_or(&Value::Null);
    display_http_config(&canonical.transport, url, &headers, oauth)
}

/// 审核工作区 MCP：只对传入的 workspace 声明逐条给出 review；不可归一化的进 `unreviewable`。
pub fn inspect_workspace_mcp_trust(
    store_path: &Path,
    workspace_identity: &str,
    workspace_path: &Path,
    servers: &[(String, Value, bool)],
) -> WorkspaceMcpTrustInspection {
    let load = read_workspace_mcp_trust_store(store_path);
    let store_corrupt = matches!(load, WorkspaceMcpTrustLoad::Corrupt);
    let trusted_records = match &load {
        WorkspaceMcpTrustLoad::Records(records) => records.as_slice(),
        _ => &[],
    };
    let mut reviews = BTreeMap::new();
    let mut unreviewable = Vec::new();
    for (name, config, enabled) in servers {
        let Some(canonical) = canonicalize_mcp_declaration(config) else {
            unreviewable.push(name.clone());
            continue;
        };
        let Some(digest) =
            compute_workspace_mcp_declaration_digest(workspace_identity, name, config)
        else {
            unreviewable.push(name.clone());
            continue;
        };
        let trusted = trusted_records.iter().any(|record| {
            record.workspace_identity == workspace_identity
                && record.server_name == *name
                && record.declaration_digest == digest
        });
        let declaration_changed = !trusted
            && trusted_records.iter().any(|record| {
                record.workspace_identity == workspace_identity
                    && record.server_name == *name
                    && record.declaration_digest != digest
            });
        reviews.insert(
            name.clone(),
            WorkspaceMcpTrustReview {
                server_name: name.clone(),
                declaration_digest: digest,
                configured_enabled: *enabled,
                transport: canonical.transport.clone(),
                display: display_mcp_config(&canonical, workspace_path),
                trusted,
                declaration_changed,
            },
        );
    }
    WorkspaceMcpTrustInspection {
        reviews,
        unreviewable,
        store_corrupt,
    }
}

/// 决策入口：重读当前声明核对精确 digest 后写入；声明变化/存储损坏/不可审核一律拒绝。
#[allow(clippy::too_many_arguments)]
pub fn decide_workspace_mcp_trust(
    store_path: &Path,
    workspace_identity: &str,
    workspace_path: &Path,
    servers: &[(String, Value, bool)],
    server_name: &str,
    declaration_digest: &str,
    trusted: bool,
    granted_at: Option<&str>,
) -> Result<(), String> {
    let inspection =
        inspect_workspace_mcp_trust(store_path, workspace_identity, workspace_path, servers);
    if inspection.store_corrupt {
        return Err("workspace_mcp_trust_store_corrupt".to_owned());
    }
    let Some(review) = inspection.reviews.get(server_name) else {
        return Err("workspace_mcp_declaration_changed".to_owned());
    };
    if review.declaration_digest != declaration_digest {
        return Err("workspace_mcp_declaration_changed".to_owned());
    }
    write_workspace_mcp_trust_decision(
        store_path,
        workspace_identity,
        server_name,
        declaration_digest,
        trusted,
        granted_at,
    )
    .map_err(|_| "workspace_mcp_trust_unavailable".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-mcp-trust-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn declaration_digest_matches_golden_and_normalizes_aliases() {
        let config = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "alpha"],
            "environment": {"B": "2", "A": "1"},
            "enabled": false,
            "timeout": 30
        });
        let digest =
            compute_workspace_mcp_declaration_digest("/ws/demo", "alpha", &config).expect("digest");
        assert_eq!(
            digest,
            "d56db6ce02151b5ccb80f9aec798f79a928d8edfd26f5905a49a846b50effd65"
        );
        // enabled/timeout 不进摘要；cwd/url 等执行字段会改变摘要。
        let enabled_changed = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "alpha"],
            "env": {"A": "1", "B": "2"},
            "enabled": true
        });
        assert_eq!(
            compute_workspace_mcp_declaration_digest("/ws/demo", "alpha", &enabled_changed),
            Some(digest.clone())
        );
        let changed_cwd = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "alpha"],
            "env": {"A": "1", "B": "2"},
            "cwd": "/other"
        });
        assert_ne!(
            compute_workspace_mcp_declaration_digest("/ws/demo", "alpha", &changed_cwd),
            Some(digest)
        );
        // 不可归一化配置。
        assert!(canonicalize_mcp_declaration(&json!({"type": "stdio"})).is_none());
        assert!(canonicalize_mcp_declaration(&json!({"type": "ftp", "url": "ftp://x"})).is_none());
        assert!(canonicalize_mcp_declaration(&json!({
            "type": "http", "url": "https://example.com", "oauth": {"type": "client_credentials"}
        }))
        .is_none());
    }

    #[test]
    fn canonical_http_and_oauth_match_node_fields() {
        let config = json!({
            "type": "remote",
            "url": "https://user:pass@example.com/mcp?key=1#frag",
            "http_headers": {"X-B": "2", "X-A": "1"},
            "oauth": {
                "type": "client_credentials",
                "clientId": " id ",
                "clientSecret": " secret ",
                "clientName": "NIBI",
                "scope": "read"
            },
            "protocolVersion": "2026-07-28",
            "timeoutMs": 12.1,
            "alwaysLoad": true
        });
        let canonical = canonicalize_mcp_declaration(&config).expect("canonical");
        assert_eq!(canonical.transport, "http");
        assert_eq!(canonical.config["headers"], json!({"X-A": "1", "X-B": "2"}));
        assert_eq!(canonical.config["timeoutMs"], json!(13));
        assert_eq!(canonical.config["oauth"]["clientId"], json!("id"));
        assert_eq!(
            canonical.config["oauth"]["type"],
            json!("client_credentials")
        );
        let display = display_mcp_config(&canonical, Path::new("/ws"));
        assert!(!display.contains("user:pass"));
        assert!(!display.contains("key=1"));
        assert!(!display.contains("frag"));
        assert!(display.contains("X-A"));
        assert!(!display.contains("secret"));

        let stdio = canonicalize_mcp_declaration(&json!({
            "command": "npx",
            "args": ["--api-key", "sk-secret", "--token=abc", "serve"]
        }))
        .expect("stdio");
        let display = display_mcp_config(&stdio, Path::new("/ws"));
        assert!(!display.contains("sk-secret"));
        assert!(!display.contains("abc"));
        assert!(display.contains("***"));
    }

    #[test]
    fn strict_store_parse_rejects_corrupt_and_unknown_keys() {
        let valid = json!({
            "schemaVersion": 1,
            "records": [{
                "workspaceIdentity": "/ws/demo",
                "serverName": "alpha",
                "declarationDigest": "a".repeat(64),
                "grantedAt": "2026-12-20T00:00:00.000Z"
            }]
        });
        assert_eq!(
            parse_workspace_mcp_trust_store_object(&valid)
                .expect("valid")
                .len(),
            1
        );
        let mut extra = valid.clone();
        extra["unexpected"] = json!(true);
        assert!(parse_workspace_mcp_trust_store_object(&extra).is_none());
        let duplicate = json!({
            "schemaVersion": 1,
            "records": [
                valid["records"][0].clone(),
                valid["records"][0].clone()
            ]
        });
        assert!(parse_workspace_mcp_trust_store_object(&duplicate).is_none());
        let mut bad_digest = valid.clone();
        bad_digest["records"][0]["declarationDigest"] = json!("abc");
        assert!(parse_workspace_mcp_trust_store_object(&bad_digest).is_none());
        assert!(parse_workspace_mcp_trust_store_content("{not json").is_none());
    }

    #[test]
    fn trust_write_inspect_revoke_and_corrupt_fail_closed() {
        let dir = temp_dir("flow");
        let store = trust_store_path(&dir);
        let workspace = dir.join("ws");
        let workspace_id = workspace_identity(&workspace);
        let config = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "probe"]
        });
        let servers = vec![("probe".to_owned(), config.clone(), true)];
        let initial = inspect_workspace_mcp_trust(&store, &workspace_id, &workspace, &servers);
        let review = initial.reviews.get("probe").expect("review");
        assert!(!review.trusted);
        assert!(!review.declaration_changed);
        assert!(review.display.contains("npx -y probe"));

        decide_workspace_mcp_trust(
            &store,
            &workspace_id,
            &workspace,
            &servers,
            "probe",
            &review.declaration_digest,
            true,
            Some("2026-12-20T00:00:00.000Z"),
        )
        .expect("trusted");
        let trusted = inspect_workspace_mcp_trust(&store, &workspace_id, &workspace, &servers);
        assert!(trusted.reviews["probe"].trusted);

        // 声明变化 → 旧记录留下但 trusted=false、declaration_changed=true；旧 digest 被拒。
        let changed = json!({
            "type": "stdio",
            "command": "npx",
            "args": ["-y", "probe", "--extra"]
        });
        let changed_servers = vec![("probe".to_owned(), changed, true)];
        let stale =
            inspect_workspace_mcp_trust(&store, &workspace_id, &workspace, &changed_servers);
        assert!(!stale.reviews["probe"].trusted);
        assert!(stale.reviews["probe"].declaration_changed);
        assert!(
            decide_workspace_mcp_trust(
                &store,
                &workspace_id,
                &workspace,
                &changed_servers,
                "probe",
                &review.declaration_digest,
                true,
                None,
            )
            .is_err()
        );

        // 写入新摘要会替换旧摘要，其他工作区记录保留。
        let new_digest = stale.reviews["probe"].declaration_digest.clone();
        decide_workspace_mcp_trust(
            &store,
            &workspace_id,
            &workspace,
            &changed_servers,
            "probe",
            &new_digest,
            true,
            None,
        )
        .expect("retrusted");
        write_workspace_mcp_trust_decision(
            &store,
            "/other/ws",
            "other",
            &"b".repeat(64),
            true,
            Some("2026-12-20T00:00:00Z"),
        )
        .expect("other workspace");
        let WorkspaceMcpTrustLoad::Records(records) = read_workspace_mcp_trust_store(&store) else {
            panic!("records");
        };
        assert_eq!(records.len(), 3);

        // 撤销只移除精确三元组（旧的过期摘要记录仍保留）。
        decide_workspace_mcp_trust(
            &store,
            &workspace_id,
            &workspace,
            &changed_servers,
            "probe",
            &new_digest,
            false,
            None,
        )
        .expect("revoked");
        let WorkspaceMcpTrustLoad::Records(records) = read_workspace_mcp_trust_store(&store) else {
            panic!("records");
        };
        assert_eq!(records.len(), 2);
        assert!(
            records
                .iter()
                .any(|record| record.workspace_identity == "/other/ws")
        );
        assert!(
            !records
                .iter()
                .any(|record| record.declaration_digest == new_digest)
        );

        // 损坏文件：读取判 corrupt，写入拒绝且保留原字节。
        fs::write(&store, b"{broken").expect("corrupt");
        assert_eq!(
            read_workspace_mcp_trust_store(&store),
            WorkspaceMcpTrustLoad::Corrupt
        );
        assert!(
            write_workspace_mcp_trust_decision(
                &store,
                &workspace_id,
                "probe",
                &new_digest,
                true,
                None,
            )
            .is_err()
        );
        assert_eq!(fs::read(&store).expect("bytes"), b"{broken");
        let _ = fs::remove_dir_all(dir);
    }
}
