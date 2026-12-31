//! GPUI 原生壳自动更新引擎（W2-11）。
//!
//! 对齐 `docs/desktop/gpui-auto-update-and-packaging.md` 与 Electron 4.3.0 更新语义：
//! - 服务端 manifest provider（`GET /api/v1/releases/electron/manifest` + `NIBI_UPDATE_FEED_URL` 覆盖）；
//! - 面向 `latest*.yml` 的严格 YAML 解析与多语言 `releaseNotesByLocale`、UTC 稳定日期格式；
//! - Linux 按当前安装形态（AppImage / deb / rpm / pacman）严格过滤，缺格式 fail-closed 禁止跨格式回退；
//! - 流式下载（纯 Rust `reqwest` 流式传输 + 取消标志立即终止）与 SHA-512 / SHA-256 完整性校验；
//! - 单一状态机 `UpdateStateMachine`（分离远端目标与本地 ready 包、`InstallHandoffState` 安装锁、
//!   15min/2min 轮询、通道切换与在途延迟刷新、按通道跳过版本、自动下载偏好、被更高版本替代、
//!   下载失败/取消恢复与 `pendingPostUpdateReleaseNotes` 启停水合）。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use url::Url;

use crate::http::{HttpRequest, HttpTransport};
use crate::i18n::{Locale, format as i18n_format, t};
use crate::share::DEFAULT_API_ORIGIN;

pub const DEFAULT_GITHUB_RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/Ebonyhtx/nibi-client/releases/latest";
pub const DEFAULT_GITHUB_RELEASES_PAGE_URL: &str =
    "https://github.com/Ebonyhtx/nibi-client/releases";
pub const GITHUB_RELEASES_ACCEPT_HEADER: &str = "application/vnd.github+json";
pub const ELECTRON_MANIFEST_API_PATH: &str = "/api/v1/releases/electron/manifest";
pub const MANIFEST_ACCEPT_HEADER: &str = "application/x-yaml,text/yaml,text/plain,*/*";
pub const AUTO_UPDATE_POLL_IDLE_SECS: u64 = 15 * 60;
pub const AUTO_UPDATE_POLL_VISIBLE_SECS: u64 = 2 * 60;
pub const UPDATE_FEED_URL_ENV: &str = "NIBI_UPDATE_FEED_URL";
pub const UPDATE_FEED_URL_SWITCH: &str = "--nibi-update-feed-url";
pub const DEV_AUTO_UPDATE_ENV: &str = "NIBI_AUTO_UPDATE_DEV";
pub const DEV_AUTO_UPDATE_SWITCH: &str = "--nibi-auto-update-dev";
pub const DEV_AUTO_UPDATE_VERSION_ENV: &str = "NIBI_AUTO_UPDATE_DEV_VERSION";
pub const DEV_AUTO_UPDATE_VERSION_SWITCH: &str = "--nibi-auto-update-dev-version";
pub const LINUX_PACKAGE_TYPE_ENV: &str = "NIBI_LINUX_PACKAGE_TYPE";
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

// ── Semver 解析与比较 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSemver {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Vec<String>,
}

/// 兼容 `v4.3.1`、标准 SemVer 与服务端简写（`"45"` → `45.0.0`、`"4.5"` → `4.5.0`）。
pub fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim();
    let normalized = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if normalized.is_empty() {
        return None;
    }
    let without_build = normalized.split('+').next().unwrap_or(normalized);
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => {
            if p.is_empty() {
                return None;
            }
            (c, Some(p))
        }
        None => (without_build, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let parse_num = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let (major, minor, patch) = match parts.as_slice() {
        [maj] if pre.is_none() => (parse_num(maj)?, 0, 0),
        [maj, min] if pre.is_none() => (parse_num(maj)?, parse_num(min)?, 0),
        [maj, min, pat] => (parse_num(maj)?, parse_num(min)?, parse_num(pat)?),
        _ => return None,
    };
    let prerelease = match pre {
        Some(raw_pre) => {
            let mut idents = Vec::new();
            for ident in raw_pre.split('.') {
                if ident.is_empty()
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                idents.push(ident.to_owned());
            }
            idents
        }
        None => Vec::new(),
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_prerelease(left: &[String], right: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left.is_empty(), right.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let len = left.len().max(right.len());
    for idx in 0..len {
        let Some(l) = left.get(idx) else {
            return Ordering::Less;
        };
        let Some(r) = right.get(idx) else {
            return Ordering::Greater;
        };
        let l_num = l.bytes().all(|b| b.is_ascii_digit());
        let r_num = r.bytes().all(|b| b.is_ascii_digit());
        let ord = match (l_num, r_num) {
            (true, true) => l
                .parse::<u128>()
                .unwrap_or(0)
                .cmp(&r.parse::<u128>().unwrap_or(0)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => l.cmp(r),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

pub fn compare_semver(left: &str, right: &str) -> Option<std::cmp::Ordering> {
    let l = parse_semver(left)?;
    let r = parse_semver(right)?;
    Some(
        l.major
            .cmp(&r.major)
            .then_with(|| l.minor.cmp(&r.minor))
            .then_with(|| l.patch.cmp(&r.patch))
            .then_with(|| compare_prerelease(&l.prerelease, &r.prerelease)),
    )
}

/// 严格按 SemVer 比较；任一侧无法解析为合法 SemVer 时 fail-closed 返回 `false`，避免非法字符串（如 `".."`）被判为新版本。
pub fn is_version_greater_than(candidate: &str, baseline: &str) -> bool {
    matches!(
        compare_semver(candidate, baseline),
        Some(std::cmp::Ordering::Greater)
    )
}

/// 无法解析 semver 时保守返回 `false`（不丢弃 pending 说明）。
pub fn is_version_less_than(candidate: &str, baseline: &str) -> bool {
    if candidate.trim() == baseline.trim() {
        return false;
    }
    matches!(
        compare_semver(candidate, baseline),
        Some(std::cmp::Ordering::Less)
    )
}

pub fn is_same_version(left: &str, right: &str) -> bool {
    if left.trim() == right.trim() {
        return true;
    }
    matches!(compare_semver(left, right), Some(std::cmp::Ordering::Equal))
}

// ── 通道 / 平台 / Linux 安装形态 ───────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    #[default]
    Stable,
    Preview,
}

impl ReleaseChannel {
    pub fn from_preview_flag(receive_preview: bool) -> Self {
        if receive_preview {
            Self::Preview
        } else {
            Self::Stable
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("preview") || raw.trim() == "3" {
            Self::Preview
        } else {
            Self::Stable
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }

    pub fn api_value(self) -> &'static str {
        match self {
            Self::Stable => "1",
            Self::Preview => "3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinuxPackageKind {
    AppImage,
    Deb,
    Rpm,
    Pacman,
    Standalone,
}

impl LinuxPackageKind {
    pub fn from_marker(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "appimage" => Some(Self::AppImage),
            "deb" => Some(Self::Deb),
            "rpm" => Some(Self::Rpm),
            "pacman" | "arch" => Some(Self::Pacman),
            "standalone" => Some(Self::Standalone),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppImage => "AppImage",
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::Pacman => "pacman",
            Self::Standalone => "standalone",
        }
    }

    pub fn allowed_extensions(self) -> &'static [&'static str] {
        match self {
            Self::AppImage | Self::Standalone => &[".appimage"],
            Self::Deb => &[".deb"],
            Self::Rpm => &[".rpm"],
            Self::Pacman => &[".pkg.tar.zst", ".pacman"],
        }
    }
}

pub fn detect_linux_package_kind() -> Option<LinuxPackageKind> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let exe = std::env::current_exe().ok();
    Some(detect_linux_package_kind_with(
        |name| std::env::var(name).ok(),
        exe.as_deref(),
    ))
}

pub fn detect_linux_package_kind_with(
    get_env: impl Fn(&str) -> Option<String>,
    exe_path: Option<&Path>,
) -> LinuxPackageKind {
    if let Some(raw) = get_env(LINUX_PACKAGE_TYPE_ENV)
        && let Some(kind) = LinuxPackageKind::from_marker(&raw)
    {
        return kind;
    }
    if get_env("APPIMAGE")
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        return LinuxPackageKind::AppImage;
    }
    if let Some(exe) = exe_path
        && let Some(exe_dir) = exe.parent()
    {
        let candidates = [
            exe_dir.join("resources").join("package-type"),
            exe_dir.join("package-type"),
            exe_dir
                .parent()
                .map(|p| p.join("share").join("nibi").join("package-type"))
                .unwrap_or_else(|| exe_dir.join("package-type")),
        ];
        for marker in candidates {
            if let Ok(raw) = fs::read_to_string(&marker)
                && let Some(kind) = LinuxPackageKind::from_marker(&raw)
            {
                return kind;
            }
        }
    }
    LinuxPackageKind::Standalone
}

pub fn release_platform_for(os: &str, arch: &str) -> String {
    let mapped_os = match os {
        "windows" | "win32" => "windows",
        "macos" | "darwin" => "darwin",
        "linux" => "linux",
        other => other,
    };
    let mapped_arch = match arch {
        "aarch64" | "arm64" => "aarch64",
        "x86_64" | "x64" => "x86_64",
        "x86" | "ia32" => "x86",
        other => other,
    };
    format!("{mapped_os}-{mapped_arch}")
}

pub fn current_release_platform() -> String {
    let arch = std::env::var("TEST_UPDATER_ARCH")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| std::env::consts::ARCH.to_owned());
    release_platform_for(std::env::consts::OS, &arch)
}

pub fn resolve_endpoint_origin_with(get_env: impl Fn(&str) -> Option<String>) -> String {
    let non_empty = |name: &str| {
        get_env(name)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let is_test = non_empty("NIBI_ENV").is_some_and(|v| v.eq_ignore_ascii_case("test"));
    let raw = non_empty("NIBI_BASE_URL")
        .or_else(|| non_empty("NIBI_ENDPOINT_ORIGIN"))
        .or_else(|| {
            if is_test {
                non_empty("NIBI_TEST_BASE_URL")
            } else {
                non_empty("NIBI_PRODUCTION_BASE_URL")
            }
        })
        .unwrap_or_else(|| DEFAULT_API_ORIGIN.to_owned());
    let trimmed = raw.trim_end_matches('/');
    trimmed
        .strip_suffix("/api/v1")
        .unwrap_or(trimmed)
        .to_owned()
}

pub fn resolve_endpoint_origin() -> String {
    resolve_endpoint_origin_with(|name| std::env::var(name).ok())
}

// ── 运行时配置 ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRuntimeConfig {
    pub is_packaged: bool,
    pub production_flavor: bool,
    pub dev_enabled: bool,
    pub current_version: String,
    pub endpoint_origin: String,
    pub feed_url_override: Option<String>,
    pub release_platform: String,
    pub linux_package_kind: Option<LinuxPackageKind>,
    pub device_mid: Option<String>,
}

fn is_truthy_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes")
    )
}

fn read_cli_switch_value(args: &[String], switch_name: &str) -> Option<String> {
    let equals_prefix = format!("{switch_name}=");
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(rest) = arg.strip_prefix(&equals_prefix) {
            return Some(rest.trim().to_owned());
        }
        if arg == switch_name {
            if let Some(next) = args.get(index + 1)
                && !next.starts_with("--")
            {
                return Some(next.trim().to_owned());
            }
            return Some(String::new());
        }
        index += 1;
    }
    None
}

impl UpdateRuntimeConfig {
    pub fn from_process(device_mid: Option<String>) -> Self {
        let args: Vec<String> = std::env::args().skip(1).collect();
        Self::from_env_and_args(
            &args,
            |name| std::env::var(name).ok(),
            !cfg!(debug_assertions),
            crate::native_shell::is_production_flavor(),
            crate::about::product_version(),
            current_release_platform(),
            detect_linux_package_kind(),
            device_mid,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_env_and_args(
        args: &[String],
        get_env: impl Fn(&str) -> Option<String>,
        is_packaged: bool,
        production_flavor: bool,
        compiled_version: &str,
        release_platform: String,
        linux_package_kind: Option<LinuxPackageKind>,
        device_mid: Option<String>,
    ) -> Self {
        let dev_enabled = is_truthy_flag(get_env(DEV_AUTO_UPDATE_ENV).as_deref())
            || read_cli_switch_value(args, DEV_AUTO_UPDATE_SWITCH).is_some();
        let feed_url_override = read_cli_switch_value(args, UPDATE_FEED_URL_SWITCH)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                get_env(UPDATE_FEED_URL_ENV)
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
            });
        let dev_version = if !is_packaged && dev_enabled {
            get_env(DEV_AUTO_UPDATE_VERSION_ENV)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    read_cli_switch_value(args, DEV_AUTO_UPDATE_VERSION_SWITCH)
                        .filter(|value| !value.is_empty())
                })
                .filter(|candidate| parse_semver(candidate).is_some())
        } else {
            None
        };
        Self {
            is_packaged,
            production_flavor,
            dev_enabled,
            current_version: dev_version.unwrap_or_else(|| compiled_version.to_owned()),
            endpoint_origin: resolve_endpoint_origin_with(&get_env),
            feed_url_override,
            release_platform,
            linux_package_kind,
            device_mid: device_mid
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        }
    }

    pub fn can_use_updater(&self) -> bool {
        if !self.production_flavor && !self.dev_enabled {
            return false;
        }
        self.is_packaged || self.dev_enabled
    }

    pub fn is_dev_relaunch_mode(&self) -> bool {
        !self.is_packaged && self.dev_enabled
    }
}

// ── Release Notes 与日期格式 ───────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedReleaseNotes {
    pub title: String,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostUpdateReleaseNotes {
    pub version: String,
    pub title: String,
    pub markdown: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_notes_by_locale: Option<BTreeMap<String, LocalizedReleaseNotes>>,
}

impl PostUpdateReleaseNotes {
    /// 与 `packages/ui/src/updateReleaseNotes.ts` 保持同一回退规则：
    /// 中文优先 `zh-CN` 再回退默认正文；非中文优先当前 locale → `en-US` → 默认正文。
    pub fn localized_for(&self, locale: Locale) -> LocalizedReleaseNotes {
        let key = locale.key();
        if let Some(map) = &self.release_notes_by_locale {
            if let Some(entry) = map.get(key) {
                return entry.clone();
            }
            if locale != Locale::ZhCn
                && let Some(en) = map.get("en-US")
            {
                return en.clone();
            }
        }
        LocalizedReleaseNotes {
            title: self.title.clone(),
            markdown: self.markdown.clone(),
        }
    }
}

fn derive_release_notes_title(markdown: &str, version: &str) -> String {
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("# ")
            && !heading.trim().is_empty()
        {
            return heading.trim().to_owned();
        }
    }
    format!("Release v{version}")
}

/// 按 UTC 日历日期格式化 feed 中的 `releaseDate`，避免美洲等时区显示为前一天。
pub fn format_release_date_utc(raw: Option<&str>, locale: Locale) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Some((year, month, day)) = parse_iso8601_utc_date(trimmed) else {
        return Some(trimmed.to_owned());
    };
    match crate::i18n::to_zh_or_en_locale(locale) {
        Locale::ZhCn => Some(format!("{year}年{month}月{day}日")),
        _ => {
            let month_name = match month {
                1 => "January",
                2 => "February",
                3 => "March",
                4 => "April",
                5 => "May",
                6 => "June",
                7 => "July",
                8 => "August",
                9 => "September",
                10 => "October",
                11 => "November",
                12 => "December",
                _ => return Some(trimmed.to_owned()),
            };
            Some(format!("{month_name} {day}, {year}"))
        }
    }
}

fn parse_iso8601_utc_date(input: &str) -> Option<(i32, u32, u32)> {
    // 原因：远端不可信 releaseDate 含多字节 UTF-8 时，按字节索引切片会 panic 导致整个桌面进程崩溃。
    // 修复：ISO-8601 日期时间只允许纯 ASCII，非 ASCII 直接返回 None 并全程使用 .get(...) 安全切片。
    if !input.is_ascii() {
        return None;
    }
    let bytes = input.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = input.get(0..4)?.parse().ok()?;
    let month: u32 = input.get(5..7)?.parse().ok()?;
    let day: u32 = input.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if bytes.len() == 10 {
        return Some((year, month, day));
    }
    if bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ' {
        return Some((year, month, day));
    }
    let time_part = input.get(11..)?;
    if time_part.len() < 5 {
        return Some((year, month, day));
    }
    let hour: i64 = time_part.get(0..2)?.parse().ok()?;
    let minute: i64 = time_part.get(3..5)?.parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    let mut offset_minutes: i64 = 0;
    if let Some(rest_after_hm) = time_part.get(5..)
        && let Some(tz_pos) = rest_after_hm.find(['+', '-'])
    {
        let tz = rest_after_hm.get(tz_pos..)?;
        let sign: i64 = if tz.starts_with('-') { -1 } else { 1 };
        let tz_digits = tz.get(1..)?;
        let (tz_h, tz_m) = if let Some((h, m)) = tz_digits.split_once(':') {
            (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
        } else if tz_digits.len() >= 4 {
            (
                tz_digits.get(0..2)?.parse::<i64>().ok()?,
                tz_digits.get(2..4)?.parse::<i64>().ok()?,
            )
        } else {
            return None;
        };
        offset_minutes = sign * (tz_h * 60 + tz_m);
    }
    let total_minutes = hour * 60 + minute - offset_minutes;
    let day_delta = total_minutes.div_euclid(1440);
    let days = days_from_civil(year, month, day) + day_delta;
    Some(civil_from_days(days))
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (if month <= 2 { y + 1 } else { y }) as i32;
    (year, month, day)
}

// ── Manifest URL 构造与严格 YAML 解析 ──────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedUpdateFile {
    pub url: String,
    pub cache_filename: String,
    pub sha512: Option<String>,
    pub sha2: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUpdateManifest {
    pub version: String,
    pub channel: ReleaseChannel,
    pub file: ResolvedUpdateFile,
    pub release_date: Option<String>,
    pub release_notes: Option<PostUpdateReleaseNotes>,
}

pub fn build_manifest_url(
    endpoint_origin: &str,
    feed_url_override: Option<&str>,
    platform: &str,
    device_mid: Option<&str>,
    channel: ReleaseChannel,
) -> Result<Url, String> {
    let explicit = feed_url_override.map(str::trim).filter(|s| !s.is_empty());
    let origin = endpoint_origin.trim().trim_end_matches('/');
    // 开源默认模式：未配置自定义更新源与自建端点时，直连 GitHub Releases 最新版本接口，
    // 绝不向第三方附加设备指纹（device_mid）或私有官服路径。
    if explicit.is_none() && origin.is_empty() {
        return Url::parse(DEFAULT_GITHUB_RELEASES_LATEST_URL)
            .map_err(|error| format!("构造 GitHub Releases 更新 URL 失败：{error}"));
    }
    let base = match explicit {
        Some(url_str) => {
            Url::parse(url_str).map_err(|error| format!("无效的更新 manifest URL：{error}"))?
        }
        None => Url::parse(&format!("{origin}{ELECTRON_MANIFEST_API_PATH}"))
            .map_err(|error| format!("构造更新 manifest URL 失败：{error}"))?,
    };
    if base.scheme() != "http" && base.scheme() != "https" {
        return Err("更新 manifest URL 仅支持 http/https".to_owned());
    }
    let mut url = base.clone();
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "platform" && k != "channel" && k != "device_mid")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (k, v) in existing {
            pairs.append_pair(&k, &v);
        }
        pairs.append_pair("platform", platform.trim());
        if let Some(mid) = device_mid.map(str::trim).filter(|s| !s.is_empty()) {
            pairs.append_pair("device_mid", mid);
        }
        pairs.append_pair("channel", channel.api_value());
    }
    Ok(url)
}

fn is_github_releases_api_url(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case("api.github.com"))
        && url.path().contains("/releases")
}

pub fn redact_url_for_log(raw: &str) -> String {
    let Ok(mut url) = Url::parse(raw) else {
        return "<invalid-url>".to_owned();
    };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let had_query = url.query().is_some();
    url.set_query(None);
    url.set_fragment(None);
    if had_query {
        format!("{url}?<redacted>")
    } else {
        url.to_string()
    }
}

pub fn fetch_update_manifest(
    transport: &dyn HttpTransport,
    config: &UpdateRuntimeConfig,
    channel: ReleaseChannel,
) -> Result<ParsedUpdateManifest, String> {
    let manifest_url = build_manifest_url(
        &config.endpoint_origin,
        config.feed_url_override.as_deref(),
        &config.release_platform,
        config.device_mid.as_deref(),
        channel,
    )?;
    let is_github = is_github_releases_api_url(&manifest_url);
    let request = if is_github {
        HttpRequest::get(manifest_url.as_str())
            .header("Accept", GITHUB_RELEASES_ACCEPT_HEADER)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", format!("NIBI/{}", config.current_version))
            .timeout(20)
    } else {
        let mut req = HttpRequest::get(manifest_url.as_str())
            .header("Accept", MANIFEST_ACCEPT_HEADER)
            .header("X-Platform", &config.release_platform)
            .header("X-Release-Channel", channel.api_value())
            .timeout(20);
        if let Some(mid) = &config.device_mid {
            req = req.header("X-Device-Mid", mid);
        }
        req
    };
    let response = transport.execute(&request)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("更新清单请求失败（HTTP {}）", response.status));
    }
    if response.body.is_empty() {
        return Err("更新清单响应为空".to_owned());
    }
    if response.body.len() > MAX_MANIFEST_BYTES {
        return Err("更新清单响应体超过 2 MiB 上限".to_owned());
    }
    let text = String::from_utf8(response.body)
        .map_err(|_| "更新清单响应不是合法 UTF-8 文本".to_owned())?;
    if is_github || text.trim_start().starts_with('{') {
        return parse_github_release_json(
            &text,
            &config.release_platform,
            channel,
            config.linux_package_kind,
            Some(transport),
            &config.current_version,
        );
    }
    // 保留清单 URL 自身路径（仅清 query/fragment），按 RFC 3986 使相对文件名正确解析到同级镜像目录。
    let mut base_url = manifest_url.clone();
    base_url.set_query(None);
    base_url.set_fragment(None);
    parse_update_manifest_yaml(&text, &base_url, channel, config.linux_package_kind)
}

/// 解析标准 `SHA256SUMS.txt`（`<64-hex>  <filename>` 或 `<64-hex> *<filename>`）。
pub fn parse_sha256sums_text(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hash) = parts.next().map(str::trim) else {
            continue;
        };
        let Some(rest) = parts.next().map(str::trim) else {
            continue;
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let filename = rest.trim_start_matches('*').trim().trim_start_matches("./");
        if !filename.is_empty() {
            map.insert(filename.to_owned(), hash.to_ascii_lowercase());
        }
    }
    map
}

fn extract_release_version(tag: &str) -> Option<String> {
    let trimmed = tag.trim();
    let candidate = if parse_semver(trimmed).is_some() {
        trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed)
    } else if let Some((_, rest)) = trimmed
        .rsplit_once("-v")
        .or_else(|| trimmed.rsplit_once("-V"))
        && parse_semver(rest).is_some()
    {
        rest
    } else {
        return None;
    };
    if candidate.is_empty()
        || candidate == "."
        || candidate == ".."
        || candidate.contains("..")
        || candidate.contains(['/', '\\'])
        || candidate.chars().any(char::is_control)
        || parse_semver(candidate).is_none()
    {
        return None;
    }
    Some(candidate.to_owned())
}

fn asset_matches_arch(lower_name: &str, want_arm64: bool) -> bool {
    let has_arm64 = lower_name.contains("arm64") || lower_name.contains("aarch64");
    let has_x64 = lower_name.contains("x86_64")
        || lower_name.contains("x64")
        || lower_name.contains("amd64")
        || lower_name.contains("win64");
    if want_arm64 { !has_x64 } else { !has_arm64 }
}

fn is_auxiliary_release_asset(lower_name: &str) -> bool {
    lower_name == "sha256sums.txt"
        || lower_name.ends_with(".sha256")
        || lower_name.ends_with(".sha512")
        || lower_name.ends_with(".sig")
        || lower_name.ends_with(".asc")
        || lower_name.ends_with(".blockmap")
        || lower_name.ends_with(".yml")
        || lower_name.ends_with(".yaml")
}

/// 解析 GitHub Releases `/releases/latest` JSON 响应，并按当前平台/Linux 打包形态严格筛选安装包与校验和。
pub fn parse_github_release_json(
    raw: &str,
    release_platform: &str,
    channel: ReleaseChannel,
    linux_package_kind: Option<LinuxPackageKind>,
    transport: Option<&dyn HttpTransport>,
    user_agent_version: &str,
) -> Result<ParsedUpdateManifest, String> {
    let value: serde_json::Value = serde_json::from_str(raw)
        .map_err(|error| format!("GitHub Releases 响应不是合法 JSON：{error}"))?;
    let Some(obj) = value.as_object() else {
        return Err("GitHub Releases 响应不是 JSON 对象".to_owned());
    };
    let tag_name = obj
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "GitHub Release 缺少 tag_name 字段".to_owned())?;
    let version = extract_release_version(tag_name)
        .ok_or_else(|| format!("GitHub Release 包含非法版本号：{tag_name}"))?;
    let assets = obj
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "GitHub Release 缺少 assets 列表".to_owned())?;

    let platform_lower = release_platform.trim().to_ascii_lowercase();
    let is_windows = platform_lower.starts_with("windows") || platform_lower.starts_with("win");
    let is_linux = platform_lower.starts_with("linux");
    let is_macos = platform_lower.starts_with("darwin") || platform_lower.starts_with("macos");
    let want_arm64 = platform_lower.contains("arm64") || platform_lower.contains("aarch64");
    let linux_exts = if is_linux {
        linux_package_kind.map(LinuxPackageKind::allowed_extensions)
    } else {
        None
    };

    let mut candidates: Vec<(u8, &serde_json::Value, String, Url)> = Vec::new();
    for asset in assets {
        let Some(name) = asset
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let lower_name = name.to_ascii_lowercase();
        if is_auxiliary_release_asset(&lower_name) {
            continue;
        }
        let Some(download_raw) = asset
            .get("browser_download_url")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(download_url) = Url::parse(download_raw) else {
            continue;
        };
        if download_url.scheme() != "https" && download_url.scheme() != "http" {
            continue;
        }
        if !asset_matches_arch(&lower_name, want_arm64) {
            continue;
        }

        let priority = if is_windows {
            if lower_name.ends_with(".exe") {
                if lower_name.contains("setup") || lower_name.contains("installer") {
                    Some(0)
                } else {
                    Some(1)
                }
            } else if lower_name.ends_with(".msi") {
                Some(2)
            } else {
                None
            }
        } else if is_linux {
            if let Some(exts) = linux_exts {
                if exts.iter().any(|ext| lower_name.ends_with(ext)) {
                    Some(0)
                } else {
                    None
                }
            } else if lower_name.ends_with(".appimage") {
                Some(0)
            } else if lower_name.ends_with(".deb") {
                Some(1)
            } else if lower_name.ends_with(".rpm") {
                Some(2)
            } else if lower_name.ends_with(".pkg.tar.zst") {
                Some(3)
            } else if lower_name.ends_with(".tar.gz") {
                Some(4)
            } else {
                None
            }
        } else if is_macos {
            if lower_name.ends_with(".dmg") {
                Some(0)
            } else if lower_name.ends_with(".pkg") {
                Some(1)
            } else if lower_name.ends_with(".zip") {
                Some(2)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(score) = priority {
            candidates.push((score, asset, name.to_owned(), download_url));
        }
    }
    candidates.sort_by_key(|(score, _, _, _)| *score);

    let (_, chosen_asset, asset_name, download_url) =
        candidates.into_iter().next().ok_or_else(|| {
            if let Some(exts) = linux_exts {
                format!(
                    "GitHub Release 缺少匹配当前安装形态的产物（{}）",
                    exts.join(" / ")
                )
            } else {
                format!("GitHub Release 未包含匹配平台 {release_platform} 的安装包资产")
            }
        })?;

    let cache_filename = sanitize_cache_filename(&asset_name)?;
    let size = chosen_asset.get("size").and_then(serde_json::Value::as_u64);

    let mut sha512: Option<String> = None;
    let mut sha2: Option<String> = None;
    if let Some(digest) = chosen_asset
        .get("digest")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
    {
        if let Some(rest) = digest
            .strip_prefix("sha512:")
            .or_else(|| digest.strip_prefix("SHA512:"))
        {
            sha512 = Some(rest.trim().to_owned());
        } else if let Some(rest) = digest
            .strip_prefix("sha256:")
            .or_else(|| digest.strip_prefix("SHA256:"))
        {
            sha2 = Some(rest.trim().to_owned());
        }
    }
    if sha512.is_none()
        && let Some(raw_sha512) = chosen_asset
            .get("sha512")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        sha512 = Some(raw_sha512.to_owned());
    }
    if sha2.is_none()
        && let Some(raw_sha256) = chosen_asset
            .get("sha256")
            .or_else(|| chosen_asset.get("sha2"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        sha2 = Some(raw_sha256.to_owned());
    }

    if sha512.is_none()
        && sha2.is_none()
        && let Some(http) = transport
        && let Some(sums_url) = assets.iter().find_map(|asset| {
            let name = asset.get("name").and_then(serde_json::Value::as_str)?;
            if !name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                return None;
            }
            let raw_url = asset
                .get("browser_download_url")
                .and_then(serde_json::Value::as_str)?;
            let parsed = Url::parse(raw_url).ok()?;
            (parsed.scheme() == "https" || parsed.scheme() == "http").then_some(parsed)
        })
    {
        let req = HttpRequest::get(sums_url.as_str())
            .header("User-Agent", format!("NIBI/{user_agent_version}"))
            .timeout(20);
        if let Ok(resp) = http.execute(&req)
            && (200..300).contains(&resp.status)
            && resp.body.len() <= MAX_MANIFEST_BYTES
            && let Ok(sums_text) = String::from_utf8(resp.body)
        {
            let map = parse_sha256sums_text(&sums_text);
            if let Some(found) = map.get(&asset_name).or_else(|| map.get(&cache_filename)) {
                sha2 = Some(found.clone());
            }
        }
    }

    if sha512.is_none() && sha2.is_none() {
        return Err(format!(
            "GitHub Release 产物缺少校验和（digest / SHA256SUMS.txt）：{cache_filename}"
        ));
    }

    let release_date = obj
        .get("published_at")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let body_md = obj
        .get("body")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let release_name = obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let release_notes = body_md.map(|markdown| {
        let title = release_name.unwrap_or_else(|| derive_release_notes_title(&markdown, &version));
        PostUpdateReleaseNotes {
            version: version.clone(),
            title,
            markdown,
            release_date: release_date.clone(),
            release_notes_by_locale: None,
        }
    });

    Ok(ParsedUpdateManifest {
        version,
        channel,
        file: ResolvedUpdateFile {
            url: download_url.to_string(),
            cache_filename,
            sha512,
            sha2,
            size,
        },
        release_date,
        release_notes,
    })
}

#[derive(Debug, Default)]
struct RawManifestFile {
    url: Option<String>,
    sha512: Option<String>,
    sha2: Option<String>,
    size: Option<u64>,
}

#[derive(Debug, Default)]
struct RawLocalizedNote {
    title: Option<String>,
    markdown: Option<String>,
}

#[derive(Debug, Default)]
struct RawManifest {
    version: Option<String>,
    files: Vec<RawManifestFile>,
    path: Option<String>,
    sha512: Option<String>,
    sha2: Option<String>,
    release_date: Option<String>,
    release_name: Option<String>,
    release_notes: Option<String>,
    release_notes_list: Vec<String>,
    release_notes_by_locale: BTreeMap<String, RawLocalizedNote>,
}

fn count_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_owned()
}

fn split_yaml_kv(trimmed: &str) -> Option<(String, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = trimmed.as_bytes();
    for idx in 0..bytes.len() {
        match bytes[idx] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single && (idx == 0 || bytes[idx - 1] != b'\\') => {
                in_double = !in_double;
            }
            b':' if !in_single && !in_double => {
                let next_ok =
                    idx + 1 == bytes.len() || bytes[idx + 1] == b' ' || bytes[idx + 1] == b'\t';
                if next_ok {
                    let key = unquote_yaml_scalar(&trimmed[..idx]);
                    let val = trimmed[idx + 1..].trim();
                    return Some((key, val));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_yaml_block_scalar(
    lines: &[&str],
    start_idx: usize,
    parent_indent: usize,
    indicator: &str,
) -> (String, usize) {
    let folded = indicator.starts_with('>');
    let chomp = if indicator.contains('-') {
        '-'
    } else if indicator.contains('+') {
        '+'
    } else {
        ' '
    };
    let mut block_lines: Vec<String> = Vec::new();
    let mut block_indent: Option<usize> = None;
    let mut idx = start_idx;
    while idx < lines.len() {
        let line = lines[idx];
        if line.trim().is_empty() {
            block_lines.push(String::new());
            idx += 1;
            continue;
        }
        let indent = count_indent(line);
        if indent <= parent_indent {
            break;
        }
        let base = *block_indent.get_or_insert(indent);
        let stripped = if indent >= base {
            &line[base..]
        } else {
            line.trim_start()
        };
        block_lines.push(stripped.to_owned());
        idx += 1;
    }
    let mut text = if folded {
        let mut folded_out = String::new();
        for (i, line) in block_lines.iter().enumerate() {
            if i > 0 {
                if line.is_empty() || block_lines[i - 1].is_empty() {
                    folded_out.push('\n');
                } else {
                    folded_out.push(' ');
                }
            }
            folded_out.push_str(line);
        }
        folded_out
    } else {
        block_lines.join("\n")
    };
    match chomp {
        '-' => {
            while text.ends_with('\n') {
                text.pop();
            }
        }
        '+' => {
            text.push('\n');
        }
        _ => {
            while text.ends_with('\n') {
                text.pop();
            }
            if !text.is_empty() {
                text.push('\n');
            }
        }
    }
    (text, idx)
}

fn is_block_scalar_indicator(val: &str) -> bool {
    matches!(val, "|" | "|-" | "|+" | ">" | ">-" | ">+")
}

fn parse_raw_manifest_yaml(raw: &str) -> Result<RawManifest, String> {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed_doc = normalized.trim();
    // 若服务端返回 JSON 子集也平滑兼容（YAML 1.2 超集）。
    if trimmed_doc.starts_with('{')
        && let Ok(json_val) = serde_json::from_str::<serde_json::Value>(trimmed_doc)
    {
        return parse_raw_manifest_json(&json_val);
    }

    let lines: Vec<&str> = normalized.lines().collect();
    let mut manifest = RawManifest::default();
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
            idx += 1;
            continue;
        }
        let indent = count_indent(line);
        if indent > 0 {
            idx += 1;
            continue;
        }
        let Some((key, val)) = split_yaml_kv(trimmed) else {
            idx += 1;
            continue;
        };
        idx += 1;

        match key.as_str() {
            "version" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.version = Some(unquote_yaml_scalar(val));
                }
            }
            "path" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.path = Some(unquote_yaml_scalar(val));
                }
            }
            "sha512" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.sha512 = Some(unquote_yaml_scalar(val));
                }
            }
            "sha2" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.sha2 = Some(unquote_yaml_scalar(val));
                }
            }
            "releaseDate" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.release_date = Some(unquote_yaml_scalar(val));
                }
            }
            "releaseName" => {
                if !val.is_empty() && val != "null" && val != "~" {
                    manifest.release_name = Some(unquote_yaml_scalar(val));
                }
            }
            "releaseNotes" => {
                if is_block_scalar_indicator(val) {
                    let (text, next_idx) = parse_yaml_block_scalar(&lines, idx, 0, val);
                    idx = next_idx;
                    if !text.trim().is_empty() {
                        manifest.release_notes = Some(text.trim().to_owned());
                    }
                } else if !val.is_empty() && val != "null" && val != "~" {
                    let unquoted = unquote_yaml_scalar(val);
                    if !unquoted.trim().is_empty() {
                        manifest.release_notes = Some(unquoted.trim().to_owned());
                    }
                } else {
                    // 兼容 electron-builder 的 releaseNotes 数组：[{ version, note }]
                    while idx < lines.len() {
                        let sub = lines[idx];
                        let sub_trim = sub.trim();
                        if sub_trim.is_empty() || sub_trim.starts_with('#') {
                            idx += 1;
                            continue;
                        }
                        let sub_indent = count_indent(sub);
                        if sub_indent == 0 {
                            break;
                        }
                        let item_str = sub_trim.strip_prefix("- ").unwrap_or(sub_trim);
                        if let Some((sk, sv)) = split_yaml_kv(item_str)
                            && sk == "note"
                        {
                            if is_block_scalar_indicator(sv) {
                                let (text, next_idx) =
                                    parse_yaml_block_scalar(&lines, idx + 1, sub_indent, sv);
                                idx = next_idx;
                                if !text.trim().is_empty() {
                                    manifest.release_notes_list.push(text.trim().to_owned());
                                }
                                continue;
                            } else if !sv.is_empty() {
                                let text = unquote_yaml_scalar(sv);
                                if !text.trim().is_empty() {
                                    manifest.release_notes_list.push(text.trim().to_owned());
                                }
                            }
                        }
                        idx += 1;
                    }
                }
            }
            "files" => {
                let mut current: Option<RawManifestFile> = None;
                while idx < lines.len() {
                    let sub = lines[idx];
                    let sub_trim = sub.trim();
                    if sub_trim.is_empty() || sub_trim.starts_with('#') {
                        idx += 1;
                        continue;
                    }
                    let sub_indent = count_indent(sub);
                    if sub_indent == 0 {
                        break;
                    }
                    let kv_source = if let Some(rest) = sub_trim.strip_prefix("- ") {
                        if let Some(prev) = current.take() {
                            manifest.files.push(prev);
                        }
                        current = Some(RawManifestFile::default());
                        rest.trim()
                    } else if sub_trim == "-" {
                        if let Some(prev) = current.take() {
                            manifest.files.push(prev);
                        }
                        current = Some(RawManifestFile::default());
                        idx += 1;
                        continue;
                    } else {
                        sub_trim
                    };
                    if let (Some(item), Some((fk, fv))) =
                        (current.as_mut(), split_yaml_kv(kv_source))
                    {
                        match fk.as_str() {
                            "url" => item.url = Some(unquote_yaml_scalar(fv)),
                            "sha512" => item.sha512 = Some(unquote_yaml_scalar(fv)),
                            "sha2" => item.sha2 = Some(unquote_yaml_scalar(fv)),
                            "size" => item.size = unquote_yaml_scalar(fv).parse::<u64>().ok(),
                            _ => {}
                        }
                    }
                    idx += 1;
                }
                if let Some(last) = current.take() {
                    manifest.files.push(last);
                }
            }
            "releaseNotesByLocale" => {
                while idx < lines.len() {
                    let sub = lines[idx];
                    let sub_trim = sub.trim();
                    if sub_trim.is_empty() || sub_trim.starts_with('#') {
                        idx += 1;
                        continue;
                    }
                    let loc_indent = count_indent(sub);
                    if loc_indent == 0 {
                        break;
                    }
                    let Some((locale_key, loc_val)) = split_yaml_kv(sub_trim) else {
                        idx += 1;
                        continue;
                    };
                    idx += 1;
                    if is_block_scalar_indicator(loc_val) {
                        let (text, next_idx) =
                            parse_yaml_block_scalar(&lines, idx, loc_indent, loc_val);
                        idx = next_idx;
                        if !text.trim().is_empty() {
                            manifest.release_notes_by_locale.insert(
                                locale_key,
                                RawLocalizedNote {
                                    title: None,
                                    markdown: Some(text.trim().to_owned()),
                                },
                            );
                        }
                    } else if !loc_val.is_empty() && loc_val != "null" && loc_val != "~" {
                        let text = unquote_yaml_scalar(loc_val);
                        if !text.trim().is_empty() {
                            manifest.release_notes_by_locale.insert(
                                locale_key,
                                RawLocalizedNote {
                                    title: None,
                                    markdown: Some(text.trim().to_owned()),
                                },
                            );
                        }
                    } else {
                        let mut entry = RawLocalizedNote::default();
                        while idx < lines.len() {
                            let field = lines[idx];
                            let field_trim = field.trim();
                            if field_trim.is_empty() || field_trim.starts_with('#') {
                                idx += 1;
                                continue;
                            }
                            let field_indent = count_indent(field);
                            if field_indent <= loc_indent {
                                break;
                            }
                            let Some((fk, fv)) = split_yaml_kv(field_trim) else {
                                idx += 1;
                                continue;
                            };
                            idx += 1;
                            match fk.as_str() {
                                "title" => {
                                    if !fv.is_empty() && fv != "null" && fv != "~" {
                                        entry.title = Some(unquote_yaml_scalar(fv));
                                    }
                                }
                                "markdown" | "releaseNotes" => {
                                    if is_block_scalar_indicator(fv) {
                                        let (text, next_idx) =
                                            parse_yaml_block_scalar(&lines, idx, field_indent, fv);
                                        idx = next_idx;
                                        if !text.trim().is_empty() {
                                            entry.markdown = Some(text.trim().to_owned());
                                        }
                                    } else if !fv.is_empty() && fv != "null" && fv != "~" {
                                        let text = unquote_yaml_scalar(fv);
                                        if !text.trim().is_empty() {
                                            entry.markdown = Some(text.trim().to_owned());
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                        if entry.markdown.is_some() {
                            manifest.release_notes_by_locale.insert(locale_key, entry);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(manifest)
}

fn parse_raw_manifest_json(val: &serde_json::Value) -> Result<RawManifest, String> {
    let mut manifest = RawManifest {
        version: val
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        path: val
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        sha512: val
            .get("sha512")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        sha2: val
            .get("sha2")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        release_date: val
            .get("releaseDate")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        release_name: val
            .get("releaseName")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        ..Default::default()
    };
    if let Some(files) = val.get("files").and_then(serde_json::Value::as_array) {
        for item in files {
            manifest.files.push(RawManifestFile {
                url: item
                    .get("url")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                sha512: item
                    .get("sha512")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                sha2: item
                    .get("sha2")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                size: item.get("size").and_then(serde_json::Value::as_u64),
            });
        }
    }
    if let Some(notes) = val.get("releaseNotes") {
        if let Some(s) = notes.as_str() {
            if !s.trim().is_empty() {
                manifest.release_notes = Some(s.trim().to_owned());
            }
        } else if let Some(arr) = notes.as_array() {
            for item in arr {
                if let Some(note) = item.get("note").and_then(serde_json::Value::as_str)
                    && !note.trim().is_empty()
                {
                    manifest.release_notes_list.push(note.trim().to_owned());
                }
            }
        }
    }
    if let Some(map) = val
        .get("releaseNotesByLocale")
        .and_then(serde_json::Value::as_object)
    {
        for (locale_key, entry) in map {
            if let Some(s) = entry.as_str() {
                if !s.trim().is_empty() {
                    manifest.release_notes_by_locale.insert(
                        locale_key.clone(),
                        RawLocalizedNote {
                            title: None,
                            markdown: Some(s.trim().to_owned()),
                        },
                    );
                }
            } else if let Some(obj) = entry.as_object() {
                let title = obj
                    .get("title")
                    .and_then(serde_json::Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let markdown = obj
                    .get("markdown")
                    .or_else(|| obj.get("releaseNotes"))
                    .and_then(serde_json::Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                if markdown.is_some() {
                    manifest
                        .release_notes_by_locale
                        .insert(locale_key.clone(), RawLocalizedNote { title, markdown });
                }
            }
        }
    }
    Ok(manifest)
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim();
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sanitize_cache_filename(raw_name: &str) -> Result<String, String> {
    let decoded = percent_decode_lossy(raw_name);
    let base = decoded.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let has_illegal_char = base.chars().any(|ch| {
        ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\')
    });
    if base.is_empty()
        || base == "."
        || base == ".."
        || base.ends_with('.')
        || base.ends_with(' ')
        || has_illegal_char
        || is_windows_reserved_device_name(base)
    {
        return Err(format!("无效或不安全的更新包文件名：{raw_name}"));
    }
    Ok(base.to_owned())
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn parse_update_manifest_yaml(
    raw: &str,
    base_url: &Url,
    channel: ReleaseChannel,
    linux_package_kind: Option<LinuxPackageKind>,
) -> Result<ParsedUpdateManifest, String> {
    let parsed = parse_raw_manifest_yaml(raw)?;
    let version = parsed
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "更新清单缺少 version 字段".to_owned())?
        .to_owned();
    // 原因：不可信 manifest 若传入 `version: ".."` 或非法路径字符，会导致缓存目录穿越或误判版本高低。
    // 修复：入口严格要求 version 通过 SemVer 解析且不含任何路径分隔符、控制字符或 `..`。
    if version == "."
        || version == ".."
        || version.contains("..")
        || version.contains(['/', '\\'])
        || version.chars().any(|ch| ch.is_control())
        || parse_semver(&version).is_none()
    {
        return Err(format!("更新清单包含非法版本号：{version}"));
    }

    let mut raw_files = parsed.files;
    if raw_files.is_empty()
        && let Some(path) = parsed.path
    {
        raw_files.push(RawManifestFile {
            url: Some(path),
            sha512: parsed.sha512,
            sha2: parsed.sha2,
            size: None,
        });
    }
    if raw_files.is_empty() {
        return Err("更新清单不包含 files 或 path 条目".to_owned());
    }

    let linux_exts = linux_package_kind.map(LinuxPackageKind::allowed_extensions);
    let mut matched: Vec<ResolvedUpdateFile> = Vec::new();
    for item in raw_files {
        let Some(raw_url) = item.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let resolved_url = base_url.join(raw_url).map_err(|error| {
            format!(
                "无法解析更新文件 URL ({})：{error}",
                redact_url_for_log(raw_url)
            )
        })?;
        if resolved_url.scheme() != "http" && resolved_url.scheme() != "https" {
            return Err(format!(
                "拒绝非 http/https 更新包 URL：{}",
                redact_url_for_log(resolved_url.as_str())
            ));
        }
        let lower_path = resolved_url.path().to_ascii_lowercase();
        if let Some(exts) = linux_exts
            && !exts.iter().any(|ext| lower_path.ends_with(ext))
        {
            continue;
        }
        let sha512 = item
            .sha512
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let sha2 = item
            .sha2
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if sha512.is_none() && sha2.is_none() {
            return Err(format!(
                "更新文件缺少校验和（sha512/sha2）：{}",
                redact_url_for_log(resolved_url.as_str())
            ));
        }
        let filename_segment = resolved_url.path().rsplit('/').next().unwrap_or("");
        let cache_filename = sanitize_cache_filename(filename_segment)?;
        matched.push(ResolvedUpdateFile {
            url: resolved_url.to_string(),
            cache_filename,
            sha512,
            sha2,
            size: item.size,
        });
    }

    let file = matched.into_iter().next().ok_or_else(|| {
        if let Some(exts) = linux_exts {
            // 禁止跨安装格式回退（见 docs/desktop/linux-pacman-package.md）。
            format!("更新清单缺少匹配当前安装形态的产物（{}）", exts.join(" / "))
        } else {
            "更新清单未包含可下载的产物条目".to_owned()
        }
    })?;

    let mut localized_map: BTreeMap<String, LocalizedReleaseNotes> = BTreeMap::new();
    for (loc, entry) in parsed.release_notes_by_locale {
        if let Some(md) = entry.markdown.filter(|s| !s.trim().is_empty()) {
            let title = entry
                .title
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| derive_release_notes_title(&md, &version));
            localized_map.insert(
                loc,
                LocalizedReleaseNotes {
                    title,
                    markdown: md,
                },
            );
        }
    }

    let default_md = parsed
        .release_notes
        .or_else(|| {
            if parsed.release_notes_list.is_empty() {
                None
            } else {
                Some(parsed.release_notes_list.join("\n\n"))
            }
        })
        .or_else(|| localized_map.get("en-US").map(|e| e.markdown.clone()))
        .or_else(|| localized_map.values().next().map(|e| e.markdown.clone()));

    let release_notes = default_md.map(|markdown| {
        let title = parsed
            .release_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| derive_release_notes_title(&markdown, &version));
        PostUpdateReleaseNotes {
            version: version.clone(),
            title,
            markdown,
            release_date: parsed.release_date.clone(),
            release_notes_by_locale: (!localized_map.is_empty()).then_some(localized_map),
        }
    });

    Ok(ParsedUpdateManifest {
        version,
        channel,
        file,
        release_date: parsed.release_date,
        release_notes,
    })
}

// ── 完整性校验与流式下载 ───────────────────────────────────────────────────────

fn decode_digest_bytes(encoded: &str, expected_len: usize) -> Option<Vec<u8>> {
    let trimmed = encoded.trim();
    if trimmed.len() == expected_len * 2 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = Vec::with_capacity(expected_len);
        let bytes = trimmed.as_bytes();
        for idx in (0..bytes.len()).step_by(2) {
            let hi = hex_val(bytes[idx])?;
            let lo = hex_val(bytes[idx + 1])?;
            out.push((hi << 4) | lo);
        }
        return Some(out);
    }
    if let Ok(decoded) = BASE64_STANDARD.decode(trimmed)
        && decoded.len() == expected_len
    {
        return Some(decoded);
    }
    None
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// 逐块流式校验下载文件完整性（优先 SHA-512，其次 SHA-256）；缺少校验和直接 fail-closed。
pub fn verify_file_checksum(
    path: &Path,
    expected_sha512: Option<&str>,
    expected_sha256: Option<&str>,
) -> Result<(), String> {
    let mut file = File::open(path).map_err(|error| format!("无法打开待校验更新包：{error}"))?;
    let mut buf = [0u8; 64 * 1024];

    if let Some(sha512_str) = expected_sha512.map(str::trim).filter(|s| !s.is_empty()) {
        let expected = decode_digest_bytes(sha512_str, 64)
            .ok_or_else(|| "更新清单中的 SHA-512 校验值格式无效".to_owned())?;
        let mut hasher = Sha512::new();
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|error| format!("读取更新包失败：{error}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = hasher.finalize();
        if !constant_time_eq(&actual, &expected) {
            return Err("更新包 SHA-512 校验不匹配，已中止安装".to_owned());
        }
        return Ok(());
    }

    if let Some(sha256_str) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
        let expected = decode_digest_bytes(sha256_str, 32)
            .ok_or_else(|| "更新清单中的 SHA-256 校验值格式无效".to_owned())?;
        let mut hasher = Sha256::new();
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|error| format!("读取更新包失败：{error}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = hasher.finalize();
        if !constant_time_eq(&actual, &expected) {
            return Err("更新包 SHA-256 校验不匹配，已中止安装".to_owned());
        }
        return Ok(());
    }

    Err("更新包缺少校验和（sha512/sha2），拒绝信任".to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    Cancelled,
    Network(String),
    IntegrityFailed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("下载已取消"),
            Self::Network(msg) | Self::IntegrityFailed(msg) => f.write_str(msg),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgressSample {
    pub transferred_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
    pub verifying: bool,
}

/// 将错误输出文本中的所有 `http://` / `https://` URL 脱敏（剥离凭据、query 与 fragment），防止签名链接泄露到 UI 或日志。
pub fn redact_urls_in_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("http://").or_else(|| rest.find("https://")) {
        // 两者都存在时取更靠前的起始位置
        let pos = match (rest.find("http://"), rest.find("https://")) {
            (Some(a), Some(b)) => a.min(b),
            _ => pos,
        };
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let end = after
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']'))
            .unwrap_or(after.len());
        let candidate = &after[..end];
        out.push_str(&redact_url_for_log(candidate));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

pub fn updates_pending_dir(config_dir: &Path, version: &str) -> PathBuf {
    let safe_version: String = version
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    // 原因：仅保留 '.' 时 `version = ".."` 或 `"."` 会造成 `updates/pending/..` 路径穿越。
    // 修复：剔除首尾点号并拦截含 `..` 的段，确保永远落为 `updates/pending` 下的单个安全子目录。
    let trimmed_dots = safe_version.trim_matches('.');
    let folder = if trimmed_dots.is_empty()
        || trimmed_dots == "."
        || trimmed_dots == ".."
        || trimmed_dots.contains("..")
    {
        "unknown".to_owned()
    } else {
        trimmed_dots.to_owned()
    };
    config_dir.join("updates").join("pending").join(folder)
}

pub fn download_and_verify_update_package(
    config_dir: &Path,
    version: &str,
    file: &ResolvedUpdateFile,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(DownloadProgressSample),
) -> Result<PathBuf, DownloadError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    if !file.url.starts_with("http://") && !file.url.starts_with("https://") {
        return Err(DownloadError::Network(
            "仅允许 http/https 更新包下载地址".to_owned(),
        ));
    }

    let dir = updates_pending_dir(config_dir, version);
    fs::create_dir_all(&dir)
        .map_err(|error| DownloadError::Network(format!("创建更新缓存目录失败：{error}")))?;
    let final_path = dir.join(&file.cache_filename);

    // 命中已下载缓存且校验通过时直接就绪，避免重复拉取大包。
    if final_path.is_file()
        && verify_file_checksum(&final_path, file.sha512.as_deref(), file.sha2.as_deref()).is_ok()
    {
        return Ok(final_path);
    }

    let part_path = dir.join(format!(
        "{}.{}.part",
        file.cache_filename,
        std::process::id()
    ));
    let _ = fs::remove_file(&part_path);

    let mut last_reported = Instant::now() - Duration::from_secs(1);
    let mut last_bytes: u64 = 0;

    let download_result = crate::http::download_to_path_streaming(
        &file.url,
        &part_path,
        None,
        1800,
        Some(cancel.as_ref()),
        &mut |current_bytes| {
            let monotonic = current_bytes.max(last_bytes);
            if monotonic != last_bytes || last_reported.elapsed() >= Duration::from_millis(250) {
                last_bytes = monotonic;
                last_reported = Instant::now();
                let percent = compute_progress_percent(monotonic, file.size);
                on_progress(DownloadProgressSample {
                    transferred_bytes: monotonic,
                    total_bytes: file.size,
                    percent,
                    verifying: false,
                });
            }
        },
    );

    let final_size = match download_result {
        Ok(size) => size,
        Err(crate::http::StreamDownloadError::Cancelled) => {
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Cancelled);
        }
        Err(crate::http::StreamDownloadError::HttpStatus(code)) => {
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Network(format!(
                "更新包下载失败（HTTP {code}）"
            )));
        }
        Err(crate::http::StreamDownloadError::TooLarge { max_bytes }) => {
            let _ = fs::remove_file(&part_path);
            return Err(DownloadError::Network(format!(
                "更新包超过大小限制（{max_bytes} 字节）"
            )));
        }
        Err(
            crate::http::StreamDownloadError::DiskSpace(message)
            | crate::http::StreamDownloadError::Interrupted(message)
            | crate::http::StreamDownloadError::Network(message),
        ) => {
            let _ = fs::remove_file(&part_path);
            let scrubbed = redact_urls_in_text(message.trim());
            return Err(DownloadError::Network(format!(
                "更新包下载失败：{}",
                if scrubbed.is_empty() {
                    "网络传输中断"
                } else {
                    &scrubbed
                }
            )));
        }
    };

    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&part_path);
        return Err(DownloadError::Cancelled);
    }

    on_progress(DownloadProgressSample {
        transferred_bytes: final_size,
        total_bytes: file.size.or(Some(final_size)),
        percent: 100,
        verifying: true,
    });

    if let Err(error) =
        verify_file_checksum(&part_path, file.sha512.as_deref(), file.sha2.as_deref())
    {
        let _ = fs::remove_file(&part_path);
        return Err(DownloadError::IntegrityFailed(error));
    }

    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&part_path);
        return Err(DownloadError::Cancelled);
    }

    // 直接原子重命名替换目标文件，不先 remove_file 以免中途失败破坏已有已校验缓存。
    fs::rename(&part_path, &final_path).map_err(|error| {
        let _ = fs::remove_file(&part_path);
        DownloadError::Network(format!("提交已校验更新包失败：{error}"))
    })?;
    Ok(final_path)
}

fn compute_progress_percent(transferred: u64, total: Option<u64>) -> u8 {
    match total {
        Some(total) if total > 0 => ((transferred.saturating_mul(100)) / total).min(99) as u8,
        _ => 0,
    }
}

// ── 自动更新唯一状态机 ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateTarget {
    pub version: String,
    pub channel: ReleaseChannel,
    pub file: ResolvedUpdateFile,
    pub release_date: Option<String>,
    pub release_notes: Option<PostUpdateReleaseNotes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadProgressState {
    pub version: Option<String>,
    pub channel: ReleaseChannel,
    pub percent: u8,
    pub transferred_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub verifying: bool,
    pub release_date: Option<String>,
    pub release_notes: Option<PostUpdateReleaseNotes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyUpdatePackage {
    pub version: String,
    pub channel: ReleaseChannel,
    pub local_path: Option<PathBuf>,
    pub restored_from_pending: bool,
    pub release_date: Option<String>,
    pub release_notes: Option<PostUpdateReleaseNotes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpdateAvailable(UpdateTarget),
    DownloadProgress(DownloadProgressState),
    UpdateDownloaded(ReadyUpdatePackage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallHandoffState {
    Idle,
    Preparing,
    Installing,
    Recovering,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualCheckResult {
    UpToDate {
        current_version: String,
    },
    Available {
        version: String,
        channel: ReleaseChannel,
    },
    Ready {
        version: String,
    },
    AlreadyChecking,
    AlreadyDownloading {
        version: String,
        percent: u8,
    },
    DevSkipped,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckTrigger {
    Startup,
    Poll,
    Manual,
    ChannelSwitch,
    PostDownloadRecheck,
    ForceUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateEffect {
    FetchManifest {
        check_id: u64,
        channel: ReleaseChannel,
        trigger: CheckTrigger,
    },
    StartDownload {
        download_id: u64,
        target: UpdateTarget,
    },
    CancelActiveDownload {
        download_id: u64,
    },
    PersistSkippedVersion {
        channel: ReleaseChannel,
        version: Option<String>,
    },
    PersistPendingReleaseNotes(PostUpdateReleaseNotes),
    ClearPendingReleaseNotes,
    ManualCheckCompleted(ManualCheckResult),
    ExecuteInstallHandoff(ReadyUpdatePackage),
    RecoverRelaunch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDialogPhase {
    BeforeDownload,
    Downloading,
    Downloaded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateViewModel {
    pub visible: bool,
    pub dialog_phase: UpdateDialogPhase,
    pub display_version: Option<String>,
    pub progress_percent: u8,
    pub progress_label: Option<String>,
    pub verifying: bool,
    pub restored_from_pending: bool,
    pub skippable_version: Option<String>,
    pub release_date: Option<String>,
    pub release_notes: Option<PostUpdateReleaseNotes>,
    pub channel: ReleaseChannel,
}

pub fn format_megabytes(bytes: u64) -> String {
    format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
}

#[derive(Debug)]
pub struct UpdateStateMachine {
    pub current_version: String,
    pub can_use_updater: bool,
    pub channel: ReleaseChannel,
    pub phase: UpdatePhase,
    pub install_state: InstallHandoffState,
    pub auto_download: bool,
    pub force_update_active: bool,
    pub skipped_versions: BTreeMap<ReleaseChannel, String>,
    pub ready_package: Option<ReadyUpdatePackage>,
    pub active_target: Option<UpdateTarget>,
    pub downloading_target: Option<UpdateTarget>,
    pub pending_post_update_notes: Option<PostUpdateReleaseNotes>,
    pub acknowledged_notes_versions: BTreeSet<String>,
    pub check_in_flight: bool,
    pub active_check_id: Option<u64>,
    pub active_check_channel: Option<ReleaseChannel>,
    pub active_check_trigger: Option<CheckTrigger>,
    pub check_generation: u64,
    pub download_generation: u64,
    pub active_download_id: Option<u64>,
    pub pending_channel_refresh: Option<ReleaseChannel>,
    pub pending_failed_download_recheck: bool,
    pub last_error: Option<String>,
    pub last_checked_at_ms: Option<i64>,
}

impl UpdateStateMachine {
    pub fn new(
        current_version: impl Into<String>,
        can_use_updater: bool,
        receive_preview: bool,
        auto_download: bool,
        skipped_versions: BTreeMap<ReleaseChannel, String>,
    ) -> Self {
        Self {
            current_version: current_version.into(),
            can_use_updater,
            channel: ReleaseChannel::from_preview_flag(receive_preview),
            phase: UpdatePhase::Idle,
            install_state: InstallHandoffState::Idle,
            auto_download,
            force_update_active: false,
            skipped_versions,
            ready_package: None,
            active_target: None,
            downloading_target: None,
            pending_post_update_notes: None,
            acknowledged_notes_versions: BTreeSet::new(),
            check_in_flight: false,
            active_check_id: None,
            active_check_channel: None,
            active_check_trigger: None,
            check_generation: 0,
            download_generation: 0,
            active_download_id: None,
            pending_channel_refresh: None,
            pending_failed_download_recheck: false,
            last_error: None,
            last_checked_at_ms: None,
        }
    }

    pub fn is_target_locked(&self) -> bool {
        self.install_state != InstallHandoffState::Idle
    }

    pub fn has_visible_target(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::UpdateAvailable(_) | UpdatePhase::UpdateDownloaded(_)
        )
    }

    pub fn can_poll(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Idle | UpdatePhase::UpdateAvailable(_) | UpdatePhase::UpdateDownloaded(_)
        ) && !self.is_target_locked()
    }

    pub fn poll_interval_secs(&self) -> u64 {
        if self.has_visible_target() {
            AUTO_UPDATE_POLL_VISIBLE_SECS
        } else {
            AUTO_UPDATE_POLL_IDLE_SECS
        }
    }

    /// 唯一判断：当前 ready 包是否已落盘校验且仍与远端目标一致（防止安装伪 ready 或已被新版本替代的旧包）。
    pub fn is_ready_current_target(&self) -> bool {
        let Some(ready) = &self.ready_package else {
            return false;
        };
        if ready.restored_from_pending || ready.local_path.is_none() {
            return false;
        }
        matches!(
            &self.phase,
            UpdatePhase::UpdateDownloaded(pkg)
                if pkg.version == ready.version
                    && !pkg.restored_from_pending
                    && pkg.local_path.is_some()
        )
    }

    /// 启动水合 `setting.json.pendingPostUpdateReleaseNotes`。
    pub fn hydrate_pending_release_notes(
        &mut self,
        pending: Option<PostUpdateReleaseNotes>,
    ) -> Vec<UpdateEffect> {
        let Some(payload) = pending else {
            return Vec::new();
        };
        if is_version_less_than(&payload.version, &self.current_version) {
            // 用户可能通过官网安装包跳级升级，丢弃低于当前版本的残留说明。
            return vec![UpdateEffect::ClearPendingReleaseNotes];
        }
        if is_version_greater_than(&payload.version, &self.current_version) {
            let restored = ReadyUpdatePackage {
                version: payload.version.clone(),
                channel: self.channel,
                local_path: None,
                restored_from_pending: true,
                release_date: payload.release_date.clone(),
                release_notes: Some(payload),
            };
            self.ready_package = Some(restored.clone());
            self.phase = UpdatePhase::UpdateDownloaded(restored);
            return Vec::new();
        }
        // pending.version == current_version：本版本已完成安装，可供安装后说明展示与静默/用户 ack。
        self.pending_post_update_notes = Some(payload);
        Vec::new()
    }

    pub fn acknowledge_post_update_notes(&mut self, version: &str) -> Vec<UpdateEffect> {
        let matches = self
            .pending_post_update_notes
            .as_ref()
            .is_some_and(|notes| notes.version == version);
        if !matches {
            return Vec::new();
        }
        self.acknowledged_notes_versions.insert(version.to_owned());
        self.pending_post_update_notes = None;
        vec![UpdateEffect::ClearPendingReleaseNotes]
    }

    pub fn request_check(&mut self, trigger: CheckTrigger) -> Vec<UpdateEffect> {
        if self.is_target_locked() {
            return Vec::new();
        }
        if !self.can_use_updater {
            return if trigger == CheckTrigger::Manual {
                vec![UpdateEffect::ManualCheckCompleted(
                    ManualCheckResult::DevSkipped,
                )]
            } else {
                Vec::new()
            };
        }
        if trigger == CheckTrigger::Poll && !self.can_poll() {
            return Vec::new();
        }
        if trigger == CheckTrigger::Manual {
            if let UpdatePhase::DownloadProgress(dl) = &self.phase {
                return vec![UpdateEffect::ManualCheckCompleted(
                    ManualCheckResult::AlreadyDownloading {
                        version: dl.version.clone().unwrap_or_default(),
                        percent: dl.percent,
                    },
                )];
            }
            if self.check_in_flight {
                return vec![UpdateEffect::ManualCheckCompleted(
                    ManualCheckResult::AlreadyChecking,
                )];
            }
        } else if self.check_in_flight {
            if trigger == CheckTrigger::PostDownloadRecheck {
                self.pending_failed_download_recheck = true;
            }
            return Vec::new();
        }

        let mut effects = Vec::new();
        if trigger == CheckTrigger::Manual && self.skipped_versions.remove(&self.channel).is_some()
        {
            effects.push(UpdateEffect::PersistSkippedVersion {
                channel: self.channel,
                version: None,
            });
        }

        self.check_in_flight = true;
        self.check_generation = self.check_generation.wrapping_add(1);
        let check_id = self.check_generation;
        self.active_check_id = Some(check_id);
        self.active_check_channel = Some(self.channel);
        self.active_check_trigger = Some(trigger);
        self.last_error = None;

        // 后台复查或手动检查时若已有可见目标，不把界面闪烁成 Checking。
        if !self.has_visible_target() && !matches!(self.phase, UpdatePhase::DownloadProgress(_)) {
            self.phase = UpdatePhase::Checking;
        }

        effects.push(UpdateEffect::FetchManifest {
            check_id,
            channel: self.channel,
            trigger,
        });
        effects
    }

    pub fn set_receive_preview_updates(&mut self, receive_preview: bool) -> Vec<UpdateEffect> {
        let next_channel = ReleaseChannel::from_preview_flag(receive_preview);
        if self.is_target_locked() {
            return Vec::new();
        }
        // 正在下载时不打断当前传输，仅记住新通道待后续生效。
        if matches!(self.phase, UpdatePhase::DownloadProgress(_)) {
            self.channel = next_channel;
            return Vec::new();
        }
        if self.check_in_flight {
            self.pending_channel_refresh = Some(next_channel);
            return Vec::new();
        }
        if self.channel == next_channel {
            return Vec::new();
        }
        self.channel = next_channel;
        self.active_target = None;
        if !self.can_use_updater {
            return Vec::new();
        }
        // 已下载态切换通道同样立即重查新通道 manifest，不先闪烁清空当前可见状态。
        if !matches!(self.phase, UpdatePhase::UpdateDownloaded(_)) {
            self.phase = UpdatePhase::Checking;
        }
        self.request_check(CheckTrigger::ChannelSwitch)
    }

    pub fn set_auto_download(&mut self, enabled: bool) -> Vec<UpdateEffect> {
        self.auto_download = enabled;
        if enabled && matches!(self.phase, UpdatePhase::UpdateAvailable(_)) {
            return self.request_download();
        }
        Vec::new()
    }

    pub fn activate_force_update(&mut self) -> Vec<UpdateEffect> {
        self.force_update_active = true;
        if self.is_target_locked() {
            return Vec::new();
        }
        match &self.phase {
            UpdatePhase::UpdateDownloaded(ready)
                if !ready.restored_from_pending && ready.local_path.is_some() =>
            {
                Vec::new()
            }
            UpdatePhase::UpdateAvailable(_) => self.request_download(),
            UpdatePhase::DownloadProgress(_) => Vec::new(),
            UpdatePhase::Idle | UpdatePhase::Checking | UpdatePhase::UpdateDownloaded(_) => {
                if self.check_in_flight {
                    Vec::new()
                } else {
                    self.request_check(CheckTrigger::ForceUpdate)
                }
            }
        }
    }

    pub fn on_manifest_result(
        &mut self,
        check_id: u64,
        result: Result<ParsedUpdateManifest, String>,
        now_ms: i64,
    ) -> Vec<UpdateEffect> {
        if self.active_check_id != Some(check_id) {
            return Vec::new();
        }
        let trigger = self.active_check_trigger.unwrap_or(CheckTrigger::Poll);
        let expected_channel = self.active_check_channel.unwrap_or(self.channel);
        self.check_in_flight = false;
        self.active_check_id = None;
        self.active_check_channel = None;
        self.active_check_trigger = None;
        self.last_checked_at_ms = Some(now_ms);

        let mut effects = Vec::new();
        if self.is_target_locked() {
            return effects;
        }

        // 原因：检查在途用户切换了通道且 autoDownload=true 时，若先消费旧通道结果会立即启动错误通道下载并吞掉待刷新通道。
        // 修复：存在指向另一通道的待切换请求时，直接丢弃旧通道回包并立刻派发新通道检查。
        if self
            .pending_channel_refresh
            .is_some_and(|pending| pending != expected_channel)
        {
            return self.drain_deferred_check_effects(effects);
        }

        match result {
            Err(message) => {
                self.last_error = Some(message.clone());
                if !self.has_visible_target()
                    && !matches!(self.phase, UpdatePhase::DownloadProgress(_))
                {
                    self.phase = match &self.ready_package {
                        Some(ready)
                            if !ready.restored_from_pending && ready.local_path.is_some() =>
                        {
                            UpdatePhase::UpdateDownloaded(ready.clone())
                        }
                        _ => UpdatePhase::Idle,
                    };
                }
                if trigger == CheckTrigger::Manual {
                    effects.push(UpdateEffect::ManualCheckCompleted(
                        ManualCheckResult::Error(message),
                    ));
                }
            }
            Ok(manifest) => {
                if manifest.channel != expected_channel {
                    // 忽略旧通道迟到响应。
                    return self.drain_deferred_check_effects(effects);
                }
                let is_newer_than_current =
                    is_version_greater_than(&manifest.version, &self.current_version);
                if !is_newer_than_current {
                    // 远端不再提供高于当前运行版本的更新。
                    if let Some(ready) = &self.ready_package
                        && ready.restored_from_pending
                    {
                        // 伪 ready 来自重启前持久化说明，但远端已回滚或撤回，必须清除以防死循环。
                        self.ready_package = None;
                        self.phase = UpdatePhase::Idle;
                        effects.push(UpdateEffect::ClearPendingReleaseNotes);
                    }
                    let keep_ready = self.ready_package.as_ref().is_some_and(|ready| {
                        ready.channel == manifest.channel && self.is_ready_current_target()
                    });
                    if keep_ready && let Some(ready) = &self.ready_package {
                        self.phase = UpdatePhase::UpdateDownloaded(ready.clone());
                        if trigger == CheckTrigger::Manual {
                            effects.push(UpdateEffect::ManualCheckCompleted(
                                ManualCheckResult::Ready {
                                    version: ready.version.clone(),
                                },
                            ));
                        }
                    } else {
                        // 原因：远端回滚或切通道后不再提供更高版本时，必须清除过期的 ready_package，
                        // 防止后续网络失败分支重新复活已撤回版本的就绪包。
                        self.ready_package = None;
                        self.active_target = None;
                        if !matches!(self.phase, UpdatePhase::DownloadProgress(_)) {
                            self.phase = UpdatePhase::Idle;
                        }
                        if trigger == CheckTrigger::Manual {
                            effects.push(UpdateEffect::ManualCheckCompleted(
                                ManualCheckResult::UpToDate {
                                    current_version: self.current_version.clone(),
                                },
                            ));
                        }
                    }
                } else {
                    // 远端有高于当前版本的更新：与本地 ready 包比较（已下载包被新版本替代或切通道语义）。
                    let should_download_or_offer = match &self.ready_package {
                        Some(ready)
                            if ready.restored_from_pending
                                || ready.local_path.is_none()
                                || ready.channel != manifest.channel =>
                        {
                            true
                        }
                        Some(ready) => is_version_greater_than(&manifest.version, &ready.version),
                        None => true,
                    };
                    if !should_download_or_offer {
                        if let Some(ready) = &self.ready_package {
                            self.phase = UpdatePhase::UpdateDownloaded(ready.clone());
                            if trigger == CheckTrigger::Manual {
                                effects.push(UpdateEffect::ManualCheckCompleted(
                                    ManualCheckResult::Ready {
                                        version: ready.version.clone(),
                                    },
                                ));
                            }
                        }
                    } else {
                        let is_skipped = !self.force_update_active
                            && trigger != CheckTrigger::Manual
                            && self
                                .skipped_versions
                                .get(&manifest.channel)
                                .is_some_and(|skipped| is_same_version(skipped, &manifest.version));
                        if is_skipped {
                            self.active_target = None;
                            self.phase = match &self.ready_package {
                                Some(ready)
                                    if !ready.restored_from_pending
                                        && ready.local_path.is_some()
                                        && ready.channel == manifest.channel =>
                                {
                                    UpdatePhase::UpdateDownloaded(ready.clone())
                                }
                                _ => UpdatePhase::Idle,
                            };
                            if trigger == CheckTrigger::Manual {
                                effects.push(UpdateEffect::ManualCheckCompleted(
                                    ManualCheckResult::UpToDate {
                                        current_version: self.current_version.clone(),
                                    },
                                ));
                            }
                        } else {
                            if self.ready_package.as_ref().is_some_and(|r| {
                                r.restored_from_pending || r.channel != manifest.channel
                            }) {
                                self.ready_package = None;
                            }
                            let target = UpdateTarget {
                                version: manifest.version.clone(),
                                channel: manifest.channel,
                                file: manifest.file,
                                release_date: manifest.release_date,
                                release_notes: manifest.release_notes,
                            };
                            self.active_target = Some(target.clone());
                            // 若当前正在下载其他版本，不并发启动第二次下载，记住更高目标即可。
                            if !matches!(self.phase, UpdatePhase::DownloadProgress(_)) {
                                self.phase = UpdatePhase::UpdateAvailable(target.clone());
                                if self.force_update_active || self.auto_download {
                                    effects.extend(self.request_download());
                                }
                                // 即使 autoDownload 立即触发下载，用户主动点击检查仍需收到显式 UI 反馈（打开弹窗展示进度）。
                                if trigger == CheckTrigger::Manual {
                                    effects.push(UpdateEffect::ManualCheckCompleted(
                                        ManualCheckResult::Available {
                                            version: target.version,
                                            channel: target.channel,
                                        },
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        self.drain_deferred_check_effects(effects)
    }

    fn drain_deferred_check_effects(
        &mut self,
        mut effects: Vec<UpdateEffect>,
    ) -> Vec<UpdateEffect> {
        let pending_recheck = self.pending_failed_download_recheck;
        self.pending_failed_download_recheck = false;
        if let Some(pending_channel) = self.pending_channel_refresh.take() {
            effects.extend(
                self.set_receive_preview_updates(pending_channel == ReleaseChannel::Preview),
            );
        } else if pending_recheck && !self.force_update_active {
            effects.extend(self.request_check(CheckTrigger::PostDownloadRecheck));
        }
        effects
    }

    pub fn request_download(&mut self) -> Vec<UpdateEffect> {
        if self.is_target_locked() || !self.can_use_updater {
            return Vec::new();
        }
        if self.active_download_id.is_some()
            || matches!(
                self.phase,
                UpdatePhase::DownloadProgress(_) | UpdatePhase::UpdateDownloaded(_)
            )
        {
            return Vec::new();
        }
        let target = match &self.phase {
            UpdatePhase::UpdateAvailable(target) => target.clone(),
            _ => return Vec::new(),
        };
        self.download_generation = self.download_generation.wrapping_add(1);
        let download_id = self.download_generation;
        self.active_download_id = Some(download_id);
        self.downloading_target = Some(target.clone());
        self.last_error = None;
        self.phase = UpdatePhase::DownloadProgress(DownloadProgressState {
            version: Some(target.version.clone()),
            channel: target.channel,
            percent: 0,
            transferred_bytes: None,
            total_bytes: target.file.size,
            verifying: false,
            release_date: target.release_date.clone(),
            release_notes: target.release_notes.clone(),
        });
        vec![UpdateEffect::StartDownload {
            download_id,
            target,
        }]
    }

    pub fn on_download_progress(&mut self, download_id: u64, sample: DownloadProgressSample) {
        if self.is_target_locked() || self.active_download_id != Some(download_id) {
            return;
        }
        let Some(target) = &self.downloading_target else {
            return;
        };
        self.phase = UpdatePhase::DownloadProgress(DownloadProgressState {
            version: Some(target.version.clone()),
            channel: target.channel,
            percent: sample.percent,
            transferred_bytes: Some(sample.transferred_bytes),
            total_bytes: sample.total_bytes.or(target.file.size),
            verifying: sample.verifying,
            release_date: target.release_date.clone(),
            release_notes: target.release_notes.clone(),
        });
    }

    pub fn on_download_finished(
        &mut self,
        download_id: u64,
        result: Result<PathBuf, DownloadError>,
    ) -> Vec<UpdateEffect> {
        if self.active_download_id != Some(download_id) {
            return Vec::new();
        }
        self.active_download_id = None;
        let target = self.downloading_target.take();
        if self.is_target_locked() {
            return Vec::new();
        }

        let mut effects = Vec::new();
        match result {
            Ok(local_path) => {
                let Some(target) = target else {
                    return effects;
                };
                let ready = ReadyUpdatePackage {
                    version: target.version.clone(),
                    channel: target.channel,
                    local_path: Some(local_path),
                    restored_from_pending: false,
                    release_date: target.release_date.clone(),
                    release_notes: target.release_notes.clone(),
                };
                self.ready_package = Some(ready.clone());
                self.active_target = None;
                self.last_error = None;
                self.phase = UpdatePhase::UpdateDownloaded(ready.clone());

                if let Some(notes) = ready.release_notes {
                    if !self.acknowledged_notes_versions.contains(&notes.version) {
                        effects.push(UpdateEffect::PersistPendingReleaseNotes(notes));
                    }
                } else {
                    effects.push(UpdateEffect::ClearPendingReleaseNotes);
                }

                if !self.force_update_active && !self.check_in_flight {
                    effects.extend(self.request_check(CheckTrigger::PostDownloadRecheck));
                }
            }
            Err(DownloadError::Cancelled) => {
                // 取消下载不等于跳过，回退 UpdateAvailable 并保留原 target 以便重试。
                if let Some(target) = target {
                    self.active_target = Some(target.clone());
                    self.phase = UpdatePhase::UpdateAvailable(target);
                } else if let Some(ready) = &self.ready_package {
                    self.phase = UpdatePhase::UpdateDownloaded(ready.clone());
                } else {
                    self.phase = UpdatePhase::Idle;
                }
            }
            Err(error) => {
                let message = error.to_string();
                self.last_error = Some(message);
                // 失败退回 UpdateAvailable（若原本有旧 ready 包且替换失败则恢复旧 ready 避免丢失入口）。
                if let Some(ready) = &self.ready_package
                    && !ready.restored_from_pending
                {
                    self.phase = UpdatePhase::UpdateDownloaded(ready.clone());
                } else if let Some(target) = target {
                    self.active_target = Some(target.clone());
                    self.phase = UpdatePhase::UpdateAvailable(target);
                } else {
                    self.phase = UpdatePhase::Idle;
                }
                if !self.force_update_active {
                    effects.extend(self.request_check(CheckTrigger::PostDownloadRecheck));
                }
            }
        }
        effects
    }

    pub fn cancel_download(&mut self) -> Vec<UpdateEffect> {
        if self.force_update_active {
            return Vec::new();
        }
        let Some(download_id) = self.active_download_id.take() else {
            return Vec::new();
        };
        let target = self.downloading_target.take();
        let mut effects = vec![UpdateEffect::CancelActiveDownload { download_id }];
        if let Some(target) = target {
            self.active_target = Some(target.clone());
            self.phase = UpdatePhase::UpdateAvailable(target);
            if !self.check_in_flight {
                effects.extend(self.request_check(CheckTrigger::PostDownloadRecheck));
            }
        } else if let Some(ready) = &self.ready_package {
            self.phase = UpdatePhase::UpdateDownloaded(ready.clone());
        } else {
            self.phase = UpdatePhase::Idle;
        }
        effects
    }

    pub fn skip_version(&mut self, version: &str) -> Vec<UpdateEffect> {
        if self.force_update_active {
            return Vec::new();
        }
        let target_channel = match &self.phase {
            UpdatePhase::UpdateAvailable(t) if t.version == version => t.channel,
            UpdatePhase::DownloadProgress(dl) if dl.version.as_deref() == Some(version) => {
                dl.channel
            }
            _ => return Vec::new(),
        };
        let mut effects = Vec::new();
        if let Some(download_id) = self.active_download_id.take() {
            self.downloading_target = None;
            effects.push(UpdateEffect::CancelActiveDownload { download_id });
        }
        self.active_target = None;
        self.skipped_versions
            .insert(target_channel, version.to_owned());
        self.phase = match &self.ready_package {
            Some(ready) if !ready.restored_from_pending => {
                UpdatePhase::UpdateDownloaded(ready.clone())
            }
            _ => UpdatePhase::Idle,
        };
        effects.push(UpdateEffect::PersistSkippedVersion {
            channel: target_channel,
            version: Some(version.to_owned()),
        });
        effects
    }

    pub fn clear_skipped_version(&mut self, channel: ReleaseChannel) -> Vec<UpdateEffect> {
        if self.skipped_versions.remove(&channel).is_none() {
            return Vec::new();
        }
        vec![UpdateEffect::PersistSkippedVersion {
            channel,
            version: None,
        }]
    }

    /// 请求安装当前已就绪的更新包；返回 `Err` 时表示未准入安装（调用方应恢复按钮并展示原因）。
    pub fn request_install(&mut self) -> Result<Vec<UpdateEffect>, String> {
        if self.install_state != InstallHandoffState::Idle {
            return Ok(Vec::new());
        }
        let Some(ready) = self.ready_package.clone() else {
            return Err("当前没有已下载完成的更新包".to_owned());
        };
        if ready.restored_from_pending {
            // 伪 ready 必须先经 manifest 重新确认并命中缓存/重下，避免灰度撤回死循环。
            let effects = self.request_check(CheckTrigger::PostDownloadRecheck);
            return if effects.is_empty() {
                Err("正在向服务端重新确认更新包状态，请稍候".to_owned())
            } else {
                Ok(effects)
            };
        }
        if !self.is_ready_current_target() {
            return Err("远端已有更高版本更新，已拒绝安装旧包".to_owned());
        }
        // 锁定目标：进入 Preparing 后不再接受任何新的检查/下载/状态覆写。
        self.install_state = InstallHandoffState::Preparing;
        Ok(vec![UpdateEffect::ExecuteInstallHandoff(ready)])
    }

    pub fn mark_installing(&mut self) {
        if self.install_state == InstallHandoffState::Preparing {
            self.install_state = InstallHandoffState::Installing;
        }
    }

    pub fn on_install_handoff_failed(
        &mut self,
        error: String,
        shutdown_started: bool,
    ) -> Vec<UpdateEffect> {
        self.last_error = Some(error);
        if shutdown_started {
            if self.install_state == InstallHandoffState::Recovering {
                return Vec::new();
            }
            self.install_state = InstallHandoffState::Recovering;
            return vec![UpdateEffect::RecoverRelaunch];
        }
        self.install_state = InstallHandoffState::Idle;
        Vec::new()
    }

    pub fn view_model(&self) -> UpdateViewModel {
        match &self.phase {
            UpdatePhase::Idle | UpdatePhase::Checking => UpdateViewModel {
                visible: false,
                dialog_phase: UpdateDialogPhase::BeforeDownload,
                display_version: None,
                progress_percent: 0,
                progress_label: None,
                verifying: false,
                restored_from_pending: false,
                skippable_version: None,
                release_date: None,
                release_notes: None,
                channel: self.channel,
            },
            UpdatePhase::UpdateAvailable(target) => UpdateViewModel {
                visible: true,
                dialog_phase: UpdateDialogPhase::BeforeDownload,
                display_version: Some(target.version.clone()),
                progress_percent: 0,
                progress_label: None,
                verifying: false,
                restored_from_pending: false,
                skippable_version: Some(target.version.clone()),
                release_date: target.release_date.clone(),
                release_notes: target.release_notes.clone(),
                channel: target.channel,
            },
            UpdatePhase::DownloadProgress(dl) => {
                // 字节数据缺失时不显示伪 `0%`（遵循 auto-update-service-manifest.md）。
                let progress_label = match (dl.transferred_bytes, dl.total_bytes) {
                    (Some(transferred), Some(total)) if total > 0 => Some(format!(
                        "{} / {}",
                        format_megabytes(transferred),
                        format_megabytes(total)
                    )),
                    _ => None,
                };
                UpdateViewModel {
                    visible: true,
                    dialog_phase: UpdateDialogPhase::Downloading,
                    display_version: dl.version.clone().or_else(|| Some("…".to_owned())),
                    progress_percent: dl.percent,
                    progress_label,
                    verifying: dl.verifying,
                    restored_from_pending: false,
                    skippable_version: dl.version.clone(),
                    release_date: dl.release_date.clone(),
                    release_notes: dl.release_notes.clone(),
                    channel: dl.channel,
                }
            }
            UpdatePhase::UpdateDownloaded(ready) => UpdateViewModel {
                visible: true,
                dialog_phase: UpdateDialogPhase::Downloaded,
                display_version: Some(ready.version.clone()),
                progress_percent: 100,
                progress_label: None,
                verifying: false,
                restored_from_pending: ready.restored_from_pending || ready.local_path.is_none(),
                skippable_version: None,
                release_date: ready.release_date.clone(),
                release_notes: ready.release_notes.clone(),
                channel: ready.channel,
            },
        }
    }

    pub fn menu_item_state(&self, locale: Locale) -> (String, bool) {
        match &self.phase {
            UpdatePhase::Idle => (t(locale, "menu.check_for_updates").to_owned(), true),
            UpdatePhase::Checking => (t(locale, "update.menu.checking").to_owned(), false),
            UpdatePhase::UpdateAvailable(target) => (
                i18n_format(
                    locale,
                    "update.menu.available",
                    &[("version", target.version.as_str())],
                ),
                true,
            ),
            UpdatePhase::DownloadProgress(dl) => {
                let pct = dl.percent.to_string();
                (
                    i18n_format(
                        locale,
                        "update.menu.downloading",
                        &[("progress", pct.as_str())],
                    ),
                    false,
                )
            }
            UpdatePhase::UpdateDownloaded(ready) => {
                if ready.restored_from_pending || ready.local_path.is_none() {
                    (t(locale, "menu.check_for_updates").to_owned(), true)
                } else {
                    (
                        i18n_format(
                            locale,
                            "update.menu.restart",
                            &[("version", ready.version.as_str())],
                        ),
                        true,
                    )
                }
            }
        }
    }
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn sample_sha512_b64(bytes: &[u8]) -> String {
        let digest = Sha512::digest(bytes);
        BASE64_STANDARD.encode(digest)
    }

    #[test]
    fn semver_parsing_coercion_and_ordering() {
        assert_eq!(compare_semver("4.3.1", "4.3.0"), Some(Ordering::Greater));
        assert_eq!(compare_semver("v4.3.0", "4.3.0"), Some(Ordering::Equal));
        assert_eq!(compare_semver("45", "4.3.0"), Some(Ordering::Greater));
        assert_eq!(compare_semver("4.5", "4.4.9"), Some(Ordering::Greater));
        assert_eq!(
            compare_semver("4.4.0-beta.2", "4.4.0-beta.10"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver("4.4.0", "4.4.0-rc.1"),
            Some(Ordering::Greater)
        );
        assert!(is_version_greater_than("4.3.1", "4.3.0"));
        assert!(!is_version_greater_than("4.3.0", "4.3.0"));
        assert!(is_version_less_than("4.2.9", "4.3.0"));
        assert!(!is_version_less_than("not-semver", "4.3.0"));
    }

    #[test]
    fn builds_manifest_url_and_overwrites_selection_params() {
        // 默认未配置自建端点与 feed 覆盖时直连 GitHub Releases 最新版本接口，且不带 device_mid。
        let default_url = build_manifest_url(
            "",
            None,
            "linux-x86_64",
            Some("device-123"),
            ReleaseChannel::Stable,
        )
        .expect("github default url");
        assert_eq!(default_url.as_str(), DEFAULT_GITHUB_RELEASES_LATEST_URL);
        assert!(default_url.query().is_none());

        let url = build_manifest_url(
            "https://updates.example.com",
            Some("https://mirror.example.invalid/custom/manifest?channel=9&keep=1"),
            "linux-x86_64",
            Some("device-123"),
            ReleaseChannel::Preview,
        )
        .expect("url");
        let query: BTreeMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(
            query.get("platform").map(String::as_str),
            Some("linux-x86_64")
        );
        assert_eq!(query.get("channel").map(String::as_str), Some("3"));
        assert_eq!(
            query.get("device_mid").map(String::as_str),
            Some("device-123")
        );
        assert_eq!(query.get("keep").map(String::as_str), Some("1"));
        assert_eq!(
            redact_url_for_log("https://user:pass@updates.example.com/api/v1/releases?token=abc#h"),
            "https://updates.example.com/api/v1/releases?<redacted>"
        );
    }

    #[test]
    fn parses_github_release_json_with_digest_and_sha256sums_fallback() {
        use crate::http::HttpResponse;
        use std::sync::Mutex;

        struct StaticSumsTransport(Mutex<Option<String>>);
        impl HttpTransport for StaticSumsTransport {
            fn execute(&self, _request: &HttpRequest) -> Result<HttpResponse, String> {
                let body = self
                    .0
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_default()
                    .into_bytes();
                Ok(HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body,
                })
            }
        }

        let sha_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let release_with_digest = serde_json::json!({
            "tag_name": "v4.5.0",
            "name": "NIBI v4.5.0",
            "published_at": "2026-12-30T00:00:00Z",
            "body": "# v4.5.0\n- Open-source GitHub Releases updater",
            "assets": [
                {
                    "name": "NIBI-4.5.0-windows-x64-setup.exe",
                    "size": 52428800,
                    "digest": format!("sha256:{sha_hex}"),
                    "browser_download_url": "https://github.com/Ebonyhtx/nibi-client/releases/download/v4.5.0/NIBI-4.5.0-windows-x64-setup.exe"
                },
                {
                    "name": "NIBI-4.5.0-linux-x86_64.deb",
                    "size": 48000000,
                    "browser_download_url": "https://github.com/Ebonyhtx/nibi-client/releases/download/v4.5.0/NIBI-4.5.0-linux-x86_64.deb"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "size": 256,
                    "browser_download_url": "https://github.com/Ebonyhtx/nibi-client/releases/download/v4.5.0/SHA256SUMS.txt"
                }
            ]
        })
        .to_string();

        let win = parse_github_release_json(
            &release_with_digest,
            "windows-x86_64",
            ReleaseChannel::Stable,
            None,
            None,
            "4.4.0",
        )
        .expect("windows release");
        assert_eq!(win.version, "4.5.0");
        assert_eq!(win.file.cache_filename, "NIBI-4.5.0-windows-x64-setup.exe");
        assert_eq!(win.file.sha2.as_deref(), Some(sha_hex));
        assert!(win.release_notes.is_some());

        // 无 digest 时回退读取 SHA256SUMS.txt
        let sums = StaticSumsTransport(Mutex::new(Some(format!(
            "{sha_hex}  NIBI-4.5.0-linux-x86_64.deb\n"
        ))));
        let deb = parse_github_release_json(
            &release_with_digest,
            "linux-x86_64",
            ReleaseChannel::Stable,
            Some(LinuxPackageKind::Deb),
            Some(&sums),
            "4.4.0",
        )
        .expect("linux deb with sha256sums");
        assert_eq!(deb.file.cache_filename, "NIBI-4.5.0-linux-x86_64.deb");
        assert_eq!(deb.file.sha2.as_deref(), Some(sha_hex));

        // 缺少匹配包格式时 fail-closed
        assert!(
            parse_github_release_json(
                &release_with_digest,
                "linux-x86_64",
                ReleaseChannel::Stable,
                Some(LinuxPackageKind::Rpm),
                Some(&sums),
                "4.4.0",
            )
            .is_err()
        );

        // 缺少校验和时 fail-closed
        assert!(
            parse_github_release_json(
                &release_with_digest,
                "linux-x86_64",
                ReleaseChannel::Stable,
                Some(LinuxPackageKind::Deb),
                None,
                "4.4.0",
            )
            .is_err()
        );
    }

    #[test]
    fn parses_yaml_manifest_with_localized_block_scalars_and_strict_linux_filter() {
        let yaml = r#"
version: 4.4.0
releaseDate: "2026-12-28T00:00:00.000Z"
releaseName: "NIBI v4.4.0"
files:
  - url: https://cdn.example.invalid/releases/4.4.0/linux-x64/NIBI-4.4.0-linux-x64.AppImage?sig=1
    sha512: AAAA
    size: 80000000
  - url: https://cdn.example.invalid/releases/4.4.0/linux-x64/NIBI-4.4.0-linux-x64.deb
    sha512: BBBB
    size: 72000000
  - url: https://cdn.example.invalid/releases/4.4.0/linux-x64/NIBI-4.4.0-linux-x64.pkg.tar.zst
    sha512: CCCC
    size: 70000000
releaseNotes: |
  # v4.4.0
  - 默认更新说明
releaseNotesByLocale:
  zh-CN:
    title: "v4.4.0 中文说明"
    markdown: |
      ## 新功能
      - 新增自动更新
  en-US:
    title: "v4.4.0 English Notes"
    markdown: |
      ## Features
      - Native auto updater
"#;
        let base = Url::parse("https://updates.example.com/").unwrap();
        let deb = parse_update_manifest_yaml(
            yaml,
            &base,
            ReleaseChannel::Stable,
            Some(LinuxPackageKind::Deb),
        )
        .expect("deb");
        assert_eq!(deb.version, "4.4.0");
        assert_eq!(deb.file.cache_filename, "NIBI-4.4.0-linux-x64.deb");
        assert_eq!(deb.file.size, Some(72_000_000));
        let notes = deb.release_notes.expect("notes");
        assert_eq!(notes.localized_for(Locale::ZhCn).title, "v4.4.0 中文说明");
        assert!(
            notes
                .localized_for(Locale::EnUs)
                .markdown
                .contains("Native auto updater")
        );

        let pacman = parse_update_manifest_yaml(
            yaml,
            &base,
            ReleaseChannel::Stable,
            Some(LinuxPackageKind::Pacman),
        )
        .expect("pacman");
        assert_eq!(
            pacman.file.cache_filename,
            "NIBI-4.4.0-linux-x64.pkg.tar.zst"
        );

        // 缺少 rpm 时必须在解析边界报错，禁止回退到 AppImage/deb！
        let rpm_err = parse_update_manifest_yaml(
            yaml,
            &base,
            ReleaseChannel::Stable,
            Some(LinuxPackageKind::Rpm),
        )
        .unwrap_err();
        assert!(rpm_err.contains(".rpm"));
    }

    #[test]
    fn formats_release_date_stably_in_utc() {
        assert_eq!(
            format_release_date_utc(Some("2026-12-28T00:00:00.000Z"), Locale::ZhCn).as_deref(),
            Some("2026年12月28日")
        );
        assert_eq!(
            format_release_date_utc(Some("2026-12-28T00:00:00.000Z"), Locale::EnUs).as_deref(),
            Some("December 28, 2026")
        );
        // 带时区偏移 2026-12-28T01:00:00+08:00 对应 UTC 2026-12-27T17:00:00Z
        assert_eq!(
            format_release_date_utc(Some("2026-12-28T01:00:00+08:00"), Locale::ZhCn).as_deref(),
            Some("2026年12月27日")
        );
    }

    #[test]
    fn verifies_sha512_base64_and_rejects_tampered_file() {
        let dir = std::env::temp_dir().join(format!("nibi-upd-sha-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("payload.bin");
        let bytes = b"nibi-gpui-installer-payload";
        fs::write(&file, bytes).unwrap();

        let good_b64 = sample_sha512_b64(bytes);
        assert!(verify_file_checksum(&file, Some(&good_b64), None).is_ok());

        let bad_b64 = sample_sha512_b64(b"tampered");
        assert!(verify_file_checksum(&file, Some(&bad_b64), None).is_err());
        assert!(verify_file_checksum(&file, None, None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    fn make_manifest(version: &str, channel: ReleaseChannel) -> ParsedUpdateManifest {
        ParsedUpdateManifest {
            version: version.to_owned(),
            channel,
            file: ResolvedUpdateFile {
                url: format!("https://cdn.example.invalid/NIBI-{version}.AppImage"),
                cache_filename: format!("NIBI-{version}.AppImage"),
                sha512: Some(sample_sha512_b64(version.as_bytes())),
                sha2: None,
                size: Some(10_485_760),
            },
            release_date: Some("2026-12-28T00:00:00.000Z".to_owned()),
            release_notes: Some(PostUpdateReleaseNotes {
                version: version.to_owned(),
                title: format!("Release v{version}"),
                markdown: format!("# v{version}\n- fix"),
                release_date: Some("2026-12-28T00:00:00.000Z".to_owned()),
                release_notes_by_locale: None,
            }),
        }
    }

    #[test]
    fn state_machine_discover_skip_manual_clear_cancel_and_superseded_ready() {
        let mut sm = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        assert_eq!(sm.poll_interval_secs(), AUTO_UPDATE_POLL_IDLE_SECS);

        // 1. 发现更新但不自动下载
        let effects = sm.request_check(CheckTrigger::Startup);
        let check_id = match &effects[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            other => panic!("unexpected effect: {other:?}"),
        };
        let after = sm.on_manifest_result(
            check_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            100,
        );
        assert!(after.is_empty());
        assert!(matches!(sm.phase, UpdatePhase::UpdateAvailable(_)));
        assert_eq!(sm.poll_interval_secs(), AUTO_UPDATE_POLL_VISIBLE_SECS);

        // 2. 跳过版本按通道持久化，后台检查不再提示同版本
        let skip_effects = sm.skip_version("4.3.1");
        assert!(matches!(sm.phase, UpdatePhase::Idle));
        assert!(skip_effects.iter().any(|e| matches!(
            e,
            UpdateEffect::PersistSkippedVersion {
                channel: ReleaseChannel::Stable,
                version: Some(v)
            } if v == "4.3.1"
        )));
        let poll_effects = sm.request_check(CheckTrigger::Poll);
        let poll_id = match &poll_effects[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("expected fetch"),
        };
        sm.on_manifest_result(
            poll_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            200,
        );
        assert!(matches!(sm.phase, UpdatePhase::Idle));

        // 3. 手动检查清除跳过版本并重新发现
        let manual_effects = sm.request_check(CheckTrigger::Manual);
        assert!(manual_effects.iter().any(|e| matches!(
            e,
            UpdateEffect::PersistSkippedVersion {
                channel: ReleaseChannel::Stable,
                version: None
            }
        )));
        let manual_id = manual_effects
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest { check_id, .. } => Some(*check_id),
                _ => None,
            })
            .unwrap();
        let manual_done = sm.on_manifest_result(
            manual_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            300,
        );
        assert!(manual_done.iter().any(|e| matches!(
            e,
            UpdateEffect::ManualCheckCompleted(ManualCheckResult::Available { version, .. }) if version == "4.3.1"
        )));

        // 4. 下载并取消 → 回退 UpdateAvailable（非跳过）
        let dl_effects = sm.request_download();
        let dl_id = match &dl_effects[0] {
            UpdateEffect::StartDownload { download_id, .. } => *download_id,
            _ => panic!("expected download"),
        };
        sm.on_download_progress(
            dl_id,
            DownloadProgressSample {
                transferred_bytes: 5_242_880,
                total_bytes: Some(10_485_760),
                percent: 50,
                verifying: false,
            },
        );
        let vm = sm.view_model();
        assert_eq!(vm.dialog_phase, UpdateDialogPhase::Downloading);
        assert_eq!(vm.progress_label.as_deref(), Some("5.0MB / 10.0MB"));
        let cancel_effects = sm.cancel_download();
        assert!(cancel_effects
            .iter()
            .any(|e| matches!(e, UpdateEffect::CancelActiveDownload { download_id } if *download_id == dl_id)));
        assert!(matches!(sm.phase, UpdatePhase::UpdateAvailable(_)));

        // 5. 重试下载成功 → UpdateDownloaded → 复查发现更高 4.3.2 替代目标，拒绝安装旧 4.3.1
        if let Some(recheck_id) = cancel_effects.iter().find_map(|e| match e {
            UpdateEffect::FetchManifest { check_id, .. } => Some(*check_id),
            _ => None,
        }) {
            sm.on_manifest_result(
                recheck_id,
                Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
                350,
            );
        }
        let dl_effects2 = sm.request_download();
        let dl_id2 = match &dl_effects2[0] {
            UpdateEffect::StartDownload { download_id, .. } => *download_id,
            _ => panic!("expected download 2"),
        };
        let done_effects =
            sm.on_download_finished(dl_id2, Ok(PathBuf::from("/tmp/NIBI-4.3.1.AppImage")));
        assert!(matches!(sm.phase, UpdatePhase::UpdateDownloaded(_)));
        assert!(sm.is_ready_current_target());
        let recheck2 = done_effects
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest { check_id, .. } => Some(*check_id),
                _ => None,
            })
            .expect("post-download recheck");
        sm.on_manifest_result(
            recheck2,
            Ok(make_manifest("4.3.2", ReleaseChannel::Stable)),
            400,
        );
        assert!(matches!(sm.phase, UpdatePhase::UpdateAvailable(ref t) if t.version == "4.3.2"));
        assert!(!sm.is_ready_current_target());
        assert!(sm.request_install().is_err());
    }

    #[test]
    fn state_machine_auto_download_and_channel_switch_deferral() {
        let mut sm = UpdateStateMachine::new("4.3.0", true, false, true, BTreeMap::new());
        let effects = sm.request_check(CheckTrigger::Startup);
        let check_id = match &effects[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("expected fetch"),
        };
        // 检查在途切 preview 通道 → 延迟刷新，旧请求返回仍保持原通道判断后触发新通道重查。
        assert!(sm.set_receive_preview_updates(true).is_empty());
        assert_eq!(sm.pending_channel_refresh, Some(ReleaseChannel::Preview));
        let next = sm.on_manifest_result(
            check_id,
            Ok(make_manifest("4.3.0", ReleaseChannel::Stable)),
            100,
        );
        let preview_check_id = next
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest {
                    check_id,
                    channel: ReleaseChannel::Preview,
                    ..
                } => Some(*check_id),
                _ => None,
            })
            .expect("deferred preview check");
        let after_preview = sm.on_manifest_result(
            preview_check_id,
            Ok(make_manifest("4.4.0-beta.1", ReleaseChannel::Preview)),
            200,
        );
        // autoDownload 开启 → 发现新版本立刻开始下载。
        assert!(
            after_preview
                .iter()
                .any(|e| matches!(e, UpdateEffect::StartDownload { .. }))
        );
        assert!(matches!(sm.phase, UpdatePhase::DownloadProgress(_)));
    }

    #[test]
    fn pending_release_notes_hydrate_older_future_and_current() {
        let mut sm_older = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        let notes_old = PostUpdateReleaseNotes {
            version: "4.2.0".to_owned(),
            title: "v4.2.0".to_owned(),
            markdown: "old".to_owned(),
            release_date: None,
            release_notes_by_locale: None,
        };
        let effects = sm_older.hydrate_pending_release_notes(Some(notes_old));
        assert_eq!(effects, vec![UpdateEffect::ClearPendingReleaseNotes]);
        assert!(sm_older.pending_post_update_notes.is_none());

        let mut sm_future = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        let notes_future = PostUpdateReleaseNotes {
            version: "4.3.1".to_owned(),
            title: "v4.3.1".to_owned(),
            markdown: "future".to_owned(),
            release_date: None,
            release_notes_by_locale: None,
        };
        sm_future.hydrate_pending_release_notes(Some(notes_future));
        assert!(matches!(
            sm_future.phase,
            UpdatePhase::UpdateDownloaded(ref r) if r.restored_from_pending && r.version == "4.3.1"
        ));
        // 若远端撤回 4.3.1（返回 4.3.0），应清除伪 ready 与持久化 pending。
        let check = sm_future.request_check(CheckTrigger::Startup);
        let id = match &check[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("fetch"),
        };
        let cleared = sm_future.on_manifest_result(
            id,
            Ok(make_manifest("4.3.0", ReleaseChannel::Stable)),
            100,
        );
        assert!(cleared.contains(&UpdateEffect::ClearPendingReleaseNotes));
        assert!(matches!(sm_future.phase, UpdatePhase::Idle));

        let mut sm_same = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        let notes_same = PostUpdateReleaseNotes {
            version: "4.3.0".to_owned(),
            title: "v4.3.0".to_owned(),
            markdown: "current".to_owned(),
            release_date: None,
            release_notes_by_locale: None,
        };
        sm_same.hydrate_pending_release_notes(Some(notes_same));
        assert_eq!(
            sm_same
                .pending_post_update_notes
                .as_ref()
                .map(|n| n.version.as_str()),
            Some("4.3.0")
        );
        let ack = sm_same.acknowledge_post_update_notes("4.3.0");
        assert_eq!(ack, vec![UpdateEffect::ClearPendingReleaseNotes]);
        assert!(sm_same.pending_post_update_notes.is_none());
    }

    #[test]
    fn install_locks_target_and_ignores_late_check_results() {
        let mut sm = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        let check = sm.request_check(CheckTrigger::Startup);
        let check_id = match &check[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("fetch"),
        };
        sm.on_manifest_result(
            check_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            100,
        );
        let dl = sm.request_download();
        let dl_id = match &dl[0] {
            UpdateEffect::StartDownload { download_id, .. } => *download_id,
            _ => panic!("dl"),
        };
        let post = sm.on_download_finished(dl_id, Ok(PathBuf::from("/tmp/NIBI-4.3.1.AppImage")));
        let late_check_id = post
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest { check_id, .. } => Some(*check_id),
                _ => None,
            })
            .unwrap();
        let handoff = sm.request_install().expect("install admitted");
        assert_eq!(sm.install_state, InstallHandoffState::Preparing);
        assert!(matches!(handoff[0], UpdateEffect::ExecuteInstallHandoff(_)));

        // 迟到的更高版本检查结果与失败不得篡改已锁定包！
        let late = sm.on_manifest_result(
            late_check_id,
            Ok(make_manifest("4.9.0", ReleaseChannel::Stable)),
            200,
        );
        assert!(late.is_empty());
        assert_eq!(sm.install_state, InstallHandoffState::Preparing);
        // 重复安装请求幂等无副作用
        assert!(sm.request_install().unwrap().is_empty());
        // 退出准备开始后失败 → 进入终态 Recovering 且只触发一次重启恢复
        let recover = sm.on_install_handoff_failed("boom".to_owned(), true);
        assert_eq!(recover, vec![UpdateEffect::RecoverRelaunch]);
        assert_eq!(sm.install_state, InstallHandoffState::Recovering);
        assert!(
            sm.on_install_handoff_failed("boom2".to_owned(), true)
                .is_empty()
        );
    }

    #[test]
    fn rejects_path_traversal_version_and_windows_illegal_filenames() {
        let base = Url::parse("https://mirror.example.invalid/releases/4.4.0/latest.yml").unwrap();
        let sha = sample_sha512_b64(b"payload");

        let traversal_yaml = format!(
            "version: ..\nfiles:\n  - url: NIBI-4.4.0.AppImage\n    sha512: {sha}\n    size: 7\n"
        );
        assert!(
            parse_update_manifest_yaml(&traversal_yaml, &base, ReleaseChannel::Stable, None)
                .is_err()
        );
        assert!(!is_version_greater_than("..", "4.3.0"));
        assert!(!is_version_greater_than("not-a-semver", "4.3.0"));

        let dir = updates_pending_dir(Path::new("/tmp/cfg"), "..");
        assert!(dir.starts_with(Path::new("/tmp/cfg/updates/pending")));
        assert_ne!(dir.file_name().and_then(|s| s.to_str()), Some(".."));

        assert!(sanitize_cache_filename("bad:name*.exe").is_err());
        assert!(sanitize_cache_filename("CON.exe").is_err());
        assert!(sanitize_cache_filename("trailing.").is_err());
        assert_eq!(
            sanitize_cache_filename("NIBI-4.4.0-x64.AppImage").unwrap(),
            "NIBI-4.4.0-x64.AppImage"
        );

        // 子目录 feed 的相对路径产物保留目录前缀（P1-3）。
        let valid_rel = format!(
            "version: 4.4.0\nfiles:\n  - url: NIBI-4.4.0-linux-x64.deb\n    sha512: {sha}\n    size: 7\n"
        );
        let parsed = parse_update_manifest_yaml(
            &valid_rel,
            &base,
            ReleaseChannel::Stable,
            Some(LinuxPackageKind::Deb),
        )
        .unwrap();
        assert_eq!(
            parsed.file.url,
            "https://mirror.example.invalid/releases/4.4.0/NIBI-4.4.0-linux-x64.deb"
        );
    }

    #[test]
    fn non_ascii_release_date_never_panics_and_url_redaction_strips_tokens() {
        assert_eq!(
            format_release_date_utc(Some("2026-12-中"), Locale::ZhCn),
            Some("2026-12-中".to_owned())
        );
        assert_eq!(
            format_release_date_utc(Some("2026-12-28T12:00+8中00"), Locale::EnUs),
            Some("2026-12-28T12:00+8中00".to_owned())
        );
        let scrubbed = redact_urls_in_text(
            "curl: (22) The requested URL https://user:pass@cdn.example.invalid/a.exe?sig=secret returned 403",
        );
        assert!(!scrubbed.contains("secret"));
        assert!(!scrubbed.contains("pass"));
        assert!(scrubbed.contains("https://cdn.example.invalid/a.exe"));
    }

    #[test]
    fn state_machine_guards_channel_switch_rollback_restored_ready_and_manual_auto_dl() {
        // 1. 伪 ready（restored_from_pending）不算 is_ready_current_target，不误报已校验可重启。
        let mut sm_pending = UpdateStateMachine::new("4.3.0", true, false, false, BTreeMap::new());
        sm_pending.hydrate_pending_release_notes(Some(PostUpdateReleaseNotes {
            version: "4.3.1".to_owned(),
            title: "v4.3.1".to_owned(),
            markdown: "notes".to_owned(),
            release_date: None,
            release_notes_by_locale: None,
        }));
        assert!(!sm_pending.is_ready_current_target());
        assert!(sm_pending.view_model().restored_from_pending);

        // 2. 检查在途切通道 + autoDownload=true：旧通道迟到新版本不得自动下载，必须立即切换并重查新通道。
        let mut sm_ch = UpdateStateMachine::new("4.3.0", true, false, true, BTreeMap::new());
        let first = sm_ch.request_check(CheckTrigger::Startup);
        let stable_id = match &first[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("fetch"),
        };
        assert!(sm_ch.set_receive_preview_updates(true).is_empty());
        let after_stale_stable = sm_ch.on_manifest_result(
            stable_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            100,
        );
        assert!(
            !after_stale_stable
                .iter()
                .any(|e| matches!(e, UpdateEffect::StartDownload { .. })),
            "stale Stable manifest must not trigger download after switching to Preview"
        );
        assert!(after_stale_stable.iter().any(|e| matches!(
            e,
            UpdateEffect::FetchManifest {
                channel: ReleaseChannel::Preview,
                ..
            }
        )));

        // 3. 回滚后清空旧 ready_package，后续网络错误不得复活被撤回版本；手动检查 + autoDownload 仍通知 UI。
        let mut sm_rb = UpdateStateMachine::new("4.3.0", true, false, true, BTreeMap::new());
        let c1 = sm_rb.request_check(CheckTrigger::Manual);
        let id1 = match &c1[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("fetch"),
        };
        // 并发手动检查返回结构化 AlreadyChecking（支持本地化）
        assert_eq!(
            sm_rb.request_check(CheckTrigger::Manual),
            vec![UpdateEffect::ManualCheckCompleted(
                ManualCheckResult::AlreadyChecking
            )]
        );
        let m1 =
            sm_rb.on_manifest_result(id1, Ok(make_manifest("4.3.1", ReleaseChannel::Stable)), 100);
        assert!(
            m1.iter()
                .any(|e| matches!(e, UpdateEffect::StartDownload { .. }))
        );
        assert!(m1.iter().any(|e| matches!(
            e,
            UpdateEffect::ManualCheckCompleted(ManualCheckResult::Available { .. })
        )));
        let dl_id = m1
            .iter()
            .find_map(|e| match e {
                UpdateEffect::StartDownload { download_id, .. } => Some(*download_id),
                _ => None,
            })
            .unwrap();
        let post = sm_rb.on_download_finished(dl_id, Ok(PathBuf::from("/tmp/NIBI-4.3.1.AppImage")));
        let recheck_id = post
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest { check_id, .. } => Some(*check_id),
                _ => None,
            })
            .unwrap();
        // 已下载状态下切通道立即发起 ChannelSwitch 重查
        sm_rb.on_manifest_result(
            recheck_id,
            Ok(make_manifest("4.3.1", ReleaseChannel::Stable)),
            150,
        );
        let switch_eff = sm_rb.set_receive_preview_updates(true);
        let sw_id = switch_eff
            .iter()
            .find_map(|e| match e {
                UpdateEffect::FetchManifest {
                    check_id,
                    channel: ReleaseChannel::Preview,
                    ..
                } => Some(*check_id),
                _ => None,
            })
            .expect("channel switch from UpdateDownloaded triggers immediate check");
        // 远端回滚为 4.3.0 → 清理 ready_package，后续网络错误不得复活 4.3.1
        sm_rb.on_manifest_result(
            sw_id,
            Ok(make_manifest("4.3.0", ReleaseChannel::Preview)),
            200,
        );
        assert!(sm_rb.ready_package.is_none());
        let c_err = sm_rb.request_check(CheckTrigger::Poll);
        let err_id = match &c_err[0] {
            UpdateEffect::FetchManifest { check_id, .. } => *check_id,
            _ => panic!("fetch"),
        };
        sm_rb.on_manifest_result(err_id, Err("offline".to_owned()), 300);
        assert!(matches!(sm_rb.phase, UpdatePhase::Idle));
    }
}
