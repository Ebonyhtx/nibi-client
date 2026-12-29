//! 纯 Rust 远程工作区管理（W3-01）：SSH / WSL / Docker / Source Server。
//!
//! 核心不变式（见 `AGENTS.md` 与 `docs/desktop/gpui-phase3-zero-node-rustification.md` §4）：
//! - 唯一身份 key 为 `workspaceIdentity?.trim() || workspacePath`；`workspaceIdentity` 用于
//!   隔离、去重、绑定、缓存、持久化与请求关联，`workspacePath` 仅用于远端文件操作、cwd、Git 与展示；
//! - 远程链路贯穿透传 `workspaceIdentity` 与 `remoteSessionId`，严禁仅按路径匹配或合并本地与远端会话；
//! - 桌面端远程工作区固定保持 `desktop-continuous` 语义（与 Source Server `/api/v1/remote/ws2`
//!   的 `web-remote-replayable` 语义明确区分）；
//! - 零 Node 运行时依赖：引导/探测/生命周期命令全部面向 Rust `nibi-rs`；
//! - 绝不把密码、token 或私钥写入 `remote-workspaces.json` 或日志，凭据仅保存引用键并经 `credentials.rs` 只读加载；
//! - 所有外部命令均以严格参数数组构造（防 shell 与选项注入），严禁拼接未转义字符串进 `sh -c`。

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::credentials;
use crate::http::{HttpRequest, HttpTransport};
use crate::logging;
use crate::paths::ShellPaths;
use crate::platform;

pub const REMOTE_PROFILES_FILE: &str = "remote-workspaces.json";
pub const REMOTE_PROFILES_SCHEMA_VERSION: u32 = 1;
pub const REMOTE_MIGRATION_SCHEMA_VERSION: u32 = 1;
pub const MAX_REMOTE_PROFILES_BYTES: u64 = 4 * 1024 * 1024;
pub const DEFAULT_SSH_PORT: u16 = 22;
pub const DEFAULT_SOURCE_SERVER_PORT: u16 = 3030;
pub const SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION: &str = "4.0.0";
pub const EXPECTED_REMOTE_ENGINE: &str = "nibi-rs";
pub const DESKTOP_LINK_PROFILE: &str = "desktop-continuous";
pub const RECONNECT_BASE_DELAY_MS: u64 = 1_000;
pub const RECONNECT_MAX_DELAY_MS: u64 = 30_000;
pub const DEFAULT_MAX_RECONNECT_FAILURES: u32 = 8;

const REMOTE_IDENTITY_PREFIX: &str = "remote:";
const PROBE_TIMEOUT_SECS: u64 = 10;
const MAX_PROFILE_ID_LEN: usize = 64;
const MAX_USER_LEN: usize = 64;
const MAX_HOST_LEN: usize = 253;
const MAX_DISTRO_LEN: usize = 128;
const MAX_CONTAINER_LEN: usize = 128;
const MAX_AUTH_REF_KEY_LEN: usize = 128;
const MAX_LABEL_LEN: usize = 120;
const MAX_FINGERPRINT_LEN: usize = 256;
const MAX_PROBE_OUTPUT_CHARS: usize = 400;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 远程工作区传输类型（四类统一抽象）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteTransportKind {
    #[default]
    Ssh,
    Wsl,
    Docker,
    SourceServer,
}

impl RemoteTransportKind {
    pub const ALL: [Self; 4] = [Self::Ssh, Self::Wsl, Self::Docker, Self::SourceServer];

    /// 与 `packages/shared/src/remote-workspace-identity.ts` 对齐的身份类型前缀。
    pub const fn identity_tag(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Wsl => "wsl",
            Self::Docker => "docker",
            Self::SourceServer => "server",
        }
    }

    pub fn from_identity_tag(tag: &str) -> Option<Self> {
        match tag {
            "ssh" => Some(Self::Ssh),
            "wsl" => Some(Self::Wsl),
            "docker" => Some(Self::Docker),
            "server" => Some(Self::SourceServer),
            _ => None,
        }
    }

    pub const fn display_label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Ssh, _) => "SSH",
            (Self::Wsl, _) => "WSL",
            (Self::Docker, _) => "Docker",
            (Self::SourceServer, _) => "Source Server",
        }
    }
}

/// 远程连接状态（UI 始终配合文字与符号徽标展示，不只靠颜色区分）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteConnectionStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Degraded,
    Error,
    CircuitOpen,
}

impl RemoteConnectionStatus {
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Disconnected => "○",
            Self::Connecting => "◌",
            Self::Connected => "●",
            Self::Reconnecting => "↻",
            Self::Degraded => "▲",
            Self::Error => "✕",
            Self::CircuitOpen => "⊘",
        }
    }

    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Disconnected, true) => "未连接",
            (Self::Disconnected, false) => "Disconnected",
            (Self::Connecting, true) => "连接中",
            (Self::Connecting, false) => "Connecting",
            (Self::Connected, true) => "已连接",
            (Self::Connected, false) => "Connected",
            (Self::Reconnecting, true) => "重连中",
            (Self::Reconnecting, false) => "Reconnecting",
            (Self::Degraded, true) => "降级",
            (Self::Degraded, false) => "Degraded",
            (Self::Error, true) => "异常",
            (Self::Error, false) => "Error",
            (Self::CircuitOpen, true) => "已熔断",
            (Self::CircuitOpen, false) => "Circuit open",
        }
    }
}

/// 解析后的远程工作区身份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRemoteWorkspaceIdentity {
    pub kind: RemoteTransportKind,
    /// `build_remote_workspace_identity` 构造的 profile ID（或兼容旧格式中的 authority 标识）。
    pub profile_id: String,
    /// 远端真实 POSIX 路径（已归一且保证以 `/` 开头、无 `..` 穿越）。
    pub workspace_path: String,
}

/// 统一身份 key：`workspaceIdentity?.trim() || workspacePath`（遵守 `AGENTS.md`）。
pub fn workspace_identity_key(workspace_identity: Option<&str>, workspace_path: &str) -> String {
    match workspace_identity
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(identity) => identity.to_owned(),
        None => workspace_path.to_owned(),
    }
}

/// 校验 profile ID：非空、禁控制字符/空白/路径分隔符/`..`/前导 `-` 或 `.`。
pub fn validate_profile_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("档案 ID 不能为空".to_owned());
    }
    if trimmed.len() > MAX_PROFILE_ID_LEN {
        return Err(format!("档案 ID 长度不能超过 {MAX_PROFILE_ID_LEN} 个字符"));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') {
        return Err("档案 ID 不能以 '-' 或 '.' 开头".to_owned());
    }
    if trimmed.contains("..") {
        return Err("档案 ID 不能包含 '..'".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("档案 ID 仅允许 ASCII 字母、数字、'.'、'_' 和 '-'".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// 校验并归一远端 POSIX 路径：拒绝空串、控制字符、相对路径与 `..` 目录穿越。
pub fn validate_remote_posix_path(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("远端工作区路径不能为空".to_owned());
    }
    if raw.chars().any(char::is_control) {
        return Err("远端工作区路径包含非法控制字符".to_owned());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("远端工作区路径不能为空".to_owned());
    }
    let slashed = trimmed.replace('\\', "/");
    if !slashed.starts_with('/') {
        return Err("远端工作区路径必须为绝对路径（以 '/' 开头）".to_owned());
    }
    let mut segments = Vec::new();
    for segment in slashed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err("远端工作区路径禁止包含 '..' 穿越段".to_owned());
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        Ok("/".to_owned())
    } else {
        Ok(format!("/{}", segments.join("/")))
    }
}

/// 构造远程工作区身份：`remote:<kind>:<profile_id>:<posixPath>`。
///
/// 业务代码禁止自行拼接 `remote:` 前缀；所有隔离、去重与持久化统一调用此函数。
pub fn build_remote_workspace_identity(
    kind: RemoteTransportKind,
    profile_id: &str,
    remote_path: &str,
) -> Result<String, String> {
    let safe_id = validate_profile_id(profile_id)?;
    let identity_id = if kind == RemoteTransportKind::SourceServer {
        safe_id.to_ascii_lowercase()
    } else {
        safe_id
    };
    let normalized_path = validate_remote_posix_path(remote_path)?;
    Ok(format!(
        "{REMOTE_IDENTITY_PREFIX}{}:{identity_id}:{normalized_path}",
        kind.identity_tag()
    ))
}

/// 解析远程工作区身份；严格拒绝空串、首尾空白、控制字符、未知类型、非法 authority 与 `..` 穿越。
///
/// 同时兼容 `packages/shared/src/remote-workspace-identity.ts` 定义的传统多段 SSH/WSL 身份格式
/// （`remote:ssh:<host>:<port>:<user>:/path`、`remote:wsl:<distro>:<user>:/path`）。
pub fn parse_remote_workspace_identity(identity: &str) -> Option<ParsedRemoteWorkspaceIdentity> {
    if identity.is_empty() || identity.trim() != identity || identity.chars().any(char::is_control)
    {
        return None;
    }
    let rest = identity.strip_prefix(REMOTE_IDENTITY_PREFIX)?;
    let (kind_tag, after_kind) = rest.split_once(':')?;
    let kind = RemoteTransportKind::from_identity_tag(kind_tag)?;
    let (profile_id, raw_path) = match kind {
        RemoteTransportKind::Ssh => parse_ssh_authority_and_path(after_kind)?,
        RemoteTransportKind::Wsl => parse_wsl_authority_and_path(after_kind)?,
        RemoteTransportKind::Docker | RemoteTransportKind::SourceServer => {
            let (id, path) = after_kind.split_once(':')?;
            let safe_id = validate_profile_id(id).ok()?;
            (safe_id, path)
        }
    };
    if !raw_path.starts_with('/') {
        return None;
    }
    let workspace_path = validate_remote_posix_path(raw_path).ok()?;
    Some(ParsedRemoteWorkspaceIdentity {
        kind,
        profile_id,
        workspace_path,
    })
}

fn parse_ssh_authority_and_path(input: &str) -> Option<(String, &str)> {
    let (first, rest1) = input.split_once(':')?;
    if rest1.starts_with('/') {
        let safe_id = validate_profile_id(first).ok()?;
        return Some((safe_id, rest1));
    }
    // 兼容传统格式：<host>:<port>:<user>:/path
    let (port_str, rest2) = rest1.split_once(':')?;
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    let (user, path) = rest2.split_once(':')?;
    if !path.starts_with('/') {
        return None;
    }
    let safe_host = validate_ssh_host(first).ok()?;
    let safe_user = validate_remote_user(user).ok()?;
    Some((format!("{safe_host}:{port}:{safe_user}"), path))
}

fn parse_wsl_authority_and_path(input: &str) -> Option<(String, &str)> {
    let (first, rest1) = input.split_once(':')?;
    let safe_distro = validate_wsl_distro(first).ok()?;
    if rest1.starts_with('/') {
        return Some((safe_distro, rest1));
    }
    // 兼容传统格式：<distro>:<user>:/path
    let (user, path) = rest1.split_once(':')?;
    if !path.starts_with('/') {
        return None;
    }
    let safe_user = validate_remote_user(user).ok()?;
    Some((format!("{safe_distro}:{safe_user}"), path))
}

/// 校验 SSH 主机名或 IP（拦截前导 `-` 选项注入、空白、路径字符与 shell 元字符）。
pub fn validate_ssh_host(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("主机地址不能为空".to_owned());
    }
    if trimmed.len() > MAX_HOST_LEN {
        return Err(format!("主机地址长度不能超过 {MAX_HOST_LEN} 个字符"));
    }
    if trimmed.starts_with('-') {
        return Err("主机地址不能以 '-' 开头（防止 SSH 选项注入）".to_owned());
    }
    if trimmed.chars().any(char::is_control) || trimmed.chars().any(char::is_whitespace) {
        return Err("主机地址不能包含空白或控制字符".to_owned());
    }
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    if bare.is_empty() {
        return Err("主机地址不能为空".to_owned());
    }
    if bare.parse::<std::net::IpAddr>().is_ok() {
        return Ok(bare.to_ascii_lowercase());
    }
    if bare.contains("..") || bare.starts_with('.') || bare.ends_with('.') {
        return Err("主机域名格式非法".to_owned());
    }
    if !bare
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
    {
        return Err("主机地址包含非法字符".to_owned());
    }
    if bare
        .split('.')
        .any(|label| label.is_empty() || label.starts_with('-') || label.ends_with('-'))
    {
        return Err("主机域名标签格式非法".to_owned());
    }
    Ok(bare.to_ascii_lowercase())
}

/// 校验远端用户名（拦截前导 `-` 与 shell 元字符）。
pub fn validate_remote_user(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("用户名不能为空".to_owned());
    }
    if trimmed.len() > MAX_USER_LEN {
        return Err(format!("用户名长度不能超过 {MAX_USER_LEN} 个字符"));
    }
    if trimmed.starts_with('-') {
        return Err("用户名不能以 '-' 开头".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("用户名仅允许 ASCII 字母、数字、'.'、'_' 和 '-'".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// 校验 WSL 发行版名称（拦截前导 `-`、`..`、空白与 shell 元字符）。
pub fn validate_wsl_distro(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("WSL 发行版名称不能为空".to_owned());
    }
    if trimmed.len() > MAX_DISTRO_LEN {
        return Err(format!(
            "WSL 发行版名称长度不能超过 {MAX_DISTRO_LEN} 个字符"
        ));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('.') || trimmed.contains("..") {
        return Err("WSL 发行版名称非法".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("WSL 发行版名称仅允许 ASCII 字母、数字、'.'、'_' 和 '-'".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// 校验 Docker 容器名或 ID（必须以 ASCII 字母或数字开头，严格阻止 `-...` 选项注入）。
pub fn validate_docker_container(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Docker 容器名不能为空".to_owned());
    }
    if trimmed.len() > MAX_CONTAINER_LEN {
        return Err(format!(
            "Docker 容器名长度不能超过 {MAX_CONTAINER_LEN} 个字符"
        ));
    }
    let Some(first) = trimmed.as_bytes().first() else {
        return Err("Docker 容器名不能为空".to_owned());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("Docker 容器名必须以字母或数字开头（防止选项注入）".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err("Docker 容器名仅允许 ASCII 字母、数字、'_'、'.' 和 '-'".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// 校验凭据引用键：只接受 `credentials.json` 键名，严格拒绝疑似明文密码、token、私钥或密文载荷。
pub fn validate_auth_ref_key(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_AUTH_REF_KEY_LEN {
        return Err(format!(
            "凭据引用键长度不能超过 {MAX_AUTH_REF_KEY_LEN} 个字符"
        ));
    }
    if trimmed.chars().any(char::is_control) || trimmed.chars().any(char::is_whitespace) {
        return Err("凭据引用键不能包含空白或控制字符（请勿直接粘贴私钥或令牌）".to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    let looks_like_secret = trimmed.contains("-----")
        || lower.starts_with("bearer")
        || lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("xox")
        || lower.starts_with("enc:v1:")
        || lower.starts_with("enc:v2:")
        || lower.starts_with("ssh-rsa")
        || lower.starts_with("ssh-ed25519")
        || lower.contains("password=")
        || lower.contains("token=")
        || lower.contains("private_key")
        || (trimmed.starts_with("eyJ") && trimmed.matches('.').count() >= 2);
    if looks_like_secret {
        return Err("检测到疑似明文凭据或私钥，远程档案仅允许保存凭据引用键".to_owned());
    }
    if !trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
    {
        return Err("凭据引用键仅允许 ASCII 字母、数字、'.'、'_'、'-' 和 ':'".to_owned());
    }
    Ok(Some(trimmed.to_owned()))
}

/// 归一化并校验 Source Server 基础 URL（仅允许 `http://` 或 `https://`，禁止 userinfo/query/fragment）。
pub fn normalize_source_server_url(raw: &str, require_tls: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Source Server 地址不能为空".to_owned());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Source Server 地址包含非法控制字符".to_owned());
    }
    let parsed = Url::parse(trimmed).map_err(|error| format!("Source Server URL 非法：{error}"))?;
    match parsed.scheme() {
        "https" => {}
        "http" if !require_tls => {}
        "http" => return Err("已启用 TLS，Source Server 地址必须使用 https://".to_owned()),
        other => {
            return Err(format!(
                "Source Server 仅允许 http:// 或 https:// 协议，拒绝：{other}://"
            ));
        }
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err("Source Server URL 缺少主机名".to_owned());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Source Server URL 禁止包含明文用户名或密码，请改用凭据引用键".to_owned());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Source Server URL 禁止携带查询参数或片段（防止 token 泄漏）".to_owned());
    }
    let normalized = parsed.as_str().trim_end_matches('/').to_owned();
    Ok(normalized)
}

fn find_ascii_case_insensitive(haystack: &str, start: usize, needle_lower: &str) -> Option<usize> {
    let hay = haystack.as_bytes().get(start..)?;
    let needle = needle_lower.as_bytes();
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|window| {
            window
                .iter()
                .zip(needle.iter())
                .all(|(lhs, rhs)| lhs.to_ascii_lowercase() == *rhs)
        })
        .map(|offset| start + offset)
}

/// 脱敏远程诊断文本（复用 `logging::redact_log_text` 并大小写不敏感遮蔽 URL 内所有 `user:pass@` 与 `token=`/`access_token=` 参数）。
pub fn redact_remote_text(input: &str) -> String {
    let mut output = logging::redact_log_text(input);
    for scheme in ["http://", "https://", "ssh://"] {
        let mut cursor = 0;
        while let Some(pos) = find_ascii_case_insensitive(&output, cursor, scheme) {
            let auth_start = pos + scheme.len();
            let auth_end = output[auth_start..]
                .find(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '?' | '#' | '"' | '\''))
                .map_or(output.len(), |offset| auth_start + offset);
            if let Some(at_rel) = output[auth_start..auth_end].rfind('@') {
                let at_pos = auth_start + at_rel;
                if &output[auth_start..at_pos] != logging::REDACTED {
                    output.replace_range(auth_start..at_pos, logging::REDACTED);
                    cursor = auth_start + logging::REDACTED.len() + 1;
                    continue;
                }
            }
            cursor = auth_end;
        }
    }
    for marker in ["?token=", "&token=", "?access_token=", "&access_token="] {
        let mut cursor = 0;
        while let Some(pos) = find_ascii_case_insensitive(&output, cursor, marker) {
            let value_start = pos + marker.len();
            let value_end = output[value_start..]
                .find(|ch: char| ch.is_whitespace() || matches!(ch, '&' | '#' | '"' | '\'' | ')'))
                .map_or(output.len(), |offset| value_start + offset);
            if &output[value_start..value_end] == logging::REDACTED {
                cursor = value_end;
                continue;
            }
            output.replace_range(value_start..value_end, logging::REDACTED);
            cursor = value_start + logging::REDACTED.len();
        }
    }
    output
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(max_chars).collect();
    format!("{prefix}…")
}

fn default_link_profile() -> String {
    DESKTOP_LINK_PROFILE.to_owned()
}

/// 远程工作区档案（持久化至 `ShellPaths::config_dir().join("remote-workspaces.json")`）。
///
/// 安全约束：绝不存储密码、API token 或私钥正文；`auth_ref_key` 仅指向 `credentials.json` 中的键。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProfile {
    pub id: String,
    pub label: String,
    pub kind: RemoteTransportKind,
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub remote_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_ref_key: Option<String>,
    #[serde(default)]
    pub tls_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at_ms: Option<i64>,
    #[serde(default)]
    pub status: RemoteConnectionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_min_compatible_version: Option<String>,
    #[serde(default)]
    pub lifecycle_control_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_fingerprint: Option<String>,
    #[serde(default = "default_link_profile")]
    pub link_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_id: Option<String>,
}

impl RemoteProfile {
    /// 构造本档案对应的统一 `workspaceIdentity`。
    pub fn workspace_identity(&self) -> Result<String, String> {
        build_remote_workspace_identity(self.kind, &self.id, &self.remote_path)
    }

    /// 统一身份 key（`workspaceIdentity?.trim() || workspacePath`）。
    pub fn identity_key(&self) -> String {
        let identity = self.workspace_identity().ok();
        workspace_identity_key(identity.as_deref(), &self.remote_path)
    }

    /// 返回面向展示的连接目标摘要（不包含任何凭据）。
    pub fn endpoint_summary(&self) -> String {
        match self.kind {
            RemoteTransportKind::Ssh => {
                let port = self.port.unwrap_or(DEFAULT_SSH_PORT);
                if let Some(user) = self.user.as_deref().filter(|s| !s.is_empty()) {
                    format!("{user}@{}:{port}", self.host)
                } else {
                    format!("{}:{port}", self.host)
                }
            }
            RemoteTransportKind::Wsl => {
                if let Some(user) = self.user.as_deref().filter(|s| !s.is_empty()) {
                    format!("wsl://{}@{}/", user, self.host)
                        .trim_end_matches('/')
                        .to_owned()
                } else {
                    format!("wsl://{}", self.host)
                }
            }
            RemoteTransportKind::Docker => {
                if let Some(user) = self.user.as_deref().filter(|s| !s.is_empty()) {
                    format!("docker://{user}@{}", self.host)
                } else {
                    format!("docker://{}", self.host)
                }
            }
            RemoteTransportKind::SourceServer => self.host.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteProfilesStore {
    schema_version: u32,
    profiles: Vec<RemoteProfile>,
}

/// 持久化前严格校验并脱敏远程档案。
pub fn sanitize_profile_for_persistence(profile: &RemoteProfile) -> Result<RemoteProfile, String> {
    let id = validate_profile_id(&profile.id)?;
    let label_trimmed = profile.label.trim();
    if label_trimmed.is_empty() {
        return Err("设备名称不能为空".to_owned());
    }
    if label_trimmed.chars().any(char::is_control) {
        return Err("设备名称包含非法控制字符".to_owned());
    }
    let label = truncate_chars(label_trimmed, MAX_LABEL_LEN);
    let host = match profile.kind {
        RemoteTransportKind::Ssh => validate_ssh_host(&profile.host)?,
        RemoteTransportKind::Wsl => validate_wsl_distro(&profile.host)?,
        RemoteTransportKind::Docker => validate_docker_container(&profile.host)?,
        RemoteTransportKind::SourceServer => {
            normalize_source_server_url(&profile.host, profile.tls_enabled)?
        }
    };
    let port = match (profile.kind, profile.port) {
        (_, Some(0)) => return Err("端口号必须介于 1 到 65535 之间".to_owned()),
        (RemoteTransportKind::Ssh, None) => Some(DEFAULT_SSH_PORT),
        (_, other) => other,
    };
    let user = match profile.user.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(value) => Some(validate_remote_user(value)?),
    };
    let remote_path = validate_remote_posix_path(&profile.remote_path)?;
    let auth_ref_key = match profile.auth_ref_key.as_deref() {
        None => None,
        Some(raw) => validate_auth_ref_key(raw)?,
    };
    let host_fingerprint = profile
        .host_fingerprint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.chars().any(char::is_control) {
                return Err("主机指纹包含非法控制字符".to_owned());
            }
            if value.len() > MAX_FINGERPRINT_LEN {
                return Err(format!("主机指纹长度不能超过 {MAX_FINGERPRINT_LEN} 个字符"));
            }
            Ok(value.to_owned())
        })
        .transpose()?;
    let remote_session_id = profile
        .remote_session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.chars().any(char::is_control) {
                return Err("remoteSessionId 包含非法控制字符".to_owned());
            }
            Ok(value.to_owned())
        })
        .transpose()?;
    let last_error = profile
        .last_error
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(&redact_remote_text(value), MAX_PROBE_OUTPUT_CHARS));
    let last_server_version = profile
        .last_server_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let last_min_compatible_version = profile
        .last_min_compatible_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let lifecycle_control_supported = last_server_version.as_deref().is_some_and(|version| {
        version_at_least(version, SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION)
    });

    Ok(RemoteProfile {
        id,
        label,
        kind: profile.kind,
        host,
        port,
        user,
        remote_path,
        auth_ref_key,
        tls_enabled: profile.tls_enabled,
        last_connected_at_ms: profile.last_connected_at_ms,
        status: profile.status,
        last_error,
        last_server_version,
        last_min_compatible_version,
        lifecycle_control_supported,
        host_fingerprint,
        // 桌面侧始终强制保持 desktop-continuous，严禁 UI 或档案覆盖为 web-remote-replayable。
        link_profile: DESKTOP_LINK_PROFILE.to_owned(),
        remote_session_id,
    })
}

/// 档案持久化文件路径：`<config_dir>/remote-workspaces.json`。
pub fn remote_profiles_path() -> Option<PathBuf> {
    ShellPaths::resolve().map(|paths| paths.config_dir().join(REMOTE_PROFILES_FILE))
}

pub fn load_remote_profiles() -> Result<Vec<RemoteProfile>, String> {
    let Some(path) = remote_profiles_path() else {
        return Ok(Vec::new());
    };
    load_remote_profiles_from(&path)
}

pub fn save_remote_profiles(profiles: &[RemoteProfile]) -> Result<(), String> {
    let path = remote_profiles_path().ok_or_else(|| "无法定位用户配置目录".to_owned())?;
    save_remote_profiles_to(&path, profiles)
}

pub fn load_remote_profiles_from(path: &Path) -> Result<Vec<RemoteProfile>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("读取远程工作区配置失败：{error}")),
    };
    if metadata.file_type().is_symlink() {
        return Err("远程工作区配置文件不允许为符号链接，已拒绝加载".to_owned());
    }
    if !metadata.is_file() {
        return Err("远程工作区配置路径不是普通文件，已拒绝加载".to_owned());
    }
    if metadata.len() > MAX_REMOTE_PROFILES_BYTES {
        return Err("远程工作区配置文件过大，已拒绝加载".to_owned());
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // 原因：symlink_metadata 与 open 之间存在 TOCTOU 窗口；打开时叠加 O_NOFOLLOW 彻底防符号链接替换。
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts
        .open(path)
        .map_err(|error| format!("读取远程工作区配置失败：{error}"))?;
    let opened_meta = file
        .metadata()
        .map_err(|error| format!("读取远程工作区配置元信息失败：{error}"))?;
    if !opened_meta.is_file() {
        return Err("远程工作区配置路径不是普通文件，已拒绝加载".to_owned());
    }
    if opened_meta.len() > MAX_REMOTE_PROFILES_BYTES {
        return Err("远程工作区配置文件过大，已拒绝加载".to_owned());
    }
    let mut bytes = Vec::new();
    file.take(MAX_REMOTE_PROFILES_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取远程工作区配置失败：{error}"))?;
    if bytes.len() as u64 > MAX_REMOTE_PROFILES_BYTES {
        return Err("远程工作区配置文件过大，已拒绝加载".to_owned());
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| format!("远程工作区配置不是有效 UTF-8：{error}"))?;
    let store: RemoteProfilesStore = serde_json::from_str(&text)
        .map_err(|error| format!("远程工作区配置 JSON 非法：{error}"))?;
    if store.schema_version != REMOTE_PROFILES_SCHEMA_VERSION {
        return Err(format!(
            "不支持的远程工作区配置版本：{}（预期 {}）",
            store.schema_version, REMOTE_PROFILES_SCHEMA_VERSION
        ));
    }
    let mut sanitized = Vec::with_capacity(store.profiles.len());
    let mut seen_ids = std::collections::BTreeSet::new();
    let mut seen_identities = std::collections::BTreeSet::new();
    for profile in &store.profiles {
        let clean = sanitize_profile_for_persistence(profile)
            .map_err(|error| format!("档案 '{}' 校验失败：{error}", profile.id))?;
        let identity_key = clean.identity_key();
        if !seen_ids.insert(clean.id.clone()) {
            return Err(format!("远程工作区配置存在重复档案 ID：{}", clean.id));
        }
        if !seen_identities.insert(identity_key.clone()) {
            return Err(format!("远程工作区配置存在重复身份：{identity_key}"));
        }
        sanitized.push(clean);
    }
    Ok(sanitized)
}

/// 原子写入远程档案配置（Unix 直接以 `0600` 创建临时文件并显式 `set_permissions` + `sync_all` + `rename`）。
pub fn save_remote_profiles_to(path: &Path, profiles: &[RemoteProfile]) -> Result<(), String> {
    let mut sanitized = Vec::with_capacity(profiles.len());
    let mut seen_ids = std::collections::BTreeSet::new();
    let mut seen_identities = std::collections::BTreeSet::new();
    for profile in profiles {
        let clean = sanitize_profile_for_persistence(profile)?;
        let identity_key = clean.identity_key();
        if !seen_ids.insert(clean.id.clone()) {
            return Err(format!("档案 ID 重复：{}", clean.id));
        }
        if !seen_identities.insert(identity_key.clone()) {
            return Err(format!("工作区身份重复：{identity_key}"));
        }
        sanitized.push(clean);
    }
    let parent = path
        .parent()
        .ok_or_else(|| "远程工作区配置文件路径缺少父目录".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let store = RemoteProfilesStore {
        schema_version: REMOTE_PROFILES_SCHEMA_VERSION,
        profiles: sanitized,
    };
    let mut body = serde_json::to_string_pretty(&store)
        .map_err(|error| format!("序列化远程配置失败：{error}"))?;
    body.push('\n');
    let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(REMOTE_PROFILES_FILE);
    let tmp = parent.join(format!(".{file_name}.tmp.{}.{counter}", std::process::id()));
    // 原因：先写入再 chmod 会在默认 umask 下暴露短暂可读窗口，且异常中断会损坏原配置。
    // 修复：Unix 上创建临时文件时直接以 0600 打开并显式校权、sync_all 后再原子 rename。
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|error| format!("创建远程配置临时文件失败：{error}"))?;
        file.write_all(body.as_bytes()).map_err(|error| {
            let _ = fs::remove_file(&tmp);
            format!("写入远程配置临时文件失败：{error}")
        })?;
        file.sync_all().map_err(|error| {
            let _ = fs::remove_file(&tmp);
            format!("刷盘远程配置临时文件失败：{error}")
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|error| {
                let _ = fs::remove_file(&tmp);
                format!("设置远程配置临时文件权限失败：{error}")
            })?;
        }
    }
    fs::rename(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("原子提交远程配置失败：{error}")
    })
}

/// 仅检查凭据引用键在 `credentials.json` 中是否已配置非空值，不返回或泄露明文。
pub fn is_auth_ref_present(auth_ref_key: Option<&str>) -> bool {
    let Some(key) = auth_ref_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return false;
    };
    credentials::load_credential(key)
        .ok()
        .flatten()
        .is_some_and(|value| !value.trim().is_empty())
}

/// 从 `credentials.json` 按引用键加载 Bearer token（仅限内存中发起 HTTP 探测，严禁写入日志或界面）。
pub fn resolve_profile_bearer_token(profile: &RemoteProfile) -> Result<Option<String>, String> {
    let Some(key) = profile
        .auth_ref_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let validated = validate_auth_ref_key(key)?;
    let Some(safe_key) = validated else {
        return Ok(None);
    };
    credentials::load_credential(&safe_key)
        .map_err(|_| format!("读取凭据引用 '{safe_key}' 失败（已按安全策略拒绝）"))
}

/// 远程命令生命周期动作（仅映射 `kernel/crates/cli/src/serve/args.rs` 已实现的 `nibi-rs` 子命令）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteServeCommandKind {
    VersionProbe,
    StartDaemon,
    Status,
    StopWait,
    Restart,
    Manifest,
}

impl RemoteServeCommandKind {
    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::VersionProbe, true) => "探测版本",
            (Self::VersionProbe, false) => "Probe version",
            (Self::StartDaemon, true) => "引导启动",
            (Self::StartDaemon, false) => "Start daemon",
            (Self::Status, true) => "查看状态",
            (Self::Status, false) => "Status",
            (Self::StopWait, true) => "停止服务",
            (Self::StopWait, false) => "Stop (--wait)",
            (Self::Restart, true) => "重启服务",
            (Self::Restart, false) => "Restart",
            (Self::Manifest, true) => "兼容清单",
            (Self::Manifest, false) => "Manifest",
        }
    }
}

/// 严格参数数组形式的外部命令描述（执行时不经过本地 shell）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCommandSpec {
    pub program: String,
    pub args: Vec<String>,
}

impl RemoteCommandSpec {
    /// 仅用于向用户展示或复制到剪贴板；每个参数均做 POSIX 单引号转义。
    pub fn format_for_display(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(display_arg(&self.program));
        for arg in &self.args {
            parts.push(display_arg(arg));
        }
        parts.join(" ")
    }
}

fn display_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':' | b'=' | b'@')
        })
    {
        arg.to_owned()
    } else {
        posix_single_quote(arg)
    }
}

/// POSIX 单引号转义：用于 OpenSSH 远端命令参数（OpenSSH 会将远端 argv 交给登录 shell 解析）。
pub fn posix_single_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

fn serve_args_for_action(
    action: RemoteServeCommandKind,
    remote_path: &str,
    serve_port: u16,
    quote_for_ssh: bool,
) -> Vec<String> {
    let quote = |value: &str| {
        if quote_for_ssh {
            posix_single_quote(value)
        } else {
            value.to_owned()
        }
    };
    match action {
        RemoteServeCommandKind::VersionProbe => {
            vec![EXPECTED_REMOTE_ENGINE.to_owned(), "--version".to_owned()]
        }
        RemoteServeCommandKind::StartDaemon => vec![
            EXPECTED_REMOTE_ENGINE.to_owned(),
            "serve".to_owned(),
            "start".to_owned(),
            "--daemon".to_owned(),
            "--workspace".to_owned(),
            quote(remote_path),
            "--host".to_owned(),
            "127.0.0.1".to_owned(),
            "--port".to_owned(),
            serve_port.to_string(),
        ],
        RemoteServeCommandKind::Status => vec![
            EXPECTED_REMOTE_ENGINE.to_owned(),
            "serve".to_owned(),
            "status".to_owned(),
        ],
        RemoteServeCommandKind::StopWait => vec![
            EXPECTED_REMOTE_ENGINE.to_owned(),
            "serve".to_owned(),
            "stop".to_owned(),
            "--wait".to_owned(),
        ],
        RemoteServeCommandKind::Restart => vec![
            EXPECTED_REMOTE_ENGINE.to_owned(),
            "serve".to_owned(),
            "restart".to_owned(),
        ],
        RemoteServeCommandKind::Manifest => vec![
            EXPECTED_REMOTE_ENGINE.to_owned(),
            "serve".to_owned(),
            "manifest".to_owned(),
        ],
    }
}

/// 构造 SSH 探测或生命周期命令（强制 `--` 分隔选项与目标，远端路径做 POSIX 单引号转义）。
pub fn build_ssh_command(
    profile: &RemoteProfile,
    action: RemoteServeCommandKind,
) -> Result<RemoteCommandSpec, String> {
    if profile.kind != RemoteTransportKind::Ssh {
        return Err("当前档案不是 SSH 类型".to_owned());
    }
    let host = validate_ssh_host(&profile.host)?;
    let port = profile.port.unwrap_or(DEFAULT_SSH_PORT);
    if port == 0 {
        return Err("SSH 端口必须大于 0".to_owned());
    }
    let target = match profile.user.as_deref().map(str::trim) {
        None | Some("") => host,
        Some(raw_user) => format!("{}@{host}", validate_remote_user(raw_user)?),
    };
    let remote_path = validate_remote_posix_path(&profile.remote_path)?;
    let mut args = vec![
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "ConnectTimeout=10".to_owned(),
        "-o".to_owned(),
        "ForwardAgent=no".to_owned(),
        "-o".to_owned(),
        "StrictHostKeyChecking=accept-new".to_owned(),
        "-p".to_owned(),
        port.to_string(),
        "--".to_owned(),
        target,
    ];
    args.extend(serve_args_for_action(
        action,
        &remote_path,
        DEFAULT_SOURCE_SERVER_PORT,
        true,
    ));
    Ok(RemoteCommandSpec {
        program: "ssh".to_owned(),
        args,
    })
}

/// 构造 SSH 引导升级说明（不虚构尚未实现的 `nibi-rs serve update` 子命令，明确无 Node 依赖）。
pub fn build_ssh_upgrade_guide(profile: &RemoteProfile) -> Result<String, String> {
    let stop = build_ssh_command(profile, RemoteServeCommandKind::StopWait)?.format_for_display();
    let start =
        build_ssh_command(profile, RemoteServeCommandKind::StartDaemon)?.format_for_display();
    let version =
        build_ssh_command(profile, RemoteServeCommandKind::VersionProbe)?.format_for_display();
    Ok(format!(
        "# 无 Node 依赖升级流程（Rust nibi-rs）：\n# 1) 停止远端守护\n{stop}\n# 2) 将官方 nibi-rs 二进制替换到远端 PATH\n# 3) 校验版本并重新启动\n{version}\n{start}"
    ))
}

/// 构造 WSL 命令：`wsl.exe -d <distro> [-u <user>] --exec nibi-rs ...`（零 shell 拼接）。
pub fn build_wsl_command(
    profile: &RemoteProfile,
    action: RemoteServeCommandKind,
) -> Result<RemoteCommandSpec, String> {
    if profile.kind != RemoteTransportKind::Wsl {
        return Err("当前档案不是 WSL 类型".to_owned());
    }
    let distro = validate_wsl_distro(&profile.host)?;
    let remote_path = validate_remote_posix_path(&profile.remote_path)?;
    let serve_port = profile.port.unwrap_or(DEFAULT_SOURCE_SERVER_PORT);
    let mut args = vec!["-d".to_owned(), distro];
    if let Some(raw_user) = profile
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("-u".to_owned());
        args.push(validate_remote_user(raw_user)?);
    }
    args.push("--exec".to_owned());
    args.extend(serve_args_for_action(
        action,
        &remote_path,
        serve_port,
        false,
    ));
    Ok(RemoteCommandSpec {
        program: "wsl.exe".to_owned(),
        args,
    })
}

/// 构造 Docker 命令：`docker exec -i [-u <user>] <container> nibi-rs ...`（拦截 `-...` 容器名）。
pub fn build_docker_command(
    profile: &RemoteProfile,
    action: RemoteServeCommandKind,
) -> Result<RemoteCommandSpec, String> {
    if profile.kind != RemoteTransportKind::Docker {
        return Err("当前档案不是 Docker 类型".to_owned());
    }
    let container = validate_docker_container(&profile.host)?;
    let remote_path = validate_remote_posix_path(&profile.remote_path)?;
    let serve_port = profile.port.unwrap_or(DEFAULT_SOURCE_SERVER_PORT);
    let mut args = vec!["exec".to_owned(), "-i".to_owned()];
    if let Some(raw_user) = profile
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        args.push("-u".to_owned());
        args.push(validate_remote_user(raw_user)?);
    }
    args.push(container);
    args.extend(serve_args_for_action(
        action,
        &remote_path,
        serve_port,
        false,
    ));
    Ok(RemoteCommandSpec {
        program: "docker".to_owned(),
        args,
    })
}

/// 统一按传输类型生成探测/生命周期命令；Source Server 生成 `curl` 或 `nibi-rs` 引导说明。
pub fn build_remote_command_for_action(
    profile: &RemoteProfile,
    action: RemoteServeCommandKind,
) -> Result<RemoteCommandSpec, String> {
    match profile.kind {
        RemoteTransportKind::Ssh => build_ssh_command(profile, action),
        RemoteTransportKind::Wsl => build_wsl_command(profile, action),
        RemoteTransportKind::Docker => build_docker_command(profile, action),
        RemoteTransportKind::SourceServer => {
            let remote_path = validate_remote_posix_path(&profile.remote_path)?;
            let serve_port = profile.port.unwrap_or(DEFAULT_SOURCE_SERVER_PORT);
            let mut argv = serve_args_for_action(action, &remote_path, serve_port, false);
            let program = argv.remove(0);
            Ok(RemoteCommandSpec {
                program,
                args: argv,
            })
        }
    }
}

/// 构造启动远端 `nibi-rs app-server --stdio --surface desktop` 的安全参数数组。
///
/// 安全不变式：
/// - 全部参数经过主机/用户/发行版/容器名/POSIX 绝对路径校验（拒绝 NUL、控制字符、前导 `-` 与 `..`）；
/// - 远端工作区路径始终经 `posix_single_quote` 转义后才进入远端 POSIX `sh -c`，禁止未转义拼接；
/// - OpenSSH 会将远端 argv 交给登录 shell 解析，因此 SSH 路径对整个 `sh -c` 脚本再做一层 POSIX 单引号转义；
/// - 优先执行 `nibi-rs`，远端仅安装旧别名时回退至 `nibi`（绝不静默回落到本地内核）。
pub fn build_remote_app_server_command(
    profile: &RemoteProfile,
) -> Result<(String, Vec<String>), String> {
    let remote_path = validate_remote_posix_path(&profile.remote_path)?;
    let quoted_path = posix_single_quote(&remote_path);
    let remote_script = format!(
        "cd -- {quoted_path} && if command -v {engine} >/dev/null 2>&1; then exec {engine} app-server --stdio --surface desktop; else exec nibi app-server --stdio --surface desktop; fi",
        engine = EXPECTED_REMOTE_ENGINE,
    );
    match profile.kind {
        RemoteTransportKind::Ssh => {
            let host = validate_ssh_host(&profile.host)?;
            let port = profile.port.unwrap_or(DEFAULT_SSH_PORT);
            if port == 0 {
                return Err("SSH 端口必须大于 0".to_owned());
            }
            let target = match profile.user.as_deref().map(str::trim) {
                None | Some("") => host,
                Some(raw_user) => format!("{}@{host}", validate_remote_user(raw_user)?),
            };
            Ok((
                "ssh".to_owned(),
                vec![
                    "-o".to_owned(),
                    "BatchMode=yes".to_owned(),
                    "-o".to_owned(),
                    "ConnectTimeout=10".to_owned(),
                    "-o".to_owned(),
                    "ForwardAgent=no".to_owned(),
                    "-o".to_owned(),
                    "StrictHostKeyChecking=accept-new".to_owned(),
                    "-p".to_owned(),
                    port.to_string(),
                    "--".to_owned(),
                    target,
                    "sh".to_owned(),
                    "-c".to_owned(),
                    posix_single_quote(&remote_script),
                ],
            ))
        }
        RemoteTransportKind::Wsl => {
            let distro = validate_wsl_distro(&profile.host)?;
            let mut args = vec!["-d".to_owned(), distro];
            if let Some(raw_user) = profile
                .user
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.push("-u".to_owned());
                args.push(validate_remote_user(raw_user)?);
            }
            args.extend([
                "--exec".to_owned(),
                "sh".to_owned(),
                "-c".to_owned(),
                remote_script,
            ]);
            Ok(("wsl.exe".to_owned(), args))
        }
        RemoteTransportKind::Docker => {
            let container = validate_docker_container(&profile.host)?;
            let mut args = vec!["exec".to_owned(), "-i".to_owned()];
            if let Some(raw_user) = profile
                .user
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.push("-u".to_owned());
                args.push(validate_remote_user(raw_user)?);
            }
            args.extend([container, "sh".to_owned(), "-c".to_owned(), remote_script]);
            Ok(("docker".to_owned(), args))
        }
        RemoteTransportKind::SourceServer => {
            Err("Source Server 传输不使用 stdio 进程命令".to_owned())
        }
    }
}

/// 构造 Source Server HTTP JSON-RPC 2.0 地址：`<base>/api/v1/rpc`。
pub fn build_source_server_rpc_url(profile: &RemoteProfile) -> Result<String, String> {
    if profile.kind != RemoteTransportKind::SourceServer {
        return Err("当前档案不是 Source Server 类型".to_owned());
    }
    let base = normalize_source_server_url(&profile.host, profile.tls_enabled)?;
    Ok(format!("{base}/api/v1/rpc"))
}

/// 构造 Source Server WebSocket 事件流地址：`<ws/wss base>/api/v1/remote/ws2`。
pub fn build_source_server_ws_url(profile: &RemoteProfile) -> Result<String, String> {
    if profile.kind != RemoteTransportKind::SourceServer {
        return Err("当前档案不是 Source Server 类型".to_owned());
    }
    let base = normalize_source_server_url(&profile.host, profile.tls_enabled)?;
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err("Source Server 仅允许 http:// 或 https:// 协议".to_owned());
    };
    Ok(format!("{ws_base}/api/v1/remote/ws2"))
}

/// 探测结果摘要（UI 展示用，不含任何明文凭据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProbeSummary {
    pub workspace_identity: String,
    pub engine: String,
    pub node_required: bool,
    pub server_version: Option<String>,
    pub min_compatible_version: Option<String>,
    pub server_link_profile: Option<String>,
    pub desktop_link_profile: String,
    pub lifecycle_control_supported: bool,
    pub compatibility_warning: Option<String>,
    pub checked_at_ms: i64,
    pub detail: String,
}

/// 解析 semver（对齐 `packages/shared/src/source-server/compatibility.ts`），非法版本返回 `None`。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim();
    let without_v = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let without_build = without_v
        .split_once('+')
        .map_or(without_v, |(head, _)| head);
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let prerelease = match pre {
        Some(raw_pre) if !raw_pre.is_empty() => {
            let items: Vec<String> = raw_pre.split('.').map(str::to_owned).collect();
            if items.iter().any(|item| {
                item.is_empty()
                    || !item
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }) {
                return None;
            }
            items
        }
        Some(_) => return None,
        None => Vec::new(),
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_semver_identifier(left: &str, right: &str) -> std::cmp::Ordering {
    let left_num = left.bytes().all(|b| b.is_ascii_digit());
    let right_num = right.bytes().all(|b| b.is_ascii_digit());
    match (left_num, right_num) {
        (true, true) => {
            let a = left.parse::<u64>().unwrap_or(0);
            let b = right.parse::<u64>().unwrap_or(0);
            a.cmp(&b)
        }
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => left.cmp(right),
    }
}

pub fn compare_compatibility_versions(left: &str, right: &str) -> Option<std::cmp::Ordering> {
    let a = parse_semver(left)?;
    let b = parse_semver(right)?;
    let core = (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch));
    if core != std::cmp::Ordering::Equal {
        return Some(core);
    }
    match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
        (true, true) => Some(std::cmp::Ordering::Equal),
        (true, false) => Some(std::cmp::Ordering::Greater),
        (false, true) => Some(std::cmp::Ordering::Less),
        (false, false) => {
            let len = a.prerelease.len().max(b.prerelease.len());
            for idx in 0..len {
                match (a.prerelease.get(idx), b.prerelease.get(idx)) {
                    (Some(l), Some(r)) => {
                        let cmp = compare_semver_identifier(l, r);
                        if cmp != std::cmp::Ordering::Equal {
                            return Some(cmp);
                        }
                    }
                    (None, Some(_)) => return Some(std::cmp::Ordering::Less),
                    (Some(_), None) => return Some(std::cmp::Ordering::Greater),
                    (None, None) => break,
                }
            }
            Some(std::cmp::Ordering::Equal)
        }
    }
}

/// 版本比较（低于阈值或未知版本一律 fail-closed 返回 `false`，禁用生命周期命令）。
pub fn version_at_least(version: &str, minimum: &str) -> bool {
    compare_compatibility_versions(version, minimum)
        .is_some_and(|ord| ord != std::cmp::Ordering::Less)
}

fn api_get_json(
    transport: &dyn HttpTransport,
    url: &str,
    bearer_token: Option<&str>,
) -> Result<Value, String> {
    let mut request = HttpRequest::get(url).timeout(PROBE_TIMEOUT_SECS);
    if let Some(token) = bearer_token
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let response = transport
        .execute_no_redirect(&request)
        .map_err(|error| redact_remote_text(&error))?;
    if response.status == 401 {
        return Err("鉴权失败（401）：请检查该档案绑定的凭据引用键".to_owned());
    }
    if response.status == 429 {
        return Err("请求被限流（429）：请稍后重试".to_owned());
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("端点返回异常状态码 HTTP {}", response.status));
    }
    response.json()
}

/// 探测 Source Server 的 `/healthz`、`/api/server-info` 与 `/api/v1/source-server/manifest`。
///
/// 严格校验 `engine == "nibi-rs"` 与 `nodeRequired == false`，拒绝旧 Node 服务端或伪造服务。
pub fn probe_source_server(
    transport: &dyn HttpTransport,
    profile: &RemoteProfile,
    bearer_token: Option<&str>,
) -> Result<RemoteProbeSummary, String> {
    if profile.kind != RemoteTransportKind::SourceServer {
        return Err("当前档案不是 Source Server 类型".to_owned());
    }
    let base_url = normalize_source_server_url(&profile.host, profile.tls_enabled)?;
    let workspace_identity = profile.workspace_identity()?;

    // 1) /healthz（无凭据，不向非 /api 路由附带 Bearer token）
    let health_url = format!("{base_url}/healthz");
    let health = api_get_json(transport, &health_url, None)
        .map_err(|error| format!("健康检查失败（/healthz）：{error}"))?;
    let healthy = health.get("ok").and_then(Value::as_bool) == Some(true)
        || health.get("status").and_then(Value::as_str) == Some("ok");
    if !healthy {
        return Err("Source Server /healthz 未报告健康状态".to_owned());
    }

    // 2) /api/server-info
    let info_url = format!("{base_url}/api/server-info");
    let info = api_get_json(transport, &info_url, bearer_token)
        .map_err(|error| format!("获取服务信息失败（/api/server-info）：{error}"))?;
    let info_engine = info
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if info_engine != EXPECTED_REMOTE_ENGINE {
        return Err(format!(
            "远端引擎不匹配：预期 '{EXPECTED_REMOTE_ENGINE}'，实际 '{info_engine}'"
        ));
    }
    if info.get("nodeRequired").and_then(Value::as_bool) != Some(false) {
        return Err("远端 /api/server-info 未声明 nodeRequired=false，已拒绝连接".to_owned());
    }
    let server_version = info
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let server_link_profile = info
        .get("linkProfile")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    // 3) /api/v1/source-server/manifest
    let manifest_url = format!("{base_url}/api/v1/source-server/manifest");
    let manifest = api_get_json(transport, &manifest_url, bearer_token)
        .map_err(|error| format!("获取兼容清单失败（manifest）：{error}"))?;
    if manifest.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err("Source Server manifest schemaVersion 非 1，已拒绝连接".to_owned());
    }
    let manifest_engine = manifest
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if manifest_engine != EXPECTED_REMOTE_ENGINE {
        return Err(format!(
            "manifest 引擎不匹配：预期 '{EXPECTED_REMOTE_ENGINE}'，实际 '{manifest_engine}'"
        ));
    }
    if manifest.get("nodeRequired").and_then(Value::as_bool) != Some(false) {
        return Err("manifest 未声明 nodeRequired=false，已拒绝连接".to_owned());
    }
    let product_version = manifest
        .get("productVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or(server_version);
    let min_compatible_version = manifest
        .get("minCompatibleVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let lifecycle_control_supported = product_version.as_deref().is_some_and(|version| {
        version_at_least(version, SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION)
    });
    let compatibility_warning = if !lifecycle_control_supported {
        Some(format!(
            "远端版本低于 {SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION} 或未知，已禁用停止/重启生命周期操作"
        ))
    } else if server_link_profile.as_deref() == Some(DESKTOP_LINK_PROFILE) {
        Some("远端网关错误声明 desktop-continuous，桌面端将继续保持独立链路语义".to_owned())
    } else {
        None
    };

    Ok(RemoteProbeSummary {
        workspace_identity,
        engine: EXPECTED_REMOTE_ENGINE.to_owned(),
        node_required: false,
        server_version: product_version.clone(),
        min_compatible_version,
        server_link_profile,
        desktop_link_profile: DESKTOP_LINK_PROFILE.to_owned(),
        lifecycle_control_supported,
        compatibility_warning,
        checked_at_ms: now_millis(),
        detail: format!(
            "Source Server 已就绪（engine=nibi-rs, nodeRequired=false, version={}）",
            product_version.as_deref().unwrap_or("unknown")
        ),
    })
}

const MAX_PROBE_PIPE_BYTES: usize = 64 * 1024;
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(25);

struct BoundedCommandOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn spawn_bounded_reader<R: std::io::Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    // 原因：子进程输出超限若停止读取可能填满 OS 管道导致死锁；
                    // 修复：继续排空管道，仅在内存中保留前 max_bytes 字节防 OOM。
                    if kept.len() < max_bytes {
                        let remaining = max_bytes - kept.len();
                        let take = read.min(remaining);
                        kept.extend_from_slice(&chunk[..take]);
                    }
                }
            }
        }
        kept
    })
}

fn run_command_with_timeout(
    command: &mut Command,
    program_label: &str,
    timeout: Duration,
    max_pipe_bytes: usize,
) -> Result<BoundedCommandOutput, String> {
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 {program_label} 探测失败：{error}"))?;
    let stdout_handle = child
        .stdout
        .take()
        .map(|stdout| spawn_bounded_reader(stdout, max_pipe_bytes));
    let stderr_handle = child
        .stderr
        .take()
        .map(|stderr| spawn_bounded_reader(stderr, max_pipe_bytes));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{program_label} 探测超时（>{}s），已终止进程",
                        timeout.as_secs().max(1)
                    ));
                }
                std::thread::sleep(PROBE_POLL_INTERVAL);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待 {program_label} 探测失败：{error}"));
            }
        }
    };
    let stdout = stdout_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Ok(BoundedCommandOutput {
        status,
        stdout,
        stderr,
    })
}

/// 执行 SSH / WSL / Docker 的 `nibi-rs --version` 探测（严禁静默回落到本地内核执行）。
pub fn probe_process_profile(profile: &RemoteProfile) -> Result<RemoteProbeSummary, String> {
    let spec = build_remote_command_for_action(profile, RemoteServeCommandKind::VersionProbe)?;
    if profile.kind == RemoteTransportKind::Wsl && !cfg!(windows) {
        return Err("WSL 仅在 Windows 平台可用；当前平台不会回落到本地执行".to_owned());
    }
    let workspace_identity = profile.workspace_identity()?;
    let mut command = Command::new(&spec.program);
    platform::hide_console(&mut command);
    command
        .args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = run_command_with_timeout(
        &mut command,
        &spec.program,
        Duration::from_secs(PROBE_TIMEOUT_SECS),
        MAX_PROBE_PIPE_BYTES,
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = truncate_chars(&redact_remote_text(stderr.trim()), MAX_PROBE_OUTPUT_CHARS);
        return Err(format!(
            "{} 探测失败（退出码 {}）：{}",
            spec.program,
            output.status.code().unwrap_or(-1),
            if detail.is_empty() {
                "无错误详情"
            } else {
                &detail
            }
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version_line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_chars(&redact_remote_text(line), 120));
    let parsed_version = version_line
        .as_deref()
        .and_then(|line| {
            line.split_whitespace()
                .find(|tok| parse_semver(tok).is_some())
        })
        .map(str::to_owned);
    let lifecycle_control_supported = parsed_version.as_deref().is_some_and(|version| {
        version_at_least(version, SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION)
    });
    let fingerprint_note = if profile.kind == RemoteTransportKind::Ssh {
        if profile.host_fingerprint.is_some() {
            " · 已登记主机指纹"
        } else {
            " · 建议登记主机指纹"
        }
    } else {
        ""
    };
    Ok(RemoteProbeSummary {
        workspace_identity,
        engine: EXPECTED_REMOTE_ENGINE.to_owned(),
        node_required: false,
        server_version: parsed_version,
        min_compatible_version: None,
        server_link_profile: None,
        desktop_link_profile: DESKTOP_LINK_PROFILE.to_owned(),
        lifecycle_control_supported,
        compatibility_warning: (!lifecycle_control_supported).then(|| {
            format!("未能确认远端 nibi-rs >= {SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION}，已禁用生命周期控制")
        }),
        checked_at_ms: now_millis(),
        detail: format!(
            "{} 探测成功：{}{fingerprint_note}",
            profile.kind.display_label(true),
            version_line.as_deref().unwrap_or("nibi-rs")
        ),
    })
}

/// 指数退避自动重连状态机（1s → 2s → 4s → 8s → 16s → max 30s，连续失败达上限触发熔断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteReconnectState {
    pub consecutive_failures: u32,
    pub max_consecutive_failures: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub next_delay_ms: Option<u64>,
    pub circuit_open: bool,
    pub last_error: Option<String>,
}

impl Default for RemoteReconnectState {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_RECONNECT_FAILURES)
    }
}

impl RemoteReconnectState {
    pub fn new(max_consecutive_failures: u32) -> Self {
        Self {
            consecutive_failures: 0,
            max_consecutive_failures: max_consecutive_failures.max(1),
            base_delay_ms: RECONNECT_BASE_DELAY_MS,
            max_delay_ms: RECONNECT_MAX_DELAY_MS,
            next_delay_ms: None,
            circuit_open: false,
            last_error: None,
        }
    }

    /// 记录一次连接/探测失败：未熔断时返回下次重连延迟，达到上限后开启熔断并返回 `None`。
    pub fn record_failure(&mut self, error: impl Into<String>) -> Option<Duration> {
        self.last_error = Some(truncate_chars(
            &redact_remote_text(&error.into()),
            MAX_PROBE_OUTPUT_CHARS,
        ));
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= self.max_consecutive_failures {
            self.circuit_open = true;
            self.next_delay_ms = None;
            return None;
        }
        let shift = self.consecutive_failures.saturating_sub(1).min(16);
        let factor = 1_u64.checked_shl(shift).unwrap_or(u64::MAX);
        let delay_ms = self
            .base_delay_ms
            .saturating_mul(factor)
            .min(self.max_delay_ms);
        self.next_delay_ms = Some(delay_ms);
        Some(Duration::from_millis(delay_ms))
    }

    /// 连接成功或断开时显式清零退避与熔断状态。
    pub fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.next_delay_ms = None;
        self.circuit_open = false;
        self.last_error = None;
    }

    /// 手动重连：解除熔断并清零失败计数，允许立即重连。
    pub fn manual_reconnect(&mut self) {
        self.reset();
    }
}

/// 远端会话迁移单项状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RemoteMigrationOutcome {
    Migrated,
    Pending,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMigrationItem {
    pub workspace_identity: String,
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_session_id: Option<String>,
    pub outcome: RemoteMigrationOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 远端会话迁移报告（支持导出脱敏 JSON、放弃或重试）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMigrationReport {
    pub schema_version: u32,
    pub profile_id: String,
    pub workspace_identity: String,
    pub generated_at_ms: i64,
    pub engine: String,
    pub node_required: bool,
    pub items: Vec<RemoteMigrationItem>,
    pub notes: Vec<String>,
}

impl RemoteMigrationReport {
    pub fn from_probe_result(
        profile: &RemoteProfile,
        outcome: RemoteMigrationOutcome,
        reason: Option<String>,
    ) -> Self {
        let workspace_identity = profile.identity_key();
        let clean_reason = reason
            .as_deref()
            .map(|text| truncate_chars(&redact_remote_text(text), MAX_PROBE_OUTPUT_CHARS));
        let mut notes = vec![format!("desktopLinkProfile={DESKTOP_LINK_PROFILE}")];
        if !profile.lifecycle_control_supported {
            notes.push(format!(
                "lifecycleControlDisabledBelow={SOURCE_SERVER_LIFECYCLE_CONTROL_MIN_VERSION}"
            ));
        }
        Self {
            schema_version: REMOTE_MIGRATION_SCHEMA_VERSION,
            profile_id: profile.id.clone(),
            workspace_identity: workspace_identity.clone(),
            generated_at_ms: now_millis(),
            engine: EXPECTED_REMOTE_ENGINE.to_owned(),
            node_required: false,
            items: vec![RemoteMigrationItem {
                workspace_identity,
                workspace_path: profile.remote_path.clone(),
                remote_session_id: profile.remote_session_id.clone(),
                outcome,
                reason: clean_reason,
            }],
            notes,
        }
    }

    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let mut migrated = 0;
        let mut pending = 0;
        let mut skipped = 0;
        let mut failed = 0;
        for item in &self.items {
            match item.outcome {
                RemoteMigrationOutcome::Migrated => migrated += 1,
                RemoteMigrationOutcome::Pending => pending += 1,
                RemoteMigrationOutcome::Skipped => skipped += 1,
                RemoteMigrationOutcome::Failed => failed += 1,
            }
        }
        (migrated, pending, skipped, failed)
    }

    /// 导出已脱敏 JSON 报告（不会包含凭据明文）。
    pub fn to_redacted_json(&self) -> Result<String, String> {
        let mut clean = self.clone();
        for item in &mut clean.items {
            item.reason = item
                .reason
                .as_deref()
                .map(|text| truncate_chars(&redact_remote_text(text), MAX_PROBE_OUTPUT_CHARS));
        }
        clean.notes = clean
            .notes
            .iter()
            .map(|note| redact_remote_text(note))
            .collect();
        serde_json::to_string_pretty(&clean).map_err(|error| format!("序列化迁移报告失败：{error}"))
    }
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    type RecordedHeaders = Vec<(String, Vec<(String, String)>)>;

    struct FakeHttpTransport {
        responses: Mutex<BTreeMap<String, Result<HttpResponse, String>>>,
        seen_headers: Mutex<RecordedHeaders>,
    }

    impl FakeHttpTransport {
        fn with_entries(entries: Vec<(&str, Result<HttpResponse, String>)>) -> Self {
            let mut map = BTreeMap::new();
            for (url, resp) in entries {
                map.insert(url.to_owned(), resp);
            }
            Self {
                responses: Mutex::new(map),
                seen_headers: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for FakeHttpTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.seen_headers
                .lock()
                .expect("lock headers")
                .push((request.url.clone(), request.headers.clone()));
            self.responses
                .lock()
                .expect("lock responses")
                .get(&request.url)
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected url: {}", request.url)))
        }
    }

    fn json_response(status: u16, value: serde_json::Value) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(&value).expect("serialize"),
        })
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-remote-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn sample_profile(kind: RemoteTransportKind) -> RemoteProfile {
        let (id, host) = match kind {
            RemoteTransportKind::Ssh => ("ssh-dev", "dev.example.com"),
            RemoteTransportKind::Wsl => ("wsl-ubuntu", "Ubuntu-24.04"),
            RemoteTransportKind::Docker => ("docker-app", "nibi_dev_01"),
            RemoteTransportKind::SourceServer => ("srv-prod", "https://node.example.com:3030"),
        };
        RemoteProfile {
            id: id.to_owned(),
            label: format!("{kind:?} Dev"),
            kind,
            host: host.to_owned(),
            port: matches!(kind, RemoteTransportKind::Ssh).then_some(2222),
            user: matches!(
                kind,
                RemoteTransportKind::Ssh | RemoteTransportKind::Wsl | RemoteTransportKind::Docker
            )
            .then_some("alice".to_owned()),
            remote_path: "/srv/workspace/app".to_owned(),
            auth_ref_key: Some(format!("remote:{}:token", kind.identity_tag())),
            tls_enabled: kind == RemoteTransportKind::SourceServer,
            last_connected_at_ms: Some(1_700_000_000_000),
            status: RemoteConnectionStatus::Disconnected,
            last_error: None,
            last_server_version: Some("4.1.0".to_owned()),
            last_min_compatible_version: Some("4.0.0".to_owned()),
            lifecycle_control_supported: true,
            host_fingerprint: (kind == RemoteTransportKind::Ssh)
                .then_some("SHA256:abcdef123456".to_owned()),
            link_profile: DESKTOP_LINK_PROFILE.to_owned(),
            remote_session_id: Some("rsess_001".to_owned()),
        }
    }

    #[test]
    fn identity_key_and_round_trip_reject_traversal_and_control_chars() {
        assert_eq!(
            workspace_identity_key(Some("  remote:ssh:dev:/repo  "), "/local/repo"),
            "remote:ssh:dev:/repo"
        );
        assert_eq!(
            workspace_identity_key(Some("   "), "/local/repo"),
            "/local/repo"
        );
        assert_eq!(workspace_identity_key(None, "/local/repo"), "/local/repo");

        for kind in RemoteTransportKind::ALL {
            let id = build_remote_workspace_identity(kind, "Profile_01", "/srv//repo/sub/")
                .expect("build identity");
            let parsed = parse_remote_workspace_identity(&id).expect("parse identity");
            assert_eq!(parsed.kind, kind);
            assert_eq!(parsed.workspace_path, "/srv/repo/sub");
        }

        // 兼容 shared/remote-workspace-identity.ts 的传统 SSH / WSL 格式
        let legacy_ssh =
            parse_remote_workspace_identity("remote:ssh:dev.example.com:22:alice:/repo")
                .expect("legacy ssh");
        assert_eq!(legacy_ssh.kind, RemoteTransportKind::Ssh);
        assert_eq!(legacy_ssh.workspace_path, "/repo");
        let legacy_wsl =
            parse_remote_workspace_identity("remote:wsl:Ubuntu-24.04:bob:/home/bob/app")
                .expect("legacy wsl");
        assert_eq!(legacy_wsl.kind, RemoteTransportKind::Wsl);
        assert_eq!(legacy_wsl.workspace_path, "/home/bob/app");

        // 严格拒绝空串、空白、控制字符、未知类型与 .. 穿越
        assert!(
            build_remote_workspace_identity(RemoteTransportKind::Ssh, "../bad", "/app").is_err()
        );
        assert!(
            build_remote_workspace_identity(RemoteTransportKind::Docker, "ok", "/app/../secret")
                .is_err()
        );
        assert!(
            build_remote_workspace_identity(RemoteTransportKind::Wsl, "ok", "/app\\..\\secret")
                .is_err()
        );
        assert!(
            build_remote_workspace_identity(RemoteTransportKind::Ssh, "ok", "/app\0bad").is_err()
        );
        assert!(parse_remote_workspace_identity("").is_none());
        assert!(parse_remote_workspace_identity("remote:ssh:p1:/repo/../etc").is_none());
        assert!(parse_remote_workspace_identity("remote:ssh:p1:/repo\n").is_none());
        assert!(parse_remote_workspace_identity("remote:ssh:p1:/repo\0").is_none());
        assert!(parse_remote_workspace_identity("remote:unknown:p1:/repo").is_none());
        assert!(parse_remote_workspace_identity("remote:docker:p1:relative/path").is_none());
        assert!(parse_remote_workspace_identity(" remote:docker:p1:/repo ").is_none());
    }

    #[test]
    fn profiles_persist_atomically_with_0600_and_reject_plaintext_secrets() {
        let dir = temp_dir("persist");
        let file = dir.join("remote-workspaces.json");
        let mut profiles = vec![
            sample_profile(RemoteTransportKind::Ssh),
            sample_profile(RemoteTransportKind::Wsl),
            sample_profile(RemoteTransportKind::Docker),
            sample_profile(RemoteTransportKind::SourceServer),
        ];
        // 确认即使输入了错误 link_profile 或带敏感信息的 last_error，落盘前也会强制纠正/脱敏
        profiles[3].link_profile = "web-remote-replayable".to_owned();
        profiles[3].last_error =
            Some("auth failed https://example.com/api?token=supersecret123".to_owned());

        save_remote_profiles_to(&file, &profiles).expect("save profiles");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&file).expect("stat").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "remote-workspaces.json must be 0600");
        }
        let raw = fs::read_to_string(&file).expect("read raw");
        assert!(!raw.contains("supersecret123"));
        assert!(!raw.contains("web-remote-replayable"));

        let loaded = load_remote_profiles_from(&file).expect("load profiles");
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded[3].link_profile, DESKTOP_LINK_PROFILE);
        assert_eq!(loaded[3].remote_session_id.as_deref(), Some("rsess_001"));

        // 明文私钥 / token / 密文载荷一律拒绝保存（拆分字面量避免触发公开仓 PEM 扫描误报）
        let openssh_key_header = ["-----BEGIN ", "OPENSSH PRIVATE KEY-----"].concat();
        for secret in [
            openssh_key_header.as_str(),
            "sk-live-secret-123456",
            "Bearer abcdef",
            "enc:v2:iv.tag.cipher",
            "eyJhbGciOiJIUzI1NiJ9.payload.sig",
            "password=hunter2",
        ] {
            let mut bad = sample_profile(RemoteTransportKind::Ssh);
            bad.auth_ref_key = Some(secret.to_owned());
            assert!(
                save_remote_profiles_to(&file, &[bad]).is_err(),
                "must reject secret-like auth_ref_key"
            );
        }

        // 重复 ID / 重复 identity 必须拒绝
        let dup_a = sample_profile(RemoteTransportKind::Ssh);
        let mut dup_b = sample_profile(RemoteTransportKind::Ssh);
        dup_b.label = "Duplicate".to_owned();
        assert!(save_remote_profiles_to(&file, &[dup_a, dup_b]).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_builders_block_shell_and_option_injection() {
        // SSH 正常路径与危险路径单引号转义
        let mut ssh = sample_profile(RemoteTransportKind::Ssh);
        ssh.remote_path = "/srv/a b;rm -rf /".to_owned();
        let probe =
            build_ssh_command(&ssh, RemoteServeCommandKind::VersionProbe).expect("ssh probe");
        assert_eq!(probe.program, "ssh");
        assert!(probe.args.contains(&"--".to_owned()));
        assert!(probe.args.contains(&"nibi-rs".to_owned()));
        assert!(probe.args.contains(&"--version".to_owned()));

        let start =
            build_ssh_command(&ssh, RemoteServeCommandKind::StartDaemon).expect("ssh start");
        assert!(start.args.contains(&"--daemon".to_owned()));
        // validate_remote_posix_path 会规范化尾部 '/' 但保留目录段自身尾随空格，故单引号内为 '/srv/a b;rm -rf '
        assert!(start.args.contains(&"'/srv/a b;rm -rf '".to_owned()));
        let guide = build_ssh_upgrade_guide(&ssh).expect("upgrade guide");
        assert!(guide.contains("stop"));
        assert!(guide.contains("--wait"));
        assert!(!guide.contains("node "));

        // URL userinfo 与 query token 脱敏校验
        let redacted =
            redact_remote_text("failed https://alice:hunter2@host.example.com?token=xyz");
        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("xyz"));
        assert!(redacted.contains(logging::REDACTED));

        // 选项注入与命令注入拦截
        let mut bad_ssh = sample_profile(RemoteTransportKind::Ssh);
        bad_ssh.host = "-oProxyCommand=id".to_owned();
        assert!(build_ssh_command(&bad_ssh, RemoteServeCommandKind::VersionProbe).is_err());
        bad_ssh.host = "example.com;rm -rf /".to_owned();
        assert!(build_ssh_command(&bad_ssh, RemoteServeCommandKind::VersionProbe).is_err());
        bad_ssh.host = "example.com\nwhoami".to_owned();
        assert!(build_ssh_command(&bad_ssh, RemoteServeCommandKind::VersionProbe).is_err());
        bad_ssh.host = "example.com".to_owned();
        bad_ssh.user = Some("-oProxyCommand=id".to_owned());
        assert!(build_ssh_command(&bad_ssh, RemoteServeCommandKind::VersionProbe).is_err());

        // WSL 校验
        let wsl = sample_profile(RemoteTransportKind::Wsl);
        let wsl_cmd = build_wsl_command(&wsl, RemoteServeCommandKind::Status).expect("wsl status");
        assert_eq!(wsl_cmd.program, "wsl.exe");
        assert_eq!(
            wsl_cmd.args,
            vec![
                "-d",
                "Ubuntu-24.04",
                "-u",
                "alice",
                "--exec",
                "nibi-rs",
                "serve",
                "status"
            ]
        );
        let mut bad_wsl = wsl;
        bad_wsl.host = "Ubuntu;rm -rf /".to_owned();
        assert!(build_wsl_command(&bad_wsl, RemoteServeCommandKind::VersionProbe).is_err());
        bad_wsl.host = "--distribution".to_owned();
        assert!(build_wsl_command(&bad_wsl, RemoteServeCommandKind::VersionProbe).is_err());

        // Docker 校验
        let docker = sample_profile(RemoteTransportKind::Docker);
        let docker_cmd =
            build_docker_command(&docker, RemoteServeCommandKind::StopWait).expect("docker stop");
        assert_eq!(docker_cmd.program, "docker");
        assert_eq!(
            docker_cmd.args,
            vec![
                "exec",
                "-i",
                "-u",
                "alice",
                "nibi_dev_01",
                "nibi-rs",
                "serve",
                "stop",
                "--wait"
            ]
        );
        let mut bad_docker = docker;
        bad_docker.host = "-eFOO=bar".to_owned();
        assert!(build_docker_command(&bad_docker, RemoteServeCommandKind::VersionProbe).is_err());
        bad_docker.host = "app;id".to_owned();
        assert!(build_docker_command(&bad_docker, RemoteServeCommandKind::VersionProbe).is_err());
        bad_docker.host = "app\0x".to_owned();
        assert!(build_docker_command(&bad_docker, RemoteServeCommandKind::VersionProbe).is_err());
    }

    #[test]
    fn source_server_url_and_manifest_validation_fail_closed() {
        assert_eq!(
            normalize_source_server_url("https://host.example.com:3030/", true).expect("https"),
            "https://host.example.com:3030"
        );
        assert!(normalize_source_server_url("http://host.example.com:3030", true).is_err());
        assert!(normalize_source_server_url("file:///tmp/server", false).is_err());
        assert!(normalize_source_server_url("https://user:pass@host.example.com", true).is_err());
        assert!(normalize_source_server_url("https://host.example.com?token=abc", true).is_err());
        assert!(normalize_source_server_url("https://host.example.com#frag", true).is_err());

        let profile = sample_profile(RemoteTransportKind::SourceServer);
        let health_url = "https://node.example.com:3030/healthz";
        let info_url = "https://node.example.com:3030/api/server-info";
        let manifest_url = "https://node.example.com:3030/api/v1/source-server/manifest";
        let ok_transport = FakeHttpTransport::with_entries(vec![
            (
                health_url,
                json_response(
                    200,
                    serde_json::json!({"ok": true, "engine": "nibi-rs", "nodeRequired": false}),
                ),
            ),
            (
                info_url,
                json_response(
                    200,
                    serde_json::json!({
                        "version": "4.2.0",
                        "engine": "nibi-rs",
                        "nodeRequired": false,
                        "linkProfile": "web-remote-replayable"
                    }),
                ),
            ),
            (
                manifest_url,
                json_response(
                    200,
                    serde_json::json!({
                        "schemaVersion": 1,
                        "productVersion": "4.2.0",
                        "minCompatibleVersion": "4.0.0",
                        "engine": "nibi-rs",
                        "nodeRequired": false
                    }),
                ),
            ),
        ]);
        let report =
            probe_source_server(&ok_transport, &profile, Some("secret-token")).expect("probe ok");
        assert_eq!(report.engine, "nibi-rs");
        assert!(!report.node_required);
        assert!(report.lifecycle_control_supported);
        assert_eq!(report.desktop_link_profile, DESKTOP_LINK_PROFILE);
        assert_eq!(
            report.server_link_profile.as_deref(),
            Some("web-remote-replayable")
        );
        assert!(!report.detail.contains("secret-token"));
        // 确认 /healthz 未携带 Authorization 头，/api/* 携带 Bearer token
        let headers = ok_transport.seen_headers.lock().expect("headers");
        assert!(headers[0].0.ends_with("/healthz") && headers[0].1.is_empty());
        assert!(
            headers[1].0.ends_with("/api/server-info")
                && headers[1]
                    .1
                    .iter()
                    .any(|(k, v)| k == "Authorization" && v == "Bearer secret-token")
        );

        // nodeRequired=true 或非 nibi-rs 引擎必须 fail-closed
        let node_transport = FakeHttpTransport::with_entries(vec![
            (
                health_url,
                json_response(200, serde_json::json!({"ok": true})),
            ),
            (
                info_url,
                json_response(
                    200,
                    serde_json::json!({"version": "4.2.0", "engine": "node", "nodeRequired": true}),
                ),
            ),
        ]);
        assert!(probe_source_server(&node_transport, &profile, None).is_err());

        // 低于 4.0.0 的版本禁用生命周期控制
        let legacy_transport = FakeHttpTransport::with_entries(vec![
            (
                health_url,
                json_response(200, serde_json::json!({"ok": true})),
            ),
            (
                info_url,
                json_response(
                    200,
                    serde_json::json!({"version": "3.9.0", "engine": "nibi-rs", "nodeRequired": false}),
                ),
            ),
            (
                manifest_url,
                json_response(
                    200,
                    serde_json::json!({
                        "schemaVersion": 1,
                        "productVersion": "3.9.0",
                        "minCompatibleVersion": "3.5.0",
                        "engine": "nibi-rs",
                        "nodeRequired": false
                    }),
                ),
            ),
        ]);
        let legacy = probe_source_server(&legacy_transport, &profile, None).expect("legacy ok");
        assert!(!legacy.lifecycle_control_supported);
        assert!(legacy.compatibility_warning.is_some());
    }

    #[test]
    fn reconnect_state_backs_off_exponentially_and_trips_circuit_breaker() {
        let mut state = RemoteReconnectState::new(8);
        let expected_ms = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000];
        for (idx, exp) in expected_ms.iter().enumerate() {
            let delay = state
                .record_failure(format!("timeout #{idx}"))
                .expect("should retry before circuit breaker");
            assert_eq!(delay, Duration::from_millis(*exp));
            assert!(!state.circuit_open);
        }
        assert_eq!(state.record_failure("timeout #7"), None);
        assert!(state.circuit_open);
        assert_eq!(state.next_delay_ms, None);

        // 手动重连解除熔断并清零计数
        state.manual_reconnect();
        assert!(!state.circuit_open);
        assert_eq!(state.consecutive_failures, 0);
        assert_eq!(state.last_error, None);
        assert_eq!(
            state.record_failure("fresh error"),
            Some(Duration::from_millis(1_000))
        );

        // 显式 reset 清零
        state.reset();
        assert_eq!(state.consecutive_failures, 0);
        assert!(!state.circuit_open);
    }

    #[test]
    fn migration_report_redacts_secrets_and_counts_outcomes() {
        let profile = sample_profile(RemoteTransportKind::SourceServer);
        let report = RemoteMigrationReport::from_probe_result(
            &profile,
            RemoteMigrationOutcome::Failed,
            Some("failed https://node.example.com?token=my_secret_value".to_owned()),
        );
        assert_eq!(report.counts(), (0, 0, 0, 1));
        assert!(!report.node_required);
        let json = report.to_redacted_json().expect("json");
        assert!(!json.contains("my_secret_value"));
        assert!(json.contains(logging::REDACTED));
        assert!(json.contains("desktop-continuous"));
    }

    #[test]
    fn redact_remote_text_masks_multiple_and_mixed_case_tokens_and_userinfo() {
        let input = "first https://alice:pw1@one.example.com?token=secretOne second HTTPS://bob:pw2@two.example.com?TOKEN=secretTwo&Access_Token=secretThree&token=secretFour";
        let redacted = redact_remote_text(input);
        for leaked in [
            "pw1",
            "pw2",
            "secretOne",
            "secretTwo",
            "secretThree",
            "secretFour",
        ] {
            assert!(
                !redacted.contains(leaked),
                "expected '{leaked}' to be redacted in: {redacted}"
            );
        }
        assert!(redacted.contains(logging::REDACTED));
        // 含多字节中文字符的文本不得因 ASCII 字节偏移扫描 panic
        let unicode_input = "失败：https://host.example.com?token=甲乙丙&TOKEN=丁戊己";
        let unicode_redacted = redact_remote_text(unicode_input);
        assert!(!unicode_redacted.contains("甲乙丙"));
        assert!(!unicode_redacted.contains("丁戊己"));
    }

    #[test]
    fn load_remote_profiles_rejects_symlink_and_oversized_files() {
        let dir = temp_dir("load-hardening");
        let real = dir.join("real.json");
        let profile = sample_profile(RemoteTransportKind::Ssh);
        save_remote_profiles_to(&real, &[profile]).expect("save real");

        #[cfg(unix)]
        {
            let link = dir.join("link.json");
            std::os::unix::fs::symlink(&real, &link).expect("create symlink");
            let err = load_remote_profiles_from(&link).expect_err("must reject symlink");
            assert!(err.contains("符号链接"));
        }

        let oversized = dir.join("oversized.json");
        let file = fs::File::create(&oversized).expect("create oversized");
        file.set_len(MAX_REMOTE_PROFILES_BYTES + 1)
            .expect("extend oversized");
        let err = load_remote_profiles_from(&oversized).expect_err("must reject oversized");
        assert!(err.contains("过大"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_with_timeout_kills_hanging_probe_and_captures_normal_output() {
        let mut ok_cmd = Command::new("echo");
        ok_cmd
            .arg("nibi-rs 4.2.0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let ok = run_command_with_timeout(&mut ok_cmd, "echo", Duration::from_secs(2), 1024)
            .expect("echo ok");
        assert!(ok.status.success());
        assert_eq!(String::from_utf8_lossy(&ok.stdout).trim(), "nibi-rs 4.2.0");

        let mut hang_cmd = Command::new("sleep");
        hang_cmd
            .arg("5")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let start = Instant::now();
        let err =
            run_command_with_timeout(&mut hang_cmd, "sleep", Duration::from_millis(150), 1024)
                .err()
                .expect("hanging probe must time out");
        assert!(err.contains("超时"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn remote_app_server_command_quotes_paths_and_rejects_control_chars_and_injection() {
        let mut ssh = sample_profile(RemoteTransportKind::Ssh);
        ssh.remote_path = "/srv/it's a;dir$(id)".to_owned();
        let (prog, args) = build_remote_app_server_command(&ssh).expect("ssh app-server cmd");
        assert_eq!(prog, "ssh");
        assert!(args.contains(&"--".to_owned()));
        assert!(args.contains(&"alice@dev.example.com".to_owned()));
        assert_eq!(args[args.len() - 3], "sh");
        assert_eq!(args[args.len() - 2], "-c");
        // 外层为 SSH 登录 shell 做的单引号包裹，内层 remote_path 被再次 POSIX 单引号转义。
        let outer = &args[args.len() - 1];
        assert!(outer.starts_with('\'') && outer.ends_with('\''));
        assert!(outer.contains("app-server --stdio --surface desktop"));
        assert!(outer.contains("nibi-rs") && outer.contains("nibi"));
        assert!(!outer.contains("cd -- /srv/it's"));

        // 含 NUL / 控制字符 / 目录穿越 / 非法 host / user / port=0 一律拒绝
        let mut bad_ssh = sample_profile(RemoteTransportKind::Ssh);
        bad_ssh.remote_path = "/srv/app\0evil".to_owned();
        assert!(build_remote_app_server_command(&bad_ssh).is_err());
        bad_ssh.remote_path = "/srv/app\nwhoami".to_owned();
        assert!(build_remote_app_server_command(&bad_ssh).is_err());
        bad_ssh.remote_path = "/srv/../etc".to_owned();
        assert!(build_remote_app_server_command(&bad_ssh).is_err());
        bad_ssh.remote_path = "/srv/app".to_owned();
        bad_ssh.port = Some(0);
        assert!(build_remote_app_server_command(&bad_ssh).is_err());
        bad_ssh.port = Some(22);
        bad_ssh.host = "-oProxyCommand=id".to_owned();
        assert!(build_remote_app_server_command(&bad_ssh).is_err());

        // WSL：直接 --exec sh -c，无外层 SSH 引号，但脚本内路径已 POSIX 单引号转义
        let mut wsl = sample_profile(RemoteTransportKind::Wsl);
        wsl.remote_path = "/mnt/c/my repo;id".to_owned();
        let (wsl_prog, wsl_args) =
            build_remote_app_server_command(&wsl).expect("wsl app-server cmd");
        assert_eq!(wsl_prog, "wsl.exe");
        assert_eq!(
            &wsl_args[..7],
            &["-d", "Ubuntu-24.04", "-u", "alice", "--exec", "sh", "-c"]
        );
        assert!(wsl_args[7].contains("cd -- '/mnt/c/my repo;id'"));
        assert!(wsl_args[7].contains("exec nibi-rs app-server --stdio --surface desktop"));
        let mut bad_wsl = wsl;
        bad_wsl.remote_path = "/mnt/c/bad\rpath".to_owned();
        assert!(build_remote_app_server_command(&bad_wsl).is_err());

        // Docker：exec -i [-u <user>] <container> sh -c <script>
        let mut docker = sample_profile(RemoteTransportKind::Docker);
        docker.remote_path = "/workspace/a'b".to_owned();
        let (docker_prog, docker_args) =
            build_remote_app_server_command(&docker).expect("docker app-server cmd");
        assert_eq!(docker_prog, "docker");
        assert_eq!(
            &docker_args[..7],
            &["exec", "-i", "-u", "alice", "nibi_dev_01", "sh", "-c"]
        );
        assert!(docker_args[7].contains("cd -- '/workspace/a'\\''b'"));
        let mut bad_docker = docker;
        bad_docker.host = "-eX=1".to_owned();
        assert!(build_remote_app_server_command(&bad_docker).is_err());

        // SourceServer 不使用 stdio 进程命令
        let ss = sample_profile(RemoteTransportKind::SourceServer);
        assert!(build_remote_app_server_command(&ss).is_err());
    }

    #[test]
    fn source_server_rpc_and_ws_urls_honor_tls_and_reject_non_http_schemes() {
        let mut https_profile = sample_profile(RemoteTransportKind::SourceServer);
        https_profile.host = "https://node.example.com:3030/prefix/".to_owned();
        https_profile.tls_enabled = true;
        assert_eq!(
            build_source_server_rpc_url(&https_profile).expect("https rpc url"),
            "https://node.example.com:3030/prefix/api/v1/rpc"
        );
        assert_eq!(
            build_source_server_ws_url(&https_profile).expect("wss url"),
            "wss://node.example.com:3030/prefix/api/v1/remote/ws2"
        );

        let mut http_profile = https_profile.clone();
        http_profile.host = "http://127.0.0.1:4040".to_owned();
        http_profile.tls_enabled = false;
        assert_eq!(
            build_source_server_rpc_url(&http_profile).expect("http rpc url"),
            "http://127.0.0.1:4040/api/v1/rpc"
        );
        assert_eq!(
            build_source_server_ws_url(&http_profile).expect("ws url"),
            "ws://127.0.0.1:4040/api/v1/remote/ws2"
        );

        // 启用 TLS 时拒绝明文 http://
        http_profile.tls_enabled = true;
        assert!(build_source_server_rpc_url(&http_profile).is_err());
        assert!(build_source_server_ws_url(&http_profile).is_err());

        // 拒绝非 http/https 协议（如 file://、ws://、ftp://）与 query/userinfo
        for bad_url in [
            "file:///tmp/nibi",
            "ftp://example.com/api",
            "ws://127.0.0.1:3030",
            "https://user:pass@example.com",
            "https://example.com?token=secret",
        ] {
            let mut bad = http_profile.clone();
            bad.tls_enabled = false;
            bad.host = bad_url.to_owned();
            assert!(
                build_source_server_rpc_url(&bad).is_err(),
                "rpc url must reject {bad_url}"
            );
            assert!(
                build_source_server_ws_url(&bad).is_err(),
                "ws url must reject {bad_url}"
            );
        }

        // 非 SourceServer 档案必须拒绝
        let ssh = sample_profile(RemoteTransportKind::Ssh);
        assert!(build_source_server_rpc_url(&ssh).is_err());
        assert!(build_source_server_ws_url(&ssh).is_err());
    }
}
