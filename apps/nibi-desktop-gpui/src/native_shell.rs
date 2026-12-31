//! 原生壳平台集成（W2-01）：关闭到托盘策略、托盘菜单模型、Windows 托盘图标/弹窗、
//! 任务栏未读角标（overlay 红点）与窗口显示/隐藏。
//!
//! 托盘与任务栏角标通过 Win32/COM 原生实现（`windows` crate）；macOS/Linux 暂无托盘
//! 宿主与 Dock/Launcher 角标桥接，均 fail-closed：关闭窗口直接退出，不隐藏失联。

use crate::i18n::{Locale, t};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPlatform {
    Windows,
    Linux,
    MacOs,
    Other,
}

pub fn current_platform() -> ShellPlatform {
    if cfg!(target_os = "windows") {
        ShellPlatform::Windows
    } else if cfg!(target_os = "linux") {
        ShellPlatform::Linux
    } else if cfg!(target_os = "macos") {
        ShellPlatform::MacOs
    } else {
        ShellPlatform::Other
    }
}

/// 产品身份：正式包（production）才露检查更新入口；开发/预览包按旧桌面 Preview 口径隐藏。
pub fn is_production_flavor() -> bool {
    let flavor = option_env!("NIBI_PRODUCT_FLAVOR")
        .map(str::trim)
        .map(str::to_ascii_lowercase);
    match flavor.as_deref() {
        Some("production") => true,
        Some("preview") => false,
        _ => option_env!("NIBI_ENV")
            .map(str::trim)
            .is_some_and(|env| env.eq_ignore_ascii_case("production")),
    }
}

// ── 关闭到托盘策略 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCloseAction {
    HideToTray,
    Quit,
    ShowWorktreeQuitConfirm,
}

pub fn resolve_close_to_tray_supported(
    platform: ShellPlatform,
    tray_ready: bool,
    linux_capability_supported: bool,
) -> bool {
    match platform {
        ShellPlatform::Windows => tray_ready,
        ShellPlatform::Linux => tray_ready && linux_capability_supported,
        ShellPlatform::MacOs | ShellPlatform::Other => false,
    }
}

pub fn effective_close_to_tray_setting(
    platform: ShellPlatform,
    stored_setting: bool,
    linux_migration_initialized: bool,
) -> bool {
    match platform {
        ShellPlatform::Linux if !linux_migration_initialized => false,
        _ => stored_setting,
    }
}

pub fn linux_close_to_tray_migration_needed(
    platform: ShellPlatform,
    migration_initialized: bool,
) -> bool {
    platform == ShellPlatform::Linux && !migration_initialized
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_window_close_action(
    platform: ShellPlatform,
    close_to_tray_setting: bool,
    linux_migration_initialized: bool,
    tray_ready: bool,
    linux_capability_supported: bool,
    worktree_creating_count: usize,
    explicit_quit: bool,
    force_quit: bool,
) -> WindowCloseAction {
    if explicit_quit || force_quit {
        return WindowCloseAction::Quit;
    }
    if worktree_creating_count > 0 {
        return WindowCloseAction::ShowWorktreeQuitConfirm;
    }
    let setting_enabled = effective_close_to_tray_setting(
        platform,
        close_to_tray_setting,
        linux_migration_initialized,
    );
    if setting_enabled
        && resolve_close_to_tray_supported(platform, tray_ready, linux_capability_supported)
    {
        WindowCloseAction::HideToTray
    } else {
        WindowCloseAction::Quit
    }
}

// ── 托盘菜单模型 ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    NewTask,
    OpenWorkspace,
    CheckForUpdates,
    ShowAbout,
    ExportLogs,
    Quit,
}

impl TrayCommand {
    pub fn menu_id(self) -> u32 {
        match self {
            Self::Open => 1,
            Self::NewTask => 2,
            Self::OpenWorkspace => 3,
            Self::CheckForUpdates => 4,
            Self::ShowAbout => 5,
            Self::ExportLogs => 6,
            Self::Quit => 7,
        }
    }

    pub fn from_menu_id(id: u32) -> Option<Self> {
        [
            Self::Open,
            Self::NewTask,
            Self::OpenWorkspace,
            Self::CheckForUpdates,
            Self::ShowAbout,
            Self::ExportLogs,
            Self::Quit,
        ]
        .into_iter()
        .find(|command| command.menu_id() == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayMenuEntry {
    Separator,
    Item { label: String, command: TrayCommand },
}

pub fn tray_menu_entries(locale: Locale, production_flavor: bool) -> Vec<TrayMenuEntry> {
    let item = |label_key: &'static str, command: TrayCommand| TrayMenuEntry::Item {
        label: t(locale, label_key).to_owned(),
        command,
    };
    let mut entries = vec![
        item("tray.open_nibi", TrayCommand::Open),
        TrayMenuEntry::Separator,
        item("menu.new_task", TrayCommand::NewTask),
        item("menu.open_workspace", TrayCommand::OpenWorkspace),
        TrayMenuEntry::Separator,
    ];
    if production_flavor {
        entries.push(item("menu.check_for_updates", TrayCommand::CheckForUpdates));
    }
    entries.push(item("menu.about", TrayCommand::ShowAbout));
    entries.push(item("menu.export_logs", TrayCommand::ExportLogs));
    entries.push(TrayMenuEntry::Separator);
    entries.push(item("tray.quit", TrayCommand::Quit));
    entries
}

// ── 未读角标纯逻辑 ─────────────────────────────────────────────────────────────

pub fn badge_overlay_label(unread_count: usize) -> Option<String> {
    match unread_count {
        0 => None,
        1..=9 => Some(unread_count.to_string()),
        _ => Some("9+".to_owned()),
    }
}

pub fn max_window_unread_count(counts: impl IntoIterator<Item = usize>) -> usize {
    counts.into_iter().max().unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarOverlayLayout {
    Windows10,
    Windows11,
}

const BADGE_RED: (u8, u8, u8) = (229, 57, 53);

/// 抗锯齿纯红圆点，预乘 alpha BGRA，4× 超采样。`size = 16 * scale`。
pub fn render_taskbar_status_dot_pixels(scale: u32, layout: TaskbarOverlayLayout) -> Vec<u8> {
    let scale = scale.max(1);
    let size = 16 * scale;
    let (center, radius) = match layout {
        TaskbarOverlayLayout::Windows10 => (11.25 * scale as f32, 3.5 * scale as f32),
        TaskbarOverlayLayout::Windows11 => (8.0 * scale as f32, 3.5 * scale as f32),
    };
    render_antialiased_status_dot_pixels(size, center, center, radius, 4)
}

fn render_antialiased_status_dot_pixels(
    size: u32,
    center_x: f32,
    center_y: f32,
    radius: f32,
    supersample: u32,
) -> Vec<u8> {
    let supersample = supersample.max(1);
    let samples_per_pixel = supersample * supersample;
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    let radius_squared = radius * radius;
    for y in 0..size {
        for x in 0..size {
            let mut covered = 0u32;
            for sy in 0..supersample {
                for sx in 0..supersample {
                    let sample_x = x as f32 + (sx as f32 + 0.5) / supersample as f32;
                    let sample_y = y as f32 + (sy as f32 + 0.5) / supersample as f32;
                    let dx = sample_x - center_x;
                    let dy = sample_y - center_y;
                    if dx * dx + dy * dy <= radius_squared {
                        covered += 1;
                    }
                }
            }
            if covered == 0 {
                continue;
            }
            let coverage = covered as f32 / samples_per_pixel as f32;
            let offset = ((y * size + x) * 4) as usize;
            pixels[offset] = (BADGE_RED.2 as f32 * coverage).round() as u8;
            pixels[offset + 1] = (BADGE_RED.1 as f32 * coverage).round() as u8;
            pixels[offset + 2] = (BADGE_RED.0 as f32 * coverage).round() as u8;
            pixels[offset + 3] = (coverage * 255.0).round() as u8;
        }
    }
    pixels
}

// ── 托盘与角标句柄 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    Activate,
    Command(TrayCommand),
}

pub struct Tray {
    receiver: smol::channel::Receiver<TrayEvent>,
    #[cfg(windows)]
    inner: windows_impl::WindowsTray,
}

impl Tray {
    /// 仅在 Windows 创建托盘；失败返回 None，调用方据此 fail-closed（关闭即退出）。
    pub fn create(locale: Locale) -> Option<Self> {
        #[cfg(windows)]
        {
            let (inner, receiver) = windows_impl::WindowsTray::create(locale)?;
            Some(Self { receiver, inner })
        }
        #[cfg(not(windows))]
        {
            let _ = locale;
            None
        }
    }

    pub fn receiver(&self) -> smol::channel::Receiver<TrayEvent> {
        self.receiver.clone()
    }

    pub fn set_locale(&mut self, locale: Locale) {
        #[cfg(windows)]
        self.inner.set_locale(locale);
        #[cfg(not(windows))]
        let _ = locale;
    }
}

pub struct TaskbarBadge {
    #[cfg(windows)]
    inner: Option<windows_impl::TaskbarOverlay>,
    #[cfg(windows)]
    last_label: Option<String>,
}

impl TaskbarBadge {
    pub fn new() -> Option<Self> {
        #[cfg(windows)]
        {
            windows_impl::TaskbarOverlay::new().map(|inner| Self {
                inner: Some(inner),
                last_label: None,
            })
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    pub fn set_unread(&mut self, window: &tao::window::Window, count: usize) {
        let label = badge_overlay_label(count);
        #[cfg(windows)]
        {
            if self.inner.is_some() && self.last_label == label {
                return;
            }
            let Some(hwnd) = windows_impl::window_hwnd(window) else {
                return;
            };
            if self.inner.is_none() {
                self.inner = windows_impl::TaskbarOverlay::new();
            }
            self.last_label = label.clone();
            let Some(inner) = self.inner.as_mut() else {
                self.last_label = None;
                return;
            };
            if !inner.set_label(hwnd, label.as_deref()) {
                self.inner = None;
                self.last_label = None;
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (window, label);
        }
    }
}

/// 隐藏主窗口到托盘（仅 Windows）。
pub fn hide_window(window: &tao::window::Window) -> bool {
    #[cfg(windows)]
    {
        let Some(hwnd) = windows_impl::window_hwnd(window) else {
            return false;
        };
        // SAFETY: hwnd 来自 tao 窗口的 raw-window-handle，调用期间窗口存活。
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            );
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        false
    }
}

/// 从托盘/通知唤回主窗口：显示隐藏窗口、取消最小化并尝试置前。
pub fn show_window(window: &tao::window::Window) {
    #[cfg(windows)]
    {
        if let Some(hwnd) = windows_impl::window_hwnd(window) {
            use windows::Win32::UI::WindowsAndMessaging::{
                SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindowAsync,
            };
            // SAFETY: hwnd 来自 tao 窗口的 raw-window-handle，调用期间窗口存活。
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_SHOW);
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        window.set_visible(true);
        window.set_minimized(false);
        window.set_focus();
    }
    #[cfg(not(windows))]
    {
        window.set_visible(true);
        window.set_minimized(false);
        window.set_focus();
    }
}

// ── Windows 原生实现 ───────────────────────────────────────────────────────────

#[cfg(windows)]
mod windows_impl {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::rc::Rc;

    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use tao::window::Window;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, TRUE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        ITaskbarList3, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW, Shell_NotifyIconW, TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconFromResourceEx, CreateIconIndirect, CreatePopupMenu,
        CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos,
        GetSystemMetrics, HICON, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_SEPARATOR,
        MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
        SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WINDOW_EX_STYLE,
        WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
        WNDCLASSW, WS_OVERLAPPED,
    };
    use windows::core::PCWSTR;

    use super::{
        Locale, TaskbarOverlayLayout, TrayCommand, TrayEvent, TrayMenuEntry, is_production_flavor,
        render_taskbar_status_dot_pixels, t, tray_menu_entries,
    };

    const TRAY_ICON_ID: u32 = 1;
    const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 1;
    const TRAY_CLASS_NAME: &str = "NibiDesktopGpuiTrayWindow";
    pub(super) const TRAY_ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");

    fn wide_null(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn wide_fixed<const N: usize>(value: &str) -> [u16; N] {
        let mut buffer = [0u16; N];
        for (slot, unit) in buffer
            .iter_mut()
            .take(N.saturating_sub(1))
            .zip(value.encode_utf16())
        {
            *slot = unit;
        }
        buffer
    }

    pub(super) fn window_hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut c_void)),
            _ => None,
        }
    }

    pub(super) struct WindowsTray {
        hwnd: HWND,
        hicon: HICON,
    }

    struct TrayState {
        hicon: isize,
        tooltip: String,
        menu: Vec<TrayMenuEntry>,
        sender: smol::channel::Sender<TrayEvent>,
        taskbar_created_message: u32,
    }

    thread_local! {
        static TRAY_STATES: RefCell<HashMap<isize, Rc<RefCell<TrayState>>>> =
            RefCell::new(HashMap::new());
    }

    fn notify_icon_data(hwnd: HWND, hicon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_CALLBACK_MESSAGE,
            hIcon: hicon,
            szTip: wide_fixed::<128>(tooltip),
            ..Default::default()
        }
    }

    pub(super) fn parse_ico_best_image(data: &[u8]) -> Option<&[u8]> {
        if data.len() < 6 {
            return None;
        }
        let reserved = u16::from_le_bytes([data[0], data[1]]);
        let kind = u16::from_le_bytes([data[2], data[3]]);
        let count = u16::from_le_bytes([data[4], data[5]]) as usize;
        if reserved != 0 || kind != 1 || count == 0 || data.len() < 6 + count * 16 {
            return None;
        }
        let mut best: Option<(u64, u32, &[u8])> = None;
        for index in 0..count {
            let entry = &data[6 + index * 16..6 + (index + 1) * 16];
            let width = if entry[0] == 0 {
                256u32
            } else {
                entry[0] as u32
            };
            let height = if entry[1] == 0 {
                256u32
            } else {
                entry[1] as u32
            };
            let bit_count = u16::from_le_bytes([entry[6], entry[7]]) as u32;
            let bytes = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
            if bytes == 0 || offset.checked_add(bytes).is_none_or(|end| end > data.len()) {
                continue;
            }
            let score = u64::from(width) * u64::from(height) * u64::from(bit_count.max(1));
            if best.is_none_or(|(best_score, _, _)| score > best_score) {
                best = Some((score, bit_count, &data[offset..offset + bytes]));
            }
        }
        best.map(|(_, _, image)| image)
    }

    fn create_hicon_from_bgra(pixels: &[u8], width: i32, height: i32) -> Option<HICON> {
        if width <= 0 || height <= 0 || pixels.len() != (width * height * 4) as usize {
            return None;
        }
        unsafe {
            let dc = GetDC(None);
            let header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let color =
                match CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(bitmap) => bitmap,
                    Err(_) => {
                        ReleaseDC(None, dc);
                        return None;
                    }
                };
            ReleaseDC(None, dc);
            if bits.is_null() {
                let _ = DeleteObject(HGDIOBJ(color.0));
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
            let mask = CreateBitmap(width, height, 1, 1, None);
            let info = ICONINFO {
                fIcon: TRUE,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            let icon = CreateIconIndirect(&info).ok();
            // CreateIconIndirect 已复制位图内容，按文档释放调用方持有的 GDI 对象。
            let _ = DeleteObject(HGDIOBJ(mask.0));
            let _ = DeleteObject(HGDIOBJ(color.0));
            icon
        }
    }

    fn create_tray_icon() -> Option<HICON> {
        // 优先从可执行文件嵌入的 ICON 资源（build.rs winresource 的组图标 ID=1）加载，
        // 由 Windows 在 ICO 的 PNG/DIB 条目中按 DPI 选择最合适尺寸。
        if let Ok(module) = unsafe { GetModuleHandleW(None) } {
            let width = unsafe { GetSystemMetrics(SM_CXSMICON) };
            let height = unsafe { GetSystemMetrics(SM_CYSMICON) };
            if let Ok(handle) = unsafe {
                LoadImageW(
                    Some(HINSTANCE(module.0)),
                    PCWSTR::from_raw(std::ptr::without_provenance::<u16>(1)),
                    IMAGE_ICON,
                    width,
                    height,
                    LR_DEFAULTCOLOR,
                )
            } && !handle.0.is_null()
            {
                return Some(HICON(handle.0));
            }
        }
        if let Some(image) = parse_ico_best_image(TRAY_ICON_ICO) {
            let created = unsafe {
                CreateIconFromResourceEx(image, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR)
            };
            if let Ok(icon) = created {
                return Some(icon);
            }
        }
        // 嵌入图标解析失败时的兜底：16×16 品牌蓝圆点，避免没有托盘图标可显示。
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 0..16u32 {
            for x in 0..16u32 {
                let dx = x as f32 - 7.5;
                let dy = y as f32 - 7.5;
                if dx * dx + dy * dy <= 6.0 * 6.0 {
                    let offset = ((y * 16 + x) * 4) as usize;
                    pixels[offset] = 237;
                    pixels[offset + 1] = 111;
                    pixels[offset + 2] = 47;
                    pixels[offset + 3] = 255;
                }
            }
        }
        create_hicon_from_bgra(&pixels, 16, 16)
    }

    fn show_context_menu(hwnd_key: isize, entries: &[TrayMenuEntry]) -> Option<TrayCommand> {
        unsafe {
            let hwnd = HWND(hwnd_key as *mut c_void);
            let menu = CreatePopupMenu().ok()?;
            for entry in entries {
                match entry {
                    TrayMenuEntry::Separator => {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    }
                    TrayMenuEntry::Item { label, command } => {
                        let text = wide_null(label);
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING,
                            command.menu_id() as usize,
                            PCWSTR(text.as_ptr()),
                        );
                    }
                }
            }
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let _ = SetForegroundWindow(hwnd);
            let selected = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                point.x,
                point.y,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            TrayCommand::from_menu_id(selected.0 as u32)
        }
    }

    fn handle_tray_message(
        hwnd_key: isize,
        msg: u32,
        _wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let (sender, menu, taskbar_created_message, hicon, tooltip) =
            TRAY_STATES.with(|states| {
                let states = states.borrow();
                let state = states.get(&hwnd_key)?.borrow();
                Some((
                    state.sender.clone(),
                    state.menu.clone(),
                    state.taskbar_created_message,
                    state.hicon,
                    state.tooltip.clone(),
                ))
            })?;
        if taskbar_created_message != 0 && msg == taskbar_created_message {
            unsafe {
                let hwnd = HWND(hwnd_key as *mut c_void);
                let nid = notify_icon_data(hwnd, HICON(hicon as *mut c_void), &tooltip);
                let _ = Shell_NotifyIconW(NIM_ADD, &nid);
            }
            return Some(LRESULT(0));
        }
        if msg != TRAY_CALLBACK_MESSAGE {
            return None;
        }
        let event = (lparam.0 as u32) & 0xFFFF;
        if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
            let _ = sender.try_send(TrayEvent::Activate);
        } else if (event == WM_RBUTTONUP || event == WM_CONTEXTMENU)
            && let Some(command) = show_context_menu(hwnd_key, &menu)
        {
            let _ = sender.try_send(TrayEvent::Command(command));
        }
        Some(LRESULT(0))
    }

    unsafe extern "system" fn tray_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_DESTROY {
            return LRESULT(0);
        }
        if let Some(result) = handle_tray_message(hwnd.0 as isize, msg, wparam, lparam) {
            return result;
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    impl WindowsTray {
        pub(super) fn create(locale: Locale) -> Option<(Self, smol::channel::Receiver<TrayEvent>)> {
            let class_name = wide_null(TRAY_CLASS_NAME);
            let title = wide_null("NIBI Tray");
            let tooltip = t(locale, "tray.tooltip").to_owned();
            let (sender, receiver) = smol::channel::unbounded();
            unsafe {
                let module = GetModuleHandleW(None).ok()?;
                let instance = HINSTANCE(module.0);
                let class = WNDCLASSW {
                    lpfnWndProc: Some(tray_wndproc),
                    hInstance: instance,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                let _ = RegisterClassW(&class);
                let hwnd = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(instance),
                    None,
                )
                .ok()?;
                let hicon = create_tray_icon()?;
                let taskbar_created_name = wide_null("TaskbarCreated");
                let taskbar_created_message =
                    RegisterWindowMessageW(PCWSTR(taskbar_created_name.as_ptr()));
                let state = Rc::new(RefCell::new(TrayState {
                    hicon: hicon.0 as isize,
                    tooltip: tooltip.clone(),
                    menu: tray_menu_entries(locale, is_production_flavor()),
                    sender,
                    taskbar_created_message,
                }));
                let hwnd_key = hwnd.0 as isize;
                TRAY_STATES.with(|states| {
                    states.borrow_mut().insert(hwnd_key, Rc::clone(&state));
                });
                let nid = notify_icon_data(hwnd, hicon, &tooltip);
                if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                    TRAY_STATES.with(|states| {
                        states.borrow_mut().remove(&hwnd_key);
                    });
                    let _ = DestroyWindow(hwnd);
                    let _ = DestroyIcon(hicon);
                    return None;
                }
                Some((Self { hwnd, hicon }, receiver))
            }
        }

        pub(super) fn set_locale(&mut self, locale: Locale) {
            let hwnd_key = self.hwnd.0 as isize;
            let tooltip = t(locale, "tray.tooltip").to_owned();
            TRAY_STATES.with(|states| {
                let states = states.borrow();
                if let Some(state) = states.get(&hwnd_key) {
                    let mut state = state.borrow_mut();
                    state.tooltip = tooltip.clone();
                    state.menu = tray_menu_entries(locale, is_production_flavor());
                }
            });
            unsafe {
                let nid = notify_icon_data(self.hwnd, self.hicon, &tooltip);
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    impl Drop for WindowsTray {
        fn drop(&mut self) {
            let hwnd_key = self.hwnd.0 as isize;
            let tooltip = TRAY_STATES.with(|states| {
                let mut states = states.borrow_mut();
                states
                    .remove(&hwnd_key)
                    .map(|state| state.borrow().tooltip.clone())
                    .unwrap_or_else(|| "NIBI".to_owned())
            });
            unsafe {
                let nid = notify_icon_data(self.hwnd, self.hicon, &tooltip);
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = DestroyWindow(self.hwnd);
                let _ = DestroyIcon(self.hicon);
            }
        }
    }

    pub(super) struct TaskbarOverlay {
        taskbar: ITaskbarList3,
        com_initialized: bool,
        icon: Option<HICON>,
        layout: TaskbarOverlayLayout,
    }

    fn windows_build_number() -> u32 {
        use windows::Wdk::System::SystemServices::RtlGetVersion;
        use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: info 由调用方提供且尺寸字段已初始化；失败时回退到 Win10 布局。
        let status = unsafe { RtlGetVersion(&mut info) };
        if status.0 >= 0 { info.dwBuildNumber } else { 0 }
    }

    impl TaskbarOverlay {
        pub(super) fn new() -> Option<Self> {
            // SAFETY: 主线程初始化 COM；RPC_E_CHANGED_MODE 时仍尝试创建，不配对 CoUninitialize。
            let com_result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let com_initialized = com_result.is_ok();
            let taskbar: ITaskbarList3 = unsafe {
                CoCreateInstance(
                    &TaskbarList,
                    None::<&windows::core::IUnknown>,
                    CLSCTX_INPROC_SERVER,
                )
            }
            .ok()?;
            let hr = unsafe { taskbar.HrInit() };
            if hr.is_err() {
                if com_initialized {
                    unsafe { CoUninitialize() };
                }
                return None;
            }
            let layout = if windows_build_number() >= 22_000 {
                TaskbarOverlayLayout::Windows11
            } else {
                TaskbarOverlayLayout::Windows10
            };
            Some(Self {
                taskbar,
                com_initialized,
                icon: None,
                layout,
            })
        }

        pub(super) fn set_label(&mut self, hwnd: HWND, label: Option<&str>) -> bool {
            unsafe {
                match label {
                    Some(label) => {
                        let pixels = render_taskbar_status_dot_pixels(2, self.layout);
                        let Some(icon) = create_hicon_from_bgra(&pixels, 32, 32) else {
                            return false;
                        };
                        let description = wide_null(&format!("{label} unread tasks"));
                        let result =
                            self.taskbar
                                .SetOverlayIcon(hwnd, icon, PCWSTR(description.as_ptr()));
                        match result {
                            Ok(()) => {
                                if let Some(previous) = self.icon.replace(icon) {
                                    let _ = DestroyIcon(previous);
                                }
                                true
                            }
                            Err(_) => {
                                let _ = DestroyIcon(icon);
                                false
                            }
                        }
                    }
                    None => {
                        let result =
                            self.taskbar
                                .SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null());
                        if result.is_ok()
                            && let Some(previous) = self.icon.take()
                        {
                            let _ = DestroyIcon(previous);
                        }
                        result.is_ok()
                    }
                }
            }
        }
    }

    impl Drop for TaskbarOverlay {
        fn drop(&mut self) {
            if let Some(icon) = self.icon.take() {
                unsafe {
                    let _ = DestroyIcon(icon);
                }
            }
            if self.com_initialized {
                unsafe { CoUninitialize() };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_to_tray_policy_is_fail_closed_per_platform() {
        assert!(resolve_close_to_tray_supported(
            ShellPlatform::Windows,
            true,
            false
        ));
        assert!(!resolve_close_to_tray_supported(
            ShellPlatform::Windows,
            false,
            true
        ));
        assert!(resolve_close_to_tray_supported(
            ShellPlatform::Linux,
            true,
            true
        ));
        assert!(!resolve_close_to_tray_supported(
            ShellPlatform::Linux,
            true,
            false
        ));
        assert!(!resolve_close_to_tray_supported(
            ShellPlatform::MacOs,
            true,
            true
        ));
        assert!(!effective_close_to_tray_setting(
            ShellPlatform::Linux,
            true,
            false
        ));
        assert!(effective_close_to_tray_setting(
            ShellPlatform::Linux,
            true,
            true
        ));
        assert!(linux_close_to_tray_migration_needed(
            ShellPlatform::Linux,
            false
        ));
        assert!(!linux_close_to_tray_migration_needed(
            ShellPlatform::Windows,
            false
        ));
    }

    #[test]
    fn close_action_prioritizes_explicit_quit_worktree_confirm_and_tray() {
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Windows,
                true,
                true,
                true,
                false,
                2,
                false,
                false
            ),
            WindowCloseAction::ShowWorktreeQuitConfirm
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Windows,
                true,
                true,
                true,
                false,
                0,
                false,
                false
            ),
            WindowCloseAction::HideToTray
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Windows,
                true,
                true,
                true,
                false,
                0,
                true,
                false
            ),
            WindowCloseAction::Quit
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Windows,
                true,
                true,
                false,
                false,
                0,
                false,
                false
            ),
            WindowCloseAction::Quit
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Windows,
                false,
                true,
                true,
                false,
                0,
                false,
                false
            ),
            WindowCloseAction::Quit
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::Linux,
                true,
                false,
                false,
                true,
                0,
                false,
                false
            ),
            WindowCloseAction::Quit
        );
        assert_eq!(
            resolve_window_close_action(
                ShellPlatform::MacOs,
                true,
                true,
                true,
                true,
                0,
                false,
                false
            ),
            WindowCloseAction::Quit
        );
    }

    #[test]
    fn tray_menu_matches_old_order_and_production_gate() {
        let entries = tray_menu_entries(Locale::EnUs, true);
        let commands: Vec<TrayCommand> = entries
            .iter()
            .filter_map(|entry| match entry {
                TrayMenuEntry::Item { command, .. } => Some(*command),
                TrayMenuEntry::Separator => None,
            })
            .collect();
        assert_eq!(
            commands,
            vec![
                TrayCommand::Open,
                TrayCommand::NewTask,
                TrayCommand::OpenWorkspace,
                TrayCommand::CheckForUpdates,
                TrayCommand::ShowAbout,
                TrayCommand::ExportLogs,
                TrayCommand::Quit,
            ]
        );
        let preview = tray_menu_entries(Locale::ZhCn, false);
        assert!(!preview.iter().any(|entry| matches!(
            entry,
            TrayMenuEntry::Item {
                command: TrayCommand::CheckForUpdates,
                ..
            }
        )));
        for command in commands {
            assert_eq!(TrayCommand::from_menu_id(command.menu_id()), Some(command));
        }
        assert_eq!(TrayCommand::from_menu_id(99), None);
    }

    #[test]
    fn badge_labels_and_max_window_count() {
        assert_eq!(badge_overlay_label(0), None);
        assert_eq!(badge_overlay_label(1).as_deref(), Some("1"));
        assert_eq!(badge_overlay_label(9).as_deref(), Some("9"));
        assert_eq!(badge_overlay_label(10).as_deref(), Some("9+"));
        assert_eq!(max_window_unread_count([0usize, 3, 5, 2]), 5);
        assert_eq!(max_window_unread_count(std::iter::empty()), 0);
    }

    #[test]
    fn status_dot_pixels_are_premultiplied_bgra_and_antialiased() {
        for layout in [
            TaskbarOverlayLayout::Windows10,
            TaskbarOverlayLayout::Windows11,
        ] {
            let pixels = render_taskbar_status_dot_pixels(1, layout);
            assert_eq!(pixels.len(), 16 * 16 * 4);
            let opaque = pixels.chunks(4).filter(|px| px[3] == 255).count();
            let partial = pixels
                .chunks(4)
                .filter(|px| px[3] > 0 && px[3] < 255)
                .count();
            assert!(opaque > 0, "dot must have opaque pixels");
            assert!(partial > 0, "dot edges must be antialiased");
            for px in pixels.chunks(4) {
                if px[3] == 0 {
                    assert_eq!(&px[..4], &[0, 0, 0, 0]);
                } else {
                    let alpha = px[3] as f32 / 255.0;
                    assert!((px[2] as f32 - BADGE_RED.0 as f32 * alpha).abs() <= 1.0);
                    assert!((px[1] as f32 - BADGE_RED.1 as f32 * alpha).abs() <= 1.0);
                    assert!((px[0] as f32 - BADGE_RED.2 as f32 * alpha).abs() <= 1.0);
                }
            }
        }
        let scale_two = render_taskbar_status_dot_pixels(2, TaskbarOverlayLayout::Windows11);
        assert_eq!(scale_two.len(), 32 * 32 * 4);
    }

    #[cfg(windows)]
    #[test]
    fn parses_embedded_ico_entries() {
        let image = windows_impl::parse_ico_best_image(windows_impl::TRAY_ICON_ICO);
        assert!(image.is_some_and(|bytes| !bytes.is_empty()));
        let mut synthetic = vec![0u8, 0, 1, 0, 2, 0];
        // 16x16, 32bpp, 2 bytes @ 38
        synthetic.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0, 2, 0, 0, 0, 38, 0, 0, 0]);
        // 32x32, 32bpp, 3 bytes @ 40
        synthetic.extend_from_slice(&[32, 32, 0, 0, 1, 0, 32, 0, 3, 0, 0, 0, 40, 0, 0, 0]);
        synthetic.extend_from_slice(&[1, 2, 3, 4, 5]);
        let picked = windows_impl::parse_ico_best_image(&synthetic).expect("ico");
        assert_eq!(picked, &[3, 4, 5]);
    }

    #[test]
    fn tray_menu_localizes_across_all_ten_locales() {
        for locale in Locale::ALL {
            for production in [false, true] {
                let entries = tray_menu_entries(locale, production);
                assert!(!entries.is_empty());
                for entry in entries {
                    if let TrayMenuEntry::Item { label, .. } = entry {
                        assert!(!label.trim().is_empty(), "{locale:?} empty tray label");
                        assert!(
                            !label.starts_with("tray.") && !label.starts_with("menu."),
                            "{locale:?} leaked tray key {label}"
                        );
                    }
                }
            }
        }
        let ja = tray_menu_entries(Locale::JaJp, true);
        assert!(ja.iter().any(|entry| matches!(
            entry,
            TrayMenuEntry::Item {
                label,
                command: TrayCommand::Open
            } if label == "NIBI を開く"
        )));
        assert!(ja.iter().any(|entry| matches!(
            entry,
            TrayMenuEntry::Item {
                label,
                command: TrayCommand::Quit
            } if label == "終了"
        )));
    }
}
