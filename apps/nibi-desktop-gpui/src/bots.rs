//! Bot 与群协作渠道核心模块（W3-04）。
//!
//! 职责与边界：
//! - 固定使用 `bot-channel-continuous` 链路语义，与桌面 `desktop-continuous` 及手机
//!   `web-remote-replayable` 隔离；
//! - 管理四类渠道（飞书/Lark、Telegram、企业微信 WeCom、通用 Webhook）的配置模型与
//!   `<config_dir>/bot-channels.json` 原子持久化（Unix `0600`），仅保存凭据引用键与脱敏提示，
//!   绝不落盘明文密钥，也不在日志或错误文案中泄露 token/secret；
//! - 复用 `ring::hmac` 实现 HMAC-SHA256 与常量时间验签（含 5 分钟防重放窗口）；
//! - 静态拦截 Webhook SSRF 地址（仅允许 `https://` 公网主机或显式开启的 `http://127.0.0.1`
//!   测试地址，拒绝 `file://`、`169.254.169.254`、内网/保留段及 IPv4 映射 IPv6）；
//!   出站统一经 `HttpTransport::execute_no_redirect` 禁用自动 3xx 重定向，防止 302 跳转 SSRF
//!   或 `https->http` 降级；
//! - 提供可挂接 `reverse.rs`（`bot/channel/reply`、`topic/resource/read`）与
//!   `automation_scheduler.rs`（`botDeliveryTarget` 终态投递）的纯函数及 `BotDeliveryClient`。

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::Write as _;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ring::digest;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::{Host, Url};

use crate::automation::validate_bot_delivery_target;
use crate::http::{HttpRequest, HttpTransport};

pub const BOT_CHANNELS_FILE: &str = "bot-channels.json";
pub const BOT_CHANNELS_SCHEMA_VERSION: u32 = 1;
pub const BOT_CHANNELS_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_BOT_CHANNELS: usize = 64;
pub const BOT_SIGNATURE_REPLAY_WINDOW_SECS: i64 = 300;
pub const BOT_LINK_PROFILE: &str = "bot-channel-continuous";
pub const DEFAULT_WEBHOOK_AUTH_HEADER: &str = "x-nibi-bot-secret";
pub const DEFAULT_BOT_HTTP_TIMEOUT_SECS: u64 = 15;

pub const DEFAULT_FEISHU_API_BASE: &str = "https://open.feishu.cn";
pub const DEFAULT_LARK_API_BASE: &str = "https://open.larksuite.com";
pub const DEFAULT_TELEGRAM_API_BASE: &str = "https://api.telegram.org";

pub const FEISHU_MAX_TEXT_CHARS: usize = 4000;
pub const TELEGRAM_MAX_TEXT_CHARS: usize = 3900;
pub const WECOM_MAX_TEXT_BYTES: usize = 2048;
pub const WEBHOOK_MAX_TEXT_CHARS: usize = 8000;
pub const MAX_CHANNEL_REPLY_TEXT_CHARS: usize = 2000;
pub const MAX_CHANNEL_REPLY_PARTS: usize = 50;
pub const DEFAULT_TOPIC_STORE_MAX_ENTRIES: usize = 256;
pub const DEFAULT_TOPIC_STORE_MAX_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_REPLY_TARGETS_MAX_ENTRIES: usize = 512;
const DEFAULT_TOPIC_CANCEL_MAX_ENTRIES: usize = 512;
const MAX_TOPIC_FILE_NAME_BYTES: usize = 255;
const MAX_TOPIC_REFERENCE_BYTES: usize = 512;
const MAX_TOPIC_MIME_BYTES: usize = 128;

const MAX_CHANNEL_ID_LEN: usize = 64;
const MAX_CHANNEL_NAME_CHARS: usize = 80;
const MAX_REF_KEY_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotErrorKind {
    InvalidConfig,
    InvalidUrl,
    InvalidSignature,
    ReplayRejected,
    MissingCredential,
    DeliveryFailed,
    StorageError,
    InvalidPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotError {
    pub kind: BotErrorKind,
    pub message: String,
}

impl BotError {
    pub fn new(kind: BotErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for BotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BotError {}

/// 四类受支持的 Bot 协作渠道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BotChannelKind {
    #[serde(rename = "feishu_lark", alias = "feishu", alias = "lark")]
    FeishuLark,
    #[serde(rename = "telegram")]
    Telegram,
    #[serde(rename = "wecom")]
    WeCom,
    #[serde(rename = "webhook")]
    Webhook,
}

impl BotChannelKind {
    pub const ALL: [Self; 4] = [Self::FeishuLark, Self::Telegram, Self::WeCom, Self::Webhook];

    pub fn key(self) -> &'static str {
        match self {
            Self::FeishuLark => "feishu_lark",
            Self::Telegram => "telegram",
            Self::WeCom => "wecom",
            Self::Webhook => "webhook",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::FeishuLark => "飞书 / Lark",
            Self::Telegram => "Telegram",
            Self::WeCom => "企业微信",
            Self::Webhook => "通用 Webhook",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::FeishuLark => "Feishu / Lark",
            Self::Telegram => "Telegram",
            Self::WeCom => "WeCom",
            Self::Webhook => "Webhook",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "feishu_lark" | "feishu" | "lark" => Some(Self::FeishuLark),
            "telegram" => Some(Self::Telegram),
            "wecom" => Some(Self::WeCom),
            "webhook" => Some(Self::Webhook),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeishuRegion {
    #[default]
    Feishu,
    Lark,
}

impl FeishuRegion {
    pub fn api_base_url(self) -> &'static str {
        match self {
            Self::Feishu => DEFAULT_FEISHU_API_BASE,
            Self::Lark => DEFAULT_LARK_API_BASE,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Lark => "lark",
        }
    }
}

/// 单个 Bot 渠道配置。仅持久化引用键（`*_ref`）和脱敏提示（`secret_hint`），禁止明文密钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotChannelConfig {
    pub id: String,
    pub name: String,
    pub kind: BotChannelKind,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub region: FeishuRegion,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_hint: Option<String>,
    #[serde(default = "default_true")]
    pub allow_group_threads: bool,
    #[serde(default)]
    pub allow_loopback_http: bool,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_true() -> bool {
    true
}

impl BotChannelConfig {
    pub fn normalized(&self) -> Self {
        Self {
            id: self.id.trim().to_owned(),
            name: self.name.trim().to_owned(),
            kind: self.kind,
            enabled: self.enabled,
            region: self.region,
            app_id: clean_optional(&self.app_id),
            default_chat_id: clean_optional(&self.default_chat_id),
            webhook_url: clean_optional(&self.webhook_url),
            auth_header_name: clean_optional(&self.auth_header_name),
            credential_ref: clean_optional(&self.credential_ref),
            signing_secret_ref: clean_optional(&self.signing_secret_ref),
            secret_hint: clean_optional(&self.secret_hint),
            allow_group_threads: self.allow_group_threads,
            allow_loopback_http: self.allow_loopback_http,
            updated_at_ms: self.updated_at_ms,
        }
    }

    /// 校验配置合法性、引用键格式、URL SSRF 规则与脱敏提示约束。
    pub fn validate(&self) -> Result<(), BotError> {
        let cfg = self.normalized();
        validate_channel_id(&cfg.id)?;
        if cfg.name.is_empty() || cfg.name.chars().count() > MAX_CHANNEL_NAME_CHARS {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                format!("渠道名称必须为 1..={MAX_CHANNEL_NAME_CHARS} 个字符"),
            ));
        }
        if cfg.name.chars().any(char::is_control) {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                "渠道名称不能包含控制字符",
            ));
        }
        if let Some(app_id) = &cfg.app_id
            && (app_id.len() > MAX_REF_KEY_LEN || app_id.chars().any(char::is_control))
        {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                "appId 长度或字符非法",
            ));
        }
        if let Some(chat_id) = &cfg.default_chat_id
            && (chat_id.len() > MAX_REF_KEY_LEN
                || chat_id.chars().any(|c| c.is_control() || c.is_whitespace()))
        {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                "defaultChatId 长度或字符非法",
            ));
        }
        if let Some(cred_ref) = &cfg.credential_ref {
            validate_credential_ref("credentialRef", cred_ref)?;
        }
        if let Some(secret_ref) = &cfg.signing_secret_ref {
            validate_credential_ref("signingSecretRef", secret_ref)?;
        }
        if let Some(hint) = &cfg.secret_hint
            && !is_redacted_hint(hint)
        {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                "secretHint 必须为脱敏格式（如 ****ab12），禁止保存明文密钥",
            ));
        }
        if let Some(header) = &cfg.auth_header_name {
            validate_webhook_header_name(header)?;
        }
        if let Some(url) = &cfg.webhook_url {
            validate_webhook_url(url, cfg.allow_loopback_http)?;
        }
        if cfg.enabled {
            match cfg.kind {
                BotChannelKind::FeishuLark => {
                    if cfg.webhook_url.is_none() && cfg.credential_ref.is_none() {
                        return Err(BotError::new(
                            BotErrorKind::InvalidConfig,
                            "启用飞书/Lark 渠道前需配置 webhookUrl 或 credentialRef",
                        ));
                    }
                }
                BotChannelKind::Telegram => {
                    if cfg.credential_ref.is_none() {
                        return Err(BotError::new(
                            BotErrorKind::InvalidConfig,
                            "启用 Telegram 渠道前需配置 credentialRef",
                        ));
                    }
                }
                BotChannelKind::WeCom => {
                    if cfg.webhook_url.is_none() {
                        return Err(BotError::new(
                            BotErrorKind::InvalidConfig,
                            "启用企业微信渠道前需配置 webhookUrl",
                        ));
                    }
                }
                BotChannelKind::Webhook => {
                    if cfg.webhook_url.is_none() && cfg.signing_secret_ref.is_none() {
                        return Err(BotError::new(
                            BotErrorKind::InvalidConfig,
                            "启用 Webhook 渠道前需配置 webhookUrl 或 signingSecretRef",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn redacted_summary(&self) -> RedactedBotChannel {
        RedactedBotChannel {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            enabled: self.enabled,
            region: self.region,
            webhook_url_redacted: self.webhook_url.as_deref().map(redact_url_for_log),
            has_credential_ref: self.credential_ref.is_some(),
            has_signing_secret_ref: self.signing_secret_ref.is_some(),
            secret_hint: self.secret_hint.clone(),
            allow_group_threads: self.allow_group_threads,
            link_profile: BOT_LINK_PROFILE,
        }
    }
}

/// 面向 UI 展示与日志的脱敏摘要（剥离 URL 查询参数与片段，绝不包含明文凭据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedBotChannel {
    pub id: String,
    pub name: String,
    pub kind: BotChannelKind,
    pub enabled: bool,
    pub region: FeishuRegion,
    pub webhook_url_redacted: Option<String>,
    pub has_credential_ref: bool,
    pub has_signing_secret_ref: bool,
    pub secret_hint: Option<String>,
    pub allow_group_threads: bool,
    pub link_profile: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotChannelsStoreFile {
    version: u32,
    channels: Vec<BotChannelConfig>,
}

fn clean_optional(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn validate_channel_id(id: &str) -> Result<(), BotError> {
    if id.is_empty() || id.len() > MAX_CHANNEL_ID_LEN {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("渠道 ID 必须为 1..={MAX_CHANNEL_ID_LEN} 个字符"),
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "渠道 ID 仅允许 ASCII 字母、数字、'-'、'_' 与 '.'",
        ));
    }
    Ok(())
}

/// 凭据引用键只允许类似 `bot:<id>:credential` 的标识符，拒绝误填明文 token/URL。
fn validate_credential_ref(field: &str, value: &str) -> Result<(), BotError> {
    if value.len() < 3 || value.len() > MAX_REF_KEY_LEN {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("{field} 长度须在 3..={MAX_REF_KEY_LEN} 之间"),
        ));
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("bearer ")
        || lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("xox")
        || lower.starts_with("enc:v1:")
        || lower.starts_with("enc:v2:")
        || value.starts_with("eyJ")
        || lower.contains("-----")
        || lower.contains("password=")
        || lower.contains("token=")
        || lower.contains("private_key")
    {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!(
                "{field} 应为凭据引用键（如 bot:default:credential），不能填写明文凭据、密文或 URL"
            ),
        ));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'.'))
    {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("{field} 仅允许字母、数字、':'、'-'、'_' 与 '.'"),
        ));
    }
    Ok(())
}

fn validate_webhook_header_name(name: &str) -> Result<(), BotError> {
    if name.is_empty() || name.len() > 64 {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "自定义认证头名称长度非法",
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "自定义认证头名称仅允许 ASCII 字母、数字、'-' 与 '_'",
        ));
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "host" | "content-length" | "transfer-encoding" | "connection" | "cookie"
    ) {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "禁止覆盖受保护的 HTTP 请求头",
        ));
    }
    Ok(())
}

/// 生成标准凭据引用键（与 `packages/services/src/bots/config.ts` 同口径）。
pub fn build_bot_credential_ref(channel_id: &str) -> String {
    format!("bot:{}:credential", channel_id.trim())
}

pub fn build_bot_signing_secret_ref(channel_id: &str) -> String {
    format!("bot:{}:webhook-secret", channel_id.trim())
}

/// 按字符边界生成脱敏展示（短密钥不回显尾字符，避免泄漏过多熵）。
pub fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        "****".to_owned()
    } else if chars.len() <= 8 {
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("****{tail}")
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("****{tail}")
    }
}

fn is_redacted_hint(hint: &str) -> bool {
    let Some(tail) = hint.strip_prefix("****") else {
        return false;
    };
    tail.chars().count() <= 4 && !tail.chars().any(char::is_control)
}

/// 日志安全 URL：去除 userinfo、query 与 fragment，仅保留 scheme、host、port 与 path。
pub fn redact_url_for_log(raw: &str) -> String {
    let Ok(url) = Url::parse(raw.trim()) else {
        return "<invalid-url>".to_owned();
    };
    let Some(host) = url.host_str() else {
        return format!("{}:<redacted>", url.scheme());
    };
    match url.port() {
        Some(port) => format!("{}://{host}:{port}{}", url.scheme(), url.path()),
        None => format!("{}://{host}{}", url.scheme(), url.path()),
    }
}

fn redact_secret_in_text(text: &str, secret: Option<&str>) -> String {
    let Some(secret) = secret.map(str::trim).filter(|s| !s.is_empty()) else {
        return text.to_owned();
    };
    text.replace(secret, "***REDACTED***")
}

/// 脱敏 Bot 错误文本中的明文密钥与带查询参数/凭据的 Webhook URL。
pub(crate) fn redact_bot_error_text(
    text: &str,
    secret: Option<&str>,
    webhook_url: Option<&str>,
) -> String {
    let mut scrubbed = redact_secret_in_text(text, secret);
    if let Some(raw_url) = webhook_url.map(str::trim).filter(|s| !s.is_empty()) {
        let safe_url = redact_url_for_log(raw_url);
        scrubbed = scrubbed.replace(raw_url, &safe_url);
    }
    scrubbed
}

/// Webhook SSRF 基础静态校验：
/// - 仅允许 `https://` 公网地址，或显式 `allow_loopback_http == true` 时的 `http://127.0.0.1`；
/// - 拒绝 `file://`、云元数据 `169.254.169.254` / `metadata.google.internal`、私有/链路本地/未指定
///   地址以及 IPv4 映射 IPv6（如 `[::ffff:169.254.169.254]`）；
/// - 拒绝内嵌用户名/密码与控制字符。
pub fn validate_webhook_url(raw: &str, allow_loopback_http: bool) -> Result<Url, BotError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            "Webhook URL 为空或超出长度上限",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            "Webhook URL 不能包含控制字符",
        ));
    }
    let url = Url::parse(trimmed)
        .map_err(|_| BotError::new(BotErrorKind::InvalidUrl, "Webhook URL 格式无效"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            "Webhook URL 禁止包含内嵌认证信息",
        ));
    }
    let scheme = url.scheme();
    if scheme != "https" && scheme != "http" {
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            format!("Webhook URL 不支持协议 '{scheme}'，仅允许 https://"),
        ));
    }
    let Some(host) = url.host() else {
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            "Webhook URL 缺少主机名",
        ));
    };
    if scheme == "http" {
        let is_exact_loopback_v4 = matches!(host, Host::Ipv4(ip) if ip == Ipv4Addr::LOCALHOST);
        if allow_loopback_http && is_exact_loopback_v4 {
            return Ok(url);
        }
        return Err(BotError::new(
            BotErrorKind::InvalidUrl,
            "仅允许 https:// 或显式开启测试选项的 http://127.0.0.1 地址",
        ));
    }
    match host {
        Host::Ipv4(ip) => {
            if is_disallowed_ipv4(ip) && !(allow_loopback_http && ip == Ipv4Addr::LOCALHOST) {
                return Err(BotError::new(
                    BotErrorKind::InvalidUrl,
                    "Webhook URL 禁止指向本地、内网或云元数据 IP 地址",
                ));
            }
        }
        Host::Ipv6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                if is_disallowed_ipv4(mapped) {
                    return Err(BotError::new(
                        BotErrorKind::InvalidUrl,
                        "Webhook URL 禁止指向 IPv4 映射的敏感或内网地址",
                    ));
                }
            } else if is_disallowed_ipv6(ip) {
                return Err(BotError::new(
                    BotErrorKind::InvalidUrl,
                    "Webhook URL 禁止指向本地、内网或链路本地 IPv6 地址",
                ));
            }
        }
        Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty()
                || lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower == "metadata.google.internal"
                || lower == "metadata.goog"
                || lower == "metadata.azure.com"
                || lower == "instance-data"
            {
                return Err(BotError::new(
                    BotErrorKind::InvalidUrl,
                    "Webhook URL 禁止指向本地或云元数据域名",
                ));
            }
        }
    }
    Ok(url)
}

fn is_disallowed_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_cgnat = octets[0] == 100 && (64..=127).contains(&octets[1]);
    let is_current_net = octets[0] == 0;
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || is_cgnat
        || is_current_net
}

fn is_disallowed_ipv6(ip: Ipv6Addr) -> bool {
    let seg0 = ip.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    let is_unique_local = (seg0 & 0xfe00) == 0xfc00;
    ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || is_link_local || is_unique_local
}

pub fn bot_channels_path(config_dir: &Path) -> PathBuf {
    config_dir.join(BOT_CHANNELS_FILE)
}

/// 安全读取普通文件（拒绝 symlink 与非普通文件，Unix 叠加 `O_NOFOLLOW` 消除 TOCTOU），
/// 并以 `Read::take(max_bytes + 1)` 做有界读取防止并发增长 OOM。
pub(crate) fn read_bounded_regular_file(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, BotError> {
    use std::io::Read as _;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(BotError::new(
                BotErrorKind::StorageError,
                format!("无法读取 {label} 元信息：{error}"),
            ));
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("{label} 禁止读取符号链接或非普通文件"),
        ));
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path).map_err(|error| {
        BotError::new(
            BotErrorKind::StorageError,
            format!("打开 {label} 文件失败：{error}"),
        )
    })?;
    let opened_meta = file.metadata().map_err(|error| {
        BotError::new(
            BotErrorKind::StorageError,
            format!("检查 {label} 文件类型失败：{error}"),
        )
    })?;
    if !opened_meta.is_file() {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("{label} 目标不是普通文件"),
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            BotError::new(
                BotErrorKind::StorageError,
                format!("读取 {label} 文件失败：{error}"),
            )
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("{label} 文件超出大小上限（{max_bytes} 字节）"),
        ));
    }
    Ok(Some(bytes))
}

/// 读取 `<config_dir>/bot-channels.json`；文件不存在返回空列表，符号链接/越界/损坏 fail-closed 返回错误。
pub fn load_bot_channels(config_dir: &Path) -> Result<Vec<BotChannelConfig>, BotError> {
    let path = bot_channels_path(config_dir);
    let Some(bytes) =
        read_bounded_regular_file(&path, BOT_CHANNELS_MAX_FILE_BYTES, "Bot 渠道配置")?
    else {
        return Ok(Vec::new());
    };
    let parsed: BotChannelsStoreFile = serde_json::from_slice(&bytes).map_err(|error| {
        BotError::new(
            BotErrorKind::StorageError,
            format!("解析 Bot 渠道配置 JSON 失败：{error}"),
        )
    })?;
    if parsed.version != BOT_CHANNELS_SCHEMA_VERSION {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("不支持的 Bot 渠道配置版本：{}", parsed.version),
        ));
    }
    validate_channel_list(&parsed.channels)
}

/// UI 启动用容错读取：损坏时记录脱敏告警并返回空列表，不阻塞窗口启动。
pub fn load_bot_channels_or_empty(config_dir: &Path) -> Vec<BotChannelConfig> {
    match load_bot_channels(config_dir) {
        Ok(channels) => channels,
        Err(error) => {
            crate::logging::warn(
                "bots",
                &format!("加载 Bot 渠道配置失败，暂按空列表展示：{}", error.message),
            );
            Vec::new()
        }
    }
}

/// 校验并原子保存 `<config_dir>/bot-channels.json`（Unix 下临时文件创建即设为 `0600`）。
pub fn save_bot_channels(config_dir: &Path, channels: &[BotChannelConfig]) -> Result<(), BotError> {
    let normalized = validate_channel_list(channels)?;
    let store = BotChannelsStoreFile {
        version: BOT_CHANNELS_SCHEMA_VERSION,
        channels: normalized,
    };
    let body = format!(
        "{}\n",
        serde_json::to_string_pretty(&store).map_err(|error| {
            BotError::new(
                BotErrorKind::StorageError,
                format!("序列化 Bot 渠道配置失败：{error}"),
            )
        })?
    );
    write_atomic_private(&bot_channels_path(config_dir), body.as_bytes(), "bots")
}

fn validate_channel_list(channels: &[BotChannelConfig]) -> Result<Vec<BotChannelConfig>, BotError> {
    if channels.len() > MAX_BOT_CHANNELS {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("Bot 渠道数量超过上限（{MAX_BOT_CHANNELS}）"),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut normalized = Vec::with_capacity(channels.len());
    for channel in channels {
        let item = channel.normalized();
        item.validate()?;
        if !seen.insert(item.id.clone()) {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                format!("存在重复的 Bot 渠道 ID：{}", item.id),
            ));
        }
        normalized.push(item);
    }
    Ok(normalized)
}

/// 原子写入敏感配置文件：Unix 下以 `0600` 直接创建临时文件并 `sync_all` 后再 `rename`。
pub(crate) fn write_atomic_private(target: &Path, bytes: &[u8], tag: &str) -> Result<(), BotError> {
    let Some(parent) = target.parent() else {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("{tag} 目标路径缺少父目录"),
        ));
    };
    fs::create_dir_all(parent).map_err(|error| {
        BotError::new(
            BotErrorKind::StorageError,
            format!("创建 {tag} 目录失败：{error}"),
        )
    })?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp = parent.join(format!("{file_name}.{}.{stamp}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(BotError::new(
            BotErrorKind::StorageError,
            format!("写入 {tag} 临时文件失败：{error}"),
        ));
    }
    fs::rename(&tmp, target).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        BotError::new(
            BotErrorKind::StorageError,
            format!("原子提交 {tag} 配置失败：{error}"),
        )
    })
}

/// 校验 Unix 秒级时间戳是否位于 `[now - window, now + window]` 内（`i128` 防溢出）。
pub fn is_timestamp_within_window(timestamp_secs: i64, now_secs: i64, window_secs: i64) -> bool {
    if timestamp_secs <= 0 || window_secs < 0 {
        return false;
    }
    let diff = (i128::from(now_secs) - i128::from(timestamp_secs)).abs();
    diff <= i128::from(window_secs)
}

fn check_replay_window(timestamp_raw: &str, now_secs: i64) -> Result<i64, BotError> {
    let trimmed = timestamp_raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "签名时间戳格式非法",
        ));
    }
    let ts: i64 = trimmed
        .parse()
        .map_err(|_| BotError::new(BotErrorKind::InvalidSignature, "签名时间戳超出范围"))?;
    if !is_timestamp_within_window(ts, now_secs, BOT_SIGNATURE_REPLAY_WINDOW_SECS) {
        return Err(BotError::new(
            BotErrorKind::ReplayRejected,
            "请求时间戳超出 5 分钟防重放窗口",
        ));
    }
    Ok(ts)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hex_decode_32(raw: &str) -> Option<[u8; 32]> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in raw.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[idx] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

fn decode_signature_digest(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("sha256=")
        .or_else(|| trimmed.strip_prefix("SHA256="))
        .or_else(|| trimmed.strip_prefix("v1="))
        .unwrap_or(trimmed);
    if let Some(hex_bytes) = hex_decode_32(stripped) {
        return Some(hex_bytes);
    }
    let decoded = BASE64_STANDARD.decode(stripped.as_bytes()).ok()?;
    if decoded.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&decoded);
    Some(out)
}

pub fn compute_hmac_sha256(key_bytes: &[u8], message: &[u8]) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key_bytes);
    let tag = hmac::sign(&key, message);
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

pub fn verify_hmac_sha256_constant_time(
    key_bytes: &[u8],
    message: &[u8],
    expected_mac: &[u8],
) -> bool {
    if key_bytes.is_empty() || expected_mac.len() != 32 {
        return false;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, key_bytes);
    hmac::verify(&key, message, expected_mac).is_ok()
}

/// 飞书/Lark 入站回调 HMAC-SHA256 签名计算（hex）。
pub fn sign_feishu_request(secret: &str, timestamp: &str, nonce: &str, body: &[u8]) -> String {
    let mut msg = Vec::with_capacity(timestamp.len() + nonce.len() + body.len() + 2);
    msg.extend_from_slice(timestamp.trim().as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(nonce.trim().as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(body);
    hex_encode(&compute_hmac_sha256(secret.as_bytes(), &msg))
}

/// 飞书/Lark 入站签名校验（5 分钟防重放窗口 + HMAC-SHA256 常量时间比较，兼容 hex/base64）。
pub fn verify_feishu_signature(
    secret: &str,
    timestamp: &str,
    nonce: &str,
    body: &[u8],
    provided_signature: &str,
    now_secs: i64,
) -> Result<(), BotError> {
    if secret.trim().is_empty() {
        return Err(BotError::new(
            BotErrorKind::MissingCredential,
            "飞书/Lark 签名密钥为空",
        ));
    }
    let ts = check_replay_window(timestamp, now_secs)?;
    let Some(sig_bytes) = decode_signature_digest(provided_signature) else {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "飞书/Lark 签名格式非法",
        ));
    };
    let ts_text = ts.to_string();
    let mut msg = Vec::with_capacity(ts_text.len() + nonce.len() + body.len() + 2);
    msg.extend_from_slice(ts_text.as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(nonce.trim().as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(body);
    if !verify_hmac_sha256_constant_time(secret.as_bytes(), &msg, &sig_bytes) {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "飞书/Lark 签名校验失败",
        ));
    }
    Ok(())
}

/// 飞书自定义群机器人 Webhook 官方签名：`Base64(HMAC-SHA256(key="{timestamp}\n{secret}", msg=""))`。
pub fn sign_feishu_bot_timestamp(secret: &str, timestamp: &str) -> String {
    let string_to_sign = format!("{}\n{}", timestamp.trim(), secret);
    let mac = compute_hmac_sha256(string_to_sign.as_bytes(), b"");
    BASE64_STANDARD.encode(mac)
}

pub fn verify_feishu_bot_timestamp_signature(
    secret: &str,
    timestamp: &str,
    provided_sign_b64: &str,
    now_secs: i64,
) -> Result<(), BotError> {
    if secret.trim().is_empty() {
        return Err(BotError::new(
            BotErrorKind::MissingCredential,
            "飞书机器人签名密钥为空",
        ));
    }
    let ts = check_replay_window(timestamp, now_secs)?;
    let Some(sig_bytes) = decode_signature_digest(provided_sign_b64) else {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "飞书机器人签名格式非法",
        ));
    };
    let string_to_sign = format!("{ts}\n{secret}");
    if !verify_hmac_sha256_constant_time(string_to_sign.as_bytes(), b"", &sig_bytes) {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "飞书机器人签名校验失败",
        ));
    }
    Ok(())
}

/// Telegram `X-Telegram-Bot-Api-Secret-Token` 常量时间校验。
/// 先做 SHA-256 等长归一化再调用 `ring::hmac::verify`，防止长度侧信道。
pub fn verify_telegram_secret_token(expected: &str, provided: &str) -> Result<(), BotError> {
    let expected = expected.trim();
    let provided = provided.trim();
    if expected.is_empty() {
        return Err(BotError::new(
            BotErrorKind::MissingCredential,
            "Telegram Secret Token 未配置",
        ));
    }
    if provided.is_empty() {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "缺少 X-Telegram-Bot-Api-Secret-Token",
        ));
    }
    // 使用域分离密钥对 SHA-256 摘要做 HMAC 并经 `ring::hmac::verify` 常量时间比对，
    // 既消除长度侧信道，也避免使用已弃用的 `ring::constant_time` 内部模块。
    let expected_digest = digest::digest(&digest::SHA256, expected.as_bytes());
    let provided_digest = digest::digest(&digest::SHA256, provided.as_bytes());
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"nibi-telegram-secret-token-v1");
    let expected_tag = hmac::sign(&key, expected_digest.as_ref());
    hmac::verify(&key, provided_digest.as_ref(), expected_tag.as_ref()).map_err(|_| {
        BotError::new(
            BotErrorKind::InvalidSignature,
            "Telegram Secret Token 不匹配",
        )
    })
}

/// 企业微信 WeCom 回调 HMAC-SHA256 签名（hex）。
pub fn sign_wecom_hmac(secret: &str, timestamp: &str, nonce: &str, body: &[u8]) -> String {
    sign_feishu_request(secret, timestamp, nonce, body)
}

pub fn verify_wecom_hmac_signature(
    secret: &str,
    timestamp: &str,
    nonce: &str,
    body: &[u8],
    provided_signature: &str,
    now_secs: i64,
) -> Result<(), BotError> {
    if secret.trim().is_empty() {
        return Err(BotError::new(
            BotErrorKind::MissingCredential,
            "企业微信签名密钥为空",
        ));
    }
    let ts = check_replay_window(timestamp, now_secs)?;
    let Some(sig_bytes) = decode_signature_digest(provided_signature) else {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "企业微信签名格式非法",
        ));
    };
    let ts_text = ts.to_string();
    let mut msg = Vec::with_capacity(ts_text.len() + nonce.len() + body.len() + 2);
    msg.extend_from_slice(ts_text.as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(nonce.trim().as_bytes());
    msg.push(b'\n');
    msg.extend_from_slice(body);
    if !verify_hmac_sha256_constant_time(secret.as_bytes(), &msg, &sig_bytes) {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "企业微信签名校验失败",
        ));
    }
    Ok(())
}

/// 通用 Webhook HMAC-SHA256 签名（格式：`sha256=<hex>`，签名原文 `{timestamp}.{body}`）。
pub fn sign_webhook_hmac(secret: &str, timestamp: &str, body: &[u8]) -> String {
    let mut msg = Vec::with_capacity(timestamp.len() + body.len() + 1);
    msg.extend_from_slice(timestamp.trim().as_bytes());
    msg.push(b'.');
    msg.extend_from_slice(body);
    format!(
        "sha256={}",
        hex_encode(&compute_hmac_sha256(secret.as_bytes(), &msg))
    )
}

/// 通用 Webhook HMAC-SHA256 校验；传入 `timestamp` 时强制校验 5 分钟防重放窗口。
pub fn verify_webhook_hmac_signature(
    secret: &str,
    timestamp: Option<&str>,
    body: &[u8],
    provided_signature: &str,
    now_secs: i64,
) -> Result<(), BotError> {
    if secret.trim().is_empty() {
        return Err(BotError::new(
            BotErrorKind::MissingCredential,
            "Webhook 签名密钥为空",
        ));
    }
    let Some(sig_bytes) = decode_signature_digest(provided_signature) else {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "Webhook 签名格式非法",
        ));
    };
    let message: Vec<u8> = match timestamp {
        Some(ts_raw) => {
            let ts = check_replay_window(ts_raw, now_secs)?;
            let ts_text = ts.to_string();
            let mut buf = Vec::with_capacity(ts_text.len() + body.len() + 1);
            buf.extend_from_slice(ts_text.as_bytes());
            buf.push(b'.');
            buf.extend_from_slice(body);
            buf
        }
        None => body.to_vec(),
    };
    if !verify_hmac_sha256_constant_time(secret.as_bytes(), &message, &sig_bytes) {
        return Err(BotError::new(
            BotErrorKind::InvalidSignature,
            "Webhook 签名校验失败",
        ));
    }
    Ok(())
}

fn find_unique_header<'a>(
    headers: &'a [(String, String)],
    target: &str,
) -> Result<Option<&'a str>, BotError> {
    let mut found: Option<&'a str> = None;
    for (key, value) in headers {
        if key.eq_ignore_ascii_case(target) {
            if found.is_some() {
                return Err(BotError::new(
                    BotErrorKind::InvalidSignature,
                    format!("请求包含重复的安全头：{target}"),
                ));
            }
            found = Some(value.as_str());
        }
    }
    Ok(found)
}

/// 统一入站签名分发：缺少或重复必需安全头时严格 fail-closed。
pub fn verify_inbound_signature(
    kind: BotChannelKind,
    secret: &str,
    headers: &[(String, String)],
    body: &[u8],
    now_secs: i64,
) -> Result<(), BotError> {
    match kind {
        BotChannelKind::FeishuLark => {
            let ts = find_unique_header(headers, "x-lark-request-timestamp")?.ok_or_else(|| {
                BotError::new(
                    BotErrorKind::InvalidSignature,
                    "缺少 X-Lark-Request-Timestamp",
                )
            })?;
            let nonce = find_unique_header(headers, "x-lark-request-nonce")?.unwrap_or("");
            let sig = find_unique_header(headers, "x-lark-signature")?.ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidSignature, "缺少 X-Lark-Signature")
            })?;
            verify_feishu_signature(secret, ts, nonce, body, sig, now_secs)
        }
        BotChannelKind::Telegram => {
            let token =
                find_unique_header(headers, "x-telegram-bot-api-secret-token")?.unwrap_or("");
            verify_telegram_secret_token(secret, token)
        }
        BotChannelKind::WeCom => {
            let ts = find_unique_header(headers, "x-wecom-timestamp")?.ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidSignature, "缺少 X-WeCom-Timestamp")
            })?;
            let nonce = find_unique_header(headers, "x-wecom-nonce")?.unwrap_or("");
            let sig = find_unique_header(headers, "x-wecom-signature")?.ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidSignature, "缺少 X-WeCom-Signature")
            })?;
            verify_wecom_hmac_signature(secret, ts, nonce, body, sig, now_secs)
        }
        BotChannelKind::Webhook => {
            let ts = find_unique_header(headers, "x-nibi-timestamp")?.ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidSignature, "缺少 X-Nibi-Timestamp")
            })?;
            let sig = find_unique_header(headers, "x-nibi-signature")?.ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidSignature, "缺少 X-Nibi-Signature")
            })?;
            verify_webhook_hmac_signature(secret, Some(ts), body, sig, now_secs)
        }
    }
}

/// 按 UTF-8 字符边界安全截断文本，超出时保留末尾省略号 `…`。
pub fn truncate_utf8_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// 按 UTF-8 字节上限安全截断文本，保证不会切碎多字节字符且结果字节数 `<= max_bytes`。
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    const ELLIPSIS: &str = "…";
    if max_bytes < ELLIPSIS.len() {
        let mut end = 0;
        for (idx, ch) in text.char_indices() {
            let next = idx + ch.len_utf8();
            if next > max_bytes {
                break;
            }
            end = next;
        }
        return text[..end].to_owned();
    }
    let limit = max_bytes - ELLIPSIS.len();
    let mut end = 0;
    for (idx, ch) in text.char_indices() {
        let next = idx + ch.len_utf8();
        if next > limit {
            break;
        }
        end = next;
    }
    let mut out = String::with_capacity(end + ELLIPSIS.len());
    out.push_str(&text[..end]);
    out.push_str(ELLIPSIS);
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMention {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTopicTarget {
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    #[serde(default)]
    pub reply_in_thread: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotOutboundCard {
    pub title: String,
    pub body: String,
    pub status: Option<String>,
    pub mentions: Vec<BotMention>,
    pub topic: BotTopicTarget,
    pub link_profile: &'static str,
    pub idempotency_key: Option<String>,
}

impl BotOutboundCard {
    pub fn new(title: impl Into<String>, body: impl Into<String>, topic: BotTopicTarget) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            status: None,
            mentions: Vec::new(),
            topic,
            link_profile: BOT_LINK_PROFILE,
            idempotency_key: None,
        }
    }
}

fn is_valid_feishu_open_id(value: &str) -> bool {
    value.strip_prefix("ou_").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn escape_mention_label(raw: &str) -> String {
    raw.replace(['<', '>', '\r', '\n'], " ").trim().to_owned()
}

fn format_feishu_mentions(mentions: &[BotMention]) -> String {
    let mut parts = Vec::with_capacity(mentions.len());
    for mention in mentions {
        let name = escape_mention_label(&mention.name);
        if let Some(id) = mention.user_id.as_deref()
            && is_valid_feishu_open_id(id)
        {
            parts.push(format!("<at id={id}></at>"));
        } else if !name.is_empty() {
            parts.push(format!("@{name}"));
        }
    }
    parts.join(" ")
}

fn format_plain_mentions(mentions: &[BotMention]) -> String {
    let mut parts = Vec::with_capacity(mentions.len());
    for mention in mentions {
        let name = escape_mention_label(&mention.name);
        if !name.is_empty() {
            parts.push(format!("@{name}"));
        }
    }
    parts.join(" ")
}

fn format_wecom_mentions(mentions: &[BotMention]) -> String {
    let mut parts = Vec::with_capacity(mentions.len());
    for mention in mentions {
        if let Some(id) = mention.user_id.as_deref().map(str::trim).filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        }) {
            parts.push(format!("<@{id}>"));
        } else {
            let name = escape_mention_label(&mention.name);
            if !name.is_empty() {
                parts.push(format!("@{name}"));
            }
        }
    }
    parts.join(" ")
}

/// 构造飞书/Lark Card JSON 2.0 载荷。
pub fn format_feishu_card_payload(card: &BotOutboundCard) -> Value {
    let template = match card.status.as_deref() {
        Some("completed" | "success") => "green",
        Some("failed" | "error") => "red",
        Some("running") => "blue",
        _ => "grey",
    };
    let title = truncate_utf8_chars(card.title.trim(), 120);
    let mention_prefix = format_feishu_mentions(&card.mentions);
    let raw_content = if mention_prefix.is_empty() {
        card.body.trim().to_owned()
    } else if card.body.trim().is_empty() {
        mention_prefix
    } else {
        format!("{mention_prefix}\n{}", card.body.trim())
    };
    let content = truncate_utf8_chars(&raw_content, FEISHU_MAX_TEXT_CHARS);
    json!({
        "schema": "2.0",
        "header": {
            "template": template,
            "title": {
                "tag": "plain_text",
                "content": title,
            }
        },
        "body": {
            "elements": [
                {
                    "tag": "markdown",
                    "content": content,
                }
            ]
        }
    })
}

/// 构造飞书/Lark OpenAPI `im/v1/messages`（或 `/reply`）请求体。
pub fn format_feishu_send_envelope(card: &BotOutboundCard) -> Value {
    let card_json = format_feishu_card_payload(card);
    let mut map = Map::new();
    if card.topic.reply_to_message_id.is_none() {
        map.insert("receive_id".to_owned(), json!(card.topic.chat_id));
    }
    if card.topic.reply_in_thread || card.topic.thread_id.is_some() {
        map.insert("reply_in_thread".to_owned(), json!(true));
    }
    if let Some(key) = card
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("uuid".to_owned(), json!(truncate_utf8_chars(key, 50)));
    }
    map.insert("msg_type".to_owned(), json!("interactive"));
    map.insert("content".to_owned(), json!(card_json.to_string()));
    Value::Object(map)
}

/// 构造 Telegram `sendMessage` 请求体（透传 `message_thread_id` 与 `reply_to_message_id`）。
pub fn format_telegram_payload(card: &BotOutboundCard) -> Value {
    let mention_prefix = format_plain_mentions(&card.mentions);
    let mut sections = Vec::new();
    if !mention_prefix.is_empty() {
        sections.push(mention_prefix);
    }
    if !card.title.trim().is_empty() {
        sections.push(card.title.trim().to_owned());
    }
    if !card.body.trim().is_empty() {
        sections.push(card.body.trim().to_owned());
    }
    let text = truncate_utf8_chars(&sections.join("\n"), TELEGRAM_MAX_TEXT_CHARS);
    let mut map = Map::new();
    map.insert("chat_id".to_owned(), json!(card.topic.chat_id));
    map.insert("text".to_owned(), json!(text));
    if let Some(thread_id) = card
        .topic
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(num) = thread_id.parse::<i64>() {
            map.insert("message_thread_id".to_owned(), json!(num));
        } else {
            map.insert("message_thread_id".to_owned(), json!(thread_id));
        }
    }
    if let Some(reply_id) = card
        .topic
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(num) = reply_id.parse::<i64>() {
            map.insert("reply_to_message_id".to_owned(), json!(num));
        } else {
            map.insert("reply_to_message_id".to_owned(), json!(reply_id));
        }
    }
    Value::Object(map)
}

/// 构造企业微信 WeCom Webhook markdown 请求体（严格遵守 2048 字节 UTF-8 安全截断）。
pub fn format_wecom_payload(card: &BotOutboundCard) -> Value {
    let mention_prefix = format_wecom_mentions(&card.mentions);
    let mut sections = Vec::new();
    if !card.title.trim().is_empty() {
        sections.push(format!("**{}**", card.title.trim()));
    }
    if !mention_prefix.is_empty() {
        sections.push(mention_prefix);
    }
    if !card.body.trim().is_empty() {
        sections.push(card.body.trim().to_owned());
    }
    let content = truncate_utf8_bytes(&sections.join("\n"), WECOM_MAX_TEXT_BYTES);
    let mut map = Map::new();
    map.insert("msgtype".to_owned(), json!("markdown"));
    map.insert("markdown".to_owned(), json!({ "content": content }));
    if let Some(thread_id) = card
        .topic
        .thread_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("thread_id".to_owned(), json!(thread_id.trim()));
    }
    if let Some(reply_id) = card
        .topic
        .reply_to_message_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("reply_to_message_id".to_owned(), json!(reply_id.trim()));
    }
    Value::Object(map)
}

/// 构造通用 Webhook 请求体（对齐 `webhookProvider.ts` `nibi.bot.message`）。
pub fn format_webhook_payload(bot_id: &str, card: &BotOutboundCard, sent_at_ms: i64) -> Value {
    let mention_prefix = format_plain_mentions(&card.mentions);
    let body = if mention_prefix.is_empty() {
        card.body.trim().to_owned()
    } else if card.body.trim().is_empty() {
        mention_prefix
    } else {
        format!("{mention_prefix}\n{}", card.body.trim())
    };
    let text = truncate_utf8_chars(&body, WEBHOOK_MAX_TEXT_CHARS);
    let mut map = Map::new();
    map.insert("type".to_owned(), json!("nibi.bot.message"));
    map.insert("botId".to_owned(), json!(bot_id));
    map.insert("provider".to_owned(), json!("webhook"));
    map.insert("linkProfile".to_owned(), json!(card.link_profile));
    map.insert(
        "title".to_owned(),
        json!(truncate_utf8_chars(card.title.trim(), 120)),
    );
    map.insert("text".to_owned(), json!(text));
    map.insert("chatId".to_owned(), json!(card.topic.chat_id));
    if let Some(status) = &card.status {
        map.insert("status".to_owned(), json!(status));
    }
    if !card.mentions.is_empty() {
        map.insert("mentions".to_owned(), json!(card.mentions));
    }
    if let Some(thread_id) = &card.topic.thread_id {
        map.insert("thread_id".to_owned(), json!(thread_id));
    }
    if let Some(reply_id) = &card.topic.reply_to_message_id {
        map.insert("reply_to_message_id".to_owned(), json!(reply_id));
    }
    if let Some(key) = &card.idempotency_key {
        map.insert("idempotencyKey".to_owned(), json!(key));
    }
    map.insert("sentAt".to_owned(), json!(sent_at_ms));
    Value::Object(map)
}

/// 按渠道类型统一生成出站消息 JSON 载荷。
pub fn format_card_payload(
    channel: &BotChannelConfig,
    card: &BotOutboundCard,
    sent_at_ms: i64,
) -> Value {
    match channel.kind {
        BotChannelKind::FeishuLark => {
            if channel.webhook_url.is_some() {
                json!({
                    "msg_type": "interactive",
                    "card": format_feishu_card_payload(card),
                })
            } else {
                format_feishu_send_envelope(card)
            }
        }
        BotChannelKind::Telegram => format_telegram_payload(card),
        BotChannelKind::WeCom => format_wecom_payload(card),
        BotChannelKind::Webhook => format_webhook_payload(&channel.id, card, sent_at_ms),
    }
}

/// 与 `automation.rs::validate_bot_delivery_target` 对齐的强类型投递目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotDeliveryTarget {
    pub provider: String,
    pub bot_id: String,
    pub provider_user_id: String,
    pub chat_type: String,
    pub thread_id: Option<String>,
    pub root_message_id: Option<String>,
}

/// 复用 `automation::validate_bot_delivery_target` 解析自动化终态投递目标，避免重复校验逻辑。
pub fn parse_bot_delivery_target(value: &Value) -> Result<BotDeliveryTarget, BotError> {
    validate_bot_delivery_target(value)
        .map_err(|msg| BotError::new(BotErrorKind::InvalidPayload, msg))?;
    let obj = value.as_object().ok_or_else(|| {
        BotError::new(BotErrorKind::InvalidPayload, "botDeliveryTarget 必须是对象")
    })?;
    let read_req = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, format!("缺少 {key}")))
    };
    let read_opt = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    Ok(BotDeliveryTarget {
        provider: read_req("provider")?,
        bot_id: read_req("botId")?,
        provider_user_id: read_req("providerUserId")?,
        chat_type: read_req("chatType")?,
        thread_id: read_opt("threadId"),
        root_message_id: read_opt("rootMessageId"),
    })
}

/// 根据 `botDeliveryTarget` 路由至对应已启用渠道（fail-closed，不做跨协议静默回退）。
pub fn resolve_channel_for_delivery<'a>(
    channels: &'a [BotChannelConfig],
    target: &BotDeliveryTarget,
) -> Result<&'a BotChannelConfig, BotError> {
    let channel = channels
        .iter()
        .find(|item| item.id == target.bot_id)
        .ok_or_else(|| {
            BotError::new(
                BotErrorKind::InvalidConfig,
                format!("未找到自动化投递目标渠道：{}", target.bot_id),
            )
        })?;
    if !channel.enabled {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("自动化投递目标渠道已停用：{}", channel.id),
        ));
    }
    match target.provider.as_str() {
        "feishu"
            if channel.kind == BotChannelKind::FeishuLark
                && channel.region == FeishuRegion::Feishu =>
        {
            Ok(channel)
        }
        "lark"
            if channel.kind == BotChannelKind::FeishuLark
                && channel.region == FeishuRegion::Lark =>
        {
            Ok(channel)
        }
        "weixin" => Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "个人微信 iLink 协议尚未在 GPUI 壳实现，禁止静默回退至企业微信 WeCom",
        )),
        other => Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!(
                "渠道 '{}'（{}）与投递目标 provider '{other}' 不匹配",
                channel.id,
                channel.kind.key()
            ),
        )),
    }
}

/// 为 `automation_scheduler.rs` 终态通知构建卡片载荷。
pub fn build_delivery_card_for_automation_result(
    target: &BotDeliveryTarget,
    title: &str,
    summary: &str,
    succeeded: bool,
    run_id: &str,
) -> BotOutboundCard {
    let topic = BotTopicTarget {
        chat_id: target.provider_user_id.clone(),
        thread_id: target.thread_id.clone(),
        reply_to_message_id: target.root_message_id.clone(),
        reply_in_thread: target.chat_type == "group" && target.thread_id.is_some(),
    };
    let mut card = BotOutboundCard::new(title, summary, topic);
    card.status = Some(if succeeded { "completed" } else { "failed" }.to_owned());
    card.idempotency_key = (!run_id.trim().is_empty()).then(|| run_id.trim().to_owned());
    card
}

/// 供 `reverse.rs` 挂接 `bot/channel/reply` 的强类型请求（对齐 `channel-mention.ts`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelReplyPart {
    Text(String),
    Mention {
        ref_id: String,
    },
    MentionName {
        name: String,
        candidate_ref: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelReplyRequest {
    pub task_id: String,
    pub input_id: String,
    pub authorization_id: Option<String>,
    pub tool_call_id: String,
    pub parts: Vec<ChannelReplyPart>,
}

pub fn parse_channel_reply_request(params: &Value) -> Result<ChannelReplyRequest, BotError> {
    let obj = params
        .as_object()
        .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "params 必须是对象"))?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "taskId" | "inputId" | "authorizationId" | "toolCallId" | "parts"
        ) {
            return Err(BotError::new(
                BotErrorKind::InvalidPayload,
                format!("bot/channel/reply 包含未知字段：{key}"),
            ));
        }
    }
    let req_str = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                BotError::new(
                    BotErrorKind::InvalidPayload,
                    format!("{key} 必须是非空字符串"),
                )
            })
    };
    let task_id = req_str("taskId")?;
    let input_id = req_str("inputId")?;
    let tool_call_id = req_str("toolCallId")?;
    let authorization_id = match obj.get("authorizationId") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(_) => {
            return Err(BotError::new(
                BotErrorKind::InvalidPayload,
                "authorizationId 必须是非空字符串",
            ));
        }
    };
    let raw_parts = obj
        .get("parts")
        .and_then(Value::as_array)
        .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "parts 必须是数组"))?;
    if raw_parts.is_empty() || raw_parts.len() > MAX_CHANNEL_REPLY_PARTS {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            format!("parts 数量必须为 1..={MAX_CHANNEL_REPLY_PARTS}"),
        ));
    }
    let mut parts = Vec::with_capacity(raw_parts.len());
    for part in raw_parts {
        let p = part
            .as_object()
            .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "part 必须是对象"))?;
        match p.get("type").and_then(Value::as_str) {
            Some("text") => {
                reject_extra_keys(p, &["type", "text"], "text part")?;
                let text = p.get("text").and_then(Value::as_str).ok_or_else(|| {
                    BotError::new(BotErrorKind::InvalidPayload, "text 必须是字符串")
                })?;
                if text.chars().count() > MAX_CHANNEL_REPLY_TEXT_CHARS {
                    return Err(BotError::new(
                        BotErrorKind::InvalidPayload,
                        "text part 超出 2000 字符上限",
                    ));
                }
                parts.push(ChannelReplyPart::Text(text.to_owned()));
            }
            Some("mention") => {
                reject_extra_keys(p, &["type", "refId"], "mention part")?;
                let ref_id = p
                    .get("refId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 200)
                    .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "refId 非法"))?;
                parts.push(ChannelReplyPart::Mention {
                    ref_id: ref_id.to_owned(),
                });
            }
            Some("mentionName") => {
                reject_extra_keys(p, &["type", "name", "candidateRef"], "mentionName part")?;
                let name = p
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 200)
                    .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "name 非法"))?;
                let candidate_ref = match p.get("candidateRef") {
                    None => None,
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= 200 => Some(s.clone()),
                    Some(_) => {
                        return Err(BotError::new(
                            BotErrorKind::InvalidPayload,
                            "candidateRef 非法",
                        ));
                    }
                };
                parts.push(ChannelReplyPart::MentionName {
                    name: name.to_owned(),
                    candidate_ref,
                });
            }
            _ => {
                return Err(BotError::new(
                    BotErrorKind::InvalidPayload,
                    "不支持的 channel reply part 类型",
                ));
            }
        }
    }
    Ok(ChannelReplyRequest {
        task_id,
        input_id,
        authorization_id,
        tool_call_id,
        parts,
    })
}

/// 供 `reverse.rs` 挂接 `topic/resource/read` 的强类型请求（保留 `workspaceIdentity` 隔离键）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicResourceReadRequest {
    pub request_id: String,
    pub task_id: String,
    pub input_id: String,
    pub authorization_id: String,
    pub message_id: String,
    pub resource_index: usize,
    pub workspace_path: Option<String>,
    pub workspace_identity: Option<String>,
    pub remote_session_id: Option<String>,
}

/// 解析话题资源工作区隔离键：`workspaceIdentity.trim() || workspacePath`。
pub fn resolve_topic_workspace_key(
    workspace_path: Option<&str>,
    workspace_identity: Option<&str>,
) -> Option<String> {
    let identity = workspace_identity.map(str::trim).filter(|s| !s.is_empty());
    if let Some(id) = identity {
        return Some(id.to_owned());
    }
    workspace_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl TopicResourceReadRequest {
    pub fn workspace_key(&self) -> Option<String> {
        resolve_topic_workspace_key(
            self.workspace_path.as_deref(),
            self.workspace_identity.as_deref(),
        )
    }
}

pub fn parse_topic_resource_read_request(
    params: &Value,
) -> Result<TopicResourceReadRequest, BotError> {
    let obj = params
        .as_object()
        .ok_or_else(|| BotError::new(BotErrorKind::InvalidPayload, "params 必须是对象"))?;
    reject_extra_keys(
        obj,
        &[
            "requestId",
            "taskId",
            "inputId",
            "authorizationId",
            "messageId",
            "resourceIndex",
            "workspacePath",
            "workspaceIdentity",
            "remoteSessionId",
        ],
        "topic/resource/read",
    )?;
    let req_str = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                BotError::new(
                    BotErrorKind::InvalidPayload,
                    format!("{key} 必须是非空字符串"),
                )
            })
    };
    let opt_str = |key: &str| match obj.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(BotError::new(
            BotErrorKind::InvalidPayload,
            format!("{key} 必须是字符串"),
        )),
    };
    let resource_index = match obj.get("resourceIndex") {
        None => 0usize,
        Some(val) => {
            let idx = val.as_u64().ok_or_else(|| {
                BotError::new(BotErrorKind::InvalidPayload, "resourceIndex 必须是非负整数")
            })?;
            usize::try_from(idx)
                .map_err(|_| BotError::new(BotErrorKind::InvalidPayload, "resourceIndex 越界"))?
        }
    };
    Ok(TopicResourceReadRequest {
        request_id: req_str("requestId")?,
        task_id: req_str("taskId")?,
        input_id: req_str("inputId")?,
        authorization_id: req_str("authorizationId")?,
        message_id: req_str("messageId")?,
        resource_index,
        workspace_path: opt_str("workspacePath")?,
        workspace_identity: opt_str("workspaceIdentity")?,
        remote_session_id: opt_str("remoteSessionId")?,
    })
}

fn reject_extra_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    label: &str,
) -> Result<(), BotError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(BotError::new(
                BotErrorKind::InvalidPayload,
                format!("{label} 包含未知字段：{key}"),
            ));
        }
    }
    Ok(())
}

fn resolve_feishu_receive_id_type(receive_id: &str) -> &'static str {
    if receive_id.starts_with("oc_") {
        "chat_id"
    } else if receive_id.starts_with("on_") {
        "union_id"
    } else {
        "open_id"
    }
}

fn is_safe_path_segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !value.contains("..")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotDeliveryOutcome {
    pub status: u16,
    pub provider_message_id: Option<String>,
    pub link_profile: &'static str,
}

/// 基于 `crate::http::HttpTransport` 的出站投递客户端（零新增 HTTP crate）。
pub struct BotDeliveryClient<'a> {
    transport: &'a dyn HttpTransport,
    timeout_secs: u64,
}

impl<'a> BotDeliveryClient<'a> {
    pub fn new(transport: &'a dyn HttpTransport) -> Self {
        Self {
            transport,
            timeout_secs: DEFAULT_BOT_HTTP_TIMEOUT_SECS,
        }
    }

    pub fn with_timeout(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs.clamp(1, 30);
        self
    }

    pub fn deliver_card(
        &self,
        channel: &BotChannelConfig,
        secret: Option<&str>,
        card: &BotOutboundCard,
        now_ms: i64,
    ) -> Result<BotDeliveryOutcome, BotError> {
        let cfg = channel.normalized();
        cfg.validate()?;
        if !cfg.enabled {
            return Err(BotError::new(
                BotErrorKind::InvalidConfig,
                format!("渠道 '{}' 已停用，拒绝投递", cfg.id),
            ));
        }
        let secret_trimmed = secret.map(str::trim).filter(|s| !s.is_empty());
        let now_secs = (now_ms / 1000).max(0).to_string();
        let request = self.build_request(&cfg, secret_trimmed, card, now_ms, &now_secs)?;
        let response = self
            .transport
            .execute_no_redirect(&request)
            .map_err(|err| {
                BotError::new(
                    BotErrorKind::DeliveryFailed,
                    format!(
                        "Bot 渠道 '{}'（{}）投递失败：{}",
                        cfg.id,
                        cfg.kind.key(),
                        redact_bot_error_text(&err, secret_trimmed, cfg.webhook_url.as_deref())
                    ),
                )
            })?;
        if !(200..300).contains(&response.status) {
            return Err(BotError::new(
                BotErrorKind::DeliveryFailed,
                format!(
                    "Bot 渠道 '{}'（{}）返回 HTTP {}",
                    cfg.id,
                    cfg.kind.key(),
                    response.status
                ),
            ));
        }
        let provider_message_id = parse_provider_delivery_response(cfg.kind, &response.body)?;
        Ok(BotDeliveryOutcome {
            status: response.status,
            provider_message_id,
            link_profile: BOT_LINK_PROFILE,
        })
    }

    pub fn send_test_message(
        &self,
        channel: &BotChannelConfig,
        secret: Option<&str>,
        now_ms: i64,
    ) -> Result<BotDeliveryOutcome, BotError> {
        let chat_id = channel
            .default_chat_id
            .clone()
            .unwrap_or_else(|| "test".to_owned());
        let topic = BotTopicTarget {
            chat_id,
            thread_id: None,
            reply_to_message_id: None,
            reply_in_thread: false,
        };
        let mut card = BotOutboundCard::new(
            "NIBI 渠道连通性测试",
            format!(
                "来自渠道 {}（{}）的测试消息。",
                channel.name,
                channel.kind.key()
            ),
            topic,
        );
        card.status = Some("completed".to_owned());
        card.idempotency_key = Some(format!("test-{}-{now_ms}", channel.id));
        self.deliver_card(channel, secret, &card, now_ms)
    }

    fn build_request(
        &self,
        cfg: &BotChannelConfig,
        secret: Option<&str>,
        card: &BotOutboundCard,
        now_ms: i64,
        now_secs: &str,
    ) -> Result<HttpRequest, BotError> {
        match cfg.kind {
            BotChannelKind::FeishuLark => {
                if let Some(raw_url) = &cfg.webhook_url {
                    let url = validate_webhook_url(raw_url, cfg.allow_loopback_http)?;
                    let mut payload = format_card_payload(cfg, card, now_ms);
                    if let (Some(sec), Some(obj)) = (secret, payload.as_object_mut()) {
                        obj.insert("timestamp".to_owned(), json!(now_secs));
                        obj.insert(
                            "sign".to_owned(),
                            json!(sign_feishu_bot_timestamp(sec, now_secs)),
                        );
                    }
                    Ok(
                        HttpRequest::post_json(url.to_string(), &payload)
                            .timeout(self.timeout_secs),
                    )
                } else {
                    let token = secret.ok_or_else(|| {
                        BotError::new(
                            BotErrorKind::MissingCredential,
                            "飞书/Lark OpenAPI 投递缺少访问令牌",
                        )
                    })?;
                    let base = cfg.region.api_base_url();
                    let url = if let Some(reply_id) = card.topic.reply_to_message_id.as_deref() {
                        if !is_safe_path_segment(reply_id) {
                            return Err(BotError::new(
                                BotErrorKind::InvalidPayload,
                                "reply_to_message_id 包含非法路径字符",
                            ));
                        }
                        format!("{base}/open-apis/im/v1/messages/{reply_id}/reply")
                    } else {
                        let id_type = resolve_feishu_receive_id_type(&card.topic.chat_id);
                        format!("{base}/open-apis/im/v1/messages?receive_id_type={id_type}")
                    };
                    let payload = format_feishu_send_envelope(card);
                    Ok(HttpRequest::post_json(url, &payload)
                        .header("Authorization", format!("Bearer {token}"))
                        .timeout(self.timeout_secs))
                }
            }
            BotChannelKind::Telegram => {
                let token = secret.ok_or_else(|| {
                    BotError::new(
                        BotErrorKind::MissingCredential,
                        "Telegram 投递缺少 Bot Token",
                    )
                })?;
                if !token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
                {
                    return Err(BotError::new(
                        BotErrorKind::InvalidConfig,
                        "Telegram Bot Token 格式非法",
                    ));
                }
                let url = format!("{DEFAULT_TELEGRAM_API_BASE}/bot{token}/sendMessage");
                let payload = format_telegram_payload(card);
                Ok(HttpRequest::post_json(url, &payload).timeout(self.timeout_secs))
            }
            BotChannelKind::WeCom => {
                let raw_url = cfg.webhook_url.as_deref().ok_or_else(|| {
                    BotError::new(BotErrorKind::InvalidConfig, "企业微信缺少 webhookUrl")
                })?;
                let url = validate_webhook_url(raw_url, cfg.allow_loopback_http)?;
                let payload = format_wecom_payload(card);
                Ok(HttpRequest::post_json(url.to_string(), &payload).timeout(self.timeout_secs))
            }
            BotChannelKind::Webhook => {
                let raw_url = cfg.webhook_url.as_deref().ok_or_else(|| {
                    BotError::new(BotErrorKind::InvalidConfig, "Webhook 缺少 webhookUrl")
                })?;
                let url = validate_webhook_url(raw_url, cfg.allow_loopback_http)?;
                let payload = format_webhook_payload(&cfg.id, card, now_ms);
                let body_bytes = serde_json::to_vec(&payload).map_err(|error| {
                    BotError::new(
                        BotErrorKind::InvalidPayload,
                        format!("序列化 Webhook 载荷失败：{error}"),
                    )
                })?;
                // 直接以已签名的 body_bytes 构造请求体，防止未来开启 preserve_order 等特性时
                // 签名字节与实际发送字节不一致；保留 header_name 兼容 webhookProvider.ts:189,222。
                let mut request = HttpRequest {
                    method: "POST".to_owned(),
                    url: url.to_string(),
                    headers: vec![
                        ("Content-Type".to_owned(), "application/json".to_owned()),
                        (
                            "X-Nibi-Link-Profile".to_owned(),
                            BOT_LINK_PROFILE.to_owned(),
                        ),
                    ],
                    body: Some(body_bytes.clone()),
                    multipart: Vec::new(),
                    timeout_secs: self.timeout_secs,
                };
                if let Some(sec) = secret {
                    let header_name = cfg
                        .auth_header_name
                        .as_deref()
                        .unwrap_or(DEFAULT_WEBHOOK_AUTH_HEADER);
                    request = request
                        .header(header_name, sec)
                        .header("X-Nibi-Timestamp", now_secs)
                        .header(
                            "X-Nibi-Signature",
                            sign_webhook_hmac(sec, now_secs, &body_bytes),
                        );
                }
                Ok(request)
            }
        }
    }
}

fn parse_provider_delivery_response(
    kind: BotChannelKind,
    body: &[u8],
) -> Result<Option<String>, BotError> {
    if body.is_empty() {
        return Ok(None);
    }
    let Ok(val) = serde_json::from_slice::<Value>(body) else {
        return match kind {
            BotChannelKind::Webhook => Ok(None),
            _ => Err(BotError::new(
                BotErrorKind::DeliveryFailed,
                "Bot 渠道响应不是合法 JSON",
            )),
        };
    };
    match kind {
        BotChannelKind::FeishuLark => {
            if let Some(code) = val.get("code").and_then(Value::as_i64)
                && code != 0
            {
                return Err(BotError::new(
                    BotErrorKind::DeliveryFailed,
                    format!("飞书/Lark 返回业务错误码 {code}"),
                ));
            }
            Ok(val
                .get("data")
                .and_then(|d| d.get("message_id"))
                .and_then(Value::as_str)
                .map(str::to_owned))
        }
        BotChannelKind::Telegram => {
            if val.get("ok").and_then(Value::as_bool) != Some(true) {
                let code = val.get("error_code").and_then(Value::as_i64).unwrap_or(-1);
                return Err(BotError::new(
                    BotErrorKind::DeliveryFailed,
                    format!("Telegram 返回业务错误码 {code}"),
                ));
            }
            Ok(val
                .get("result")
                .and_then(|r| r.get("message_id"))
                .and_then(|id| {
                    id.as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| id.as_str().map(str::to_owned))
                }))
        }
        BotChannelKind::WeCom => {
            if let Some(code) = val.get("errcode").and_then(Value::as_i64)
                && code != 0
            {
                return Err(BotError::new(
                    BotErrorKind::DeliveryFailed,
                    format!("企业微信返回业务错误码 {code}"),
                ));
            }
            Ok(None)
        }
        BotChannelKind::Webhook => Ok(val
            .get("messageId")
            .or_else(|| val.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)),
    }
}

/// 凭据解析器：按 `credentialRef` / `signingSecretRef` 返回运行期明文凭据（不落盘、不写日志）。
pub type BotCredentialResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn bot_credential_ref_to_env_key(cred_ref: &str) -> Option<String> {
    let trimmed = cred_ref.trim();
    if !trimmed.starts_with("bot:") {
        return None;
    }
    let mut normalized = String::with_capacity(trimmed.len() + 5);
    normalized.push_str("NIBI_");
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch.to_ascii_uppercase());
        } else if matches!(ch, ':' | '-' | '_' | '.') {
            normalized.push('_');
        } else {
            return None;
        }
    }
    Some(normalized)
}

/// 默认凭据解析器：优先读取 `credentials.json`（AES-GCM 解密），仅对 `bot:` 引用键回退 `NIBI_BOT_*` 环境变量。
pub fn default_bot_credential_resolver() -> BotCredentialResolver {
    Arc::new(|cred_ref: &str| {
        let key = cred_ref.trim();
        if key.is_empty() {
            return None;
        }
        if let Ok(Some(value)) = crate::credentials::load_credential(key)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
        let env_key = bot_credential_ref_to_env_key(key)?;
        std::env::var(env_key)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

/// 按 `bot/channel/reply` 绑定目标匹配已启用渠道（支持全四类协议，严格 fail-closed，禁止跨协议静默回退）。
pub fn resolve_channel_for_reply<'a>(
    channels: &'a [BotChannelConfig],
    target: &BotDeliveryTarget,
) -> Result<&'a BotChannelConfig, BotError> {
    let channel = channels
        .iter()
        .find(|item| item.id == target.bot_id)
        .ok_or_else(|| {
            BotError::new(
                BotErrorKind::InvalidConfig,
                format!("未找到回复目标渠道：{}", target.bot_id),
            )
        })?;
    if !channel.enabled {
        return Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!("回复目标渠道已停用：{}", channel.id),
        ));
    }
    let provider = target.provider.trim().to_ascii_lowercase();
    match provider.as_str() {
        "feishu"
            if channel.kind == BotChannelKind::FeishuLark
                && channel.region == FeishuRegion::Feishu =>
        {
            Ok(channel)
        }
        "lark"
            if channel.kind == BotChannelKind::FeishuLark
                && channel.region == FeishuRegion::Lark =>
        {
            Ok(channel)
        }
        "telegram" if channel.kind == BotChannelKind::Telegram => Ok(channel),
        "wecom" if channel.kind == BotChannelKind::WeCom => Ok(channel),
        "webhook" if channel.kind == BotChannelKind::Webhook => Ok(channel),
        "weixin" => Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "个人微信 iLink 协议尚未在 GPUI 壳实现，禁止静默回退至企业微信 WeCom",
        )),
        other => Err(BotError::new(
            BotErrorKind::InvalidConfig,
            format!(
                "渠道 '{}'（{}）与回复目标 provider '{other}' 不匹配",
                channel.id,
                channel.kind.key()
            ),
        )),
    }
}

fn resolve_channel_secret(
    channel: &BotChannelConfig,
    credential_resolver: &BotCredentialResolver,
) -> Result<Option<String>, BotError> {
    let load_required = |ref_key: &str, label: &str| -> Result<String, BotError> {
        credential_resolver(ref_key)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                BotError::new(
                    BotErrorKind::MissingCredential,
                    format!("渠道 '{}' 缺少{label}（ref={ref_key}）", channel.id),
                )
            })
    };
    match channel.kind {
        BotChannelKind::FeishuLark => {
            if channel.webhook_url.is_some() {
                if let Some(secret_ref) = channel.signing_secret_ref.as_deref() {
                    load_required(secret_ref, "签名密钥").map(Some)
                } else {
                    Ok(None)
                }
            } else {
                let cred_ref = channel.credential_ref.as_deref().ok_or_else(|| {
                    BotError::new(
                        BotErrorKind::MissingCredential,
                        format!("渠道 '{}' 未配置 credentialRef", channel.id),
                    )
                })?;
                load_required(cred_ref, "访问令牌").map(Some)
            }
        }
        BotChannelKind::Telegram => {
            let cred_ref = channel.credential_ref.as_deref().ok_or_else(|| {
                BotError::new(
                    BotErrorKind::MissingCredential,
                    format!("渠道 '{}' 未配置 credentialRef", channel.id),
                )
            })?;
            load_required(cred_ref, "Bot Token").map(Some)
        }
        BotChannelKind::WeCom => Ok(None),
        BotChannelKind::Webhook => {
            if let Some(secret_ref) = channel.signing_secret_ref.as_deref() {
                load_required(secret_ref, "签名密钥").map(Some)
            } else {
                Ok(None)
            }
        }
    }
}

/// 话题资源唯一键，严格按 `(workspace_key, task_id, message_id, resource_index)` 隔离。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TopicResourceKey {
    pub workspace_key: String,
    pub task_id: String,
    pub message_id: String,
    pub resource_index: usize,
}

/// 话题资源条目（内存有界缓存，不接受未校验本地路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicResourceEntry {
    pub reference: String,
    pub file_name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

impl TopicResourceEntry {
    fn accounted_bytes(&self) -> usize {
        self.data
            .len()
            .saturating_add(self.reference.len())
            .saturating_add(self.file_name.len())
            .saturating_add(self.mime.len())
    }
}

fn validate_topic_field(label: &str, value: &str) -> Result<String, BotError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            format!("{label} 不能为空或包含控制字符"),
        ));
    }
    Ok(trimmed.to_owned())
}

fn validate_topic_entry(entry: &TopicResourceEntry) -> Result<TopicResourceEntry, BotError> {
    let reference = validate_topic_field("reference", &entry.reference)?;
    if reference.len() > MAX_TOPIC_REFERENCE_BYTES {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            "topic resource reference 超出长度上限",
        ));
    }
    let lower_ref = reference.to_ascii_lowercase();
    if lower_ref.starts_with("file://")
        || reference.contains('\\')
        || reference.split('/').any(|seg| seg == "..")
    {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            "topic resource reference 包含非法路径或协议",
        ));
    }
    let file_name = validate_topic_field("fileName", &entry.file_name)?;
    if file_name.len() > MAX_TOPIC_FILE_NAME_BYTES
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name == ".."
        || file_name == "."
    {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            "topic resource fileName 非法",
        ));
    }
    let mime = validate_topic_field("mime", &entry.mime)?;
    if mime.len() > MAX_TOPIC_MIME_BYTES {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            "topic resource mime 超出长度上限",
        ));
    }
    Ok(TopicResourceEntry {
        reference,
        file_name,
        mime,
        data: entry.data.clone(),
    })
}

fn validate_topic_key_segment(label: &str, value: &str) -> Result<String, BotError> {
    let cleaned = validate_topic_field(label, value)?;
    if cleaned.contains('\\') || cleaned.split('/').any(|seg| seg == "..") {
        return Err(BotError::new(
            BotErrorKind::InvalidPayload,
            format!("{label} 包含非法路径穿越片段"),
        ));
    }
    Ok(cleaned)
}

fn bounded_map_insert<K: Clone + Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    order: &mut VecDeque<K>,
    max_entries: usize,
    key: K,
    value: V,
) {
    if max_entries == 0 {
        return;
    }
    if map.contains_key(&key) {
        order.retain(|item| item != &key);
    }
    map.insert(key.clone(), value);
    order.push_back(key);
    while map.len() > max_entries {
        if let Some(oldest) = order.pop_front() {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

struct TopicResourceStoreInner {
    max_entries: usize,
    max_total_bytes: usize,
    total_bytes: usize,
    entries: HashMap<TopicResourceKey, TopicResourceEntry>,
    order: VecDeque<TopicResourceKey>,
    pending: HashMap<String, String>,
    pending_order: VecDeque<String>,
    cancelled: HashMap<String, String>,
    cancelled_order: VecDeque<String>,
}

/// 线程安全、有界且严格按 `workspace_key` 隔离的话题资源存储（支持 `topic/resource/cancel`）。
pub struct TopicResourceStore {
    inner: Mutex<TopicResourceStoreInner>,
}

impl Default for TopicResourceStore {
    fn default() -> Self {
        Self::new(
            DEFAULT_TOPIC_STORE_MAX_ENTRIES,
            DEFAULT_TOPIC_STORE_MAX_BYTES,
        )
    }
}

impl TopicResourceStore {
    pub fn new(max_entries: usize, max_total_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(TopicResourceStoreInner {
                max_entries,
                max_total_bytes,
                total_bytes: 0,
                entries: HashMap::new(),
                order: VecDeque::new(),
                pending: HashMap::new(),
                pending_order: VecDeque::new(),
                cancelled: HashMap::new(),
                cancelled_order: VecDeque::new(),
            }),
        }
    }

    pub fn insert(
        &self,
        workspace_path: Option<&str>,
        workspace_identity: Option<&str>,
        task_id: &str,
        message_id: &str,
        resource_index: usize,
        entry: TopicResourceEntry,
    ) -> Result<(), BotError> {
        let workspace_key = resolve_topic_workspace_key(workspace_path, workspace_identity)
            .ok_or_else(|| {
                BotError::new(
                    BotErrorKind::InvalidPayload,
                    "topic resource 缺少 workspaceIdentity 或 workspacePath",
                )
            })?;
        let key = TopicResourceKey {
            workspace_key,
            task_id: validate_topic_key_segment("taskId", task_id)?,
            message_id: validate_topic_key_segment("messageId", message_id)?,
            resource_index,
        };
        let entry = validate_topic_entry(&entry)?;
        let entry_bytes = entry.accounted_bytes();

        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.max_entries == 0 || entry_bytes > guard.max_total_bytes {
            return Err(BotError::new(
                BotErrorKind::InvalidPayload,
                "topic resource 超出缓存容量上限",
            ));
        }
        if let Some(prev) = guard.entries.remove(&key) {
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.accounted_bytes());
            guard.order.retain(|item| item != &key);
        }
        guard.total_bytes = guard.total_bytes.saturating_add(entry_bytes);
        guard.entries.insert(key.clone(), entry);
        guard.order.push_back(key);
        while guard.entries.len() > guard.max_entries || guard.total_bytes > guard.max_total_bytes {
            let Some(oldest_key) = guard.order.pop_front() else {
                break;
            };
            if let Some(removed) = guard.entries.remove(&oldest_key) {
                guard.total_bytes = guard.total_bytes.saturating_sub(removed.accounted_bytes());
            }
        }
        Ok(())
    }

    pub fn register_pending(&self, request_id: &str, task_id: &str) {
        let request_id = request_id.trim();
        let task_id = task_id.trim();
        if request_id.is_empty() || task_id.is_empty() {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let inner = &mut *guard;
        bounded_map_insert(
            &mut inner.pending,
            &mut inner.pending_order,
            DEFAULT_TOPIC_CANCEL_MAX_ENTRIES,
            request_id.to_owned(),
            task_id.to_owned(),
        );
    }

    pub fn cancel(&self, request_id: &str, task_id: Option<&str>) -> bool {
        let request_id = request_id.trim();
        if request_id.is_empty() {
            return false;
        }
        let expected_task = task_id.map(str::trim).filter(|s| !s.is_empty());
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let inner = &mut *guard;
        if let Some(pending_task) = inner.pending.get(request_id).cloned() {
            if let Some(expected) = expected_task
                && pending_task != expected
            {
                return false;
            }
            inner.pending.remove(request_id);
            inner.pending_order.retain(|item| item != request_id);
            bounded_map_insert(
                &mut inner.cancelled,
                &mut inner.cancelled_order,
                DEFAULT_TOPIC_CANCEL_MAX_ENTRIES,
                request_id.to_owned(),
                pending_task,
            );
            return true;
        }
        if let Some(expected) = expected_task {
            bounded_map_insert(
                &mut inner.cancelled,
                &mut inner.cancelled_order,
                DEFAULT_TOPIC_CANCEL_MAX_ENTRIES,
                request_id.to_owned(),
                expected.to_owned(),
            );
        }
        false
    }

    pub fn read_for_request(
        &self,
        req: &TopicResourceReadRequest,
    ) -> Result<(String, TopicResourceEntry), BotError> {
        let workspace_key = req.workspace_key().ok_or_else(|| {
            BotError::new(
                BotErrorKind::InvalidPayload,
                "workspaceIdentity or workspacePath is required",
            )
        })?;
        let task_id = validate_topic_key_segment("taskId", &req.task_id)?;
        let message_id = validate_topic_key_segment("messageId", &req.message_id)?;
        let key = TopicResourceKey {
            workspace_key: workspace_key.clone(),
            task_id,
            message_id,
            resource_index: req.resource_index,
        };
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if guard
            .cancelled
            .get(&req.request_id)
            .is_some_and(|cancelled_task| cancelled_task == &req.task_id)
        {
            return Err(BotError::new(
                BotErrorKind::InvalidPayload,
                "Topic resource read was cancelled",
            ));
        }
        if guard
            .pending
            .get(&req.request_id)
            .is_some_and(|pending_task| pending_task == &req.task_id)
        {
            guard.pending.remove(&req.request_id);
            guard.pending_order.retain(|item| item != &req.request_id);
        }
        if let Some(entry) = guard.entries.get(&key) {
            return Ok((workspace_key, entry.clone()));
        }
        let exists_in_other_workspace = guard.entries.keys().any(|existing| {
            existing.task_id == key.task_id
                && existing.message_id == key.message_id
                && existing.resource_index == key.resource_index
                && existing.workspace_key != key.workspace_key
        });
        if exists_in_other_workspace {
            Err(BotError::new(
                BotErrorKind::InvalidConfig,
                "Topic resource denied: workspace mismatch",
            ))
        } else {
            Err(BotError::new(
                BotErrorKind::InvalidPayload,
                "Topic resource not found",
            ))
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_bytes
    }
}

struct ReplyTargetRegistry {
    max_entries: usize,
    by_task_input: HashMap<(String, String), BotDeliveryTarget>,
    task_input_order: VecDeque<(String, String)>,
    by_task: HashMap<String, BotDeliveryTarget>,
    task_order: VecDeque<String>,
}

impl Default for ReplyTargetRegistry {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_REPLY_TARGETS_MAX_ENTRIES,
            by_task_input: HashMap::new(),
            task_input_order: VecDeque::new(),
            by_task: HashMap::new(),
            task_order: VecDeque::new(),
        }
    }
}

/// 挂接至 `ReverseRouter` 的 Bot 反向桥接器（`bot/channel/reply` 与 `topic/resource/read|cancel`）。
pub struct BotReverseBridge {
    config_dir: PathBuf,
    transport: Arc<dyn HttpTransport>,
    credential_resolver: BotCredentialResolver,
    topics: Arc<TopicResourceStore>,
    reply_targets: Mutex<ReplyTargetRegistry>,
}

impl BotReverseBridge {
    pub fn with_defaults() -> Self {
        let config_dir = crate::paths::ShellPaths::resolve()
            .map(|p| p.config_dir().to_path_buf())
            .unwrap_or_default();
        Self::new(
            config_dir,
            Arc::new(crate::http::CurlTransport),
            default_bot_credential_resolver(),
            Arc::new(TopicResourceStore::default()),
        )
    }

    pub fn new(
        config_dir: PathBuf,
        transport: Arc<dyn HttpTransport>,
        credential_resolver: BotCredentialResolver,
        topics: Arc<TopicResourceStore>,
    ) -> Self {
        Self {
            config_dir,
            transport,
            credential_resolver,
            topics,
            reply_targets: Mutex::new(ReplyTargetRegistry::default()),
        }
    }

    pub fn topics(&self) -> &Arc<TopicResourceStore> {
        &self.topics
    }

    /// 显式绑定会话或单次输入的回复目标；未绑定时 `handle_channel_reply` 严格 fail-closed。
    pub fn register_reply_target(
        &self,
        task_id: &str,
        input_id: Option<&str>,
        target: BotDeliveryTarget,
    ) -> Result<(), BotError> {
        let task_id = validate_topic_field("taskId", task_id)?;
        let bot_id = validate_topic_field("botId", &target.bot_id)?;
        let provider = validate_topic_field("provider", &target.provider)?;
        let provider_user_id = validate_topic_field("providerUserId", &target.provider_user_id)?;
        let chat_type = validate_topic_field("chatType", &target.chat_type)?;
        let normalized = BotDeliveryTarget {
            provider,
            bot_id,
            provider_user_id,
            chat_type,
            thread_id: target
                .thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            root_message_id: target
                .root_message_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        let mut guard = self
            .reply_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let registry = &mut *guard;
        let max_entries = registry.max_entries;
        if let Some(input_id) = input_id.map(str::trim).filter(|s| !s.is_empty()) {
            bounded_map_insert(
                &mut registry.by_task_input,
                &mut registry.task_input_order,
                max_entries,
                (task_id, input_id.to_owned()),
                normalized,
            );
        } else {
            bounded_map_insert(
                &mut registry.by_task,
                &mut registry.task_order,
                max_entries,
                task_id,
                normalized,
            );
        }
        Ok(())
    }

    fn resolve_reply_target(
        &self,
        task_id: &str,
        input_id: &str,
    ) -> Result<BotDeliveryTarget, BotError> {
        let guard = self
            .reply_targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(target) = guard
            .by_task_input
            .get(&(task_id.to_owned(), input_id.to_owned()))
        {
            return Ok(target.clone());
        }
        if let Some(target) = guard.by_task.get(task_id) {
            return Ok(target.clone());
        }
        Err(BotError::new(
            BotErrorKind::InvalidConfig,
            "未找到该会话绑定的 Bot 回复目标，拒绝盲发至无关渠道",
        ))
    }

    pub fn handle_channel_reply(&self, req: &ChannelReplyRequest) -> Result<Value, BotError> {
        let target = self.resolve_reply_target(&req.task_id, &req.input_id)?;
        if self.config_dir.as_os_str().is_empty() {
            return Err(BotError::new(
                BotErrorKind::StorageError,
                "Bot 配置目录未配置",
            ));
        }
        let channels = load_bot_channels(&self.config_dir)?;
        let channel = resolve_channel_for_reply(&channels, &target)?;
        let secret = resolve_channel_secret(channel, &self.credential_resolver)?;
        let card = build_card_for_channel_reply(req, &target);
        let outcome = BotDeliveryClient::new(self.transport.as_ref()).deliver_card(
            channel,
            secret.as_deref(),
            &card,
            current_unix_ms(),
        )?;
        Ok(json!({
            "delivered": true,
            "channelId": channel.id,
            "providerMessageId": outcome.provider_message_id,
            "linkProfile": BOT_LINK_PROFILE,
        }))
    }

    pub fn handle_topic_read(&self, req: &TopicResourceReadRequest) -> Result<Value, BotError> {
        let (workspace_key, entry) = self.topics.read_for_request(req)?;
        let mut value = json!({
            "ref": entry.reference,
            "fileName": entry.file_name,
            "mime": entry.mime,
            "bytes": entry.data.len() as u64,
            "workspaceKey": workspace_key,
            "linkProfile": BOT_LINK_PROFILE,
        });
        if !entry.data.is_empty() {
            value["contentBase64"] = json!(BASE64_STANDARD.encode(&entry.data));
        }
        Ok(value)
    }

    pub fn handle_topic_cancel(&self, request_id: &str, task_id: Option<&str>) -> bool {
        self.topics.cancel(request_id, task_id)
    }
}

fn build_card_for_channel_reply(
    req: &ChannelReplyRequest,
    target: &BotDeliveryTarget,
) -> BotOutboundCard {
    let mut body = String::new();
    let mut mentions = Vec::new();
    for part in &req.parts {
        match part {
            ChannelReplyPart::Text(text) => body.push_str(text),
            ChannelReplyPart::Mention { ref_id } => {
                mentions.push(BotMention {
                    name: ref_id.clone(),
                    user_id: Some(ref_id.clone()),
                });
            }
            ChannelReplyPart::MentionName {
                name,
                candidate_ref,
            } => {
                mentions.push(BotMention {
                    name: name.clone(),
                    user_id: candidate_ref.clone(),
                });
            }
        }
    }
    let topic = BotTopicTarget {
        chat_id: target.provider_user_id.clone(),
        thread_id: target.thread_id.clone(),
        reply_to_message_id: target.root_message_id.clone(),
        reply_in_thread: target.chat_type == "group" && target.thread_id.is_some(),
    };
    let mut card = BotOutboundCard::new("NIBI 回复", body, topic);
    card.mentions = mentions;
    card.idempotency_key = Some(format!(
        "{}:{}:{}",
        req.task_id, req.input_id, req.tool_call_id
    ));
    card
}

/// 供 `AutomationScheduler` 投递 `botDeliveryTarget` 卡片（全程 `execute_no_redirect`，错误脱敏）。
#[allow(clippy::too_many_arguments)]
pub fn deliver_automation_bot_target(
    config_dir: &Path,
    transport: &dyn HttpTransport,
    credential_resolver: &BotCredentialResolver,
    raw_target: &Value,
    title: &str,
    summary: &str,
    succeeded: bool,
    run_id: &str,
    now_ms: i64,
) -> Result<BotDeliveryOutcome, BotError> {
    if config_dir.as_os_str().is_empty() {
        return Err(BotError::new(
            BotErrorKind::StorageError,
            "Bot 配置目录未配置",
        ));
    }
    let target = parse_bot_delivery_target(raw_target)?;
    let channels = load_bot_channels(config_dir)?;
    let channel = resolve_channel_for_delivery(&channels, &target)?;
    let secret = resolve_channel_secret(channel, credential_resolver)?;
    let card =
        build_delivery_card_for_automation_result(&target, title, summary, succeeded, run_id);
    BotDeliveryClient::new(transport).deliver_card(channel, secret.as_deref(), &card, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;

    fn sample_channel(id: &str, kind: BotChannelKind) -> BotChannelConfig {
        BotChannelConfig {
            id: id.to_owned(),
            name: format!("测试渠道 {id}"),
            kind,
            enabled: true,
            region: FeishuRegion::Feishu,
            app_id: (kind == BotChannelKind::FeishuLark).then(|| "cli_0123456789abcdef".to_owned()),
            default_chat_id: Some("oc_test_chat".to_owned()),
            webhook_url: match kind {
                BotChannelKind::WeCom | BotChannelKind::Webhook => {
                    Some("https://hooks.example.com/nibi/bot".to_owned())
                }
                _ => None,
            },
            auth_header_name: None,
            credential_ref: match kind {
                BotChannelKind::FeishuLark | BotChannelKind::Telegram => {
                    Some(build_bot_credential_ref(id))
                }
                _ => None,
            },
            signing_secret_ref: match kind {
                BotChannelKind::Webhook => Some(build_bot_signing_secret_ref(id)),
                _ => None,
            },
            secret_hint: Some(mask_secret("super-secret-value-1234")),
            allow_group_threads: true,
            allow_loopback_http: false,
            updated_at_ms: 1_760_000_000_000,
        }
    }

    fn temp_config_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-bots-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn channel_validation_masking_and_atomic_persistence() {
        let channels: Vec<BotChannelConfig> = BotChannelKind::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, kind)| sample_channel(&format!("ch-{idx}"), kind))
            .collect();
        for ch in &channels {
            assert!(
                ch.validate().is_ok(),
                "channel {:?} should validate",
                ch.kind
            );
            let summary = ch.redacted_summary();
            assert_eq!(summary.link_profile, BOT_LINK_PROFILE);
        }

        assert_eq!(mask_secret(""), "");
        assert_eq!(mask_secret("abc"), "****");
        assert_eq!(mask_secret("123456"), "****56");
        assert_eq!(mask_secret("super-secret-1234"), "****1234");
        assert_eq!(mask_secret("密钥测试ABCDEF"), "****CDEF");

        assert_eq!(
            redact_url_for_log("https://user:pass@hooks.example.com:8443/hook?token=secret#frag"),
            "https://hooks.example.com:8443/hook"
        );

        let mut bad_ref = sample_channel("bad-ref", BotChannelKind::Telegram);
        bad_ref.credential_ref = Some("sk-plaintext-token-never-save".to_owned());
        assert!(bad_ref.validate().is_err());

        let mut bad_hint = sample_channel("bad-hint", BotChannelKind::Webhook);
        bad_hint.secret_hint = Some("plaintext-secret".to_owned());
        assert!(bad_hint.validate().is_err());

        let dir = temp_config_dir("persist");
        save_bot_channels(&dir, &channels).expect("save");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(bot_channels_path(&dir))
                .expect("meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let loaded = load_bot_channels(&dir).expect("load");
        assert_eq!(loaded, channels);

        let dup = vec![channels[0].clone(), channels[0].clone()];
        assert!(save_bot_channels(&dir, &dup).is_err());

        fs::write(bot_channels_path(&dir), b"{broken").expect("corrupt");
        assert!(load_bot_channels(&dir).is_err());
        assert!(load_bot_channels_or_empty(&dir).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn signatures_reject_tampering_and_replay_window() {
        let now = 1_760_000_500i64;
        let ts = now.to_string();
        let body = r#"{"event":"ping","text":"你好"}"#.as_bytes();
        let secret = "unit-test-signing-key";

        // Feishu/Lark header + body HMAC
        let feishu_sig = sign_feishu_request(secret, &ts, "nonce-1", body);
        let feishu_headers = vec![
            ("X-Lark-Request-Timestamp".to_owned(), ts.clone()),
            ("X-Lark-Request-Nonce".to_owned(), "nonce-1".to_owned()),
            ("X-Lark-Signature".to_owned(), feishu_sig.clone()),
        ];
        assert!(
            verify_inbound_signature(
                BotChannelKind::FeishuLark,
                secret,
                &feishu_headers,
                body,
                now
            )
            .is_ok()
        );
        // 篡改 body
        assert!(
            verify_inbound_signature(
                BotChannelKind::FeishuLark,
                secret,
                &feishu_headers,
                br#"{"event":"tampered"}"#,
                now,
            )
            .is_err()
        );
        // 超出 5 分钟窗口（过去与未来）
        let expired = verify_feishu_signature(
            secret,
            &(now - 301).to_string(),
            "nonce-1",
            body,
            &feishu_sig,
            now,
        );
        assert_eq!(expired.unwrap_err().kind, BotErrorKind::ReplayRejected);
        let future = verify_feishu_signature(
            secret,
            &(now + 301).to_string(),
            "nonce-1",
            body,
            &feishu_sig,
            now,
        );
        assert_eq!(future.unwrap_err().kind, BotErrorKind::ReplayRejected);
        // base64 编码也可验过
        let b64_sig = BASE64_STANDARD.encode(hex_decode_32(&feishu_sig).expect("hex"));
        assert!(verify_feishu_signature(secret, &ts, "nonce-1", body, &b64_sig, now).is_ok());

        // Feishu custom bot webhook timestamp sign
        let bot_sign = sign_feishu_bot_timestamp(secret, &ts);
        assert!(verify_feishu_bot_timestamp_signature(secret, &ts, &bot_sign, now).is_ok());
        assert!(
            verify_feishu_bot_timestamp_signature(secret, &(now + 305).to_string(), &bot_sign, now)
                .is_err()
        );

        // Telegram constant-time token check
        let tg_headers = vec![(
            "X-Telegram-Bot-Api-Secret-Token".to_owned(),
            "tg-secret-xyz".to_owned(),
        )];
        assert!(
            verify_inbound_signature(
                BotChannelKind::Telegram,
                "tg-secret-xyz",
                &tg_headers,
                body,
                now
            )
            .is_ok()
        );
        assert!(
            verify_inbound_signature(
                BotChannelKind::Telegram,
                "tg-secret-abc",
                &tg_headers,
                body,
                now
            )
            .is_err()
        );
        assert!(verify_telegram_secret_token("short", "much-longer-token").is_err());
        assert!(verify_telegram_secret_token("", "").is_err());

        // WeCom HMAC
        let wecom_sig = sign_wecom_hmac(secret, &ts, "n2", body);
        let wecom_headers = vec![
            ("X-WeCom-Timestamp".to_owned(), ts.clone()),
            ("X-WeCom-Nonce".to_owned(), "n2".to_owned()),
            ("X-WeCom-Signature".to_owned(), wecom_sig),
        ];
        assert!(
            verify_inbound_signature(BotChannelKind::WeCom, secret, &wecom_headers, body, now)
                .is_ok()
        );
        assert!(
            verify_inbound_signature(BotChannelKind::WeCom, "wrong", &wecom_headers, body, now)
                .is_err()
        );

        // Webhook HMAC（缺少时间戳 fail-closed）
        let wh_sig = sign_webhook_hmac(secret, &ts, body);
        let wh_headers = vec![
            ("X-Nibi-Timestamp".to_owned(), ts.clone()),
            ("X-Nibi-Signature".to_owned(), wh_sig),
        ];
        assert!(
            verify_inbound_signature(BotChannelKind::Webhook, secret, &wh_headers, body, now)
                .is_ok()
        );
        let no_ts = vec![(
            "X-Nibi-Signature".to_owned(),
            sign_webhook_hmac(secret, &ts, body),
        )];
        assert!(
            verify_inbound_signature(BotChannelKind::Webhook, secret, &no_ts, body, now).is_err()
        );
    }

    #[test]
    fn webhook_url_blocks_ssrf_and_allows_opt_in_loopback() {
        assert!(validate_webhook_url("https://hooks.example.com/bot", false).is_ok());
        assert!(validate_webhook_url("http://127.0.0.1:8080/hook", false).is_err());
        assert!(validate_webhook_url("http://127.0.0.1:8080/hook", true).is_ok());
        assert!(validate_webhook_url("http://localhost:8080/hook", true).is_err());
        assert!(validate_webhook_url("http://169.254.169.254/latest/meta-data/", true).is_err());
        assert!(validate_webhook_url("https://169.254.169.254/latest/meta-data/", false).is_err());
        assert!(validate_webhook_url("https://[::ffff:169.254.169.254]/meta", false).is_err());
        assert!(validate_webhook_url("https://[::ffff:127.0.0.1]/hook", true).is_err());
        assert!(validate_webhook_url("https://10.0.0.8/internal", false).is_err());
        assert!(validate_webhook_url("https://192.168.1.10/internal", false).is_err());
        assert!(
            validate_webhook_url(
                "https://metadata.google.internal/computeMetadata/v1/",
                false
            )
            .is_err()
        );
        assert!(validate_webhook_url("file:///etc/passwd", true).is_err());
        assert!(validate_webhook_url("https://user:pass@hooks.example.com/bot", false).is_err());
        // 十六进制/十进制混淆 IP 会被 Url::parse 规范化拦截
        assert!(validate_webhook_url("https://0xa9fea9fe/latest", false).is_err());
    }

    #[test]
    fn utf8_truncation_and_card_payloads_preserve_mentions_and_topics() {
        let multi = "你好🚀世界再见";
        let truncated_chars = truncate_utf8_chars(multi, 4);
        assert_eq!(truncated_chars, "你好🚀…");
        let truncated_bytes = truncate_utf8_bytes(multi, 10);
        assert!(truncated_bytes.len() <= 10);
        assert!(truncated_bytes.ends_with('…'));

        let mut card = BotOutboundCard::new(
            "构建完成",
            "任务已结束，请查看产物。",
            BotTopicTarget {
                chat_id: "oc_group_1".to_owned(),
                thread_id: Some("42".to_owned()),
                reply_to_message_id: Some("108".to_owned()),
                reply_in_thread: true,
            },
        );
        card.status = Some("completed".to_owned());
        card.idempotency_key = Some("run-001".to_owned());
        card.mentions = vec![
            BotMention {
                name: "Alice".to_owned(),
                user_id: Some("ou_12345abc".to_owned()),
            },
            BotMention {
                name: "Bob<script>".to_owned(),
                user_id: None,
            },
        ];

        let feishu_card = format_feishu_card_payload(&card);
        assert_eq!(feishu_card["schema"], "2.0");
        assert_eq!(feishu_card["header"]["template"], "green");
        let md = feishu_card["body"]["elements"][0]["content"]
            .as_str()
            .unwrap_or("");
        assert!(md.contains("<at id=ou_12345abc></at>"));
        assert!(!md.contains("<script>"));

        let feishu_env = format_feishu_send_envelope(&card);
        assert_eq!(feishu_env["reply_in_thread"], true);
        assert_eq!(feishu_env["uuid"], "run-001");
        assert!(feishu_env.get("receive_id").is_none());

        let tg = format_telegram_payload(&card);
        assert_eq!(tg["chat_id"], "oc_group_1");
        assert_eq!(tg["message_thread_id"], 42);
        assert_eq!(tg["reply_to_message_id"], 108);

        let long_card = BotOutboundCard::new(
            "超长测试",
            "汉".repeat(1200),
            BotTopicTarget {
                chat_id: "g".to_owned(),
                thread_id: Some("t-1".to_owned()),
                reply_to_message_id: Some("r-1".to_owned()),
                reply_in_thread: false,
            },
        );
        let wecom = format_wecom_payload(&long_card);
        assert_eq!(wecom["msgtype"], "markdown");
        assert!(wecom["markdown"]["content"].as_str().unwrap_or("").len() <= WECOM_MAX_TEXT_BYTES);
        assert_eq!(wecom["thread_id"], "t-1");
        assert_eq!(wecom["reply_to_message_id"], "r-1");

        let wh = format_webhook_payload("wh-1", &card, 1234);
        assert_eq!(wh["linkProfile"], BOT_LINK_PROFILE);
        assert_eq!(wh["thread_id"], "42");
        assert_eq!(wh["reply_to_message_id"], "108");
    }

    #[test]
    fn bot_delivery_target_and_reverse_parsers_enforce_isolation() {
        let mut feishu = sample_channel("fs-1", BotChannelKind::FeishuLark);
        feishu.region = FeishuRegion::Feishu;
        let wecom = sample_channel("wc-1", BotChannelKind::WeCom);
        let channels = vec![feishu, wecom];

        let target = parse_bot_delivery_target(&json!({
            "provider": "feishu",
            "botId": "fs-1",
            "providerUserId": "ou_abc",
            "chatType": "group",
            "threadId": "om_thread",
            "rootMessageId": "om_root"
        }))
        .expect("target");
        let resolved = resolve_channel_for_delivery(&channels, &target).expect("resolve");
        assert_eq!(resolved.id, "fs-1");

        let card = build_delivery_card_for_automation_result(&target, "日报", "完成", true, "a:1");
        assert_eq!(card.topic.thread_id.as_deref(), Some("om_thread"));
        assert_eq!(card.topic.reply_to_message_id.as_deref(), Some("om_root"));
        assert_eq!(card.idempotency_key.as_deref(), Some("a:1"));

        // 个人微信 target 不能静默回退到企业微信 WeCom
        let wx_target = parse_bot_delivery_target(&json!({
            "provider": "weixin",
            "botId": "wc-1",
            "providerUserId": "wx_u1",
            "chatType": "private"
        }))
        .expect("wx target");
        assert!(resolve_channel_for_delivery(&channels, &wx_target).is_err());

        // reverse.rs 解析
        let reply = parse_channel_reply_request(&json!({
            "taskId": "t1",
            "inputId": "in1",
            "toolCallId": "c1",
            "parts": [{"type": "text", "text": "hi"}, {"type": "mention", "refId": "m1"}]
        }))
        .expect("reply");
        assert_eq!(reply.parts.len(), 2);
        assert!(parse_channel_reply_request(&json!({"taskId": "t1", "unknown": 1})).is_err());

        let topic = parse_topic_resource_read_request(&json!({
            "requestId": "r1",
            "taskId": "t1",
            "inputId": "in1",
            "authorizationId": "auth1",
            "messageId": "m1",
            "resourceIndex": 0,
            "workspacePath": "/local/path",
            "workspaceIdentity": "remote://host/proj"
        }))
        .expect("topic");
        assert_eq!(topic.workspace_key().as_deref(), Some("remote://host/proj"));
    }

    struct FakeTransport {
        requests: Arc<Mutex<Vec<HttpRequest>>>,
        response: Result<HttpResponse, String>,
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.response.clone()
        }
    }

    #[test]
    fn delivery_client_sends_signed_requests_and_scrubs_secrets_on_error() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = FakeTransport {
            requests: requests.clone(),
            response: Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"ok":true,"result":{"message_id":777}}"#.to_vec(),
            }),
        };
        let tg = sample_channel("tg-1", BotChannelKind::Telegram);
        let client = BotDeliveryClient::new(&transport);
        let outcome = client
            .send_test_message(&tg, Some("12345:SECRET_TOKEN"), 1_760_000_000_000)
            .expect("deliver");
        assert_eq!(outcome.provider_message_id.as_deref(), Some("777"));
        assert_eq!(requests.lock().unwrap().len(), 1);

        // 传输错误时不得泄漏 Telegram token
        let fail_transport = FakeTransport {
            requests: Arc::new(Mutex::new(Vec::new())),
            response: Err(
                "curl failed for https://api.telegram.org/bot12345:SECRET_TOKEN/sendMessage"
                    .to_owned(),
            ),
        };
        let err = BotDeliveryClient::new(&fail_transport)
            .send_test_message(&tg, Some("12345:SECRET_TOKEN"), 1_760_000_000_000)
            .unwrap_err();
        assert!(!err.message.contains("SECRET_TOKEN"));
        assert!(err.message.contains("***REDACTED***"));

        // 业务错误码 fail-closed
        let biz_err_transport = FakeTransport {
            requests: Arc::new(Mutex::new(Vec::new())),
            response: Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"code":11310,"msg":"bad card"}"#.to_vec(),
            }),
        };
        let feishu = sample_channel("fs-2", BotChannelKind::FeishuLark);
        assert!(
            BotDeliveryClient::new(&biz_err_transport)
                .send_test_message(&feishu, Some("tenant-token"), 1_760_000_000_000)
                .is_err()
        );

        // Webhook 出站携带时间戳与签名头
        let wh_reqs = Arc::new(Mutex::new(Vec::new()));
        let wh_transport = FakeTransport {
            requests: wh_reqs.clone(),
            response: Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"id":"wh-msg-1"}"#.to_vec(),
            }),
        };
        let wh = sample_channel("wh-1", BotChannelKind::Webhook);
        let outcome = BotDeliveryClient::new(&wh_transport)
            .send_test_message(&wh, Some("wh-secret"), 1_760_000_000_000)
            .expect("wh deliver");
        assert_eq!(outcome.provider_message_id.as_deref(), Some("wh-msg-1"));
        let sent = wh_reqs.lock().unwrap()[0].clone();
        let headers = sent.headers;
        assert!(
            headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("X-Nibi-Signature"))
        );
        assert!(
            headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("X-Nibi-Timestamp"))
        );
        let sig = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("X-Nibi-Signature"))
            .map(|(_, v)| v.as_str())
            .expect("sig");
        let ts = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("X-Nibi-Timestamp"))
            .map(|(_, v)| v.as_str())
            .expect("ts");
        let sent_body = sent.body.as_deref().expect("body");
        assert!(
            verify_webhook_hmac_signature("wh-secret", Some(ts), sent_body, sig, 1_760_000_000)
                .is_ok()
        );
    }

    #[test]
    fn security_hardening_rejects_symlinks_secret_refs_and_duplicate_headers() {
        for bad in [
            "gho_123456",
            "xoxb-123456",
            "enc:v1:abc.def.ghi",
            "ENC:V2:abc.def.ghi",
            "-----BEGIN_KEY-----",
            "cfg:password=123",
            "cfg:token=abc",
            "my_PRIVATE_KEY_val",
        ] {
            assert!(
                validate_credential_ref("credentialRef", bad).is_err(),
                "should reject {bad}"
            );
        }

        // 重复安全头 fail-closed
        let now = 1_760_000_500i64;
        let ts = now.to_string();
        let body = b"{}";
        let sig = sign_feishu_request("sec", &ts, "n1", body);
        let dup_headers = vec![
            ("X-Lark-Request-Timestamp".to_owned(), ts.clone()),
            ("X-Lark-Request-Nonce".to_owned(), "n1".to_owned()),
            ("X-Lark-Signature".to_owned(), "bad".to_owned()),
            ("x-lark-signature".to_owned(), sig),
        ];
        assert!(
            verify_inbound_signature(BotChannelKind::FeishuLark, "sec", &dup_headers, body, now)
                .is_err()
        );

        // 超大文件与符号链接（含悬空 symlink）fail-closed
        let dir = temp_config_dir("hardening");
        fs::create_dir_all(&dir).expect("mkdir");
        let path = bot_channels_path(&dir);
        let oversized = fs::File::create(&path).expect("create");
        oversized
            .set_len(BOT_CHANNELS_MAX_FILE_BYTES + 1)
            .expect("set_len");
        assert!(load_bot_channels(&dir).is_err());

        #[cfg(unix)]
        {
            let target = dir.join("target.json");
            fs::write(&target, b"{\"version\":1,\"channels\":[]}").expect("write");
            let _ = fs::remove_file(&path);
            std::os::unix::fs::symlink(&target, &path).expect("symlink");
            assert!(load_bot_channels(&dir).is_err());
            let _ = fs::remove_file(&target);
            assert!(load_bot_channels(&dir).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    struct NoRedirectMockTransport {
        requests: Arc<Mutex<Vec<HttpRequest>>>,
        response: Result<HttpResponse, String>,
    }

    impl HttpTransport for NoRedirectMockTransport {
        fn execute(&self, _request: &HttpRequest) -> Result<HttpResponse, String> {
            panic!("Bot/Webhook outbound requests MUST call execute_no_redirect");
        }

        fn execute_no_redirect(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.response.clone()
        }
    }

    #[test]
    fn topic_resource_store_enforces_workspace_isolation_eviction_and_cancel() {
        let store = TopicResourceStore::new(2, 60);
        assert!(store.is_empty());
        let entry = |reference: &str, file_name: &str, data: &[u8]| TopicResourceEntry {
            reference: reference.to_owned(),
            file_name: file_name.to_owned(),
            mime: "text/plain".to_owned(),
            data: data.to_vec(),
        };

        // 拒绝路径穿越与 file:// 协议
        assert!(
            store
                .insert(
                    Some("/ws"),
                    None,
                    "t1",
                    "m1",
                    0,
                    entry("file:///etc/passwd", "a.txt", b"x"),
                )
                .is_err()
        );
        assert!(
            store
                .insert(
                    Some("/ws"),
                    None,
                    "t1",
                    "m1",
                    0,
                    entry("artifact:1", "../evil.txt", b"x"),
                )
                .is_err()
        );
        assert!(
            store
                .insert(
                    Some("/ws"),
                    None,
                    "../t1",
                    "m1",
                    0,
                    entry("artifact:1", "a.txt", b"x"),
                )
                .is_err()
        );

        // 同路径不同 workspaceIdentity 严格隔离
        store
            .insert(
                Some("/same/path"),
                Some("remote://host/proj"),
                "task-1",
                "msg-1",
                0,
                entry("art:1", "a.txt", b"hello"),
            )
            .expect("insert remote");
        let mismatch = store
            .read_for_request(&TopicResourceReadRequest {
                request_id: "req-1".to_owned(),
                task_id: "task-1".to_owned(),
                input_id: "in-1".to_owned(),
                authorization_id: "auth-1".to_owned(),
                message_id: "msg-1".to_owned(),
                resource_index: 0,
                workspace_path: Some("/same/path".to_owned()),
                workspace_identity: None,
                remote_session_id: None,
            })
            .unwrap_err();
        assert_eq!(mismatch.kind, BotErrorKind::InvalidConfig);
        assert!(mismatch.message.contains("workspace mismatch"));

        let missing = store
            .read_for_request(&TopicResourceReadRequest {
                request_id: "req-2".to_owned(),
                task_id: "task-999".to_owned(),
                input_id: "in-1".to_owned(),
                authorization_id: "auth-1".to_owned(),
                message_id: "msg-1".to_owned(),
                resource_index: 0,
                workspace_path: Some("/same/path".to_owned()),
                workspace_identity: None,
                remote_session_id: None,
            })
            .unwrap_err();
        assert_eq!(missing.kind, BotErrorKind::InvalidPayload);
        assert!(missing.message.contains("not found"));

        // count cap = 2，插入第 3 条驱逐最早条目
        store
            .insert(
                Some("/same/path"),
                None,
                "task-1",
                "msg-2",
                0,
                entry("art:2", "b.txt", b"world"),
            )
            .expect("insert local");
        store
            .insert(
                Some("/same/path"),
                None,
                "task-1",
                "msg-3",
                0,
                entry("art:3", "c.txt", b"12345"),
            )
            .expect("insert third");
        assert_eq!(store.len(), 2);
        assert!(
            store
                .read_for_request(&TopicResourceReadRequest {
                    request_id: "req-old".to_owned(),
                    task_id: "task-1".to_owned(),
                    input_id: "in-1".to_owned(),
                    authorization_id: "auth-1".to_owned(),
                    message_id: "msg-1".to_owned(),
                    resource_index: 0,
                    workspace_path: Some("/same/path".to_owned()),
                    workspace_identity: Some("remote://host/proj".to_owned()),
                    remote_session_id: None,
                })
                .is_err()
        );

        // 单条超字节上限拒绝且不清空已有条目
        assert!(
            store
                .insert(
                    Some("/same/path"),
                    None,
                    "task-1",
                    "msg-huge",
                    0,
                    entry("art:h", "h.txt", &[b'x'; 80]),
                )
                .is_err()
        );
        assert_eq!(store.len(), 2);
        assert!(store.total_bytes() <= 60);

        // 字节上限驱逐最旧条目
        let before_bytes = store.total_bytes();
        store
            .insert(
                Some("/same/path"),
                None,
                "task-1",
                "msg-4",
                0,
                entry("art:4", "d.txt", &[b'y'; 20]),
            )
            .expect("insert triggers byte eviction");
        assert!(store.total_bytes() <= 60);
        assert!(before_bytes > 0);
        assert!(
            store
                .read_for_request(&TopicResourceReadRequest {
                    request_id: "req-evicted".to_owned(),
                    task_id: "task-1".to_owned(),
                    input_id: "in-1".to_owned(),
                    authorization_id: "auth-1".to_owned(),
                    message_id: "msg-2".to_owned(),
                    resource_index: 0,
                    workspace_path: Some("/same/path".to_owned()),
                    workspace_identity: None,
                    remote_session_id: None,
                })
                .is_err()
        );

        // cancel 校验 task_id，取消后拒绝读取
        store.register_pending("req-cancel", "task-1");
        assert!(!store.cancel("req-cancel", Some("other-task")));
        assert!(store.cancel("req-cancel", Some("task-1")));
        let cancelled = store
            .read_for_request(&TopicResourceReadRequest {
                request_id: "req-cancel".to_owned(),
                task_id: "task-1".to_owned(),
                input_id: "in-1".to_owned(),
                authorization_id: "auth-1".to_owned(),
                message_id: "msg-4".to_owned(),
                resource_index: 0,
                workspace_path: Some("/same/path".to_owned()),
                workspace_identity: None,
                remote_session_id: None,
            })
            .unwrap_err();
        assert!(cancelled.message.contains("cancelled"));
    }

    #[test]
    fn bot_reverse_bridge_delivers_with_no_redirect_and_fails_closed() {
        let dir = temp_config_dir("bridge");
        let mut feishu = sample_channel("fs-hook", BotChannelKind::FeishuLark);
        feishu.region = FeishuRegion::Feishu;
        feishu.credential_ref = None;
        feishu.webhook_url = Some("http://127.0.0.1:18080/hook?token=URL_SECRET_99".to_owned());
        feishu.signing_secret_ref = Some(build_bot_signing_secret_ref("fs-hook"));
        feishu.allow_loopback_http = true;
        save_bot_channels(&dir, &[feishu]).expect("save channels");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(NoRedirectMockTransport {
            requests: requests.clone(),
            response: Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"code":0,"data":{"message_id":"om_reply_1"}}"#.to_vec(),
            }),
        });
        let resolver: BotCredentialResolver = Arc::new(|cred_ref| {
            (cred_ref == "bot:fs-hook:webhook-secret").then(|| "SIGNING_SECRET_XYZ".to_owned())
        });
        let topics = Arc::new(TopicResourceStore::default());
        let bridge = BotReverseBridge::new(dir.clone(), transport, resolver.clone(), topics);

        let req = ChannelReplyRequest {
            task_id: "task-1".to_owned(),
            input_id: "in-1".to_owned(),
            authorization_id: None,
            tool_call_id: "call-1".to_owned(),
            parts: vec![
                ChannelReplyPart::Text("已完成检查".to_owned()),
                ChannelReplyPart::Mention {
                    ref_id: "ou_user123".to_owned(),
                },
                ChannelReplyPart::MentionName {
                    name: "Alice".to_owned(),
                    candidate_ref: None,
                },
            ],
        };

        // 未绑定会话回复目标时严禁盲发
        let err = bridge.handle_channel_reply(&req).unwrap_err();
        assert_eq!(err.kind, BotErrorKind::InvalidConfig);
        assert!(requests.lock().unwrap().is_empty());

        // 显式绑定后经 execute_no_redirect 发送
        bridge
            .register_reply_target(
                "task-1",
                Some("in-1"),
                BotDeliveryTarget {
                    provider: "feishu".to_owned(),
                    bot_id: "fs-hook".to_owned(),
                    provider_user_id: "oc_chat_1".to_owned(),
                    chat_type: "group".to_owned(),
                    thread_id: Some("om_thread".to_owned()),
                    root_message_id: Some("om_root".to_owned()),
                },
            )
            .expect("bind");
        let reply = bridge.handle_channel_reply(&req).expect("reply ok");
        assert_eq!(reply["delivered"], true);
        assert_eq!(reply["channelId"], "fs-hook");
        assert_eq!(reply["providerMessageId"], "om_reply_1");
        assert_eq!(reply["linkProfile"], BOT_LINK_PROFILE);
        let sent = requests.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let body_json: Value = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
        let md = body_json["card"]["body"]["elements"][0]["content"]
            .as_str()
            .unwrap_or("");
        assert!(md.contains("<at id=ou_user123></at>"));
        assert!(md.contains("@Alice"));
        assert!(md.contains("已完成检查"));
        drop(sent);

        // 传输错误时脱敏 secret 与 webhook URL query token
        let fail_transport = Arc::new(NoRedirectMockTransport {
            requests: Arc::new(Mutex::new(Vec::new())),
            response: Err(
                "send error for http://127.0.0.1:18080/hook?token=URL_SECRET_99 with SIGNING_SECRET_XYZ"
                    .to_owned(),
            ),
        });
        let fail_bridge = BotReverseBridge::new(
            dir.clone(),
            fail_transport,
            resolver.clone(),
            Arc::new(TopicResourceStore::default()),
        );
        fail_bridge
            .register_reply_target(
                "task-1",
                None,
                BotDeliveryTarget {
                    provider: "feishu".to_owned(),
                    bot_id: "fs-hook".to_owned(),
                    provider_user_id: "oc_chat_1".to_owned(),
                    chat_type: "private".to_owned(),
                    thread_id: None,
                    root_message_id: None,
                },
            )
            .expect("bind");
        let redacted_err = fail_bridge.handle_channel_reply(&req).unwrap_err();
        assert!(!redacted_err.message.contains("URL_SECRET_99"));
        assert!(!redacted_err.message.contains("SIGNING_SECRET_XYZ"));

        // deliver_automation_bot_target: HTTP 302 不跟随并返回 DeliveryFailed
        let redirect_transport = NoRedirectMockTransport {
            requests: Arc::new(Mutex::new(Vec::new())),
            response: Ok(HttpResponse {
                status: 302,
                headers: vec![("Location".to_owned(), "http://169.254.169.254/".to_owned())],
                body: Vec::new(),
            }),
        };
        let target_json = json!({
            "provider": "feishu",
            "botId": "fs-hook",
            "providerUserId": "ou_owner",
            "chatType": "private"
        });
        let redir_err = deliver_automation_bot_target(
            &dir,
            &redirect_transport,
            &resolver,
            &target_json,
            "日报",
            "完成",
            true,
            "run-1",
            1_760_000_000_000,
        )
        .unwrap_err();
        assert_eq!(redir_err.kind, BotErrorKind::DeliveryFailed);
        assert!(redir_err.message.contains("HTTP 302"));

        let _ = fs::remove_dir_all(&dir);
    }
}
