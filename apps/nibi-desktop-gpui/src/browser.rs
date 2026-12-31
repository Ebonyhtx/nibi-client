//! 内置浏览器纯逻辑引擎（W2-08）：URL 归一化/白名单、浏览器状态、视口偏好与缩放、
//! 站点权限策略与持久化、最近访问、导出文件名与下载/可执行文件保护规则。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use url::Url;

use crate::browser_design::{
    BROWSER_LOCAL_PREVIEW_SCHEME, DEFAULT_BROWSER_URL, browser_local_preview_source_url,
};

pub const BROWSER_TAB_LIMIT: usize = 32;
pub const BROWSER_RECENT_VISITS_LIMIT: usize = 20;
pub const SITE_PERMISSIONS_FILE: &str = "embedded-browser-site-permissions.json";
pub const RECENT_VISITS_FILE: &str = "gpui-browser-recent-visits.json";
pub const CERTIFICATE_LOAD_ERROR_CODE_MIN: i64 = -217;
pub const CERTIFICATE_LOAD_ERROR_CODE_MAX: i64 = -200;

// ── URL 归一化与白名单 ─────────────────────────────────────────────────────────

const ALLOWED_BROWSER_PROTOCOLS: &[&str] =
    &["about:", "data:", "file:", "http:", "https:", "nibi-html:"];

pub fn is_allowed_browser_url(url: &str) -> bool {
    Url::parse(url).ok().is_some_and(|parsed| {
        ALLOWED_BROWSER_PROTOCOLS.contains(&format!("{}:", parsed.scheme()).as_str())
    })
}

pub fn is_local_file_browser_url(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .is_some_and(|parsed| parsed.scheme() == "file")
}

pub fn is_default_browser_openable_url(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .is_some_and(|parsed| matches!(parsed.scheme(), "http" | "https" | "file"))
}

fn explicit_protocol(input: &str) -> Option<&str> {
    let bytes = input.as_bytes();
    let first = *bytes.first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut index = 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-') {
            index += 1;
        } else if byte == b':' {
            return Some(&input[..=index]);
        } else {
            return None;
        }
    }
    None
}

fn normalize_bare_ipv6_loopback(input: &str) -> String {
    if input == "::1" {
        return "[::1]".to_owned();
    }
    if input.starts_with("::1")
        && input
            .as_bytes()
            .get(3)
            .is_some_and(|byte| matches!(byte, b':' | b'/' | b'?' | b'#'))
    {
        return format!("[::1]{}", &input[3..]);
    }
    input.to_owned()
}

fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        octets[index] = part.parse::<u8>().ok()?;
    }
    Some(octets)
}

pub fn is_local_development_host(host: &str) -> bool {
    let normalized = host
        .trim_matches(|character| character == '[' || character == ']')
        .to_ascii_lowercase();
    if normalized == "localhost"
        || normalized == "localhost.localdomain"
        || normalized.ends_with(".localhost")
        || normalized == "::1"
        || normalized == "0:0:0:0:0:0:0:1"
        || normalized.ends_with(".local")
        || normalized.ends_with(".test")
    {
        return true;
    }
    let Some([first, second, third, fourth]) = parse_ipv4(&normalized) else {
        return false;
    };
    first == 127
        || (first == 0 && second == 0 && third == 0 && fourth == 0)
        || first == 10
        || (first == 172 && (16..=31).contains(&second))
        || (first == 192 && second == 168)
        || (first == 169 && second == 254)
}

pub fn is_local_development_browser_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    parsed.host_str().is_some_and(is_local_development_host)
}

fn scheme_less_port(input: &str) -> Option<String> {
    let normalized = normalize_bare_ipv6_loopback(input);
    let without_leading = normalized.strip_prefix("//").unwrap_or(&normalized);
    let authority = without_leading.split(['/', '?', '#']).next().unwrap_or("");
    let host_with_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_with_port.starts_with('[') {
        return host_with_port
            .rsplit_once("]:")
            .map(|(_, port)| port.to_owned())
            .filter(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()));
    }
    let (host, port) = host_with_port.rsplit_once(':')?;
    if host.contains(':') || port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(port.to_owned())
}

fn infer_browser_url(input: &str) -> String {
    let normalized = normalize_bare_ipv6_loopback(input);
    let parsed = Url::parse(&if normalized.starts_with("//") {
        format!("http:{normalized}")
    } else {
        format!("http://{normalized}")
    });
    let prefer_http = parsed.as_ref().ok().is_some_and(|url| {
        is_local_development_host(url.host_str().unwrap_or_default())
            || scheme_less_port(&normalized).is_some_and(|port| port != "443")
    });
    let protocol = if prefer_http { "http" } else { "https" };
    if normalized.starts_with("//") {
        format!("{protocol}:{normalized}")
    } else {
        format!("{protocol}://{normalized}")
    }
}

pub fn normalize_browser_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(protocol) = explicit_protocol(trimmed) {
        let lower = protocol.to_ascii_lowercase();
        if !ALLOWED_BROWSER_PROTOCOLS.contains(&lower.as_str()) {
            let rest = &trimmed[protocol.len()..];
            let looks_like_port = {
                let digits_end = rest
                    .find(|character: char| !character.is_ascii_digit())
                    .unwrap_or(rest.len());
                digits_end > 0
                    && digits_end <= 5
                    && (digits_end == rest.len()
                        || matches!(rest.as_bytes()[digits_end], b'/' | b'?' | b'#'))
            };
            if !looks_like_port {
                return None;
            }
        }
    }
    let has_allowed = explicit_protocol(trimmed)
        .map(|protocol| ALLOWED_BROWSER_PROTOCOLS.contains(&protocol.to_ascii_lowercase().as_str()))
        .unwrap_or(false);
    let candidate = if has_allowed {
        trimmed.to_owned()
    } else {
        infer_browser_url(trimmed)
    };
    Url::parse(&candidate).ok().map(|url| url.to_string())
}

pub fn display_browser_url(url: &str) -> String {
    if url == DEFAULT_BROWSER_URL {
        return String::new();
    }
    browser_local_preview_source_url(url).unwrap_or_else(|| url.to_owned())
}

pub fn is_certificate_browser_load_error_code(code: Option<i64>) -> bool {
    code.is_some_and(|code| {
        (CERTIFICATE_LOAD_ERROR_CODE_MIN..=CERTIFICATE_LOAD_ERROR_CODE_MAX).contains(&code)
    })
}

/// 把 wry Windows 映射的 `http://nibi-html.<sig>/...` 还原为规范 `nibi-html://<sig>/...`；
/// 其他地址原样返回。
pub fn canonical_browser_location(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return url.to_owned();
    }
    let Some(host) = parsed.host_str() else {
        return url.to_owned();
    };
    let Some(signature) = host.strip_prefix("nibi-html.") else {
        return url.to_owned();
    };
    if !crate::browser_design::is_signed_preview_host(signature) {
        return url.to_owned();
    }
    let mut canonical = format!(
        "{BROWSER_LOCAL_PREVIEW_SCHEME}://{signature}{}",
        parsed.path()
    );
    if let Some(query) = parsed.query() {
        canonical.push('?');
        canonical.push_str(query);
    }
    if let Some(fragment) = parsed.fragment() {
        canonical.push('#');
        canonical.push_str(fragment);
    }
    canonical
}

pub const BROWSER_PAGE_EXPORT_MAX_BYTES: usize = 50 * 1024 * 1024;
pub const BROWSER_ELEMENT_CAPTURE_MAX_BYTES: usize = 20 * 1024 * 1024;
pub const BROWSER_CAPTURE_MAX_AREA: f64 = 64_000_000.0;
pub const BROWSER_CAPTURE_MAX_DIMENSION: f64 = 16_384.0;

/// 裁剪元素截图到可见 viewport 内并校验面积/尺寸上限；返回 (x, y, width, height)。
pub fn normalize_element_capture_clip(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    viewport_width: f64,
    viewport_height: f64,
) -> Result<(f64, f64, f64, f64), &'static str> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || !viewport_width.is_finite()
        || !viewport_height.is_finite()
        || viewport_width <= 0.0
        || viewport_height <= 0.0
        || width <= 0.0
        || height <= 0.0
    {
        return Err("empty");
    }
    let left = x.max(0.0).min(viewport_width);
    let top = y.max(0.0).min(viewport_height);
    let right = (x + width).max(0.0).min(viewport_width);
    let bottom = (y + height).max(0.0).min(viewport_height);
    let clip_width = right - left;
    let clip_height = bottom - top;
    if clip_width <= 0.0 || clip_height <= 0.0 {
        return Err("empty");
    }
    if clip_width > BROWSER_CAPTURE_MAX_DIMENSION
        || clip_height > BROWSER_CAPTURE_MAX_DIMENSION
        || clip_width * clip_height > BROWSER_CAPTURE_MAX_AREA
    {
        return Err("capture_too_large");
    }
    Ok((left, top, clip_width, clip_height))
}

/// 解码 DevTools Protocol `Page.captureScreenshot` / `Page.printToPDF` 返回的 base64 数据并限制大小。
pub fn decode_cdp_base64_payload(
    response_json: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, &'static str> {
    use base64::Engine;
    let value: Value = serde_json::from_str(response_json).map_err(|_| "invalid_response")?;
    let Some(data) = value.get("data").and_then(Value::as_str) else {
        return Err("missing_data");
    };
    // base64 解码前先按长度粗筛，避免为明显超限的响应分配大缓冲区。
    if data.len() / 4 * 3 > max_bytes + 3 {
        return Err("export_too_large");
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "invalid_response")?;
    if bytes.len() > max_bytes {
        return Err("export_too_large");
    }
    Ok(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserGuestFailure {
    pub exit_code: i64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserState {
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub current_url: String,
    pub error_message: Option<String>,
    pub load_error_code: Option<i64>,
    pub guest_failure: Option<BrowserGuestFailure>,
    pub is_loading: bool,
    pub is_ready: bool,
    pub title: String,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            can_go_back: false,
            can_go_forward: false,
            current_url: DEFAULT_BROWSER_URL.to_owned(),
            error_message: None,
            load_error_code: None,
            guest_failure: None,
            is_loading: false,
            is_ready: false,
            title: String::new(),
        }
    }
}

impl BrowserState {
    pub fn is_certificate_error(&self) -> bool {
        is_certificate_browser_load_error_code(self.load_error_code)
    }

    pub fn is_empty(&self, has_navigated: bool) -> bool {
        !has_navigated
            && !self.is_loading
            && self.error_message.is_none()
            && self.guest_failure.is_none()
    }
}

pub fn is_recoverable_browser_guest_exit_reason(reason: &str) -> bool {
    matches!(
        reason,
        "abnormal-exit" | "killed" | "crashed" | "oom" | "memory-eviction"
    )
}

// ── 视口偏好与缩放 ─────────────────────────────────────────────────────────────

pub const BROWSER_VIEWPORT_MIN_WIDTH: u32 = 320;
pub const BROWSER_VIEWPORT_MAX_WIDTH: u32 = 3840;
pub const BROWSER_VIEWPORT_MIN_HEIGHT: u32 = 320;
pub const BROWSER_VIEWPORT_MAX_HEIGHT: u32 = 2160;
pub const RESPONSIVE_BROWSER_CANVAS_PADDING_PX: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserViewportMode {
    Normal,
    Responsive,
}

impl BrowserViewportMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Responsive => "responsive",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "normal" => Some(Self::Normal),
            "responsive" => Some(Self::Responsive),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserViewportZoom {
    Fit,
    P50,
    P75,
    P100,
    P125,
    P150,
    P200,
}

impl BrowserViewportZoom {
    pub const ALL: [Self; 7] = [
        Self::Fit,
        Self::P50,
        Self::P75,
        Self::P100,
        Self::P125,
        Self::P150,
        Self::P200,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::P50 => "50",
            Self::P75 => "75",
            Self::P100 => "100",
            Self::P125 => "125",
            Self::P150 => "150",
            Self::P200 => "200",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fit" => Some(Self::Fit),
            "50" => Some(Self::P50),
            "75" => Some(Self::P75),
            "100" => Some(Self::P100),
            "125" => Some(Self::P125),
            "150" => Some(Self::P150),
            "200" => Some(Self::P200),
            _ => None,
        }
    }

    pub fn percent(self) -> Option<f32> {
        match self {
            Self::Fit => None,
            other => other.as_str().parse::<f32>().ok(),
        }
    }

    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|item| *item == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> String {
        match self {
            Self::Fit => "适应窗口".to_owned(),
            other => format!("{}%", other.as_str()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserViewportSize {
    pub width: u32,
    pub height: u32,
}

impl BrowserViewportSize {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        let clamped = Self {
            width: width.clamp(BROWSER_VIEWPORT_MIN_WIDTH, BROWSER_VIEWPORT_MAX_WIDTH),
            height: height.clamp(BROWSER_VIEWPORT_MIN_HEIGHT, BROWSER_VIEWPORT_MAX_HEIGHT),
        };
        (clamped.width == width && clamped.height == height).then_some(clamped)
    }

    pub fn preset_id(self) -> &'static str {
        match (self.width, self.height) {
            (390, 844) => "phone",
            (834, 1112) => "tablet",
            (1440, 900) => "desktop",
            (1920, 1080) => "slide",
            _ => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserViewportPreference {
    pub mode: BrowserViewportMode,
    pub viewport: BrowserViewportSize,
    pub zoom: BrowserViewportZoom,
}

impl Default for BrowserViewportPreference {
    fn default() -> Self {
        Self {
            mode: BrowserViewportMode::Normal,
            viewport: BrowserViewportSize {
                width: 393,
                height: 852,
            },
            zoom: BrowserViewportZoom::Fit,
        }
    }
}

impl BrowserViewportPreference {
    /// 严格解析；任何字段非法返回 None（旧设置读取只丢弃坏字段回落默认）。
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.len() != 3
            || !object.contains_key("mode")
            || !object.contains_key("viewport")
            || !object.contains_key("zoom")
        {
            return None;
        }
        let mode = BrowserViewportMode::parse(object.get("mode")?.as_str()?)?;
        let zoom = BrowserViewportZoom::parse(object.get("zoom")?.as_str()?)?;
        let viewport_obj = object.get("viewport")?.as_object()?;
        if viewport_obj.len() != 2 {
            return None;
        }
        let width = viewport_obj.get("width")?.as_u64()? as u32;
        let height = viewport_obj.get("height")?.as_u64()? as u32;
        let viewport = BrowserViewportSize::new(width, height)?;
        Some(Self {
            mode,
            viewport,
            zoom,
        })
    }

    pub fn from_settings_value(value: Option<&Value>) -> Self {
        value.and_then(Self::from_value).unwrap_or_default()
    }

    pub fn to_json(self) -> Value {
        json!({
            "mode": self.mode.as_str(),
            "viewport": {"width": self.viewport.width, "height": self.viewport.height},
            "zoom": self.zoom.as_str(),
        })
    }
}

/// Fit / 固定比例下的预览视觉缩放；desktop zoom 与旧 `useDesktopZoomFactor` 同口径。
pub fn resolve_browser_viewport_scale(
    canvas_width: f32,
    canvas_height: f32,
    desktop_zoom_factor: f32,
    viewport: &BrowserViewportSize,
    zoom: BrowserViewportZoom,
) -> f32 {
    if let Some(percent) = zoom.percent() {
        return percent / 100.0;
    }
    if !canvas_width.is_finite()
        || !canvas_height.is_finite()
        || canvas_width <= 0.0
        || canvas_height <= 0.0
    {
        return 1.0;
    }
    let desktop = if desktop_zoom_factor.is_finite() && desktop_zoom_factor > 0.0 {
        desktop_zoom_factor
    } else {
        1.0
    };
    let available_width = (canvas_width - RESPONSIVE_BROWSER_CANVAS_PADDING_PX * 2.0).max(0.0);
    let available_height = (canvas_height - RESPONSIVE_BROWSER_CANVAS_PADDING_PX * 2.0).max(0.0);
    let base = (available_width * desktop / viewport.width as f32)
        .min(available_height * desktop / viewport.height as f32)
        .min(1.0);
    if base.is_finite() && base > 0.0 {
        base
    } else {
        1.0
    }
}

/// 浏览器子 HWND 在占位区内的逻辑矩形与 WebView2 缩放因子。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrowserViewportLayout {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

pub fn resolve_browser_viewport_layout(
    canvas_width: f32,
    canvas_height: f32,
    desktop_zoom_factor: f32,
    preference: &BrowserViewportPreference,
) -> BrowserViewportLayout {
    match preference.mode {
        BrowserViewportMode::Normal => BrowserViewportLayout {
            x: 0.0,
            y: 0.0,
            width: canvas_width.max(0.0),
            height: canvas_height.max(0.0),
            scale: 1.0,
        },
        BrowserViewportMode::Responsive => {
            let scale = resolve_browser_viewport_scale(
                canvas_width,
                canvas_height,
                desktop_zoom_factor,
                &preference.viewport,
                preference.zoom,
            );
            let width = preference.viewport.width as f32 * scale;
            let height = preference.viewport.height as f32 * scale;
            let x = (canvas_width - width) / 2.0;
            let y = (canvas_height - height) / 2.0;
            BrowserViewportLayout {
                x,
                y,
                width,
                height,
                scale,
            }
        }
    }
}

// ── 权限策略与站点权限 ─────────────────────────────────────────────────────────

pub const SILENT_ALLOW_PERMISSIONS: &[&str] = &[
    "clipboard-sanitized-write",
    "fullscreen",
    "pointerLock",
    "mediaKeySystem",
];

pub const PROMPT_PERMISSIONS: &[&str] = &[
    "media",
    "clipboard-read",
    "geolocation",
    "notifications",
    "midi",
    "midiSysex",
    "idle-detection",
    "speaker-selection",
    "window-management",
    "storage-access",
    "top-level-storage-access",
    "keyboardLock",
    "fileSystem",
];

pub const DEVICE_CHECK_PERMISSIONS: &[&str] = &["usb", "hid", "serial"];

pub fn is_silent_allow_permission(permission: &str) -> bool {
    SILENT_ALLOW_PERMISSIONS.contains(&permission)
}

pub fn is_prompt_permission(permission: &str) -> bool {
    PROMPT_PERMISSIONS.contains(&permission)
}

pub fn is_device_check_permission(permission: &str) -> bool {
    DEVICE_CHECK_PERMISSIONS.contains(&permission)
}

/// WebView2/wry `PermissionKind` 到旧权限键的映射；未知类型返回 None（fail-closed）。
pub fn permission_key_for_kind(kind: &str) -> Option<(&'static str, Option<Vec<String>>)> {
    match kind {
        "microphone" => Some(("media", Some(vec!["audio".to_owned()]))),
        "camera" => Some(("media", Some(vec!["video".to_owned()]))),
        "geolocation" => Some(("geolocation", None)),
        "notifications" => Some(("notifications", None)),
        "clipboard-read" => Some(("clipboard-read", None)),
        "display-capture" => Some(("media", Some(vec!["video".to_owned()]))),
        "midi" | "midi-sysex" => Some(("midi", None)),
        "window-management" => Some(("window-management", None)),
        "file-system-access" => Some(("fileSystem", None)),
        "automatic-downloads"
        | "autoplay"
        | "local-fonts"
        | "sensors"
        | "pointer-lock"
        | "media-key-system-access" => Some(("other", None)),
        _ => None,
    }
}

pub fn origin_from_url(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?;
            let mut origin = format!("{}://{}", parsed.scheme(), host);
            if let Some(port) = parsed.port() {
                origin.push(':');
                origin.push_str(&port.to_string());
            }
            Some(origin)
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SitePermissionValue {
    Allow,
    Deny,
}

impl SitePermissionValue {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "allow" => Some(Self::Allow),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }
}

pub type SitePermissionSnapshot = BTreeMap<String, BTreeMap<String, SitePermissionValue>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    AllowFromAllowlist,
    AllowFromSiteSetting,
    DenyFromSiteSetting,
    AllowFromSession,
    Ask,
    DenyUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionPromptAction {
    AllowAlways,
    AllowSession,
    BlockAlways,
    Dismiss,
}

#[derive(Debug, Clone, Default)]
pub struct SitePermissionStore {
    pub record: SitePermissionSnapshot,
    pub session_allow: BTreeMap<String, BTreeSet<String>>,
    path: Option<PathBuf>,
}

impl SitePermissionStore {
    pub fn new(path: Option<PathBuf>) -> Self {
        let record = path
            .as_deref()
            .map(load_site_permissions)
            .unwrap_or_default();
        Self {
            record,
            session_allow: BTreeMap::new(),
            path,
        }
    }

    pub fn with_record(record: SitePermissionSnapshot) -> Self {
        Self {
            record,
            session_allow: BTreeMap::new(),
            path: None,
        }
    }

    pub fn get(&self, origin: &str, permission: &str) -> Option<SitePermissionValue> {
        self.record
            .get(origin)
            .and_then(|permissions| permissions.get(permission).copied())
    }

    pub fn snapshot(&self) -> SitePermissionSnapshot {
        self.record.clone()
    }

    pub fn decision(&self, origin: &str, permission: &str) -> PermissionDecision {
        if is_silent_allow_permission(permission) {
            return PermissionDecision::AllowFromAllowlist;
        }
        if !is_prompt_permission(permission) {
            return PermissionDecision::DenyUnknown;
        }
        match self.get(origin, permission) {
            Some(SitePermissionValue::Allow) => PermissionDecision::AllowFromSiteSetting,
            Some(SitePermissionValue::Deny) => PermissionDecision::DenyFromSiteSetting,
            None => {
                if self
                    .session_allow
                    .get(origin)
                    .is_some_and(|permissions| permissions.contains(permission))
                {
                    PermissionDecision::AllowFromSession
                } else {
                    PermissionDecision::Ask
                }
            }
        }
    }

    pub fn allows(&self, origin: &str, permission: &str) -> bool {
        matches!(
            self.decision(origin, permission),
            PermissionDecision::AllowFromAllowlist
                | PermissionDecision::AllowFromSiteSetting
                | PermissionDecision::AllowFromSession
        )
    }

    fn persist(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        persist_site_permissions(path, &self.record)
    }

    pub fn write(
        &mut self,
        origin: &str,
        permission: &str,
        value: SitePermissionValue,
    ) -> Result<(), String> {
        if origin.is_empty() || permission.is_empty() {
            return Err("站点权限缺少 origin 或 permission".to_owned());
        }
        self.record
            .entry(origin.to_owned())
            .or_default()
            .insert(permission.to_owned(), value);
        self.persist()
    }

    pub fn remove(&mut self, origin: &str, permission: &str) -> Result<(), String> {
        if let Some(permissions) = self.record.get_mut(origin) {
            permissions.remove(permission);
            if permissions.is_empty() {
                self.record.remove(origin);
            }
        }
        self.persist()
    }

    pub fn remove_origin(&mut self, origin: &str) -> Result<(), String> {
        self.record.remove(origin);
        self.persist()
    }

    pub fn clear(&mut self) -> Result<(), String> {
        self.record.clear();
        self.persist()
    }

    pub fn apply_prompt(
        &mut self,
        origin: &str,
        permission: &str,
        action: PermissionPromptAction,
    ) -> Result<(), String> {
        match action {
            PermissionPromptAction::AllowAlways => {
                self.write(origin, permission, SitePermissionValue::Allow)
            }
            PermissionPromptAction::AllowSession => {
                self.session_allow
                    .entry(origin.to_owned())
                    .or_default()
                    .insert(permission.to_owned());
                Ok(())
            }
            PermissionPromptAction::BlockAlways => {
                self.write(origin, permission, SitePermissionValue::Deny)
            }
            PermissionPromptAction::Dismiss => Ok(()),
        }
    }
}

fn load_site_permissions(path: &Path) -> SitePermissionSnapshot {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    let Some(object) = value.as_object() else {
        return BTreeMap::new();
    };
    let mut record = BTreeMap::new();
    for (origin, raw_permissions) in object {
        let Some(permissions) = raw_permissions.as_object() else {
            continue;
        };
        let mut parsed = BTreeMap::new();
        for (permission, state) in permissions {
            if let Some(value) = state.as_str().and_then(SitePermissionValue::parse) {
                parsed.insert(permission.clone(), value);
            }
        }
        if !parsed.is_empty() {
            record.insert(origin.clone(), parsed);
        }
    }
    record
}

fn persist_site_permissions(path: &Path, record: &SitePermissionSnapshot) -> Result<(), String> {
    let mut object = Map::new();
    for (origin, permissions) in record {
        let mut values = Map::new();
        for (permission, value) in permissions {
            values.insert(permission.clone(), Value::String(value.as_str().to_owned()));
        }
        object.insert(origin.clone(), Value::Object(values));
    }
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_else(|_| "{}".to_owned())
    );
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建站点权限目录失败：{error}"))?;
    }
    let temp = path.with_file_name(format!(
        ".{}-site-permissions.tmp",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let write = (|| -> Result<(), String> {
        std::fs::write(&temp, text.as_bytes())
            .map_err(|error| format!("写入站点权限失败：{error}"))?;
        std::fs::rename(&temp, path).map_err(|error| format!("替换站点权限文件失败：{error}"))
    })();
    if write.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    write.map_err(|error| {
        format!(
            "failed to persist embedded browser site permissions: {} ({error})",
            path.display()
        )
    })
}

// ── 最近访问 ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserRecentVisit {
    pub url: String,
    pub title: Option<String>,
    pub favicon_url: Option<String>,
    pub visited_at: u64,
    pub workspace_key: String,
}

#[derive(Debug, Clone, Default)]
pub struct BrowserRecentVisits {
    pub visits: Vec<BrowserRecentVisit>,
    path: Option<PathBuf>,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn visit_url_is_web(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .is_some_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
}

impl BrowserRecentVisits {
    pub fn new(path: Option<PathBuf>) -> Self {
        let visits = path.as_deref().map(load_recent_visits).unwrap_or_default();
        Self { visits, path }
    }

    pub fn record(
        &mut self,
        url: &str,
        workspace_key: &str,
        title: Option<String>,
        favicon_url: Option<String>,
        visited_at: Option<u64>,
    ) {
        let trimmed = url.trim();
        if !visit_url_is_web(trimmed) {
            return;
        }
        let existing = self
            .visits
            .iter()
            .find(|visit| visit.url == trimmed)
            .cloned();
        let visited_at = visited_at.unwrap_or_else(now_millis);
        let title = title.or_else(|| existing.as_ref().and_then(|visit| visit.title.clone()));
        let favicon_url = favicon_url.or_else(|| {
            existing
                .as_ref()
                .and_then(|visit| visit.favicon_url.clone())
        });
        self.visits.retain(|visit| visit.url != trimmed);
        self.visits.insert(
            0,
            BrowserRecentVisit {
                url: trimmed.to_owned(),
                title,
                favicon_url,
                visited_at,
                workspace_key: workspace_key.to_owned(),
            },
        );
        self.visits.truncate(BROWSER_RECENT_VISITS_LIMIT);
        self.persist();
    }

    pub fn remove(&mut self, url: &str) {
        self.visits.retain(|visit| visit.url != url);
        self.persist();
    }

    pub fn clear(&mut self) {
        self.visits.clear();
        self.persist();
    }

    pub fn for_workspace(&self, workspace_key: &str) -> Vec<BrowserRecentVisit> {
        self.visits
            .iter()
            .filter(|visit| workspace_key.is_empty() || visit.workspace_key == workspace_key)
            .cloned()
            .collect()
    }

    fn persist(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let items: Vec<Value> = self
            .visits
            .iter()
            .map(|visit| {
                let mut object = Map::new();
                object.insert("url".to_owned(), json!(visit.url));
                if let Some(title) = &visit.title {
                    object.insert("title".to_owned(), json!(title));
                }
                if let Some(favicon) = &visit.favicon_url {
                    object.insert("faviconUrl".to_owned(), json!(favicon));
                }
                object.insert("visitedAt".to_owned(), json!(visit.visited_at));
                object.insert("workspaceKey".to_owned(), json!(visit.workspace_key));
                Value::Object(object)
            })
            .collect();
        let Ok(text) = serde_json::to_string_pretty(&Value::Array(items)) else {
            return;
        };
        // 最近访问独立落盘，不写入 setting.json（不把用户浏览数据混入设置）。
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let temp = path.with_file_name(format!(".{}-recent-visits.tmp", std::process::id()));
        if std::fs::write(&temp, text.as_bytes()).is_ok() && std::fs::rename(&temp, path).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    }
}

fn load_recent_visits(path: &Path) -> Vec<BrowserRecentVisit> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut visits = Vec::new();
    for item in items {
        if visits.len() >= BROWSER_RECENT_VISITS_LIMIT {
            break;
        }
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(url) = object.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if !visit_url_is_web(url) {
            continue;
        }
        if visits
            .iter()
            .any(|visit: &BrowserRecentVisit| visit.url == url)
        {
            continue;
        }
        let workspace_key = match object.get("workspaceKey").and_then(Value::as_str) {
            Some(key) => key.to_owned(),
            None => continue,
        };
        visits.push(BrowserRecentVisit {
            url: url.to_owned(),
            title: object
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
            favicon_url: object
                .get("faviconUrl")
                .and_then(Value::as_str)
                .map(str::to_owned),
            visited_at: object
                .get("visitedAt")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
                .map(|value| value.max(0.0) as u64)
                .unwrap_or(0),
            workspace_key,
        });
    }
    visits
}

// ── 导出、下载与可执行文件保护 ────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserExportFormat {
    Png,
    Pdf,
}

impl BrowserExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Pdf => "pdf",
        }
    }
}

pub fn sanitize_export_base_name(title: &str, url: &str) -> String {
    let candidate = if !title.trim().is_empty() {
        title.trim().to_owned()
    } else {
        Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_owned))
            .unwrap_or_else(|| "page".to_owned())
    };
    let mut cleaned = String::new();
    let mut last_space = false;
    for character in candidate.chars() {
        let invalid = character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            );
        let replacement = if invalid || character.is_whitespace() {
            ' '
        } else {
            character
        };
        if replacement == ' ' {
            if !last_space {
                cleaned.push(' ');
            }
            last_space = true;
        } else {
            cleaned.push(replacement);
            last_space = false;
        }
    }
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "page".to_owned()
    } else {
        cleaned.to_owned()
    }
}

pub fn build_browser_export_file_name(
    title: &str,
    url: &str,
    format: BrowserExportFormat,
) -> String {
    format!(
        "{}.{}",
        sanitize_export_base_name(title, url),
        format.extension()
    )
}

pub fn element_capture_file_name(title: &str, url: &str) -> String {
    let base = build_browser_export_file_name(title, url, BrowserExportFormat::Png);
    base.strip_suffix(".png")
        .map(|stem| format!("{stem}-element.png"))
        .unwrap_or(base)
}

pub fn is_executable_file_name(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        matches!(
            extension,
            "app"
                | "command"
                | "tool"
                | "terminal"
                | "scpt"
                | "scptd"
                | "applescript"
                | "workflow"
                | "action"
                | "pkg"
                | "mpkg"
                | "fileloc"
                | "inetloc"
                | "webloc"
                | "mobileconfig"
                | "jar"
                | "osax"
                | "prefpane"
        )
    } else if cfg!(windows) {
        matches!(
            extension,
            "exe"
                | "com"
                | "bat"
                | "cmd"
                | "ps1"
                | "psm1"
                | "vbs"
                | "vbe"
                | "js"
                | "jse"
                | "wsf"
                | "wsh"
                | "hta"
                | "lnk"
                | "url"
                | "scr"
                | "pif"
                | "msi"
                | "msp"
                | "reg"
                | "cpl"
                | "inf"
                | "appref-ms"
                | "settingcontent-ms"
                | "jar"
        )
    } else {
        matches!(extension, "desktop" | "sh" | "run" | "appimage" | "jar")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserDownloadState {
    Pending,
    Completed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserDownloadRecord {
    pub id: String,
    pub tab_id: String,
    pub url: String,
    pub path: Option<PathBuf>,
    pub state: BrowserDownloadState,
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn normalizes_browser_urls_like_legacy_address_bar() {
        assert_eq!(normalize_browser_url("  "), None);
        assert_eq!(
            normalize_browser_url("example.com").as_deref(),
            Some("https://example.com/")
        );
        assert_eq!(
            normalize_browser_url("localhost:3000").as_deref(),
            Some("http://localhost:3000/")
        );
        assert_eq!(
            normalize_browser_url("127.0.0.1:8080/x").as_deref(),
            Some("http://127.0.0.1:8080/x")
        );
        assert_eq!(
            normalize_browser_url("example.com:8443/x").as_deref(),
            Some("http://example.com:8443/x")
        );
        assert_eq!(
            normalize_browser_url("::1").as_deref(),
            Some("http://[::1]/")
        );
        assert_eq!(
            normalize_browser_url("::1:3000").as_deref(),
            Some("http://[::1]:3000/")
        );
        assert_eq!(normalize_browser_url("javascript:alert(1)"), None);
        assert_eq!(normalize_browser_url("mailto:a@b.c"), None);
        assert_eq!(
            normalize_browser_url("file:///tmp/a.html").as_deref(),
            Some("file:///tmp/a.html")
        );
        assert_eq!(
            normalize_browser_url("about:blank").as_deref(),
            Some("about:blank")
        );
        assert!(is_allowed_browser_url("data:text/plain,hi"));
        assert!(is_default_browser_openable_url("https://example.com"));
        assert!(!is_default_browser_openable_url("about:blank"));
        assert!(is_local_development_host("192.168.1.2"));
        assert!(is_local_development_host("172.31.0.1"));
        assert!(!is_local_development_host("172.32.0.1"));
        assert!(!is_local_development_host("8.8.8.8"));
        assert_eq!(display_browser_url("about:blank"), "");
        assert_eq!(display_browser_url("https://a.test/x"), "https://a.test/x");
    }

    #[test]
    fn parses_viewport_preference_and_computes_layout() {
        let default = BrowserViewportPreference::default();
        assert_eq!(default.viewport.width, 393);
        assert_eq!(default.zoom, BrowserViewportZoom::Fit);
        let json = json!({"mode":"responsive","viewport":{"width":412,"height":915},"zoom":"50"});
        let parsed = BrowserViewportPreference::from_value(&json).expect("pref");
        assert_eq!(parsed.mode, BrowserViewportMode::Responsive);
        assert_eq!(parsed.viewport.preset_id(), "custom");
        assert_eq!(parsed.zoom.percent(), Some(50.0));
        assert!(
            BrowserViewportPreference::from_value(
                &json!({"mode":"responsive","viewport":{"width":10,"height":915},"zoom":"50"})
            )
            .is_none()
        );
        assert!(BrowserViewportPreference::from_value(&json!({"mode":"responsive","viewport":{"width":412,"height":915},"zoom":"fit","extra":1})).is_none());
        assert_eq!(
            BrowserViewportPreference::from_settings_value(Some(&json!({"bad":true})))
                .viewport
                .width,
            393
        );

        let layout = resolve_browser_viewport_layout(800.0, 600.0, 1.0, &default);
        assert_eq!(layout.width, 800.0);
        assert_eq!(layout.height, 600.0);
        assert_eq!(layout.scale, 1.0);

        let mut responsive = parsed;
        responsive.zoom = BrowserViewportZoom::P50;
        let layout = resolve_browser_viewport_layout(800.0, 600.0, 1.0, &responsive);
        assert_eq!(layout.width, 206.0);
        assert_eq!(layout.height, 457.5);
        assert_eq!(layout.x, (800.0 - 206.0) / 2.0);

        responsive.zoom = BrowserViewportZoom::Fit;
        let scale = resolve_browser_viewport_scale(
            800.0,
            600.0,
            1.0,
            &responsive.viewport,
            BrowserViewportZoom::Fit,
        );
        assert!(scale <= 1.0);
        assert!(scale > 0.0);
        let fit = resolve_browser_viewport_layout(800.0, 600.0, 1.0, &responsive);
        assert!(fit.width <= 800.0 - 16.0 * 2.0 + 0.01);
        assert!(fit.height <= 600.0 - 16.0 * 2.0 + 0.01);
        let desktop = resolve_browser_viewport_scale(
            800.0,
            600.0,
            1.5,
            &responsive.viewport,
            BrowserViewportZoom::Fit,
        );
        assert!(desktop >= scale);
    }

    #[test]
    fn site_permission_store_policy_and_persistence() {
        let dir = std::env::temp_dir().join(format!(
            "nibi-browser-perm-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(SITE_PERMISSIONS_FILE);
        let mut store = SitePermissionStore::new(Some(path.clone()));
        assert_eq!(
            store.decision("https://a.test", "clipboard-sanitized-write"),
            PermissionDecision::AllowFromAllowlist
        );
        assert_eq!(
            store.decision("https://a.test", "geolocation"),
            PermissionDecision::Ask
        );
        assert_eq!(
            store.decision("https://a.test", "unknown"),
            PermissionDecision::DenyUnknown
        );
        assert!(!store.allows("https://a.test", "geolocation"));
        store
            .apply_prompt(
                "https://a.test",
                "geolocation",
                PermissionPromptAction::AllowSession,
            )
            .expect("session");
        assert!(store.allows("https://a.test", "geolocation"));
        assert!(!store.allows("https://b.test", "geolocation"));
        store
            .apply_prompt(
                "https://a.test",
                "geolocation",
                PermissionPromptAction::AllowAlways,
            )
            .expect("always");
        assert_eq!(
            store.get("https://a.test", "geolocation"),
            Some(SitePermissionValue::Allow)
        );
        store
            .apply_prompt(
                "https://a.test",
                "camera",
                PermissionPromptAction::BlockAlways,
            )
            .expect("block");
        // unknown permission isn't prompt; block store still only supports prompt names via UI, write directly
        store
            .write("https://a.test", "notifications", SitePermissionValue::Deny)
            .expect("deny");
        assert_eq!(
            store.decision("https://a.test", "notifications"),
            PermissionDecision::DenyFromSiteSetting
        );
        let reloaded = SitePermissionStore::new(Some(path.clone()));
        assert_eq!(
            reloaded.get("https://a.test", "geolocation"),
            Some(SitePermissionValue::Allow)
        );
        assert_eq!(
            reloaded.get("https://a.test", "notifications"),
            Some(SitePermissionValue::Deny)
        );
        store
            .remove("https://a.test", "geolocation")
            .expect("remove");
        assert_eq!(store.get("https://a.test", "geolocation"), None);
        store
            .remove_origin("https://a.test")
            .expect("remove origin");
        assert!(store.snapshot().is_empty());
        std::fs::write(&path, "not json").expect("corrupt");
        assert!(load_site_permissions(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            origin_from_url("https://a.test:8443/x?y#z"),
            "https://a.test:8443"
        );
        assert_eq!(origin_from_url("not a url"), "unknown");
        assert_eq!(
            permission_key_for_kind("camera"),
            Some(("media", Some(vec!["video".to_owned()])))
        );
        assert_eq!(permission_key_for_kind("other"), None);
        assert!(is_device_check_permission("usb"));
    }

    #[test]
    fn recent_visits_dedupe_limit_and_workspace_filter() {
        let mut visits = BrowserRecentVisits::default();
        visits.record(
            "https://a.test/",
            "w1",
            Some("A".to_owned()),
            None,
            Some(10),
        );
        visits.record(
            "https://b.test/",
            "w2",
            Some("B".to_owned()),
            None,
            Some(20),
        );
        visits.record(
            "https://a.test/",
            "w1",
            None,
            Some("ico".to_owned()),
            Some(30),
        );
        assert_eq!(visits.visits.len(), 2);
        assert_eq!(visits.visits[0].url, "https://a.test/");
        assert_eq!(visits.visits[0].title.as_deref(), Some("A"));
        assert_eq!(visits.visits[0].favicon_url.as_deref(), Some("ico"));
        assert_eq!(visits.visits[0].visited_at, 30);
        assert_eq!(visits.for_workspace("w2").len(), 1);
        visits.record("javascript:alert(1)", "w1", None, None, None);
        assert_eq!(visits.visits.len(), 2);
        for index in 0..25 {
            visits.record(
                &format!("https://site{index}.test/"),
                "w1",
                None,
                None,
                Some(index),
            );
        }
        assert_eq!(visits.visits.len(), BROWSER_RECENT_VISITS_LIMIT);
        // 上限截断只保留最近 20 条，早期 w2 记录被淘汰。
        assert_eq!(visits.for_workspace("w2").len(), 0);
        visits.remove("https://site24.test/");
        assert!(
            visits
                .visits
                .iter()
                .all(|visit| visit.url != "https://site24.test/")
        );
    }

    #[test]
    fn builds_safe_export_names_and_flags_executables() {
        assert_eq!(
            build_browser_export_file_name(
                "  Hello: World?  ",
                "https://a.test/x",
                BrowserExportFormat::Png
            ),
            "Hello World.png"
        );
        assert_eq!(
            build_browser_export_file_name("", "https://a.test/x", BrowserExportFormat::Pdf),
            "a.test.pdf"
        );
        assert_eq!(
            build_browser_export_file_name("...", "about:blank", BrowserExportFormat::Png),
            "page.png"
        );
        assert_eq!(
            element_capture_file_name("Card", "https://a.test"),
            "Card-element.png"
        );
        assert!(is_executable_file_name(Path::new(if cfg!(windows) {
            "x.exe"
        } else if cfg!(target_os = "macos") {
            "x.command"
        } else {
            "x.sh"
        })));
        assert!(!is_executable_file_name(Path::new("readme.txt")));
        assert!(is_certificate_browser_load_error_code(Some(-202)));
        assert!(!is_certificate_browser_load_error_code(Some(-105)));
        assert!(is_recoverable_browser_guest_exit_reason("crashed"));
        assert!(!is_recoverable_browser_guest_exit_reason("launch-failed"));
        let sig = "a".repeat(64);
        assert_eq!(
            canonical_browser_location(&format!("http://nibi-html.{sig}/abc/index.html?x=1#h")),
            format!("nibi-html://{sig}/abc/index.html?x=1#h")
        );
        assert_eq!(
            canonical_browser_location("https://example.com/x"),
            "https://example.com/x"
        );
        assert_eq!(
            normalize_element_capture_clip(10.0, 20.0, 100.0, 50.0, 300.0, 200.0),
            Ok((10.0, 20.0, 100.0, 50.0))
        );
        assert_eq!(
            normalize_element_capture_clip(-5.0, 190.0, 100.0, 50.0, 300.0, 200.0),
            Ok((0.0, 190.0, 95.0, 10.0))
        );
        assert_eq!(
            normalize_element_capture_clip(400.0, 0.0, 50.0, 50.0, 300.0, 200.0),
            Err("empty")
        );
        assert_eq!(
            normalize_element_capture_clip(0.0, 0.0, 20_000.0, 20_000.0, 30_000.0, 30_000.0),
            Err("capture_too_large")
        );
        let b64 = base64::engine::general_purpose::STANDARD.encode(b"hello");
        let json = json!({"data": b64}).to_string();
        assert_eq!(
            decode_cdp_base64_payload(&json, 10).as_deref(),
            Ok(&b"hello"[..])
        );
        assert_eq!(decode_cdp_base64_payload(&json, 4), Err("export_too_large"));
    }
}
