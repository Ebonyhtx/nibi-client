//! Pure-Rust Computer Use Permission & Native Screen/Input Broker.
//!
//! Provides a self-contained NDJSON protocol dispatcher and loopback TCP server
//! for GPUI Desktop without requiring Node.js or an Electron Helper subprocess:
//! - Constant-time `pluginAuthority` verification (fail-closed on missing/mismatched tokens);
//! - Permission gating integrated with [`super::CuaPermissionStatus`];
//! - Explicit `allow_live_os_input` safety guard (defaults to `false` for dry-run/CI verification);
//! - Native Win32 GDI screen capture (`GetSystemMetrics`/`GetDC`/`CreateCompatibleDC`/
//!   `CreateCompatibleBitmap`/`BitBlt`/`GetDIBits` -> PNG base64) on Windows with deterministic
//!   synthetic PNG fallback when headless/0x0 or on non-Windows hosts;
//! - Native Win32 cursor positioning (`SetCursorPos`) when explicitly armed on Windows, and
//!   structured dry-run receipts / `capability_unavailable` errors for input actions.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use base64::Engine as _;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use serde_json::{Map, Value, json};

use super::{
    BrokerError, CuaPermissionKind, CuaPermissionState, CuaPermissionStatus, now_millis,
    required_permissions_for_status,
};

pub const NATIVE_BROKER_PROTOCOL_VERSION: &str = "nibi-cua-native/v1";
pub const MAX_BROKER_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_TYPE_TEXT_LEN: usize = 4_096;
pub const MAX_SCREENSHOT_DIMENSION: u32 = 8_192;
const DEFAULT_SYNTHETIC_WIDTH: u32 = 64;
const DEFAULT_SYNTHETIC_HEIGHT: u32 = 36;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);
const CLIENT_READ_TIMEOUT: Duration = Duration::from_millis(100);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub const NATIVE_BROKER_COMMANDS: &[&str] = &[
    "ping",
    "getPermissionStatus",
    "requestAccess",
    "listDisplays",
    "cursorPosition",
    "screenshot",
    "mouseMove",
    "mouseClick",
    "mouseScroll",
    "keyPress",
    "typeText",
];

// ── Constant-Time Authority Verification ───────────────────────────────────────

/// Constant-time byte-slice comparison using XOR accumulation over the full maximum length.
pub fn constant_time_eq(expected: &[u8], provided: &[u8]) -> bool {
    let max_len = expected.len().max(provided.len());
    let diff = (0..max_len).fold(expected.len() ^ provided.len(), |acc, index| {
        let a = expected.get(index).copied().unwrap_or(0);
        let b = provided.get(index).copied().unwrap_or(0);
        acc | usize::from(std::hint::black_box(a) ^ std::hint::black_box(b))
    });
    std::hint::black_box(diff) == 0
}

/// Verifies `pluginAuthority` in constant time, failing closed on empty/missing tokens.
pub fn verify_plugin_authority(expected: &str, provided: Option<&str>) -> bool {
    let expected = expected.trim();
    if expected.is_empty() {
        return false;
    }
    let Some(provided) = provided.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    constant_time_eq(expected.as_bytes(), provided.as_bytes())
}

// ── Configuration & Permission Helpers ─────────────────────────────────────────

pub fn granted_permission_status() -> CuaPermissionStatus {
    CuaPermissionStatus {
        grant_owner: "nibi-desktop-gpui-native".to_owned(),
        accessibility: CuaPermissionState::Granted,
        screen_recording: CuaPermissionState::Granted,
    }
}

pub fn denied_permission_status() -> CuaPermissionStatus {
    CuaPermissionStatus {
        grant_owner: "nibi-desktop-gpui-native".to_owned(),
        accessibility: CuaPermissionState::Denied,
        screen_recording: CuaPermissionState::Denied,
    }
}

pub fn default_platform_permission_status() -> CuaPermissionStatus {
    #[cfg(target_os = "macos")]
    {
        denied_permission_status()
    }
    #[cfg(not(target_os = "macos"))]
    {
        granted_permission_status()
    }
}

fn current_platform_name() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCuaBrokerConfig {
    pub plugin_authority: String,
    pub permission_status: CuaPermissionStatus,
    pub allow_live_os_input: bool,
}

impl NativeCuaBrokerConfig {
    /// Creates a broker configuration defaulting to `allow_live_os_input = false` (safe dry-run).
    pub fn new(plugin_authority: impl Into<String>) -> Self {
        Self {
            plugin_authority: plugin_authority.into(),
            permission_status: default_platform_permission_status(),
            allow_live_os_input: false,
        }
    }

    pub fn with_permission_status(mut self, status: CuaPermissionStatus) -> Self {
        self.permission_status = status;
        self
    }

    pub fn with_allow_live_os_input(mut self, allow: bool) -> Self {
        self.allow_live_os_input = allow;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeDisplayInfo {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    pub primary: bool,
    pub synthetic: bool,
}

impl NativeDisplayInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "x": self.x,
            "y": self.y,
            "width": self.width,
            "height": self.height,
            "workArea": {
                "x": self.work_x,
                "y": self.work_y,
                "width": self.work_width,
                "height": self.work_height,
            },
            "primary": self.primary,
            "synthetic": self.synthetic,
        })
    }
}

#[derive(Debug, Clone)]
pub struct NativeCuaBrokerState {
    config: NativeCuaBrokerConfig,
    virtual_cursor: (i32, i32),
    access_request_count: u64,
}

impl NativeCuaBrokerState {
    pub fn new(config: NativeCuaBrokerConfig) -> Self {
        Self {
            config,
            virtual_cursor: (0, 0),
            access_request_count: 0,
        }
    }

    pub fn permission_status(&self) -> &CuaPermissionStatus {
        &self.config.permission_status
    }

    pub fn set_permission_status(&mut self, status: CuaPermissionStatus) {
        self.config.permission_status = status;
    }

    pub fn allow_live_os_input(&self) -> bool {
        self.config.allow_live_os_input
    }

    pub fn set_allow_live_os_input(&mut self, allow: bool) {
        self.config.allow_live_os_input = allow;
    }

    pub fn virtual_cursor(&self) -> (i32, i32) {
        self.virtual_cursor
    }
}

// ── PNG Encoding & Platform Backends ───────────────────────────────────────────

/// Generates a deterministic synthetic RGBA gradient frame for headless/CI/non-Windows fallback.
pub fn synthetic_rgba_frame(width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let w = width.clamp(1, MAX_SCREENSHOT_DIMENSION);
    let h = height.clamp(1, MAX_SCREENSHOT_DIMENSION);
    let capacity = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    let mut rgba = Vec::with_capacity(capacity);
    for y in 0..h {
        for x in 0..w {
            let r = (x.wrapping_mul(255) / w) as u8;
            let g = (y.wrapping_mul(255) / h) as u8;
            let b = ((x ^ y) as u8).saturating_add(32);
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    (w, h, rgba)
}

/// Encodes an RGBA8 buffer as PNG and returns `(base64_string, png_byte_length)`.
pub fn encode_rgba_png_base64(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(String, usize), String> {
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "screenshot dimensions overflow".to_owned())?;
    if rgba.len() != expected_len {
        return Err("screenshot RGBA buffer length mismatch".to_owned());
    }
    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|error| format!("PNG encoding failed: {error}"))?;
    let byte_length = png_bytes.len();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    Ok((encoded, byte_length))
}

/// Captures the live desktop screen as a PNG base64 string and byte length.
/// Returns `None` gracefully on headless displays or unsupported platforms.
pub fn capture_live_screen_png_base64() -> Option<(String, usize)> {
    let (width, height, rgba) = capture_native_screen_rgba(None)?;
    encode_rgba_png_base64(width, height, &rgba).ok()
}

fn synthetic_fallback_display() -> NativeDisplayInfo {
    NativeDisplayInfo {
        id: "display-synthetic-0".to_owned(),
        name: "Synthetic Display 1".to_owned(),
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
        work_x: 0,
        work_y: 0,
        work_width: 1280,
        work_height: 720,
        primary: true,
        synthetic: true,
    }
}

#[cfg(windows)]
fn query_native_displays() -> Vec<NativeDisplayInfo> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, MONITORINFOF_PRIMARY, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn enum_monitor_proc(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        if lparam.0 == 0 {
            return BOOL(0);
        }
        // SAFETY: `lparam` carries a valid `&mut Vec<NativeDisplayInfo>` pointer supplied by
        // `query_native_displays` for the synchronous duration of `EnumDisplayMonitors`.
        let displays = unsafe { &mut *(lparam.0 as *mut Vec<NativeDisplayInfo>) };
        let mut info = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: u32::try_from(std::mem::size_of::<MONITORINFOEXW>()).unwrap_or(0),
                ..Default::default()
            },
            szDevice: [0u16; 32],
        };
        // SAFETY: `MONITORINFOEXW` has `MONITORINFO` as its first `#[repr(C)]` field and
        // `cbSize` is set to `size_of::<MONITORINFOEXW>()`, which `GetMonitorInfoW` inspects.
        let ok = unsafe {
            GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast::<MONITORINFO>())
        };
        if ok.as_bool() {
            let rc = info.monitorInfo.rcMonitor;
            let work = info.monitorInfo.rcWork;
            let width = u32::try_from(rc.right.saturating_sub(rc.left)).unwrap_or(0);
            let height = u32::try_from(rc.bottom.saturating_sub(rc.top)).unwrap_or(0);
            let work_width = u32::try_from(work.right.saturating_sub(work.left)).unwrap_or(0);
            let work_height = u32::try_from(work.bottom.saturating_sub(work.top)).unwrap_or(0);
            if width > 0 && height > 0 {
                let nul_pos = info
                    .szDevice
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(info.szDevice.len());
                let device_name = String::from_utf16_lossy(&info.szDevice[..nul_pos]);
                let index = displays.len();
                displays.push(NativeDisplayInfo {
                    id: format!("display-{index}"),
                    name: if device_name.is_empty() {
                        format!("Display {}", index + 1)
                    } else {
                        device_name
                    },
                    x: rc.left,
                    y: rc.top,
                    width,
                    height,
                    work_x: work.left,
                    work_y: work.top,
                    work_width,
                    work_height,
                    primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
                    synthetic: false,
                });
            }
        }
        BOOL(1)
    }

    let mut displays: Vec<NativeDisplayInfo> = Vec::new();
    let lparam = LPARAM(std::ptr::from_mut(&mut displays) as isize);
    // SAFETY: `enum_monitor_proc` runs synchronously on this thread while `displays` is live.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitor_proc), lparam) };
    if !displays.is_empty() {
        return displays;
    }

    // SAFETY: `GetSystemMetrics` takes only metric index constants and has no memory preconditions.
    let (x, y, width, height) = unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            (vx, vy, vw, vh)
        } else {
            (
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
            )
        }
    };
    if let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height))
        && w > 0
        && h > 0
    {
        return vec![NativeDisplayInfo {
            id: "display-0".to_owned(),
            name: "Primary Display".to_owned(),
            x,
            y,
            width: w,
            height: h,
            work_x: x,
            work_y: y,
            work_width: w,
            work_height: h,
            primary: true,
            synthetic: false,
        }];
    }
    vec![synthetic_fallback_display()]
}

#[cfg(not(windows))]
fn query_native_displays() -> Vec<NativeDisplayInfo> {
    vec![synthetic_fallback_display()]
}

#[cfg(windows)]
fn query_native_cursor_position(fallback: (i32, i32)) -> (i32, i32, &'static str) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut point = POINT::default();
    // SAFETY: `point` is a valid, aligned, writable `POINT` struct on the stack.
    if unsafe { GetCursorPos(&mut point) }.is_ok() {
        (point.x, point.y, "win32-get-cursor-pos")
    } else {
        (fallback.0, fallback.1, "synthetic-fallback")
    }
}

#[cfg(not(windows))]
fn query_native_cursor_position(fallback: (i32, i32)) -> (i32, i32, &'static str) {
    (fallback.0, fallback.1, "synthetic-fallback")
}

#[cfg(windows)]
fn capture_native_screen_rgba(region: Option<(i32, i32, u32, u32)>) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
        SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    struct ScreenDcGuard(HDC);
    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was obtained via `GetDC(None)` and has not been released yet.
                let _ = unsafe { ReleaseDC(None, self.0) };
            }
        }
    }

    struct MemDcGuard(HDC);
    impl Drop for MemDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created via `CreateCompatibleDC` and is owned by this guard.
                let _ = unsafe { DeleteDC(self.0) };
            }
        }
    }

    struct BitmapGuard(HBITMAP);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` is deselected before drop and was created by `CreateCompatibleBitmap`.
                let _ = unsafe { DeleteObject(HGDIOBJ::from(self.0)) };
            }
        }
    }

    struct SelectedObjectGuard {
        dc: HDC,
        previous: HGDIOBJ,
    }
    impl Drop for SelectedObjectGuard {
        fn drop(&mut self) {
            if !self.dc.is_invalid() && !self.previous.is_invalid() {
                // SAFETY: Restores the previous GDI object before deleting the bitmap or memory DC.
                let _ = unsafe { SelectObject(self.dc, self.previous) };
            }
        }
    }

    let (src_x, src_y, width_i32, height_i32) = match region {
        Some((x, y, w, h)) => {
            let w_i32 = i32::try_from(w).ok()?;
            let h_i32 = i32::try_from(h).ok()?;
            (x, y, w_i32, h_i32)
        }
        None => {
            // SAFETY: `GetSystemMetrics` takes only metric index constants and has no preconditions.
            unsafe {
                let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                if vw > 0 && vh > 0 {
                    (vx, vy, vw, vh)
                } else {
                    (
                        0,
                        0,
                        GetSystemMetrics(SM_CXSCREEN),
                        GetSystemMetrics(SM_CYSCREEN),
                    )
                }
            }
        }
    };

    if width_i32 <= 0 || height_i32 <= 0 {
        return None;
    }
    let width = u32::try_from(width_i32).ok()?;
    let height = u32::try_from(height_i32).ok()?;
    if width > MAX_SCREENSHOT_DIMENSION || height > MAX_SCREENSHOT_DIMENSION {
        return None;
    }

    // SAFETY: `GetDC(None)` acquires the desktop display DC; `ScreenDcGuard` releases it on drop.
    let screen_dc = ScreenDcGuard(unsafe { GetDC(None) });
    if screen_dc.0.is_invalid() {
        return None;
    }

    // SAFETY: `screen_dc.0` is valid; `MemDcGuard` deletes the compatible DC on drop.
    let mem_dc = MemDcGuard(unsafe { CreateCompatibleDC(Some(screen_dc.0)) });
    if mem_dc.0.is_invalid() {
        return None;
    }

    // SAFETY: `screen_dc.0` is valid and `width_i32`/`height_i32` are positive.
    let bitmap = BitmapGuard(unsafe { CreateCompatibleBitmap(screen_dc.0, width_i32, height_i32) });
    if bitmap.0.is_invalid() {
        return None;
    }

    // SAFETY: Selects `bitmap.0` into `mem_dc.0`; `SelectedObjectGuard` restores `previous` first.
    let previous = unsafe { SelectObject(mem_dc.0, HGDIOBJ::from(bitmap.0)) };
    if previous.is_invalid() {
        return None;
    }
    let selected_guard = SelectedObjectGuard {
        dc: mem_dc.0,
        previous,
    };

    // SAFETY: Both DCs are valid and dimensions match the selected compatible bitmap.
    if unsafe {
        BitBlt(
            mem_dc.0,
            0,
            0,
            width_i32,
            height_i32,
            Some(screen_dc.0),
            src_x,
            src_y,
            SRCCOPY,
        )
    }
    .is_err()
    {
        return None;
    }

    // Per Win32 contract, `bitmap.0` must not be selected into a DC when calling `GetDIBits`.
    drop(selected_guard);

    let byte_len = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    let mut bgra = vec![0u8; byte_len];
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).ok()?,
            biWidth: width_i32,
            biHeight: height_i32.checked_neg()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // SAFETY: `bgra` is sized to `width * height * 4` bytes for a 32-bpp top-down DIB and
    // `bitmap.0` is deselected from `mem_dc.0`.
    let scanlines = unsafe {
        GetDIBits(
            mem_dc.0,
            bitmap.0,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if scanlines <= 0 {
        return None;
    }

    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Some((width, height, bgra))
}

#[cfg(not(windows))]
fn capture_native_screen_rgba(region: Option<(i32, i32, u32, u32)>) -> Option<(u32, u32, Vec<u8>)> {
    let _ = region;
    None
}

#[cfg(windows)]
fn execute_live_mouse_move(x: i32, y: i32) -> Result<&'static str, BrokerError> {
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

    // SAFETY: `SetCursorPos` takes screen coordinates only and has no memory preconditions.
    unsafe { SetCursorPos(x, y) }
        .map(|()| "win32-set-cursor-pos")
        .map_err(|error| {
            BrokerError::new(
                Some("os_input_failed"),
                format!("SetCursorPos failed: {error}"),
            )
        })
}

#[cfg(not(windows))]
fn execute_live_mouse_move(x: i32, y: i32) -> Result<&'static str, BrokerError> {
    let _ = (x, y);
    Err(BrokerError::new(
        Some("capability_unavailable"),
        "live mouseMove is not supported on this platform",
    ))
}

fn live_send_input_unavailable(action: &str) -> BrokerError {
    let message = if cfg!(windows) {
        format!(
            "live {action} requires Win32 SendInput (Win32_UI_Input_KeyboardAndMouse feature is not enabled in this build)"
        )
    } else {
        format!("live {action} is not supported on this platform")
    };
    BrokerError::new(Some("capability_unavailable"), message)
}

// ── Parameter Parsing & Permission Gates ───────────────────────────────────────

fn permission_denied_error(kind: CuaPermissionKind, status: &CuaPermissionStatus) -> BrokerError {
    let mut error = BrokerError::new(
        Some("permission_denied"),
        format!("missing required CUA permission: {}", kind.key()),
    );
    error.details = Some(json!({
        "missingPermission": kind.key(),
        "permissionStatus": status.to_json(),
    }));
    error
}

fn require_screen_recording_permission(state: &NativeCuaBrokerState) -> Result<(), BrokerError> {
    if state.config.permission_status.screen_recording == CuaPermissionState::Granted {
        Ok(())
    } else {
        Err(permission_denied_error(
            CuaPermissionKind::ScreenRecording,
            &state.config.permission_status,
        ))
    }
}

fn require_accessibility_permission(state: &NativeCuaBrokerState) -> Result<(), BrokerError> {
    if state.config.permission_status.accessibility == CuaPermissionState::Granted {
        Ok(())
    } else {
        Err(permission_denied_error(
            CuaPermissionKind::Accessibility,
            &state.config.permission_status,
        ))
    }
}

fn parse_required_i32(params: &Value, field: &str) -> Result<i32, BrokerError> {
    params
        .get(field)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or_else(|| {
            BrokerError::new(
                Some("invalid_params"),
                format!("field `{field}` must be a 32-bit integer"),
            )
        })
}

fn parse_optional_i32(params: &Value, field: &str) -> Result<Option<i32>, BrokerError> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .map(Some)
            .ok_or_else(|| {
                BrokerError::new(
                    Some("invalid_params"),
                    format!("field `{field}` must be a 32-bit integer"),
                )
            }),
    }
}

fn parse_optional_bool(params: &Value, field: &str) -> Result<Option<bool>, BrokerError> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(BrokerError::new(
            Some("invalid_params"),
            format!("field `{field}` must be a boolean"),
        )),
    }
}

fn parse_optional_positive_u32(
    params: &Value,
    field: &str,
    max_value: u32,
) -> Result<Option<u32>, BrokerError> {
    match params.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let parsed = value
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .filter(|&number| (1..=max_value).contains(&number))
                .ok_or_else(|| {
                    BrokerError::new(
                        Some("invalid_params"),
                        format!("field `{field}` must be an integer in 1..={max_value}"),
                    )
                })?;
            Ok(Some(parsed))
        }
    }
}

fn normalize_modifier(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some("ctrl"),
        "alt" | "option" => Some("alt"),
        "shift" => Some("shift"),
        "meta" | "cmd" | "command" | "win" | "super" => Some("meta"),
        _ => None,
    }
}

// ── Command Handlers ───────────────────────────────────────────────────────────

fn handle_ping(state: &NativeCuaBrokerState) -> Value {
    json!({
        "pong": true,
        "protocol": NATIVE_BROKER_PROTOCOL_VERSION,
        "engine": "rust-native",
        "platform": current_platform_name(),
        "allowLiveOsInput": state.config.allow_live_os_input,
        "liveMouseMoveSupported": cfg!(windows),
        "liveKeyboardAndClickSupported": false,
        "commands": NATIVE_BROKER_COMMANDS,
        "timestampMs": now_millis(),
    })
}

fn handle_get_permission_status(state: &NativeCuaBrokerState) -> Value {
    let status = &state.config.permission_status;
    let missing: Vec<&'static str> = required_permissions_for_status(status)
        .into_iter()
        .map(CuaPermissionKind::key)
        .collect();
    json!({
        "grantOwner": status.grant_owner,
        "accessibility": status.accessibility.as_str(),
        "screenRecording": status.screen_recording.as_str(),
        "grant_owner": status.grant_owner,
        "screen_recording": status.screen_recording.as_str(),
        "missingPermissions": missing,
    })
}

fn handle_request_access(
    params: &Value,
    state: &mut NativeCuaBrokerState,
) -> Result<Value, BrokerError> {
    let requested: Vec<CuaPermissionKind> = match params.get("permissions") {
        None | Some(Value::Null) => CuaPermissionKind::STAGE_ORDER.to_vec(),
        Some(Value::Array(items)) if !items.is_empty() => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let Some(kind) = item.as_str().and_then(CuaPermissionKind::parse) else {
                    return Err(BrokerError::new(
                        Some("invalid_params"),
                        "permissions must contain only `accessibility` or `screen_recording`",
                    ));
                };
                if !parsed.contains(&kind) {
                    parsed.push(kind);
                }
            }
            parsed
        }
        Some(_) => {
            return Err(BrokerError::new(
                Some("invalid_params"),
                "permissions must be a non-empty array of permission names",
            ));
        }
    };

    state.access_request_count = state.access_request_count.saturating_add(1);
    let status = &state.config.permission_status;
    let mut missing = Vec::new();
    let mut settings_urls = Vec::new();
    for kind in requested {
        let granted = match kind {
            CuaPermissionKind::Accessibility => status.accessibility == CuaPermissionState::Granted,
            CuaPermissionKind::ScreenRecording => {
                status.screen_recording == CuaPermissionState::Granted
            }
        };
        if !granted {
            missing.push(kind.key());
            settings_urls.push(json!({
                "permission": kind.key(),
                "url": kind.settings_url(),
            }));
        }
    }
    let all_granted = missing.is_empty();
    Ok(json!({
        "granted": all_granted,
        "prompted": !all_granted,
        "requestCount": state.access_request_count,
        "platform": current_platform_name(),
        "permissionStatus": status.to_json(),
        "missingPermissions": missing,
        "settingsUrls": settings_urls,
    }))
}

fn handle_list_displays() -> Value {
    let displays = query_native_displays();
    let serialized: Vec<Value> = displays.iter().map(NativeDisplayInfo::to_json).collect();
    json!({
        "count": serialized.len(),
        "displays": serialized,
    })
}

fn handle_cursor_position(state: &NativeCuaBrokerState) -> Value {
    let (x, y, backend) = query_native_cursor_position(state.virtual_cursor);
    json!({
        "x": x,
        "y": y,
        "backend": backend,
    })
}

fn handle_screenshot(params: &Value, state: &NativeCuaBrokerState) -> Result<Value, BrokerError> {
    require_screen_recording_permission(state)?;
    let force_synthetic = parse_optional_bool(params, "synthetic")?.unwrap_or(false);
    let width_opt = parse_optional_positive_u32(params, "width", MAX_SCREENSHOT_DIMENSION)?;
    let height_opt = parse_optional_positive_u32(params, "height", MAX_SCREENSHOT_DIMENSION)?;
    let x_opt = parse_optional_i32(params, "x")?;
    let y_opt = parse_optional_i32(params, "y")?;
    if x_opt.is_some() != y_opt.is_some() {
        return Err(BrokerError::new(
            Some("invalid_params"),
            "screenshot requires both x and y when specifying capture origin",
        ));
    }
    if x_opt.is_some() && (width_opt.is_none() || height_opt.is_none()) {
        return Err(BrokerError::new(
            Some("invalid_params"),
            "screenshot requires width and height when x and y are specified",
        ));
    }
    let capture_region = match (x_opt, y_opt, width_opt, height_opt) {
        (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
        _ => None,
    };

    let captured = if force_synthetic {
        None
    } else {
        capture_native_screen_rgba(capture_region)
    };

    let (width, height, rgba, is_synthetic, backend) = match captured {
        Some((w, h, pixels)) => (w, h, pixels, false, "win32-gdi-bitblt"),
        None => {
            let (w, h, pixels) = synthetic_rgba_frame(
                width_opt.unwrap_or(DEFAULT_SYNTHETIC_WIDTH),
                height_opt.unwrap_or(DEFAULT_SYNTHETIC_HEIGHT),
            );
            (w, h, pixels, true, "synthetic-png")
        }
    };

    let (data_base64, byte_length) = encode_rgba_png_base64(width, height, &rgba)
        .map_err(|message| BrokerError::new(Some("capture_failed"), message))?;

    Ok(json!({
        "mimeType": "image/png",
        "format": "png",
        "width": width,
        "height": height,
        "synthetic": is_synthetic,
        "backend": backend,
        "dataBase64": data_base64,
        "byteLength": byte_length,
    }))
}

fn handle_mouse_move(
    params: &Value,
    state: &mut NativeCuaBrokerState,
) -> Result<Value, BrokerError> {
    require_accessibility_permission(state)?;
    let x = parse_required_i32(params, "x")?;
    let y = parse_required_i32(params, "y")?;
    state.virtual_cursor = (x, y);
    if !state.config.allow_live_os_input {
        return Ok(json!({
            "action": "mouseMove",
            "dryRun": true,
            "executed": false,
            "backend": "dry-run",
            "x": x,
            "y": y,
        }));
    }
    let backend = execute_live_mouse_move(x, y)?;
    Ok(json!({
        "action": "mouseMove",
        "dryRun": false,
        "executed": true,
        "backend": backend,
        "x": x,
        "y": y,
    }))
}

fn handle_mouse_click(
    params: &Value,
    state: &mut NativeCuaBrokerState,
) -> Result<Value, BrokerError> {
    require_accessibility_permission(state)?;
    let x_opt = parse_optional_i32(params, "x")?;
    let y_opt = parse_optional_i32(params, "y")?;
    if x_opt.is_some() != y_opt.is_some() {
        return Err(BrokerError::new(
            Some("invalid_params"),
            "mouseClick requires both x and y when coordinates are supplied",
        ));
    }
    let button = match params.get("button") {
        None | Some(Value::Null) => "left",
        Some(Value::String(raw)) => match raw.trim().to_ascii_lowercase().as_str() {
            "left" => "left",
            "right" => "right",
            "middle" => "middle",
            _ => {
                return Err(BrokerError::new(
                    Some("invalid_params"),
                    "button must be one of left, right, or middle",
                ));
            }
        },
        Some(_) => {
            return Err(BrokerError::new(
                Some("invalid_params"),
                "button must be a string",
            ));
        }
    };
    let clicks = parse_optional_positive_u32(params, "clicks", 3)?.unwrap_or(1);
    let (target_x, target_y) = match (x_opt, y_opt) {
        (Some(x), Some(y)) => {
            state.virtual_cursor = (x, y);
            (x, y)
        }
        _ => state.virtual_cursor,
    };
    if !state.config.allow_live_os_input {
        return Ok(json!({
            "action": "mouseClick",
            "dryRun": true,
            "executed": false,
            "backend": "dry-run",
            "button": button,
            "clicks": clicks,
            "x": target_x,
            "y": target_y,
        }));
    }
    Err(live_send_input_unavailable("mouseClick"))
}

fn handle_mouse_scroll(params: &Value, state: &NativeCuaBrokerState) -> Result<Value, BrokerError> {
    require_accessibility_permission(state)?;
    let delta_x = parse_optional_i32(params, "deltaX")?.unwrap_or(0);
    let delta_y = parse_optional_i32(params, "deltaY")?.unwrap_or(0);
    if delta_x == 0 && delta_y == 0 {
        return Err(BrokerError::new(
            Some("invalid_params"),
            "mouseScroll requires a non-zero deltaX or deltaY",
        ));
    }
    let x_opt = parse_optional_i32(params, "x")?;
    let y_opt = parse_optional_i32(params, "y")?;
    if x_opt.is_some() != y_opt.is_some() {
        return Err(BrokerError::new(
            Some("invalid_params"),
            "mouseScroll requires both x and y when coordinates are supplied",
        ));
    }
    if !state.config.allow_live_os_input {
        let mut receipt = json!({
            "action": "mouseScroll",
            "dryRun": true,
            "executed": false,
            "backend": "dry-run",
            "deltaX": delta_x,
            "deltaY": delta_y,
        });
        if let (Some(x), Some(y)) = (x_opt, y_opt) {
            receipt["x"] = json!(x);
            receipt["y"] = json!(y);
        }
        return Ok(receipt);
    }
    Err(live_send_input_unavailable("mouseScroll"))
}

fn handle_key_press(params: &Value, state: &NativeCuaBrokerState) -> Result<Value, BrokerError> {
    require_accessibility_permission(state)?;
    let key = params
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .ok_or_else(|| {
            BrokerError::new(
                Some("invalid_params"),
                "keyPress requires a non-empty key string (<= 64 bytes)",
            )
        })?;
    let modifiers: Vec<&'static str> = match params.get("modifiers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut parsed = Vec::with_capacity(items.len());
            for item in items {
                let Some(modifier) = item.as_str().and_then(normalize_modifier) else {
                    return Err(BrokerError::new(
                        Some("invalid_params"),
                        "modifiers must be valid modifier key names (ctrl, alt, shift, meta)",
                    ));
                };
                if !parsed.contains(&modifier) {
                    parsed.push(modifier);
                }
            }
            parsed
        }
        Some(_) => {
            return Err(BrokerError::new(
                Some("invalid_params"),
                "modifiers must be an array of strings",
            ));
        }
    };
    if !state.config.allow_live_os_input {
        return Ok(json!({
            "action": "keyPress",
            "dryRun": true,
            "executed": false,
            "backend": "dry-run",
            "key": key,
            "modifiers": modifiers,
        }));
    }
    Err(live_send_input_unavailable("keyPress"))
}

fn handle_type_text(params: &Value, state: &NativeCuaBrokerState) -> Result<Value, BrokerError> {
    require_accessibility_permission(state)?;
    let text = params
        .get("text")
        .and_then(Value::as_str)
        .filter(|value| {
            !value.is_empty() && value.len() <= MAX_TYPE_TEXT_LEN && !value.contains('\0')
        })
        .ok_or_else(|| {
            BrokerError::new(
                Some("invalid_params"),
                format!(
                    "typeText requires a non-empty string (<= {MAX_TYPE_TEXT_LEN} bytes, no NUL)"
                ),
            )
        })?;
    if !state.config.allow_live_os_input {
        return Ok(json!({
            "action": "typeText",
            "dryRun": true,
            "executed": false,
            "backend": "dry-run",
            "charCount": text.chars().count(),
            "byteLength": text.len(),
        }));
    }
    Err(live_send_input_unavailable("typeText"))
}

// ── NDJSON Dispatcher ──────────────────────────────────────────────────────────

fn ok_response(id: &Value, result: Value) -> Value {
    json!({
        "id": id,
        "ok": true,
        "result": result,
    })
}

fn error_response(id: &Value, error: BrokerError) -> Value {
    json!({
        "id": id,
        "ok": false,
        "error": error.to_json(),
    })
}

fn extract_request_authority<'a>(
    request: &'a Map<String, Value>,
    params: &'a Value,
) -> Option<&'a str> {
    if let Some(top) = request.get("pluginAuthority") {
        return top.as_str();
    }
    params.get("pluginAuthority").and_then(Value::as_str)
}

/// Dispatches a parsed NDJSON request value against `state`, verifying `pluginAuthority`
/// in constant time before evaluating any method.
pub fn dispatch_native_broker_request(state: &mut NativeCuaBrokerState, request: &Value) -> Value {
    let Some(object) = request.as_object() else {
        return error_response(
            &Value::Null,
            BrokerError::new(Some("protocol"), "broker request must be a JSON object"),
        );
    };
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let params = match object.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => {
            return error_response(
                &id,
                BrokerError::new(Some("invalid_params"), "params must be a JSON object"),
            );
        }
    };

    // Fail-closed constant-time authority check before method routing.
    let provided_authority = extract_request_authority(object, &params);
    if !verify_plugin_authority(&state.config.plugin_authority, provided_authority) {
        return error_response(
            &id,
            BrokerError::new(
                Some("unauthorized"),
                "missing or invalid pluginAuthority token",
            ),
        );
    }

    let method = object
        .get("method")
        .or_else(|| object.get("command"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let Some(method) = method else {
        return error_response(
            &id,
            BrokerError::new(Some("unrecognized_method"), "broker request missing method"),
        );
    };

    let outcome: Result<Value, BrokerError> = match method {
        "ping" | "helper_health" => Ok(handle_ping(state)),
        "getPermissionStatus" | "permission_status" => Ok(handle_get_permission_status(state)),
        "requestAccess" | "request_access" => handle_request_access(&params, state),
        "listDisplays" => Ok(handle_list_displays()),
        "cursorPosition" => Ok(handle_cursor_position(state)),
        "screenshot" => handle_screenshot(&params, state),
        "mouseMove" => handle_mouse_move(&params, state),
        "mouseClick" => handle_mouse_click(&params, state),
        "mouseScroll" => handle_mouse_scroll(&params, state),
        "keyPress" => handle_key_press(&params, state),
        "typeText" => handle_type_text(&params, state),
        _ => Err(BrokerError::new(
            Some("unrecognized_method"),
            format!("unknown native broker method: {method}"),
        )),
    };

    match outcome {
        Ok(result) => ok_response(&id, result),
        Err(error) => error_response(&id, error),
    }
}

/// Parses and dispatches a single NDJSON request line (enforcing `MAX_BROKER_REQUEST_BYTES`).
pub fn dispatch_native_broker_line(state: &mut NativeCuaBrokerState, line: &str) -> String {
    if line.len() > MAX_BROKER_REQUEST_BYTES {
        return error_response(
            &Value::Null,
            BrokerError::new(
                Some("request_too_large"),
                format!("request exceeds {MAX_BROKER_REQUEST_BYTES} bytes"),
            ),
        )
        .to_string();
    }
    match serde_json::from_str::<Value>(line.trim()) {
        Ok(request) => dispatch_native_broker_request(state, &request).to_string(),
        Err(error) => error_response(
            &Value::Null,
            BrokerError::new(Some("protocol"), format!("invalid JSON request: {error}")),
        )
        .to_string(),
    }
}

// ── Loopback TCP NDJSON Server ─────────────────────────────────────────────────

enum BoundedRead {
    Eof,
    Line(String),
    TooLarge,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    shutdown: &AtomicBool,
) -> io::Result<BoundedRead> {
    let mut buf = Vec::new();
    loop {
        if shutdown.load(Ordering::Acquire) {
            return Ok(BoundedRead::Eof);
        }
        let available = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(BoundedRead::Eof);
            }
            let line = String::from_utf8(buf).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request line is not valid UTF-8",
                )
            })?;
            return Ok(BoundedRead::Line(line));
        }
        let newline_pos = available.iter().position(|&byte| byte == b'\n');
        let consume_len = newline_pos.map_or(available.len(), |pos| pos + 1);
        if buf.len().saturating_add(consume_len) > max_bytes {
            reader.consume(consume_len);
            return Ok(BoundedRead::TooLarge);
        }
        buf.extend_from_slice(&available[..consume_len]);
        reader.consume(consume_len);
        if newline_pos.is_some() {
            let line = String::from_utf8(buf).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request line is not valid UTF-8",
                )
            })?;
            return Ok(BoundedRead::Line(line));
        }
    }
}

fn write_ndjson_line(writer: &mut TcpStream, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn drain_bounded_remainder<R: BufRead>(reader: &mut R, max_drain_bytes: usize) {
    let mut drained = 0usize;
    while drained < max_drain_bytes {
        let available = match reader.fill_buf() {
            Ok(chunk) if !chunk.is_empty() => chunk,
            _ => break,
        };
        let newline_pos = available.iter().position(|&byte| byte == b'\n');
        let step = newline_pos.map_or(available.len(), |pos| pos + 1);
        let take = step.min(max_drain_bytes - drained);
        reader.consume(take);
        drained += take;
        if newline_pos.is_some() {
            break;
        }
    }
}

fn handle_loopback_client(
    stream: TcpStream,
    state: &Arc<Mutex<NativeCuaBrokerState>>,
    shutdown: &AtomicBool,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(CLIENT_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));

    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);

    loop {
        match read_bounded_line(&mut reader, MAX_BROKER_REQUEST_BYTES, shutdown) {
            Ok(BoundedRead::Eof) => break,
            Ok(BoundedRead::TooLarge) => {
                let response = error_response(
                    &Value::Null,
                    BrokerError::new(
                        Some("request_too_large"),
                        format!("request exceeds {MAX_BROKER_REQUEST_BYTES} bytes"),
                    ),
                )
                .to_string();
                let _ = write_ndjson_line(&mut writer, &response);
                let _ = writer.shutdown(Shutdown::Write);
                drain_bounded_remainder(&mut reader, 64 * 1024);
                break;
            }
            Ok(BoundedRead::Line(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                let response = {
                    let mut guard = match state.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    dispatch_native_broker_line(&mut guard, &line)
                };
                if write_ndjson_line(&mut writer, &response).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                let response = error_response(
                    &Value::Null,
                    BrokerError::new(Some("protocol"), "request line must be valid UTF-8"),
                )
                .to_string();
                let _ = write_ndjson_line(&mut writer, &response);
                let _ = writer.shutdown(Shutdown::Write);
                drain_bounded_remainder(&mut reader, 64 * 1024);
                break;
            }
            Err(_) => break,
        }
    }
}

/// Local loopback TCP (`127.0.0.1:0`) NDJSON server for the pure-Rust CUA native broker.
/// Shuts down its listener thread gracefully on [`Drop`].
pub struct NativeCuaBrokerServer {
    addr: SocketAddr,
    state: Arc<Mutex<NativeCuaBrokerState>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl NativeCuaBrokerServer {
    pub fn start_loopback(config: NativeCuaBrokerConfig) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let state = Arc::new(Mutex::new(NativeCuaBrokerState::new(config)));
        let shutdown = Arc::new(AtomicBool::new(false));

        let thread_state = Arc::clone(&state);
        let thread_shutdown = Arc::clone(&shutdown);
        let handle = thread::Builder::new()
            .name("nibi-cua-native-broker".to_owned())
            .spawn(move || {
                while !thread_shutdown.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            handle_loopback_client(stream, &thread_state, &thread_shutdown);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(ACCEPT_POLL_INTERVAL);
                        }
                        Err(_) => {
                            if thread_shutdown.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(ACCEPT_POLL_INTERVAL);
                        }
                    }
                }
            })?;

        Ok(Self {
            addr,
            state,
            shutdown,
            handle: Some(handle),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn endpoint_uri(&self) -> String {
        format!("tcp://{}", self.addr)
    }

    pub fn set_permission_status(&self, status: CuaPermissionStatus) {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.set_permission_status(status);
    }

    pub fn set_allow_live_os_input(&self, allow: bool) {
        let mut guard = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.set_allow_live_os_input(allow);
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NativeCuaBrokerServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Sends a single NDJSON request over loopback TCP and returns the parsed JSON response envelope.
pub fn send_native_broker_request(
    addr: SocketAddr,
    request: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|error| format!("failed to connect to native CUA broker: {error}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let payload = request.to_string();
    write_ndjson_line(&mut stream, &payload)
        .map_err(|error| format!("failed to write native CUA broker request: {error}"))?;

    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader
        .read_line(&mut response_line)
        .map_err(|error| format!("failed to read native CUA broker response: {error}"))?;
    if response_line.trim().is_empty() {
        return Err("native CUA broker returned an empty response".to_owned());
    }
    serde_json::from_str(response_line.trim())
        .map_err(|error| format!("native CUA broker returned invalid JSON: {error}"))
}

// ── Tests ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView as _;

    const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    fn make_state(authority: &str, status: CuaPermissionStatus) -> NativeCuaBrokerState {
        NativeCuaBrokerState::new(
            NativeCuaBrokerConfig::new(authority).with_permission_status(status),
        )
    }

    #[test]
    fn constant_time_authority_rejects_missing_empty_and_mismatched_tokens() {
        assert!(constant_time_eq(b"secret-123", b"secret-123"));
        assert!(!constant_time_eq(b"secret-123", b"secret-124"));
        assert!(!constant_time_eq(b"secret-123", b"secret-12"));
        assert!(!constant_time_eq(b"secret-12", b"secret-123"));
        assert!(constant_time_eq(b"", b""));

        assert!(!verify_plugin_authority("", Some("")));
        assert!(!verify_plugin_authority("   ", Some("   ")));
        assert!(!verify_plugin_authority("tok-abc", None));
        assert!(!verify_plugin_authority("tok-abc", Some("")));
        assert!(!verify_plugin_authority("tok-abc", Some("tok-abd")));
        assert!(!verify_plugin_authority("tok-abc", Some("tok-ab")));
        assert!(verify_plugin_authority("tok-abc", Some("tok-abc")));

        let mut state = make_state("valid-authority-hex", granted_permission_status());

        // Missing authority fails closed.
        let missing = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "a1", "method": "ping", "params": {}}),
        );
        assert_eq!(missing["ok"], false);
        assert_eq!(missing["error"]["code"], "unauthorized");

        // Mismatched top-level authority fails closed even if params carries valid token.
        let wrong_top = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "a2",
                "method": "ping",
                "pluginAuthority": "wrong-token",
                "params": {"pluginAuthority": "valid-authority-hex"}
            }),
        );
        assert_eq!(wrong_top["ok"], false);
        assert_eq!(wrong_top["error"]["code"], "unauthorized");

        // Non-string authority fails closed.
        let non_string = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "a3", "method": "ping", "pluginAuthority": 12345}),
        );
        assert_eq!(non_string["ok"], false);
        assert_eq!(non_string["error"]["code"], "unauthorized");

        // Valid token succeeds.
        let ok = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "a4", "method": "ping", "pluginAuthority": "valid-authority-hex"}),
        );
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["result"]["pong"], true);
        assert_eq!(ok["result"]["engine"], "rust-native");
        assert_eq!(ok["result"]["allowLiveOsInput"], false);
    }

    #[test]
    fn permission_gating_blocks_screenshot_and_input_until_granted() {
        let authority = "perm-authority-01";
        let mut state = make_state(authority, denied_permission_status());

        let status_resp = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "p1", "method": "getPermissionStatus", "pluginAuthority": authority}),
        );
        assert_eq!(status_resp["ok"], true);
        let parsed = crate::cua::parse_broker_permission_status(&status_resp["result"])
            .expect("compatible with parse_broker_permission_status");
        assert_eq!(parsed.accessibility, CuaPermissionState::Denied);
        assert_eq!(parsed.screen_recording, CuaPermissionState::Denied);

        let access_resp = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "p2", "method": "requestAccess", "pluginAuthority": authority}),
        );
        assert_eq!(access_resp["ok"], true);
        assert_eq!(access_resp["result"]["granted"], false);
        assert_eq!(access_resp["result"]["prompted"], true);
        assert_eq!(access_resp["result"]["requestCount"], 1);

        // Screenshot denied without screen_recording.
        let shot = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "p3", "method": "screenshot", "pluginAuthority": authority}),
        );
        assert_eq!(shot["ok"], false);
        assert_eq!(shot["error"]["code"], "permission_denied");
        assert_eq!(
            shot["error"]["details"]["missingPermission"],
            "screen_recording"
        );

        // All input commands denied without accessibility.
        for (idx, (method, params)) in [
            ("mouseMove", json!({"x": 10, "y": 20})),
            ("mouseClick", json!({"button": "left"})),
            ("mouseScroll", json!({"deltaY": -120})),
            ("keyPress", json!({"key": "Enter"})),
            ("typeText", json!({"text": "hello"})),
        ]
        .into_iter()
        .enumerate()
        {
            let resp = dispatch_native_broker_request(
                &mut state,
                &json!({
                    "id": format!("in-{idx}"),
                    "method": method,
                    "pluginAuthority": authority,
                    "params": params,
                }),
            );
            assert_eq!(resp["ok"], false, "{method} should fail when denied");
            assert_eq!(resp["error"]["code"], "permission_denied");
            assert_eq!(
                resp["error"]["details"]["missingPermission"],
                "accessibility"
            );
        }

        // Grant only screen_recording while accessibility is Stale.
        state.set_permission_status(CuaPermissionStatus {
            grant_owner: "host".to_owned(),
            accessibility: CuaPermissionState::Stale,
            screen_recording: CuaPermissionState::Granted,
        });
        let shot_ok = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "p4",
                "method": "screenshot",
                "pluginAuthority": authority,
                "params": {"synthetic": true, "width": 16, "height": 16}
            }),
        );
        assert_eq!(shot_ok["ok"], true);
        let move_stale = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "p5",
                "method": "mouseMove",
                "pluginAuthority": authority,
                "params": {"x": 5, "y": 5}
            }),
        );
        assert_eq!(move_stale["ok"], false);
        assert_eq!(move_stale["error"]["code"], "permission_denied");

        // Grant both permissions.
        state.set_permission_status(granted_permission_status());
        let access_granted = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "p6", "method": "requestAccess", "pluginAuthority": authority}),
        );
        assert_eq!(access_granted["ok"], true);
        assert_eq!(access_granted["result"]["granted"], true);
        assert_eq!(access_granted["result"]["prompted"], false);
    }

    #[test]
    fn screenshot_generates_valid_png_with_magic_bytes_and_decodable_dimensions() {
        let authority = "shot-authority";
        let mut state = make_state(authority, granted_permission_status());

        // Deterministic synthetic PNG capture with explicit dimensions.
        let resp = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "s1",
                "method": "screenshot",
                "pluginAuthority": authority,
                "params": {"synthetic": true, "width": 48, "height": 24}
            }),
        );
        assert_eq!(resp["ok"], true);
        assert_eq!(resp["result"]["mimeType"], "image/png");
        assert_eq!(resp["result"]["format"], "png");
        assert_eq!(resp["result"]["width"], 48);
        assert_eq!(resp["result"]["height"], 24);
        assert_eq!(resp["result"]["synthetic"], true);

        let encoded = resp["result"]["dataBase64"].as_str().expect("base64");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("valid base64");
        assert_eq!(
            bytes.len() as u64,
            resp["result"]["byteLength"].as_u64().expect("len")
        );
        assert!(bytes.starts_with(&PNG_MAGIC), "PNG magic bytes required");
        let decoded = image::load_from_memory(&bytes).expect("decodable PNG");
        assert_eq!(decoded.dimensions(), (48, 24));

        // Default screenshot path (Win32 GDI on desktop Windows or synthetic fallback headless/Unix).
        let default_shot = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "s2", "method": "screenshot", "pluginAuthority": authority}),
        );
        assert_eq!(default_shot["ok"], true);
        let default_b64 = default_shot["result"]["dataBase64"]
            .as_str()
            .expect("default base64");
        let default_bytes = base64::engine::general_purpose::STANDARD
            .decode(default_b64)
            .expect("valid default base64");
        assert!(default_bytes.starts_with(&PNG_MAGIC));
        let default_img = image::load_from_memory(&default_bytes).expect("decodable default PNG");
        let (w, h) = default_img.dimensions();
        assert!(w > 0 && h > 0);

        // Zero width rejected.
        let invalid = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "s3",
                "method": "screenshot",
                "pluginAuthority": authority,
                "params": {"width": 0, "height": 10}
            }),
        );
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["error"]["code"], "invalid_params");
    }

    #[test]
    fn dry_run_input_receipts_and_live_guard_behavior() {
        let authority = "input-authority";
        let mut state = make_state(authority, granted_permission_status());
        assert!(!state.allow_live_os_input());

        let displays = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "d1", "method": "listDisplays", "pluginAuthority": authority}),
        );
        assert_eq!(displays["ok"], true);
        assert!(displays["result"]["count"].as_u64().unwrap_or(0) >= 1);

        let moved = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i1",
                "method": "mouseMove",
                "pluginAuthority": authority,
                "params": {"x": 120, "y": 240}
            }),
        );
        assert_eq!(moved["ok"], true);
        assert_eq!(moved["result"]["dryRun"], true);
        assert_eq!(moved["result"]["executed"], false);
        assert_eq!(moved["result"]["x"], 120);
        assert_eq!(moved["result"]["y"], 240);
        assert_eq!(state.virtual_cursor(), (120, 240));

        let cursor = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "i2", "method": "cursorPosition", "pluginAuthority": authority}),
        );
        assert_eq!(cursor["ok"], true);
        assert!(cursor["result"]["x"].is_i64());
        assert!(cursor["result"]["y"].is_i64());

        let clicked = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i3",
                "method": "mouseClick",
                "pluginAuthority": authority,
                "params": {"button": "right", "clicks": 2}
            }),
        );
        assert_eq!(clicked["ok"], true);
        assert_eq!(clicked["result"]["dryRun"], true);
        assert_eq!(clicked["result"]["button"], "right");
        assert_eq!(clicked["result"]["clicks"], 2);
        assert_eq!(clicked["result"]["x"], 120);
        assert_eq!(clicked["result"]["y"], 240);

        let scrolled = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i4",
                "method": "mouseScroll",
                "pluginAuthority": authority,
                "params": {"deltaX": 0, "deltaY": -120}
            }),
        );
        assert_eq!(scrolled["ok"], true);
        assert_eq!(scrolled["result"]["dryRun"], true);
        assert_eq!(scrolled["result"]["deltaY"], -120);

        let bad_scroll = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i5",
                "method": "mouseScroll",
                "pluginAuthority": authority,
                "params": {"deltaX": 0, "deltaY": 0}
            }),
        );
        assert_eq!(bad_scroll["ok"], false);
        assert_eq!(bad_scroll["error"]["code"], "invalid_params");

        let keyed = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i6",
                "method": "keyPress",
                "pluginAuthority": authority,
                "params": {"key": "Enter", "modifiers": ["Control", "Shift"]}
            }),
        );
        assert_eq!(keyed["ok"], true);
        assert_eq!(keyed["result"]["dryRun"], true);
        assert_eq!(keyed["result"]["key"], "Enter");
        assert_eq!(keyed["result"]["modifiers"], json!(["ctrl", "shift"]));

        let typed = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i7",
                "method": "typeText",
                "pluginAuthority": authority,
                "params": {"text": "hello"}
            }),
        );
        assert_eq!(typed["ok"], true);
        assert_eq!(typed["result"]["dryRun"], true);
        assert_eq!(typed["result"]["charCount"], 5);
        assert_eq!(typed["result"]["byteLength"], 5);

        let bad_text = dispatch_native_broker_request(
            &mut state,
            &json!({
                "id": "i8",
                "method": "typeText",
                "pluginAuthority": authority,
                "params": {"text": "bad\0nul"}
            }),
        );
        assert_eq!(bad_text["ok"], false);
        assert_eq!(bad_text["error"]["code"], "invalid_params");

        // Armed live OS input mode rejects SendInput-dependent actions cleanly.
        state.set_allow_live_os_input(true);
        for (idx, (method, params)) in [
            ("mouseClick", json!({"button": "left"})),
            ("mouseScroll", json!({"deltaY": 60})),
            ("keyPress", json!({"key": "Escape"})),
            ("typeText", json!({"text": "abc"})),
        ]
        .into_iter()
        .enumerate()
        {
            let resp = dispatch_native_broker_request(
                &mut state,
                &json!({
                    "id": format!("live-{idx}"),
                    "method": method,
                    "pluginAuthority": authority,
                    "params": params,
                }),
            );
            assert_eq!(resp["ok"], false);
            assert_eq!(resp["error"]["code"], "capability_unavailable");
        }
    }

    #[test]
    fn loopback_tcp_server_ndjson_roundtrip_auth_oversize_and_clean_drop() {
        let authority = "loopback-secret-token";
        let config = NativeCuaBrokerConfig::new(authority)
            .with_permission_status(granted_permission_status());
        let server = NativeCuaBrokerServer::start_loopback(config).expect("start loopback server");
        let addr = server.addr();
        assert_eq!(addr.ip().to_string(), "127.0.0.1");
        assert!(server.endpoint_uri().starts_with("tcp://127.0.0.1:"));

        // Unauthorized call fails closed.
        let unauth = send_native_broker_request(
            addr,
            &json!({"id": "t1", "method": "ping", "pluginAuthority": "wrong"}),
            Duration::from_secs(2),
        )
        .expect("unauth response");
        assert_eq!(unauth["ok"], false);
        assert_eq!(unauth["error"]["code"], "unauthorized");

        // Persistent multi-line NDJSON round-trip.
        let mut stream =
            TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read timeout");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));

        for (id, method, params) in [
            ("r1", "ping", json!({})),
            (
                "r2",
                "screenshot",
                json!({"synthetic": true, "width": 20, "height": 10}),
            ),
            ("r3", "mouseMove", json!({"x": 42, "y": 84})),
        ] {
            let line = json!({
                "id": id,
                "method": method,
                "pluginAuthority": authority,
                "params": params,
            })
            .to_string();
            write_ndjson_line(&mut stream, &line).expect("write line");
            let mut reply = String::new();
            reader.read_line(&mut reply).expect("read reply");
            let parsed: Value = serde_json::from_str(reply.trim()).expect("reply json");
            assert_eq!(parsed["id"], id);
            assert_eq!(parsed["ok"], true, "method {method} failed: {parsed}");
        }
        drop(reader);
        drop(stream);

        // Live permission revocation takes effect immediately on the running server.
        server.set_permission_status(denied_permission_status());
        let denied = send_native_broker_request(
            addr,
            &json!({"id": "t2", "method": "screenshot", "pluginAuthority": authority}),
            Duration::from_secs(2),
        )
        .expect("denied response");
        assert_eq!(denied["ok"], false);
        assert_eq!(denied["error"]["code"], "permission_denied");

        // Oversized line is rejected cleanly without panicking or unbounded allocation.
        let mut oversize_stream =
            TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect oversize");
        oversize_stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let giant = format!("{}\n", "a".repeat(MAX_BROKER_REQUEST_BYTES + 128));
        let _ = oversize_stream.write_all(giant.as_bytes());
        let _ = oversize_stream.flush();
        let mut oversize_reader = BufReader::new(oversize_stream);
        let mut oversize_reply = String::new();
        oversize_reader
            .read_line(&mut oversize_reply)
            .expect("oversize reply");
        let parsed_oversize: Value =
            serde_json::from_str(oversize_reply.trim()).expect("oversize json");
        assert_eq!(parsed_oversize["ok"], false);
        assert_eq!(parsed_oversize["error"]["code"], "request_too_large");
        drop(oversize_reader);

        // Graceful shutdown on Drop joins the accept thread and stops serving the broker.
        // On Linux, probing a freshly-freed ephemeral port can trigger TCP self-connect
        // (`local_addr == peer_addr`) or hit a parallel test's newly-bound listener.
        drop(server);
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250))
            && stream.local_addr().ok() != Some(addr)
        {
            drop(stream);
            let after_drop = send_native_broker_request(
                addr,
                &json!({"id": "after-drop", "method": "ping", "pluginAuthority": authority}),
                Duration::from_millis(250),
            );
            let still_same_broker = after_drop
                .as_ref()
                .is_ok_and(|resp| resp["id"] == "after-drop" && resp["ok"].as_bool() == Some(true));
            assert!(
                !still_same_broker,
                "dropped native CUA broker must not answer authenticated ping: {after_drop:?}"
            );
        }
    }

    #[test]
    fn dispatcher_rejects_malformed_json_and_unknown_methods() {
        let mut state = make_state("tok", granted_permission_status());
        let bad_json: Value =
            serde_json::from_str(&dispatch_native_broker_line(&mut state, "{not json"))
                .expect("error json");
        assert_eq!(bad_json["ok"], false);
        assert_eq!(bad_json["error"]["code"], "protocol");

        let array_req = dispatch_native_broker_request(&mut state, &json!([1, 2, 3]));
        assert_eq!(array_req["ok"], false);
        assert_eq!(array_req["error"]["code"], "protocol");

        let unknown = dispatch_native_broker_request(
            &mut state,
            &json!({"id": "u1", "method": "rmRf", "pluginAuthority": "tok"}),
        );
        assert_eq!(unknown["ok"], false);
        assert_eq!(unknown["error"]["code"], "unrecognized_method");
    }
}
