//! Computer Use（CUA）Host 侧契约与引擎（W2-09 / AC-P1-15）。
//!
//! 本模块不直接驱动操作系统输入，而是把旧桌面 Host/Main 中与 CUA 相关的**协议与状态机**
//! 完整移植到 Rust，供 GPUI 壳在运行时消费：
//! - Helper broker 协议（NDJSON over named pipe / Unix socket）与稳定端点推导；
//! - `computer-use/operation-event` 操作回合追踪器（与旧 `cuaOperationTurnTracker` 对齐）；
//! - 操作横幅 / 光标浮层 / 光标旁说明的聚合状态与自动隐藏时限；
//! - macOS 权限状态、`v4/cua/permission-observation` 解析与权限 onboarding 会话状态机；
//! - PiP 会话焦点路由（`cua-pip-focus-changed`）；
//! - Windows CUA runtime 解析（dev root / packaged manifest 校验）与 Helper 配方/握手；
//! - 后台输入交付模式、`CUA_DISPATCH_AMBIGUOUS` 回执与子代理 CUA 边界；
//! - 内核 spawn 环境（`NIBI_HOST_NODE_REPL` / `NIBI_NODE_EXEC_PATH` / `NIBI_CUA_*`）。
//!
//! 边界：GPUI 壳不打包 macOS 签名 Helper `.app`，也不创建独立顶层透明窗口；操作横幅与
//! 光标提示以主窗口内浮层呈现（见 `docs/desktop/gpui-cua-preinstalled-tools.md`）。

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

#[path = "cua_native_broker.rs"]
pub mod native_broker;

pub const PLUGIN_ID: &str = "computer-use@nibi-official";
pub const PRODUCT_HELPER_ENV: &str = "NIBI_CUA_PRODUCT_HELPER";
pub const DEV_MODE_ENV: &str = "NIBI_CUA_DEV_MODE";
pub const BROKER_SOCKET_ENV: &str = "NIBI_CUA_PERMISSION_BROKER_SOCKET";
pub const PLUGIN_AUTHORITY_ENV: &str = "NIBI_CUA_PLUGIN_AUTHORITY";
pub const NATIVE_RUST_BROKER_ENV: &str = "NIBI_CUA_NATIVE_RUST_BROKER";
pub const WIN_HELPER_RECIPE_ENV: &str = "NIBI_CUA_WIN_HELPER_RECIPE";
pub const BROKER_UNAVAILABLE_ENV: &str = "NIBI_CUA_PERMISSION_BROKER_UNAVAILABLE";
pub const BROKER_REFRESH_MARKER_ENV: &str = "NIBI_CUA_PERMISSION_BROKER_REFRESH_MARKER";
pub const DEV_ROOT_ENV: &str = "NIBI_CUA_DEV_ROOT";
pub const HOST_NODE_REPL_ENV: &str = "NIBI_HOST_NODE_REPL";
pub const HOST_RUST_MCP_ENV: &str = "NIBI_HOST_RUST_MCP";
pub const RUST_MCP_EXEC_PATH_ENV: &str = "NIBI_RUST_MCP_EXEC_PATH";
pub const NODE_EXEC_PATH_ENV: &str = "NIBI_NODE_EXEC_PATH";
pub const NODE_FALLBACK_EXEC_PATH_ENV: &str = "NIBI_NODE_FALLBACK_EXEC_PATH";
pub const STORAGE_DIR_ENV: &str = "NIBI_STORAGE_DIR";
pub const HOST_BROWSER_BROKER_ENV: &str = "NIBI_HOST_BROWSER_BROKER";
pub const IN_PROCESS_BROKER_SOCKET: &str = "in-process";
pub const MINIMUM_MACOS_VERSION: &str = "12.0";
pub const MINIMUM_DARWIN_MAJOR: u32 = 21;
pub const AUTO_HIDE_MS: u64 = 30_000;
pub const ACTIVITY_AUTO_HIDE_MS: u64 = 5_000;
pub const HIDE_ANIMATION_MS: u64 = 120;
pub const CURSOR_FADE_MS: u64 = 160;
pub const OVERLAY_IDLE_DESTROY_MS: u64 = 45_000;
pub const CURSOR_OVERLAY_SIZE: f64 = 56.0;
pub const CURSOR_LABEL_WIDTH: f64 = 300.0;
pub const CURSOR_LABEL_HEIGHT: f64 = 36.0;
pub const CURSOR_LABEL_GAP: f64 = 18.0;
pub const WINDOWS_DEV_HELPER_PROTOCOL: &str = "nibi-cua-windows-dev/v1";
pub const TRANSPORT_READY_TIMEOUT_MS: u64 = 15_000;
pub const READY_TIMEOUT_MS: u64 = 45_000;
pub const HOST_STARTUP_TIMEOUT_MS: u64 = 30_000;
pub const HOST_SHUTDOWN_TIMEOUT_MS: u64 = 1_000;
pub const SUBAGENT_ERROR_CODE: &str = "SUBAGENT_COMPUTER_USE_UNAVAILABLE";
pub const SUBAGENT_ERROR_MESSAGE: &str = "Computer Use is not available in subagent";
pub const SUBAGENT_RUNTIME_CODE: &str = "SUBAGENT_NOT_ALLOWED";

pub const MACOS_ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
pub const MACOS_SCREEN_RECORDING_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

pub const BROKER_METHODS: &[&str] = &[
    "list_apps",
    "list_windows",
    "get_app_state",
    "left_click",
    "left_click_drag",
    "scroll",
    "type",
    "set_value",
    "select_text",
    "key",
    "paste",
    "perform_action",
    "request_access",
    "stop_computer_control",
    "permission_status",
    "helper_health",
    "helper_activity",
    "release_input_lease",
    "launch_app",
];

const READ_ONLY_METHODS: &[&str] = &[
    "request_access",
    "permission_status",
    "helper_health",
    "helper_activity",
    "release_input_lease",
];

const CUA_KERNEL_ENV_KEYS: &[&str] = &[
    "NIBI_CUA_PERMISSION_BROKER_SOCKET",
    "NIBI_CUA_PLUGIN_AUTHORITY",
    "NIBI_CUA_NATIVE_RUST_BROKER",
    "NIBI_CUA_PERMISSION_BROKER_REFRESH_MARKER",
    "NIBI_CUA_PERMISSION_BROKER_UNAVAILABLE",
    "NIBI_CUA_WIN_HELPER_RECIPE",
    "NIBI_CUA_DEV_ROOT",
    "NIBI_CUA_ENGINE_MODULE",
    "NIBI_CUA_HELPER_ADDON",
    "NIBI_CUA_BUNDLED_HELPER_APP_PATH",
    "NIBI_CUA_HELPER_VERSION",
    "NIBI_CUA_HELPER_INSTALL_VARIANT",
    "NIBI_CUA_HELPER_ALLOW_UNSIGNED_LOCAL",
    "NIBI_HOST_NODE_REPL",
    "NIBI_HOST_RUST_MCP",
    "NIBI_RUST_MCP_EXEC_PATH",
    "NIBI_NODE_EXEC_PATH",
    "NIBI_HOST_BROWSER_BROKER",
];

fn lookup_env<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .find(|(key, _)| key == name)
        .or_else(|| env.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

fn unique_token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{counter}-{nanos:x}", std::process::id())
}

pub fn is_cua_dev_mode_requested(value: Option<&str>) -> bool {
    matches!(
        value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "on")
    )
}

pub fn is_cua_internal_feature_enabled(
    product_helper_value: Option<&str>,
    dev_mode_value: Option<&str>,
) -> bool {
    if is_cua_dev_mode_requested(dev_mode_value) {
        return true;
    }
    !matches!(
        product_helper_value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("0" | "false" | "off")
    )
}

/// 旧桌面 `isCuaEnabledForContext`：内部开关开着或官方插件在工作区启用。
pub fn is_cua_enabled_for_workspace(env: &[(String, String)], plugin_enabled: bool) -> bool {
    is_cua_internal_feature_enabled(
        lookup_env(env, PRODUCT_HELPER_ENV),
        lookup_env(env, DEV_MODE_ENV),
    ) || plugin_enabled
}

/// 输入框电脑操控入口的四层可见性门：设置隐藏、平台能力、OS 地板与插件启用。
pub fn composer_entry_visible_for(
    hidden_by_settings: bool,
    os_support: &CuaOsSupport,
    platform: &str,
    plugin_enabled: bool,
) -> bool {
    !hidden_by_settings
        && matches!(os_support, CuaOsSupport::Supported)
        && matches!(platform, "win32" | "darwin")
        && plugin_enabled
}

// ── OS 支持与端点 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CuaOsSupport {
    NotApplicable,
    Supported,
    MacosBelowMinimum {
        minimum_macos: &'static str,
        current_macos: String,
    },
}

impl CuaOsSupport {
    pub fn to_json(&self) -> Value {
        match self {
            Self::NotApplicable => json!({"kind": "not-applicable"}),
            Self::Supported => json!({"kind": "supported"}),
            Self::MacosBelowMinimum {
                minimum_macos,
                current_macos,
            } => json!({
                "kind": "macos-below-minimum",
                "minimumMacOs": minimum_macos,
                "currentMacOs": current_macos,
            }),
        }
    }

    pub fn is_below_minimum(&self) -> bool {
        matches!(self, Self::MacosBelowMinimum { .. })
    }
}

pub fn darwin_major_to_macos_major(major: u32) -> i64 {
    i64::from(major) - 9
}

pub fn resolve_cua_os_support(platform: &str, darwin_release: &str) -> CuaOsSupport {
    if platform != "darwin" {
        return CuaOsSupport::NotApplicable;
    }
    let major_text = darwin_release.split('.').next().unwrap_or_default();
    let Ok(major) = major_text.trim().parse::<u32>() else {
        return CuaOsSupport::Supported;
    };
    if major < MINIMUM_DARWIN_MAJOR {
        return CuaOsSupport::MacosBelowMinimum {
            minimum_macos: MINIMUM_MACOS_VERSION,
            current_macos: darwin_major_to_macos_major(major).to_string(),
        };
    }
    CuaOsSupport::Supported
}

fn trim_trailing_separators(value: &str) -> &str {
    value.trim_end_matches(['/', '\\'])
}

pub fn storage_root_fingerprint_suffix(storage_root: Option<&str>) -> String {
    let Some(raw) = storage_root
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return "default".to_owned();
    };
    let normalized = trim_trailing_separators(raw)
        .replace('\\', "/")
        .to_ascii_lowercase();
    if normalized.is_empty() {
        return "default".to_owned();
    }
    let digest = crate::preinstalled_tools::sha256_hex(normalized.as_bytes());
    digest.chars().take(8).collect()
}

/// 稳定 broker 端点：显式 env 优先；否则按数据根指纹命名（Windows named pipe / Unix socket）。
pub fn resolve_stable_broker_socket_path(
    explicit: Option<&str>,
    storage_root: Option<&str>,
    platform: &str,
    temp_dir: &Path,
    uid: u32,
) -> String {
    if let Some(explicit) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return explicit.to_owned();
    }
    let suffix = storage_root_fingerprint_suffix(storage_root);
    if platform == "win32" {
        format!(r"\\.\pipe\nibi-cua-helper-{suffix}")
    } else {
        temp_dir
            .join(format!("nibi-cua-{uid}"))
            .join(format!("helper-{suffix}.sock"))
            .to_string_lossy()
            .into_owned()
    }
}

pub fn resolve_stable_broker_socket_from_env(
    env: &[(String, String)],
    storage_root: Option<&str>,
    platform: &str,
    temp_dir: &Path,
    uid: u32,
) -> String {
    resolve_stable_broker_socket_path(
        lookup_env(env, BROKER_SOCKET_ENV),
        storage_root,
        platform,
        temp_dir,
        uid,
    )
}

pub fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

// ── Helper 活动快照与展示 ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct CuaActivityEvent {
    pub active: bool,
    pub session_id: Option<String>,
    pub action: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub summary: Option<String>,
    pub native_cursor: bool,
    pub at: u64,
}

impl CuaActivityEvent {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "active": self.active,
            "sessionId": self.session_id,
            "action": self.action,
            "nativeCursor": self.native_cursor,
            "at": self.at,
        });
        if let Some(x) = self.x {
            value["x"] = json!(x);
        }
        if let Some(y) = self.y {
            value["y"] = json!(y);
        }
        if let Some(summary) = &self.summary {
            value["summary"] = json!(summary);
        }
        value
    }
}

pub fn activity_event_from_snapshot(snapshot: Option<&Value>, now: u64) -> CuaActivityEvent {
    let active = snapshot
        .and_then(|value| value.get("active"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let native_cursor = snapshot
        .and_then(|value| value.get("native_cursor"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let summary = snapshot
        .and_then(|value| value.get("summary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let session_id = snapshot
        .and_then(|value| value.get("session_id"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let action = snapshot
        .and_then(|value| value.get("action"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| if active { "input" } else { "idle" }.to_owned());
    let x = snapshot
        .and_then(|value| value.get("x"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite());
    let y = snapshot
        .and_then(|value| value.get("y"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite());
    let at = snapshot
        .and_then(|value| value.get("at"))
        .and_then(Value::as_u64)
        .unwrap_or(now);
    CuaActivityEvent {
        active,
        session_id,
        action,
        x,
        y,
        summary,
        native_cursor,
        at,
    }
}

pub fn activity_dedupe_key(event: &CuaActivityEvent) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}",
        if event.active { "1" } else { "0" },
        event.action,
        event.summary.as_deref().unwrap_or(""),
        event.x.map(|x| x.to_string()).unwrap_or_default(),
        event.y.map(|y| y.to_string()).unwrap_or_default(),
        if event.native_cursor { "1" } else { "0" },
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub fn cursor_window_bounds(point: (f64, f64), work_area: OverlayRect) -> OverlayRect {
    let half = CURSOR_OVERLAY_SIZE / 2.0;
    let min_x = work_area.x + half;
    let max_x = work_area.x + work_area.width - half;
    let min_y = work_area.y + half;
    let max_y = work_area.y + work_area.height - half;
    let center_x = if max_x >= min_x {
        point.0.clamp(min_x, max_x)
    } else {
        work_area.x + work_area.width / 2.0
    };
    let center_y = if max_y >= min_y {
        point.1.clamp(min_y, max_y)
    } else {
        work_area.y + work_area.height / 2.0
    };
    OverlayRect {
        x: (center_x - half).round(),
        y: (center_y - half).round(),
        width: CURSOR_OVERLAY_SIZE,
        height: CURSOR_OVERLAY_SIZE,
    }
}

pub fn cursor_label_bounds(point: (f64, f64), work_area: OverlayRect) -> OverlayRect {
    let min_x = work_area.x;
    let max_x = work_area.x + work_area.width - CURSOR_LABEL_WIDTH;
    let min_y = work_area.y;
    let max_y = work_area.y + work_area.height - CURSOR_LABEL_HEIGHT;
    let x = if max_x >= min_x {
        (point.0 + CURSOR_LABEL_GAP).clamp(min_x, max_x)
    } else {
        work_area.x
    };
    let y = if max_y >= min_y {
        (point.1 + CURSOR_LABEL_GAP).clamp(min_y, max_y)
    } else {
        work_area.y
    };
    OverlayRect {
        x: x.round(),
        y: y.round(),
        width: CURSOR_LABEL_WIDTH,
        height: CURSOR_LABEL_HEIGHT,
    }
}

pub fn banner_text(locale: crate::i18n::Locale) -> &'static str {
    crate::i18n::t(locale, "cua.banner.text")
}

pub fn indicator_banner_rect(work_area: OverlayRect, width: f64, height: f64) -> OverlayRect {
    let x = work_area.x + (work_area.width - width) / 2.0;
    let y = work_area.y + 12.0 - 6.0;
    OverlayRect {
        x: x.round(),
        y: y.round(),
        width,
        height,
    }
}

// ── 操作回合追踪（computer-use/operation-event） ───────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaWorkspaceTarget {
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
}

impl CuaWorkspaceTarget {
    pub fn key(&self) -> String {
        self.workspace_identity
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&self.workspace_path)
            .to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaOperationState {
    pub active: bool,
    pub session_id: String,
    pub turn_id: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
}

impl CuaOperationState {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "active": self.active,
            "sessionId": self.session_id,
            "turnId": self.turn_id,
            "workspacePath": self.workspace_path,
        });
        if let Some(identity) = &self.workspace_identity {
            value["workspaceIdentity"] = json!(identity);
        }
        value
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuaPipEventKind {
    TurnStarted,
    TurnEnded,
    SessionClosed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaPipEvent {
    pub kind: CuaPipEventKind,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub sequence_number: u64,
    pub event_id: String,
    pub outcome: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaOperationBatch {
    pub states: Vec<CuaOperationState>,
    pub pip_events: Vec<CuaPipEvent>,
    pub active_count: usize,
    pub became_active: bool,
    pub became_idle: bool,
}

#[derive(Debug, Clone)]
struct ActiveOperationTurn {
    state: CuaOperationState,
    workspace_key: String,
    session_key: String,
}

const MAX_RETIRED_TURN_KEYS: usize = 2_048;
const MAX_SEEN_EVENT_IDS: usize = 8_192;

#[derive(Debug, Default)]
pub struct CuaOperationTracker {
    current_turn_by_session: HashMap<String, String>,
    last_seq_by_session: HashMap<String, u64>,
    scheduled_calls: BTreeSet<String>,
    active_turns: HashMap<String, ActiveOperationTurn>,
    retired_turn_keys: BTreeSet<String>,
    retired_order: VecDeque<String>,
    seen_event_ids: BTreeSet<String>,
    seen_event_order: VecDeque<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedOperationEvent {
    event_id: String,
    sequence_number: u64,
    session_id: String,
    kind: String,
    turn_id: Option<String>,
    tool_call_id: Option<String>,
    computer_use: bool,
}

fn parse_operation_event(event: &Value) -> Option<ParsedOperationEvent> {
    let object = event.as_object()?;
    let event_id = object
        .get("eventId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())?
        .to_owned();
    let sequence_number = object
        .get("sequenceNumber")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let session_id = object
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())?
        .to_owned();
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())?
        .to_owned();
    let turn_id = object
        .get("turnId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let tool_call_id = object
        .get("toolCallId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let computer_use = object
        .get("computerUse")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(ParsedOperationEvent {
        event_id,
        sequence_number,
        session_id,
        kind,
        turn_id,
        tool_call_id,
        computer_use,
    })
}

impl CuaOperationTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_active_turn(&self) -> bool {
        !self.active_turns.is_empty()
    }

    pub fn active_turn_count(&self) -> usize {
        self.active_turns.len()
    }

    fn remember_seen(&mut self, key: String) -> bool {
        if !self.seen_event_ids.insert(key.clone()) {
            return false;
        }
        self.seen_event_order.push_back(key);
        while self.seen_event_order.len() > MAX_SEEN_EVENT_IDS {
            if let Some(removed) = self.seen_event_order.pop_front() {
                self.seen_event_ids.remove(&removed);
            }
        }
        true
    }

    fn retire_turn(&mut self, turn_key: &str) {
        if !self.retired_turn_keys.insert(turn_key.to_owned()) {
            return;
        }
        self.retired_order.push_back(turn_key.to_owned());
        while self.retired_order.len() > MAX_RETIRED_TURN_KEYS {
            if let Some(removed) = self.retired_order.pop_front() {
                self.retired_turn_keys.remove(&removed);
            }
        }
    }

    fn clear_turn(&mut self, turn_key: &str, states: &mut Vec<CuaOperationState>) {
        if let Some(record) = self.active_turns.remove(turn_key) {
            let mut state = record.state;
            state.active = false;
            states.push(state);
        }
        let prefix = format!("{turn_key}\0");
        self.scheduled_calls.retain(|key| !key.starts_with(&prefix));
    }

    fn clear_session(&mut self, session_key: &str, states: &mut Vec<CuaOperationState>) {
        let keys = self
            .active_turns
            .iter()
            .filter(|(_, record)| record.session_key == session_key)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in keys {
            self.clear_turn(&key, states);
        }
        let prefix = format!("{session_key}\0");
        self.scheduled_calls.retain(|key| !key.starts_with(&prefix));
    }

    pub fn accept(&mut self, workspace: &CuaWorkspaceTarget, event: &Value) -> CuaOperationBatch {
        let mut batch = CuaOperationBatch {
            states: Vec::new(),
            pip_events: Vec::new(),
            active_count: self.active_turns.len(),
            became_active: false,
            became_idle: false,
        };
        let Some(event) = parse_operation_event(event) else {
            return batch;
        };
        let workspace_key = workspace.key();
        let session_key = format!("{workspace_key}\0{}", event.session_id);
        let event_key = format!("{workspace_key}\0{}", event.event_id);
        if !self.remember_seen(event_key) {
            return batch;
        }
        let last_seq = self
            .last_seq_by_session
            .get(&session_key)
            .copied()
            .unwrap_or(0);
        if event.kind != "session-closed" && event.sequence_number < last_seq {
            return batch;
        }
        if event.kind != "session-closed" {
            self.last_seq_by_session
                .insert(session_key.clone(), last_seq.max(event.sequence_number));
        }
        let active_before = self.active_turns.len();
        match event.kind.as_str() {
            "turn-started" => {
                let Some(turn_id) = event.turn_id.clone() else {
                    return batch;
                };
                let next_turn_key = format!("{session_key}\0{turn_id}");
                if self.retired_turn_keys.contains(&next_turn_key) {
                    return batch;
                }
                batch.pip_events.push(CuaPipEvent {
                    kind: CuaPipEventKind::TurnStarted,
                    session_id: event.session_id.clone(),
                    turn_id: Some(turn_id.clone()),
                    sequence_number: event.sequence_number,
                    event_id: event.event_id.clone(),
                    outcome: None,
                });
                if let Some(previous) = self.current_turn_by_session.get(&session_key).cloned()
                    && previous != turn_id
                {
                    self.retire_turn(&format!("{session_key}\0{previous}"));
                    self.clear_session(&session_key, &mut batch.states);
                }
                self.current_turn_by_session.insert(session_key, turn_id);
            }
            "session-closed" => {
                batch.pip_events.push(CuaPipEvent {
                    kind: CuaPipEventKind::SessionClosed,
                    session_id: event.session_id.clone(),
                    turn_id: None,
                    sequence_number: event.sequence_number,
                    event_id: event.event_id.clone(),
                    outcome: None,
                });
                if let Some(current) = self.current_turn_by_session.remove(&session_key) {
                    self.retire_turn(&format!("{session_key}\0{current}"));
                }
                self.clear_session(&session_key, &mut batch.states);
            }
            "turn-completed" | "turn-failed" => {
                let Some(turn_id) = event.turn_id.clone() else {
                    return batch;
                };
                batch.pip_events.push(CuaPipEvent {
                    kind: CuaPipEventKind::TurnEnded,
                    session_id: event.session_id.clone(),
                    turn_id: Some(turn_id.clone()),
                    sequence_number: event.sequence_number,
                    event_id: event.event_id.clone(),
                    outcome: Some(if event.kind == "turn-completed" {
                        "completed"
                    } else {
                        "failed"
                    }),
                });
                let turn_key = format!("{session_key}\0{turn_id}");
                self.retire_turn(&turn_key);
                self.clear_turn(&turn_key, &mut batch.states);
                if self.current_turn_by_session.get(&session_key) == Some(&turn_id) {
                    self.current_turn_by_session.remove(&session_key);
                }
            }
            "tool-scheduled" | "tool-started" => {
                let Some(tool_call_id) = event.tool_call_id.clone() else {
                    return batch;
                };
                let current_turn_id = self.current_turn_by_session.get(&session_key).cloned();
                let Some(turn_id) = event.turn_id.clone().or(current_turn_id.clone()) else {
                    return batch;
                };
                if let Some(current) = current_turn_id.as_deref()
                    && current != turn_id
                {
                    return batch;
                }
                if current_turn_id.is_none() {
                    self.current_turn_by_session
                        .insert(session_key.clone(), turn_id.clone());
                }
                let turn_key = format!("{session_key}\0{turn_id}");
                if self.retired_turn_keys.contains(&turn_key) {
                    return batch;
                }
                let tool_key = format!("{turn_key}\0{tool_call_id}");
                if event.kind == "tool-scheduled" {
                    if event.computer_use {
                        self.scheduled_calls.insert(tool_key);
                    }
                    return batch;
                }
                if !self.scheduled_calls.remove(&tool_key) {
                    return batch;
                }
                if let Some(record) = self.active_turns.get(&turn_key) {
                    let mut state = record.state.clone();
                    state.active = true;
                    batch.states.push(state);
                } else {
                    let state = CuaOperationState {
                        active: true,
                        session_id: event.session_id.clone(),
                        turn_id: turn_id.clone(),
                        workspace_path: workspace.workspace_path.clone(),
                        workspace_identity: workspace.workspace_identity.clone(),
                    };
                    self.active_turns.insert(
                        turn_key.clone(),
                        ActiveOperationTurn {
                            state: state.clone(),
                            workspace_key: workspace_key.clone(),
                            session_key: session_key.clone(),
                        },
                    );
                    batch.states.push(state);
                }
            }
            _ => {}
        }
        batch.active_count = self.active_turns.len();
        batch.became_active = active_before == 0 && batch.active_count > 0;
        batch.became_idle = active_before > 0 && batch.active_count == 0;
        batch
    }

    pub fn clear_workspace(&mut self, workspace_key: &str) {
        let mut states = Vec::new();
        let keys = self
            .active_turns
            .iter()
            .filter(|(_, record)| record.workspace_key == workspace_key)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in keys {
            self.clear_turn(&key, &mut states);
        }
        let prefix = format!("{workspace_key}\0");
        self.current_turn_by_session
            .retain(|key, _| !key.starts_with(&prefix));
        self.last_seq_by_session
            .retain(|key, _| !key.starts_with(&prefix));
        self.scheduled_calls.retain(|key| !key.starts_with(&prefix));
        self.retired_turn_keys
            .retain(|key| !key.starts_with(&prefix));
        self.retired_order.retain(|key| !key.starts_with(&prefix));
        self.seen_event_ids.retain(|key| !key.starts_with(&prefix));
        self.seen_event_order
            .retain(|key| !key.starts_with(&prefix));
    }

    pub fn clear_all(&mut self) {
        self.current_turn_by_session.clear();
        self.last_seq_by_session.clear();
        self.scheduled_calls.clear();
        self.active_turns.clear();
        self.retired_turn_keys.clear();
        self.retired_order.clear();
        self.seen_event_ids.clear();
        self.seen_event_order.clear();
    }
}

// ── 操作横幅 / 光标 / 说明聚合状态 ─────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CuaIndicatorSnapshot {
    pub banner_visible: bool,
    pub cursor: Option<(f64, f64)>,
    pub cursor_label: Option<(f64, f64, String)>,
    pub active_turns: usize,
    pub active_activities: usize,
}

#[derive(Debug, Default)]
pub struct CuaIndicatorState {
    source_keys: HashMap<String, BTreeMap<String, u64>>,
    activity: Option<(String, CuaActivityEvent, u64)>,
}

fn activity_key_for(session_id: Option<&str>) -> String {
    format!("\0activity\0{}", session_id.unwrap_or(""))
}

impl CuaIndicatorState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle_operation_state(&mut self, source: &str, now: u64, state: &CuaOperationState) {
        let keys = self.source_keys.entry(source.to_owned()).or_default();
        let key = format!(
            "{}\0{}\0{}",
            state
                .workspace_identity
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(&state.workspace_path),
            state.session_id,
            state.turn_id
        );
        if state.active {
            keys.insert(key, now.saturating_add(AUTO_HIDE_MS));
        } else {
            keys.remove(&key);
        }
        if keys.is_empty() {
            self.source_keys.remove(source);
        }
    }

    pub fn handle_activity(&mut self, now: u64, event: CuaActivityEvent) {
        let key = activity_key_for(event.session_id.as_deref());
        if !event.active {
            if self
                .activity
                .as_ref()
                .is_some_and(|(current_key, _, _)| current_key == &key)
            {
                self.activity = None;
            }
            return;
        }
        let deadline = now.saturating_add(ACTIVITY_AUTO_HIDE_MS);
        self.activity = Some((key, event, deadline));
    }

    pub fn clear_source(&mut self, source: &str) {
        self.source_keys.remove(source);
    }

    pub fn clear_all(&mut self) {
        self.source_keys.clear();
        self.activity = None;
    }

    pub fn tick(&mut self, now: u64) {
        self.source_keys.retain(|_, keys| {
            keys.retain(|_, deadline| *deadline > now);
            !keys.is_empty()
        });
        if self
            .activity
            .as_ref()
            .is_some_and(|(_, _, deadline)| *deadline <= now)
        {
            self.activity = None;
        }
    }

    pub fn banner_visible(&self, now: u64) -> bool {
        let turns_active = self
            .source_keys
            .values()
            .any(|keys| keys.values().any(|deadline| *deadline > now));
        let activity_active = self
            .activity
            .as_ref()
            .is_some_and(|(_, _, deadline)| *deadline > now);
        turns_active || activity_active
    }

    pub fn snapshot(&self, now: u64) -> CuaIndicatorSnapshot {
        let active_turns: usize = self.source_keys.values().map(BTreeMap::len).sum();
        let active_activity = self
            .activity
            .as_ref()
            .filter(|(_, _, deadline)| *deadline > now)
            .map(|(_, event, _)| event);
        let cursor = active_activity
            .filter(|event| !event.native_cursor)
            .and_then(|event| match (event.x, event.y) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
            });
        let cursor_label = active_activity
            .filter(|event| event.native_cursor)
            .and_then(|event| match (event.x, event.y, event.summary.as_deref()) {
                (Some(x), Some(y), Some(summary)) if !summary.trim().is_empty() => {
                    Some((x, y, summary.to_owned()))
                }
                _ => None,
            });
        CuaIndicatorSnapshot {
            banner_visible: self.banner_visible(now),
            cursor,
            cursor_label,
            active_turns,
            active_activities: usize::from(active_activity.is_some()),
        }
    }
}

// ── macOS 权限状态与 onboarding ────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CuaPermissionKind {
    Accessibility,
    ScreenRecording,
}

impl CuaPermissionKind {
    pub const STAGE_ORDER: [Self; 2] = [Self::Accessibility, Self::ScreenRecording];

    pub fn key(self) -> &'static str {
        match self {
            Self::Accessibility => "accessibility",
            Self::ScreenRecording => "screen_recording",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "accessibility" => Some(Self::Accessibility),
            "screen_recording" => Some(Self::ScreenRecording),
            _ => None,
        }
    }

    pub fn settings_url(self) -> &'static str {
        match self {
            Self::Accessibility => MACOS_ACCESSIBILITY_SETTINGS_URL,
            Self::ScreenRecording => MACOS_SCREEN_RECORDING_SETTINGS_URL,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Accessibility => "cua.permission.accessibility",
            Self::ScreenRecording => "cua.permission.screen_recording",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuaPermissionState {
    Granted,
    Stale,
    Denied,
    Unknown,
}

impl CuaPermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Stale => "stale",
            Self::Denied => "denied",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "granted" => Some(Self::Granted),
            "stale" => Some(Self::Stale),
            "denied" => Some(Self::Denied),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaPermissionStatus {
    pub grant_owner: String,
    pub accessibility: CuaPermissionState,
    pub screen_recording: CuaPermissionState,
}

impl CuaPermissionStatus {
    pub fn to_json(&self) -> Value {
        json!({
            "grantOwner": self.grant_owner,
            "accessibility": self.accessibility.as_str(),
            "screenRecording": self.screen_recording.as_str(),
        })
    }
}

pub fn parse_broker_permission_status(value: &Value) -> Result<CuaPermissionStatus, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "permission_status 结果必须是对象".to_owned())?;
    let grant_owner = object
        .get("grant_owner")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let accessibility = object
        .get("accessibility")
        .and_then(Value::as_str)
        .and_then(CuaPermissionState::parse)
        .ok_or_else(|| "permission_status 缺少合法 accessibility".to_owned())?;
    let screen_recording = object
        .get("screen_recording")
        .and_then(Value::as_str)
        .and_then(CuaPermissionState::parse)
        .ok_or_else(|| "permission_status 缺少合法 screen_recording".to_owned())?;
    Ok(CuaPermissionStatus {
        grant_owner,
        accessibility,
        screen_recording,
    })
}

pub fn required_permissions_for_status(status: &CuaPermissionStatus) -> Vec<CuaPermissionKind> {
    let mut required = Vec::new();
    if matches!(
        status.accessibility,
        CuaPermissionState::Denied | CuaPermissionState::Stale
    ) {
        required.push(CuaPermissionKind::Accessibility);
    }
    if status.screen_recording == CuaPermissionState::Denied {
        required.push(CuaPermissionKind::ScreenRecording);
    }
    required
}

pub fn normalize_required_permissions(
    initial: Option<CuaPermissionKind>,
    required: Option<&[CuaPermissionKind]>,
) -> Vec<CuaPermissionKind> {
    let requested: BTreeSet<CuaPermissionKind> = match required {
        Some(items) if !items.is_empty() => items.iter().copied().collect(),
        _ => std::iter::once(initial.unwrap_or(CuaPermissionKind::Accessibility)).collect(),
    };
    CuaPermissionKind::STAGE_ORDER
        .into_iter()
        .filter(|kind| requested.contains(kind))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaRequestAccessStatus {
    pub grant_owner: String,
    pub accessibility: CuaPermissionState,
    pub screen_recording: CuaPermissionState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaPermissionObservation {
    pub event_id: String,
    pub event_seq: u64,
    pub occurred_at: u64,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub tool_call_id: String,
    pub status: CuaRequestAccessStatus,
}

impl CuaPermissionObservation {
    pub fn missing_permissions(&self) -> Vec<CuaPermissionKind> {
        let mut required = Vec::new();
        if matches!(
            self.status.accessibility,
            CuaPermissionState::Denied | CuaPermissionState::Stale
        ) {
            required.push(CuaPermissionKind::Accessibility);
        }
        if self.status.screen_recording == CuaPermissionState::Denied {
            required.push(CuaPermissionKind::ScreenRecording);
        }
        required
    }

    pub fn dedupe_key(&self, workspace_key: &str) -> String {
        let turn = self.turn_id.as_deref().unwrap_or(&self.event_id);
        format!(
            "{workspace_key}\0{}\0{turn}\0{}",
            self.session_id,
            self.missing_permissions()
                .iter()
                .map(|kind| kind.key())
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

pub fn parse_permission_observation(value: &Value) -> Result<CuaPermissionObservation, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "permission observation 必须是对象".to_owned())?;
    let allowed = [
        "schemaVersion",
        "eventId",
        "eventSeq",
        "occurredAt",
        "sessionId",
        "turnId",
        "toolCallId",
        "permissionStatus",
    ];
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("permission observation 含未知字段".to_owned());
    }
    if object.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err("permission observation schemaVersion 必须为 1".to_owned());
    }
    let text = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("permission observation 缺少 {key}"))
    };
    let event_id = text("eventId")?;
    let event_seq = object
        .get("eventSeq")
        .and_then(Value::as_u64)
        .ok_or_else(|| "permission observation 缺少 eventSeq".to_owned())?;
    let occurred_at = object
        .get("occurredAt")
        .and_then(Value::as_u64)
        .ok_or_else(|| "permission observation 缺少 occurredAt".to_owned())?;
    let session_id = text("sessionId")?;
    let tool_call_id = text("toolCallId")?;
    let turn_id = match object.get("turnId") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.clone()),
        Some(_) => return Err("permission observation turnId 不合法".to_owned()),
    };
    let status_value = object
        .get("permissionStatus")
        .and_then(Value::as_object)
        .ok_or_else(|| "permission observation 缺少 permissionStatus".to_owned())?;
    let status_allowed = [
        "schemaVersion",
        "platform",
        "grantOwner",
        "accessibility",
        "screenRecording",
    ];
    if status_value
        .keys()
        .any(|key| !status_allowed.contains(&key.as_str()))
    {
        return Err("permissionStatus 含未知字段".to_owned());
    }
    if status_value.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err("permissionStatus schemaVersion 必须为 1".to_owned());
    }
    if status_value.get("platform").and_then(Value::as_str) != Some("darwin") {
        return Err("permissionStatus platform 必须为 darwin".to_owned());
    }
    let grant_owner = status_value
        .get("grantOwner")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "permissionStatus 缺少 grantOwner".to_owned())?
        .to_owned();
    let accessibility = status_value
        .get("accessibility")
        .and_then(Value::as_str)
        .and_then(CuaPermissionState::parse)
        .filter(|state| {
            matches!(
                state,
                CuaPermissionState::Granted
                    | CuaPermissionState::Stale
                    | CuaPermissionState::Denied
            )
        })
        .ok_or_else(|| "permissionStatus accessibility 不合法".to_owned())?;
    let screen_recording = status_value
        .get("screenRecording")
        .and_then(Value::as_str)
        .and_then(CuaPermissionState::parse)
        .filter(|state| {
            matches!(
                state,
                CuaPermissionState::Granted
                    | CuaPermissionState::Denied
                    | CuaPermissionState::Unknown
            )
        })
        .ok_or_else(|| "permissionStatus screenRecording 不合法".to_owned())?;
    let observation = CuaPermissionObservation {
        event_id,
        event_seq,
        occurred_at,
        session_id,
        turn_id,
        tool_call_id,
        status: CuaRequestAccessStatus {
            grant_owner,
            accessibility,
            screen_recording,
        },
    };
    if observation.missing_permissions().is_empty() {
        return Err("permission observation 没有任何缺失权限".to_owned());
    }
    Ok(observation)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaPermissionOnboardingResult {
    pub success: bool,
    pub canceled: bool,
    pub session_id: Option<String>,
    pub returned_from_settings: bool,
    pub restart_helper_after_return: Option<bool>,
    pub error: Option<String>,
}

impl CuaPermissionOnboardingResult {
    fn failure(error: impl Into<String>) -> Self {
        Self {
            success: false,
            canceled: false,
            session_id: None,
            returned_from_settings: false,
            restart_helper_after_return: None,
            error: Some(error.into()),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "success": self.success,
            "canceled": self.canceled,
            "returnedFromSettings": self.returned_from_settings,
        });
        if let Some(session_id) = &self.session_id {
            value["sessionId"] = json!(session_id);
        }
        if let Some(restart) = self.restart_helper_after_return {
            value["restartHelperAfterReturn"] = json!(restart);
        }
        if let Some(error) = &self.error {
            value["error"] = json!(error);
        }
        value
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CuaOnboardingStep {
    OpenSettings {
        session_id: String,
        permission: CuaPermissionKind,
        url: &'static str,
    },
    Complete(CuaPermissionOnboardingResult),
}

#[derive(Debug)]
struct OnboardingSession {
    session_id: String,
    identity: String,
    stages: Vec<CuaPermissionKind>,
    returned: Vec<CuaPermissionKind>,
    current: Option<CuaPermissionKind>,
    participants: BTreeSet<String>,
    operations: HashMap<String, String>,
    finished: bool,
    results: HashMap<String, CuaPermissionOnboardingResult>,
}

#[derive(Debug, Default)]
pub struct CuaPermissionOnboardingManager {
    next_session: u64,
    sessions: HashMap<String, OnboardingSession>,
    operation_index: HashMap<String, String>,
    identity_index: HashMap<String, String>,
}

impl CuaPermissionOnboardingManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions.len()
    }

    fn next_stage(session: &OnboardingSession) -> Option<CuaPermissionKind> {
        session
            .stages
            .iter()
            .copied()
            .find(|stage| !session.returned.contains(stage))
    }

    fn cleanup_session(&mut self, session_id: &str) {
        if let Some(session) = self.sessions.remove(session_id) {
            if self.identity_index.get(&session.identity) == Some(&session_id.to_owned()) {
                self.identity_index.remove(&session.identity);
            }
            for (participant, operation_id) in session.operations {
                let key = format!("{participant}\0{operation_id}");
                if self.operation_index.get(&key) == Some(&session_id.to_owned()) {
                    self.operation_index.remove(&key);
                }
            }
        }
    }

    pub fn begin(
        &mut self,
        platform: &str,
        participant: &str,
        operation_id: Option<&str>,
        identity: &str,
        initial_permission: Option<CuaPermissionKind>,
        required_permissions: Option<&[CuaPermissionKind]>,
    ) -> CuaOnboardingStep {
        if platform != "darwin" {
            return CuaOnboardingStep::Complete(CuaPermissionOnboardingResult::failure(
                "NIBI Computer Use permissions are only available on macOS.",
            ));
        }
        let normalized_operation = operation_id
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .map(str::to_owned);
        if let Some(operation_id) = normalized_operation.as_deref() {
            let key = format!("{participant}\0{operation_id}");
            if let Some(existing_id) = self.operation_index.get(&key).cloned()
                && let Some(existing) = self.sessions.get(&existing_id)
            {
                let mut result = CuaPermissionOnboardingResult::failure(
                    "duplicate CUA permission onboarding operation id",
                );
                result.canceled = true;
                result.session_id = Some(existing.session_id.clone());
                return CuaOnboardingStep::Complete(result);
            }
        }
        let stages = normalize_required_permissions(initial_permission, required_permissions);

        if let Some(existing_id) = self.identity_index.get(identity).cloned()
            && let Some(session) = self.sessions.get_mut(&existing_id)
            && !session.finished
        {
            session.participants.insert(participant.to_owned());
            if let Some(operation_id) = normalized_operation {
                let key = format!("{participant}\0{operation_id}");
                self.operation_index.insert(key, existing_id.clone());
                if let Some(session) = self.sessions.get_mut(&existing_id) {
                    session
                        .operations
                        .insert(participant.to_owned(), operation_id);
                }
            }
            if let Some(session) = self.sessions.get_mut(&existing_id) {
                for stage in stages {
                    if !session.stages.contains(&stage) {
                        session.stages.push(stage);
                    }
                }
                session.stages.sort_by_key(|kind| {
                    CuaPermissionKind::STAGE_ORDER
                        .iter()
                        .position(|item| item == kind)
                });
                session.current = Self::next_stage(session);
            }
            let session = self
                .sessions
                .get(&existing_id)
                .expect("joined session must exist");
            if let Some(permission) = session.current {
                return CuaOnboardingStep::OpenSettings {
                    session_id: existing_id,
                    permission,
                    url: permission.settings_url(),
                };
            }
            return CuaOnboardingStep::Complete(CuaPermissionOnboardingResult::failure(
                "permission onboarding has no missing stages",
            ));
        }

        let session_id = {
            self.next_session = self.next_session.wrapping_add(1);
            format!(
                "cua-permission-{}-{}",
                std::process::id(),
                self.next_session
            )
        };
        let first_stage = stages.first().copied();
        let mut participants = BTreeSet::new();
        participants.insert(participant.to_owned());
        let mut operations = HashMap::new();
        if let Some(operation_id) = normalized_operation {
            operations.insert(participant.to_owned(), operation_id.clone());
            self.operation_index
                .insert(format!("{participant}\0{operation_id}"), session_id.clone());
        }
        self.identity_index
            .insert(identity.to_owned(), session_id.clone());
        self.sessions.insert(
            session_id.clone(),
            OnboardingSession {
                session_id: session_id.clone(),
                identity: identity.to_owned(),
                stages,
                returned: Vec::new(),
                current: first_stage,
                participants,
                operations,
                finished: false,
                results: HashMap::new(),
            },
        );
        match first_stage {
            Some(permission) => CuaOnboardingStep::OpenSettings {
                session_id,
                permission,
                url: permission.settings_url(),
            },
            None => CuaOnboardingStep::Complete(CuaPermissionOnboardingResult::failure(
                "permission onboarding has no missing stages",
            )),
        }
    }

    pub fn settings_returned(
        &mut self,
        session_id: &str,
        participant: &str,
    ) -> Option<CuaOnboardingStep> {
        let finished_result = {
            let session = self.sessions.get(session_id)?;
            if session.finished {
                session.results.get(participant).cloned()
            } else {
                None
            }
        };
        if let Some(result) = finished_result {
            return Some(CuaOnboardingStep::Complete(result));
        }
        let next_stage = {
            let session = self.sessions.get_mut(session_id)?;
            let current = session.current?;
            if !session.returned.contains(&current) {
                session.returned.push(current);
            }
            let next = Self::next_stage(session);
            session.current = next;
            next
        };
        if let Some(permission) = next_stage {
            return Some(CuaOnboardingStep::OpenSettings {
                session_id: session_id.to_owned(),
                permission,
                url: permission.settings_url(),
            });
        }
        let results = {
            let session = self.sessions.get_mut(session_id)?;
            session.finished = true;
            let participants = session.participants.iter().cloned().collect::<Vec<_>>();
            for participant in participants {
                let result = CuaPermissionOnboardingResult {
                    success: true,
                    canceled: false,
                    session_id: Some(session.session_id.clone()),
                    returned_from_settings: true,
                    restart_helper_after_return: Some(true),
                    error: None,
                };
                session.results.insert(participant, result);
            }
            session.results.clone()
        };
        let caller_result = results.get(participant).cloned().unwrap_or_else(|| {
            CuaPermissionOnboardingResult::failure("unknown onboarding participant")
        });
        Some(CuaOnboardingStep::Complete(caller_result))
    }

    pub fn cancel(
        &mut self,
        session_id: &str,
        participant: &str,
        reason: &str,
    ) -> Option<CuaOnboardingStep> {
        let session = self.sessions.get_mut(session_id)?;
        let result = CuaPermissionOnboardingResult {
            success: false,
            canceled: true,
            session_id: Some(session.session_id.clone()),
            returned_from_settings: false,
            restart_helper_after_return: None,
            error: Some(format!("permission onboarding canceled: {reason}")),
        };
        session.participants.remove(participant);
        session.operations.remove(participant);
        session.results.remove(participant);
        let empty = session.participants.is_empty();
        if empty {
            self.cleanup_session(session_id);
        }
        Some(CuaOnboardingStep::Complete(result))
    }

    pub fn cancel_by_operation(
        &mut self,
        participant: &str,
        operation_id: &str,
        reason: &str,
    ) -> Option<CuaOnboardingStep> {
        let key = format!("{participant}\0{operation_id}");
        let session_id = self.operation_index.get(&key).cloned()?;
        self.cancel(&session_id, participant, reason)
    }

    /// 读取某个 participant 在已完成会话中的结果（重复调用保持 restartHelperAfterReturn=false）。
    pub fn take_completed_result(
        &mut self,
        session_id: &str,
        participant: &str,
    ) -> Option<CuaPermissionOnboardingResult> {
        let session = self.sessions.get_mut(session_id)?;
        if !session.finished {
            return None;
        }
        let mut result = session.results.remove(participant)?;
        result.restart_helper_after_return = Some(false);
        if session.results.is_empty() {
            self.cleanup_session(session_id);
        }
        Some(result)
    }
}

// ── PiP 会话焦点路由 ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaPipFocusEvent {
    pub kind: &'static str,
    pub revision: u64,
    pub source_window_id: String,
    pub session_id: Option<String>,
}

impl CuaPipFocusEvent {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "revision": self.revision,
            "sourceWindowId": self.source_window_id,
            "sessionId": self.session_id,
        })
    }
}

#[derive(Debug, Default)]
pub struct CuaPipFocusRouter {
    active_session_by_window: HashMap<u64, Option<String>>,
    focused_window_id: Option<u64>,
    revision: u64,
    outbox: Vec<(u64, CuaPipFocusEvent)>,
}

impl CuaPipFocusRouter {
    pub fn new() -> Self {
        Self::default()
    }

    fn publish(&mut self, window_id: u64, session_id: Option<String>) {
        self.revision = self.revision.wrapping_add(1);
        self.outbox.push((
            window_id,
            CuaPipFocusEvent {
                kind: "focus-changed",
                revision: self.revision,
                source_window_id: format!("window-{window_id}"),
                session_id,
            },
        ));
    }

    pub fn update_active_session(
        &mut self,
        window_id: u64,
        session_id: Option<String>,
    ) -> Vec<(u64, CuaPipFocusEvent)> {
        if self
            .active_session_by_window
            .get(&window_id)
            .cloned()
            .flatten()
            == session_id
        {
            return Vec::new();
        }
        self.active_session_by_window
            .insert(window_id, session_id.clone());
        if self.focused_window_id == Some(window_id) {
            self.publish(window_id, session_id);
        }
        self.take_events()
    }

    pub fn focus_window(&mut self, window_id: u64) -> Vec<(u64, CuaPipFocusEvent)> {
        if self.focused_window_id == Some(window_id) {
            return Vec::new();
        }
        let previous = self.focused_window_id;
        self.focused_window_id = Some(window_id);
        if let Some(previous) = previous {
            self.publish(previous, None);
        }
        let session = self
            .active_session_by_window
            .get(&window_id)
            .cloned()
            .flatten();
        self.publish(window_id, session);
        self.take_events()
    }

    pub fn blur_window(&mut self, window_id: u64) -> Vec<(u64, CuaPipFocusEvent)> {
        if self.focused_window_id != Some(window_id) {
            return Vec::new();
        }
        self.focused_window_id = None;
        self.publish(window_id, None);
        self.take_events()
    }

    pub fn refresh_window(&mut self, window_id: u64) -> Vec<(u64, CuaPipFocusEvent)> {
        if self.focused_window_id != Some(window_id) {
            return Vec::new();
        }
        let session = self
            .active_session_by_window
            .get(&window_id)
            .cloned()
            .flatten();
        self.publish(window_id, session);
        self.take_events()
    }

    pub fn remove_window(&mut self, window_id: u64) -> Vec<(u64, CuaPipFocusEvent)> {
        self.active_session_by_window.remove(&window_id);
        if self.focused_window_id != Some(window_id) {
            return Vec::new();
        }
        self.focused_window_id = None;
        self.publish(window_id, None);
        self.take_events()
    }

    fn take_events(&mut self) -> Vec<(u64, CuaPipFocusEvent)> {
        std::mem::take(&mut self.outbox)
    }
}

// ── Broker NDJSON 协议与调用 ───────────────────────────────────────────────────

pub fn is_read_only_broker_method(method: &str) -> bool {
    READ_ONLY_METHODS.contains(&method)
}

pub fn broker_request_line(id: &str, method: &str, params: &Value) -> String {
    json!({"id": id, "method": method, "params": params}).to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrokerError {
    pub code: Option<String>,
    pub message: String,
    pub details: Option<Value>,
}

impl BrokerError {
    pub fn new(code: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            code: code.map(str::to_owned),
            message: message.into(),
            details: None,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut error = json!({"message": self.message});
        if let Some(code) = &self.code {
            error["code"] = json!(code);
        }
        if let Some(details) = &self.details {
            error["details"] = details.clone();
        }
        error
    }
}

pub fn parse_broker_request_line(line: &str) -> Result<(Value, String, Value), BrokerError> {
    let value: Value = serde_json::from_str(line.trim()).map_err(|error| {
        BrokerError::new(Some("protocol"), format!("broker 请求不是 JSON: {error}"))
    })?;
    let object = value
        .as_object()
        .ok_or_else(|| BrokerError::new(Some("protocol"), "broker 请求必须是对象"))?;
    let id = object
        .get("id")
        .cloned()
        .ok_or_else(|| BrokerError::new(Some("protocol"), "broker 请求缺少 id"))?;
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| BrokerError::new(Some("unrecognized_method"), "broker 请求缺少 method"))?
        .to_owned();
    if !BROKER_METHODS.contains(&method.as_str()) {
        return Err(BrokerError::new(
            Some("unrecognized_method"),
            format!("未知 broker 方法: {method}"),
        ));
    }
    let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
    Ok((id, method, params))
}

pub fn parse_broker_response_line(line: &str, expected_id: &str) -> Result<Value, BrokerError> {
    let value: Value = serde_json::from_str(line.trim()).map_err(|error| {
        BrokerError::new(Some("protocol"), format!("broker 响应不是 JSON: {error}"))
    })?;
    let object = value
        .as_object()
        .ok_or_else(|| BrokerError::new(Some("protocol"), "broker 响应必须是对象"))?;
    if let Some(id) = object.get("id") {
        let matches =
            id.as_str() == Some(expected_id) || id.to_string().trim_matches('"') == expected_id;
        if !matches {
            return Err(BrokerError::new(Some("protocol"), "broker 响应 id 不匹配"));
        }
    }
    match object.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(object.get("result").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let error = object
                .get("error")
                .and_then(Value::as_object)
                .ok_or_else(|| BrokerError::new(Some("protocol"), "broker 错误响应缺少 error"))?;
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("broker 调用失败")
                .to_owned();
            let code = error.get("code").and_then(Value::as_str).map(str::to_owned);
            let details = error.get("details").cloned();
            Err(BrokerError {
                code,
                message,
                details,
            })
        }
        None => Err(BrokerError::new(Some("protocol"), "broker 响应缺少 ok")),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrokerCallError {
    Timeout(String),
    Unavailable(String),
    Protocol(String),
    Remote(BrokerError),
}

impl BrokerCallError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Timeout(_) => "timeout",
            Self::Unavailable(_) => "unavailable",
            Self::Protocol(_) => "protocol",
            Self::Remote(_) => "remote",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Timeout(message) | Self::Unavailable(message) | Self::Protocol(message) => {
                message.clone()
            }
            Self::Remote(error) => error.message.clone(),
        }
    }
}

fn exchange_broker_line(socket_path: &str, line: &str) -> Result<String, BrokerCallError> {
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(socket_path)
            .map_err(|error| {
                BrokerCallError::Unavailable(format!("连接 broker 管道失败: {error}"))
            })?;
        let mut writer = file.try_clone().map_err(|error| {
            BrokerCallError::Unavailable(format!("复制 broker 句柄失败: {error}"))
        })?;
        let mut reader = BufReader::new(file);
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.write_all(b"\n"))
            .and_then(|_| writer.flush())
            .map_err(|error| {
                BrokerCallError::Unavailable(format!("写 broker 请求失败: {error}"))
            })?;
        let mut response = String::new();
        reader
            .read_line(&mut response)
            .map_err(|error| BrokerCallError::Protocol(format!("读 broker 响应失败: {error}")))?;
        if response.trim().is_empty() {
            return Err(BrokerCallError::Protocol("broker 未返回响应".to_owned()));
        }
        Ok(response)
    }
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(socket_path).map_err(|error| {
            BrokerCallError::Unavailable(format!("连接 broker socket 失败: {error}"))
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        stream
            .write_all(line.as_bytes())
            .and_then(|_| stream.write_all(b"\n"))
            .and_then(|_| stream.flush())
            .map_err(|error| {
                BrokerCallError::Unavailable(format!("写 broker 请求失败: {error}"))
            })?;
        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader
            .read_line(&mut response)
            .map_err(|error| BrokerCallError::Protocol(format!("读 broker 响应失败: {error}")))?;
        if response.trim().is_empty() {
            return Err(BrokerCallError::Protocol("broker 未返回响应".to_owned()));
        }
        Ok(response)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (socket_path, line);
        Err(BrokerCallError::Unavailable(
            "当前平台不支持本机 IPC".to_owned(),
        ))
    }
}

pub fn call_broker_method(
    socket_path: &str,
    method: &str,
    params: &Value,
    timeout: Duration,
) -> Result<Value, BrokerCallError> {
    if socket_path.trim().is_empty() {
        return Err(BrokerCallError::Unavailable(
            "broker socket 路径为空".to_owned(),
        ));
    }
    if !BROKER_METHODS.contains(&method) {
        return Err(BrokerCallError::Protocol(format!(
            "未知 broker 方法: {method}"
        )));
    }
    let id = unique_token();
    let line = broker_request_line(&id, method, params);
    let (sender, receiver) = mpsc::channel();
    let socket = socket_path.to_owned();
    let thread_id = id.clone();
    std::thread::Builder::new()
        .name("nibi-cua-broker".to_owned())
        .spawn(move || {
            let result = exchange_broker_line(&socket, &line).and_then(|response| {
                parse_broker_response_line(&response, &thread_id).map_err(BrokerCallError::Remote)
            });
            let _ = sender.send(result);
        })
        .map_err(|error| {
            BrokerCallError::Unavailable(format!("启动 broker 请求线程失败: {error}"))
        })?;
    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            Err(BrokerCallError::Timeout("broker 调用超时".to_owned()))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(BrokerCallError::Unavailable(
            "broker 请求线程异常退出".to_owned(),
        )),
    }
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn fetch_helper_activity(
    socket_path: &str,
    timeout: Duration,
) -> Result<CuaActivityEvent, BrokerCallError> {
    let value = call_broker_method(socket_path, "helper_activity", &json!({}), timeout)?;
    Ok(activity_event_from_snapshot(Some(&value), now_millis()))
}

pub fn fetch_permission_status(
    socket_path: &str,
    timeout: Duration,
) -> Result<CuaPermissionStatus, BrokerCallError> {
    let value = call_broker_method(socket_path, "permission_status", &json!({}), timeout)?;
    parse_broker_permission_status(&value).map_err(BrokerCallError::Protocol)
}

// ── 后台输入与子代理边界 ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CuaDeliveryMode {
    Background,
    Foreground,
}

impl CuaDeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Foreground => "foreground",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "background" => Some(Self::Background),
            "foreground" => Some(Self::Foreground),
            _ => None,
        }
    }
}

pub fn parse_delivery_mode(params: &Value) -> Result<CuaDeliveryMode, BrokerError> {
    match params.get("delivery_mode") {
        None | Some(Value::Null) => Ok(CuaDeliveryMode::Background),
        Some(Value::String(value)) => CuaDeliveryMode::parse(value).ok_or_else(|| {
            BrokerError::new(
                Some("unrecognized_keys"),
                "delivery_mode 只接受 background 或 foreground",
            )
        }),
        Some(_) => Err(BrokerError::new(
            Some("unrecognized_keys"),
            "delivery_mode 只接受 background 或 foreground",
        )),
    }
}

fn action_has_menu_selector(action: &str) -> bool {
    action.contains('>') || action.contains('›') || action.contains('»') || action.contains("->")
}

/// `perform_action` 菜单路径默认 foreground；只有显式 `background` 才按后台执行。
pub fn resolve_perform_action_delivery_mode(
    params: &Value,
) -> Result<CuaDeliveryMode, BrokerError> {
    let explicit = params.get("delivery_mode").filter(|value| !value.is_null());
    match explicit {
        Some(value) => {
            let Some(text) = value.as_str() else {
                return Err(BrokerError::new(
                    Some("unrecognized_keys"),
                    "delivery_mode 只接受 background 或 foreground",
                ));
            };
            let mode = CuaDeliveryMode::parse(text).ok_or_else(|| {
                BrokerError::new(
                    Some("unrecognized_keys"),
                    "delivery_mode 只接受 background 或 foreground",
                )
            })?;
            Ok(mode)
        }
        None => {
            let action = params.get("action").and_then(Value::as_str).unwrap_or("");
            if action_has_menu_selector(action) {
                Ok(CuaDeliveryMode::Foreground)
            } else {
                Ok(CuaDeliveryMode::Background)
            }
        }
    }
}

pub fn success_action_receipt(action: &str, delivery_mode: CuaDeliveryMode) -> Value {
    json!({
        "action_sent": true,
        "dispatch_status": "sent",
        "delivery_mode": delivery_mode.as_str(),
        "action": action,
    })
}

pub fn ambiguous_action_receipt(action: &str, delivery_mode: CuaDeliveryMode) -> Value {
    json!({
        "action_sent": true,
        "dispatch_status": "possibly_sent",
        "delivery_mode": delivery_mode.as_str(),
        "action": action,
        "message": "动作可能已下发，请先观察再决定",
    })
}

pub fn background_escalation_note(
    delivery_mode: CuaDeliveryMode,
    effect_evidence: &str,
) -> Option<&'static str> {
    if delivery_mode == CuaDeliveryMode::Background && effect_evidence == "unchanged" {
        Some("后台投递后状态未变化；如需可显式改用 foreground 重试。")
    } else {
        None
    }
}

pub fn subagent_runtime_denied(runtime_scope: &str) -> bool {
    runtime_scope.trim() == "subagent"
}

pub fn subagent_runtime_error() -> BrokerError {
    BrokerError::new(
        Some(SUBAGENT_RUNTIME_CODE),
        "Computer Use is not available in subagent",
    )
}

pub fn matches_official_cua_server_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed == "computer-use"
        || trimmed == "computer_use"
        || trimmed == "plugin:computer-use"
        || trimmed == "mcp__computer-use"
        || trimmed == "mcp__computer_use"
        || trimmed.starts_with("plugin:computer-use:")
        || trimmed.starts_with("plugin:computer_use:")
        || trimmed.starts_with("mcp__computer-use__")
        || trimmed.starts_with("mcp__computer_use__")
}

pub fn matches_official_cua_tool_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.starts_with("mcp__computer-use__") || trimmed.starts_with("mcp__computer_use__")
}

/// 子代理准入检查：显式声明/引用 CUA MCP server、工具或技能即拒绝。
pub fn subagent_admission_error(
    mcp_server: Option<&str>,
    mcp_tool: Option<&str>,
    skill: Option<&str>,
) -> Option<Value> {
    let mut context = json!({
        "code": SUBAGENT_ERROR_CODE,
        "message": SUBAGENT_ERROR_MESSAGE,
    });
    let mut denied = false;
    if let Some(server) = mcp_server.filter(|value| matches_official_cua_server_name(value)) {
        context["mcpServer"] = json!(server);
        denied = true;
    }
    if let Some(tool) = mcp_tool.filter(|value| {
        matches_official_cua_tool_name(value)
            || value.trim().contains("computer-use")
            || value.trim().contains("computer_use")
    }) {
        context["mcpTool"] = json!(tool);
        denied = true;
    }
    if let Some(skill) = skill.filter(|value| {
        let lower = value.trim().to_ascii_lowercase();
        lower == "computer-use"
            || lower == "computer_use"
            || lower.starts_with("computer-use@")
            || lower.contains("/computer-use")
    }) {
        context["skill"] = json!(skill);
        denied = true;
    }
    denied.then_some(context)
}

// ── Windows CUA runtime 与 Helper 配方 ─────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsCuaRuntimeReason {
    UnsupportedPlatform,
    DevelopmentRootNotAbsolute,
    DevelopmentRootNotFound,
    InvalidPackage,
    MissingHelperEntry,
    MissingNativeAddon,
    MissingDaemon,
    MissingResourcesPath,
    ResourcesPathNotAbsolute,
    InvalidRuntimeManifest,
    IncompatibleRuntimeManifest,
    InvalidArtifactPath,
    ArtifactIntegrityMismatch,
}

impl WindowsCuaRuntimeReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "unsupported-platform",
            Self::DevelopmentRootNotAbsolute => "development-root-not-absolute",
            Self::DevelopmentRootNotFound => "development-root-not-found",
            Self::InvalidPackage => "invalid-package",
            Self::MissingHelperEntry => "missing-helper-entry",
            Self::MissingNativeAddon => "missing-native-addon",
            Self::MissingDaemon => "missing-daemon",
            Self::MissingResourcesPath => "missing-resources-path",
            Self::ResourcesPathNotAbsolute => "resources-path-not-absolute",
            Self::InvalidRuntimeManifest => "invalid-runtime-manifest",
            Self::IncompatibleRuntimeManifest => "incompatible-runtime-manifest",
            Self::InvalidArtifactPath => "invalid-artifact-path",
            Self::ArtifactIntegrityMismatch => "artifact-integrity-mismatch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsCuaRuntimeError {
    pub reason: WindowsCuaRuntimeReason,
    pub message: String,
    pub artifact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsCuaRuntime {
    pub root: PathBuf,
    pub entry_path: PathBuf,
    pub addon_path: PathBuf,
    pub daemon_path: Option<PathBuf>,
    pub command: String,
    pub command_env: Vec<(String, String)>,
}

fn is_windows_style_absolute(value: &str) -> bool {
    let bytes = value.as_bytes();
    if value.starts_with('/') {
        return true;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_any_absolute(path: &Path) -> bool {
    path.is_absolute() || is_windows_style_absolute(&path.to_string_lossy())
}

fn canonical_contained_file(
    root: &Path,
    root_real: &Path,
    relative: &str,
    missing_reason: WindowsCuaRuntimeReason,
    artifact: &str,
) -> Result<PathBuf, WindowsCuaRuntimeError> {
    let candidate = root.join(relative);
    let metadata = fs::symlink_metadata(&candidate).map_err(|_| WindowsCuaRuntimeError {
        reason: missing_reason,
        message: format!("Windows CUA 运行时缺少 {artifact}: {relative}"),
        artifact: Some(artifact.to_owned()),
    })?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(WindowsCuaRuntimeError {
            reason: missing_reason,
            message: format!("Windows CUA 运行时 {artifact} 必须是普通文件: {relative}"),
            artifact: Some(artifact.to_owned()),
        });
    }
    let real = fs::canonicalize(&candidate).map_err(|_| WindowsCuaRuntimeError {
        reason: missing_reason,
        message: format!("Windows CUA 运行时无法解析 {artifact}: {relative}"),
        artifact: Some(artifact.to_owned()),
    })?;
    if !real.starts_with(root_real) {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidArtifactPath,
            message: format!("Windows CUA 运行时 {artifact} 逃出根目录: {relative}"),
            artifact: Some(artifact.to_owned()),
        });
    }
    Ok(real)
}

fn is_canonical_relative_artifact(value: &str) -> bool {
    if value.is_empty()
        || value.contains('\\')
        || value.contains(':')
        || value.starts_with('/')
        || is_windows_style_absolute(value)
    {
        return false;
    }
    value
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn invalid_artifact(artifact: &str) -> WindowsCuaRuntimeError {
    WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::InvalidArtifactPath,
        message: format!("Windows CUA 运行时制品路径不合法: {artifact}"),
        artifact: Some(artifact.to_owned()),
    }
}

fn resolve_manifest_artifact(
    root: &Path,
    artifact: &str,
    field: &str,
) -> Result<PathBuf, WindowsCuaRuntimeError> {
    if !is_canonical_relative_artifact(artifact) {
        return Err(invalid_artifact(field));
    }
    let candidate = root.join(artifact);
    let relative = candidate
        .strip_prefix(root)
        .map_err(|_| invalid_artifact(field))?;
    if relative.as_os_str().is_empty() {
        return Err(invalid_artifact(field));
    }
    Ok(candidate)
}

fn require_root_directory(
    root: &Path,
    reason: WindowsCuaRuntimeReason,
) -> Result<PathBuf, WindowsCuaRuntimeError> {
    let metadata = fs::symlink_metadata(root).map_err(|_| WindowsCuaRuntimeError {
        reason,
        message: format!("Windows CUA 运行时根目录不存在: {}", root.display()),
        artifact: None,
    })?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(WindowsCuaRuntimeError {
            reason,
            message: format!("Windows CUA 运行时根目录必须是普通目录: {}", root.display()),
            artifact: None,
        });
    }
    let real = fs::canonicalize(root).map_err(|_| WindowsCuaRuntimeError {
        reason,
        message: format!("Windows CUA 运行时根目录无法解析: {}", root.display()),
        artifact: None,
    })?;
    Ok(real)
}

fn resolve_development_runtime(
    configured_root: &str,
    command: &str,
) -> Result<WindowsCuaRuntime, WindowsCuaRuntimeError> {
    if !is_any_absolute(Path::new(configured_root)) {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::DevelopmentRootNotAbsolute,
            message: format!("{DEV_ROOT_ENV} must be an absolute path."),
            artifact: None,
        });
    }
    let root = PathBuf::from(configured_root);
    let root_real =
        require_root_directory(&root, WindowsCuaRuntimeReason::DevelopmentRootNotFound)?;
    let package_path = root.join("package.json");
    let package_text = fs::read_to_string(&package_path).map_err(|_| WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::InvalidPackage,
        message: "Windows CUA development root has no valid package.json.".to_owned(),
        artifact: Some("package.json".to_owned()),
    })?;
    let package: Value =
        serde_json::from_str(&package_text).map_err(|_| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidPackage,
            message: "Windows CUA development package.json is not valid JSON.".to_owned(),
            artifact: Some("package.json".to_owned()),
        })?;
    if package.get("name").and_then(Value::as_str) != Some("@nibi/cua") {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidPackage,
            message: "Windows CUA development package is not @nibi/cua.".to_owned(),
            artifact: Some("package.json".to_owned()),
        });
    }
    let contract = package
        .get("nibiCuaRuntime")
        .and_then(Value::as_object)
        .filter(|object| object.get("schema").and_then(Value::as_u64) == Some(1))
        .and_then(|object| object.get("windows"))
        .and_then(Value::as_object)
        .ok_or_else(|| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidPackage,
            message: "Windows CUA development package lacks nibiCuaRuntime schema 1.".to_owned(),
            artifact: Some("package.json".to_owned()),
        })?;
    let entry = contract
        .get("entry")
        .and_then(Value::as_str)
        .ok_or_else(|| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidPackage,
            message: "Windows CUA development package lacks entry.".to_owned(),
            artifact: Some("package.json".to_owned()),
        })?;
    let native_addon = contract
        .get("nativeAddon")
        .and_then(Value::as_str)
        .ok_or_else(|| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidPackage,
            message: "Windows CUA development package lacks nativeAddon.".to_owned(),
            artifact: Some("package.json".to_owned()),
        })?;
    let entry_candidate = resolve_manifest_artifact(&root, entry, "entry")?;
    let entry_path = canonical_contained_file(
        &root,
        &root_real,
        &entry_candidate
            .strip_prefix(&root)
            .unwrap_or(&entry_candidate)
            .to_string_lossy(),
        WindowsCuaRuntimeReason::MissingHelperEntry,
        "entry",
    )?;
    let addon_candidate = resolve_manifest_artifact(&root, native_addon, "addon")?;
    let addon_path = canonical_contained_file(
        &root,
        &root_real,
        &addon_candidate
            .strip_prefix(&root)
            .unwrap_or(&addon_candidate)
            .to_string_lossy(),
        WindowsCuaRuntimeReason::MissingNativeAddon,
        "addon",
    )?;
    Ok(WindowsCuaRuntime {
        root,
        entry_path,
        addon_path,
        daemon_path: None,
        command: command.to_owned(),
        command_env: vec![("ELECTRON_RUN_AS_NODE".to_owned(), "1".to_owned())],
    })
}

fn validate_runtime_manifest(
    manifest: &Value,
    arch: &str,
    electron_version: Option<&str>,
) -> Result<(), WindowsCuaRuntimeError> {
    let object = manifest.as_object().ok_or_else(|| WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::IncompatibleRuntimeManifest,
        message: "Windows CUA runtime manifest is not an object.".to_owned(),
        artifact: Some("runtime-manifest.json".to_owned()),
    })?;
    let required = [
        "schemaVersion",
        "packageName",
        "packageVersion",
        "platform",
        "arch",
        "electronVersion",
        "entry",
        "addon",
        "sha256",
    ];
    let optional = ["runtimeDependencies", "daemon"];
    let has_required = required.iter().all(|key| object.contains_key(*key));
    let only_known = object
        .keys()
        .all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()));
    let incompatible = || WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::IncompatibleRuntimeManifest,
        message:
            "Windows CUA packaged runtime runtime-manifest.json is incompatible with this runtime."
                .to_owned(),
        artifact: Some("runtime-manifest.json".to_owned()),
    };
    if !has_required || !only_known {
        return Err(incompatible());
    }
    let ok_runtime_dependencies = match object.get("runtimeDependencies") {
        None => true,
        Some(Value::Array(items)) => items.iter().all(|item| {
            item.as_str()
                .is_some_and(|text| !text.is_empty() && text.trim() == text)
        }),
        Some(_) => false,
    };
    let ok_daemon = match object.get("daemon") {
        None => true,
        Some(Value::String(daemon)) => {
            Some(daemon.as_str()) != object.get("entry").and_then(Value::as_str)
                && Some(daemon.as_str()) != object.get("addon").and_then(Value::as_str)
        }
        Some(_) => false,
    };
    let sha = object.get("sha256").and_then(Value::as_object);
    let expected_hash_keys: Vec<&str> = if object.contains_key("daemon") {
        vec!["entry", "addon", "daemon"]
    } else {
        vec!["entry", "addon"]
    };
    let exact_hash_keys = sha.is_some_and(|sha| {
        sha.len() == expected_hash_keys.len()
            && expected_hash_keys.iter().all(|key| sha.contains_key(*key))
    });
    let hash_ok = |key: &str| {
        sha.and_then(|sha| sha.get(key))
            .and_then(Value::as_str)
            .is_some_and(crate::preinstalled_tools::is_valid_sha256_hex)
    };
    let daemon_hash_ok = !object.contains_key("daemon") || hash_ok("daemon");
    let entry = object.get("entry").and_then(Value::as_str);
    let addon = object.get("addon").and_then(Value::as_str);
    let compatible = ok_runtime_dependencies
        && ok_daemon
        && object.get("schemaVersion").and_then(Value::as_u64) == Some(1)
        && object.get("packageName").and_then(Value::as_str) == Some("@nibi/cua")
        && object
            .get("packageVersion")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty() && text.trim() == text)
        && object.get("platform").and_then(Value::as_str) == Some("win32")
        && matches!(
            object.get("arch").and_then(Value::as_str),
            Some("x64" | "arm64")
        )
        && object.get("arch").and_then(Value::as_str) == Some(arch)
        && electron_version.is_some()
        && object.get("electronVersion").and_then(Value::as_str) == electron_version
        && entry.is_some_and(|value| !value.is_empty())
        && addon.is_some_and(|value| !value.is_empty())
        && entry != addon
        && exact_hash_keys
        && hash_ok("entry")
        && hash_ok("addon")
        && daemon_hash_ok;
    if !compatible {
        return Err(incompatible());
    }
    Ok(())
}

fn verify_runtime_artifact(
    root: &Path,
    root_real: &Path,
    relative: &str,
    expected_sha: &str,
    missing_reason: WindowsCuaRuntimeReason,
    artifact: &str,
) -> Result<PathBuf, WindowsCuaRuntimeError> {
    let candidate = resolve_manifest_artifact(root, relative, artifact)?;
    let path = canonical_contained_file(
        root,
        root_real,
        &candidate
            .strip_prefix(root)
            .unwrap_or(&candidate)
            .to_string_lossy(),
        missing_reason,
        artifact,
    )?;
    let digest =
        crate::preinstalled_tools::sha256_file(&path).map_err(|_| WindowsCuaRuntimeError {
            reason: missing_reason,
            message: format!("Windows CUA 运行时无法读取 {artifact}"),
            artifact: Some(artifact.to_owned()),
        })?;
    if digest != expected_sha {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::ArtifactIntegrityMismatch,
            message: format!("Windows CUA 运行时 {artifact} 摘要不匹配"),
            artifact: Some(artifact.to_owned()),
        });
    }
    Ok(path)
}

pub fn resolve_windows_cua_runtime(
    platform: &str,
    dev_root: Option<&str>,
    resources_path: Option<&Path>,
    arch: &str,
    electron_version: Option<&str>,
    command: &str,
) -> Result<WindowsCuaRuntime, WindowsCuaRuntimeError> {
    if platform != "win32" {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::UnsupportedPlatform,
            message: "Windows CUA runtime is only available on win32.".to_owned(),
            artifact: None,
        });
    }
    if let Some(configured_root) = dev_root.map(str::trim).filter(|value| !value.is_empty()) {
        return resolve_development_runtime(configured_root, command);
    }
    let resources = resources_path
        .map(|path| path.to_string_lossy().trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::MissingResourcesPath,
            message: "Windows CUA packaged runtime requires resourcesPath.".to_owned(),
            artifact: None,
        })?;
    if !is_any_absolute(Path::new(&resources)) {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::ResourcesPathNotAbsolute,
            message: "Windows CUA packaged runtime resourcesPath must be absolute.".to_owned(),
            artifact: None,
        });
    }
    let root = Path::new(&resources).join("tools").join("cua-helper");
    let root_real = require_root_directory(&root, WindowsCuaRuntimeReason::InvalidRuntimeManifest)?;
    let manifest_path = root.join("runtime-manifest.json");
    let manifest_meta =
        fs::symlink_metadata(&manifest_path).map_err(|_| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
            message: "Windows CUA packaged runtime has an invalid runtime-manifest.json."
                .to_owned(),
            artifact: Some("runtime-manifest.json".to_owned()),
        })?;
    if !manifest_meta.file_type().is_file() || manifest_meta.file_type().is_symlink() {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
            message: "Windows CUA packaged runtime has an invalid runtime-manifest.json."
                .to_owned(),
            artifact: Some("runtime-manifest.json".to_owned()),
        });
    }
    let manifest_real = fs::canonicalize(&manifest_path).map_err(|_| WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
        message: "Windows CUA packaged runtime has an invalid runtime-manifest.json.".to_owned(),
        artifact: Some("runtime-manifest.json".to_owned()),
    })?;
    if !manifest_real.starts_with(&root_real) {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
            message: "Windows CUA runtime manifest escapes runtime root.".to_owned(),
            artifact: Some("runtime-manifest.json".to_owned()),
        });
    }
    let manifest_text = fs::read_to_string(&manifest_path).map_err(|_| WindowsCuaRuntimeError {
        reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
        message: "Windows CUA packaged runtime has an invalid runtime-manifest.json.".to_owned(),
        artifact: Some("runtime-manifest.json".to_owned()),
    })?;
    let manifest: Value =
        serde_json::from_str(&manifest_text).map_err(|_| WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
            message: "Windows CUA packaged runtime has an invalid runtime-manifest.json."
                .to_owned(),
            artifact: Some("runtime-manifest.json".to_owned()),
        })?;
    if !manifest.is_object() {
        return Err(WindowsCuaRuntimeError {
            reason: WindowsCuaRuntimeReason::InvalidRuntimeManifest,
            message: "Windows CUA packaged runtime has an invalid runtime-manifest.json."
                .to_owned(),
            artifact: Some("runtime-manifest.json".to_owned()),
        });
    }
    validate_runtime_manifest(&manifest, arch, electron_version)?;
    let entry_relative = manifest["entry"].as_str().unwrap_or_default();
    let addon_relative = manifest["addon"].as_str().unwrap_or_default();
    let entry_path = verify_runtime_artifact(
        &root,
        &root_real,
        entry_relative,
        manifest["sha256"]["entry"].as_str().unwrap_or_default(),
        WindowsCuaRuntimeReason::MissingHelperEntry,
        "entry",
    )?;
    let addon_path = verify_runtime_artifact(
        &root,
        &root_real,
        addon_relative,
        manifest["sha256"]["addon"].as_str().unwrap_or_default(),
        WindowsCuaRuntimeReason::MissingNativeAddon,
        "addon",
    )?;
    let daemon_path = match manifest.get("daemon").and_then(Value::as_str) {
        Some(daemon) => Some(verify_runtime_artifact(
            &root,
            &root_real,
            daemon,
            manifest["sha256"]["daemon"].as_str().unwrap_or_default(),
            WindowsCuaRuntimeReason::MissingDaemon,
            "daemon",
        )?),
        None => None,
    };
    Ok(WindowsCuaRuntime {
        root,
        entry_path,
        addon_path,
        daemon_path,
        command: command.to_owned(),
        command_env: vec![("ELECTRON_RUN_AS_NODE".to_owned(), "1".to_owned())],
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsHelperRecipe {
    pub command: String,
    pub entry_path: String,
    pub root: String,
    pub addon_path: String,
    pub command_env: Vec<(String, String)>,
    pub host_pid: Option<u32>,
}

impl WindowsHelperRecipe {
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "command": self.command,
            "entryPath": self.entry_path,
            "root": self.root,
            "addonPath": self.addon_path,
            "commandEnv": self.command_env.iter().cloned().collect::<BTreeMap<_, _>>(),
        });
        if let Some(pid) = self.host_pid {
            value["hostPid"] = json!(pid);
        }
        value
    }
}

pub fn windows_helper_recipe(
    runtime: &WindowsCuaRuntime,
    host_pid: Option<u32>,
) -> WindowsHelperRecipe {
    WindowsHelperRecipe {
        command: runtime.command.clone(),
        entry_path: runtime.entry_path.to_string_lossy().into_owned(),
        root: runtime.root.to_string_lossy().into_owned(),
        addon_path: runtime.addon_path.to_string_lossy().into_owned(),
        command_env: runtime.command_env.clone(),
        host_pid,
    }
}

pub fn parse_helper_recipe(raw: &str) -> Option<WindowsHelperRecipe> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let text = |key: &str| -> Option<String> {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let command = text("command")?;
    let entry_path = text("entryPath")?;
    let root = text("root")?;
    let addon_path = text("addonPath").unwrap_or_default();
    let command_env = object
        .get("commandEnv")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let host_pid = object
        .get("hostPid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok());
    Some(WindowsHelperRecipe {
        command,
        entry_path,
        root,
        addon_path,
        command_env,
        host_pid,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperHandshakeMessage {
    TransportReady {
        socket_path: Option<String>,
        pid: Option<u32>,
    },
    Ready {
        socket_path: Option<String>,
        pid: Option<u32>,
    },
    Error {
        message: String,
    },
}

pub fn parse_helper_handshake(value: &Value) -> Option<HelperHandshakeMessage> {
    let object = value.as_object()?;
    if object.get("protocol").and_then(Value::as_str) != Some(WINDOWS_DEV_HELPER_PROTOCOL) {
        return None;
    }
    let socket_path = object
        .get("socketPath")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let pid = object
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok());
    match object.get("type").and_then(Value::as_str)? {
        "transport_ready" => Some(HelperHandshakeMessage::TransportReady { socket_path, pid }),
        "ready" => Some(HelperHandshakeMessage::Ready { socket_path, pid }),
        "error" => Some(HelperHandshakeMessage::Error {
            message: object
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
        }),
        _ => None,
    }
}

pub fn validate_helper_handshake(
    message: &HelperHandshakeMessage,
    expected_socket: &str,
    expected_pid: u32,
) -> Result<(), String> {
    match message {
        HelperHandshakeMessage::Error { message } => {
            Err(format!("CUA helper reported error: {message}"))
        }
        HelperHandshakeMessage::TransportReady { socket_path, pid }
        | HelperHandshakeMessage::Ready { socket_path, pid } => {
            if let Some(socket) = socket_path
                && socket != expected_socket
            {
                return Err("CUA helper reported a different socket path".to_owned());
            }
            if let Some(pid) = pid
                && *pid != expected_pid
            {
                return Err("CUA helper reported a different pid".to_owned());
            }
            Ok(())
        }
    }
}

// ── 内核环境构建 ───────────────────────────────────────────────────────────────

pub fn resolve_node_exec_path(env: &[(String, String)], current_exe: &Path) -> Option<PathBuf> {
    for key in [
        NODE_EXEC_PATH_ENV,
        NODE_FALLBACK_EXEC_PATH_ENV,
        "NIBI_NODE_PATH",
    ] {
        if let Some(explicit) = lookup_env(env, key) {
            let path = PathBuf::from(explicit);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let exe_name = if cfg!(windows) { "node.exe" } else { "node" };
    if let Some(dir) = current_exe.parent() {
        let sibling = dir.join(exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let path_value = lookup_env(env, "PATH")?;
    for dir in std::env::split_paths(std::ffi::OsStr::new(path_value)) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn random_authority() -> Option<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub struct CuaKernelEnvInput<'a> {
    pub env: &'a [(String, String)],
    pub platform: &'a str,
    pub arch: &'a str,
    pub storage_root: &'a Path,
    pub current_exe: &'a Path,
    pub resources_path: Option<&'a Path>,
    pub electron_version: Option<&'a str>,
    pub cua_enabled: bool,
    pub browser_broker: bool,
    pub host_pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaKernelEnv {
    pub vars: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

/// 计算要写入内核进程 env 的变量集合（只用于本机桌面；远端/CLI 不调用）。
pub fn compute_cua_kernel_env(input: &CuaKernelEnvInput<'_>) -> CuaKernelEnv {
    let mut vars = Vec::new();
    let mut warnings = Vec::new();
    let dev_root = lookup_env(input.env, DEV_ROOT_ENV);
    let legacy_helper_requested = input.electron_version.is_some() || dev_root.is_some();
    let node_path = resolve_node_exec_path(input.env, input.current_exe);
    if let Some(node) = node_path.as_ref() {
        vars.push((HOST_NODE_REPL_ENV.to_owned(), "1".to_owned()));
        vars.push((
            NODE_EXEC_PATH_ENV.to_owned(),
            node.to_string_lossy().into_owned(),
        ));
    } else if input.cua_enabled && legacy_helper_requested {
        warnings.push("找不到 Node 可执行文件，node_repl 执行面不会装配（CUA 不可用）".to_owned());
    }
    if input.browser_broker {
        vars.push((HOST_BROWSER_BROKER_ENV.to_owned(), "1".to_owned()));
    }
    if input.cua_enabled && matches!(input.platform, "darwin" | "win32") {
        let storage_root_text = input.storage_root.to_string_lossy();
        let socket = resolve_stable_broker_socket_from_env(
            input.env,
            Some(&storage_root_text),
            input.platform,
            &std::env::temp_dir(),
            current_uid(),
        );
        let mut credentials_ok = true;
        let mut extra = Vec::new();
        if input.platform == "win32" {
            if legacy_helper_requested {
                let runtime = resolve_windows_cua_runtime(
                    input.platform,
                    dev_root,
                    input.resources_path,
                    input.arch,
                    input.electron_version,
                    &input.current_exe.to_string_lossy(),
                );
                match runtime {
                    Ok(runtime) => {
                        let recipe = windows_helper_recipe(&runtime, Some(input.host_pid));
                        extra.push((
                            WIN_HELPER_RECIPE_ENV.to_owned(),
                            recipe.to_json().to_string(),
                        ));
                    }
                    Err(error) => {
                        credentials_ok = false;
                        warnings.push(format!(
                            "Windows CUA runtime 不可用（{}）: {}",
                            error.reason.as_str(),
                            error.message
                        ));
                    }
                }
            } else {
                // Pure-Rust GPUI runtime without Electron Helper: provision native Rust broker mode.
                extra.push((NATIVE_RUST_BROKER_ENV.to_owned(), "1".to_owned()));
            }
        } else if input.electron_version.is_none() {
            extra.push((NATIVE_RUST_BROKER_ENV.to_owned(), "1".to_owned()));
        }
        if credentials_ok {
            match random_authority() {
                Some(authority) => {
                    vars.push((BROKER_SOCKET_ENV.to_owned(), socket));
                    vars.push((PLUGIN_AUTHORITY_ENV.to_owned(), authority));
                    vars.extend(extra);
                }
                None => {
                    vars.push((
                        BROKER_UNAVAILABLE_ENV.to_owned(),
                        "broker_unavailable: failed to mint plugin authority".to_owned(),
                    ));
                }
            }
        } else {
            vars.push((
                BROKER_UNAVAILABLE_ENV.to_owned(),
                "broker_unavailable: windows helper recipe could not be resolved".to_owned(),
            ));
        }
    }
    CuaKernelEnv { vars, warnings }
}

/// 合并继承环境与权威 CUA/node_repl 变量：同名键（大小写不敏感）先清除再写入。
pub fn merge_kernel_env(
    base: impl IntoIterator<Item = (String, String)>,
    kernel_env: &CuaKernelEnv,
) -> Vec<(String, String)> {
    let mut merged: Vec<(String, String)> = base
        .into_iter()
        .filter(|(key, _)| {
            !CUA_KERNEL_ENV_KEYS
                .iter()
                .any(|blocked| key.eq_ignore_ascii_case(blocked))
        })
        .collect();
    merged.extend(kernel_env.vars.iter().cloned());
    merged
}

/// 把计算好的 CUA/node_repl 环境应用到内核子进程：先清除继承的同名变量，再写权威值。
pub fn apply_kernel_env(command: &mut Command, kernel_env: &CuaKernelEnv) {
    for key in CUA_KERNEL_ENV_KEYS {
        command.env_remove(key);
    }
    for (key, value) in &kernel_env.vars {
        command.env(key, value);
    }
}

// ── 测试 ───────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nibi-cua-test-{label}-{}", unique_token()));
        fs::create_dir_all(&root).expect("temp root");
        root
    }

    fn workspace() -> CuaWorkspaceTarget {
        CuaWorkspaceTarget {
            workspace_path: "C:/ws".to_owned(),
            workspace_identity: Some("id:ws".to_owned()),
        }
    }

    fn event(seq: u64, kind: &str, extra: Value) -> Value {
        let mut value = json!({
            "eventId": format!("cua-s1-{seq}-{kind}"),
            "sequenceNumber": seq,
            "sessionId": "s1",
            "timestamp": 1000 + seq,
            "kind": kind,
        });
        if let Value::Object(map) = extra
            && let Value::Object(target) = &mut value
        {
            for (key, item) in map {
                target.insert(key, item);
            }
        }
        value
    }

    #[test]
    fn os_support_and_feature_flags() {
        assert_eq!(
            resolve_cua_os_support("win32", "21.0"),
            CuaOsSupport::NotApplicable
        );
        assert_eq!(
            resolve_cua_os_support("darwin", "24.2.0"),
            CuaOsSupport::Supported
        );
        assert_eq!(
            resolve_cua_os_support("darwin", "20.6.0"),
            CuaOsSupport::MacosBelowMinimum {
                minimum_macos: "12.0",
                current_macos: "11".to_owned()
            }
        );
        assert_eq!(
            resolve_cua_os_support("darwin", "bad"),
            CuaOsSupport::Supported
        );
        assert!(is_cua_internal_feature_enabled(None, None));
        assert!(!is_cua_internal_feature_enabled(Some("off"), None));
        assert!(is_cua_internal_feature_enabled(Some("off"), Some("1")));
        assert!(is_cua_dev_mode_requested(Some(" TRUE ")));
        let env = vec![(PRODUCT_HELPER_ENV.to_owned(), "0".to_owned())];
        assert!(!is_cua_enabled_for_workspace(&env, false));
        assert!(is_cua_enabled_for_workspace(&env, true));
    }

    #[test]
    fn stable_socket_path_fingerprints_storage_root() {
        let base = resolve_stable_broker_socket_path(
            None,
            Some("C:\\Users\\u\\.nibi\\"),
            "win32",
            Path::new("/tmp"),
            0,
        );
        assert!(base.starts_with(r"\\.\pipe\nibi-cua-helper-"));
        assert_eq!(
            base,
            r"\\.\pipe\nibi-cua-helper-default"
                .replace("default", base.rsplit('-').next().unwrap())
        );
        let with_slash = resolve_stable_broker_socket_path(
            None,
            Some("C:/Users/u/.nibi/"),
            "win32",
            Path::new("/tmp"),
            0,
        );
        assert_eq!(base, with_slash, "normalized root must hash identically");
        assert_eq!(
            resolve_stable_broker_socket_path(
                Some(" custom-pipe "),
                Some("/x"),
                "win32",
                Path::new("/tmp"),
                0
            ),
            "custom-pipe"
        );
        let unix = resolve_stable_broker_socket_path(None, None, "darwin", Path::new("/tmp"), 501);
        assert!(unix.contains("nibi-cua-501"), "{unix}");
        assert!(unix.ends_with("helper-default.sock"), "{unix}");
    }

    #[test]
    fn operation_tracker_matches_legacy_activation_rules() {
        let mut tracker = CuaOperationTracker::new();
        let ws = workspace();
        let batch = tracker.accept(&ws, &event(1, "turn-started", json!({"turnId": "t1"})));
        assert!(!tracker.has_active_turn());
        assert_eq!(batch.pip_events[0].kind, CuaPipEventKind::TurnStarted);

        // 非 CUA tool-scheduled 不会激活
        let batch = tracker.accept(
            &ws,
            &event(
                2,
                "tool-scheduled",
                json!({"turnId": "t1", "toolCallId": "c1", "computerUse": false}),
            ),
        );
        assert!(batch.states.is_empty());
        let batch = tracker.accept(
            &ws,
            &event(
                3,
                "tool-started",
                json!({"turnId": "t1", "toolCallId": "c1"}),
            ),
        );
        assert!(batch.states.is_empty());
        assert!(!tracker.has_active_turn());

        // scheduled(computerUse)+started 才激活
        tracker.accept(
            &ws,
            &event(
                4,
                "tool-scheduled",
                json!({"turnId": "t1", "toolCallId": "c2", "computerUse": true}),
            ),
        );
        let batch = tracker.accept(
            &ws,
            &event(
                5,
                "tool-started",
                json!({"turnId": "t1", "toolCallId": "c2"}),
            ),
        );
        assert!(tracker.has_active_turn());
        assert!(batch.became_active);
        assert_eq!(batch.states.len(), 1);
        assert!(batch.states[0].active);
        assert_eq!(batch.states[0].workspace_identity.as_deref(), Some("id:ws"));

        // 重复事件 ID 丢弃
        let duplicate = tracker.accept(
            &ws,
            &event(
                5,
                "tool-started",
                json!({"turnId": "t1", "toolCallId": "c2"}),
            ),
        );
        assert!(duplicate.states.is_empty());

        // 同 turn 新 cell 刷新 active
        tracker.accept(
            &ws,
            &event(
                6,
                "tool-scheduled",
                json!({"turnId": "t1", "toolCallId": "c3", "computerUse": true}),
            ),
        );
        let refresh = tracker.accept(
            &ws,
            &event(
                7,
                "tool-started",
                json!({"turnId": "t1", "toolCallId": "c3"}),
            ),
        );
        assert_eq!(refresh.active_count, 1);
        assert!(refresh.states[0].active);

        // 迟到旧事件不复活已结束 turn
        let done = tracker.accept(&ws, &event(8, "turn-completed", json!({"turnId": "t1"})));
        assert!(done.became_idle);
        assert!(!done.states[0].active);
        assert_eq!(done.pip_events[0].outcome, Some("completed"));
        let late = tracker.accept(
            &ws,
            &event(
                9,
                "tool-started",
                json!({"turnId": "t1", "toolCallId": "c3"}),
            ),
        );
        assert!(late.states.is_empty());
        assert!(!tracker.has_active_turn());

        // 新 turn 替换旧 turn；session-closed 即使 seq=0 也要清空
        tracker.accept(&ws, &event(10, "turn-started", json!({"turnId": "t2"})));
        tracker.accept(
            &ws,
            &event(
                11,
                "tool-scheduled",
                json!({"turnId": "t2", "toolCallId": "c4", "computerUse": true}),
            ),
        );
        tracker.accept(
            &ws,
            &event(
                12,
                "tool-started",
                json!({"turnId": "t2", "toolCallId": "c4"}),
            ),
        );
        assert!(tracker.has_active_turn());
        let closed = tracker.accept(
            &ws,
            &json!({"eventId": "close-1", "sequenceNumber": 0, "sessionId": "s1", "timestamp": 9, "kind": "session-closed"}),
        );
        assert!(!tracker.has_active_turn());
        assert!(closed.became_idle);
        assert_eq!(closed.pip_events[0].kind, CuaPipEventKind::SessionClosed);
    }

    #[test]
    fn indicator_overlay_state_and_bounds() {
        let mut indicator = CuaIndicatorState::new();
        let state = CuaOperationState {
            active: true,
            session_id: "s1".to_owned(),
            turn_id: "t1".to_owned(),
            workspace_path: "C:/ws".to_owned(),
            workspace_identity: None,
        };
        indicator.handle_operation_state("host", 1_000, &state);
        let snapshot = indicator.snapshot(1_000);
        assert!(snapshot.banner_visible);
        assert_eq!(snapshot.active_turns, 1);
        // 30s 自动隐藏
        indicator.tick(31_001);
        assert!(!indicator.banner_visible(31_001));

        // activity：nativeCursor=false 显示自有光标；5s 自动隐藏
        let activity = activity_event_from_snapshot(
            Some(
                &json!({"active": true, "session_id": "s1", "action": "left_click", "x": 10.0, "y": 20.0}),
            ),
            2_000,
        );
        assert_eq!(activity.action, "left_click");
        assert_eq!(activity_dedupe_key(&activity), "1:left_click::10:20:0");
        indicator.handle_activity(2_000, activity.clone());
        let snapshot = indicator.snapshot(2_000);
        assert!(snapshot.banner_visible);
        assert_eq!(snapshot.cursor, Some((10.0, 20.0)));
        assert!(snapshot.cursor_label.is_none());
        indicator.tick(7_001);
        assert_eq!(indicator.snapshot(7_001).cursor, None);
        assert!(!indicator.banner_visible(7_001));

        // nativeCursor=true 不画自有光标，只在有 summary 时显示旁注
        let native = activity_event_from_snapshot(
            Some(&json!({
                "active": true,
                "action": "left_click",
                "x": 30.0,
                "y": 40.0,
                "summary": "点击「7」",
                "native_cursor": true
            })),
            8_000,
        );
        indicator.handle_activity(8_000, native);
        let snapshot = indicator.snapshot(8_000);
        assert!(snapshot.cursor.is_none());
        assert_eq!(
            snapshot.cursor_label,
            Some((30.0, 40.0, "点击「7」".to_owned()))
        );
        let idle = activity_event_from_snapshot(Some(&json!({"active": false})), 9_000);
        assert_eq!(idle.action, "idle");
        indicator.handle_activity(9_000, idle);
        assert!(!indicator.banner_visible(9_000));

        let work = OverlayRect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let cursor = cursor_window_bounds((-100.0, 1090.0), work);
        assert_eq!(cursor.x, 0.0);
        assert_eq!(cursor.y, 1080.0 - CURSOR_OVERLAY_SIZE);
        assert_eq!(cursor.width, CURSOR_OVERLAY_SIZE);
        let label = cursor_label_bounds((1910.0, 1070.0), work);
        assert_eq!(label.x, 1920.0 - CURSOR_LABEL_WIDTH);
        assert_eq!(label.y, 1080.0 - CURSOR_LABEL_HEIGHT);
        let label = cursor_label_bounds((100.0, 100.0), work);
        assert_eq!(label.x, 100.0 + CURSOR_LABEL_GAP);
        assert_eq!(label.y, 100.0 + CURSOR_LABEL_GAP);
        let tiny = OverlayRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        };
        let cursor = cursor_window_bounds((5.0, 5.0), tiny);
        assert_eq!(cursor.x, 10.0 - CURSOR_OVERLAY_SIZE / 2.0);
    }

    #[test]
    fn permission_status_observation_and_onboarding_machine() {
        let status = parse_broker_permission_status(&json!({
            "grant_owner": "NIBI Computer Use",
            "accessibility": "stale",
            "accessibility_probe_ok": false,
            "screen_recording": "denied"
        }))
        .expect("status");
        assert_eq!(status.accessibility, CuaPermissionState::Stale);
        assert_eq!(
            required_permissions_for_status(&status),
            vec![
                CuaPermissionKind::Accessibility,
                CuaPermissionKind::ScreenRecording
            ]
        );

        let observation = parse_permission_observation(&json!({
            "schemaVersion": 1,
            "eventId": "e1",
            "eventSeq": 3,
            "occurredAt": 1000,
            "sessionId": "s1",
            "turnId": "t1",
            "toolCallId": "call1",
            "permissionStatus": {
                "schemaVersion": 1,
                "platform": "darwin",
                "grantOwner": "NIBI Computer Use",
                "accessibility": "denied",
                "screenRecording": "unknown"
            }
        }))
        .expect("observation");
        assert_eq!(
            observation.missing_permissions(),
            vec![CuaPermissionKind::Accessibility]
        );
        assert_eq!(observation.dedupe_key("ws"), "ws\0s1\0t1\0accessibility");
        assert!(
            parse_permission_observation(&json!({
                "schemaVersion": 1,
                "eventId": "e1",
                "eventSeq": 3,
                "occurredAt": 1000,
                "sessionId": "s1",
                "toolCallId": "call1",
                "permissionStatus": {
                    "schemaVersion": 1,
                    "platform": "darwin",
                    "grantOwner": "NIBI Computer Use",
                    "accessibility": "granted",
                    "screenRecording": "granted"
                }
            }))
            .is_err(),
            "observations without missing permissions are rejected"
        );

        let mut manager = CuaPermissionOnboardingManager::new();
        let non_mac = manager.begin("win32", "win", Some("op1"), "id1", None, None);
        assert!(
            matches!(non_mac, CuaOnboardingStep::Complete(result) if result.error.as_deref() == Some("NIBI Computer Use permissions are only available on macOS."))
        );

        // 两项都缺：固定顺序 accessibility → screen_recording
        let first = manager.begin(
            "darwin",
            "window-1",
            Some("op-1"),
            "helper-id",
            Some(CuaPermissionKind::ScreenRecording),
            Some(&[
                CuaPermissionKind::ScreenRecording,
                CuaPermissionKind::Accessibility,
            ]),
        );
        let CuaOnboardingStep::OpenSettings {
            session_id,
            permission,
            url,
        } = first
        else {
            panic!("expected OpenSettings");
        };
        assert_eq!(permission, CuaPermissionKind::Accessibility);
        assert!(url.contains("Privacy_Accessibility"));

        // 同一 participant + operationId 重复调用被拒
        let duplicate = manager.begin(
            "darwin",
            "window-1",
            Some("op-1"),
            "helper-id",
            Some(CuaPermissionKind::Accessibility),
            None,
        );
        match duplicate {
            CuaOnboardingStep::Complete(result) => {
                assert!(!result.success);
                assert!(result.canceled);
                assert_eq!(
                    result.error.as_deref(),
                    Some("duplicate CUA permission onboarding operation id")
                );
            }
            _ => panic!("expected duplicate complete"),
        }

        // 第二窗口加入同一 identity 会话（合并所需权限）
        let joined = manager.begin(
            "darwin",
            "window-2",
            Some("op-2"),
            "helper-id",
            Some(CuaPermissionKind::Accessibility),
            None,
        );
        assert!(
            matches!(joined, CuaOnboardingStep::OpenSettings { ref permission, .. } if *permission == CuaPermissionKind::Accessibility)
        );

        let second = manager
            .settings_returned(&session_id, "window-1")
            .expect("step");
        match second {
            CuaOnboardingStep::OpenSettings {
                permission, url, ..
            } => {
                assert_eq!(permission, CuaPermissionKind::ScreenRecording);
                assert!(url.contains("Privacy_ScreenCapture"));
            }
            _ => panic!("expected second stage"),
        }

        let done = manager
            .settings_returned(&session_id, "window-1")
            .expect("complete");
        let CuaOnboardingStep::Complete(result) = done else {
            panic!("expected complete");
        };
        assert!(result.success);
        assert!(result.returned_from_settings);
        assert_eq!(result.restart_helper_after_return, Some(true));
        // 第二 participant 也能拿到自己的完成结果
        let done2 = manager
            .settings_returned(&session_id, "window-2")
            .expect("complete 2");
        let CuaOnboardingStep::Complete(result2) = done2 else {
            panic!("expected complete 2");
        };
        assert!(result2.success);
        assert_eq!(result2.restart_helper_after_return, Some(true));
        // 重复取结果 => restart=false（同一 renderer 只负责一次）
        let repeat = manager
            .take_completed_result(&session_id, "window-1")
            .expect("repeat");
        assert_eq!(repeat.restart_helper_after_return, Some(false));
        let repeat2 = manager
            .take_completed_result(&session_id, "window-2")
            .expect("repeat2");
        assert_eq!(repeat2.restart_helper_after_return, Some(false));
        assert_eq!(manager.active_session_count(), 0);

        // 取消：只影响当前 participant，空会话清理
        let first = manager.begin("darwin", "w", Some("op-c"), "id-c", None, None);
        let CuaOnboardingStep::OpenSettings { .. } = first else {
            panic!("open");
        };
        let canceled = manager
            .cancel_by_operation("w", "op-c", "window closed")
            .expect("cancel");
        match canceled {
            CuaOnboardingStep::Complete(result) => {
                assert!(result.canceled);
                assert_eq!(
                    result.error.as_deref(),
                    Some("permission onboarding canceled: window closed")
                );
            }
            _ => panic!("cancel result"),
        }
        assert_eq!(manager.active_session_count(), 0);
    }

    #[test]
    fn pip_focus_router_publishes_focused_sessions_only() {
        let mut router = CuaPipFocusRouter::new();
        assert!(
            router
                .update_active_session(10, Some("s1".to_owned()))
                .is_empty()
        );
        let events = router.focus_window(10);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, 10);
        assert_eq!(events[0].1.session_id.as_deref(), Some("s1"));
        assert_eq!(events[0].1.source_window_id, "window-10");
        let events = router.focus_window(20);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, 10);
        assert_eq!(events[0].1.session_id, None);
        assert_eq!(events[1].0, 20);
        assert_eq!(events[1].1.session_id, None);
        let events = router.update_active_session(20, Some("s2".to_owned()));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.session_id.as_deref(), Some("s2"));
        let events = router.update_active_session(10, Some("s9".to_owned()));
        assert!(events.is_empty(), "unfocused window updates are silent");
        let events = router.blur_window(20);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].1.session_id, None);
        let events = router.focus_window(10);
        assert_eq!(events[0].1.session_id.as_deref(), Some("s9"));
        let events = router.remove_window(10);
        assert_eq!(events[0].1.session_id, None);
    }

    #[test]
    fn broker_protocol_parses_requests_and_responses() {
        let line = broker_request_line("req-1", "helper_activity", &json!({}));
        let (id, method, params) = parse_broker_request_line(&line).expect("request");
        assert_eq!(id, json!("req-1"));
        assert_eq!(method, "helper_activity");
        assert_eq!(params, json!({}));
        assert!(parse_broker_request_line(r#"{"id":"1","method":"rm_rf","params":{}}"#).is_err());
        assert!(is_read_only_broker_method("helper_activity"));
        assert!(!is_read_only_broker_method("left_click"));

        let result =
            parse_broker_response_line(r#"{"id":"req-1","ok":true,"result":{"pid":42}}"#, "req-1")
                .expect("response");
        assert_eq!(result["pid"], 42);
        let error = parse_broker_response_line(
            r#"{"id":"req-1","ok":false,"error":{"code":"CONTROLLER_BUSY","message":"busy","details":{"owner":"s2"}}}"#,
            "req-1",
        )
        .expect_err("error");
        assert_eq!(error.code.as_deref(), Some("CONTROLLER_BUSY"));
        assert_eq!(
            error
                .details
                .as_ref()
                .and_then(|value| value.get("owner"))
                .and_then(Value::as_str),
            Some("s2")
        );
        assert!(
            parse_broker_response_line(r#"{"id":"other","ok":true,"result":1}"#, "req-1").is_err()
        );

        let snapshot = activity_event_from_snapshot(
            Some(
                &json!({"active": true, "session_id": "s", "action": "type", "x": 1, "y": 2, "native_cursor": true, "summary": " 输入「a」 ", "at": 123}),
            ),
            999,
        );
        assert_eq!(snapshot.at, 123);
        assert_eq!(snapshot.summary.as_deref(), Some("输入「a」"));
        assert!(snapshot.native_cursor);
        let default_event = activity_event_from_snapshot(None, 555);
        assert_eq!(default_event.action, "idle");
        assert_eq!(default_event.at, 555);

        // 不存在端点不阻塞：连接失败应映射为 unavailable（Windows 命名管道或 Unix ENOENT）
        let socket = if cfg!(windows) {
            r"\\.\pipe\nibi-cua-test-definitely-missing"
        } else {
            "/tmp/nibi-cua-test-definitely-missing.sock"
        };
        let failure = call_broker_method(
            socket,
            "helper_health",
            &json!({}),
            Duration::from_millis(500),
        )
        .expect_err("missing socket");
        assert!(
            matches!(
                failure,
                BrokerCallError::Unavailable(_) | BrokerCallError::Timeout(_)
            ),
            "unexpected failure: {failure:?}"
        );
    }

    #[test]
    fn background_delivery_and_subagent_policy() {
        assert_eq!(
            parse_delivery_mode(&json!({})).expect("default"),
            CuaDeliveryMode::Background
        );
        assert_eq!(
            parse_delivery_mode(&json!({"delivery_mode": "foreground"})).expect("fg"),
            CuaDeliveryMode::Foreground
        );
        assert!(parse_delivery_mode(&json!({"delivery_mode": "auto"})).is_err());
        assert_eq!(
            resolve_perform_action_delivery_mode(&json!({"action": "File > Save"})).expect("menu"),
            CuaDeliveryMode::Foreground
        );
        assert_eq!(
            resolve_perform_action_delivery_mode(&json!({"action": "File -> Save"}))
                .expect("arrow"),
            CuaDeliveryMode::Foreground
        );
        assert_eq!(
            resolve_perform_action_delivery_mode(
                &json!({"action": "File > Save", "delivery_mode": "background"})
            )
            .expect("explicit"),
            CuaDeliveryMode::Background
        );
        let receipt = ambiguous_action_receipt("left_click", CuaDeliveryMode::Background);
        assert_eq!(receipt["action_sent"], true);
        assert_eq!(receipt["dispatch_status"], "possibly_sent");
        assert!(background_escalation_note(CuaDeliveryMode::Background, "unchanged").is_some());
        assert!(background_escalation_note(CuaDeliveryMode::Foreground, "unchanged").is_none());
        assert!(background_escalation_note(CuaDeliveryMode::Background, "changed").is_none());
        assert_eq!(
            success_action_receipt("left_click", CuaDeliveryMode::Background)["dispatch_status"],
            "sent"
        );

        assert!(subagent_runtime_denied("subagent"));
        assert!(!subagent_runtime_denied("main"));
        assert_eq!(
            subagent_runtime_error().code.as_deref(),
            Some("SUBAGENT_NOT_ALLOWED")
        );
        assert!(matches_official_cua_server_name("mcp__computer-use"));
        assert!(matches_official_cua_server_name("mcp__computer_use__click"));
        assert!(matches_official_cua_tool_name(
            "mcp__computer-use__left_click"
        ));
        assert!(!matches_official_cua_server_name("mcp__node_repl"));
        let admission =
            subagent_admission_error(Some("mcp__computer-use"), None, None).expect("denied");
        assert_eq!(admission["code"], SUBAGENT_ERROR_CODE);
        assert_eq!(admission["message"], SUBAGENT_ERROR_MESSAGE);
        let admission =
            subagent_admission_error(None, Some("mcp__computer_use__type"), None).expect("denied");
        assert_eq!(admission["mcpTool"], "mcp__computer_use__type");
        let admission = subagent_admission_error(None, None, Some("computer-use")).expect("denied");
        assert_eq!(admission["skill"], "computer-use");
        assert!(
            subagent_admission_error(Some("node_repl"), Some("mcp__node_repl__js"), Some("docs"))
                .is_none()
        );
    }

    #[test]
    fn windows_runtime_manifest_validation_and_tamper_detection() {
        let root = temp_root("win-runtime");
        let resources = root.join("resources");
        let runtime_root = resources.join("tools").join("cua-helper");
        fs::create_dir_all(runtime_root.join("helper")).expect("runtime dirs");
        let entry = b"helper entry";
        let addon = b"native addon";
        fs::write(runtime_root.join("helper").join("main.js"), entry).expect("entry");
        fs::write(runtime_root.join("helper").join("addon.node"), addon).expect("addon");
        let manifest = json!({
            "schemaVersion": 1,
            "packageName": "@nibi/cua",
            "packageVersion": "0.7.0",
            "platform": "win32",
            "arch": "x64",
            "electronVersion": "39.0.0",
            "entry": "helper/main.js",
            "addon": "helper/addon.node",
            "sha256": {
                "entry": crate::preinstalled_tools::sha256_hex(entry),
                "addon": crate::preinstalled_tools::sha256_hex(addon)
            }
        });
        fs::write(
            runtime_root.join("runtime-manifest.json"),
            manifest.to_string(),
        )
        .expect("manifest");
        let runtime = resolve_windows_cua_runtime(
            "win32",
            None,
            Some(&resources),
            "x64",
            Some("39.0.0"),
            "C:\\Users\\demo\\nibi.exe",
        )
        .expect("runtime");
        assert_eq!(runtime.command, "C:\\Users\\demo\\nibi.exe");
        assert!(runtime.entry_path.ends_with("main.js"));
        assert!(runtime.addon_path.ends_with("addon.node"));
        assert_eq!(
            runtime.command_env,
            vec![("ELECTRON_RUN_AS_NODE".to_owned(), "1".to_owned())]
        );

        // 配方 JSON 往返
        let recipe = windows_helper_recipe(&runtime, Some(1234));
        let raw = recipe.to_json().to_string();
        let parsed = parse_helper_recipe(&raw).expect("recipe");
        assert_eq!(parsed, recipe);
        assert_eq!(parsed.host_pid, Some(1234));

        // 错误：不支持的平台 / 缺 resources / 版本不兼容 / 摘要不匹配
        assert_eq!(
            resolve_windows_cua_runtime(
                "darwin",
                None,
                Some(&resources),
                "x64",
                Some("39.0.0"),
                "nibi"
            )
            .expect_err("platform")
            .reason,
            WindowsCuaRuntimeReason::UnsupportedPlatform
        );
        assert_eq!(
            resolve_windows_cua_runtime("win32", None, None, "x64", Some("39.0.0"), "nibi")
                .expect_err("resources")
                .reason,
            WindowsCuaRuntimeReason::MissingResourcesPath
        );
        assert_eq!(
            resolve_windows_cua_runtime(
                "win32",
                None,
                Some(&resources),
                "arm64",
                Some("39.0.0"),
                "nibi"
            )
            .expect_err("arch")
            .reason,
            WindowsCuaRuntimeReason::IncompatibleRuntimeManifest
        );
        fs::write(runtime_root.join("helper").join("main.js"), b"tampered").expect("tamper");
        assert_eq!(
            resolve_windows_cua_runtime(
                "win32",
                None,
                Some(&resources),
                "x64",
                Some("39.0.0"),
                "nibi"
            )
            .expect_err("tamper")
            .reason,
            WindowsCuaRuntimeReason::ArtifactIntegrityMismatch
        );
        let _ = fs::remove_dir_all(root);

        // dev root（package.json 契约）
        let dev_root = temp_root("cua-dev");
        fs::create_dir_all(dev_root.join("helper")).expect("dev dirs");
        fs::write(dev_root.join("helper").join("main.js"), b"dev").expect("main");
        fs::write(dev_root.join("helper").join("addon.node"), b"addon").expect("addon");
        fs::write(
            dev_root.join("package.json"),
            json!({
                "name": "@nibi/cua",
                "nibiCuaRuntime": {"schema": 1, "windows": {"entry": "helper/main.js", "nativeAddon": "helper/addon.node"}}
            })
            .to_string(),
        )
        .expect("package");
        let dev = resolve_windows_cua_runtime(
            "win32",
            Some(&dev_root.to_string_lossy()),
            None,
            "x64",
            None,
            "node",
        )
        .expect("dev runtime");
        assert!(dev.entry_path.ends_with("main.js"));
        fs::write(dev_root.join("package.json"), r#"{"name":"other"}"#).expect("bad package");
        assert_eq!(
            resolve_windows_cua_runtime(
                "win32",
                Some(&dev_root.to_string_lossy()),
                None,
                "x64",
                None,
                "node"
            )
            .expect_err("invalid package")
            .reason,
            WindowsCuaRuntimeReason::InvalidPackage
        );
        assert_eq!(
            resolve_windows_cua_runtime("win32", Some("relative/root"), None, "x64", None, "node")
                .expect_err("not abs")
                .reason,
            WindowsCuaRuntimeReason::DevelopmentRootNotAbsolute
        );
        let _ = fs::remove_dir_all(dev_root);
    }

    #[test]
    fn helper_handshake_validation_and_kernel_env_injection() {
        let transport = parse_helper_handshake(&json!({
            "protocol": WINDOWS_DEV_HELPER_PROTOCOL,
            "type": "transport_ready",
            "socketPath": "\\\\.\\pipe\\p",
            "pid": 42
        }))
        .expect("handshake");
        assert!(validate_helper_handshake(&transport, "\\\\.\\pipe\\p", 42).is_ok());
        assert!(validate_helper_handshake(&transport, "\\\\.\\pipe\\other", 42).is_err());
        assert!(validate_helper_handshake(&transport, "\\\\.\\pipe\\p", 7).is_err());
        let error = parse_helper_handshake(&json!({
            "protocol": WINDOWS_DEV_HELPER_PROTOCOL,
            "type": "error",
            "message": "engine load failed"
        }))
        .expect("error");
        assert!(validate_helper_handshake(&error, "x", 1).is_err());
        assert!(parse_helper_handshake(&json!({"protocol": "other", "type": "ready"})).is_none());

        // node 解析与 CUA env 注入
        let root = temp_root("kernel-env");
        let fake_exe = root.join("nibi-desktop-gpui.exe");
        fs::write(&fake_exe, b"exe").expect("exe");
        let node = root.join(if cfg!(windows) { "node.exe" } else { "node" });
        fs::write(&node, b"node").expect("node");
        let dev_root = root.join("dev-cua");
        fs::create_dir_all(dev_root.join("helper")).expect("dev dirs");
        fs::write(dev_root.join("helper").join("main.js"), b"dev").expect("main");
        fs::write(dev_root.join("helper").join("addon.node"), b"addon").expect("addon");
        fs::write(
            dev_root.join("package.json"),
            json!({
                "name": "@nibi/cua",
                "nibiCuaRuntime": {"schema": 1, "windows": {"entry": "helper/main.js", "nativeAddon": "helper/addon.node"}}
            })
            .to_string(),
        )
        .expect("package");
        let storage = root.join("data").join(".nibi");
        fs::create_dir_all(&storage).expect("storage");
        let env = vec![
            (
                DEV_ROOT_ENV.to_owned(),
                dev_root.to_string_lossy().into_owned(),
            ),
            (PRODUCT_HELPER_ENV.to_owned(), "1".to_owned()),
        ];
        let input = CuaKernelEnvInput {
            env: &env,
            platform: "win32",
            arch: "x64",
            storage_root: &storage,
            current_exe: &fake_exe,
            resources_path: None,
            electron_version: None,
            cua_enabled: true,
            browser_broker: false,
            host_pid: 777,
        };
        let kernel_env = compute_cua_kernel_env(&input);
        let map: BTreeMap<_, _> = kernel_env.vars.iter().cloned().collect();
        assert_eq!(map.get(HOST_NODE_REPL_ENV).map(String::as_str), Some("1"));
        assert_eq!(
            map.get(NODE_EXEC_PATH_ENV).map(String::as_str),
            Some(node.to_string_lossy().as_ref())
        );
        assert!(
            map.get(BROKER_SOCKET_ENV)
                .expect("socket")
                .starts_with(r"\\.\pipe\nibi-cua-helper-")
        );
        assert_eq!(map.get(PLUGIN_AUTHORITY_ENV).expect("authority").len(), 32);
        let recipe =
            parse_helper_recipe(map.get(WIN_HELPER_RECIPE_ENV).expect("recipe")).expect("recipe");
        assert_eq!(recipe.host_pid, Some(777));
        assert!(recipe.root.ends_with("dev-cua"));
        assert!(!map.contains_key(BROKER_UNAVAILABLE_ENV));

        // 应用后清除继承值（模拟父进程残留的半组凭据）
        let mut stale = kernel_env.clone();
        stale.vars.retain(|(key, _)| key != BROKER_SOCKET_ENV);
        let merged = merge_kernel_env(
            vec![
                (BROKER_SOCKET_ENV.to_owned(), "stale-pipe".to_owned()),
                ("KEEP_ME".to_owned(), "1".to_owned()),
            ],
            &stale,
        );
        assert!(
            !merged
                .iter()
                .any(|(key, value)| key == BROKER_SOCKET_ENV && value == "stale-pipe")
        );
        assert!(!merged.iter().any(|(key, _)| key == BROKER_SOCKET_ENV));
        assert!(
            merged
                .iter()
                .any(|(key, value)| key == HOST_NODE_REPL_ENV && value == "1")
        );
        assert!(merged.iter().any(|(key, _)| key == "KEEP_ME"));
        let mut command = Command::new(if cfg!(windows) { "cmd" } else { "true" });
        apply_kernel_env(&mut command, &kernel_env);

        // recipe 不可解析时 fail-closed 写入 unavailable
        let broken = CuaKernelEnvInput {
            env: &[(DEV_ROOT_ENV.to_owned(), "relative".to_owned())],
            platform: "win32",
            arch: "x64",
            storage_root: &storage,
            current_exe: &fake_exe,
            resources_path: None,
            electron_version: None,
            cua_enabled: true,
            browser_broker: false,
            host_pid: 1,
        };
        let kernel_env = compute_cua_kernel_env(&broken);
        let map: BTreeMap<_, _> = kernel_env.vars.iter().cloned().collect();
        assert!(map.contains_key(BROKER_UNAVAILABLE_ENV));
        assert!(!map.contains_key(BROKER_SOCKET_ENV));
        assert!(!kernel_env.warnings.is_empty());
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn pure_rust_kernel_env_provisions_native_broker_without_electron_or_node() {
        let root = temp_root("pure-rust-cua");
        let fake_exe = root.join("nibi-desktop-gpui.exe");
        fs::write(&fake_exe, b"exe").expect("exe");
        let resources = root.join("resources");
        fs::create_dir_all(&resources).expect("resources");
        let storage = root.join("data").join(".nibi");
        fs::create_dir_all(&storage).expect("storage");

        // Zero Node, zero Electron Helper, packaged resources dir present on Windows (with browser broker).
        let win_input = CuaKernelEnvInput {
            env: &[],
            platform: "win32",
            arch: "x64",
            storage_root: &storage,
            current_exe: &fake_exe,
            resources_path: Some(&resources),
            electron_version: None,
            cua_enabled: true,
            browser_broker: true,
            host_pid: 4242,
        };
        let win_env = compute_cua_kernel_env(&win_input);
        let win_map: BTreeMap<_, _> = win_env.vars.iter().cloned().collect();
        assert_eq!(
            win_map.get(NATIVE_RUST_BROKER_ENV).map(String::as_str),
            Some("1")
        );
        assert_eq!(
            win_map.get(HOST_BROWSER_BROKER_ENV).map(String::as_str),
            Some("1")
        );
        assert!(
            win_map
                .get(BROKER_SOCKET_ENV)
                .expect("win32 socket")
                .starts_with(r"\\.\pipe\nibi-cua-helper-")
        );
        let win_authority = win_map.get(PLUGIN_AUTHORITY_ENV).expect("win32 authority");
        assert_eq!(win_authority.len(), 32);
        assert!(native_broker::verify_plugin_authority(
            win_authority,
            Some(win_authority)
        ));
        assert!(!win_map.contains_key(BROKER_UNAVAILABLE_ENV));
        assert!(!win_map.contains_key(WIN_HELPER_RECIPE_ENV));
        assert!(!win_map.contains_key(HOST_NODE_REPL_ENV));
        assert!(
            win_env.warnings.is_empty(),
            "pure-Rust GPUI mode must not warn: {:?}",
            win_env.warnings
        );

        // macOS pure-Rust GPUI mode also provisions native broker without Electron/Node.
        let mac_input = CuaKernelEnvInput {
            env: &[],
            platform: "darwin",
            arch: "arm64",
            storage_root: &storage,
            current_exe: &fake_exe,
            resources_path: Some(&resources),
            electron_version: None,
            cua_enabled: true,
            browser_broker: false,
            host_pid: 4242,
        };
        let mac_env = compute_cua_kernel_env(&mac_input);
        let mac_map: BTreeMap<_, _> = mac_env.vars.iter().cloned().collect();
        assert_eq!(
            mac_map.get(NATIVE_RUST_BROKER_ENV).map(String::as_str),
            Some("1")
        );
        assert!(
            mac_map
                .get(BROKER_SOCKET_ENV)
                .expect("darwin socket")
                .ends_with(".sock")
        );
        assert_eq!(
            mac_map
                .get(PLUGIN_AUTHORITY_ENV)
                .expect("darwin authority")
                .len(),
            32
        );
        assert!(!mac_map.contains_key(BROKER_UNAVAILABLE_ENV));
        assert!(mac_env.warnings.is_empty());

        // Legacy Electron mode (electron_version = Some) without helper still fails closed.
        let legacy_missing = CuaKernelEnvInput {
            env: &[],
            platform: "win32",
            arch: "x64",
            storage_root: &storage,
            current_exe: &fake_exe,
            resources_path: Some(&resources),
            electron_version: Some("39.0.0"),
            cua_enabled: true,
            browser_broker: false,
            host_pid: 4242,
        };
        let legacy_env = compute_cua_kernel_env(&legacy_missing);
        let legacy_map: BTreeMap<_, _> = legacy_env.vars.iter().cloned().collect();
        assert!(legacy_map.contains_key(BROKER_UNAVAILABLE_ENV));
        assert!(!legacy_map.contains_key(NATIVE_RUST_BROKER_ENV));
        assert!(!legacy_env.warnings.is_empty());

        // `merge_kernel_env` scrubs stale inherited native Rust broker & host MCP keys.
        let empty = CuaKernelEnv {
            vars: Vec::new(),
            warnings: Vec::new(),
        };
        let merged = merge_kernel_env(
            vec![
                (NATIVE_RUST_BROKER_ENV.to_owned(), "1".to_owned()),
                (HOST_RUST_MCP_ENV.to_owned(), "1".to_owned()),
                (
                    RUST_MCP_EXEC_PATH_ENV.to_owned(),
                    "/stale/nibi-rs".to_owned(),
                ),
                ("KEEP_OTHER".to_owned(), "ok".to_owned()),
            ],
            &empty,
        );
        assert!(!merged.iter().any(|(key, _)| key == NATIVE_RUST_BROKER_ENV));
        assert!(!merged.iter().any(|(key, _)| key == HOST_RUST_MCP_ENV));
        assert!(!merged.iter().any(|(key, _)| key == RUST_MCP_EXEC_PATH_ENV));
        assert!(merged.iter().any(|(key, _)| key == "KEEP_OTHER"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn composer_entry_visibility_requires_all_four_gates() {
        assert!(composer_entry_visible_for(
            false,
            &CuaOsSupport::Supported,
            "win32",
            true
        ));
        assert!(composer_entry_visible_for(
            false,
            &CuaOsSupport::Supported,
            "darwin",
            true
        ));
        assert!(!composer_entry_visible_for(
            true,
            &CuaOsSupport::Supported,
            "win32",
            true
        ));
        assert!(!composer_entry_visible_for(
            false,
            &CuaOsSupport::NotApplicable,
            "linux",
            true
        ));
        assert!(!composer_entry_visible_for(
            false,
            &CuaOsSupport::MacosBelowMinimum {
                minimum_macos: "12.0",
                current_macos: "11.7".to_owned()
            },
            "darwin",
            true
        ));
        assert!(!composer_entry_visible_for(
            false,
            &CuaOsSupport::Supported,
            "win32",
            false
        ));
    }
}
