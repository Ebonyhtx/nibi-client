//! 插件安全门禁（W2-04）：内容签名、撤销列表、包内容 hash 与付费插件 License 判定。
//!
//! 判定口径对齐 Node `packages/shared/src/node/nibiContentSignature.ts`、
//! `apps/nibi-cli/packages/adapters/src/plugins/{plugin-revocations,package-hash,paid-plugin-access}.ts`
//! 与 Rust 内核 `nibi_platform::{license,paid_plugin}`：
//! - 内容签名只认内置公钥表（`<kid>:<hex>` 或裸 128 hex），未知 kid / 坏格式 fail-closed；
//! - 撤销列表快照必须与 `.sig` 成对读取并验签，严格解析，任一坏条目整份作废；
//! - 付费插件判定顺序：refusal → 无 token → 验签失败 → 设备不符 → 账号不符 → 过期 → 未覆盖；
//! - 包内容 hash 与 Node `computePluginPackageHash` 同算法，用于把同意绑定到「这段代码」。

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const CONTENT_SIGNING_DEFAULT_KID: &str = "k1";
pub const CONTENT_SIGNING_PUBLIC_KEY_SPKI_BASE64: &str =
    "MCowBQYDK2VwAyEAfjUkJYlbWMyNQOR1E7m+/a0USdAUZYp7GHFoSsQlQ7k=";
pub const CONTENT_SIGNING_PUBLIC_KEYS: &[(&str, &str)] = &[(
    CONTENT_SIGNING_DEFAULT_KID,
    CONTENT_SIGNING_PUBLIC_KEY_SPKI_BASE64,
)];

pub const LICENSE_ISSUER: &str = "nibi-license";
pub const LICENSE_PUBLIC_KEYS: &[(&str, &str)] = &[(
    "z0SZbhR92-WZRiLD",
    "+QYJULcdmorIU9+SB9Fh6KOK2VGvuSo1dnPML0kxsCc=",
)];

pub const REVOCATIONS_FILE: &str = "plugin-revocations.json";
pub const REVOCATIONS_SIGNATURE_FILE: &str = "plugin-revocations.json.sig";
pub const PLUGIN_PACKAGE_HASH_PREFIX: &str = "sha256:";
pub const MAX_PACKAGE_HASH_FILES: usize = 20_000;
pub const MAX_PACKAGE_HASH_BYTES: u64 = 512 * 1024 * 1024;

const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

// ── 内容签名 ──────────────────────────────────────────────────────────────

fn valid_kid(kid: &str) -> bool {
    !kid.is_empty()
        && kid.len() <= 64
        && kid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn parse_hex_signature(hex: &str) -> Option<[u8; 64]> {
    let hex = hex.trim();
    if hex.len() != 128 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 64];
    let bytes = hex.as_bytes();
    for (index, slot) in out.iter_mut().enumerate() {
        let high = (bytes[index * 2] as char).to_digit(16)? as u8;
        let low = (bytes[index * 2 + 1] as char).to_digit(16)? as u8;
        *slot = (high << 4) | low;
    }
    Some(out)
}

fn parse_content_signature(raw: &str, default_kid: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if let Some((kid, hex)) = trimmed.split_once(':') {
        let kid = kid.trim();
        if !valid_kid(kid) {
            return None;
        }
        return Some((kid.to_owned(), hex.trim().to_owned()));
    }
    Some((default_kid.to_owned(), trimmed.to_owned()))
}

fn spki_ed25519_key(spki_base64: &str) -> Option<[u8; 32]> {
    let der = STANDARD.decode(spki_base64.trim()).ok()?;
    if der.len() != ED25519_SPKI_PREFIX.len() + 32 || der[..12] != ED25519_SPKI_PREFIX {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&der[12..]);
    Some(key)
}

fn raw_ed25519_key(base64_key: &str) -> Option<[u8; 32]> {
    let bytes = STANDARD.decode(base64_key.trim()).ok()?;
    bytes.try_into().ok()
}

fn lookup_key<'a>(keys: &'a [(&str, &str)], kid: &str) -> Option<&'a str> {
    keys.iter()
        .find(|(candidate, _)| *candidate == kid)
        .map(|(_, key)| *key)
}

fn verify_ed25519(key: &[u8; 32], payload: &[u8], signature: &[u8; 64]) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_slice())
        .verify(payload, signature.as_slice())
        .is_ok()
}

/// 验证 NIBI 内容签名（生产公钥表；裸 hex 用默认 kid `k1`）。
pub fn verify_content_signature(payload: &[u8], signature: &str) -> bool {
    verify_content_signature_with_keys(
        payload,
        signature,
        CONTENT_SIGNING_PUBLIC_KEYS,
        CONTENT_SIGNING_DEFAULT_KID,
    )
}

/// 可注入公钥表的验签入口（测试与密钥轮换）。
pub fn verify_content_signature_with_keys(
    payload: &[u8],
    signature: &str,
    keys: &[(&str, &str)],
    default_kid: &str,
) -> bool {
    let Some((kid, hex)) = parse_content_signature(signature, default_kid) else {
        return false;
    };
    let Some(spki) = lookup_key(keys, &kid) else {
        return false;
    };
    let Some(key) = spki_ed25519_key(spki) else {
        return false;
    };
    let Some(signature) = parse_hex_signature(&hex) else {
        return false;
    };
    verify_ed25519(&key, payload, &signature)
}

// ── 撤销列表 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationAction {
    Block,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationEntry {
    pub plugin_id: String,
    pub versions: Option<Vec<String>>,
    pub sha256: Option<String>,
    pub reason: Option<String>,
    pub action: RevocationAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationDocument {
    pub revision: u64,
    pub issued_at: String,
    pub entries: Vec<RevocationEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationMatch {
    pub action: RevocationAction,
    pub plugin_id: String,
    pub reason: Option<String>,
}

fn valid_plugin_id(value: &str) -> bool {
    let Some((name, marketplace)) = value.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !marketplace.is_empty()
        && !value.chars().any(char::is_whitespace)
        && !marketplace.contains('@')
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

fn parse_versions(value: Option<&Value>) -> Result<Option<Vec<String>>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let list: Vec<&Value> = match value {
        Value::String(_) => vec![value],
        Value::Array(items) => items.iter().collect(),
        _ => return Err("versions 必须是字符串或字符串数组".to_owned()),
    };
    if list.is_empty() {
        return Err("versions 不能为空数组".to_owned());
    }
    let mut versions = Vec::with_capacity(list.len());
    for item in list {
        let text = item
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "versions 里存在空或非字符串约束".to_owned())?;
        versions.push(text.to_owned());
    }
    Ok(Some(versions))
}

fn parse_revocation_entry(value: &Value) -> Result<RevocationEntry, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "撤销条目必须是对象".to_owned())?;
    let plugin_id = object
        .get("pluginId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| valid_plugin_id(id))
        .ok_or_else(|| "撤销条目 pluginId 不合法".to_owned())?
        .to_owned();
    let versions = parse_versions(object.get("versions"))?;
    let sha256 = match object.get("sha256") {
        None => None,
        Some(Value::String(raw)) => {
            let normalized = raw.trim().to_ascii_lowercase();
            if normalized.len() != 64 || !normalized.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("撤销条目 sha256 不合法".to_owned());
            }
            Some(normalized)
        }
        Some(_) => return Err("撤销条目 sha256 必须是字符串".to_owned()),
    };
    let action = match object.get("action") {
        None => RevocationAction::Block,
        Some(Value::String(action)) if action == "block" => RevocationAction::Block,
        Some(Value::String(action)) if action == "warn" => RevocationAction::Warn,
        Some(_) => return Err("撤销条目 action 只能是 block / warn".to_owned()),
    };
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    Ok(RevocationEntry {
        plugin_id,
        versions,
        sha256,
        reason,
        action,
    })
}

/// 严格解析撤销文档：任一字段/条目非法即整份作废（fail-closed）。
pub fn parse_revocations(value: &Value) -> Result<RevocationDocument, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "撤销文档必须是 JSON 对象".to_owned())?;
    let revision = object
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| "撤销文档 revision 必须是非负整数".to_owned())?;
    let issued_at = object
        .get("issuedAt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| valid_datetime(text))
        .ok_or_else(|| "撤销文档 issuedAt 不是合法时间".to_owned())?
        .to_owned();
    let entries = object
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| "撤销文档 entries 必须是数组".to_owned())?
        .iter()
        .map(parse_revocation_entry)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RevocationDocument {
        revision,
        issued_at,
        entries,
    })
}

/// 读取并验签本地撤销快照；任何缺失/坏格式/验签失败都视为「无撤销」。
pub fn load_signed_revocations(plugin_root: &Path) -> Option<RevocationDocument> {
    load_signed_revocations_with_keys(
        plugin_root,
        CONTENT_SIGNING_PUBLIC_KEYS,
        CONTENT_SIGNING_DEFAULT_KID,
    )
}

pub fn load_signed_revocations_with_keys(
    plugin_root: &Path,
    keys: &[(&str, &str)],
    default_kid: &str,
) -> Option<RevocationDocument> {
    let body = fs::read(plugin_root.join(REVOCATIONS_FILE)).ok()?;
    let signature = fs::read_to_string(plugin_root.join(REVOCATIONS_SIGNATURE_FILE)).ok()?;
    if !verify_content_signature_with_keys(&body, &signature, keys, default_kid) {
        return None;
    }
    let parsed: Value = serde_json::from_slice(&body).ok()?;
    parse_revocations(&parsed).ok()
}

fn parse_semver(value: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('=').unwrap_or(trimmed);
    let split = trimmed
        .find(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
        .unwrap_or(trimmed.len());
    let core = &trimmed[..split];
    if core.is_empty() {
        return None;
    }
    let mut numbers = core.split('.');
    let major = numbers.next()?.parse().ok()?;
    let minor = numbers.next().map_or(Some(0), |part| part.parse().ok())?;
    let patch = numbers.next().map_or(Some(0), |part| part.parse().ok())?;
    if numbers.next().is_some() {
        return None;
    }
    let rest = &trimmed[split..];
    let prerelease = rest.strip_prefix('-').map(|rest| {
        let end = rest.find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '-'));
        rest[..end.unwrap_or(rest.len())].to_owned()
    });
    Some((major, minor, patch, prerelease))
}

fn compare_semver(
    left: &(u64, u64, u64, Option<String>),
    right: &(u64, u64, u64, Option<String>),
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let core = (left.0, left.1, left.2).cmp(&(right.0, right.1, right.2));
    if core != Ordering::Equal {
        return core;
    }
    match (&left.3, &right.3) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.cmp(b),
    }
}

fn matches_version_range(version: Option<&str>, range: &str) -> bool {
    let Some(version) = version.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    let range = range.trim();
    if range.is_empty() {
        return false;
    }
    let (operator, target) = if let Some(rest) = range.strip_prefix("<=") {
        ("<=", rest.trim())
    } else if let Some(rest) = range.strip_prefix(">=") {
        (">=", rest.trim())
    } else if let Some(rest) = range.strip_prefix('<') {
        ("<", rest.trim())
    } else if let Some(rest) = range.strip_prefix('>') {
        (">", rest.trim())
    } else if let Some(rest) = range.strip_prefix('=') {
        ("=", rest.trim())
    } else {
        ("", range)
    };
    if target.is_empty() {
        return false;
    }
    if operator.is_empty() || operator == "=" {
        return match (parse_semver(version), parse_semver(target)) {
            (Some(left), Some(right)) => compare_semver(&left, &right) == std::cmp::Ordering::Equal,
            _ => version == target,
        };
    }
    let (Some(left), Some(right)) = (parse_semver(version), parse_semver(target)) else {
        return false;
    };
    let ordering = compare_semver(&left, &right);
    match operator {
        "<" => ordering == std::cmp::Ordering::Less,
        "<=" => ordering != std::cmp::Ordering::Greater,
        ">" => ordering == std::cmp::Ordering::Greater,
        ">=" => ordering != std::cmp::Ordering::Less,
        _ => false,
    }
}

fn matches_version_ranges(version: Option<&str>, ranges: &[String]) -> bool {
    ranges
        .iter()
        .any(|range| matches_version_range(version, range))
}

/// 按插件 id / 版本 / 包 sha256 判定命中的撤销条目；`block` 优先于 `warn`。
pub fn evaluate_revocation(
    document: Option<&RevocationDocument>,
    plugin_id: &str,
    version: Option<&str>,
    sha256: Option<&str>,
) -> Option<RevocationMatch> {
    let document = document?;
    let plugin_id = plugin_id.trim();
    if plugin_id.is_empty() {
        return None;
    }
    let normalized_sha = sha256.map(|value| {
        let value = value.trim().to_ascii_lowercase();
        value
            .strip_prefix(PLUGIN_PACKAGE_HASH_PREFIX)
            .unwrap_or(&value)
            .to_owned()
    });
    let mut warning = None;
    for entry in &document.entries {
        if entry.plugin_id != plugin_id {
            continue;
        }
        if let Some(versions) = &entry.versions
            && !matches_version_ranges(version, versions)
        {
            continue;
        }
        if let Some(expected) = &entry.sha256
            && normalized_sha.as_deref() != Some(expected.as_str())
        {
            continue;
        }
        let found = RevocationMatch {
            action: entry.action,
            plugin_id: plugin_id.to_owned(),
            reason: entry.reason.clone(),
        };
        if entry.action == RevocationAction::Block {
            return Some(found);
        }
        warning.get_or_insert(found);
    }
    warning
}

// ── 包内容 hash ───────────────────────────────────────────────────────────

fn relative_path_compare(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn skipped_directory(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    if segments.contains(&".git") {
        return true;
    }
    segments
        .windows(2)
        .any(|pair| pair[0] == "node_modules" && pair[1] == ".cache")
}

fn skipped_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), ".ds_store" | "thumbs.db") || lower.ends_with(".tmp")
}

struct PackageEntry {
    _absolute: std::path::PathBuf,
    relative: String,
    kind: PackageEntryKind,
    size: u64,
}

enum PackageEntryKind {
    File,
    Symlink(String),
}

fn collect_package_entries(
    directory: &Path,
    relative: &str,
    max_files: usize,
    max_bytes: u64,
    total_bytes: &mut u64,
    entries: &mut Vec<PackageEntry>,
) -> Result<(), String> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .map_err(|error| format!("读取插件目录失败：{error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    names.sort_by(|left, right| {
        relative_path_compare(&left.to_string_lossy(), &right.to_string_lossy())
    });
    for name in names {
        let absolute = directory.join(&name);
        let name_text = name.to_string_lossy().into_owned();
        let next_relative = if relative.is_empty() {
            name_text.clone()
        } else {
            format!("{relative}/{name_text}")
        };
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|error| format!("读取插件条目失败：{error}"))?;
        let file_type = metadata.file_type();
        if file_type.is_dir() {
            if skipped_directory(&next_relative) {
                continue;
            }
            collect_package_entries(
                &absolute,
                &next_relative,
                max_files,
                max_bytes,
                total_bytes,
                entries,
            )?;
            continue;
        }
        if file_type.is_symlink() {
            let target = fs::read_link(&absolute)
                .map_err(|error| format!("读取符号链接失败：{error}"))?
                .to_string_lossy()
                .into_owned();
            let size = target.len() as u64;
            *total_bytes = total_bytes.saturating_add(size);
            entries.push(PackageEntry {
                _absolute: absolute,
                relative: next_relative,
                kind: PackageEntryKind::Symlink(target),
                size,
            });
        } else if file_type.is_file() {
            if skipped_file(&name_text) {
                continue;
            }
            let size = metadata.len();
            *total_bytes = total_bytes.saturating_add(size);
            entries.push(PackageEntry {
                _absolute: absolute,
                relative: next_relative,
                kind: PackageEntryKind::File,
                size,
            });
        } else {
            continue;
        }
        if entries.len() > max_files {
            return Err(format!(
                "插件包文件数超过上限（{max_files}），拒绝计算包 hash"
            ));
        }
        if *total_bytes > max_bytes {
            return Err(format!(
                "插件包体积超过上限（{max_bytes} 字节），拒绝计算包 hash"
            ));
        }
    }
    Ok(())
}

/// 计算插件目录的确定性内容 hash（`sha256:<64hex>`），与 Node `computePluginPackageHash` 同口径。
pub fn compute_plugin_package_hash(root: &Path) -> Result<String, String> {
    compute_plugin_package_hash_with_limits(root, MAX_PACKAGE_HASH_FILES, MAX_PACKAGE_HASH_BYTES)
}

pub fn compute_plugin_package_hash_with_limits(
    root: &Path,
    max_files: usize,
    max_bytes: u64,
) -> Result<String, String> {
    let mut entries = Vec::new();
    let mut total_bytes = 0u64;
    collect_package_entries(
        root,
        "",
        max_files,
        max_bytes,
        &mut total_bytes,
        &mut entries,
    )?;
    entries.sort_by(|left, right| relative_path_compare(&left.relative, &right.relative));
    let mut outer = Sha256::new();
    for entry in &entries {
        match &entry.kind {
            PackageEntryKind::Symlink(target) => {
                outer.update(entry.relative.as_bytes());
                outer.update(b"\0symlink\0");
                outer.update(target.as_bytes());
            }
            PackageEntryKind::File => {
                let bytes = fs::read(&entry._absolute)
                    .map_err(|error| format!("读取插件文件失败：{error}"))?;
                let content_hash = Sha256::digest(&bytes);
                let content_hex = content_hash
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                outer.update(entry.relative.as_bytes());
                outer.update(b"\0");
                outer.update(entry.size.to_string().as_bytes());
                outer.update(b"\0");
                outer.update(content_hex.as_bytes());
            }
        }
    }
    let digest = outer.finalize();
    let hex = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!("{PLUGIN_PACKAGE_HASH_PREFIX}{hex}"))
}

// ── 付费插件 License 门禁 ─────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaidPluginFacts {
    pub token: String,
    pub device_id: Option<String>,
    pub refusal: Option<String>,
    pub account_identity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LicenseClaims {
    pub iss: String,
    pub sub: String,
    pub uid: Option<String>,
    pub plan: Option<String>,
    pub plugins: Vec<String>,
    pub dev: Option<String>,
    pub exp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidPluginDecision {
    pub allowed: bool,
    pub reason: Option<&'static str>,
    pub message: String,
}

fn deny(reason: &'static str, message: &str) -> PaidPluginDecision {
    PaidPluginDecision {
        allowed: false,
        reason: Some(reason),
        message: message.to_owned(),
    }
}

fn allow() -> PaidPluginDecision {
    PaidPluginDecision {
        allowed: true,
        reason: None,
        message: String::new(),
    }
}

fn refusal_message(refusal: &str) -> &'static str {
    match refusal {
        "no_membership" => "该插件是会员专享插件：当前账号还没有开通 NIBI 会员，请先开通会员",
        "membership_expired" => "该插件需要有效的 NIBI 会员：当前会员已到期，续费后重试",
        "device_mismatch" => "会员凭证与这台设备不匹配，请在客户端账户菜单刷新会员状态后重试",
        "not_entitled" => "当前 NIBI 会员不包含该插件，请查看会员方案或联系支持",
        _ => "会员状态已被服务端暂停或撤销，请重新登录 NIBI 账号或联系支持",
    }
}

/// 验签并解析 license JWT；支持 `<kid>` 查表与 `alg` 缺省/Ed25519/EdDSA。
pub fn verify_license_token_with_keys(
    token: &str,
    keys: &[(&str, &str)],
) -> Result<LicenseClaims, String> {
    let parts: Vec<&str> = token.trim().split('.').collect();
    if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
        return Err("license token malformed".to_owned());
    }
    let header_bytes = URL_SAFE_NO_PAD
        .decode(parts[0])
        .map_err(|_| "license header base64 不合法".to_owned())?;
    let header: Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| "license header 不是合法 JSON".to_owned())?;
    if let Some(alg) = header.get("alg").and_then(Value::as_str)
        && alg != "Ed25519"
        && alg != "EdDSA"
    {
        return Err("license 算法不受支持".to_owned());
    }
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|kid| !kid.is_empty())
        .ok_or_else(|| "license 缺少 kid".to_owned())?;
    let encoded_key = lookup_key(keys, kid).ok_or_else(|| "license 公钥未知".to_owned())?;
    let key = raw_ed25519_key(encoded_key).ok_or_else(|| "license 公钥非法".to_owned())?;
    let signature = URL_SAFE_NO_PAD
        .decode(parts[2])
        .map_err(|_| "license 签名 base64 不合法".to_owned())?;
    let signature: [u8; 64] = signature
        .try_into()
        .map_err(|_| "license 签名长度不合法".to_owned())?;
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    if !verify_ed25519(&key, signing_input.as_bytes(), &signature) {
        return Err("license 验签失败".to_owned());
    }
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(parts[1])
        .map_err(|_| "license payload base64 不合法".to_owned())?;
    let payload: Value = serde_json::from_slice(&payload_bytes)
        .map_err(|_| "license payload 不是合法 JSON".to_owned())?;
    let object = payload
        .as_object()
        .ok_or_else(|| "license payload 不是对象".to_owned())?;
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let iss = text("iss").ok_or_else(|| "license 缺少 iss".to_owned())?;
    if iss != LICENSE_ISSUER {
        return Err("license issuer 不符".to_owned());
    }
    let sub = text("sub").ok_or_else(|| "license 缺少 sub".to_owned())?;
    let plugins = match object.get("plugins") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "license plugins 元素必须是字符串".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("license plugins 必须是数组".to_owned()),
    };
    let exp = object
        .get("exp")
        .and_then(Value::as_u64)
        .ok_or_else(|| "license 缺少 exp".to_owned())?;
    Ok(LicenseClaims {
        iss,
        sub,
        uid: text("uid"),
        plan: text("plan"),
        plugins,
        dev: text("dev"),
        exp,
    })
}

pub fn license_covers_plugin(claims: &LicenseClaims, plugin_name: &str) -> bool {
    claims
        .plugins
        .iter()
        .any(|item| item == "*" || item == plugin_name)
}

/// 纯判定：给定授权事实与时间，返回是否允许该付费插件。
pub fn evaluate_paid_plugin(
    facts: &PaidPluginFacts,
    plugin_name: &str,
    now_ms: u64,
    keys: &[(&str, &str)],
) -> PaidPluginDecision {
    if let Some(refusal) = facts
        .refusal
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return deny("denied", refusal_message(refusal.trim()));
    }
    let token = facts.token.trim();
    if token.is_empty() {
        return deny(
            "no_license",
            "该插件是会员专享插件：这台设备还没有 NIBI 会员凭证，请登录后开通会员",
        );
    }
    let claims = match verify_license_token_with_keys(token, keys) {
        Ok(claims) => claims,
        Err(_) => {
            return deny(
                "bad_license",
                "会员凭证无法验证，请重新登录 NIBI 账号后重试",
            );
        }
    };
    let device_matches = claims
        .dev
        .as_deref()
        .filter(|value| !value.is_empty())
        .zip(facts.device_id.as_deref().filter(|value| !value.is_empty()))
        .is_some_and(|(claim, local)| claim == local);
    if !device_matches {
        return deny(
            "device_mismatch",
            "会员凭证与这台设备不匹配，请在客户端账户菜单刷新会员状态后重试",
        );
    }
    if let Some(account) = facts
        .account_identity
        .as_deref()
        .filter(|value| !value.is_empty())
        && claims.uid.as_deref() != Some(account)
        && claims.sub != account
    {
        return deny(
            "denied",
            "会员凭证与当前登录账号不一致，请重新登录 NIBI 账号后重试",
        );
    }
    if claims.exp.saturating_mul(1000) <= now_ms {
        return deny(
            "expired",
            "该插件需要有效的 NIBI 会员：当前会员已到期，续费后重试",
        );
    }
    if !license_covers_plugin(&claims, plugin_name) {
        return deny(
            "not_covered",
            "当前 NIBI 会员不包含该插件，请查看会员方案或联系支持",
        );
    }
    allow()
}

/// 生产公钥表下的付费插件判定。
pub fn evaluate_paid_plugin_production(
    facts: &PaidPluginFacts,
    plugin_name: &str,
    now_ms: u64,
) -> PaidPluginDecision {
    evaluate_paid_plugin(facts, plugin_name, now_ms, LICENSE_PUBLIC_KEYS)
}

/// 从 v2 `credentials.json` 读付费门禁四项事实；任何读取/解密失败都按空事实（fail-closed）。
pub fn load_paid_plugin_facts(credentials_path: &Path, home: &Path) -> PaidPluginFacts {
    let load = |key: &str| {
        crate::credentials::load_credential_at(credentials_path, key, home)
            .ok()
            .flatten()
    };
    let refusal = load("nibi:license:state")
        .and_then(|state| serde_json::from_str::<Value>(&state).ok())
        .and_then(|state| {
            state
                .get("lastRefusal")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        });
    let account_identity = load("oauth:nibi:user_info")
        .and_then(|profile| serde_json::from_str::<Value>(&profile).ok())
        .and_then(|profile| {
            profile
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        });
    PaidPluginFacts {
        token: load("nibi:license:token").unwrap_or_default(),
        device_id: load("nibi:device:id"),
        refusal,
        account_identity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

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

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-plugin-security-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn sign_token(keypair: &Ed25519KeyPair, kid: &str, payload: Value) -> String {
        let header = URL_SAFE_NO_PAD
            .encode(serde_json::to_string(&json!({"alg": "Ed25519", "kid": kid})).expect("header"));
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_string(&payload).expect("payload"));
        let signing_input = format!("{header}.{payload}");
        let signature = keypair.sign(signing_input.as_bytes());
        format!(
            "{header}.{payload}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        )
    }

    #[test]
    fn content_signature_verifies_hex_and_kid_prefix_and_rejects_tamper() {
        let keypair = test_keypair();
        let public_key =
            base64::engine::general_purpose::STANDARD.encode(keypair.public_key().as_ref());
        let spki = spki_base64(keypair.public_key().as_ref());
        let keys = [("test-k1", spki.as_str())];
        let payload = b"{\"name\":\"market\"}";
        let signature = keypair.sign(payload);
        let bare = hex(signature.as_ref());

        assert!(verify_content_signature_with_keys(
            payload, &bare, &keys, "test-k1"
        ));
        assert!(verify_content_signature_with_keys(
            payload,
            &format!("test-k1:{bare}"),
            &keys,
            "test-k1"
        ));
        assert!(!verify_content_signature_with_keys(
            b"tampered",
            &bare,
            &keys,
            "test-k1"
        ));
        assert!(!verify_content_signature_with_keys(
            payload,
            &format!("unknown:{bare}"),
            &keys,
            "test-k1"
        ));
        assert!(!verify_content_signature_with_keys(
            payload, "not-hex", &keys, "test-k1"
        ));
        // 生产公钥解析必须可用（格式未漂移）。
        assert!(spki_ed25519_key(CONTENT_SIGNING_PUBLIC_KEY_SPKI_BASE64).is_some());
        assert!(!public_key.is_empty());
    }

    #[test]
    fn revocation_parser_and_evaluator_match_contract() {
        let upper_sha = "A".repeat(64);
        let document = parse_revocations(&json!({
            "revision": 3,
            "issuedAt": "2026-12-20T00:00:00.000Z",
            "entries": [
                {"pluginId": "bad@nibi-official", "versions": ["<1.2.0"], "action": "block", "reason": "security"},
                {"pluginId": "bad@nibi-official", "action": "warn"},
                {"pluginId": "hashy@market", "sha256": upper_sha, "action": "block"}
            ]
        }))
        .expect("document");
        assert_eq!(document.revision, 3);
        let matched =
            evaluate_revocation(Some(&document), "bad@nibi-official", Some("1.1.9"), None)
                .expect("blocked");
        assert_eq!(matched.action, RevocationAction::Block);
        assert_eq!(matched.reason.as_deref(), Some("security"));
        let warning =
            evaluate_revocation(Some(&document), "bad@nibi-official", Some("2.0.0"), None)
                .expect("warn");
        assert_eq!(warning.action, RevocationAction::Warn);
        let hashy = evaluate_revocation(
            Some(&document),
            "hashy@market",
            Some("1.0.0"),
            Some(&format!("sha256:{}", "a".repeat(64))),
        )
        .expect("hash match");
        assert_eq!(hashy.action, RevocationAction::Block);
        assert!(
            evaluate_revocation(
                Some(&document),
                "hashy@market",
                Some("1.0.0"),
                Some(&format!("sha256:{}", "b".repeat(64)))
            )
            .is_none()
        );

        // 任一坏条目整份作废。
        assert!(
            parse_revocations(&json!({
                "revision": 1,
                "issuedAt": "2026-12-20T00:00:00Z",
                "entries": [{"pluginId": "no-at-sign", "action": "block"}]
            }))
            .is_err()
        );
        assert!(
            parse_revocations(&json!({
                "revision": 1,
                "issuedAt": "not-a-date",
                "entries": []
            }))
            .is_err()
        );
        assert!(
            parse_revocations(&json!({
                "revision": 1,
                "issuedAt": "2026-12-20T00:00:00Z",
                "entries": [{"pluginId": "a@b", "action": "nuke"}]
            }))
            .is_err()
        );

        assert!(matches_version_range(Some("1.2.0"), "=1.2"));
        assert!(matches_version_range(Some("1.2.0"), ">=1.2.0"));
        assert!(!matches_version_range(Some("not-semver"), "<2.0.0"));
        assert!(matches_version_range(Some("1.2.3-beta"), "<1.2.3"));
    }

    #[test]
    fn signed_revocation_snapshot_requires_valid_signature() {
        let dir = temp_dir("revocations");
        let keypair = test_keypair();
        let spki = spki_base64(keypair.public_key().as_ref());
        let keys = [("t1", spki.as_str())];
        let body = serde_json::to_vec(&json!({
            "revision": 1,
            "issuedAt": "2026-12-20T00:00:00Z",
            "entries": [{"pluginId": "bad@market", "action": "block"}]
        }))
        .expect("body");
        fs::write(dir.join(REVOCATIONS_FILE), &body).expect("write body");
        fs::write(
            dir.join(REVOCATIONS_SIGNATURE_FILE),
            format!("t1:{}", hex(keypair.sign(&body).as_ref())),
        )
        .expect("write sig");
        let loaded = load_signed_revocations_with_keys(&dir, &keys, "k1").expect("snapshot");
        assert_eq!(loaded.entries.len(), 1);

        // 篡改正文后验签失败 → 视为无撤销。
        fs::write(dir.join(REVOCATIONS_FILE), b"{\"revision\":1}").expect("tamper");
        assert!(load_signed_revocations_with_keys(&dir, &keys, "k1").is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn package_hash_is_deterministic_and_skips_noise() {
        let dir = temp_dir("package-hash");
        let plugin = dir.join("plugin");
        fs::create_dir_all(plugin.join("skills/a")).expect("mkdir");
        fs::write(plugin.join("plugin.json"), b"{\"name\":\"demo\"}").expect("write");
        fs::write(plugin.join("skills/a/SKILL.md"), b"# demo\n").expect("write");
        fs::write(plugin.join(".DS_Store"), b"noise").expect("write");
        fs::write(plugin.join("scratch.tmp"), b"noise").expect("write");
        let first = compute_plugin_package_hash(&plugin).expect("hash");
        let second = compute_plugin_package_hash(&plugin).expect("hash again");
        assert_eq!(first, second);
        assert!(first.starts_with(PLUGIN_PACKAGE_HASH_PREFIX));
        assert_eq!(first.len(), PLUGIN_PACKAGE_HASH_PREFIX.len() + 64);

        fs::write(plugin.join(".DS_Store"), b"changed noise").expect("write");
        assert_eq!(compute_plugin_package_hash(&plugin).expect("hash"), first);
        fs::write(plugin.join("skills/a/SKILL.md"), b"# changed\n").expect("write");
        assert_ne!(compute_plugin_package_hash(&plugin).expect("hash"), first);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn paid_plugin_license_gate_matches_node_order_and_messages() {
        let keypair = test_keypair();
        let public_b64 =
            base64::engine::general_purpose::STANDARD.encode(keypair.public_key().as_ref());
        let keys = [("test-kid", public_b64.as_str())];
        let now = 1_800_000_000_000u64;
        let exp = now / 1000 + 3600;
        let token = sign_token(
            &keypair,
            "test-kid",
            json!({
                "iss": "nibi-license",
                "sub": "user-1",
                "uid": "user-1",
                "dev": "device-1",
                "plugins": ["math-modeling"],
                "exp": exp
            }),
        );
        let facts = PaidPluginFacts {
            token: token.clone(),
            device_id: Some("device-1".to_owned()),
            refusal: None,
            account_identity: Some("user-1".to_owned()),
        };
        let allowed = evaluate_paid_plugin(&facts, "math-modeling", now, &keys);
        assert!(allowed.allowed, "{allowed:?}");
        let not_covered = evaluate_paid_plugin(&facts, "other", now, &keys);
        assert_eq!(not_covered.reason, Some("not_covered"));

        let expired = evaluate_paid_plugin(
            &PaidPluginFacts {
                token: sign_token(
                    &keypair,
                    "test-kid",
                    json!({
                        "iss": "nibi-license", "sub": "user-1", "uid": "user-1",
                        "dev": "device-1", "plugins": ["math-modeling"], "exp": exp - 7200
                    }),
                ),
                ..facts.clone()
            },
            "math-modeling",
            now,
            &keys,
        );
        assert_eq!(expired.reason, Some("expired"));

        let mismatch_device = evaluate_paid_plugin(
            &PaidPluginFacts {
                device_id: Some("other-device".to_owned()),
                ..facts.clone()
            },
            "math-modeling",
            now,
            &keys,
        );
        assert_eq!(mismatch_device.reason, Some("device_mismatch"));

        let mismatch_account = evaluate_paid_plugin(
            &PaidPluginFacts {
                account_identity: Some("user-2".to_owned()),
                ..facts.clone()
            },
            "math-modeling",
            now,
            &keys,
        );
        assert_eq!(mismatch_account.reason, Some("denied"));

        let refused = evaluate_paid_plugin(
            &PaidPluginFacts {
                refusal: Some("membership_expired".to_owned()),
                ..facts.clone()
            },
            "math-modeling",
            now,
            &keys,
        );
        assert_eq!(refused.reason, Some("denied"));
        assert!(refused.message.contains("会员已到期"));

        let no_license =
            evaluate_paid_plugin(&PaidPluginFacts::default(), "math-modeling", now, &keys);
        assert_eq!(no_license.reason, Some("no_license"));

        let bad = evaluate_paid_plugin(
            &PaidPluginFacts {
                token: "a.b.c".to_owned(),
                device_id: Some("device-1".to_owned()),
                ..facts.clone()
            },
            "math-modeling",
            now,
            &keys,
        );
        assert_eq!(bad.reason, Some("bad_license"));

        let wildcard = sign_token(
            &keypair,
            "test-kid",
            json!({
                "iss": "nibi-license", "sub": "user-1", "uid": "user-1",
                "dev": "device-1", "plugins": ["*"], "exp": exp
            }),
        );
        let wildcard_decision = evaluate_paid_plugin(
            &PaidPluginFacts {
                token: wildcard,
                device_id: Some("device-1".to_owned()),
                refusal: None,
                account_identity: None,
            },
            "anything",
            now,
            &keys,
        );
        assert!(wildcard_decision.allowed);
        // 生产公钥表可解析。
        assert!(raw_ed25519_key(LICENSE_PUBLIC_KEYS[0].1).is_some());
    }

    #[test]
    fn paid_facts_loader_fails_closed_without_credentials() {
        let dir = temp_dir("facts");
        let missing = load_paid_plugin_facts(&dir.join("missing.json"), &dir);
        assert_eq!(missing, PaidPluginFacts::default());
        let path = dir.join("credentials.json");
        fs::write(
            &path,
            serde_json::to_string(&json!({
                "nibi:license:token": "token-1",
                "nibi:device:id": "device-1",
                "nibi:license:state": "{\"lastRefusal\":\"no_membership\"}",
                "oauth:nibi:user_info": "{\"id\":\"user-1\"}"
            }))
            .expect("json"),
        )
        .expect("write");
        let facts = load_paid_plugin_facts(&path, &dir);
        assert_eq!(facts.token, "token-1");
        assert_eq!(facts.device_id.as_deref(), Some("device-1"));
        assert_eq!(facts.refusal.as_deref(), Some("no_membership"));
        assert_eq!(facts.account_identity.as_deref(), Some("user-1"));
        let _ = fs::remove_dir_all(dir);
    }
}
