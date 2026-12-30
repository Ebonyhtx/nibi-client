//! 纯 Rust 跨平台桌面窗口壳（`tao` + `wry` WebView2 / WebKit2GTK 4.1）。
//!
//! 职责边界：
//! - 创建无边框原生窗口（Windows 启用 `with_undecorated_shadow(true)` 与任务栏未读角标/托盘；
//!   Linux 通过 `WindowExtUnix::default_vbox()` + `WebViewBuilderExtUnix::build_gtk(vbox)` 挂载
//!   WebKit2GTK 4.1，兼顾 X11 与 Wayland）；
//! - 将编译期静态内嵌的 Vite 前端通过自定义协议 `nibi://`（Windows `http://nibi.localhost/index.html`，
//!   Linux `nibi://localhost/index.html`）挂载至 WebView，并注入 `window.__NIBI_RUST_HOST__` 与
//!   `window.__NIBI_DEVICE_ID__`；
//! - 将 `RpcBridge` 发来的 `ShellCommand`（无边框拖拽、最小化/最大化/全屏、缩放、DevTools、标题栏主题、
//!   关闭到托盘）、单实例深链转交与系统托盘菜单统一汇入 `tao` 主事件循环。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Fullscreen, Icon, Theme as TaoTheme, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

use crate::embedded_assets::{
    MEDIA_PROTOCOL_SCHEME, NIBI_PROTOCOL_SCHEME, app_entry_url, handle_media_protocol_request,
    handle_nibi_protocol_request,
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

/// 启动 `tao` + `wry` 主窗口与回环 WebSocket RPC 桥（阻塞至主窗口退出）。
pub fn run_desktop_shell(launch: ShellLaunch) -> Result<(), String> {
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

    bridge.set_chrome_state(window.is_maximized(), window.fullscreen().is_some());

    let webview_data_dir = resolve_webview_data_dir();
    let _ = std::fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));

    let init_script = bridge.build_initialization_script();
    let entry_url = app_entry_url();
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
    let launch_guard = launch.guard;
    let mut last_size_persist: Option<Instant> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _keep_alive = (&web_context, &tray, &launch_guard);

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let current_settings = crate::settings::load_settings();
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
                        if !hide_window(&window) {
                            bridge.shutdown();
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                    WindowCloseAction::Quit | WindowCloseAction::ShowWorktreeQuitConfirm => {
                        bridge.shutdown();
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(physical),
                ..
            } => {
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
                    bridge.shutdown();
                    *control_flow = ControlFlow::Exit;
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
                    let _ = webview.load_url(entry_url);
                }
                ShellCommand::OpenWorkspacePath(path) => {
                    bridge.set_current_workspace(path.clone());
                    bridge.push_platform_event(
                        "openWorkspacePath",
                        serde_json::Value::String(path.to_string_lossy().into_owned()),
                    );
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
                                    serde_json::Value::String(path),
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
                                    serde_json::Value::String(path),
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
                    bridge.push_platform_event("newTask", serde_json::Value::Null);
                }
                TrayEvent::Command(TrayCommand::OpenWorkspace) => {
                    show_window(&window);
                    bridge.push_platform_event("openWorkspace", serde_json::Value::Null);
                }
                TrayEvent::Command(TrayCommand::CheckForUpdates) => {
                    show_window(&window);
                    bridge.push_platform_event(
                        "updateCheckResult",
                        json!({
                            "kind": "up-to-date",
                            "currentVersion": crate::about::product_version(),
                        }),
                    );
                }
                TrayEvent::Command(TrayCommand::ShowAbout) => {
                    show_window(&window);
                }
                TrayEvent::Command(TrayCommand::ExportLogs) => {
                    if let Ok(path) = crate::logging::export_logs_now() {
                        let _ = crate::platform::reveal_in_file_manager(&path);
                    }
                }
                TrayEvent::Command(TrayCommand::Quit) => {
                    bridge.shutdown();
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
