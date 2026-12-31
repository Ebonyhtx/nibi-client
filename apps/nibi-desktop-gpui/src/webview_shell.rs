//! 纯 Rust 跨平台桌面窗口壳（`tao` + `wry` WebView2 / WebKit2GTK 4.1）。
//!
//! 职责边界：
//! - 创建无边框原生窗口（Windows 启用 `with_undecorated_shadow(true)` 与任务栏未读角标/托盘；
//!   Linux 通过 `WindowExtUnix::default_vbox()` + `WebViewBuilderExtUnix::build_gtk(vbox)` 挂载
//!   WebKit2GTK 4.1，兼顾 X11 与 Wayland）；
//! - 将编译期静态内嵌的 Vite 前端通过自定义协议 `nibi://`（Windows `http://nibi.localhost/index.html`，
//!   Linux `nibi://localhost/index.html`）挂载至 WebView，同时注册 `nibi-media://`、
//!   `nibi-html://` 与 `nibi-plugin-sandbox://` 自定义协议，并注入 `window.__NIBI_RUST_HOST__` 与
//!   `window.__NIBI_DEVICE_ID__`；
//! - 将 `RpcBridge` 发来的 `ShellCommand`（无边框拖拽、最小化/最大化/全屏、缩放、DevTools、标题栏主题、
//!   关闭到托盘、重启动/清除数据、子窗口、内置 `BrowserHost` 标签控制）、原生文件拖放、单实例深链转交与
//!   系统托盘菜单统一汇入 `tao` 主事件循环。

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
use tao::window::{Fullscreen, Icon, Theme as TaoTheme, Window, WindowBuilder};
use wry::{DragDropEvent, WebContext, WebView, WebViewBuilder};

use crate::browser_design::DesignRuntimeEvent;
use crate::browser_host::{BrowserHost, BrowserHostEvent, BrowserHostRect, BrowserHostShared};
use crate::embedded_assets::{
    HTML_PREVIEW_PROTOCOL_SCHEME, MEDIA_PROTOCOL_SCHEME, NIBI_PROTOCOL_SCHEME,
    PLUGIN_SANDBOX_PROTOCOL_SCHEME, app_entry_url, app_url_for_path,
    handle_html_preview_protocol_request, handle_media_protocol_request,
    handle_nibi_protocol_request, handle_plugin_sandbox_protocol_request,
};
use crate::launch::{DeepLinkRoute, LaunchRequest, LaunchRoute};
use crate::native_shell::{
    TaskbarBadge, Tray, TrayCommand, TrayEvent, WindowCloseAction, current_platform, hide_window,
    resolve_window_close_action, show_window,
};
use crate::rpc_bridge::{RpcBridge, RpcBridgeConfig, ShellCommand};
use crate::single_instance::LaunchGuard;
use crate::theme::ThemeKind;
use crate::window_state::{
    DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, WINDOW_SIZE_PERSIST_DEBOUNCE_MS,
    min_window_logical_size, normalized_zoom_level, persistable_window_size,
    resolve_startup_window_size, zoom_factor,
};

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
#[cfg(target_os = "windows")]
const WEBVIEW2_DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const BROWSER_EVENT_PUMP_INTERVAL: Duration = Duration::from_millis(50);

/// 启动桌面主窗口时携带的单实例参数。
pub struct ShellLaunch {
    pub initial: LaunchRequest,
    pub receiver: Option<smol::channel::Receiver<LaunchRequest>>,
    pub guard: Option<LaunchGuard>,
}

#[derive(Debug, Clone)]
enum ShellUserEvent {
    Command(ShellCommand),
    LaunchForwarded(LaunchRequest),
    Tray(TrayEvent),
}

/// 启动前校验 Windows WebView2 Runtime 是否可用；缺失时弹出原生 Win32 引导对话框并返回 `false`。
pub fn ensure_webview2_runtime_available() -> bool {
    #[cfg(target_os = "windows")]
    {
        match wry::webview_version() {
            Ok(version) if !version.trim().is_empty() => true,
            _ => {
                use windows::Win32::UI::WindowsAndMessaging::{
                    IDYES, MB_ICONERROR, MB_YESNO, MessageBoxW,
                };
                use windows::core::PCWSTR;

                crate::logging::error(
                    "webview-shell",
                    "Microsoft Edge WebView2 Runtime is not installed.",
                );
                let title: Vec<u16> = "NIBI Desktop - WebView2 Runtime Required"
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let message: Vec<u16> = concat!(
                    "NIBI Desktop requires the Microsoft Edge WebView2 Runtime, ",
                    "which was not found on this computer.\n\n",
                    "Would you like to open the official Microsoft WebView2 Runtime ",
                    "download page now?",
                )
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
                // SAFETY: `title` and `message` are valid NUL-terminated UTF-16 buffers
                // that remain alive for the entire synchronous `MessageBoxW` call.
                let choice = unsafe {
                    MessageBoxW(
                        None,
                        PCWSTR::from_raw(message.as_ptr()),
                        PCWSTR::from_raw(title.as_ptr()),
                        MB_YESNO | MB_ICONERROR,
                    )
                };
                if choice == IDYES {
                    let _ = open_external_best_effort(WEBVIEW2_DOWNLOAD_URL);
                }
                false
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

fn load_window_icon() -> Option<Icon> {
    let decoded = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = decoded.dimensions();
    Icon::from_rgba(decoded.into_raw(), width, height).ok()
}

fn resolve_device_id() -> String {
    if let Some(paths) = crate::paths::ShellPaths::resolve() {
        let id_file = paths.config_dir().join("device-id");
        if let Ok(existing) = std::fs::read_to_string(&id_file) {
            let trimmed = existing.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        let generated = crate::relay_v2::generate_device_sid()
            .unwrap_or_else(|_| format!("nibi-device-{}", std::process::id()));
        if let Some(parent) = id_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&id_file, &generated);
        return generated;
    }
    format!("nibi-device-{}", std::process::id())
}

fn resolve_webview_data_dir() -> PathBuf {
    crate::paths::ShellPaths::resolve()
        .map(|paths| paths.config_dir().join("webview-data"))
        .unwrap_or_else(|| std::env::temp_dir().join("nibi-webview-data"))
}

fn resolve_initial_workspace(initial: &LaunchRequest) -> PathBuf {
    if let Some(LaunchRoute::OpenWorkspace(raw)) = initial.route() {
        let candidate = PathBuf::from(&raw);
        if candidate.is_dir() {
            let _ = crate::workspace::record_workspace_opened(&candidate);
            return candidate;
        }
    }
    let raw_settings = crate::settings::raw_json();
    let env_ws = std::env::var("NIBI_WORKSPACE").ok().map(PathBuf::from);
    let fallback = crate::workspace::default_conversation_workspace()
        .unwrap_or_else(crate::kernel::default_workspace);
    let resolved = crate::workspace::resolve_startup_workspace(
        raw_settings.as_ref(),
        env_ws.as_deref(),
        &fallback,
    );
    resolved.workspace
}

fn to_tao_theme(kind: ThemeKind) -> TaoTheme {
    if kind.is_dark() {
        TaoTheme::Dark
    } else {
        TaoTheme::Light
    }
}

fn parse_titlebar_theme(raw: &str) -> Option<TaoTheme> {
    match raw.trim() {
        "dark" | "nibi-dark" | "nibi-obsidian" => Some(TaoTheme::Dark),
        "light" | "nibi-light" | "nibi-mist" => Some(TaoTheme::Light),
        _ => None,
    }
}

fn extract_window_hwnd(window: &Window) -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        None
    }
}

fn is_internal_app_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.eq_ignore_ascii_case("about:blank") || trimmed.starts_with("blob:") {
        return true;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    match parsed.scheme() {
        NIBI_PROTOCOL_SCHEME | HTML_PREVIEW_PROTOCOL_SCHEME | PLUGIN_SANDBOX_PROTOCOL_SCHEME => {
            true
        }
        "http" | "https" => parsed.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("nibi.localhost")
                || host.eq_ignore_ascii_case("nibi-plugin-sandbox.localhost")
                || host.to_ascii_lowercase().starts_with("nibi-html.")
        }),
        _ => false,
    }
}

fn handle_navigation_url(url: &str) -> bool {
    if is_internal_app_url(url) {
        return true;
    }
    if let Ok(parsed) = url::Url::parse(url.trim())
        && matches!(parsed.scheme(), "http" | "https" | "mailto")
    {
        let _ = open_external_best_effort(parsed.as_str());
    }
    false
}

fn drag_drop_event_payload(event: DragDropEvent) -> Option<Value> {
    match event {
        DragDropEvent::Enter { paths, position } => {
            let (x, y) = position;
            let list: Vec<String> = paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Some(json!({
                "kind": "enter",
                "paths": list,
                "x": x,
                "y": y,
            }))
        }
        DragDropEvent::Over { position } => {
            let (x, y) = position;
            Some(json!({
                "kind": "over",
                "paths": [],
                "x": x,
                "y": y,
            }))
        }
        DragDropEvent::Drop { paths, position } => {
            let (x, y) = position;
            let list: Vec<String> = paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Some(json!({
                "kind": "drop",
                "paths": list,
                "x": x,
                "y": y,
            }))
        }
        DragDropEvent::Leave => Some(json!({
            "kind": "leave",
            "paths": [],
            "x": 0,
            "y": 0,
        })),
        _ => None,
    }
}

fn normalize_guest_failed_reason(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("oom") || lower.contains("out-of-memory") {
        "oom"
    } else if lower.contains("kill") {
        "killed"
    } else if lower.contains("launch") {
        "launch-failed"
    } else if lower.contains("integrity") {
        "integrity-failure"
    } else if lower.contains("evict") {
        "memory-eviction"
    } else if lower.contains("clean") {
        "clean-exit"
    } else if lower.contains("abnormal") {
        "abnormal-exit"
    } else {
        "crashed"
    }
}

fn serialize_design_runtime_event(event: &DesignRuntimeEvent) -> Value {
    match event {
        DesignRuntimeEvent::SelectionChanged(items) => {
            let selected: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "tagName": item.tag_name,
                        "id": item.id,
                        "className": item.class_name,
                        "role": item.role,
                        "accessibleName": item.accessible_name,
                        "text": item.text,
                        "htmlExcerpt": item.html_excerpt,
                        "editableText": item.editable_text,
                        "editable": item.editable,
                        "kind": item.kind,
                        "width": item.width,
                        "height": item.height,
                        "styleAttribute": item.style_attribute,
                        "pageUrl": item.page_url,
                        "pageTitle": item.page_title,
                    })
                })
                .collect();
            json!({ "type": "selection-changed", "items": selected })
        }
        DesignRuntimeEvent::SlideChanged { index, count } => {
            json!({ "type": "slide-changed", "index": index, "count": count })
        }
        DesignRuntimeEvent::ModeChanged { mode } => {
            json!({ "type": "mode-changed", "mode": mode })
        }
        DesignRuntimeEvent::StageChanged { stage_backdrop } => {
            json!({ "type": "stage-changed", "stageBackdrop": stage_backdrop })
        }
    }
}

fn pump_browser_host_events(
    browser_host: &BrowserHost,
    shared: &BrowserHostShared,
    bridge: &RpcBridge,
) {
    for event in shared.drain_events() {
        match event {
            BrowserHostEvent::NavigationStarted { tab_id, url } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "did-start-loading",
                        "url": url,
                    }),
                );
            }
            BrowserHostEvent::NavigationCompleted {
                tab_id,
                url,
                success,
                error_code,
                error_message,
                ..
            } => {
                let nav = browser_host.tab_navigation(&tab_id);
                let can_go_back = nav.as_ref().is_some_and(|n| n.can_go_back);
                let can_go_forward = nav.as_ref().is_some_and(|n| n.can_go_forward);
                if success {
                    bridge.push_platform_event(
                        "browserHostEvent",
                        json!({
                            "tabId": tab_id,
                            "type": "did-navigate",
                            "url": url,
                            "isMainFrame": true,
                            "canGoBack": can_go_back,
                            "canGoForward": can_go_forward,
                        }),
                    );
                } else {
                    let desc = error_message.unwrap_or_else(|| "load failed".to_owned());
                    bridge.push_platform_event(
                        "browserHostEvent",
                        json!({
                            "tabId": tab_id,
                            "type": "did-fail-load",
                            "errorCode": error_code.unwrap_or(-1),
                            "errorDescription": desc,
                            "validatedURL": url,
                            "isMainFrame": true,
                        }),
                    );
                }
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "did-stop-loading",
                        "url": url,
                        "canGoBack": can_go_back,
                        "canGoForward": can_go_forward,
                    }),
                );
            }
            BrowserHostEvent::TitleChanged { tab_id, title } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "page-title-updated",
                        "title": title,
                        "explicitSet": true,
                    }),
                );
            }
            BrowserHostEvent::GuestFailed { tab_id, reason } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "render-process-gone",
                        "reason": normalize_guest_failed_reason(&reason),
                    }),
                );
            }
            BrowserHostEvent::DesignEvents { tab_id, events } => {
                let serialized: Vec<Value> =
                    events.iter().map(serialize_design_runtime_event).collect();
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "design-events",
                        "args": [serialized],
                    }),
                );
            }
            BrowserHostEvent::DesignUndoShortcut { tab_id, redo } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "design-undo-shortcut",
                        "args": [{ "redo": redo }],
                    }),
                );
            }
            BrowserHostEvent::NewWindowRequested { tab_id, url } => {
                let _ = open_external_best_effort(&url);
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "new-window-requested",
                        "args": [{ "url": url }],
                    }),
                );
            }
            BrowserHostEvent::PermissionRequested {
                tab_id,
                origin,
                permission,
                media_types,
            } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "permission-requested",
                        "args": [{
                            "origin": origin,
                            "permission": permission,
                            "mediaTypes": media_types,
                        }],
                    }),
                );
            }
            BrowserHostEvent::DownloadStarted { tab_id, url, path } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "download-started",
                        "args": [{ "url": url, "path": path.to_string_lossy() }],
                    }),
                );
            }
            BrowserHostEvent::DownloadCompleted {
                tab_id,
                url,
                path,
                success,
            } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "download-completed",
                        "args": [{
                            "url": url,
                            "path": path.map(|p| p.to_string_lossy().into_owned()),
                            "success": success,
                        }],
                    }),
                );
            }
            BrowserHostEvent::DownloadBlocked { tab_id, url, path } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "download-blocked",
                        "args": [{ "url": url, "path": path.to_string_lossy() }],
                    }),
                );
            }
            BrowserHostEvent::ScriptResult {
                request_id,
                tab_id,
                result,
            } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "script-result",
                        "args": [{ "requestId": request_id, "result": result }],
                    }),
                );
            }
            BrowserHostEvent::ExportFinished {
                request_id,
                tab_id,
                ok,
                error,
                path,
                byte_len,
            } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": tab_id,
                        "type": "ipc-message",
                        "channel": "export-finished",
                        "args": [{
                            "requestId": request_id,
                            "ok": ok,
                            "error": error,
                            "path": path.map(|p| p.to_string_lossy().into_owned()),
                            "byteLen": byte_len,
                        }],
                    }),
                );
            }
            BrowserHostEvent::DataCleared { mode, ok, error } => {
                bridge.push_platform_event(
                    "browserHostEvent",
                    json!({
                        "tabId": "",
                        "type": "ipc-message",
                        "channel": "data-cleared",
                        "args": [{ "mode": format!("{mode:?}"), "ok": ok, "error": error }],
                    }),
                );
            }
        }
    }
}

fn child_window_spec(kind: &str) -> Option<(String, &'static str, f64, f64)> {
    match kind {
        "resource-manager" => Some((
            app_url_for_path("/resource-manager.html"),
            "NIBI Resource Manager",
            960.0,
            680.0,
        )),
        "cua-permission-panel" => Some((
            app_url_for_path("/cua-permission-panel.html"),
            "NIBI Computer Use",
            560.0,
            180.0,
        )),
        "update-status" => Some((
            app_url_for_path("/index.html?windowKind=update-status"),
            "NIBI Update",
            520.0,
            360.0,
        )),
        _ => None,
    }
}

fn build_child_window_init_script(bridge: &RpcBridge, kind: &str) -> String {
    let base = bridge.build_initialization_script();
    if kind != "resource-manager" {
        return base;
    }
    let ws_url = serde_json::to_string(&bridge.ws_url()).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "{base}\n\
         (() => {{\n\
           if (window.resourceManager) return;\n\
           let nextId = 1;\n\
           const pending = new Map();\n\
           const scanListeners = new Set();\n\
           let ws = null;\n\
           let readyPromise = null;\n\
           const ensureWs = () => {{\n\
             if (ws && ws.readyState === WebSocket.OPEN) return Promise.resolve(ws);\n\
             if (readyPromise) return readyPromise;\n\
             readyPromise = new Promise((resolve, reject) => {{\n\
               const socket = new WebSocket({ws_url});\n\
               socket.onopen = () => {{ ws = socket; resolve(socket); }};\n\
               socket.onerror = (err) => {{ readyPromise = null; reject(err); }};\n\
               socket.onclose = () => {{ ws = null; readyPromise = null; }};\n\
               socket.onmessage = (ev) => {{\n\
                 try {{\n\
                   const msg = JSON.parse(String(ev.data));\n\
                   if (msg && msg.event && msg.name === 'storageScanProgress') {{\n\
                     for (const cb of scanListeners) cb(msg.payload);\n\
                     return;\n\
                   }}\n\
                   if (msg && typeof msg.id === 'number' && pending.has(msg.id)) {{\n\
                     const entry = pending.get(msg.id);\n\
                     pending.delete(msg.id);\n\
                     if (msg.ok) entry.resolve(msg.result);\n\
                     else entry.reject(new Error((msg.error && msg.error.message) || 'RPC error'));\n\
                   }}\n\
                 }} catch {{}}\n\
               }};\n\
             }});\n\
             return readyPromise;\n\
           }};\n\
           const invoke = (method, args = []) => ensureWs().then((socket) => new Promise((resolve, reject) => {{\n\
             const id = nextId++;\n\
             pending.set(id, {{ resolve, reject }});\n\
             socket.send(JSON.stringify({{ id, domain: 'platform', service: 'platform', method, args }}));\n\
           }}));\n\
           window.resourceManager = {{\n\
             getSnapshot: () => invoke('getResourceUsageSnapshot'),\n\
             setSamplingActive: (active) => {{ void invoke('setResourceUsageSamplingActive', [Boolean(active)]); }},\n\
             storage: {{\n\
               startScan: () => invoke('storageStartScan'),\n\
               cancelScan: (jobId) => invoke('storageCancelScan', [jobId]),\n\
               getSnapshot: () => invoke('storageGetSnapshot'),\n\
               clean: (req) => invoke('storageClean', [req]),\n\
               revealPath: (absPath) => invoke('storageRevealPath', [absPath]),\n\
               subscribeScanProgress: (cb) => {{\n\
                 scanListeners.add(cb);\n\
                 void ensureWs();\n\
                 return () => {{ scanListeners.delete(cb); }};\n\
               }},\n\
             }},\n\
             network: {{\n\
               getSnapshot: () => invoke('getNetworkCaptureSnapshot'),\n\
               clear: () => invoke('clearNetworkCapture'),\n\
             }},\n\
           }};\n\
         }})();"
    )
}

fn open_or_focus_child_window(
    kind: &str,
    target: &EventLoopWindowTarget<ShellUserEvent>,
    web_context: &mut WebContext,
    bridge: &Arc<RpcBridge>,
    theme: ThemeKind,
    child_windows: &mut HashMap<String, (Window, WebView)>,
) {
    if let Some((existing_win, _)) = child_windows.get(kind) {
        show_window(existing_win);
        existing_win.set_focus();
        return;
    }
    let Some((url, title, width, height)) = child_window_spec(kind) else {
        crate::logging::warn("webview-shell", &format!("忽略未知的子窗口类型：{kind}"));
        return;
    };
    let mut builder = WindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(width, height))
        .with_theme(Some(to_tao_theme(theme)));
    if let Some(icon) = load_window_icon() {
        builder = builder.with_window_icon(Some(icon));
    }
    let Ok(child_window) = builder.build(target) else {
        crate::logging::warn("webview-shell", &format!("创建子窗口失败：{kind}"));
        return;
    };
    let html_preview_key = bridge.preview_key().clone();
    let init_script = build_child_window_init_script(bridge, kind);
    let wv_builder = WebViewBuilder::new_with_web_context(web_context)
        .with_background_color(theme.background_rgba())
        .with_devtools(true)
        .with_clipboard(true)
        .with_custom_protocol(NIBI_PROTOCOL_SCHEME.to_owned(), |_id, request| {
            handle_nibi_protocol_request(&request)
        })
        .with_custom_protocol(MEDIA_PROTOCOL_SCHEME.to_owned(), |_id, request| {
            handle_media_protocol_request(&request)
        })
        .with_custom_protocol(
            HTML_PREVIEW_PROTOCOL_SCHEME.to_owned(),
            move |_id, request| handle_html_preview_protocol_request(&html_preview_key, &request),
        )
        .with_custom_protocol(PLUGIN_SANDBOX_PROTOCOL_SCHEME.to_owned(), |_id, request| {
            handle_plugin_sandbox_protocol_request(&request)
        })
        .with_navigation_handler(|url| handle_navigation_url(&url))
        .with_new_window_req_handler(|url, _features| {
            if url.starts_with("https://") || url.starts_with("http://") {
                let _ = open_external_best_effort(&url);
            }
            wry::NewWindowResponse::Deny
        })
        .with_initialization_script(init_script)
        .with_url(&url);

    #[cfg(target_os = "linux")]
    let child_webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let Some(vbox) = child_window.default_vbox() else {
            return;
        };
        match wv_builder.build_gtk(vbox) {
            Ok(wv) => wv,
            Err(error) => {
                crate::logging::warn(
                    "webview-shell",
                    &format!("初始化子窗口 WebView 失败（{kind}）：{error}"),
                );
                return;
            }
        }
    };

    #[cfg(not(target_os = "linux"))]
    let child_webview = match wv_builder.build(&child_window) {
        Ok(wv) => wv,
        Err(error) => {
            crate::logging::warn(
                "webview-shell",
                &format!("初始化子窗口 WebView 失败（{kind}）：{error}"),
            );
            return;
        }
    };

    child_windows.insert(kind.to_owned(), (child_window, child_webview));
}

fn relaunch_current_process(original_args: &[OsString]) {
    let Ok(exe) = std::env::current_exe() else {
        crate::logging::warn("webview-shell", "无法定位当前可执行文件路径以重启应用");
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(original_args);
    crate::platform::hide_console(&mut cmd);
    if let Err(error) = cmd.spawn() {
        crate::logging::warn("webview-shell", &format!("重启 NIBI 桌面进程失败：{error}"));
    }
}

fn remove_sqlite_files(base: &std::path::Path) {
    let _ = std::fs::remove_file(base);
    let base_str = base.to_string_lossy();
    let _ = std::fs::remove_file(format!("{base_str}-wal"));
    let _ = std::fs::remove_file(format!("{base_str}-shm"));
}

fn purge_all_local_data() {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return;
    };
    let _ = std::fs::remove_file(paths.settings_file());
    let _ = std::fs::remove_file(paths.theme_file());
    let _ = std::fs::remove_file(paths.task_index_file());
    remove_sqlite_files(&paths.tasks_index_sqlite());
    let _ = std::fs::remove_file(paths.provider_config_file());
    let _ = std::fs::remove_file(paths.credentials_file());

    let config_dir = paths.config_dir();
    remove_sqlite_files(&config_dir.join("automations.sqlite"));
    for file_name in ["remote-workspaces.json", "bots.json", "device-id"] {
        let _ = std::fs::remove_file(config_dir.join(file_name));
    }
    for dir_name in ["webview-data", "browser", "attachments"] {
        let _ = std::fs::remove_dir_all(config_dir.join(dir_name));
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_main_window_close(
    window: &Window,
    tray_ready: bool,
    bridge: &RpcBridge,
    browser_host: &mut BrowserHost,
    child_windows: &mut HashMap<String, (Window, WebView)>,
    launch_guard: &mut Option<LaunchGuard>,
    control_flow: &mut ControlFlow,
) {
    let current_settings = crate::settings::load_settings();
    let running_sessions = bridge.running_agent_session_count();
    let action = resolve_window_close_action(
        current_platform(),
        current_settings.close_to_tray_on_windows,
        current_settings.close_to_tray_linux_migration_initialized,
        tray_ready,
        false,
        0,
        false,
        false,
    );
    match action {
        WindowCloseAction::HideToTray => {
            if !hide_window(window) {
                browser_host.close_all();
                child_windows.clear();
                bridge.shutdown();
                let _ = launch_guard.take();
                *control_flow = ControlFlow::Exit;
            }
        }
        WindowCloseAction::Quit | WindowCloseAction::ShowWorktreeQuitConfirm => {
            if running_sessions > 0 {
                let msg = format!(
                    "closing desktop shell with {running_sessions} active agent session(s)"
                );
                crate::logging::info("webview-shell", &msg);
            }
            browser_host.close_all();
            child_windows.clear();
            bridge.shutdown();
            let _ = launch_guard.take();
            *control_flow = ControlFlow::Exit;
        }
    }
}

/// 启动 `tao` + `wry` 主窗口与回环 WebSocket RPC 桥（阻塞至主窗口退出）。
pub fn run_desktop_shell(launch: ShellLaunch) -> Result<(), String> {
    let original_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let settings = crate::settings::load_settings();
    let appearance = crate::theme::load_appearance();
    let initial_theme = appearance.theme.resolve(false);
    let initial_workspace = resolve_initial_workspace(&launch.initial);
    let initial_zoom = normalized_zoom_level(settings.desktop_zoom_level);
    let device_id = resolve_device_id();
    let app_version = crate::about::product_version().to_owned();

    let event_loop = EventLoopBuilder::<ShellUserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let cmd_proxy = proxy.clone();
    let bridge = RpcBridge::start(RpcBridgeConfig {
        initial_workspace: Some(initial_workspace),
        snapshot_mode: false,
        snapshot_scene: None,
        app_version,
        device_id,
        shell_sender: Some(Arc::new(move |cmd| {
            let _ = cmd_proxy.send_event(ShellUserEvent::Command(cmd));
        })),
    })?;

    let (work_w, work_h) = event_loop
        .primary_monitor()
        .map(|monitor| {
            let size = monitor.size();
            let scale = monitor.scale_factor().max(1.0);
            (
                (f64::from(size.width) / scale) as f32,
                (f64::from(size.height) / scale) as f32,
            )
        })
        .unwrap_or((1920.0, 1080.0));
    let resolved_size = resolve_startup_window_size(&settings, work_w, work_h);

    let mut window_builder = WindowBuilder::new()
        .with_title("NIBI")
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(
            f64::from(resolved_size.width),
            f64::from(resolved_size.height),
        ))
        .with_min_inner_size(min_window_logical_size())
        .with_maximized(resolved_size.maximized)
        .with_theme(Some(to_tao_theme(initial_theme)));

    if let Some(icon) = load_window_icon() {
        window_builder = window_builder.with_window_icon(Some(icon));
    }

    #[cfg(target_os = "windows")]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        window_builder = window_builder.with_undecorated_shadow(true);
    }

    let window = window_builder
        .build(&event_loop)
        .map_err(|error| format!("创建桌面主窗口失败：{error}"))?;
    let main_window_id = window.id();
    let main_hwnd = extract_window_hwnd(&window);

    bridge.set_chrome_state(window.is_maximized(), window.fullscreen().is_some());

    let webview_data_dir = resolve_webview_data_dir();
    let _ = std::fs::create_dir_all(&webview_data_dir);
    let browser_profile_dir = webview_data_dir.join("embedded-browser");
    let browser_shared = BrowserHostShared::new();
    let mut browser_host = BrowserHost::new(
        browser_profile_dir,
        bridge.preview_key().clone(),
        browser_shared.clone(),
        false,
    );
    if let Some(hwnd) = main_hwnd {
        browser_host.set_parent_hwnd(hwnd);
    }

    let mut web_context = WebContext::new(Some(webview_data_dir));

    let init_script = bridge.build_initialization_script();
    let entry_url = app_entry_url();
    let html_preview_key = bridge.preview_key().clone();
    let dnd_bridge = Arc::clone(&bridge);
    let webview_builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color(initial_theme.background_rgba())
        .with_devtools(true)
        .with_clipboard(true)
        .with_hotkeys_zoom(false)
        .with_custom_protocol(NIBI_PROTOCOL_SCHEME.to_owned(), |_webview_id, request| {
            handle_nibi_protocol_request(&request)
        })
        .with_custom_protocol(MEDIA_PROTOCOL_SCHEME.to_owned(), |_webview_id, request| {
            handle_media_protocol_request(&request)
        })
        .with_custom_protocol(
            HTML_PREVIEW_PROTOCOL_SCHEME.to_owned(),
            move |_webview_id, request| {
                handle_html_preview_protocol_request(&html_preview_key, &request)
            },
        )
        .with_custom_protocol(
            PLUGIN_SANDBOX_PROTOCOL_SCHEME.to_owned(),
            |_webview_id, request| handle_plugin_sandbox_protocol_request(&request),
        )
        .with_navigation_handler(|url| handle_navigation_url(&url))
        .with_drag_drop_handler(move |event| {
            if let Some(payload) = drag_drop_event_payload(event) {
                dnd_bridge.push_platform_event("nativeFileDrop", payload);
            }
            false
        })
        .with_initialization_script(init_script)
        .with_new_window_req_handler(|url, _features| {
            if url.starts_with("https://") || url.starts_with("http://") {
                let _ = open_external_best_effort(&url);
            }
            wry::NewWindowResponse::Deny
        })
        .with_url(entry_url);

    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| "GTK default_vbox 不可用".to_owned())?;
        webview_builder
            .build_gtk(vbox)
            .map_err(|error| format!("初始化 Linux WebKit2GTK WebView 失败：{error}"))?
    };

    #[cfg(not(target_os = "linux"))]
    let webview = webview_builder
        .build(&window)
        .map_err(|error| format!("初始化 WebView 失败：{error}"))?;

    if initial_zoom != 0 {
        let _ = webview.zoom(f64::from(zoom_factor(initial_zoom)));
    }

    // 启动单实例深链/工作区转交线程
    if let Some(rx) = launch.receiver {
        let forward_proxy = proxy.clone();
        let _ = std::thread::Builder::new()
            .name("nibi-single-instance-forward".to_owned())
            .spawn(move || {
                while let Ok(request) = rx.recv_blocking() {
                    if forward_proxy
                        .send_event(ShellUserEvent::LaunchForwarded(request))
                        .is_err()
                    {
                        break;
                    }
                }
            });
    }

    // 创建 Windows 系统托盘与任务栏角标（非 Windows 返回 None，fail-closed）
    let tray = Tray::create(settings.locale);
    let tray_ready = tray.is_some();
    if let Some(tray_ref) = &tray {
        let tray_rx = tray_ref.receiver();
        let tray_proxy = proxy.clone();
        let _ = std::thread::Builder::new()
            .name("nibi-tray-forward".to_owned())
            .spawn(move || {
                while let Ok(ev) = tray_rx.recv_blocking() {
                    if tray_proxy.send_event(ShellUserEvent::Tray(ev)).is_err() {
                        break;
                    }
                }
            });
    }
    let mut taskbar_badge = TaskbarBadge::new();
    let mut launch_guard = launch.guard;
    let mut last_size_persist: Option<Instant> = None;
    let mut child_windows: HashMap<String, (Window, WebView)> = HashMap::new();
    let mut active_browser_tabs: BTreeSet<String> = BTreeSet::new();

    event_loop.run(move |event, target, control_flow| {
        if active_browser_tabs.is_empty() {
            *control_flow = ControlFlow::Wait;
        } else {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + BROWSER_EVENT_PUMP_INTERVAL);
        }
        let _keep_alive = &tray;

        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) | Event::MainEventsCleared => {
                pump_browser_host_events(&browser_host, &browser_shared, &bridge);
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if window_id != main_window_id {
                    child_windows.retain(|_, (win, _)| win.id() != window_id);
                    return;
                }
                handle_main_window_close(
                    &window,
                    tray_ready,
                    &bridge,
                    &mut browser_host,
                    &mut child_windows,
                    &mut launch_guard,
                    control_flow,
                );
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(physical),
                ..
            } => {
                if window_id != main_window_id {
                    return;
                }
                let is_maximized = window.is_maximized();
                let is_fullscreen = window.fullscreen().is_some();
                bridge.set_chrome_state(is_maximized, is_fullscreen);

                let should_persist = last_size_persist.is_none_or(|prev| {
                    prev.elapsed() >= Duration::from_millis(WINDOW_SIZE_PERSIST_DEBOUNCE_MS)
                });
                if should_persist && !is_fullscreen && physical.width > 0 && physical.height > 0 {
                    last_size_persist = Some(Instant::now());
                    let scale = window.scale_factor().max(1.0);
                    let logical_w = (f64::from(physical.width) / scale) as f32;
                    let logical_h = (f64::from(physical.height) / scale) as f32;
                    let persisted = persistable_window_size(logical_w, logical_h, is_maximized);
                    let _ = crate::settings::update_field(
                        "desktopWindowSize",
                        Some(json!({
                            "width": persisted.width,
                            "height": persisted.height,
                            "maximized": persisted.maximized,
                        })),
                    );
                }
            }
            Event::UserEvent(ShellUserEvent::Command(command)) => match command {
                ShellCommand::StartDrag => {
                    let _ = window.drag_window();
                }
                ShellCommand::Minimize => {
                    window.set_minimized(true);
                }
                ShellCommand::ToggleMaximize => {
                    let next = !window.is_maximized();
                    window.set_maximized(next);
                    bridge.set_chrome_state(next, window.fullscreen().is_some());
                }
                ShellCommand::ToggleFullscreen => {
                    let next = if window.fullscreen().is_some() {
                        None
                    } else {
                        Some(Fullscreen::Borderless(None))
                    };
                    let is_fs = next.is_some();
                    window.set_fullscreen(next);
                    bridge.set_chrome_state(window.is_maximized(), is_fs);
                }
                ShellCommand::CloseWindow => {
                    handle_main_window_close(
                        &window,
                        tray_ready,
                        &bridge,
                        &mut browser_host,
                        &mut child_windows,
                        &mut launch_guard,
                        control_flow,
                    );
                }
                ShellCommand::ResetWindowSize => {
                    window.set_maximized(false);
                    window.set_inner_size(LogicalSize::new(
                        f64::from(DEFAULT_WINDOW_WIDTH),
                        f64::from(DEFAULT_WINDOW_HEIGHT),
                    ));
                    bridge.set_chrome_state(false, window.fullscreen().is_some());
                }
                ShellCommand::SetZoom(level) => {
                    let _ = webview.zoom(f64::from(zoom_factor(level)));
                }
                ShellCommand::SetTitleBarTheme(theme_key) => {
                    window.set_theme(parse_titlebar_theme(&theme_key));
                }
                ShellCommand::ToggleDevTools => {
                    if webview.is_devtools_open() {
                        webview.close_devtools();
                    } else {
                        webview.open_devtools();
                    }
                }
                ShellCommand::UpdateUnreadBadge(count) => {
                    if let Some(badge) = taskbar_badge.as_mut() {
                        badge.set_unread(&window, count);
                    }
                }
                ShellCommand::RelaunchApp => {
                    browser_host.close_all();
                    child_windows.clear();
                    bridge.shutdown();
                    let _ = launch_guard.take();
                    relaunch_current_process(&original_args);
                    *control_flow = ControlFlow::Exit;
                }
                ShellCommand::OpenWorkspacePath(path) => {
                    bridge.set_current_workspace(path.clone());
                    bridge.push_platform_event(
                        "openWorkspacePath",
                        Value::String(path.to_string_lossy().into_owned()),
                    );
                }
                ShellCommand::OpenChildWindow(kind) => {
                    let current_theme = crate::theme::load_appearance().theme.resolve(false);
                    open_or_focus_child_window(
                        &kind,
                        target,
                        &mut web_context,
                        &bridge,
                        current_theme,
                        &mut child_windows,
                    );
                }
                ShellCommand::ClearAllData => {
                    browser_host.close_all();
                    child_windows.clear();
                    bridge.shutdown();
                    let _ = launch_guard.take();
                    purge_all_local_data();
                    relaunch_current_process(&original_args);
                    *control_flow = ControlFlow::Exit;
                }
                ShellCommand::BrowserSyncSurface {
                    tab_id,
                    url,
                    x,
                    y,
                    width,
                    height,
                    scale_factor,
                    visible,
                } => {
                    let bounds = BrowserHostRect::from_logical(x, y, width, height, scale_factor);
                    if browser_host.has_tab(&tab_id) {
                        browser_host.set_tab_bounds(&tab_id, bounds);
                        browser_host.set_tab_visible(&tab_id, visible);
                    } else if let Some(initial_url) =
                        url.as_deref().map(str::trim).filter(|u| !u.is_empty())
                        && let Some(hwnd) = main_hwnd
                        && browser_host
                            .create_tab(hwnd, &tab_id, initial_url, bounds, visible)
                            .is_ok()
                    {
                        active_browser_tabs.insert(tab_id);
                    }
                    pump_browser_host_events(&browser_host, &browser_shared, &bridge);
                }
                ShellCommand::BrowserNavigate { tab_id, url } => {
                    if browser_host.has_tab(&tab_id) {
                        let _ = browser_host.navigate(&tab_id, &url);
                    } else if let Some(hwnd) = main_hwnd {
                        let bounds = BrowserHostRect {
                            x: 0.0,
                            y: 0.0,
                            width: 1.0,
                            height: 1.0,
                        };
                        if browser_host
                            .create_tab(hwnd, &tab_id, &url, bounds, false)
                            .is_ok()
                        {
                            active_browser_tabs.insert(tab_id);
                        }
                    }
                    pump_browser_host_events(&browser_host, &browser_shared, &bridge);
                }
                ShellCommand::BrowserReload { tab_id } => {
                    let _ = browser_host.reload(&tab_id);
                }
                ShellCommand::BrowserGoBack { tab_id } => {
                    let _ = browser_host.go_back(&tab_id);
                }
                ShellCommand::BrowserGoForward { tab_id } => {
                    let _ = browser_host.go_forward(&tab_id);
                }
                ShellCommand::BrowserStop { tab_id } => {
                    let _ = browser_host.stop(&tab_id);
                }
                ShellCommand::BrowserCloseTab { tab_id } => {
                    browser_host.close_tab(&tab_id);
                    active_browser_tabs.remove(&tab_id);
                }
                ShellCommand::BrowserSetZoom { tab_id, scale } => {
                    browser_host.zoom_tab(&tab_id, scale);
                }
            },
            Event::UserEvent(ShellUserEvent::LaunchForwarded(request)) => {
                show_window(&window);
                if let Some(route) = request.route() {
                    match route {
                        LaunchRoute::OpenWorkspace(path) => {
                            let pb = PathBuf::from(&path);
                            if pb.is_dir() {
                                bridge.set_current_workspace(pb.clone());
                                let _ = crate::workspace::record_workspace_opened(&pb);
                                bridge.push_platform_event(
                                    "openWorkspacePath",
                                    Value::String(path),
                                );
                            }
                        }
                        LaunchRoute::DeepLink(DeepLinkRoute::ShareImport {
                            code: Some(code),
                            ..
                        }) => {
                            bridge.push_platform_event("shareImport", json!({ "code": code }));
                        }
                        LaunchRoute::DeepLink(DeepLinkRoute::OAuthCallback { url, .. }) => {
                            bridge.push_platform_event("oauthCallback", json!(url));
                        }
                        LaunchRoute::DeepLink(DeepLinkRoute::WorkspaceOpen {
                            path: Some(path),
                            ..
                        }) => {
                            let pb = PathBuf::from(&path);
                            if pb.is_dir() {
                                bridge.set_current_workspace(pb.clone());
                                let _ = crate::workspace::record_workspace_opened(&pb);
                                bridge.push_platform_event(
                                    "openWorkspacePath",
                                    Value::String(path),
                                );
                            }
                        }
                        LaunchRoute::DeepLink(_) => {}
                    }
                }
            }
            Event::UserEvent(ShellUserEvent::Tray(tray_event)) => match tray_event {
                TrayEvent::Activate | TrayEvent::Command(TrayCommand::Open) => {
                    show_window(&window);
                }
                TrayEvent::Command(TrayCommand::NewTask) => {
                    show_window(&window);
                    bridge.push_platform_event("newTask", Value::Null);
                }
                TrayEvent::Command(TrayCommand::OpenWorkspace) => {
                    show_window(&window);
                    bridge.push_platform_event("openWorkspace", Value::Null);
                }
                TrayEvent::Command(TrayCommand::CheckForUpdates) => {
                    show_window(&window);
                    crate::rpc::updater_share::trigger_update_check(&bridge);
                }
                TrayEvent::Command(TrayCommand::ShowAbout) => {
                    show_window(&window);
                    bridge.push_platform_event("openAboutDialog", crate::rpc::about_info_json());
                }
                TrayEvent::Command(TrayCommand::ExportLogs) => {
                    if let Ok(path) = crate::logging::export_logs_now() {
                        let _ = crate::platform::reveal_in_file_manager(&path);
                    }
                }
                TrayEvent::Command(TrayCommand::Quit) => {
                    browser_host.close_all();
                    child_windows.clear();
                    bridge.shutdown();
                    let _ = launch_guard.take();
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}

fn open_external_best_effort(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", url]);
        crate::platform::hide_console(&mut cmd);
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_allowlist_permits_internal_and_blocks_external() {
        assert!(is_internal_app_url("http://nibi.localhost/index.html"));
        assert!(is_internal_app_url("nibi://localhost/index.html"));
        assert!(is_internal_app_url("about:blank"));
        assert!(is_internal_app_url("blob:http://nibi.localhost/abc"));
        assert!(is_internal_app_url(
            "http://nibi-plugin-sandbox.localhost/sb-1/index.html"
        ));
        assert!(is_internal_app_url("nibi-plugin-sandbox://sb-1/index.html"));
        assert!(!is_internal_app_url("https://example.com/phish"));
        assert!(!is_internal_app_url("http://example.com/"));
        assert!(!is_internal_app_url("mailto:user@example.com"));
        assert!(!is_internal_app_url("file:///etc/passwd"));
    }

    #[test]
    fn maps_child_window_routes() {
        let (rm_url, _, _, _) = child_window_spec("resource-manager").expect("resource-manager");
        assert!(rm_url.ends_with("/resource-manager.html"));
        let (cua_url, _, _, _) =
            child_window_spec("cua-permission-panel").expect("cua-permission-panel");
        assert!(cua_url.ends_with("/cua-permission-panel.html"));
        let (upd_url, _, _, _) = child_window_spec("update-status").expect("update-status");
        assert!(upd_url.ends_with("/index.html?windowKind=update-status"));
        assert!(child_window_spec("unknown").is_none());
    }
}
