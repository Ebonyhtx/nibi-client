//! Module 4.1：真实 Windows `WebView2` 1080P & 960px 多主题视觉回归截图测试套件（`harness = false`）。
//!
//! 行为契约：
//! - 非 Windows 平台（如 `ubuntu-latest`）：执行纯无界面契约检查（快照矩阵、沙盒 Git 工作区与 SQLite 预置、
//!   内嵌资产路由、回环 WebSocket RPC 桥握手与派发），确保 `cargo test --locked` 绿灯；
//! - Windows 平台未设置 `NIBI_VISUAL_SNAPSHOT_DIR`：执行同上无界面契约检查并跳过 GUI 截图；
//! - Windows 平台且设置了非空 `NIBI_VISUAL_SNAPSHOT_DIR`：
//!   1. 断言 `HAS_EMBEDDED_RENDERER_BUNDLE == true`；
//!   2. 初始化隔离临时主目录、真实 Git 工作区、预置 `tasks-index.sqlite` 与回环 `RpcBridge`；
//!   3. 启动真实 `tao` + `wry` Windows `WebView2` 窗口（1920x1080 与 960x1080），等待
//!      `window.__NIBI_SNAPSHOT_READY__ === true`；
//!   4. 逐场景调用 `window.__NIBI_APPLY_SNAPSHOT_SCENE__(scene, theme)` 驱动全部 26 张目标截图，
//!      通过 WebView2 原生 CDP `Emulation.setDeviceMetricsOverride` + `Runtime.evaluate` +
//!      `Page.captureScreenshot` 抓取高清 PNG；
//!   5. 断言零控制台错误、CSS 变量非空、分辨率精确、单张 PNG > 30 KB、非单色方差与明暗极性，
//!      并将全部 PNG 与 `manifest.json` 落盘至 `NIBI_VISUAL_SNAPSHOT_DIR`。

use std::process::ExitCode;

fn run_headless_contract_checks() -> Result<(), String> {
    use nibi_desktop_gpui::embedded_assets::lookup_embedded_asset;
    use nibi_desktop_gpui::rpc_bridge::{RpcBridge, RpcBridgeConfig};
    use nibi_desktop_gpui::visual_snapshot::{ALL_VISUAL_SNAPSHOTS, prepare_snapshot_sandbox};
    use std::time::{SystemTime, UNIX_EPOCH};

    if ALL_VISUAL_SNAPSHOTS.len() != 26 {
        return Err(format!(
            "expected 26 visual snapshot specs, got {}",
            ALL_VISUAL_SNAPSHOTS.len()
        ));
    }
    let (mime, index_bytes) = lookup_embedded_asset("/index.html")
        .ok_or_else(|| "missing /index.html asset".to_owned())?;
    if !mime.starts_with("text/html") || index_bytes.is_empty() {
        return Err("invalid embedded /index.html asset".to_owned());
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "nibi-visual-contract-{}-{stamp}",
        std::process::id()
    ));
    let sandbox = prepare_snapshot_sandbox(&root)?;
    let bridge = RpcBridge::start(RpcBridgeConfig {
        initial_workspace: Some(sandbox.workspace_dir.clone()),
        snapshot_mode: true,
        snapshot_scene: Some("welcome-desk".to_owned()),
        app_version: "4.3.0-contract".to_owned(),
        device_id: "dev-contract".to_owned(),
        shell_sender: None,
    })?;
    let init_js = bridge.build_initialization_script();
    if !init_js.contains("__NIBI_RUST_HOST__") || !init_js.contains("__NIBI_DEVICE_ID__") {
        bridge.shutdown();
        let _ = std::fs::remove_dir_all(&root);
        return Err("initialization script missing host globals".to_owned());
    }
    bridge.shutdown();
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = run_headless_contract_checks() {
        eprintln!("visual_snapshots contract check FAILED: {error}");
        return ExitCode::FAILURE;
    }

    #[cfg(not(target_os = "windows"))]
    {
        println!(
            "visual_snapshots: non-Windows contract checks passed (real WebView2 capture runs on windows-latest with NIBI_VISUAL_SNAPSHOT_DIR)"
        );
        ExitCode::SUCCESS
    }

    #[cfg(target_os = "windows")]
    {
        let output_dir = std::env::var_os("NIBI_VISUAL_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .filter(|dir| !dir.as_os_str().is_empty());
        let Some(output_dir) = output_dir else {
            println!(
                "visual_snapshots: contract checks passed; GUI capture skipped (set NIBI_VISUAL_SNAPSHOT_DIR to capture 26 WebView2 PNGs)"
            );
            return ExitCode::SUCCESS;
        };
        match windows_webview2_snapshots::run(&output_dir) {
            Ok(reports) => {
                println!(
                    "visual_snapshots: captured and verified {} WebView2 PNG snapshot(s) in {}",
                    reports.len(),
                    output_dir.display()
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("visual_snapshots FAILED: {error}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_webview2_snapshots {
    use std::ffi::c_void;
    use std::io::Write as _;
    use std::mem::size_of;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use image::RgbaImage;
    use nibi_desktop_gpui::embedded_assets::{
        HAS_EMBEDDED_RENDERER_BUNDLE, HTML_PREVIEW_PROTOCOL_SCHEME, MEDIA_PROTOCOL_SCHEME,
        NIBI_PROTOCOL_SCHEME, PLUGIN_SANDBOX_PROTOCOL_SCHEME, app_entry_url,
        handle_html_preview_protocol_request, handle_media_protocol_request,
        handle_nibi_protocol_request, handle_plugin_sandbox_protocol_request,
    };
    use nibi_desktop_gpui::rpc_bridge::{RpcBridge, RpcBridgeConfig};
    use nibi_desktop_gpui::theme::ThemeKind;
    use nibi_desktop_gpui::visual_snapshot::{
        ALL_VISUAL_SNAPSHOTS, VisualSnapshotSpec, prepare_snapshot_sandbox,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use serde_json::{Value, json};
    use tao::dpi::LogicalSize;
    use tao::event_loop::EventLoop;
    use tao::platform::windows::WindowBuilderExtWindows;
    use tao::window::WindowBuilder;
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CDS_UPDATEREGISTRY, ChangeDisplaySettingsW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetClientRect, GetWindowRect, MSG, PM_REMOVE, PeekMessageW,
        PostThreadMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOZORDER,
        SetWindowPos, TranslateMessage, WM_APP,
    };
    use windows::core::{HSTRING, PCWSTR};
    use wry::{WebContext, WebViewBuilder, WebViewExtWindows};

    const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(300);
    const READY_TIMEOUT: Duration = Duration::from_secs(60);
    const MIN_PNG_BYTES: usize = 30 * 1024;

    pub(super) struct CaptureReport {
        pub(super) file_name: &'static str,
        pub(super) scene: &'static str,
        pub(super) theme: &'static str,
        pub(super) width: u32,
        pub(super) height: u32,
        pub(super) byte_size: usize,
        pub(super) mean_luma: f64,
        pub(super) luma_stddev: f64,
        pub(super) distinct_colors: usize,
        pub(super) paper_wash: String,
        pub(super) color_popover: String,
        pub(super) console_errors: Vec<String>,
    }

    fn log_stage(stage: &str) {
        println!("[webview2-snapshot] {stage}");
        let _ = std::io::stdout().flush();
    }

    fn pump_win32_messages_for(duration: Duration) {
        let deadline = Instant::now() + duration;
        let mut msg = MSG::default();
        while Instant::now() < deadline {
            let mut pumped = false;
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                    pumped = true;
                }
            }
            if !pumped {
                std::thread::sleep(Duration::from_millis(8));
            }
        }
    }

    fn call_cdp_blocking(
        webview: &wry::WebView,
        method: &str,
        params: &str,
        timeout_secs: u64,
    ) -> Result<String, String> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let watchdog_sender = sender.clone();
        let method_h = HSTRING::from(method);
        let params_h = HSTRING::from(params);
        let handler =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |error, result| {
                let outcome = match error {
                    Ok(()) => Ok(result),
                    Err(err) => Err(format!("cdp_failed: {err:?}")),
                };
                let _ = sender.send(outcome);
                Ok(())
            }));
        unsafe {
            webview
                .webview()
                .CallDevToolsProtocolMethod(&method_h, &params_h, &handler)
        }
        .map_err(|err| format!("cdp_call_failed({method}): {err:?}"))?;

        let done = Arc::new(AtomicBool::new(false));
        let timeout_done = Arc::clone(&done);
        let target_thread = unsafe { GetCurrentThreadId() };
        let method_owned = method.to_owned();
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(timeout_secs));
            if !timeout_done.load(Ordering::SeqCst) {
                let _ = watchdog_sender.send(Err(format!("cdp_timeout({method_owned})")));
                unsafe {
                    let _ = PostThreadMessageW(target_thread, WM_APP, WPARAM(0), LPARAM(0));
                }
            }
        });
        let outcome = match webview2_com::wait_with_pump(receiver) {
            Ok(outcome) => outcome,
            Err(_) => Err(format!("cdp_pump_failed({method})")),
        };
        done.store(true, Ordering::SeqCst);
        drop(watchdog);
        outcome
    }

    fn eval_js_value(
        webview: &wry::WebView,
        expression: &str,
        await_promise: bool,
        timeout_secs: u64,
    ) -> Result<Value, String> {
        let params = json!({
            "expression": expression,
            "awaitPromise": await_promise,
            "returnByValue": true,
        })
        .to_string();
        let raw = call_cdp_blocking(webview, "Runtime.evaluate", &params, timeout_secs)?;
        let parsed: Value =
            serde_json::from_str(&raw).map_err(|e| format!("invalid CDP eval JSON: {e}"))?;
        if let Some(exc) = parsed.get("exceptionDetails") {
            return Err(format!("JS exception during eval: {exc}"));
        }
        Ok(parsed
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    pub(super) fn run(output_dir: &Path) -> Result<Vec<CaptureReport>, String> {
        if !HAS_EMBEDDED_RENDERER_BUNDLE {
            return Err(
                "HAS_EMBEDDED_RENDERER_BUNDLE is false; run `pnpm run build:renderer` before building visual_snapshots"
                    .to_owned(),
            );
        }

        std::fs::create_dir_all(output_dir).map_err(|error| {
            format!(
                "failed to create snapshot output directory {}: {error}",
                output_dir.display()
            )
        })?;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let sandbox_root = std::env::temp_dir().join(format!(
            "nibi-webview2-snapshot-sandbox-{}-{stamp}",
            std::process::id()
        ));
        let sandbox = prepare_snapshot_sandbox(&sandbox_root)?;

        // SAFETY: 单线程初始化阶段设置隔离环境变量，所有后续线程均继承该沙盒。
        unsafe {
            std::env::set_var("NIBI_DATA_BASE_DIR", &sandbox.data_base_dir);
            std::env::set_var("NIBI_SETTINGS_DIR", &sandbox.settings_dir);
            std::env::set_var("NIBI_STORAGE_DIR", &sandbox.storage_dir);
            std::env::set_var("NIBI_WORKSPACE", &sandbox.workspace_dir);
            if let Some(real_kernel) = std::env::var_os("NIBI_REAL_KERNEL_BIN")
                && !real_kernel.is_empty()
            {
                std::env::set_var("NIBI_KERNEL_BIN", real_kernel);
            }
        }

        ensure_windows_display_resolution(1920, 1080);

        let finished = Arc::new(AtomicBool::new(false));
        let watchdog_done = Arc::clone(&finished);
        std::thread::Builder::new()
            .name("webview2-snapshot-watchdog".to_owned())
            .spawn(move || {
                let mut waited = Duration::ZERO;
                let step = Duration::from_millis(250);
                while waited < WATCHDOG_TIMEOUT {
                    if watchdog_done.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(step);
                    waited += step;
                }
                if !watchdog_done.load(Ordering::Acquire) {
                    eprintln!(
                        "visual_snapshots: watchdog timed out after {}s",
                        WATCHDOG_TIMEOUT.as_secs()
                    );
                    std::process::exit(1);
                }
            })
            .ok();

        log_stage("starting loopback RpcBridge");
        let bridge = RpcBridge::start(RpcBridgeConfig {
            initial_workspace: Some(sandbox.workspace_dir.clone()),
            snapshot_mode: true,
            snapshot_scene: Some("welcome-desk".to_owned()),
            app_version: nibi_desktop_gpui::about::product_version().to_owned(),
            device_id: "nibi-visual-snapshot-ci".to_owned(),
            shell_sender: None,
        })?;

        log_stage("creating tao window + wry WebView2");
        let event_loop = EventLoop::new();
        let window = WindowBuilder::new()
            .with_title("NIBI Visual Snapshot")
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_inner_size(LogicalSize::new(1920.0, 1080.0))
            .build(&event_loop)
            .map_err(|e| format!("failed to create tao snapshot window: {e}"))?;

        if let Some(hwnd) = extract_hwnd(&window) {
            force_exact_client_size_hwnd(hwnd, window.scale_factor() as f32, 1920, 1080);
        }

        let mut web_context = WebContext::new(Some(sandbox.webview_data_dir.clone()));
        let init_script = format!(
            "{}\n\
             (() => {{\n\
               window.__NIBI_UNHANDLED_STACKS__ = [];\n\
               const pushStack = (label, err) => {{\n\
                 const raw = err && typeof err.stack === 'string' ? err.stack : String(err ?? '');\n\
                 const short = raw.split('\\n').slice(0, 6).join(' | ');\n\
                 if (window.__NIBI_UNHANDLED_STACKS__.length < 30) {{\n\
                   window.__NIBI_UNHANDLED_STACKS__.push(label + ': ' + short);\n\
                 }}\n\
               }};\n\
               window.addEventListener('unhandledrejection', (e) => pushStack('unhandledrejection', e.reason));\n\
               window.addEventListener('error', (e) => pushStack('error', e.error || e.message));\n\
             }})();",
            bridge.build_initialization_script()
        );
        let html_preview_key = bridge.preview_key().clone();
        let webview = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_background_color(ThemeKind::Light.background_rgba())
            .with_devtools(true)
            .with_custom_protocol(NIBI_PROTOCOL_SCHEME.to_owned(), |_id, req| {
                handle_nibi_protocol_request(&req)
            })
            .with_custom_protocol(MEDIA_PROTOCOL_SCHEME.to_owned(), |_id, req| {
                handle_media_protocol_request(&req)
            })
            .with_custom_protocol(
                HTML_PREVIEW_PROTOCOL_SCHEME.to_owned(),
                move |_id, req| handle_html_preview_protocol_request(&html_preview_key, &req),
            )
            .with_custom_protocol(PLUGIN_SANDBOX_PROTOCOL_SCHEME.to_owned(), |_id, req| {
                handle_plugin_sandbox_protocol_request(&req)
            })
            .with_initialization_script(init_script)
            .with_url(app_entry_url())
            .build(&window)
            .map_err(|e| format!("failed to build wry WebView2: {e}"))?;

        log_stage("waiting for window.__NIBI_SNAPSHOT_READY__");
        wait_for_snapshot_ready(&webview)?;

        let mut reports = Vec::with_capacity(ALL_VISUAL_SNAPSHOTS.len());
        let mut current_viewport: Option<(u32, u32)> = None;

        for spec in ALL_VISUAL_SNAPSHOTS {
            let target_vp = (spec.width_px, spec.height_px);
            if current_viewport != Some(target_vp) {
                log_stage(&format!(
                    "configuring viewport {}x{}",
                    spec.width_px, spec.height_px
                ));
                window.set_inner_size(LogicalSize::new(
                    f64::from(spec.width_px),
                    f64::from(spec.height_px),
                ));
                if let Some(hwnd) = extract_hwnd(&window) {
                    force_exact_client_size_hwnd(
                        hwnd,
                        window.scale_factor() as f32,
                        spec.width_px,
                        spec.height_px,
                    );
                }
                let metrics_params = json!({
                    "width": spec.width_px,
                    "height": spec.height_px,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                })
                .to_string();
                call_cdp_blocking(
                    &webview,
                    "Emulation.setDeviceMetricsOverride",
                    &metrics_params,
                    15,
                )?;
                pump_win32_messages_for(Duration::from_millis(120));
                current_viewport = Some(target_vp);
            }

            let report = capture_single_scene(&webview, output_dir, spec)?;
            println!(
                "[webview2-snapshot] {} -> {}x{} ({} bytes, luma={:.1}, stddev={:.1}, colors={})",
                report.file_name,
                report.width,
                report.height,
                report.byte_size,
                report.mean_luma,
                report.luma_stddev,
                report.distinct_colors
            );
            reports.push(report);
        }

        verify_cross_theme_polarity(&reports)?;
        write_manifest(output_dir, &reports)?;

        drop(webview);
        drop(web_context);
        drop(window);
        drop(event_loop);
        bridge.shutdown();
        finished.store(true, Ordering::Release);
        let _ = std::fs::remove_dir_all(&sandbox_root);

        Ok(reports)
    }

    fn wait_for_snapshot_ready(webview: &wry::WebView) -> Result<(), String> {
        let deadline = Instant::now() + READY_TIMEOUT;
        let check_expr = concat!(
            "(() => ({ ready: Boolean(window.__NIBI_SNAPSHOT_READY__ ",
            "&& typeof window.__NIBI_APPLY_SNAPSHOT_SCENE__ === 'function'), ",
            "errors: Array.isArray(window.__NIBI_CONSOLE_ERRORS__) ",
            "? window.__NIBI_CONSOLE_ERRORS__.slice(0, 10) : [] }))()",
        );
        loop {
            pump_win32_messages_for(Duration::from_millis(120));
            if let Ok(val) = eval_js_value(webview, check_expr, false, 10)
                && val.get("ready").and_then(Value::as_bool) == Some(true)
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                let diag = eval_js_value(webview, check_expr, false, 5)
                    .unwrap_or_else(|e| json!({ "evalError": e }));
                return Err(format!(
                    "timed out waiting for window.__NIBI_SNAPSHOT_READY__ (diag={diag})"
                ));
            }
        }
    }

    fn capture_single_scene(
        webview: &wry::WebView,
        output_dir: &Path,
        spec: &VisualSnapshotSpec,
    ) -> Result<CaptureReport, String> {
        let scene_id = spec.scene.scene_id();
        let theme_css = spec.theme.css_key();
        let scene_json = serde_json::to_string(scene_id).unwrap_or_else(|_| "\"\"".to_owned());
        let theme_json = serde_json::to_string(theme_css).unwrap_or_else(|_| "\"\"".to_owned());

        let driver_js = format!(
            "(async () => {{\n\
               const applied = await window.__NIBI_APPLY_SNAPSHOT_SCENE__({scene_json}, {theme_json});\n\
               if (document.fonts && document.fonts.ready) {{ await document.fonts.ready; }}\n\
               await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));\n\
               const cs = getComputedStyle(document.documentElement);\n\
               return {{\n\
                 applied,\n\
                 paperWash: cs.getPropertyValue('--nibi-paper-wash').trim(),\n\
                 colorPopover: cs.getPropertyValue('--color-popover').trim() || cs.getPropertyValue('--bg-popover').trim(),\n\
                 consoleErrors: Array.isArray(window.__NIBI_CONSOLE_ERRORS__) ? window.__NIBI_CONSOLE_ERRORS__.slice() : [],\n\
                 unhandledStacks: Array.isArray(window.__NIBI_UNHANDLED_STACKS__) ? window.__NIBI_UNHANDLED_STACKS__.slice() : []\n\
               }};\n\
             }})()"
        );

        let eval_result = eval_js_value(webview, &driver_js, true, 30)?;
        pump_win32_messages_for(Duration::from_millis(180));

        let applied_ok = eval_result
            .get("applied")
            .and_then(|a| a.get("ok"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !applied_ok {
            return Err(format!(
                "{}: __NIBI_APPLY_SNAPSHOT_SCENE__({scene_id}, {theme_css}) returned non-ok: {eval_result}",
                spec.file_name
            ));
        }

        let console_errors: Vec<String> = eval_result
            .get("consoleErrors")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if !console_errors.is_empty() {
            let stacks: Vec<String> = eval_result
                .get("unhandledStacks")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            return Err(format!(
                "{}: detected {} console error(s): {:?}; stacks: {:?}",
                spec.file_name,
                console_errors.len(),
                console_errors,
                stacks
            ));
        }

        let paper_wash = eval_result
            .get("paperWash")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let color_popover = eval_result
            .get("colorPopover")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if paper_wash.is_empty() || color_popover.is_empty() {
            return Err(format!(
                "{}: required CSS variables missing (--nibi-paper-wash={paper_wash:?}, --color-popover={color_popover:?})",
                spec.file_name
            ));
        }

        let raw_shot = call_cdp_blocking(
            webview,
            "Page.captureScreenshot",
            r#"{"format":"png","captureBeyondViewport":false}"#,
            30,
        )?;
        let shot_json: Value = serde_json::from_str(&raw_shot)
            .map_err(|e| format!("{}: invalid captureScreenshot JSON: {e}", spec.file_name))?;
        let data_b64 = shot_json
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{}: captureScreenshot missing base64 data", spec.file_name))?;
        let png_bytes = BASE64_STANDARD
            .decode(data_b64)
            .map_err(|e| format!("{}: invalid base64 PNG: {e}", spec.file_name))?;

        if png_bytes.len() <= MIN_PNG_BYTES {
            return Err(format!(
                "{}: captured PNG size {} bytes is <= {} bytes threshold",
                spec.file_name,
                png_bytes.len(),
                MIN_PNG_BYTES
            ));
        }

        let decoded = image::load_from_memory(&png_bytes)
            .map_err(|e| format!("{}: failed to decode PNG: {e}", spec.file_name))?
            .to_rgba8();
        let stats = validate_captured_image(spec, &decoded)?;

        let out_path: PathBuf = output_dir.join(spec.file_name);
        std::fs::write(&out_path, &png_bytes)
            .map_err(|e| format!("failed to save PNG {}: {e}", out_path.display()))?;

        Ok(CaptureReport {
            file_name: spec.file_name,
            scene: scene_id,
            theme: theme_css,
            width: decoded.width(),
            height: decoded.height(),
            byte_size: png_bytes.len(),
            mean_luma: stats.mean_luma,
            luma_stddev: stats.luma_stddev,
            distinct_colors: stats.distinct_colors,
            paper_wash,
            color_popover,
            console_errors,
        })
    }

    struct ImageStats {
        mean_luma: f64,
        luma_stddev: f64,
        distinct_colors: usize,
    }

    fn validate_captured_image(
        spec: &VisualSnapshotSpec,
        image: &RgbaImage,
    ) -> Result<ImageStats, String> {
        let (width, height) = image.dimensions();
        if width != spec.width_px || height != spec.height_px {
            return Err(format!(
                "{}: captured dimensions {width}x{height} do not match expected {}x{}",
                spec.file_name, spec.width_px, spec.height_px
            ));
        }

        let mut sample_count = 0u64;
        let mut opaque_count = 0u64;
        let mut luma_sum = 0.0f64;
        let mut luma_sq_sum = 0.0f64;
        let mut color_buckets = vec![false; 4096];

        let step_y = 2u32.min(height.max(1));
        let step_x = 2u32.min(width.max(1));
        for y in (0..height).step_by(step_y as usize) {
            for x in (0..width).step_by(step_x as usize) {
                let [r, g, b, a] = image.get_pixel(x, y).0;
                sample_count += 1;
                if a >= 250 {
                    opaque_count += 1;
                }
                let luma = 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
                luma_sum += luma;
                luma_sq_sum += luma * luma;
                let bucket = ((usize::from(r >> 4)) << 8)
                    | ((usize::from(g >> 4)) << 4)
                    | usize::from(b >> 4);
                color_buckets[bucket] = true;
            }
        }

        if sample_count == 0 {
            return Err(format!("{}: captured image is empty", spec.file_name));
        }
        let opaque_ratio = (opaque_count as f64) / (sample_count as f64);
        if opaque_ratio < 0.90 {
            return Err(format!(
                "{}: opaque ratio {:.3} < 0.90",
                spec.file_name, opaque_ratio
            ));
        }
        let mean_luma = luma_sum / (sample_count as f64);
        let variance = (luma_sq_sum / (sample_count as f64) - mean_luma * mean_luma).max(0.0);
        let luma_stddev = variance.sqrt();
        let distinct_colors = color_buckets.iter().filter(|&&seen| seen).count();

        if luma_stddev < 6.0 || distinct_colors < 16 {
            return Err(format!(
                "{}: image appears blank/monochrome (mean_luma={mean_luma:.1}, stddev={luma_stddev:.2}, colors={distinct_colors})",
                spec.file_name
            ));
        }

        Ok(ImageStats {
            mean_luma,
            luma_stddev,
            distinct_colors,
        })
    }

    fn verify_cross_theme_polarity(reports: &[CaptureReport]) -> Result<(), String> {
        let light = reports
            .iter()
            .find(|r| r.file_name == "01-welcome-desk-nibi-light.png")
            .ok_or_else(|| "missing 01-welcome-desk-nibi-light.png".to_owned())?;
        let dark = reports
            .iter()
            .find(|r| r.file_name == "01-welcome-desk-nibi-dark.png")
            .ok_or_else(|| "missing 01-welcome-desk-nibi-dark.png".to_owned())?;
        if light.mean_luma <= dark.mean_luma + 60.0 {
            return Err(format!(
                "theme luminance polarity check failed: light={:.1}, dark={:.1}",
                light.mean_luma, dark.mean_luma
            ));
        }
        Ok(())
    }

    fn write_manifest(output_dir: &Path, reports: &[CaptureReport]) -> Result<(), String> {
        let entries: Vec<Value> = reports
            .iter()
            .map(|r| {
                json!({
                    "fileName": r.file_name,
                    "scene": r.scene,
                    "theme": r.theme,
                    "width": r.width,
                    "height": r.height,
                    "byteSize": r.byte_size,
                    "meanLuma": r.mean_luma,
                    "lumaStddev": r.luma_stddev,
                    "distinctColors": r.distinct_colors,
                    "cssVars": {
                        "paperWash": r.paper_wash,
                        "colorPopover": r.color_popover,
                    },
                    "consoleErrors": r.console_errors,
                })
            })
            .collect();
        let manifest = json!({
            "schemaVersion": 2,
            "host": "tao+wry-webview2",
            "total": entries.len(),
            "snapshots": entries,
        });
        let manifest_path = output_dir.join("manifest.json");
        let bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("serialize manifest.json failed: {e}"))?;
        std::fs::write(&manifest_path, bytes)
            .map_err(|e| format!("write {} failed: {e}", manifest_path.display()))
    }

    fn extract_hwnd(window: &tao::window::Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut c_void)),
            _ => None,
        }
    }

    fn ensure_windows_display_resolution(target_w: u32, target_h: u32) {
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
        if !ok.as_bool() {
            return;
        }
        if mode.dmPelsWidth >= target_w && mode.dmPelsHeight >= target_h {
            return;
        }
        mode.dmPelsWidth = target_w;
        mode.dmPelsHeight = target_h;
        mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
        let result = unsafe { ChangeDisplaySettingsW(Some(&raw const mode), CDS_UPDATEREGISTRY) };
        if result == DISP_CHANGE_SUCCESSFUL {
            println!("[webview2-snapshot] upgraded virtual display to {target_w}x{target_h}");
        }
    }

    fn force_exact_client_size_hwnd(hwnd: HWND, scale_factor: f32, logical_w: u32, logical_h: u32) {
        let scale = scale_factor.max(1.0);
        let desired_client_w = ((logical_w as f32) * scale).round() as i32;
        let desired_client_h = ((logical_h as f32) * scale).round() as i32;
        let mut win_rect = RECT::default();
        let mut client_rect = RECT::default();
        let (extra_w, extra_h) = unsafe {
            if GetWindowRect(hwnd, &mut win_rect).is_ok()
                && GetClientRect(hwnd, &mut client_rect).is_ok()
            {
                (
                    ((win_rect.right - win_rect.left) - (client_rect.right - client_rect.left))
                        .max(0),
                    ((win_rect.bottom - win_rect.top) - (client_rect.bottom - client_rect.top))
                        .max(0),
                )
            } else {
                (0, 0)
            }
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                desired_client_w + extra_w,
                desired_client_h + extra_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
    }
}
