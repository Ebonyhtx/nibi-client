//! GPUI 纯 Rust 手机远控 Relay V2 客户端核心协议与状态机（W3-03）。
//!
//! 严格对齐：
//! - `docs/desktop/gpui-phase3-zero-node-rustification.md` §5
//! - `docs/web-remote-control/relay-v2-pairing.md`
//! - `kernel/crates/cli/src/serve/http_ws.rs` 与 `protocol.rs`
//!
//! 不变量：
//! 1. **Zero-extra-runtime**：手机远控复用桌面既有 Host attachment，严禁为手机另起
//!    Agent、Local Host 或 `nibi-rs` 内核进程。
//! 2. **双链路语义严格隔离**：桌面固定 `desktop-continuous`，手机固定 `web-remote-replayable`；
//!    两条链路共享同一会话 runtime owner，但连接 ID、游标与恢复语义严禁混用。
//! 3. **1 MiB 外层 JSON 硬闸**：`ws2` 分片在 `serde_json::from_slice` 之前先校验字节上限，
//!    并按 IEEE 802.3 CRC32 + 标准 Base64 无损重组；错包/超限/元数据冲突一律 fail-closed。
//! 4. **零敏感信息泄露**：配对码与设备令牌全部来自 `ring::rand::SystemRandom` CSPRNG，
//!    二维码 URL 严禁携带 `#`/`t`/`jwt`/`token`/`pass_hash`，日志与 `Debug`/`Display` 脱敏。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use url::Url;

use crate::http::{CurlTransport, HttpRequest, HttpTransport};
use crate::ws_client::{WsClient, WsConnectOptions, WsInbound, WsSender};

pub const PROFILE_DESKTOP_CONTINUOUS: &str = "desktop-continuous";
pub const PROFILE_WEB_REMOTE_REPLAYABLE: &str = "web-remote-replayable";

pub const RELAY_WS2_PATH: &str = "/api/v1/remote/ws2";
pub const RELAY_DEVICE_API_PATH: &str = "/api/v1/remote/device";
pub const RELAY_DEVICE_DELETE_API_PATH: &str = "/api/v1/remote/device/delete";
pub const RELAY_TOKEN_API_PATH: &str = "/api/v1/remote/token";
pub const RELAY_REMOTE_PAGE_PATH: &str = "/remote/v4";

pub const RELAY_WS_OVERRIDE_ENV: &str = "NIBI_WEB_REMOTE_CONTROL_RELAY_WS_URL";
pub const RELAY_REMOTE_URL_OVERRIDE_ENV: &str = "NIBI_WEB_REMOTE_CONTROL_URL";
pub const RELAY_BYO_URL_ENV: &str = "NIBI_RELAY_URL";
pub const RELAY_BYO_TOKEN_ENV: &str = "NIBI_RELAY_TOKEN";

/// 与 `kernel/crates/cli/src/serve/http_ws.rs::MAX_WS_FRAME_BYTES` 对齐：1 MiB。
pub const MAX_WS_FRAME_BYTES: usize = 1_048_576;
/// 单条逻辑 RPC 消息上限：16 MiB（对齐 `web-remote-control-rpc-transport.ts`）。
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// 单条逻辑消息最大分片数。
pub const MAX_FRAGMENTS: usize = 64;
/// 分片接收重组表同时缓存的最大消息数（防 OOM）。
pub const MAX_STAGING_MESSAGES: usize = 16;
/// 分片接收重组表累计字节上限：32 MiB（防 OOM）。
pub const MAX_STAGED_BYTES: usize = 32 * 1024 * 1024;
/// 单条分片消息重组超时：30 秒。
pub const ASSEMBLY_TIMEOUT_MS: u64 = 30_000;

/// 预留 JSON 字段名、数字、`client_ts`/`server_ts` 外层包装与引号开销。
const FRAGMENT_ENVELOPE_OVERHEAD: usize = 320;
/// `device_sid` / `device_mid` 最大 UTF-8 字节数（对齐 `relay-v2-pairing.md`）。
pub const MAX_RELAY_ID_BYTES: usize = 128;
/// Unix 秒上限（9999-12-31T23:59:59Z），拒绝毫秒值误传。
pub const MAX_UNIX_SECONDS: u64 = 253_402_300_799;

/// V2 心跳参数：5s ± 1s（4–6s 每轮重新抽样），15s 独立 ACK watchdog。
pub const HEARTBEAT_BASE_MS: u64 = 5_000;
pub const HEARTBEAT_MIN_MS: u64 = 4_000;
pub const HEARTBEAT_MAX_MS: u64 = 6_000;
pub const ACK_WATCHDOG_MS: u64 = 15_000;

/// 桌面端弱网指数退避：1s 起步，最大 30s，jitter ±20%。
pub const BACKOFF_BASE_MS: u64 = 1_000;
pub const BACKOFF_MAX_MS: u64 = 30_000;

/// `KICKED` 策略：60 秒窗口内最多允许 1 次 2–5 秒延迟恢复。
pub const KICKED_WINDOW_MS: u64 = 60_000;
pub const KICKED_RETRY_MIN_MS: u64 = 2_000;
pub const KICKED_RETRY_MAX_MS: u64 = 5_000;

/// 配对会话默认有效期：5 分钟。
pub const DEFAULT_PAIRING_TTL_MS: u64 = 5 * 60 * 1_000;

/// 人类可读 CSPRNG 配对码字符表（去除易混淆的 `0/O/1/I`）。
const PAIRING_CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const FORBIDDEN_QR_QUERY_KEYS: &[&str] = &["t", "token", "jwt", "pass_hash", "auth", "secret"];

/// 链路语义枚举：严格区分桌面实时主链与手机可重放恢复链路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayLinkSemantics {
    /// 桌面端主链路（含本地/SSH/WSL/Docker/Source Server）：实时增量流。
    DesktopContinuous,
    /// 手机远控链路（`/api/v1/remote/ws2`）：基于 `logEpoch` + `lastSeq` 的水位重放与缺口重置。
    WebRemoteReplayable,
}

impl RelayLinkSemantics {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DesktopContinuous => PROFILE_DESKTOP_CONTINUOUS,
            Self::WebRemoteReplayable => PROFILE_WEB_REMOTE_REPLAYABLE,
        }
    }

    pub const fn is_replayable(self) -> bool {
        matches!(self, Self::WebRemoteReplayable)
    }

    pub const fn requires_replay_cursor(self) -> bool {
        matches!(self, Self::WebRemoteReplayable)
    }

    pub const fn allows_continuous_stream(self) -> bool {
        matches!(self, Self::DesktopContinuous)
    }

    pub fn from_profile(raw: &str) -> Option<Self> {
        match raw.trim() {
            PROFILE_DESKTOP_CONTINUOUS => Some(Self::DesktopContinuous),
            PROFILE_WEB_REMOTE_REPLAYABLE => Some(Self::WebRemoteReplayable),
            _ => None,
        }
    }
}

/// Relay V2 协议与传输错误（错误文案不含完整凭据/令牌）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayError {
    /// 外层 JSON 超过 1 MiB 硬上限或无法在给定预算内编码。
    FrameTooLarge { bytes: usize, limit: usize },
    /// 逻辑载荷超过允许上限。
    MessageTooLarge { bytes: usize, limit: usize },
    /// 分片数量超过上限。
    TooManyFragments { count: usize, limit: usize },
    /// 报文格式/字段非法。
    InvalidFrame(String),
    /// Base64 解码失败。
    InvalidBase64(String),
    /// IEEE 802.3 CRC32 校验失败。
    CrcMismatch { expected: u32, actual: u32 },
    /// 同一 `messageSeq` 分片携带了冲突的元数据。
    FragmentMetadataConflict { message_seq: u64 },
    /// 分片暂存表超出并发消息数或总字节上限。
    StagingOverflow(String),
    /// 分片消息未在超时窗口内收齐。
    AssemblyExpired { message_seq: u64 },
    /// 鉴权失败或 HTTP 401（进入 `auth-required` 门禁，停止自动重连）。
    AuthRequired(String),
    /// 非法的链接语义混用（例如把 `desktop-continuous` 绑定到手机 Relay 注册表）。
    SemanticsMismatch {
        expected: RelayLinkSemantics,
        actual: RelayLinkSemantics,
    },
    /// 二维码 URL 包含禁止的凭据参数或 `#` 片段。
    ForbiddenQrParameter(String),
    /// 非法 URL 或配置。
    InvalidUrl(String),
    /// 传入了毫秒级或越界时间戳（V2 要求 Unix 秒）。
    InvalidTimestamp(u64),
    /// 系统 CSPRNG 读取失败。
    RandomUnavailable,
    /// HTTP 业务或传输失败（不含 JWT/token）。
    HttpFailed {
        status: Option<u16>,
        code: Option<i64>,
        message: String,
    },
    /// 附件绑定参数无效。
    InvalidBinding(String),
    /// 序列化失败。
    Serialize(String),
}

impl fmt::Display for RelayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrameTooLarge { bytes, limit } => {
                write!(f, "Relay V2 帧体积 {bytes} 字节超过上限 {limit} 字节")
            }
            Self::MessageTooLarge { bytes, limit } => {
                write!(f, "Relay V2 消息体积 {bytes} 字节超过上限 {limit} 字节")
            }
            Self::TooManyFragments { count, limit } => {
                write!(f, "Relay V2 分片数 {count} 超过上限 {limit}")
            }
            Self::InvalidFrame(msg) => write!(f, "Relay V2 帧非法：{msg}"),
            Self::InvalidBase64(msg) => write!(f, "Relay V2 Base64 解码失败：{msg}"),
            Self::CrcMismatch { expected, actual } => write!(
                f,
                "Relay V2 CRC32 校验失败：期望 {expected:#010x}，实际 {actual:#010x}"
            ),
            Self::FragmentMetadataConflict { message_seq } => {
                write!(f, "Relay V2 分片元数据冲突：messageSeq={message_seq}")
            }
            Self::StagingOverflow(msg) => write!(f, "Relay V2 分片重组缓存已满：{msg}"),
            Self::AssemblyExpired { message_seq } => {
                write!(f, "Relay V2 分片重组超时：messageSeq={message_seq}")
            }
            Self::AuthRequired(msg) => write!(f, "需要登录账号：{msg}"),
            Self::SemanticsMismatch { expected, actual } => write!(
                f,
                "链路语义不匹配：期望 {}，实际 {}",
                expected.as_str(),
                actual.as_str()
            ),
            Self::ForbiddenQrParameter(key) => {
                write!(f, "配对二维码禁止携带敏感参数或片段：{key}")
            }
            Self::InvalidUrl(msg) => write!(f, "Relay V2 地址非法：{msg}"),
            Self::InvalidTimestamp(ts) => {
                write!(f, "Relay V2 时间戳必须为有效 Unix 秒：{ts}")
            }
            Self::RandomUnavailable => write!(f, "系统 CSPRNG 不可用，拒绝生成弱随机凭据"),
            Self::HttpFailed {
                status,
                code,
                message,
            } => write!(
                f,
                "Relay V2 请求失败（status={status:?}, code={code:?}）：{message}"
            ),
            Self::InvalidBinding(msg) => write!(f, "Relay V2 attachment 绑定非法：{msg}"),
            Self::Serialize(msg) => write!(f, "Relay V2 JSON 序列化失败：{msg}"),
        }
    }
}

impl std::error::Error for RelayError {}

/// 敏感令牌包装器：`Debug` 与 `Display` 永远输出脱敏占位符，防止完整 token 落盘或进日志。
#[derive(Clone, PartialEq, Eq)]
pub struct RedactedToken(String);

impl RedactedToken {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// 仅用于受控 HTTP/WS 鉴权头或查询参数构造，严禁传入日志或 UI 展示。
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// 脱敏展示片段（例如 `ab12…yz89`），用于诊断面板而不泄露完整值。
    pub fn masked_preview(&self) -> String {
        let chars: Vec<char> = self.0.chars().collect();
        if chars.len() <= 8 {
            return "***".to_owned();
        }
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}…{tail}")
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for RedactedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RedactedToken(***REDACTED***)")
    }
}

impl fmt::Display for RedactedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***REDACTED***")
    }
}

/// 生成高熵 CSPRNG 随机字节（底层使用 `ring::rand::SystemRandom`）。
pub fn generate_csprng_bytes<const N: usize>() -> Result<[u8; N], RelayError> {
    let rng = SystemRandom::new();
    let mut buf = [0u8; N];
    rng.fill(&mut buf)
        .map_err(|_| RelayError::RandomUnavailable)?;
    Ok(buf)
}

/// 生成 8 位高熵人类可读配对码（无易混淆字符，零时间戳依赖）。
pub fn generate_pairing_code() -> Result<String, RelayError> {
    let bytes = generate_csprng_bytes::<8>()?;
    let mut code = String::with_capacity(8);
    for byte in bytes {
        let idx = usize::from(byte & 0x1F);
        code.push(char::from(PAIRING_CODE_ALPHABET[idx]));
    }
    Ok(code)
}

/// 生成一次性设备令牌：16 随机字节 Base64URL 无填充（22 字符，对齐 `relay-v2-pairing.md`）。
pub fn generate_device_token() -> Result<RedactedToken, RelayError> {
    let bytes = generate_csprng_bytes::<16>()?;
    Ok(RedactedToken::new(URL_SAFE_NO_PAD.encode(bytes)))
}

/// 生成设备会话 ID（SID）。
pub fn generate_device_sid() -> Result<String, RelayError> {
    let bytes = generate_csprng_bytes::<16>()?;
    Ok(format!("dev_{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// 在 `[min, max]` 闭区间内使用 CSPRNG 无明显偏置地采样整数。
fn sample_range_u64(min: u64, max: u64) -> Result<u64, RelayError> {
    if min >= max {
        return Ok(min);
    }
    let span = max - min + 1;
    let raw = u64::from_le_bytes(generate_csprng_bytes::<8>()?);
    Ok(min + (raw % span))
}

/// 统一工作区身份 key：`workspaceIdentity?.trim() || workspacePath`（对齐 `AGENTS.md`）。
pub fn canonical_workspace_key<'a>(
    workspace_identity: Option<&'a str>,
    workspace_path: &'a str,
) -> &'a str {
    workspace_identity
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(workspace_path)
}

/// 校验并脱敏 URL 中 userinfo 与敏感查询参数（`token`/`jwt`/`t`/`pass_hash`）。
pub fn redact_ws2_url(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return "***REDACTED_URL***".to_owned();
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let _ = parsed.set_username("REDACTED");
        let _ = parsed.set_password(None);
    }
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| {
            let lower = k.to_ascii_lowercase();
            if FORBIDDEN_QR_QUERY_KEYS.contains(&lower.as_str()) {
                (k.into_owned(), "***REDACTED***".to_owned())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();
    if !pairs.is_empty() {
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
    }
    parsed.set_fragment(None);
    parsed.to_string()
}

/// 对任意文本中的已知敏感 token 进行替换脱敏，供日志和错误展示复用。
pub fn redact_secret_in_text(text: &str, token: Option<&RedactedToken>) -> String {
    let mut out = text.to_owned();
    if let Some(tok) = token {
        let secret = tok.expose();
        if !secret.is_empty() {
            out = out.replace(secret, "***REDACTED***");
        }
    }
    out
}

/// 解析后的配对二维码提示参数（绝不含长期凭据或密钥）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingQrParams {
    pub origin: String,
    pub app_version: Option<String>,
    pub sid: Option<String>,
    pub mid: Option<String>,
    pub name: Option<String>,
    /// 一次性 CSPRNG 配对票据（短时有效，绝非长期 JWT 或静态鉴权密钥）。
    pub ticket: Option<String>,
}

/// 校验并规范化用户填写的自建中继（BYO-Relay）/ 局域网 / Tailscale 地址。
///
/// 允许：
/// - 公网/内网加密地址：`wss://...`、`https://...`；
/// - 回环、RFC 1918 局域网（`10/8`、`172.16/12`、`192.168/16`）与 Tailscale（`100.64/10`、`*.ts.net`、`fd7a:115c:a1e0::/48`）明文 `ws://...` / `http://...`。
///
/// 拒绝：空值、含 userinfo 凭据、含 `#fragment`、以及公网明文 `ws://` / `http://`。
pub fn normalize_byo_relay_url(raw: &str) -> Result<String, RelayError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(RelayError::InvalidUrl(
            "自建中继服务器 URL 不能为空".to_owned(),
        ));
    }
    let mut parsed = Url::parse(trimmed)
        .map_err(|error| RelayError::InvalidUrl(format!("无效的自建中继 URL：{error}")))?;
    if !matches!(parsed.scheme(), "wss" | "https" | "ws" | "http") {
        return Err(RelayError::InvalidUrl(
            "自建中继 URL 仅支持 wss://、https://、ws:// 或 http://".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(RelayError::InvalidUrl(
            "自建中继 URL 禁止携带 userinfo 凭据，请使用下方可选鉴权 Token 字段".to_owned(),
        ));
    }
    if parsed.fragment().is_some() || parsed.query().is_some() {
        return Err(RelayError::InvalidUrl(
            "自建中继 URL 禁止携带 query 参数或 #fragment".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| RelayError::InvalidUrl("自建中继 URL 缺少主机名".to_owned()))?;
    if matches!(parsed.scheme(), "ws" | "http") && !is_private_or_tailscale_host(host) {
        return Err(RelayError::InvalidUrl(
            "公网自建中继必须使用 wss:// 或 https://（仅局域网/回环/Tailscale 允许 ws:// 或 http://）"
                .to_owned(),
        ));
    }
    parsed.set_path("");
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok(parsed.to_string().trim_end_matches('/').to_owned())
}

/// 将自建中继地址（`ws://`/`wss://`/`http://`/`https://`）转换为配对二维码页使用的 HTTP(S) origin。
pub fn byo_relay_web_origin(relay_url: &str) -> Result<String, RelayError> {
    let normalized = normalize_byo_relay_url(relay_url)?;
    let mut url = Url::parse(&normalized)
        .map_err(|error| RelayError::InvalidUrl(format!("解析自建中继 URL 失败：{error}")))?;
    let http_scheme = match url.scheme() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        other => {
            return Err(RelayError::InvalidUrl(format!(
                "不支持的自建中继协议：{other}"
            )));
        }
    };
    let _ = url.set_scheme(http_scheme);
    Ok(url.origin().ascii_serialization())
}

/// 构造 V2 配对二维码 URL：`<origin>/remote/v4?app_version=<ver>&sid=<sid>&mid=<mid>&name=<hostname>`。
///
/// 严禁携带 `#` fragment 或 `t`/`token`/`jwt`/`pass_hash` 等任何凭据参数。
pub fn build_pairing_qr_url(
    origin: &str,
    app_version: &str,
    sid: &str,
    mid: &str,
    hostname: &str,
) -> Result<String, RelayError> {
    let trimmed = origin.trim();
    let mut url = Url::parse(trimmed)
        .map_err(|error| RelayError::InvalidUrl(format!("无效二维码 origin：{error}")))?;
    let mapped_scheme = match url.scheme() {
        "http" | "ws" => "http",
        "https" | "wss" => "https",
        _ => {
            return Err(RelayError::InvalidUrl(
                "配对二维码 origin 仅支持 http/https/ws/wss".to_owned(),
            ));
        }
    };
    let _ = url.set_scheme(mapped_scheme);
    let sid_trimmed = sid.trim();
    if sid_trimmed.is_empty() || sid_trimmed.len() > MAX_RELAY_ID_BYTES {
        return Err(RelayError::InvalidUrl(
            "device sid 必须非空且不超过 128 UTF-8 字节".to_owned(),
        ));
    }
    let mid_trimmed = mid.trim();
    if mid_trimmed.is_empty() || mid_trimmed.len() > MAX_RELAY_ID_BYTES {
        return Err(RelayError::InvalidUrl(
            "device mid 必须非空且不超过 128 UTF-8 字节".to_owned(),
        ));
    }
    // 强制清除任何残留 fragment 与旧 V1 凭据查询参数。
    url.set_fragment(None);
    url.set_path(RELAY_REMOTE_PAGE_PATH);
    url.query_pairs_mut()
        .clear()
        .append_pair("app_version", app_version.trim())
        .append_pair("sid", sid_trimmed)
        .append_pair("mid", mid_trimmed)
        .append_pair("name", hostname.trim());
    Ok(url.to_string())
}

/// 构造 BYO-Relay 自托管配对二维码 URL：编码用户填写的自建中继地址、设备路由与一次性 CSPRNG 配对票据。
///
/// 安全门禁：仅写入短时一次性配对票据 `ticket`，绝不写入长期 JWT、静态鉴权 Token 或 `#fragment`。
pub fn build_byo_pairing_qr_url(
    relay_url: &str,
    app_version: &str,
    sid: &str,
    mid: &str,
    hostname: &str,
    pairing_ticket: &str,
) -> Result<String, RelayError> {
    let ticket = pairing_ticket.trim();
    if ticket.is_empty()
        || ticket.len() > 64
        || !ticket
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(RelayError::InvalidUrl(
            "一次性配对票据必须为 1–64 位 ASCII 字母/数字".to_owned(),
        ));
    }
    let origin = byo_relay_web_origin(relay_url)?;
    let base = build_pairing_qr_url(&origin, app_version, sid, mid, hostname)?;
    let mut url = Url::parse(&base)
        .map_err(|error| RelayError::InvalidUrl(format!("构造 BYO 配对二维码失败：{error}")))?;
    url.query_pairs_mut().append_pair("ticket", ticket);
    Ok(url.to_string())
}

/// 校验并解析配对二维码 URL；含 `#` 或旧 V1/敏感参数时 fail-closed 拒绝。
pub fn parse_pairing_qr_url(raw: &str) -> Result<PairingQrParams, RelayError> {
    let trimmed = raw.trim();
    if trimmed.contains('#') {
        return Err(RelayError::ForbiddenQrParameter("#fragment".to_owned()));
    }
    let url = Url::parse(trimmed)
        .map_err(|error| RelayError::InvalidUrl(format!("解析二维码链接失败：{error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(RelayError::InvalidUrl(
            "配对二维码仅支持 http/https 协议".to_owned(),
        ));
    }
    let mut app_version = None;
    let mut sid = None;
    let mut mid = None;
    let mut name = None;
    let mut ticket = None;
    for (key, value) in url.query_pairs() {
        let lower = key.to_ascii_lowercase();
        if FORBIDDEN_QR_QUERY_KEYS.contains(&lower.as_str()) {
            return Err(RelayError::ForbiddenQrParameter(key.into_owned()));
        }
        let val = value.trim();
        let opt = (!val.is_empty()).then(|| val.to_owned());
        match key.as_ref() {
            "app_version" => app_version = opt,
            "sid" => sid = opt,
            "mid" => mid = opt,
            "name" => name = opt,
            "ticket" => ticket = opt,
            _ => {}
        }
    }
    let origin = url.origin().ascii_serialization();
    Ok(PairingQrParams {
        origin,
        app_version,
        sid,
        mid,
        name,
        ticket,
    })
}

fn is_loopback_host(host: &str) -> bool {
    let normalized = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    normalized.eq_ignore_ascii_case("localhost") || normalized == "127.0.0.1" || normalized == "::1"
}

/// 判断主机是否为回环、RFC 1918 局域网或 Tailscale（CGNAT `100.64.0.0/10` / `*.ts.net` / `fd7a:115c:a1e0::/48`）。
pub fn is_private_or_tailscale_host(host: &str) -> bool {
    if is_loopback_host(host) {
        return true;
    }
    let normalized = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
        .to_ascii_lowercase();
    if normalized.ends_with(".ts.net") || normalized.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = normalized.parse::<std::net::Ipv4Addr>() {
        let [a, b, _, _] = ip.octets();
        return ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || (a == 100 && (64..=127).contains(&b));
    }
    if let Ok(ip) = normalized.parse::<std::net::Ipv6Addr>() {
        let segs = ip.segments();
        return ip.is_loopback()
            || (segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0)
            || (segs[0] & 0xfe00) == 0xfc00;
    }
    false
}

/// 构造 Relay V2 WebSocket 连接地址：`<ws-origin>/api/v1/remote/ws2?token=...&mid=...`。
///
/// 安全约束：
/// - 严禁携带 URL userinfo（防止凭据混入日志/代理）；
/// - 除回环、RFC 1918 局域网与 Tailscale 主机外，严禁使用明文 `http://`/`ws://` 传输一次性 token。
pub fn build_ws2_url(
    endpoint_origin: &str,
    token: &RedactedToken,
    mid: &str,
    override_ws_url: Option<&str>,
) -> Result<String, RelayError> {
    if token.is_empty() {
        return Err(RelayError::AuthRequired("缺少一次性 ws2 token".to_owned()));
    }
    let mut url = if let Some(raw_override) = override_ws_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let parsed = Url::parse(raw_override)
            .map_err(|error| RelayError::InvalidUrl(format!("无效 WS 覆盖地址：{error}")))?;
        if !matches!(parsed.scheme(), "ws" | "wss") {
            return Err(RelayError::InvalidUrl(
                "WS 覆盖地址仅支持 ws:// 或 wss://".to_owned(),
            ));
        }
        parsed
    } else {
        let parsed = Url::parse(endpoint_origin.trim())
            .map_err(|error| RelayError::InvalidUrl(format!("无效 Relay origin：{error}")))?;
        let ws_scheme = match parsed.scheme() {
            "https" => "wss",
            "http" => "ws",
            "wss" => "wss",
            "ws" => "ws",
            other => {
                return Err(RelayError::InvalidUrl(format!(
                    "不支持的 Relay scheme：{other}"
                )));
            }
        };
        let mut ws_url = parsed;
        let _ = ws_url.set_scheme(ws_scheme);
        ws_url.set_path(RELAY_WS2_PATH);
        ws_url
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(RelayError::InvalidUrl(
            "Relay V2 WS 地址禁止携带 userinfo 凭据".to_owned(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| RelayError::InvalidUrl("Relay V2 WS 地址缺少主机名".to_owned()))?;
    if url.scheme() == "ws" && !is_private_or_tailscale_host(host) {
        return Err(RelayError::InvalidUrl(
            "公网 Relay V2 WS 地址必须使用 wss:// 加密传输".to_owned(),
        ));
    }
    url.set_fragment(None);
    {
        let mut qp = url.query_pairs_mut();
        qp.clear();
        qp.append_pair("token", token.expose());
        let trimmed_mid = mid.trim();
        if !trimmed_mid.is_empty() {
            qp.append_pair("mid", trimmed_mid);
        }
    }
    Ok(url.to_string())
}

/// IEEE 802.3 CRC32（与 `kernel/crates/cli/src/serve/http_ws.rs::crc32_ieee` 完全一致）。
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// 校验完整 `ws2` 载荷字节与期望 IEEE 802.3 CRC32 是否一致。
pub fn verify_ws2_crc32(payload: &[u8], expected_crc32: u32) -> bool {
    crc32_ieee(payload) == expected_crc32
}

/// 解码校验后的单个 `ws2` 分片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ws2Fragment {
    pub message_seq: u64,
    pub fragment_index: usize,
    pub fragment_count: usize,
    pub message_bytes: usize,
    pub crc32: u32,
    pub data: Vec<u8>,
}

/// 将原始字节按 `ws2` 协议编码为 Base64 + IEEE 802.3 CRC32 分片信封数组。
///
/// 每片序列化后的外层 JSON 严格 `<= max_envelope_bytes <= MAX_WS_FRAME_BYTES`（1 MiB）。
pub fn encode_ws2_fragments(
    message_seq: u64,
    payload: &[u8],
    max_envelope_bytes: usize,
) -> Result<Vec<Value>, RelayError> {
    encode_ws2_fragments_with_limits(
        message_seq,
        payload,
        max_envelope_bytes,
        MAX_MESSAGE_BYTES,
        MAX_FRAGMENTS,
    )
}

/// 支持自定义上限的 `ws2` 分片编码器（生产默认走 `encode_ws2_fragments`）。
pub fn encode_ws2_fragments_with_limits(
    message_seq: u64,
    payload: &[u8],
    max_envelope_bytes: usize,
    max_message_bytes: usize,
    max_fragments: usize,
) -> Result<Vec<Value>, RelayError> {
    if payload.len() > max_message_bytes {
        return Err(RelayError::MessageTooLarge {
            bytes: payload.len(),
            limit: max_message_bytes,
        });
    }
    let min_budget = FRAGMENT_ENVELOPE_OVERHEAD + 4;
    if max_envelope_bytes < min_budget || max_envelope_bytes > MAX_WS_FRAME_BYTES {
        return Err(RelayError::FrameTooLarge {
            bytes: max_envelope_bytes,
            limit: MAX_WS_FRAME_BYTES,
        });
    }
    let max_b64_len = max_envelope_bytes - FRAGMENT_ENVELOPE_OVERHEAD;
    let chunk_size = (max_b64_len / 4) * 3;
    if chunk_size == 0 {
        return Err(RelayError::FrameTooLarge {
            bytes: max_envelope_bytes,
            limit: MAX_WS_FRAME_BYTES,
        });
    }
    let total_bytes = payload.len();
    let crc = crc32_ieee(payload);
    if payload.is_empty() {
        let envelope = json!({
            "type": "data",
            "encoding": "base64",
            "messageSeq": message_seq,
            "fragmentIndex": 0,
            "fragmentCount": 1,
            "messageBytes": 0,
            "crc32": crc,
            "payload": "",
        });
        let encoded_len = serde_json::to_vec(&envelope)
            .map_err(|error| RelayError::Serialize(error.to_string()))?
            .len();
        if encoded_len > max_envelope_bytes {
            return Err(RelayError::FrameTooLarge {
                bytes: encoded_len,
                limit: max_envelope_bytes,
            });
        }
        return Ok(vec![envelope]);
    }
    let count = total_bytes.div_ceil(chunk_size);
    if count > max_fragments {
        return Err(RelayError::TooManyFragments {
            count,
            limit: max_fragments,
        });
    }
    let mut frames = Vec::with_capacity(count);
    for (index, chunk) in payload.chunks(chunk_size).enumerate() {
        let encoded = BASE64_STANDARD.encode(chunk);
        let envelope = json!({
            "type": "data",
            "encoding": "base64",
            "messageSeq": message_seq,
            "fragmentIndex": index,
            "fragmentCount": count,
            "messageBytes": total_bytes,
            "crc32": crc,
            "payload": encoded,
        });
        let serialized_len = serde_json::to_vec(&envelope)
            .map_err(|error| RelayError::Serialize(error.to_string()))?
            .len();
        if serialized_len > max_envelope_bytes || serialized_len > MAX_WS_FRAME_BYTES {
            return Err(RelayError::FrameTooLarge {
                bytes: serialized_len,
                limit: max_envelope_bytes.min(MAX_WS_FRAME_BYTES),
            });
        }
        frames.push(envelope);
    }
    Ok(frames)
}

/// 在 `JSON.parse` 前强制校验未压缩 UTF-8 `<= 1 MiB` 并解析单个 `ws2` 分片信封。
pub fn parse_ws2_fragment_json(raw_utf8: &[u8]) -> Result<Ws2Fragment, RelayError> {
    if raw_utf8.len() > MAX_WS_FRAME_BYTES {
        return Err(RelayError::FrameTooLarge {
            bytes: raw_utf8.len(),
            limit: MAX_WS_FRAME_BYTES,
        });
    }
    let value: Value = serde_json::from_slice(raw_utf8)
        .map_err(|error| RelayError::InvalidFrame(format!("JSON 解析失败：{error}")))?;
    parse_ws2_fragment(&value)
}

/// 从已解析 JSON 对象中严格提取 `ws2` Base64 分片（与 `http_ws.rs` 100% 互通）。
pub fn parse_ws2_fragment(value: &Value) -> Result<Ws2Fragment, RelayError> {
    parse_ws2_fragment_with_limits(value, MAX_MESSAGE_BYTES, MAX_FRAGMENTS)
}

/// 支持自定义上限的 `ws2` 分片解析器。
pub fn parse_ws2_fragment_with_limits(
    value: &Value,
    max_message_bytes: usize,
    max_fragments: usize,
) -> Result<Ws2Fragment, RelayError> {
    let msg_type = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 type 字段".to_owned()))?;
    if msg_type != "data" {
        return Err(RelayError::InvalidFrame(format!(
            "非 data 分片类型：{msg_type}"
        )));
    }
    if value.get("encoding").and_then(Value::as_str) != Some("base64") {
        return Err(RelayError::InvalidFrame(
            "分片 encoding 必须为 base64".to_owned(),
        ));
    }
    let message_seq = value
        .get("messageSeq")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 messageSeq".to_owned()))?;
    let fragment_index_u64 = value
        .get("fragmentIndex")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 fragmentIndex".to_owned()))?;
    let fragment_count_u64 = value
        .get("fragmentCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 fragmentCount".to_owned()))?;
    let message_bytes_u64 = value
        .get("messageBytes")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 messageBytes".to_owned()))?;
    let crc32_u64 = value
        .get("crc32")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 crc32".to_owned()))?;
    let crc32 = u32::try_from(crc32_u64)
        .map_err(|_| RelayError::InvalidFrame("crc32 超出 u32 范围".to_owned()))?;
    let fragment_index = usize::try_from(fragment_index_u64)
        .map_err(|_| RelayError::InvalidFrame("fragmentIndex 溢出".to_owned()))?;
    let fragment_count = usize::try_from(fragment_count_u64)
        .map_err(|_| RelayError::InvalidFrame("fragmentCount 溢出".to_owned()))?;
    let message_bytes = usize::try_from(message_bytes_u64)
        .map_err(|_| RelayError::InvalidFrame("messageBytes 溢出".to_owned()))?;

    if fragment_count == 0 {
        return Err(RelayError::InvalidFrame(
            "fragmentCount 必须 >= 1".to_owned(),
        ));
    }
    if fragment_count > max_fragments {
        return Err(RelayError::TooManyFragments {
            count: fragment_count,
            limit: max_fragments,
        });
    }
    if fragment_index >= fragment_count {
        return Err(RelayError::InvalidFrame(
            "fragmentIndex 必须小于 fragmentCount".to_owned(),
        ));
    }
    if message_bytes > max_message_bytes {
        return Err(RelayError::MessageTooLarge {
            bytes: message_bytes,
            limit: max_message_bytes,
        });
    }
    if message_bytes == 0 && fragment_count != 1 {
        return Err(RelayError::InvalidFrame(
            "空载荷必须为单分片（fragmentCount == 1）".to_owned(),
        ));
    }
    let b64 = value
        .get("payload")
        .and_then(Value::as_str)
        .ok_or_else(|| RelayError::InvalidFrame("缺少 payload Base64 字符串".to_owned()))?;
    if b64.len() > MAX_WS_FRAME_BYTES {
        return Err(RelayError::FrameTooLarge {
            bytes: b64.len(),
            limit: MAX_WS_FRAME_BYTES,
        });
    }
    let data = BASE64_STANDARD
        .decode(b64)
        .map_err(|error| RelayError::InvalidBase64(error.to_string()))?;
    if message_bytes == 0 && !data.is_empty() {
        return Err(RelayError::InvalidFrame(
            "空载荷分片数据必须为空".to_owned(),
        ));
    }
    if data.len() > message_bytes {
        return Err(RelayError::InvalidFrame(
            "单个分片字节数超过声明的 messageBytes".to_owned(),
        ));
    }
    Ok(Ws2Fragment {
        message_seq,
        fragment_index,
        fragment_count,
        message_bytes,
        crc32,
        data,
    })
}

struct PendingAssembly {
    fragment_count: usize,
    message_bytes: usize,
    crc32: u32,
    started_at_ms: u64,
    received_count: usize,
    staged_bytes: usize,
    chunks: Vec<Option<Vec<u8>>>,
}

/// 带超时与内存上限保护的 `ws2` 分片接收重组表。
pub struct Ws2Reassembler {
    max_pending_messages: usize,
    max_total_staged_bytes: usize,
    max_fragments: usize,
    assembly_timeout_ms: u64,
    total_staged_bytes: usize,
    pending: BTreeMap<u64, PendingAssembly>,
}

impl Default for Ws2Reassembler {
    fn default() -> Self {
        Self::new(
            MAX_STAGING_MESSAGES,
            MAX_STAGED_BYTES,
            MAX_FRAGMENTS,
            ASSEMBLY_TIMEOUT_MS,
        )
    }
}

impl Ws2Reassembler {
    pub fn new(
        max_pending_messages: usize,
        max_total_staged_bytes: usize,
        max_fragments: usize,
        assembly_timeout_ms: u64,
    ) -> Self {
        Self {
            max_pending_messages: max_pending_messages.max(1),
            max_total_staged_bytes: max_total_staged_bytes.max(1),
            max_fragments: max_fragments.max(1),
            assembly_timeout_ms,
            total_staged_bytes: 0,
            pending: BTreeMap::new(),
        }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn staged_bytes(&self) -> usize {
        self.total_staged_bytes
    }

    /// 清理所有已超时的分片暂存项，返回被清理的消息序号列表。
    pub fn evict_expired(&mut self, now_ms: u64) -> Vec<u64> {
        let expired: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, entry)| {
                now_ms.saturating_sub(entry.started_at_ms) >= self.assembly_timeout_ms
            })
            .map(|(seq, _)| *seq)
            .collect();
        for seq in &expired {
            self.remove_entry(*seq);
        }
        expired
    }

    /// 在 `replay-reset`、连接换代或断连时清空所有未完成重组缓存。
    pub fn reset(&mut self) {
        self.pending.clear();
        self.total_staged_bytes = 0;
    }

    fn remove_entry(&mut self, message_seq: u64) {
        if let Some(entry) = self.pending.remove(&message_seq) {
            self.total_staged_bytes = self.total_staged_bytes.saturating_sub(entry.staged_bytes);
        }
    }

    /// 推入一个已校验的分片；收齐并验证总长与 IEEE 802.3 CRC32 后返回完整字节。
    pub fn push(
        &mut self,
        fragment: Ws2Fragment,
        now_ms: u64,
    ) -> Result<Option<Vec<u8>>, RelayError> {
        self.evict_expired(now_ms);
        if fragment.fragment_count == 0 || fragment.fragment_count > self.max_fragments {
            return Err(RelayError::TooManyFragments {
                count: fragment.fragment_count,
                limit: self.max_fragments,
            });
        }
        if fragment.fragment_index >= fragment.fragment_count {
            return Err(RelayError::InvalidFrame(
                "fragmentIndex 超出 fragmentCount".to_owned(),
            ));
        }

        // 单片快速路径：避免不必要地写入暂存表。
        if fragment.fragment_count == 1 && !self.pending.contains_key(&fragment.message_seq) {
            if fragment.data.len() != fragment.message_bytes {
                return Err(RelayError::InvalidFrame(
                    "单片载荷长度与 messageBytes 不一致".to_owned(),
                ));
            }
            let actual_crc = crc32_ieee(&fragment.data);
            if actual_crc != fragment.crc32 {
                return Err(RelayError::CrcMismatch {
                    expected: fragment.crc32,
                    actual: actual_crc,
                });
            }
            return Ok(Some(fragment.data));
        }

        let seq = fragment.message_seq;
        if !self.pending.contains_key(&seq) {
            if self.pending.len() >= self.max_pending_messages {
                return Err(RelayError::StagingOverflow(format!(
                    "并发分片消息数达到上限 {}",
                    self.max_pending_messages
                )));
            }
            if self.total_staged_bytes.saturating_add(fragment.data.len())
                > self.max_total_staged_bytes
            {
                return Err(RelayError::StagingOverflow(format!(
                    "总暂存字节超出上限 {}",
                    self.max_total_staged_bytes
                )));
            }
            self.pending.insert(
                seq,
                PendingAssembly {
                    fragment_count: fragment.fragment_count,
                    message_bytes: fragment.message_bytes,
                    crc32: fragment.crc32,
                    started_at_ms: now_ms,
                    received_count: 0,
                    staged_bytes: 0,
                    chunks: vec![None; fragment.fragment_count],
                },
            );
        }

        let meta_mismatch = self.pending.get(&seq).is_some_and(|entry| {
            entry.fragment_count != fragment.fragment_count
                || entry.message_bytes != fragment.message_bytes
                || entry.crc32 != fragment.crc32
        });
        if meta_mismatch {
            self.remove_entry(seq);
            return Err(RelayError::FragmentMetadataConflict { message_seq: seq });
        }

        let existing_same = self
            .pending
            .get(&seq)
            .and_then(|entry| entry.chunks.get(fragment.fragment_index))
            .and_then(Option::as_deref);
        if let Some(prev) = existing_same {
            // 同索引重复片幂等忽略；内容不一致则按冲突丢弃整个暂存批次。
            if prev == fragment.data.as_slice() {
                return Ok(None);
            }
            self.remove_entry(seq);
            return Err(RelayError::FragmentMetadataConflict { message_seq: seq });
        }

        if self.total_staged_bytes.saturating_add(fragment.data.len()) > self.max_total_staged_bytes
        {
            self.remove_entry(seq);
            return Err(RelayError::StagingOverflow(format!(
                "总暂存字节超出上限 {}",
                self.max_total_staged_bytes
            )));
        }

        let complete = {
            let Some(entry) = self.pending.get_mut(&seq) else {
                return Err(RelayError::InvalidFrame("分片暂存项意外缺失".to_owned()));
            };
            let next_staged = entry.staged_bytes.saturating_add(fragment.data.len());
            if next_staged > entry.message_bytes {
                self.remove_entry(seq);
                return Err(RelayError::InvalidFrame(
                    "分片累计字节超出声明的 messageBytes".to_owned(),
                ));
            }
            entry.staged_bytes = next_staged;
            self.total_staged_bytes = self.total_staged_bytes.saturating_add(fragment.data.len());
            entry.chunks[fragment.fragment_index] = Some(fragment.data);
            entry.received_count += 1;
            entry.received_count == entry.fragment_count
        };

        if !complete {
            return Ok(None);
        }

        let Some(entry) = self.pending.remove(&seq) else {
            return Err(RelayError::InvalidFrame("完整分片暂存项丢失".to_owned()));
        };
        self.total_staged_bytes = self.total_staged_bytes.saturating_sub(entry.staged_bytes);
        if entry.staged_bytes != entry.message_bytes {
            return Err(RelayError::InvalidFrame(
                "重组后字节数与 messageBytes 不一致".to_owned(),
            ));
        }

        let mut assembled = Vec::with_capacity(entry.message_bytes);
        for chunk in entry.chunks {
            let Some(bytes) = chunk else {
                return Err(RelayError::InvalidFrame("重组时发现缺失分片".to_owned()));
            };
            assembled.extend_from_slice(&bytes);
        }
        let actual_crc = crc32_ieee(&assembled);
        if actual_crc != entry.crc32 {
            return Err(RelayError::CrcMismatch {
                expected: entry.crc32,
                actual: actual_crc,
            });
        }
        Ok(Some(assembled))
    }
}

/// 校验后的 `ws2` 服务端入站消息类型（对齐 `protocol.rs` 与 `relay-v2-pairing.md`）。
#[derive(Debug, Clone, PartialEq)]
pub enum Ws2InboundFrame {
    Welcome {
        log_epoch: String,
        reset: bool,
        latest_seq: u64,
        replayed_count: u64,
    },
    ResumeAck {
        log_epoch: String,
        reset: bool,
        latest_seq: u64,
        replayed_count: u64,
    },
    ReplayReset {
        log_epoch: String,
        reset: bool,
        latest_seq: u64,
        replayed_count: u64,
    },
    Event {
        profile: RelayLinkSemantics,
        log_epoch: String,
        seq: u64,
        kind: String,
        payload: Value,
        crc32: u32,
    },
    Pong {
        ts_ms: Option<u64>,
    },
    AuthAck {
        device_sid: String,
        terminal_sid: Option<String>,
        pair_status: String,
        server_ts: Option<u64>,
    },
    PairStatusAck {
        terminal_sid: Option<String>,
        pair_status: String,
        server_ts: Option<u64>,
    },
    FragmentData(Ws2Fragment),
    OpaqueRelayData {
        payload: Value,
        server_ts: Option<u64>,
    },
    Error {
        code: Option<String>,
        message: Option<String>,
    },
}

/// 解析来自 `/api/v1/remote/ws2` 的文本 JSON（在解析前硬闸 `<= 1 MiB`）。
pub fn parse_ws2_inbound_json(raw_utf8: &[u8]) -> Result<Ws2InboundFrame, RelayError> {
    if raw_utf8.len() > MAX_WS_FRAME_BYTES {
        return Err(RelayError::FrameTooLarge {
            bytes: raw_utf8.len(),
            limit: MAX_WS_FRAME_BYTES,
        });
    }
    let value: Value = serde_json::from_slice(raw_utf8)
        .map_err(|error| RelayError::InvalidFrame(format!("JSON 解析失败：{error}")))?;
    let msg_type = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match msg_type {
        "welcome" => Ok(Ws2InboundFrame::Welcome {
            log_epoch: req_str(&value, "logEpoch")?,
            reset: value.get("reset").and_then(Value::as_bool).unwrap_or(false),
            latest_seq: value.get("latestSeq").and_then(Value::as_u64).unwrap_or(0),
            replayed_count: value
                .get("replayedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        }),
        "resume-ack" => Ok(Ws2InboundFrame::ResumeAck {
            log_epoch: req_str(&value, "logEpoch")?,
            reset: value.get("reset").and_then(Value::as_bool).unwrap_or(false),
            latest_seq: value.get("latestSeq").and_then(Value::as_u64).unwrap_or(0),
            replayed_count: value
                .get("replayedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        }),
        "replay-reset" => Ok(Ws2InboundFrame::ReplayReset {
            log_epoch: req_str(&value, "logEpoch")?,
            reset: value.get("reset").and_then(Value::as_bool).unwrap_or(true),
            latest_seq: value.get("latestSeq").and_then(Value::as_u64).unwrap_or(0),
            replayed_count: value
                .get("replayedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        }),
        "event" => {
            let profile_raw = req_str(&value, "profile")?;
            let profile = RelayLinkSemantics::from_profile(&profile_raw)
                .ok_or_else(|| RelayError::InvalidFrame(format!("未知 profile：{profile_raw}")))?;
            if profile != RelayLinkSemantics::WebRemoteReplayable {
                return Err(RelayError::SemanticsMismatch {
                    expected: RelayLinkSemantics::WebRemoteReplayable,
                    actual: profile,
                });
            }
            let log_epoch = req_str(&value, "logEpoch")?;
            let seq = value
                .get("seq")
                .and_then(Value::as_u64)
                .ok_or_else(|| RelayError::InvalidFrame("event 缺少 seq".to_owned()))?;
            let kind = req_str(&value, "kind")?;
            let payload = value.get("payload").cloned().unwrap_or(Value::Null);
            let crc_u64 = value
                .get("crc32")
                .and_then(Value::as_u64)
                .ok_or_else(|| RelayError::InvalidFrame("event 缺少 crc32".to_owned()))?;
            let crc32 = u32::try_from(crc_u64)
                .map_err(|_| RelayError::InvalidFrame("event crc32 溢出".to_owned()))?;
            let payload_bytes = serde_json::to_vec(&payload)
                .map_err(|error| RelayError::Serialize(error.to_string()))?;
            let actual_crc = crc32_ieee(&payload_bytes);
            if actual_crc != crc32 {
                return Err(RelayError::CrcMismatch {
                    expected: crc32,
                    actual: actual_crc,
                });
            }
            Ok(Ws2InboundFrame::Event {
                profile,
                log_epoch,
                seq,
                kind,
                payload,
                crc32,
            })
        }
        "pong" => Ok(Ws2InboundFrame::Pong {
            ts_ms: value.get("ts").and_then(Value::as_u64),
        }),
        "auth_ack" => Ok(Ws2InboundFrame::AuthAck {
            device_sid: req_str(&value, "device_sid")?,
            terminal_sid: opt_non_empty_str(&value, "terminal_sid"),
            pair_status: parse_pair_status(&value)?,
            server_ts: opt_unix_seconds(&value, "server_ts")?,
        }),
        "pair_status_ack" => Ok(Ws2InboundFrame::PairStatusAck {
            terminal_sid: opt_non_empty_str(&value, "terminal_sid"),
            pair_status: parse_pair_status(&value)?,
            server_ts: opt_unix_seconds(&value, "server_ts")?,
        }),
        "data" => {
            if value.get("encoding").and_then(Value::as_str) == Some("base64") {
                Ok(Ws2InboundFrame::FragmentData(parse_ws2_fragment(&value)?))
            } else if let Some(payload) = value.get("payload") {
                Ok(Ws2InboundFrame::OpaqueRelayData {
                    payload: payload.clone(),
                    server_ts: opt_unix_seconds(&value, "server_ts")?,
                })
            } else {
                Err(RelayError::InvalidFrame("data 帧缺少 payload".to_owned()))
            }
        }
        "error" => Ok(Ws2InboundFrame::Error {
            code: opt_non_empty_str(&value, "code"),
            message: opt_non_empty_str(&value, "message"),
        }),
        other => Err(RelayError::InvalidFrame(format!(
            "未知的 ws2 帧类型：{other}"
        ))),
    }
}

fn req_str(value: &Value, key: &str) -> Result<String, RelayError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| RelayError::InvalidFrame(format!("缺少非空字符串字段 {key}")))
}

fn opt_non_empty_str(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_pair_status(value: &Value) -> Result<String, RelayError> {
    let status = req_str(value, "pair_status")?;
    if status != "waiting" && status != "matched" {
        return Err(RelayError::InvalidFrame(format!(
            "非法 pair_status：{status}"
        )));
    }
    Ok(status)
}

fn opt_unix_seconds(value: &Value, key: &str) -> Result<Option<u64>, RelayError> {
    let Some(raw) = value.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let ts = raw
        .as_u64()
        .ok_or_else(|| RelayError::InvalidFrame(format!("{key} 必须是非负整数 Unix 秒")))?;
    if ts > MAX_UNIX_SECONDS {
        return Err(RelayError::InvalidTimestamp(ts));
    }
    Ok(Some(ts))
}

/// 构造 `auth_init` 帧（仅携带 `device_sid`、可选 `meta` 与秒级 `client_ts`，绝不携带 `role`）。
pub fn build_auth_init_frame(
    device_sid: &str,
    name: Option<&str>,
    platform: Option<&str>,
    version: Option<&str>,
    client_ts_secs: u64,
) -> Result<Value, RelayError> {
    let sid = device_sid.trim();
    if sid.is_empty() || sid.len() > MAX_RELAY_ID_BYTES {
        return Err(RelayError::InvalidFrame(
            "auth_init device_sid 必须非空且 <= 128 UTF-8 字节".to_owned(),
        ));
    }
    if client_ts_secs > MAX_UNIX_SECONDS {
        return Err(RelayError::InvalidTimestamp(client_ts_secs));
    }
    let mut meta = serde_json::Map::new();
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        meta.insert("name".to_owned(), json!(n));
    }
    if let Some(p) = platform.map(str::trim).filter(|s| !s.is_empty()) {
        meta.insert("platform".to_owned(), json!(p));
    }
    if let Some(v) = version.map(str::trim).filter(|s| !s.is_empty()) {
        meta.insert("version".to_owned(), json!(v));
    }
    Ok(json!({
        "type": "auth_init",
        "device_sid": sid,
        "meta": Value::Object(meta),
        "client_ts": client_ts_secs,
    }))
}

/// 构造心跳 `pair_status_query` 帧（不携带 `device_sid`，秒级 `client_ts`）。
pub fn build_pair_status_query_frame(client_ts_secs: u64) -> Result<Value, RelayError> {
    if client_ts_secs > MAX_UNIX_SECONDS {
        return Err(RelayError::InvalidTimestamp(client_ts_secs));
    }
    Ok(json!({
        "type": "pair_status_query",
        "client_ts": client_ts_secs,
    }))
}

/// `web-remote-replayable` 事件重放与 ACK 游标状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayCursor {
    profile: RelayLinkSemantics,
    pub log_epoch: Option<String>,
    pub last_seq: u64,
    pub last_ack_seq: u64,
    pub reset_count: u64,
    pub needs_snapshot_reset: bool,
    pub needs_gap_resume: bool,
}

impl Default for ReplayCursor {
    fn default() -> Self {
        Self::new()
    }
}

impl ReplayCursor {
    pub fn new() -> Self {
        Self {
            profile: RelayLinkSemantics::WebRemoteReplayable,
            log_epoch: None,
            last_seq: 0,
            last_ack_seq: 0,
            reset_count: 0,
            needs_snapshot_reset: false,
            needs_gap_resume: false,
        }
    }

    pub const fn profile(&self) -> RelayLinkSemantics {
        self.profile
    }

    /// 处理 `welcome` 或 `resume-ack` 头：若 `reset = true` 或代际变化则清零水位并要求重同步快照。
    pub fn on_replay_header(
        &mut self,
        log_epoch: &str,
        reset: bool,
        latest_seq: u64,
        replayed_count: u64,
        reassembler: &mut Ws2Reassembler,
    ) {
        let epoch_changed = self.log_epoch.as_deref().is_some_and(|e| e != log_epoch);
        self.log_epoch = Some(log_epoch.to_owned());
        if reset || epoch_changed {
            self.last_seq = 0;
            self.reset_count = self.reset_count.saturating_add(1);
            self.needs_snapshot_reset = true;
            self.needs_gap_resume = false;
            reassembler.reset();
        } else if replayed_count == 0 && latest_seq >= self.last_seq {
            // 与 `web_assets.rs` 严格单调游标策略对齐：无补发时推进至服务端最新水位。
            self.last_seq = latest_seq;
            self.needs_gap_resume = false;
        }
    }

    /// 处理 `replay-reset` 通知：清空本地分片暂存与水位游标，标记需拉取新快照。
    pub fn on_replay_reset(&mut self, new_epoch: &str, reassembler: &mut Ws2Reassembler) {
        self.log_epoch = Some(new_epoch.to_owned());
        self.last_seq = 0;
        self.reset_count = self.reset_count.saturating_add(1);
        self.needs_snapshot_reset = true;
        self.needs_gap_resume = false;
        reassembler.reset();
    }

    /// 推进单条已通过 CRC32 校验的 `event`；返回 `true` 表示事件被接受（非重复/旧代际）。
    pub fn accept_event(&mut self, log_epoch: &str, seq: u64) -> bool {
        if let Some(current_epoch) = self.log_epoch.as_deref()
            && current_epoch != log_epoch
        {
            self.needs_gap_resume = true;
            return false;
        }
        if self.log_epoch.is_none() {
            self.log_epoch = Some(log_epoch.to_owned());
        }
        if seq <= self.last_seq {
            return false;
        }
        if self.last_seq > 0 && seq > self.last_seq.saturating_add(1) {
            // 检测到缺口：不跳步推进游标，触发一次 `resume` 补齐。
            self.needs_gap_resume = true;
            return false;
        }
        self.last_seq = seq;
        self.needs_gap_resume = false;
        true
    }

    /// 快照替换完成后清除待重置标志。
    pub fn acknowledge_snapshot_reset(&mut self) {
        self.needs_snapshot_reset = false;
    }

    /// 记录 cumulative `rpc-frame-ack` 游标（仅单调前进）。
    pub fn record_ack(&mut self, message_seq: u64) {
        if message_seq > self.last_ack_seq {
            self.last_ack_seq = message_seq;
        }
    }

    /// 构造 `ws2` 的 `resume` 请求帧。
    pub fn build_resume_frame(&self) -> Value {
        json!({
            "type": "resume",
            "logEpoch": self.log_epoch.as_deref().unwrap_or(""),
            "lastSeq": self.last_seq,
        })
    }

    /// 构造 `ws2` 的 `rpc-frame-ack` 确认帧。
    pub fn build_ack_frame(&self, message_seq: u64) -> Value {
        json!({
            "type": "rpc-frame-ack",
            "ackMessageSeq": message_seq,
        })
    }
}

/// 鉴权门禁状态：HTTP 401 时停机并报 `auth-required`，不触发全局登出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayAuthGate {
    Ready,
    AuthRequired { reason: String },
}

/// 桌面端 Relay V2 连接状态机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayConnectionState {
    Idle,
    Connecting,
    Authenticating,
    WaitingTerminal,
    Paired,
    Reconnecting {
        attempt: u32,
        next_retry_at_ms: u64,
        delay_ms: u64,
    },
    AuthRequired,
    Kicked,
    Error(String),
}

/// 弱网指数退避、心跳与 `KICKED` 重连策略。
#[derive(Debug, Clone)]
pub struct RelayReconnectPolicy {
    pub attempt: u32,
    pub last_ack_ms: Option<u64>,
    pub last_kicked_at_ms: Option<u64>,
    pub kicked_count_in_window: u32,
}

impl Default for RelayReconnectPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayReconnectPolicy {
    pub fn new() -> Self {
        Self {
            attempt: 0,
            last_ack_ms: None,
            last_kicked_at_ms: None,
            kicked_count_in_window: 0,
        }
    }

    /// 采样下一轮 `pair_status_query` 心跳间隔（4–6 秒）。
    pub fn next_heartbeat_delay_ms(&self) -> u64 {
        sample_range_u64(HEARTBEAT_MIN_MS, HEARTBEAT_MAX_MS).unwrap_or(HEARTBEAT_BASE_MS)
    }

    /// 判断独立 15 秒 ACK watchdog 是否超时。
    pub fn is_ack_timed_out(&self, now_ms: u64) -> bool {
        self.last_ack_ms
            .is_some_and(|last| now_ms.saturating_sub(last) >= ACK_WATCHDOG_MS)
    }

    /// 收到 `auth_ack` 或 `pair_status_ack` 后清零退避计数并刷新 ACK 时间。
    pub fn on_auth_or_pair_ack(&mut self, now_ms: u64) {
        self.attempt = 0;
        self.last_ack_ms = Some(now_ms);
    }

    /// 纯函数计算第 `attempt` 次退避基准值（1s × 2^attempt，封顶 30s）。
    pub fn base_backoff_ms(attempt: u32) -> u64 {
        let shift = attempt.min(10);
        BACKOFF_BASE_MS
            .saturating_mul(1u64 << shift)
            .min(BACKOFF_MAX_MS)
    }

    /// 计算带 ±20% jitter 的下一次网络/5xx 指数退避重连状态。
    pub fn next_network_retry(&mut self, now_ms: u64) -> RelayConnectionState {
        let base = Self::base_backoff_ms(self.attempt);
        let lo = (base * 80) / 100;
        let hi = (base * 120) / 100;
        let delay_ms = sample_range_u64(lo, hi.min(BACKOFF_MAX_MS)).unwrap_or(base);
        let current_attempt = self.attempt;
        self.attempt = self.attempt.saturating_add(1);
        RelayConnectionState::Reconnecting {
            attempt: current_attempt,
            next_retry_at_ms: now_ms.saturating_add(delay_ms),
            delay_ms,
        }
    }

    /// 处理 HTTP 401：立即停机并进入 `AuthRequired`，禁止自动重连。
    pub fn on_http_401(&mut self) -> (RelayConnectionState, RelayAuthGate) {
        self.attempt = 0;
        self.last_ack_ms = None;
        (
            RelayConnectionState::AuthRequired,
            RelayAuthGate::AuthRequired {
                reason: "登录凭据已失效或未登录（HTTP 401）".to_owned(),
            },
        )
    }

    /// 处理服务端 `KICKED`：60 秒内最多允许 1 次 2–5 秒延迟恢复，第二次置 `Kicked`。
    pub fn on_kicked(&mut self, now_ms: u64) -> RelayConnectionState {
        let within_window = self
            .last_kicked_at_ms
            .is_some_and(|prev| now_ms.saturating_sub(prev) < KICKED_WINDOW_MS);
        if within_window {
            self.kicked_count_in_window = self.kicked_count_in_window.saturating_add(1);
        } else {
            self.kicked_count_in_window = 1;
            self.last_kicked_at_ms = Some(now_ms);
        }
        if self.kicked_count_in_window >= 2 {
            return RelayConnectionState::Kicked;
        }
        let delay_ms = sample_range_u64(KICKED_RETRY_MIN_MS, KICKED_RETRY_MAX_MS).unwrap_or(3_000);
        RelayConnectionState::Reconnecting {
            attempt: self.attempt,
            next_retry_at_ms: now_ms.saturating_add(delay_ms),
            delay_ms,
        }
    }
}

/// 一次配对会话（配对码与一次性令牌全部来自 CSPRNG，二维码中绝不包含令牌）。
#[derive(Clone, PartialEq, Eq)]
pub struct RelayPairingSession {
    pub pairing_code: String,
    pub device_sid: String,
    pub device_mid: String,
    pub device_name: String,
    pub ephemeral_token: RedactedToken,
    pub qr_url: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

impl fmt::Debug for RelayPairingSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayPairingSession")
            .field("pairing_code", &self.pairing_code)
            .field("device_sid", &self.device_sid)
            .field("device_mid", &self.device_mid)
            .field("device_name", &self.device_name)
            .field("ephemeral_token", &self.ephemeral_token)
            .field("qr_url", &self.qr_url)
            .field("created_at_ms", &self.created_at_ms)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

impl RelayPairingSession {
    /// 创建带 CSPRNG 配对码与一次性令牌的配对会话。
    pub fn create(
        web_origin: &str,
        app_version: &str,
        device_sid: Option<String>,
        device_mid: &str,
        device_name: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<Self, RelayError> {
        let sid = match device_sid
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        {
            Some(existing) => existing,
            None => generate_device_sid()?,
        };
        let pairing_code = generate_pairing_code()?;
        let ephemeral_token = generate_device_token()?;
        let qr_url = build_pairing_qr_url(web_origin, app_version, &sid, device_mid, device_name)?;
        Ok(Self {
            pairing_code,
            device_sid: sid,
            device_mid: device_mid.trim().to_owned(),
            device_name: device_name.trim().to_owned(),
            ephemeral_token,
            qr_url,
            created_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(ttl_ms),
        })
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    pub fn remaining_secs(&self, now_ms: u64) -> u64 {
        self.expires_at_ms.saturating_sub(now_ms).div_ceil(1_000)
    }

    /// 安全展示字符串（仅显示脱敏 token 预览，绝不泄露完整凭据）。
    pub fn redacted_summary(&self) -> String {
        format!(
            "sid={} mid={} code={} token={}",
            self.device_sid,
            self.device_mid,
            self.pairing_code,
            self.ephemeral_token.masked_preview()
        )
    }
}

/// 若会话已过期则就地清理，返回是否触发了清理。
pub fn cleanup_expired_pairing(slot: &mut Option<RelayPairingSession>, now_ms: u64) -> bool {
    if slot
        .as_ref()
        .is_some_and(|session| session.is_expired(now_ms))
    {
        *slot = None;
        true
    } else {
        false
    }
}

/// 已配对的手机终端设备。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub terminal_sid: String,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub paired_at_ms: u64,
    pub last_seen_ms: u64,
    pub online: bool,
    pub workspace_key: Option<String>,
    pub remote_session_id: Option<String>,
    pub link_semantics: RelayLinkSemantics,
}

/// 手机远控 attachment 绑定项（复用桌面已有 Host attachment，零新建内核进程）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayAttachmentBinding {
    pub connection_id: String,
    pub terminal_sid: String,
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub remote_session_id: String,
    pub link_semantics: RelayLinkSemantics,
    pub created_at_ms: u64,
}

/// 按 `workspaceIdentity?.trim() || workspacePath` 与 `remoteSessionId` 管理的手机 attachment 表。
///
/// 强制约束：仅接受 `RelayLinkSemantics::WebRemoteReplayable`，禁止混入 `DesktopContinuous`。
#[derive(Debug, Default, Clone)]
pub struct RelayAttachmentRegistry {
    bindings: BTreeMap<String, RelayAttachmentBinding>,
}

impl RelayAttachmentRegistry {
    pub fn new() -> Self {
        Self {
            bindings: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// 绑定一个手机连接到桌面已有 Host attachment；严禁混入 `DesktopContinuous` 语义。
    #[expect(
        clippy::too_many_arguments,
        reason = "对外绑定契约显式要求全部身份隔离、会话与 link_semantics 参数"
    )]
    pub fn bind(
        &mut self,
        connection_id: &str,
        terminal_sid: &str,
        workspace_identity: Option<&str>,
        workspace_path: &str,
        remote_session_id: &str,
        link_semantics: RelayLinkSemantics,
        now_ms: u64,
    ) -> Result<RelayAttachmentBinding, RelayError> {
        if link_semantics != RelayLinkSemantics::WebRemoteReplayable {
            return Err(RelayError::SemanticsMismatch {
                expected: RelayLinkSemantics::WebRemoteReplayable,
                actual: link_semantics,
            });
        }
        let conn = connection_id.trim();
        let t_sid = terminal_sid.trim();
        let path = workspace_path.trim();
        let r_sid = remote_session_id.trim();
        if conn.is_empty() || t_sid.is_empty() || path.is_empty() || r_sid.is_empty() {
            return Err(RelayError::InvalidBinding(
                "connectionId / terminalSid / workspacePath / remoteSessionId 均不能为空"
                    .to_owned(),
            ));
        }
        let normalized_identity = workspace_identity
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let key = canonical_workspace_key(normalized_identity.as_deref(), path).to_owned();
        let binding = RelayAttachmentBinding {
            connection_id: conn.to_owned(),
            terminal_sid: t_sid.to_owned(),
            workspace_key: key,
            workspace_path: path.to_owned(),
            workspace_identity: normalized_identity,
            remote_session_id: r_sid.to_owned(),
            link_semantics,
            created_at_ms: now_ms,
        };
        self.bindings.insert(conn.to_owned(), binding.clone());
        Ok(binding)
    }

    pub fn get_by_connection(&self, connection_id: &str) -> Option<&RelayAttachmentBinding> {
        self.bindings.get(connection_id.trim())
    }

    /// 按规范化 `workspace_key`（`workspaceIdentity || workspacePath`）过滤绑定列表。
    pub fn connections_for_workspace(
        &self,
        workspace_identity: Option<&str>,
        workspace_path: &str,
    ) -> Vec<&RelayAttachmentBinding> {
        let target_key = canonical_workspace_key(workspace_identity, workspace_path);
        self.bindings
            .values()
            .filter(|binding| binding.workspace_key == target_key)
            .collect()
    }

    /// 按 `connection_id` 解除绑定。
    pub fn unbind(&mut self, connection_id: &str) -> Option<RelayAttachmentBinding> {
        self.bindings.remove(connection_id.trim())
    }

    /// 吊销指定手机设备的所有 attachment 绑定（不影响桌面 `desktop-continuous` 会话）。
    pub fn revoke_device(&mut self, terminal_sid: &str) -> usize {
        let target = terminal_sid.trim();
        let before = self.bindings.len();
        self.bindings
            .retain(|_, binding| binding.terminal_sid != target);
        before.saturating_sub(self.bindings.len())
    }

    pub fn clear(&mut self) {
        self.bindings.clear();
    }
}

/// Relay V2 HTTP API 返回的设备记录（忽略服务端未来新增的未知字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayDeviceRecord {
    pub device_sid: String,
    pub device_mid: String,
    pub online: bool,
    pub created_at: u64,
    pub meta_name: Option<String>,
    pub meta_platform: Option<String>,
    pub meta_version: Option<String>,
}

/// Relay V2 HTTP API 签发的一次性令牌。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayIssuedToken {
    pub token: RedactedToken,
    pub expires_in_secs: u64,
}

/// Relay V2 HTTP 控制面客户端（复用 `crate::http::HttpTransport`，不发送 `X-Device-ID`）。
pub struct RelayHttpClient<'a> {
    transport: &'a dyn HttpTransport,
    endpoint_origin: String,
}

impl<'a> RelayHttpClient<'a> {
    pub fn new(transport: &'a dyn HttpTransport, endpoint_origin: impl Into<String>) -> Self {
        Self {
            transport,
            endpoint_origin: endpoint_origin
                .into()
                .trim()
                .trim_end_matches('/')
                .to_owned(),
        }
    }

    /// 懒注册桌面设备（仅传 `device_mid`，不发送 `meta` 与 `X-Device-ID`）。
    pub fn register_device(
        &self,
        jwt: &RedactedToken,
        device_mid: &str,
    ) -> Result<RelayDeviceRecord, RelayError> {
        let mid = device_mid.trim();
        if mid.is_empty() || mid.len() > MAX_RELAY_ID_BYTES {
            return Err(RelayError::InvalidFrame(
                "device_mid 必须非空且 <= 128 字符".to_owned(),
            ));
        }
        let body = json!({ "device_mid": mid });
        let url = format!("{}{RELAY_DEVICE_API_PATH}", self.endpoint_origin);
        let data = self.post_authed(jwt, &url, &body)?;
        parse_device_record(&data)
    }

    /// 查询当前账号设备列表。
    pub fn list_devices(&self, jwt: &RedactedToken) -> Result<Vec<RelayDeviceRecord>, RelayError> {
        if jwt.is_empty() {
            return Err(RelayError::AuthRequired("缺少登录 JWT".to_owned()));
        }
        let url = format!("{}{RELAY_DEVICE_API_PATH}", self.endpoint_origin);
        let req = HttpRequest::get(url)
            .header("Authorization", format!("Bearer {}", jwt.expose()))
            .timeout(15);
        let resp =
            self.transport
                .execute_no_redirect(&req)
                .map_err(|error| RelayError::HttpFailed {
                    status: None,
                    code: None,
                    message: redact_secret_in_text(&error, Some(jwt)),
                })?;
        let data = unwrap_envelope(resp.status, &resp.body, Some(jwt))?;
        let Some(items) = data.as_array() else {
            return Err(RelayError::InvalidFrame(
                "设备列表 data 不是数组".to_owned(),
            ));
        };
        items.iter().map(parse_device_record).collect()
    }

    /// 删除指定离线设备 SID。
    pub fn delete_device(&self, jwt: &RedactedToken, device_sid: &str) -> Result<(), RelayError> {
        let sid = device_sid.trim();
        if sid.is_empty() || sid.len() > MAX_RELAY_ID_BYTES {
            return Err(RelayError::InvalidFrame(
                "device_sid 必须非空且 <= 128 字符".to_owned(),
            ));
        }
        let body = json!({ "device_sid": sid });
        let url = format!("{}{RELAY_DEVICE_DELETE_API_PATH}", self.endpoint_origin);
        let _ = self.post_authed(jwt, &url, &body)?;
        Ok(())
    }

    /// 申请一次性 `role=device` 或 `role=terminal` token。
    pub fn issue_token(
        &self,
        jwt: &RedactedToken,
        role: &str,
    ) -> Result<RelayIssuedToken, RelayError> {
        if role != "device" && role != "terminal" {
            return Err(RelayError::InvalidFrame(format!("非法 token role：{role}")));
        }
        let body = json!({ "role": role });
        let url = format!("{}{RELAY_TOKEN_API_PATH}", self.endpoint_origin);
        let data = self.post_authed(jwt, &url, &body)?;
        let token = req_str(&data, "token")?;
        let expires_in_secs = data
            .get("expires_in")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or_else(|| {
                RelayError::InvalidFrame("token expires_in 必须为正整数秒".to_owned())
            })?;
        Ok(RelayIssuedToken {
            token: RedactedToken::new(token),
            expires_in_secs,
        })
    }

    fn post_authed(
        &self,
        jwt: &RedactedToken,
        url: &str,
        body: &Value,
    ) -> Result<Value, RelayError> {
        if jwt.is_empty() {
            return Err(RelayError::AuthRequired("缺少登录 JWT".to_owned()));
        }
        let req = HttpRequest::post_json(url, body)
            .header("Authorization", format!("Bearer {}", jwt.expose()))
            .timeout(15);
        let resp =
            self.transport
                .execute_no_redirect(&req)
                .map_err(|error| RelayError::HttpFailed {
                    status: None,
                    code: None,
                    message: redact_secret_in_text(&error, Some(jwt)),
                })?;
        unwrap_envelope(resp.status, &resp.body, Some(jwt))
    }
}

fn unwrap_envelope(
    status: u16,
    body: &[u8],
    jwt: Option<&RedactedToken>,
) -> Result<Value, RelayError> {
    if status == 401 {
        return Err(RelayError::AuthRequired(
            "Relay V2 返回 HTTP 401，请重新登录".to_owned(),
        ));
    }
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    if !(200..300).contains(&status) {
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("code"))
            .and_then(Value::as_i64);
        let raw_msg = parsed
            .as_ref()
            .and_then(|v| v.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("HTTP 错误");
        return Err(RelayError::HttpFailed {
            status: Some(status),
            code,
            message: redact_secret_in_text(raw_msg, jwt),
        });
    }
    let Some(envelope) = parsed else {
        return Err(RelayError::InvalidFrame(
            "Relay V2 响应不是合法 JSON".to_owned(),
        ));
    };
    let code = envelope
        .get("code")
        .and_then(Value::as_i64)
        .ok_or_else(|| RelayError::InvalidFrame("Relay V2 响应缺少整数 code".to_owned()))?;
    if code != 0 {
        let raw_msg = envelope
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("业务错误");
        return Err(RelayError::HttpFailed {
            status: Some(status),
            code: Some(code),
            message: redact_secret_in_text(raw_msg, jwt),
        });
    }
    Ok(envelope.get("data").cloned().unwrap_or(Value::Null))
}

fn parse_device_record(value: &Value) -> Result<RelayDeviceRecord, RelayError> {
    let device_sid = req_str(value, "device_sid")?;
    let device_mid = req_str(value, "device_mid")?;
    let online = value
        .get("online")
        .and_then(Value::as_bool)
        .ok_or_else(|| RelayError::InvalidFrame("device 记录缺少布尔 online".to_owned()))?;
    let created_at = value
        .get("created_at")
        .and_then(Value::as_u64)
        .ok_or_else(|| RelayError::InvalidFrame("device 记录缺少 created_at".to_owned()))?;
    let meta = value.get("meta");
    let meta_name = meta.and_then(|m| opt_non_empty_str(m, "name"));
    let meta_platform = meta.and_then(|m| opt_non_empty_str(m, "platform"));
    let meta_version = meta.and_then(|m| opt_non_empty_str(m, "version"));
    Ok(RelayDeviceRecord {
        device_sid,
        device_mid,
        online,
        created_at,
        meta_name,
        meta_platform,
        meta_version,
    })
}

/// 手机远控 RPC 转发回调：复用桌面窗口既有 `Arc<KernelClient>::call_rpc`，严禁另起内核进程。
pub type RelayRpcHandler = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;

/// 单条 WS2 连接内允许的最大并发 RPC 处理线程数，避免阻塞心跳与 watchdog。
const MAX_IN_FLIGHT_RPCS: usize = 16;

/// Relay V2 后台 WebSocket 泵启动配置。
#[derive(Clone)]
pub struct RelayPumpConfig {
    pub endpoint_origin: String,
    pub ws_override_url: Option<String>,
    /// 当前账号 JWT（仅用于 HTTP 控制面重新申请一次性 `role=device` ws2 token，绝不进入 URL/日志）。
    pub jwt: Option<RedactedToken>,
    /// 首次连接复用已签发的一次性 `role=device` ws2 token；消费后重连会重新申请。
    pub initial_token: Option<RedactedToken>,
    pub device_sid: String,
    pub device_mid: String,
    pub device_name: String,
    pub device_platform: String,
    pub app_version: String,
    /// `web-remote-replayable` 事件代际标识（随出站内核事件透传）。
    pub log_epoch: String,
    /// 强制约束为 `RelayLinkSemantics::WebRemoteReplayable`。
    pub link_semantics: RelayLinkSemantics,
    pub connect_timeout_secs: u64,
    /// 仅用于测试加速心跳/watchdog/退避验证；生产保持 `None` 以使用协议常量。
    pub heartbeat_interval_override: Option<Duration>,
    pub ack_watchdog_override: Option<Duration>,
    pub kicked_retry_override: Option<Duration>,
    pub network_retry_override: Option<Duration>,
}

impl RelayPumpConfig {
    pub fn new(
        endpoint_origin: impl Into<String>,
        device_sid: impl Into<String>,
        device_mid: impl Into<String>,
    ) -> Self {
        Self {
            endpoint_origin: endpoint_origin.into(),
            ws_override_url: None,
            jwt: None,
            initial_token: None,
            device_sid: device_sid.into(),
            device_mid: device_mid.into(),
            device_name: "NIBI Desktop".to_owned(),
            device_platform: std::env::consts::OS.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            log_epoch: "ep_default".to_owned(),
            link_semantics: RelayLinkSemantics::WebRemoteReplayable,
            connect_timeout_secs: 15,
            heartbeat_interval_override: None,
            ack_watchdog_override: None,
            kicked_retry_override: None,
            network_retry_override: None,
        }
    }
}

impl fmt::Debug for RelayPumpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayPumpConfig")
            .field("endpoint_origin", &self.endpoint_origin)
            .field(
                "ws_override_url",
                &self.ws_override_url.as_deref().map(redact_ws2_url),
            )
            .field("jwt", &self.jwt.as_ref().map(|_| "***REDACTED***"))
            .field(
                "initial_token",
                &self.initial_token.as_ref().map(|_| "***REDACTED***"),
            )
            .field("device_sid", &self.device_sid)
            .field("device_mid", &self.device_mid)
            .field("device_name", &self.device_name)
            .field("device_platform", &self.device_platform)
            .field("app_version", &self.app_version)
            .field("log_epoch", &self.log_epoch)
            .field("link_semantics", &self.link_semantics)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .finish()
    }
}

/// Relay V2 后台 WebSocket 泵向 UI/宿主发布的状态事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayPumpEvent {
    Connected,
    Paired {
        device_sid: String,
        terminal_sid: Option<String>,
    },
    Reconnecting {
        delay_ms: u64,
        reason: String,
    },
    AuthRequired(String),
    Kicked {
        retry_after_ms: Option<u64>,
    },
    Error(String),
    Disconnected,
}

struct PumpShared {
    stop_flag: AtomicBool,
    stop_tx: Mutex<Option<smol::channel::Sender<()>>>,
    active_sender: Mutex<Option<WsSender>>,
    stop_notify: (Mutex<bool>, Condvar),
}

struct RunningGuard(Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Relay V2 后台泵生命周期句柄（`stop()` 与 `Drop` 均幂等停止并回收后台线程）。
pub struct RelayPumpHandle {
    shared: Arc<PumpShared>,
    running: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl RelayPumpHandle {
    fn stopped() -> Self {
        let running = Arc::new(AtomicBool::new(false));
        Self {
            shared: Arc::new(PumpShared {
                stop_flag: AtomicBool::new(true),
                stop_tx: Mutex::new(None),
                active_sender: Mutex::new(None),
                stop_notify: (Mutex::new(true), Condvar::new()),
            }),
            running,
            join: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.shared.stop_flag.store(true, Ordering::Release);
        // Dropping the sender closes `stop_rx`, waking the async wait loop immediately.
        let _ = self
            .shared
            .stop_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sender) = self
            .shared
            .active_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            sender.close();
        }
        {
            let mut stopped = self
                .shared
                .stop_notify
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *stopped = true;
            self.shared.stop_notify.1.notify_all();
        }
        if let Some(handle) = self
            .join
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for RelayPumpHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 纯 Rust Relay V2 `/api/v1/remote/ws2` 后台 WebSocket 客户端泵。
///
/// 严格遵守：
/// - Zero-extra-runtime：仅经注入的 [`RelayRpcHandler`] 复用窗口既有 `Arc<KernelClient>`；
/// - `web-remote-replayable` 隔离：1 MiB 外层 JSON 硬闸、CRC32/Base64 分片重组与编码、
///   `logEpoch` + 单调 `seq` 事件流；
/// - 4–6s CSPRNG 心跳 + 15s 独立 ACK watchdog；
/// - HTTP 401 立即停机报 [`RelayPumpEvent::AuthRequired`]；`KICKED` 60s 内最多重试 1 次（2–5s）。
pub struct RelayWsPump;

impl RelayWsPump {
    pub fn start(
        mut config: RelayPumpConfig,
        rpc_handler: RelayRpcHandler,
        kernel_events: smol::channel::Receiver<Value>,
    ) -> (RelayPumpHandle, smol::channel::Receiver<RelayPumpEvent>) {
        let (event_tx, event_rx) = smol::channel::unbounded();

        if config.link_semantics != RelayLinkSemantics::WebRemoteReplayable {
            let err = RelayError::SemanticsMismatch {
                expected: RelayLinkSemantics::WebRemoteReplayable,
                actual: config.link_semantics,
            };
            let _ = event_tx.send_blocking(RelayPumpEvent::Error(err.to_string()));
            return (RelayPumpHandle::stopped(), event_rx);
        }

        let trimmed_sid = config.device_sid.trim().to_owned();
        if trimmed_sid.is_empty() || trimmed_sid.len() > MAX_RELAY_ID_BYTES {
            let _ = event_tx.send_blocking(RelayPumpEvent::Error(
                "Relay V2 device_sid 必须非空且不超过 128 UTF-8 字节".to_owned(),
            ));
            return (RelayPumpHandle::stopped(), event_rx);
        }
        config.device_sid = trimmed_sid;

        if config.log_epoch.trim().is_empty() {
            config.log_epoch = generate_device_sid()
                .map(|id| format!("ep_{id}"))
                .unwrap_or_else(|_| "ep_default".to_owned());
        } else {
            config.log_epoch = config.log_epoch.trim().to_owned();
        }

        let has_initial = config
            .initial_token
            .as_ref()
            .is_some_and(|tok| !tok.is_empty());
        let has_jwt = config.jwt.as_ref().is_some_and(|jwt| !jwt.is_empty());
        if !has_initial && !has_jwt {
            let _ = event_tx.send_blocking(RelayPumpEvent::AuthRequired(
                "缺少登录 JWT 或一次性 ws2 token，无法建立 Relay V2 连接".to_owned(),
            ));
            return (RelayPumpHandle::stopped(), event_rx);
        }

        let (stop_tx, stop_rx) = smol::channel::bounded(1);
        let running = Arc::new(AtomicBool::new(true));
        let shared = Arc::new(PumpShared {
            stop_flag: AtomicBool::new(false),
            stop_tx: Mutex::new(Some(stop_tx)),
            active_sender: Mutex::new(None),
            stop_notify: (Mutex::new(false), Condvar::new()),
        });

        let thread_shared = Arc::clone(&shared);
        let thread_running = Arc::clone(&running);
        let thread_event_tx = event_tx.clone();
        let spawn_res = thread::Builder::new()
            .name("nibi-relay-v2-pump".to_owned())
            .spawn(move || {
                let _guard = RunningGuard(thread_running);
                run_relay_ws_pump(
                    config,
                    rpc_handler,
                    kernel_events,
                    stop_rx,
                    thread_shared,
                    thread_event_tx,
                );
            });

        match spawn_res {
            Ok(join) => (
                RelayPumpHandle {
                    shared,
                    running,
                    join: Mutex::new(Some(join)),
                },
                event_rx,
            ),
            Err(error) => {
                running.store(false, Ordering::Release);
                let _ = event_tx.send_blocking(RelayPumpEvent::Error(format!(
                    "启动 Relay V2 后台泵线程失败：{error}"
                )));
                (RelayPumpHandle::stopped(), event_rx)
            }
        }
    }
}

enum PumpWake {
    Stop,
    Ws(Option<WsInbound>),
    RpcDone(Option<Value>),
    KernelEvent(Option<Value>),
    Tick,
}

enum SessionExit {
    Stopped,
    AuthRequired(String),
    FatalError(String),
    Kicked {
        retry_after_ms: Option<u64>,
    },
    Reconnect {
        reason: String,
        delay_override: Option<Duration>,
    },
}

fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(MAX_UNIX_SECONDS)
}

fn redact_pump_text(
    text: &str,
    token: Option<&RedactedToken>,
    jwt: Option<&RedactedToken>,
) -> String {
    let mut out = redact_secret_in_text(text, token);
    if let Some(account_jwt) = jwt {
        out = redact_secret_in_text(&out, Some(account_jwt));
    }
    out
}

fn is_http_401_ws_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("http 401") || lower.contains("status=401") || lower.contains("401 unauthorized")
}

fn sample_heartbeat_duration(policy: &RelayReconnectPolicy, config: &RelayPumpConfig) -> Duration {
    config
        .heartbeat_interval_override
        .unwrap_or_else(|| Duration::from_millis(policy.next_heartbeat_delay_ms()))
}

fn ack_watchdog_duration(config: &RelayPumpConfig) -> Duration {
    config
        .ack_watchdog_override
        .unwrap_or_else(|| Duration::from_millis(ACK_WATCHDOG_MS))
}

fn sleep_interruptible(duration: Duration, shared: &PumpShared) -> bool {
    if shared.stop_flag.load(Ordering::Acquire) {
        return true;
    }
    if duration.is_zero() {
        return shared.stop_flag.load(Ordering::Acquire);
    }
    let guard = shared
        .stop_notify
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if *guard || shared.stop_flag.load(Ordering::Acquire) {
        return true;
    }
    let (guard, _) = shared
        .stop_notify
        .1
        .wait_timeout_while(guard, duration, |stopped| {
            !*stopped && !shared.stop_flag.load(Ordering::Acquire)
        })
        .unwrap_or_else(PoisonError::into_inner);
    *guard || shared.stop_flag.load(Ordering::Acquire)
}

fn send_json_frame(sender: &WsSender, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
    sender.send_text(&text)
}

fn send_ws2_payload_fragments(
    sender: &WsSender,
    message_seq: &mut u64,
    bytes: &[u8],
) -> Result<(), RelayError> {
    let seq = *message_seq;
    *message_seq = message_seq.saturating_add(1);
    let frames = encode_ws2_fragments(seq, bytes, MAX_WS_FRAME_BYTES)?;
    for frame in frames {
        let text = serde_json::to_string(&frame)
            .map_err(|error| RelayError::Serialize(error.to_string()))?;
        sender.send_text(&text).map_err(RelayError::InvalidFrame)?;
    }
    Ok(())
}

fn extract_rpc_request(value: &Value) -> Option<(Value, String, Value)> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.clone();
    if id.is_null() {
        return None;
    }
    let method = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let params = obj
        .get("params")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    Some((id, method, params))
}

fn normalize_outbound_kernel_event(raw: Value) -> (String, Value) {
    if let Some(obj) = raw.as_object()
        && let Some(kind) = obj
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && let Some(payload) = obj.get("payload")
    {
        return (kind.to_owned(), payload.clone());
    }
    ("kernel.event".to_owned(), raw)
}

struct RpcDispatchContext<'a> {
    handler: &'a RelayRpcHandler,
    in_flight: &'a Arc<AtomicUsize>,
    done_tx: &'a smol::channel::Sender<Value>,
    token: Option<&'a RedactedToken>,
    jwt: Option<&'a RedactedToken>,
}

fn dispatch_rpc_request(id: Value, method: String, params: Value, ctx: &RpcDispatchContext<'_>) {
    let prev = ctx.in_flight.fetch_add(1, Ordering::AcqRel);
    if prev >= MAX_IN_FLIGHT_RPCS {
        ctx.in_flight.fetch_sub(1, Ordering::AcqRel);
        let _ = ctx.done_tx.try_send(json!({
            "id": id,
            "error": {
                "code": -32000,
                "message": "并发 RPC 请求已达上限，请稍后重试",
            }
        }));
        return;
    }

    let handler = Arc::clone(ctx.handler);
    let in_flight_clone = Arc::clone(ctx.in_flight);
    let tx = ctx.done_tx.clone();
    let token_cloned = ctx.token.cloned();
    let jwt_cloned = ctx.jwt.cloned();
    let worker_id = id.clone();
    let spawn_res = thread::Builder::new()
        .name("nibi-relay-v2-rpc".to_owned())
        .spawn(move || {
            let _slot = InFlightGuard(in_flight_clone);
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&method, params)));
            let response = match outcome {
                Ok(Ok(result)) => json!({
                    "id": worker_id,
                    "result": result,
                }),
                Ok(Err(error)) => json!({
                    "id": worker_id,
                    "error": {
                        "code": -32000,
                        "message": redact_pump_text(
                            &error,
                            token_cloned.as_ref(),
                            jwt_cloned.as_ref(),
                        ),
                    }
                }),
                Err(_) => json!({
                    "id": worker_id,
                    "error": {
                        "code": -32603,
                        "message": "RPC 处理异常中止",
                    }
                }),
            };
            let _ = tx.send_blocking(response);
        });

    if let Err(error) = spawn_res {
        ctx.in_flight.fetch_sub(1, Ordering::AcqRel);
        let _ = ctx.done_tx.try_send(json!({
            "id": id,
            "error": {
                "code": -32603,
                "message": format!("启动 RPC 分发线程失败：{error}"),
            }
        }));
    }
}

async fn next_pump_wake(
    stop_rx: &smol::channel::Receiver<()>,
    ws_rx: &smol::channel::Receiver<WsInbound>,
    rpc_done_rx: &smol::channel::Receiver<Value>,
    kernel_events: &smol::channel::Receiver<Value>,
    forward_kernel_events: bool,
    deadline: Instant,
) -> PumpWake {
    let stop_fut = async {
        let _ = stop_rx.recv().await;
        PumpWake::Stop
    };
    let ws_fut = async { PumpWake::Ws(ws_rx.recv().await.ok()) };
    let rpc_fut = async { PumpWake::RpcDone(rpc_done_rx.recv().await.ok()) };
    let kernel_fut = async {
        if forward_kernel_events {
            PumpWake::KernelEvent(kernel_events.recv().await.ok())
        } else {
            smol::future::pending::<PumpWake>().await
        }
    };
    let tick_fut = async {
        let now = Instant::now();
        if deadline > now {
            smol::Timer::after(deadline.duration_since(now)).await;
        }
        PumpWake::Tick
    };
    smol::future::or(
        smol::future::or(stop_fut, ws_fut),
        smol::future::or(smol::future::or(rpc_fut, kernel_fut), tick_fut),
    )
    .await
}

fn close_active_sender(shared: &PumpShared) {
    if let Some(old_sender) = shared
        .active_sender
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        old_sender.close();
    }
}

fn acquire_ws_token(
    config: &RelayPumpConfig,
    pending_initial: &mut Option<RedactedToken>,
) -> Result<RedactedToken, Result<String, String>> {
    if let Some(tok) = pending_initial.take()
        && !tok.is_empty()
    {
        return Ok(tok);
    }
    let Some(jwt) = config.jwt.as_ref().filter(|j| !j.is_empty()) else {
        // 一次性 token 已消费且无登录 JWT 时按 auth-required 停机，避免空转。
        return Err(Ok("缺少登录 JWT，无法重新申请一次性 ws2 令牌".to_owned()));
    };
    let transport = CurlTransport;
    let client = RelayHttpClient::new(&transport, &config.endpoint_origin);
    match client.issue_token(jwt, "device") {
        Ok(issued) => Ok(issued.token),
        Err(RelayError::AuthRequired(reason)) => {
            Err(Ok(redact_pump_text(&reason, None, Some(jwt))))
        }
        Err(other) => Err(Err(redact_pump_text(&other.to_string(), None, Some(jwt)))),
    }
}

fn handle_kicked_transition(
    policy: &mut RelayReconnectPolicy,
    config: &RelayPumpConfig,
    now_ms: u64,
) -> SessionExit {
    match policy.on_kicked(now_ms) {
        RelayConnectionState::Reconnecting { delay_ms, .. } => {
            let wait_ms = config
                .kicked_retry_override
                .map(|d| d.as_millis() as u64)
                .unwrap_or(delay_ms);
            SessionExit::Kicked {
                retry_after_ms: Some(wait_ms),
            }
        }
        _ => SessionExit::Kicked {
            retry_after_ms: None,
        },
    }
}

fn run_relay_ws_pump(
    config: RelayPumpConfig,
    rpc_handler: RelayRpcHandler,
    kernel_events: smol::channel::Receiver<Value>,
    stop_rx: smol::channel::Receiver<()>,
    shared: Arc<PumpShared>,
    event_tx: smol::channel::Sender<RelayPumpEvent>,
) {
    let mut policy = RelayReconnectPolicy::new();
    let mut cursor = ReplayCursor::new();
    let mut reassembler = Ws2Reassembler::default();
    let mut pending_initial = config.initial_token.clone();
    let mut current_device_sid = config.device_sid.clone();
    let mut has_connected_before = false;
    let mut auth_failed_retried = false;
    let mut next_outbound_msg_seq: u64 = 1;
    let mut next_event_seq: u64 = 1;
    let mut kernel_events_open = true;

    'outer: loop {
        if shared.stop_flag.load(Ordering::Acquire) {
            let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
            break;
        }

        let token = match acquire_ws_token(&config, &mut pending_initial) {
            Ok(tok) => tok,
            Err(Ok(auth_msg)) => {
                let _ = policy.on_http_401();
                let _ = event_tx.send_blocking(RelayPumpEvent::AuthRequired(auth_msg));
                break;
            }
            Err(Err(retry_msg)) => {
                let wait_dur = next_retry_duration(&mut policy, &config, now_epoch_millis());
                let wait_ms = wait_dur.as_millis() as u64;
                crate::logging::warn(
                    "relay-v2",
                    &format!("申请 ws2 令牌失败，{wait_ms}ms 后重试：{retry_msg}"),
                );
                let _ = event_tx.send_blocking(RelayPumpEvent::Reconnecting {
                    delay_ms: wait_ms,
                    reason: retry_msg,
                });
                if sleep_interruptible(wait_dur, &shared) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break;
                }
                continue;
            }
        };

        let ws_url = match build_ws2_url(
            &config.endpoint_origin,
            &token,
            &config.device_mid,
            config.ws_override_url.as_deref(),
        ) {
            Ok(url) => url,
            Err(error) => {
                let msg = redact_pump_text(&error.to_string(), Some(&token), config.jwt.as_ref());
                let _ = event_tx.send_blocking(RelayPumpEvent::Error(msg));
                break;
            }
        };
        let redacted_url = redact_ws2_url(&ws_url);

        if shared.stop_flag.load(Ordering::Acquire) {
            let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
            break;
        }

        // 按 relay-v2-pairing.md 契约：ws2 升级不携带 X-Device-ID 或账号 JWT。
        let options = WsConnectOptions {
            url: ws_url,
            headers: Vec::new(),
            max_frame_bytes: MAX_WS_FRAME_BYTES,
            connect_timeout_secs: config.connect_timeout_secs.max(1),
        };
        let (ws_sender, ws_rx) = match WsClient::connect(options) {
            Ok(pair) => pair,
            Err(error) => {
                if shared.stop_flag.load(Ordering::Acquire) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break;
                }
                let redacted_err = redact_pump_text(&error, Some(&token), config.jwt.as_ref());
                if is_http_401_ws_error(&error) {
                    let _ = policy.on_http_401();
                    crate::logging::warn(
                        "relay-v2",
                        &format!("ws2 升级返回 HTTP 401（{redacted_url}），停止自动重连"),
                    );
                    let _ = event_tx.send_blocking(RelayPumpEvent::AuthRequired(redacted_err));
                    break;
                }
                let wait_dur = next_retry_duration(&mut policy, &config, now_epoch_millis());
                let wait_ms = wait_dur.as_millis() as u64;
                crate::logging::warn(
                    "relay-v2",
                    &format!("ws2 连接失败（{redacted_url}），{wait_ms}ms 后重试：{redacted_err}"),
                );
                let _ = event_tx.send_blocking(RelayPumpEvent::Reconnecting {
                    delay_ms: wait_ms,
                    reason: redacted_err,
                });
                if sleep_interruptible(wait_dur, &shared) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break;
                }
                continue;
            }
        };

        {
            let mut active = shared
                .active_sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if shared.stop_flag.load(Ordering::Acquire) {
                drop(active);
                ws_sender.close();
                let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                break;
            }
            *active = Some(ws_sender.clone());
        }

        reassembler.reset();
        let auth_init = match build_auth_init_frame(
            &current_device_sid,
            Some(&config.device_name),
            Some(&config.device_platform),
            Some(&config.app_version),
            now_unix_secs(),
        ) {
            Ok(frame) => frame,
            Err(error) => {
                close_active_sender(&shared);
                let msg = redact_pump_text(&error.to_string(), Some(&token), config.jwt.as_ref());
                let _ = event_tx.send_blocking(RelayPumpEvent::Error(msg));
                break;
            }
        };
        if let Err(error) = send_json_frame(&ws_sender, &auth_init) {
            close_active_sender(&shared);
            let wait_dur = next_retry_duration(&mut policy, &config, now_epoch_millis());
            let wait_ms = wait_dur.as_millis() as u64;
            let redacted = redact_pump_text(&error, Some(&token), config.jwt.as_ref());
            let _ = event_tx.send_blocking(RelayPumpEvent::Reconnecting {
                delay_ms: wait_ms,
                reason: redacted,
            });
            if sleep_interruptible(wait_dur, &shared) {
                let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                break;
            }
            continue;
        }
        // 在 auth_init 入队后再通知 Connected，确保外部收到 Connected 后立刻 stop() 不会先于 auth_init 发 Close。
        let _ = event_tx.send_blocking(RelayPumpEvent::Connected);
        crate::logging::info(
            "relay-v2",
            &format!(
                "ws2 已连接（profile={}，{}）",
                RelayLinkSemantics::WebRemoteReplayable.as_str(),
                redacted_url
            ),
        );

        let exit = run_ws2_session_loop(
            &config,
            &rpc_handler,
            &kernel_events,
            &mut kernel_events_open,
            &stop_rx,
            &shared,
            &event_tx,
            &ws_sender,
            &ws_rx,
            &token,
            &mut policy,
            &mut cursor,
            &mut reassembler,
            &mut current_device_sid,
            &mut has_connected_before,
            &mut auth_failed_retried,
            &mut next_outbound_msg_seq,
            &mut next_event_seq,
        );

        close_active_sender(&shared);

        match exit {
            SessionExit::Stopped => {
                let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                break 'outer;
            }
            SessionExit::AuthRequired(reason) => {
                let _ = policy.on_http_401();
                let _ = event_tx.send_blocking(RelayPumpEvent::AuthRequired(reason));
                break 'outer;
            }
            SessionExit::FatalError(reason) => {
                let _ = event_tx.send_blocking(RelayPumpEvent::Error(reason));
                break 'outer;
            }
            SessionExit::Kicked {
                retry_after_ms: None,
            } => {
                let _ = event_tx.send_blocking(RelayPumpEvent::Kicked {
                    retry_after_ms: None,
                });
                break 'outer;
            }
            SessionExit::Kicked {
                retry_after_ms: Some(wait_ms),
            } => {
                let _ = event_tx.send_blocking(RelayPumpEvent::Kicked {
                    retry_after_ms: Some(wait_ms),
                });
                if sleep_interruptible(Duration::from_millis(wait_ms), &shared) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break 'outer;
                }
            }
            SessionExit::Reconnect {
                reason,
                delay_override,
            } => {
                if shared.stop_flag.load(Ordering::Acquire) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break 'outer;
                }
                let wait_dur = delay_override.unwrap_or_else(|| {
                    next_retry_duration(&mut policy, &config, now_epoch_millis())
                });
                let wait_ms = wait_dur.as_millis() as u64;
                let _ = event_tx.send_blocking(RelayPumpEvent::Reconnecting {
                    delay_ms: wait_ms,
                    reason,
                });
                if sleep_interruptible(wait_dur, &shared) {
                    let _ = event_tx.send_blocking(RelayPumpEvent::Disconnected);
                    break 'outer;
                }
            }
        }
    }
}

fn next_retry_duration(
    policy: &mut RelayReconnectPolicy,
    config: &RelayPumpConfig,
    now_ms: u64,
) -> Duration {
    let computed = policy.next_network_retry(now_ms);
    if let Some(override_dur) = config.network_retry_override {
        return override_dur;
    }
    match computed {
        RelayConnectionState::Reconnecting { delay_ms, .. } => Duration::from_millis(delay_ms),
        _ => Duration::from_millis(BACKOFF_BASE_MS),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "单次 ws2 会话循环显式借用泵状态以保持所有权清晰且无全局锁"
)]
fn run_ws2_session_loop(
    config: &RelayPumpConfig,
    rpc_handler: &RelayRpcHandler,
    kernel_events: &smol::channel::Receiver<Value>,
    kernel_events_open: &mut bool,
    stop_rx: &smol::channel::Receiver<()>,
    shared: &PumpShared,
    event_tx: &smol::channel::Sender<RelayPumpEvent>,
    ws_sender: &WsSender,
    ws_rx: &smol::channel::Receiver<WsInbound>,
    token: &RedactedToken,
    policy: &mut RelayReconnectPolicy,
    cursor: &mut ReplayCursor,
    reassembler: &mut Ws2Reassembler,
    current_device_sid: &mut String,
    has_connected_before: &mut bool,
    auth_failed_retried: &mut bool,
    next_outbound_msg_seq: &mut u64,
    next_event_seq: &mut u64,
) -> SessionExit {
    let watchdog_dur = ack_watchdog_duration(config);
    let mut last_ack_instant = Instant::now();
    policy.last_ack_ms = Some(now_epoch_millis());
    let mut next_heartbeat_at = Instant::now() + sample_heartbeat_duration(policy, config);
    let mut paired = false;
    let in_flight = Arc::new(AtomicUsize::new(0));
    let (rpc_done_tx, rpc_done_rx) = smol::channel::unbounded::<Value>();

    smol::block_on(async {
        loop {
            if shared.stop_flag.load(Ordering::Acquire) {
                return SessionExit::Stopped;
            }

            let now_inst = Instant::now();
            let ack_deadline = last_ack_instant + watchdog_dur;
            if now_inst >= ack_deadline {
                crate::logging::warn("relay-v2", "心跳 ACK watchdog 超时，主动断开重连");
                return SessionExit::Reconnect {
                    reason: "心跳 ACK 超时（watchdog）".to_owned(),
                    delay_override: None,
                };
            }
            if now_inst >= next_heartbeat_at {
                match build_pair_status_query_frame(now_unix_secs()) {
                    Ok(frame) => {
                        if let Err(error) = send_json_frame(ws_sender, &frame) {
                            return SessionExit::Reconnect {
                                reason: redact_pump_text(&error, Some(token), config.jwt.as_ref()),
                                delay_override: None,
                            };
                        }
                    }
                    Err(error) => {
                        crate::logging::warn("relay-v2", &format!("构造心跳帧失败：{error}"));
                    }
                }
                next_heartbeat_at = now_inst + sample_heartbeat_duration(policy, config);
            }

            let deadline = next_heartbeat_at.min(ack_deadline);
            let wake = next_pump_wake(
                stop_rx,
                ws_rx,
                &rpc_done_rx,
                kernel_events,
                paired && *kernel_events_open,
                deadline,
            )
            .await;

            match wake {
                PumpWake::Stop => return SessionExit::Stopped,
                PumpWake::Tick => {
                    let now_ms = now_epoch_millis();
                    let _ = reassembler.evict_expired(now_ms);
                    // 心跳与 watchdog 判断集中在循环顶部执行，避免逻辑重复。
                }
                PumpWake::RpcDone(Some(resp)) => match serde_json::to_vec(&resp) {
                    Ok(bytes) => {
                        if let Err(error) =
                            send_ws2_payload_fragments(ws_sender, next_outbound_msg_seq, &bytes)
                        {
                            let msg = redact_pump_text(
                                &error.to_string(),
                                Some(token),
                                config.jwt.as_ref(),
                            );
                            crate::logging::warn(
                                "relay-v2",
                                &format!("发送分片 RPC 响应失败：{msg}"),
                            );
                            if let Some(id) = resp.get("id").cloned() {
                                let fallback = json!({
                                    "id": id,
                                    "error": {
                                        "code": -32000,
                                        "message": msg,
                                    }
                                });
                                if let Ok(fb_bytes) = serde_json::to_vec(&fallback) {
                                    let _ = send_ws2_payload_fragments(
                                        ws_sender,
                                        next_outbound_msg_seq,
                                        &fb_bytes,
                                    );
                                }
                            }
                        }
                    }
                    Err(error) => {
                        crate::logging::warn("relay-v2", &format!("序列化 RPC 响应失败：{error}"));
                    }
                },
                PumpWake::RpcDone(None) => {}
                PumpWake::KernelEvent(None) => {
                    *kernel_events_open = false;
                }
                PumpWake::KernelEvent(Some(raw_event)) => {
                    let (kind, payload) = normalize_outbound_kernel_event(raw_event);
                    let payload_bytes = match serde_json::to_vec(&payload) {
                        Ok(b) => b,
                        Err(error) => {
                            crate::logging::warn(
                                "relay-v2",
                                &format!("序列化出站内核事件失败：{error}"),
                            );
                            continue;
                        }
                    };
                    let seq = *next_event_seq;
                    *next_event_seq = next_event_seq.saturating_add(1);
                    let envelope = json!({
                        "type": "event",
                        "profile": RelayLinkSemantics::WebRemoteReplayable.as_str(),
                        "logEpoch": config.log_epoch,
                        "seq": seq,
                        "kind": kind,
                        "payload": payload,
                        "crc32": crc32_ieee(&payload_bytes),
                    });
                    if let Ok(bytes) = serde_json::to_vec(&envelope)
                        && let Err(error) =
                            send_ws2_payload_fragments(ws_sender, next_outbound_msg_seq, &bytes)
                    {
                        let msg =
                            redact_pump_text(&error.to_string(), Some(token), config.jwt.as_ref());
                        return SessionExit::Reconnect {
                            reason: msg,
                            delay_override: None,
                        };
                    }
                }
                PumpWake::Ws(None) => {
                    if shared.stop_flag.load(Ordering::Acquire) {
                        return SessionExit::Stopped;
                    }
                    return SessionExit::Reconnect {
                        reason: "WebSocket 接收通道已关闭".to_owned(),
                        delay_override: None,
                    };
                }
                PumpWake::Ws(Some(inbound)) => match inbound {
                    WsInbound::Text(text) => {
                        let now_ms = now_epoch_millis();
                        let _ = reassembler.evict_expired(now_ms);
                        let frame = match parse_ws2_inbound_json(text.as_bytes()) {
                            Ok(frame) => frame,
                            Err(error) => {
                                crate::logging::warn(
                                    "relay-v2",
                                    &format!(
                                        "忽略非法 ws2 入站帧：{}",
                                        redact_pump_text(
                                            &error.to_string(),
                                            Some(token),
                                            config.jwt.as_ref(),
                                        )
                                    ),
                                );
                                continue;
                            }
                        };
                        match frame {
                            Ws2InboundFrame::AuthAck {
                                device_sid,
                                terminal_sid,
                                pair_status,
                                ..
                            } => {
                                last_ack_instant = Instant::now();
                                policy.on_auth_or_pair_ack(now_ms);
                                *auth_failed_retried = false;
                                if *has_connected_before && cursor.log_epoch.is_some() {
                                    let _ =
                                        send_json_frame(ws_sender, &cursor.build_resume_frame());
                                }
                                *has_connected_before = true;
                                if pair_status == "matched" {
                                    paired = true;
                                    let _ = event_tx.send_blocking(RelayPumpEvent::Paired {
                                        device_sid,
                                        terminal_sid,
                                    });
                                } else {
                                    paired = false;
                                }
                            }
                            Ws2InboundFrame::PairStatusAck {
                                terminal_sid,
                                pair_status,
                                ..
                            } => {
                                last_ack_instant = Instant::now();
                                policy.on_auth_or_pair_ack(now_ms);
                                if pair_status == "matched" {
                                    if !paired {
                                        let _ = event_tx.send_blocking(RelayPumpEvent::Paired {
                                            device_sid: current_device_sid.clone(),
                                            terminal_sid,
                                        });
                                    }
                                    paired = true;
                                } else {
                                    paired = false;
                                }
                            }
                            Ws2InboundFrame::Pong { .. } => {
                                last_ack_instant = Instant::now();
                                policy.on_auth_or_pair_ack(now_ms);
                            }
                            Ws2InboundFrame::Welcome {
                                log_epoch,
                                reset,
                                latest_seq,
                                replayed_count,
                            }
                            | Ws2InboundFrame::ResumeAck {
                                log_epoch,
                                reset,
                                latest_seq,
                                replayed_count,
                            } => {
                                last_ack_instant = Instant::now();
                                policy.on_auth_or_pair_ack(now_ms);
                                cursor.on_replay_header(
                                    &log_epoch,
                                    reset,
                                    latest_seq,
                                    replayed_count,
                                    reassembler,
                                );
                            }
                            Ws2InboundFrame::ReplayReset { log_epoch, .. } => {
                                cursor.on_replay_reset(&log_epoch, reassembler);
                            }
                            Ws2InboundFrame::Event { log_epoch, seq, .. } => {
                                let _ = cursor.accept_event(&log_epoch, seq);
                                if cursor.needs_gap_resume {
                                    let _ =
                                        send_json_frame(ws_sender, &cursor.build_resume_frame());
                                }
                            }
                            Ws2InboundFrame::FragmentData(frag) => {
                                let msg_seq = frag.message_seq;
                                match reassembler.push(frag, now_ms) {
                                    Ok(None) => {}
                                    Ok(Some(bytes)) => {
                                        cursor.record_ack(msg_seq);
                                        let _ = send_json_frame(
                                            ws_sender,
                                            &cursor.build_ack_frame(msg_seq),
                                        );
                                        if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                                            && let Some((id, method, params)) =
                                                extract_rpc_request(&value)
                                        {
                                            let ctx = RpcDispatchContext {
                                                handler: rpc_handler,
                                                in_flight: &in_flight,
                                                done_tx: &rpc_done_tx,
                                                token: Some(token),
                                                jwt: config.jwt.as_ref(),
                                            };
                                            dispatch_rpc_request(id, method, params, &ctx);
                                        }
                                    }
                                    Err(error) => {
                                        crate::logging::warn(
                                            "relay-v2",
                                            &format!("分片重组失败，已丢弃：{error}"),
                                        );
                                    }
                                }
                            }
                            Ws2InboundFrame::OpaqueRelayData { payload, .. } => {
                                if let Some((id, method, params)) = extract_rpc_request(&payload) {
                                    let ctx = RpcDispatchContext {
                                        handler: rpc_handler,
                                        in_flight: &in_flight,
                                        done_tx: &rpc_done_tx,
                                        token: Some(token),
                                        jwt: config.jwt.as_ref(),
                                    };
                                    dispatch_rpc_request(id, method, params, &ctx);
                                }
                            }
                            Ws2InboundFrame::Error { code, message } => {
                                let redacted_msg = message
                                    .as_deref()
                                    .map(|m| redact_pump_text(m, Some(token), config.jwt.as_ref()));
                                match code.as_deref() {
                                    Some("KICKED") => {
                                        return handle_kicked_transition(policy, config, now_ms);
                                    }
                                    Some("AUTH_FAILED") => {
                                        if !*auth_failed_retried
                                            && let Some(jwt) =
                                                config.jwt.as_ref().filter(|j| !j.is_empty())
                                        {
                                            *auth_failed_retried = true;
                                            let transport = CurlTransport;
                                            let client = RelayHttpClient::new(
                                                &transport,
                                                &config.endpoint_origin,
                                            );
                                            match client.register_device(jwt, &config.device_mid) {
                                                Ok(record) => {
                                                    *current_device_sid = record.device_sid;
                                                    return SessionExit::Reconnect {
                                                        reason: "AUTH_FAILED，已重新注册设备"
                                                            .to_owned(),
                                                        delay_override: Some(Duration::ZERO),
                                                    };
                                                }
                                                Err(RelayError::AuthRequired(reason)) => {
                                                    return SessionExit::AuthRequired(
                                                        redact_pump_text(
                                                            &reason,
                                                            Some(token),
                                                            Some(jwt),
                                                        ),
                                                    );
                                                }
                                                Err(other) => {
                                                    return SessionExit::Reconnect {
                                                        reason: redact_pump_text(
                                                            &other.to_string(),
                                                            Some(token),
                                                            Some(jwt),
                                                        ),
                                                        delay_override: None,
                                                    };
                                                }
                                            }
                                        }
                                        return SessionExit::AuthRequired(
                                            redacted_msg.unwrap_or_else(|| {
                                                "Relay V2 拒绝设备认证（AUTH_FAILED）".to_owned()
                                            }),
                                        );
                                    }
                                    Some("WRONG_PARAM") => {
                                        return SessionExit::FatalError(
                                            redacted_msg.unwrap_or_else(|| {
                                                "Relay V2 参数校验失败（WRONG_PARAM）".to_owned()
                                            }),
                                        );
                                    }
                                    other => {
                                        crate::logging::warn(
                                            "relay-v2",
                                            &format!(
                                                "收到 Relay 错误帧 code={other:?} msg={redacted_msg:?}"
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    WsInbound::Binary(_) => {
                        crate::logging::warn("relay-v2", "收到非预期的二进制 ws2 帧，已按协议忽略");
                    }
                    WsInbound::Pong(_) => {
                        last_ack_instant = Instant::now();
                        policy.on_auth_or_pair_ack(now_epoch_millis());
                    }
                    WsInbound::Closed { code, reason } => {
                        if shared.stop_flag.load(Ordering::Acquire) {
                            return SessionExit::Stopped;
                        }
                        let redacted = redact_pump_text(&reason, Some(token), config.jwt.as_ref());
                        return SessionExit::Reconnect {
                            reason: format!("WebSocket 已断开（code={code:?}）：{redacted}"),
                            delay_override: None,
                        };
                    }
                    WsInbound::Error(error) => {
                        if shared.stop_flag.load(Ordering::Acquire) {
                            return SessionExit::Stopped;
                        }
                        let redacted = redact_pump_text(&error, Some(token), config.jwt.as_ref());
                        if is_http_401_ws_error(&error) {
                            return SessionExit::AuthRequired(redacted);
                        }
                        return SessionExit::Reconnect {
                            reason: redacted,
                            delay_override: None,
                        };
                    }
                },
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::http::HttpResponse;

    type TransportFn = Box<dyn FnMut(&HttpRequest) -> Result<HttpResponse, String> + Send>;

    struct FakeHttpTransport {
        handler: Mutex<TransportFn>,
        captured: Mutex<Vec<HttpRequest>>,
    }

    impl FakeHttpTransport {
        fn new(
            f: impl FnMut(&HttpRequest) -> Result<HttpResponse, String> + Send + 'static,
        ) -> Self {
            Self {
                handler: Mutex::new(Box::new(f)),
                captured: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for FakeHttpTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.captured
                .lock()
                .expect("captured lock")
                .push(request.clone());
            (self.handler.lock().expect("handler lock"))(request)
        }
    }

    #[test]
    fn crc32_matches_standard_ieee_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32_ieee(b""), 0x0000_0000);
        assert!(verify_ws2_crc32(b"123456789", 0xCBF4_3926));
        assert!(!verify_ws2_crc32(b"123456780", 0xCBF4_3926));
    }

    #[test]
    fn link_semantics_strictly_separate_desktop_and_mobile() {
        assert_eq!(
            RelayLinkSemantics::DesktopContinuous.as_str(),
            "desktop-continuous"
        );
        assert_eq!(
            RelayLinkSemantics::WebRemoteReplayable.as_str(),
            "web-remote-replayable"
        );
        assert!(RelayLinkSemantics::DesktopContinuous.allows_continuous_stream());
        assert!(!RelayLinkSemantics::DesktopContinuous.is_replayable());
        assert!(RelayLinkSemantics::WebRemoteReplayable.is_replayable());
        assert!(!RelayLinkSemantics::WebRemoteReplayable.allows_continuous_stream());
        assert_eq!(
            RelayLinkSemantics::from_profile("web-remote-replayable"),
            Some(RelayLinkSemantics::WebRemoteReplayable)
        );
        assert_eq!(RelayLinkSemantics::from_profile("unknown"), None);
    }

    #[test]
    fn utf8_multibyte_fragments_round_trip_and_reject_bad_crc() {
        let original = "手机远控你好世界🚀".repeat(80);
        let bytes = original.as_bytes();
        // 使用 600 字节小信封强制拆成多片（甚至切开多字节 UTF-8 字符边界），验证无损 Base64 重组。
        let frames = encode_ws2_fragments_with_limits(42, bytes, 600, MAX_MESSAGE_BYTES, 128)
            .expect("encode fragments");
        assert!(frames.len() >= 3);

        let mut reassembler = Ws2Reassembler::new(8, 1024 * 1024, 128, 30_000);
        let mut assembled = None;
        // 乱序投递 + 重复片幂等
        let mut ordered: Vec<&Value> = frames.iter().collect();
        ordered.reverse();
        for (idx, frame) in ordered.iter().enumerate() {
            let raw = serde_json::to_vec(frame).expect("serialize");
            assert!(raw.len() <= 600);
            let parsed = parse_ws2_fragment_json(&raw).expect("parse fragment");
            let out = reassembler.push(parsed.clone(), 1_000).expect("push");
            if idx == 0 {
                // 重复首片必须幂等返回 None
                assert_eq!(reassembler.push(parsed, 1_001).expect("dup"), None);
            }
            if out.is_some() {
                assembled = out;
            }
        }
        let recovered = assembled.expect("must reassemble");
        assert_eq!(String::from_utf8(recovered).expect("valid utf8"), original);
        assert_eq!(reassembler.pending_count(), 0);
        assert_eq!(reassembler.staged_bytes(), 0);

        // 篡改 CRC32 必须被拒绝
        let mut bad_frame = frames[0].clone();
        let good_crc = bad_frame["crc32"].as_u64().expect("crc") as u32;
        bad_frame["crc32"] = json!(good_crc ^ 0x1);
        let mut bad_reassembler = Ws2Reassembler::new(8, 1024 * 1024, 128, 30_000);
        let mut err = None;
        for (i, frame) in frames.iter().enumerate() {
            let target = if i == 0 { &bad_frame } else { frame };
            let parsed = parse_ws2_fragment(target).expect("parse");
            if i == 0 {
                let _ = bad_reassembler.push(parsed, 1_000).expect("first");
            } else {
                // 元数据冲突（首片 crc 与后续片 crc 不一致）也必须 fail-closed
                err = bad_reassembler.push(parsed, 1_000).err();
                if err.is_some() {
                    break;
                }
            }
        }
        assert!(matches!(
            err,
            Some(RelayError::FragmentMetadataConflict { message_seq: 42 })
        ));

        // 所有分片统一携带错误 CRC 时，最终 CRC 校验必须报错
        let mut uniform_bad = Ws2Reassembler::new(8, 1024 * 1024, 128, 30_000);
        let mut final_err = None;
        for frame in &frames {
            let mut mutated = frame.clone();
            mutated["crc32"] = json!(good_crc ^ 0x55AA);
            let parsed = parse_ws2_fragment(&mutated).expect("parse");
            match uniform_bad.push(parsed, 2_000) {
                Ok(_) => {}
                Err(e) => final_err = Some(e),
            }
        }
        assert!(matches!(final_err, Some(RelayError::CrcMismatch { .. })));
    }

    #[test]
    fn enforces_1mib_outer_json_limit_and_empty_payload() {
        let empty = encode_ws2_fragments(1, b"", MAX_WS_FRAME_BYTES).expect("empty");
        assert_eq!(empty.len(), 1);
        let parsed_empty = parse_ws2_fragment(&empty[0]).expect("parse empty");
        let mut reassembler = Ws2Reassembler::default();
        assert_eq!(
            reassembler.push(parsed_empty, 100).expect("push empty"),
            Some(Vec::new())
        );

        let oversized = vec![b'z'; MAX_WS_FRAME_BYTES + 1];
        let err = parse_ws2_fragment_json(&oversized).expect_err("reject >1MiB");
        assert!(matches!(err, RelayError::FrameTooLarge { .. }));

        let too_big_msg = vec![0u8; MAX_MESSAGE_BYTES + 1];
        let err2 = encode_ws2_fragments(2, &too_big_msg, MAX_WS_FRAME_BYTES).expect_err("reject");
        assert!(matches!(err2, RelayError::MessageTooLarge { .. }));

        // 1.5 MiB 载荷按默认 1 MiB 物理帧切片必须恰好 2-3 片且每片 <= 1 MiB
        let big = vec![0xA5u8; 1_500_000];
        let parts = encode_ws2_fragments(3, &big, MAX_WS_FRAME_BYTES).expect("split 1.5MiB");
        assert!(parts.len() >= 2);
        let mut big_reassembler = Ws2Reassembler::default();
        let mut out = None;
        for part in &parts {
            let wire = serde_json::to_vec(part).expect("serialize");
            assert!(wire.len() <= MAX_WS_FRAME_BYTES);
            let parsed = parse_ws2_fragment_json(&wire).expect("parse");
            if let Some(done) = big_reassembler.push(parsed, 500).expect("push") {
                out = Some(done);
            }
        }
        assert_eq!(out.expect("assembled"), big);
    }

    #[test]
    fn reassembler_expires_stale_entries_and_resets_on_replay_reset() {
        let frames =
            encode_ws2_fragments_with_limits(9, &vec![1u8; 900], 600, MAX_MESSAGE_BYTES, 64)
                .expect("frames");
        let mut reassembler = Ws2Reassembler::new(2, 4096, 64, 5_000);
        let first = parse_ws2_fragment(&frames[0]).expect("p0");
        assert_eq!(reassembler.push(first, 1_000).expect("push0"), None);
        assert_eq!(reassembler.pending_count(), 1);
        assert_eq!(reassembler.evict_expired(6_000), vec![9]);
        assert_eq!(reassembler.pending_count(), 0);

        let mut cursor = ReplayCursor::new();
        cursor.on_replay_header("ep_1", false, 5, 0, &mut reassembler);
        assert_eq!(cursor.last_seq, 5);
        assert!(cursor.accept_event("ep_1", 6));
        assert_eq!(cursor.last_seq, 6);
        assert!(!cursor.accept_event("ep_1", 6));
        // 检测到缺口 seq 9 > 7 时请求 resume
        assert!(!cursor.accept_event("ep_1", 9));
        assert!(cursor.needs_gap_resume);
        // 注入未完成分片，随后收到 replay-reset 必须全部清空
        let first_again = parse_ws2_fragment(&frames[0]).expect("p0");
        let _ = reassembler.push(first_again, 2_000).expect("push0");
        assert_eq!(reassembler.pending_count(), 1);
        cursor.on_replay_reset("ep_2", &mut reassembler);
        assert_eq!(reassembler.pending_count(), 0);
        assert_eq!(cursor.last_seq, 0);
        assert_eq!(cursor.log_epoch.as_deref(), Some("ep_2"));
        assert!(cursor.needs_snapshot_reset);
    }

    #[test]
    fn qr_url_rejects_fragments_and_secret_params() {
        let url = build_pairing_qr_url(
            "https://relay.example.com",
            "0.1.0",
            "dev_abc",
            "mid-001",
            "Workstation A",
        )
        .expect("build qr");
        assert!(url.starts_with("https://relay.example.com/remote/v4?"));
        assert!(!url.contains('#'));
        assert!(!url.contains("token="));
        let parsed = parse_pairing_qr_url(&url).expect("parse qr");
        assert_eq!(parsed.sid.as_deref(), Some("dev_abc"));
        assert_eq!(parsed.mid.as_deref(), Some("mid-001"));
        assert_eq!(parsed.name.as_deref(), Some("Workstation A"));
        assert_eq!(parsed.ticket, None);

        let byo_qr = build_byo_pairing_qr_url(
            "ws://192.168.1.50:8787",
            "4.3.0",
            "dev_lan",
            "mid-lan",
            "Studio Desk",
            "AB34CD56",
        )
        .expect("build byo lan qr");
        assert!(byo_qr.starts_with("http://192.168.1.50:8787/remote/v4?"));
        let parsed_byo = parse_pairing_qr_url(&byo_qr).expect("parse byo lan qr");
        assert_eq!(parsed_byo.ticket.as_deref(), Some("AB34CD56"));

        assert!(matches!(
            parse_pairing_qr_url("https://relay.example.com/remote/v4?sid=a#secret"),
            Err(RelayError::ForbiddenQrParameter(_))
        ));
        assert!(matches!(
            parse_pairing_qr_url("https://relay.example.com/remote/v4?sid=a&t=legacy"),
            Err(RelayError::ForbiddenQrParameter(_))
        ));
        assert!(matches!(
            parse_pairing_qr_url("https://relay.example.com/remote/v4?sid=a&jwt=xyz"),
            Err(RelayError::ForbiddenQrParameter(_))
        ));
    }

    #[test]
    fn pairing_session_uses_csprng_redacts_tokens_and_expires() {
        let s1 = RelayPairingSession::create(
            "https://relay.example.com",
            "0.1.0",
            None,
            "mid-1",
            "Desk",
            10_000,
            60_000,
        )
        .expect("s1");
        let s2 = RelayPairingSession::create(
            "https://relay.example.com",
            "0.1.0",
            None,
            "mid-1",
            "Desk",
            10_000,
            60_000,
        )
        .expect("s2");
        assert_ne!(s1.pairing_code, s2.pairing_code);
        assert_ne!(s1.ephemeral_token.expose(), s2.ephemeral_token.expose());
        assert_eq!(s1.ephemeral_token.expose().len(), 22);
        let debug_str = format!("{s1:?}");
        assert!(!debug_str.contains(s1.ephemeral_token.expose()));
        assert!(debug_str.contains("REDACTED"));
        assert!(!s1.qr_url.contains(s1.ephemeral_token.expose()));
        assert_eq!(s1.remaining_secs(69_100), 1);

        let mut slot = Some(s1);
        assert!(!cleanup_expired_pairing(&mut slot, 69_999));
        assert!(slot.is_some());
        assert!(cleanup_expired_pairing(&mut slot, 70_000));
        assert!(slot.is_none());
    }

    #[test]
    fn http_client_handles_401_and_ignores_unknown_fields_without_device_id_header() {
        let transport_401 = FakeHttpTransport::new(|_| {
            Ok(HttpResponse {
                status: 401,
                headers: Vec::new(),
                body: br#"{"code":401,"msg":"expired"}"#.to_vec(),
            })
        });
        let client_401 = RelayHttpClient::new(&transport_401, "https://relay.example.com");
        let jwt = RedactedToken::new("super-secret-jwt-value");
        let err = client_401
            .issue_token(&jwt, "device")
            .expect_err("must map 401");
        assert!(matches!(err, RelayError::AuthRequired(_)));
        let captured = transport_401.captured.lock().expect("captured lock");
        assert!(
            captured[0]
                .headers
                .iter()
                .all(|(k, _)| !k.eq_ignore_ascii_case("x-device-id"))
        );

        let transport_ok = FakeHttpTransport::new(|req| {
            let body = if req.url.ends_with("/token") {
                br#"{"code":0,"msg":"ok","trace_id":"t1","data":{"token":"tok_abcdefghijklmnop1234","expires_in":60,"extra":true}}"#.to_vec()
            } else {
                br#"{"code":0,"msg":"ok","data":{"device_sid":"dev_1","device_mid":"mid_1","online":true,"created_at":1700000000,"meta":{"name":"Desk","unknown":1}}}"#.to_vec()
            };
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body,
            })
        });
        let client_ok = RelayHttpClient::new(&transport_ok, "https://relay.example.com");
        let dev = client_ok.register_device(&jwt, "mid_1").expect("register");
        assert_eq!(dev.device_sid, "dev_1");
        assert_eq!(dev.meta_name.as_deref(), Some("Desk"));
        let issued = client_ok.issue_token(&jwt, "device").expect("token");
        assert_eq!(issued.expires_in_secs, 60);
        assert_eq!(issued.token.expose().len(), 24);
    }

    #[test]
    fn ws2_inbound_protocol_interop_checks_event_crc_and_reset() {
        let payload = json!({"delta": "你好", "seq": 1});
        let payload_bytes = serde_json::to_vec(&payload).expect("serialize");
        let crc = crc32_ieee(&payload_bytes);
        let event_json = json!({
            "type": "event",
            "profile": "web-remote-replayable",
            "logEpoch": "ep_1",
            "seq": 1,
            "kind": "assistant.delta",
            "payload": payload,
            "crc32": crc,
        });
        let parsed = parse_ws2_inbound_json(event_json.to_string().as_bytes()).expect("event");
        assert!(matches!(
            parsed,
            Ws2InboundFrame::Event {
                profile: RelayLinkSemantics::WebRemoteReplayable,
                seq: 1,
                ..
            }
        ));

        let mut bad_event = event_json;
        bad_event["crc32"] = json!(crc ^ 0xFF);
        assert!(matches!(
            parse_ws2_inbound_json(bad_event.to_string().as_bytes()),
            Err(RelayError::CrcMismatch { .. })
        ));

        let query = build_pair_status_query_frame(1_700_000_000).expect("heartbeat");
        assert_eq!(query["type"], "pair_status_query");
        assert!(query.get("device_sid").is_none());
        assert!(matches!(
            build_pair_status_query_frame(1_700_000_000_000),
            Err(RelayError::InvalidTimestamp(_))
        ));
    }

    #[test]
    fn reconnect_policy_handles_backoff_kicked_and_401_gate() {
        let mut policy = RelayReconnectPolicy::new();
        assert_eq!(RelayReconnectPolicy::base_backoff_ms(0), 1_000);
        assert_eq!(RelayReconnectPolicy::base_backoff_ms(1), 2_000);
        assert_eq!(RelayReconnectPolicy::base_backoff_ms(10), 30_000);

        let r0 = policy.next_network_retry(1_000);
        assert!(
            matches!(r0, RelayConnectionState::Reconnecting { attempt: 0, delay_ms, .. } if (800..=1_200).contains(&delay_ms))
        );
        policy.on_auth_or_pair_ack(2_000);
        assert_eq!(policy.attempt, 0);
        assert!(!policy.is_ack_timed_out(16_999));
        assert!(policy.is_ack_timed_out(17_000));

        // 首次 KICKED 允许 2-5s 恢复，60s 内第二次直接终止为 Kicked
        let k1 = policy.on_kicked(20_000);
        assert!(
            matches!(k1, RelayConnectionState::Reconnecting { delay_ms, .. } if (2_000..=5_000).contains(&delay_ms))
        );
        assert_eq!(policy.on_kicked(30_000), RelayConnectionState::Kicked);

        let (state, gate) = policy.on_http_401();
        assert_eq!(state, RelayConnectionState::AuthRequired);
        assert!(matches!(gate, RelayAuthGate::AuthRequired { .. }));
    }

    #[test]
    fn attachment_registry_isolates_workspace_identity_and_enforces_replayable() {
        let mut reg = RelayAttachmentRegistry::new();
        // 拒绝 DesktopContinuous 混入手机注册表
        let err = reg
            .bind(
                "conn_desk",
                "term_1",
                None,
                "/repo",
                "rs_1",
                RelayLinkSemantics::DesktopContinuous,
                100,
            )
            .expect_err("must reject desktop-continuous");
        assert!(matches!(
            err,
            RelayError::SemanticsMismatch {
                expected: RelayLinkSemantics::WebRemoteReplayable,
                actual: RelayLinkSemantics::DesktopContinuous,
            }
        ));

        // 相同 path 但不同 workspaceIdentity 必须严格隔离
        reg.bind(
            "conn_local",
            "term_a",
            Some("  "),
            "/repo",
            "rs_local",
            RelayLinkSemantics::WebRemoteReplayable,
            100,
        )
        .expect("local");
        reg.bind(
            "conn_ssh",
            "term_b",
            Some("ssh://host-a/repo"),
            "/repo",
            "rs_ssh",
            RelayLinkSemantics::WebRemoteReplayable,
            101,
        )
        .expect("ssh");

        assert_eq!(reg.connections_for_workspace(None, "/repo").len(), 1);
        assert_eq!(
            reg.connections_for_workspace(Some("ssh://host-a/repo"), "/repo")[0].remote_session_id,
            "rs_ssh"
        );
        assert_eq!(reg.revoke_device("term_a"), 1);
        assert_eq!(reg.len(), 1);
    }

    #[test]
    fn ws2_url_and_auth_init_validate_seconds_and_redact_token() {
        let tok = RedactedToken::new("tok_secret_123456789012");
        let url = build_ws2_url("https://relay.example.com", &tok, "mid-9", None).expect("ws2 url");
        assert!(url.starts_with("wss://relay.example.com/api/v1/remote/ws2?"));
        let redacted = redact_ws2_url(&url);
        assert!(!redacted.contains("tok_secret_123456789012"));
        assert!(redacted.contains("REDACTED"));

        // 脱敏 URL userinfo 与 fragment
        let redacted_userinfo = redact_ws2_url(
            "wss://alice:s3cr3t@relay.example.com/api/v1/remote/ws2?token=tok123&mid=m1#frag",
        );
        assert!(!redacted_userinfo.contains("alice"));
        assert!(!redacted_userinfo.contains("s3cr3t"));
        assert!(!redacted_userinfo.contains("tok123"));
        assert!(!redacted_userinfo.contains("#frag"));
        assert!(redacted_userinfo.contains("REDACTED"));

        // 公网明文 http/ws 与 userinfo 必须 fail-closed 拒绝
        assert!(matches!(
            build_ws2_url("http://relay.example.com", &tok, "mid-9", None),
            Err(RelayError::InvalidUrl(_))
        ));
        assert!(matches!(
            build_ws2_url(
                "https://relay.example.com",
                &tok,
                "mid-9",
                Some("ws://relay.example.com/api/v1/remote/ws2")
            ),
            Err(RelayError::InvalidUrl(_))
        ));
        assert!(matches!(
            build_ws2_url("https://alice:pw@relay.example.com", &tok, "mid-9", None),
            Err(RelayError::InvalidUrl(_))
        ));
        assert!(matches!(
            build_ws2_url(
                "https://relay.example.com",
                &tok,
                "mid-9",
                Some("wss://alice:pw@relay.example.com/api/v1/remote/ws2")
            ),
            Err(RelayError::InvalidUrl(_))
        ));

        // 回环、局域网与 Tailscale 允许明文 ws/http 用于自托管直连
        let local_ip = build_ws2_url("http://127.0.0.1:3030", &tok, "mid-9", None).expect("127");
        assert!(local_ip.starts_with("ws://127.0.0.1:3030/api/v1/remote/ws2?"));
        let local_host =
            build_ws2_url("http://localhost:3030", &tok, "mid-9", None).expect("localhost");
        assert!(local_host.starts_with("ws://localhost:3030/api/v1/remote/ws2?"));
        let lan_ws = build_ws2_url("ws://192.168.1.50:8787", &tok, "mid-9", None).expect("lan");
        assert!(lan_ws.starts_with("ws://192.168.1.50:8787/api/v1/remote/ws2?"));
        let ts_ip = build_ws2_url("ws://100.100.12.34:8787", &tok, "mid-9", None).expect("ts ip");
        assert!(ts_ip.starts_with("ws://100.100.12.34:8787/api/v1/remote/ws2?"));
        let ts_host =
            build_ws2_url("wss://devbox.tailnet.ts.net", &tok, "mid-9", None).expect("ts host");
        assert!(ts_host.starts_with("wss://devbox.tailnet.ts.net/api/v1/remote/ws2?"));
        let local_v6 = build_ws2_url(
            "https://relay.example.com",
            &tok,
            "mid-9",
            Some("ws://[::1]:3030/api/v1/remote/ws2"),
        )
        .expect("::1");
        assert!(local_v6.starts_with("ws://[::1]:3030/api/v1/remote/ws2?"));

        assert_eq!(
            normalize_byo_relay_url("  wss://relay.example.com/  ").expect("norm wss"),
            "wss://relay.example.com"
        );
        assert_eq!(
            byo_relay_web_origin("ws://192.168.1.50:8787").expect("lan web origin"),
            "http://192.168.1.50:8787"
        );
        assert!(normalize_byo_relay_url("").is_err());
        assert!(normalize_byo_relay_url("ws://public.example.com:8787").is_err());

        // 拒绝毫秒级时间戳
        assert!(matches!(
            build_auth_init_frame(
                "dev_1",
                Some("Desk"),
                Some("linux"),
                Some("0.1.0"),
                1_700_000_000_000
            ),
            Err(RelayError::InvalidTimestamp(_))
        ));
        let frame = build_auth_init_frame(
            "dev_1",
            Some("Desk"),
            Some("linux"),
            Some("0.1.0"),
            1_700_000_000,
        )
        .expect("auth init");
        assert!(frame.get("role").is_none());
        assert_eq!(frame["type"], "auth_init");
    }

    // ── RelayWsPump loopback WebSocket server helpers & tests ───────────────────

    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest};

    fn test_accept_ws_handshake(stream: &mut TcpStream) -> String {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        let head = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break String::from_utf8_lossy(&buf[..pos]).into_owned();
            }
            let n = stream.read(&mut tmp).expect("read ws handshake");
            assert!(n > 0, "eof during ws handshake");
            buf.extend_from_slice(&tmp[..n]);
        };
        let key = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim().to_owned())
            })
            .expect("missing Sec-WebSocket-Key");
        let combined = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let accept = BASE64_STANDARD.encode(digest(&SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes()));
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).expect("write 101");
        stream.flush().expect("flush 101");
        head
    }

    fn test_read_ws_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
        let mut head = [0u8; 2];
        if stream.read_exact(&mut head).is_err() {
            return None;
        }
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len_code = head[1] & 0x7f;
        let len = match len_code {
            0..=125 => len_code as usize,
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).ok()?;
                u16::from_be_bytes(ext) as usize
            }
            127 => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).ok()?;
                u64::from_be_bytes(ext) as usize
            }
            _ => unreachable!(),
        };
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).ok()?;
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut payload).ok()?;
        }
        if masked {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
        }
        Some((opcode, payload))
    }

    fn test_read_ws_json(stream: &mut TcpStream) -> Value {
        loop {
            let (opcode, payload) = test_read_ws_frame(stream).expect("read client ws frame");
            if opcode == 0x1 {
                return serde_json::from_slice(&payload).expect("parse client ws json");
            }
            assert_ne!(opcode, 0x8, "unexpected client close before expected json");
        }
    }

    fn encode_test_ws_text_frame(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let mut frame = Vec::with_capacity(10 + payload.len());
        frame.push(0x81);
        let len = payload.len();
        if len <= 125 {
            frame.push(len as u8);
        } else if len <= u16::MAX as usize {
            frame.push(126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    fn test_write_ws_text(stream: &mut TcpStream, text: &str) {
        let frame = encode_test_ws_text_frame(text);
        stream.write_all(&frame).expect("write server text frame");
        stream.flush().expect("flush server text frame");
    }

    /// 仅用于故意发送超限帧的测试：客户端在 `ws_client.rs` 读取帧头后发现
    /// `payload_len > max_frame_bytes` 会立即报错并关闭 TCP 连接，而模拟服务端可能仍在
    /// 执行 `write_all`（例如 `MAX_WS_FRAME_BYTES + 128` 字节），从而触发
    /// `BrokenPipe` / `ConnectionReset` / `ConnectionAborted`。
    /// 普通帧仍须调用严格断言的 `test_write_ws_text`。
    fn test_write_ws_text_allow_disconnect(stream: &mut TcpStream, text: &str) {
        let frame = encode_test_ws_text_frame(text);
        if let Err(err) = stream.write_all(&frame).and_then(|()| stream.flush()) {
            assert!(
                matches!(
                    err.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                ),
                "unexpected server write error for oversized frame: {err}"
            );
        }
    }

    fn test_bind_loopback() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        (listener, port)
    }

    fn test_recv_event_timeout(
        rx: &smol::channel::Receiver<RelayPumpEvent>,
        timeout: Duration,
    ) -> RelayPumpEvent {
        smol::block_on(async {
            match smol::future::or(async { Some(rx.recv().await.expect("event")) }, async {
                smol::Timer::after(timeout).await;
                None
            })
            .await
            {
                Some(ev) => ev,
                None => panic!("timed out waiting for RelayPumpEvent after {timeout:?}"),
            }
        })
    }

    fn test_noop_rpc() -> RelayRpcHandler {
        Arc::new(|method, _params| Ok(json!({ "echoMethod": method })))
    }

    #[test]
    fn pump_rejects_desktop_continuous_semantics_without_connecting() {
        let mut config = RelayPumpConfig::new("http://127.0.0.1:1", "dev_1", "mid_1");
        config.link_semantics = RelayLinkSemantics::DesktopContinuous;
        config.initial_token = Some(RedactedToken::new("tok_123456789012345678"));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);
        assert!(!handle.is_running());
        match test_recv_event_timeout(&rx, Duration::from_secs(2)) {
            RelayPumpEvent::Error(msg) => assert!(msg.contains("语义不匹配")),
            other => panic!("expected semantics error, got {other:?}"),
        }
    }

    #[test]
    fn pump_handshake_enforces_no_device_id_and_1mib_frame_cap() {
        let (listener, port) = test_bind_loopback();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            let head = test_accept_ws_handshake(&mut stream);
            assert!(
                head.lines()
                    .all(|l| !l.to_ascii_lowercase().starts_with("x-device-id:")),
                "ws2 upgrade must NOT include X-Device-ID header"
            );
            assert!(head.contains("token=tok_handshake_secret_12"));
            let auth_init = test_read_ws_json(&mut stream);
            assert_eq!(auth_init["type"], "auth_init");
            assert_eq!(auth_init["device_sid"], "dev_hs_1");
            assert!(auth_init.get("role").is_none());
            test_write_ws_text(
                &mut stream,
                &json!({
                    "type": "auth_ack",
                    "device_sid": "dev_hs_1",
                    "terminal_sid": "term_hs_1",
                    "pair_status": "matched",
                    "server_ts": 1_700_000_010u64,
                })
                .to_string(),
            );
            // Send a single WS text frame strictly larger than 1 MiB to confirm cap enforcement.
            // 客户端读完帧头即按上限断开连接，这里仅对该超限帧容忍写端断连错误。
            let oversized = "a".repeat(MAX_WS_FRAME_BYTES + 128);
            test_write_ws_text_allow_disconnect(&mut stream, &oversized);
        });

        let mut config = RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_hs_1", "m1");
        config.initial_token = Some(RedactedToken::new("tok_handshake_secret_12"));
        config.network_retry_override = Some(Duration::from_secs(5));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);

        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Paired {
                device_sid: "dev_hs_1".to_owned(),
                terminal_sid: Some("term_hs_1".to_owned()),
            }
        );
        match test_recv_event_timeout(&rx, Duration::from_secs(5)) {
            RelayPumpEvent::Reconnecting { reason, .. } => {
                assert!(
                    reason.contains("超过限制") || reason.contains("1048576"),
                    "unexpected oversized error reason: {reason}"
                );
                assert!(!reason.contains("tok_handshake_secret_12"));
            }
            other => panic!("expected Reconnecting after >1MiB frame, got {other:?}"),
        }
        handle.stop();
        assert!(!handle.is_running());
        server.join().expect("server");
    }

    #[test]
    fn pump_heartbeat_resets_watchdog_then_reconnects_on_ack_timeout() {
        let (listener, port) = test_bind_loopback();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            test_accept_ws_handshake(&mut stream);
            let auth_init = test_read_ws_json(&mut stream);
            assert_eq!(auth_init["type"], "auth_init");
            test_write_ws_text(
                &mut stream,
                &json!({
                    "type": "auth_ack",
                    "device_sid": "dev_hb_1",
                    "pair_status": "waiting",
                })
                .to_string(),
            );
            // Answer 3 heartbeats to prove ACK keeps the watchdog alive beyond a single window.
            for _ in 0..3 {
                let hb = test_read_ws_json(&mut stream);
                assert_eq!(hb["type"], "pair_status_query");
                assert!(hb.get("device_sid").is_none());
                test_write_ws_text(
                    &mut stream,
                    &json!({
                        "type": "pair_status_ack",
                        "pair_status": "waiting",
                    })
                    .to_string(),
                );
            }
            // Then stop replying ACKs while keeping the socket open so the watchdog fires.
            while let Some((opcode, _)) = test_read_ws_frame(&mut stream) {
                if opcode == 0x8 {
                    break;
                }
            }
        });

        let mut config = RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_hb_1", "m1");
        config.initial_token = Some(RedactedToken::new("tok_hb_1234567890123456"));
        config.heartbeat_interval_override = Some(Duration::from_millis(60));
        config.ack_watchdog_override = Some(Duration::from_millis(160));
        config.network_retry_override = Some(Duration::from_secs(5));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);

        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        match test_recv_event_timeout(&rx, Duration::from_secs(5)) {
            RelayPumpEvent::Reconnecting { reason, .. } => {
                assert!(reason.contains("watchdog"), "unexpected reason: {reason}");
            }
            other => panic!("expected watchdog Reconnecting, got {other:?}"),
        }
        handle.stop();
        assert!(!handle.is_running());
        server.join().expect("server");
    }

    #[test]
    fn pump_reassembles_fragmented_rpc_and_sends_fragmented_response() {
        let (listener, port) = test_bind_loopback();
        let expected_blob = "R".repeat(1_200_000);
        let blob_for_handler = expected_blob.clone();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            test_accept_ws_handshake(&mut stream);
            let _ = test_read_ws_json(&mut stream);
            test_write_ws_text(
                &mut stream,
                &json!({
                    "type": "auth_ack",
                    "device_sid": "dev_rpc_1",
                    "terminal_sid": "term_rpc_1",
                    "pair_status": "matched",
                })
                .to_string(),
            );

            // Split the inbound RPC request across multiple fragments.
            let rpc_req = json!({
                "id": 99,
                "method": "session/bigRead",
                "params": { "note": "fragmented-input-ok", "pad": "p".repeat(1_200) },
            });
            let req_bytes = serde_json::to_vec(&rpc_req).expect("serialize req");
            let req_frags =
                encode_ws2_fragments_with_limits(7, &req_bytes, 700, MAX_MESSAGE_BYTES, 64)
                    .expect("split req");
            assert!(req_frags.len() >= 2);
            for frag in &req_frags {
                test_write_ws_text(&mut stream, &frag.to_string());
            }

            let mut saw_ack = false;
            let mut reassembler = Ws2Reassembler::default();
            let mut frag_count = 0usize;
            let response_bytes = loop {
                let msg = test_read_ws_json(&mut stream);
                match msg.get("type").and_then(Value::as_str) {
                    Some("rpc-frame-ack") => {
                        assert_eq!(msg["ackMessageSeq"], 7);
                        saw_ack = true;
                    }
                    Some("data") => {
                        let raw = serde_json::to_vec(&msg).expect("wire len");
                        assert!(raw.len() <= MAX_WS_FRAME_BYTES);
                        let parsed = parse_ws2_fragment_json(&raw).expect("parse resp fragment");
                        frag_count += 1;
                        if let Some(done) = reassembler.push(parsed, 1_000).expect("push resp") {
                            break done;
                        }
                    }
                    Some("pair_status_query") => {}
                    other => panic!("unexpected client frame: {other:?}"),
                }
            };
            assert!(saw_ack, "expected rpc-frame-ack for messageSeq=7");
            assert!(frag_count >= 2, "expected >1 MiB response to be fragmented");
            let decoded: Value = serde_json::from_slice(&response_bytes).expect("decode resp");
            assert_eq!(decoded["id"], 99);
            assert_eq!(
                decoded["result"]["blob"].as_str(),
                Some(expected_blob.as_str())
            );
        });

        let handler: RelayRpcHandler = Arc::new(move |method, params| {
            assert_eq!(method, "session/bigRead");
            assert_eq!(params["note"], "fragmented-input-ok");
            Ok(json!({ "blob": blob_for_handler }))
        });
        let mut config =
            RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_rpc_1", "m1");
        config.initial_token = Some(RedactedToken::new("tok_rpc_123456789012345"));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, handler, krx);

        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        assert!(matches!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Paired { .. }
        ));
        server.join().expect("server");
        handle.stop();
        assert!(!handle.is_running());
    }

    #[test]
    fn pump_streams_outbound_kernel_events_with_epoch_and_monotonic_seq() {
        let (listener, port) = test_bind_loopback();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            test_accept_ws_handshake(&mut stream);
            let _ = test_read_ws_json(&mut stream);
            test_write_ws_text(
                &mut stream,
                &json!({
                    "type": "auth_ack",
                    "device_sid": "dev_ev_1",
                    "terminal_sid": "term_ev_1",
                    "pair_status": "matched",
                })
                .to_string(),
            );

            let mut reassembler = Ws2Reassembler::default();
            let mut seen = Vec::new();
            while seen.len() < 2 {
                let msg = test_read_ws_json(&mut stream);
                if msg.get("type").and_then(Value::as_str) != Some("data") {
                    continue;
                }
                let raw = serde_json::to_vec(&msg).expect("raw");
                let frag = parse_ws2_fragment_json(&raw).expect("frag");
                if let Some(bytes) = reassembler.push(frag, 1_000).expect("push") {
                    let inbound = parse_ws2_inbound_json(&bytes).expect("parse event envelope");
                    match inbound {
                        Ws2InboundFrame::Event {
                            profile,
                            log_epoch,
                            seq,
                            kind,
                            payload,
                            ..
                        } => {
                            assert_eq!(profile, RelayLinkSemantics::WebRemoteReplayable);
                            assert_eq!(log_epoch, "ep_live_99");
                            seen.push((seq, kind, payload));
                        }
                        other => panic!("expected Event envelope, got {other:?}"),
                    }
                }
            }
            assert_eq!(seen[0].0, 1);
            assert_eq!(seen[0].1, "kernel.frame");
            assert_eq!(seen[0].2["delta"], "hi");
            assert_eq!(seen[1].0, 2);
            assert_eq!(seen[1].1, "kernel.storage");
            assert_eq!(seen[1].2["phase"], "ready");
        });

        let mut config = RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_ev_1", "m1");
        config.log_epoch = "ep_live_99".to_owned();
        config.initial_token = Some(RedactedToken::new("tok_ev_1234567890123456"));
        let (ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);

        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        assert!(matches!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Paired { .. }
        ));
        ktx.send_blocking(json!({ "kind": "kernel.frame", "payload": { "delta": "hi" } }))
            .expect("send event 1");
        ktx.send_blocking(json!({ "kind": "kernel.storage", "payload": { "phase": "ready" } }))
            .expect("send event 2");

        server.join().expect("server");
        handle.stop();
        assert!(!handle.is_running());
    }

    #[test]
    fn pump_honors_kicked_single_retry_cooldown_then_stops() {
        let (listener, port) = test_bind_loopback();
        let server = thread::spawn(move || {
            for conn_idx in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                let head = loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&buf[..pos]).into_owned();
                    }
                    let n = stream.read(&mut tmp).expect("read req");
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                };
                if head.starts_with("POST /api/v1/remote/token ") {
                    let body = r#"{"code":0,"msg":"ok","data":{"token":"tok_kicked_second_12345","expires_in":60}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).expect("write token");
                    stream.flush().expect("flush token");
                    // Accept the subsequent WS upgrade for the retry.
                    let (mut ws_stream, _) = listener.accept().expect("accept retry ws");
                    ws_stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .expect("read timeout");
                    test_accept_ws_handshake(&mut ws_stream);
                    let _ = test_read_ws_json(&mut ws_stream);
                    test_write_ws_text(
                        &mut ws_stream,
                        &json!({ "type": "error", "code": "KICKED", "message": "replaced again" })
                            .to_string(),
                    );
                    return;
                }
                assert_eq!(conn_idx, 0);
                // First connection is directly upgraded using initial_token.
                let key = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.trim()
                            .eq_ignore_ascii_case("sec-websocket-key")
                            .then(|| value.trim().to_owned())
                    })
                    .expect("missing key");
                let combined = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
                let accept =
                    BASE64_STANDARD.encode(digest(&SHA1_FOR_LEGACY_USE_ONLY, combined.as_bytes()));
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\n\
Upgrade: websocket\r\n\
Connection: Upgrade\r\n\
Sec-WebSocket-Accept: {accept}\r\n\r\n"
                );
                stream.write_all(resp.as_bytes()).expect("write 101");
                stream.flush().expect("flush 101");
                let _ = test_read_ws_json(&mut stream);
                test_write_ws_text(
                    &mut stream,
                    &json!({ "type": "error", "code": "KICKED", "message": "replaced once" })
                        .to_string(),
                );
            }
        });

        let mut config =
            RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_kick_1", "m1");
        config.jwt = Some(RedactedToken::new("jwt_kicked_secret_value"));
        config.initial_token = Some(RedactedToken::new("tok_kicked_first_123456"));
        config.kicked_retry_override = Some(Duration::from_millis(20));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);

        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Kicked {
                retry_after_ms: Some(20)
            }
        );
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Kicked {
                retry_after_ms: None
            }
        );
        server.join().expect("server");
        handle.stop();
        assert!(!handle.is_running());
    }

    #[test]
    fn pump_stops_immediately_on_http_401_and_redacts_token() {
        let (listener, port) = test_bind_loopback();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            hits_srv.fetch_add(1, Ordering::AcqRel);
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let resp =
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(resp.as_bytes()).expect("write 401");
            stream.flush().expect("flush 401");
        });

        let secret = "tok_401_must_not_leak_99";
        let mut config = RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_401", "m1");
        config.initial_token = Some(RedactedToken::new(secret));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);

        match test_recv_event_timeout(&rx, Duration::from_secs(5)) {
            RelayPumpEvent::AuthRequired(msg) => {
                assert!(msg.contains("401"), "expected 401 mention: {msg}");
                assert!(!msg.contains(secret), "secret leaked in error: {msg}");
            }
            other => panic!("expected AuthRequired, got {other:?}"),
        }
        server.join().expect("server");
        handle.stop();
        assert!(!handle.is_running());
        assert_eq!(hits.load(Ordering::Acquire), 1);
    }

    #[test]
    fn pump_handle_stop_terminates_cleanly() {
        let (listener, port) = test_bind_loopback();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            test_accept_ws_handshake(&mut stream);
            let _ = test_read_ws_json(&mut stream);
            test_write_ws_text(
                &mut stream,
                &json!({
                    "type": "auth_ack",
                    "device_sid": "dev_stop_1",
                    "pair_status": "waiting",
                })
                .to_string(),
            );
            // Expect close frame from client when stop() is called.
            let frame = test_read_ws_frame(&mut stream);
            assert!(matches!(frame, Some((0x8, _)) | None));
        });

        let mut config =
            RelayPumpConfig::new(format!("http://127.0.0.1:{port}"), "dev_stop_1", "m1");
        config.initial_token = Some(RedactedToken::new("tok_stop_12345678901234"));
        let (_ktx, krx) = smol::channel::unbounded();
        let (handle, rx) = RelayWsPump::start(config, test_noop_rpc(), krx);
        assert!(handle.is_running());
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Connected
        );
        handle.stop();
        assert!(!handle.is_running());
        assert_eq!(
            test_recv_event_timeout(&rx, Duration::from_secs(5)),
            RelayPumpEvent::Disconnected
        );
        server.join().expect("server");
    }
}
