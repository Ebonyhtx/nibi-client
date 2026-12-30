//! 云端 `windows-latest` 真实窗口 1080P/HiDPI 自动视觉截图测试套件（`harness = false`）。
//!
//! 行为契约：
//! - 非 Windows 平台或未设置非空环境变量 `NIBI_VISUAL_SNAPSHOT_DIR` 时，优雅打印跳过说明并以
//!   `ExitCode::SUCCESS` 退出（保障 `ubuntu-latest` 与常规本地/CI `cargo test --locked` 绿灯）；
//! - Windows 平台且设置了 `NIBI_VISUAL_SNAPSHOT_DIR` 时：
//!   1. 使用独立临时配置/数据/工作区沙盒，避免读写宿主真实配置；
//!   2. 启动真实 `gpui_kit::application().with_assets(NibiAssets)` 并注册随包 OFL 字体；
//!   3. 打开真实 `1920x1080` 与 `960x900` 窗口，逐一注入全部 19 个视觉场景与 4 套主题，
//!      泵多帧并短暂等待后台 Tree-sitter `DiffState` 语法高亮解析完成；
//!   4. 优先经真实 Direct3D 11 渲染目标 `window.render_to_image()` 读回精确 RGBA 像素，
//!      若异常则回退 Win32 `raw_window_handle` -> `HWND` + `PrintWindow(..., PW_RENDERFULLCONTENT)`；
//!   5. 对每张 PNG 断言分辨率、非单色像素方差、不透明覆盖率及明暗主题亮度对比，全部落盘保存。

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(not(target_os = "windows"))]
    {
        println!(
            "visual_snapshots: skipped on non-Windows platform (runs on windows-latest with NIBI_VISUAL_SNAPSHOT_DIR)"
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
                "visual_snapshots: skipped (set NIBI_VISUAL_SNAPSHOT_DIR to capture 19 PNG snapshots)"
            );
            return ExitCode::SUCCESS;
        };
        match windows_snapshots::run(&output_dir) {
            Ok(reports) => {
                println!(
                    "visual_snapshots: captured and verified {} PNG snapshot(s) in {}",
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
mod windows_snapshots {
    use std::ffi::c_void;
    use std::io::Write as _;
    use std::mem::size_of;
    use std::path::{Path, PathBuf};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use gpui_kit::component::TitleBar;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, AsyncApp, Bounds, Entity, Window, WindowBounds,
        WindowOptions, point, px, size,
    };
    use image::RgbaImage;
    use nibi_desktop_gpui::app::{AppLaunch, NibiDesktopApp};
    use nibi_desktop_gpui::launch::LaunchRequest;
    use nibi_desktop_gpui::visual_snapshot::{
        ALL_VISUAL_SNAPSHOTS, VisualSnapshotSpec, prepare_snapshot_sandbox,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CDS_UPDATEREGISTRY, ChangeDisplaySettingsW,
        CreateCompatibleBitmap, CreateCompatibleDC, DEVMODEW, DIB_RGB_COLORS,
        DISP_CHANGE_SUCCESSFUL, DM_PELSHEIGHT, DM_PELSWIDTH, DeleteDC, DeleteObject,
        ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetDC, GetDIBits, HGDIOBJ, ReleaseDC,
        SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSENDCHANGING, SWP_NOZORDER,
        SetWindowPos,
    };
    use windows::core::PCWSTR;

    /// Win32 `PrintWindow` 标志：采集 DirectComposition / D3D11 合成后的完整客户区内容。
    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
    /// 云端 19 张截图总看门狗上限，防止任何平台消息循环挂死耗尽 CI 预算。
    const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(240);

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(hwnd: *mut c_void, hdc_blt: *mut c_void, flags: u32) -> i32;
    }

    pub(super) struct CaptureReport {
        pub(super) file_name: &'static str,
        pub(super) width: u32,
        pub(super) height: u32,
        pub(super) scale_factor: f32,
        pub(super) mean_luma: f64,
        pub(super) luma_stddev: f64,
        pub(super) distinct_colors: usize,
        pub(super) capture_path: &'static str,
    }

    fn log_stage(stage: &str) {
        println!("[visual-snapshot] stage: {stage}");
        let _ = std::io::stdout().flush();
    }

    pub(super) fn run(output_dir: &Path) -> Result<Vec<CaptureReport>, String> {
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
            "nibi-visual-snapshot-sandbox-{}-{stamp}",
            std::process::id()
        ));
        let sandbox = prepare_snapshot_sandbox(&sandbox_root)?;

        // 在启动 GPUI 线程之前设置隔离环境变量，确保 ShellPaths/TaskIndex/Settings 全在沙盒内。
        // SAFETY: 此时仅主线程在运行，尚未启动 GPUI / 后台执行器线程。
        unsafe {
            std::env::set_var("NIBI_DATA_BASE_DIR", &sandbox.data_base_dir);
            std::env::set_var("NIBI_SETTINGS_DIR", &sandbox.settings_dir);
            std::env::set_var("NIBI_STORAGE_DIR", &sandbox.storage_dir);
            std::env::set_var("NIBI_WORKSPACE", &sandbox.workspace_dir);
        }

        ensure_windows_display_resolution(1920, 1080);

        let finished = Arc::new(AtomicBool::new(false));
        let watchdog_done = Arc::clone(&finished);
        std::thread::Builder::new()
            .name("visual-snapshot-watchdog".to_owned())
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

        type CaptureOutcome = Result<Vec<CaptureReport>, String>;
        type SnapshotResultSlot = Arc<Mutex<Option<CaptureOutcome>>>;

        let result_slot: SnapshotResultSlot = Arc::new(Mutex::new(None));
        let slot_for_app = Arc::clone(&result_slot);
        let out_dir_for_app = output_dir.to_path_buf();

        gpui_kit::application()
            .with_assets(nibi_desktop_gpui::NibiAssets)
            .run(move |cx| {
                log_stage("gpui_kit::init");
                gpui_kit::init(cx);
                log_stage("register_bundled_fonts");
                nibi_desktop_gpui::register_bundled_fonts(cx);
                log_stage("sync_initial_theme");
                let initial_theme = nibi_desktop_gpui::theme::ThemeKind::Light;
                let initial_appearance =
                    nibi_desktop_gpui::appearance::AppearanceSettings::default();
                let initial_palette = initial_theme.palette();
                nibi_desktop_gpui::theme::sync_gpui_component_theme(
                    initial_theme,
                    &initial_palette,
                    &initial_appearance,
                    None,
                    cx,
                );

                let slot = Arc::clone(&slot_for_app);
                let out_dir = out_dir_for_app.clone();
                log_stage("spawn_capture_task");
                cx.spawn(async move |cx| {
                    let mut active_window: Option<ActiveSnapshotWindow> = None;
                    let outcome = capture_all_snapshots(&out_dir, &mut active_window, cx).await;
                    *slot.lock().unwrap_or_else(|err| err.into_inner()) = Some(outcome);
                    if let Some((_, _, handle, entity)) = active_window.take() {
                        close_snapshot_window(handle, entity, cx).await;
                    }
                    log_stage("quit");
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });

        finished.store(true, Ordering::Release);
        let _ = std::fs::remove_dir_all(&sandbox_root);

        let outcome = result_slot
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take()
            .unwrap_or_else(|| {
                Err("GPUI application exited before visual snapshot task completed".to_owned())
            })?;

        verify_cross_theme_polarity(&outcome)?;
        Ok(outcome)
    }

    type ActiveSnapshotWindow = (u32, u32, AnyWindowHandle, Entity<NibiDesktopApp>);

    async fn capture_all_snapshots(
        output_dir: &Path,
        active_window: &mut Option<ActiveSnapshotWindow>,
        cx: &mut AsyncApp,
    ) -> Result<Vec<CaptureReport>, String> {
        let mut reports = Vec::with_capacity(ALL_VISUAL_SNAPSHOTS.len());

        for spec in ALL_VISUAL_SNAPSHOTS {
            let needs_new_window = active_window
                .as_ref()
                .is_none_or(|(w, h, _, _)| *w != spec.width_px || *h != spec.height_px);
            if needs_new_window {
                // 先开新窗口再关旧窗口，确保 Windows 上 GPUI 窗口数始终 >= 1，
                // 避免窗口归零触发自动 PostQuitMessage 提前退出应用循环。
                let (handle, entity) = open_snapshot_window(spec.width_px, spec.height_px, cx)
                    .await
                    .map_err(|error| {
                        format!(
                            "failed to open {}x{} window for {}: {error}",
                            spec.width_px, spec.height_px, spec.file_name
                        )
                    })?;
                if let Some((_, _, old_handle, old_entity)) =
                    active_window.replace((spec.width_px, spec.height_px, handle, entity))
                {
                    close_snapshot_window(old_handle, old_entity, cx).await;
                }
            }

            let Some((_, _, handle, ref entity)) = *active_window else {
                return Err("snapshot window unexpectedly missing".to_owned());
            };
            let report = capture_single_snapshot(output_dir, spec, handle, entity, cx).await?;
            println!(
                "[visual-snapshot] {} -> {}x{} (scale={:.2}, luma={:.1}, stddev={:.1}, colors={}, via={})",
                report.file_name,
                report.width,
                report.height,
                report.scale_factor,
                report.mean_luma,
                report.luma_stddev,
                report.distinct_colors,
                report.capture_path
            );
            reports.push(report);
        }

        if reports.len() != ALL_VISUAL_SNAPSHOTS.len() {
            return Err(format!(
                "expected {} snapshots, captured {}",
                ALL_VISUAL_SNAPSHOTS.len(),
                reports.len()
            ));
        }

        Ok(reports)
    }

    async fn open_snapshot_window(
        width_px: u32,
        height_px: u32,
        cx: &mut AsyncApp,
    ) -> Result<(AnyWindowHandle, Entity<NibiDesktopApp>), String> {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.0), px(0.0)),
                size: size(px(width_px as f32), px(height_px as f32)),
            })),
            window_min_size: Some(size(px(320.0), px(320.0))),
            titlebar: Some(TitleBar::title_bar_options()),
            app_owns_titlebar_drag: true,
            focus: false,
            show: true,
            ..Default::default()
        };

        log_stage(&format!("open_window({width_px}x{height_px})"));
        let opening = cx.update(|cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                let launch = AppLaunch {
                    initial: LaunchRequest::default(),
                    receiver: None,
                    guard: None,
                };
                cx.new(|cx| NibiDesktopApp::new(window, cx, launch))
            })
        });

        let (handle, entity) = opening
            .await
            .map_err(|error| format!("gpui_kit::open_window failed: {error:#}"))?;
        log_stage(&format!("window_opened({width_px}x{height_px})"));

        // 先读取 HWND 与 DPI，退出 handle.update 释放 AppCell 借用后再调用 SetWindowPos，
        // 避免同步 WM_SIZE / WM_WINDOWPOSCHANGED 重入正在借用 AppCell 的闭包。
        let hwnd_and_scale = handle
            .update(cx, |_, window, _| {
                (extract_hwnd(window), window.scale_factor())
            })
            .ok();
        if let Some((Some(hwnd), scale)) = hwnd_and_scale {
            force_exact_client_size_hwnd(hwnd, scale, width_px, height_px);
        }

        // 给 Win32 WM_SIZE 与 Direct3D 11 渲染目标重建留出消息循环时间。
        for delay_ms in [50u64, 50] {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms))
                .await;
            let _ = handle.update(cx, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            });
        }

        Ok((handle, entity))
    }

    async fn close_snapshot_window(
        handle: AnyWindowHandle,
        entity: Entity<NibiDesktopApp>,
        cx: &mut AsyncApp,
    ) {
        let _ = handle.update(cx, |_, window, cx| {
            entity.update(cx, |app, _cx| {
                app.shutdown_for_visual_snapshot_exit();
            });
            window.remove_window();
        });
        cx.background_executor()
            .timer(Duration::from_millis(40))
            .await;
    }

    async fn capture_single_snapshot(
        output_dir: &Path,
        spec: &VisualSnapshotSpec,
        handle: AnyWindowHandle,
        entity: &Entity<NibiDesktopApp>,
        cx: &mut AsyncApp,
    ) -> Result<CaptureReport, String> {
        log_stage(&format!("apply_scene({})", spec.file_name));
        let app_entity = entity.clone();
        handle
            .update(cx, |_, window, cx| {
                app_entity.update(cx, |app, cx| {
                    app.apply_visual_snapshot_scene(spec.scene, spec.theme, window, cx);
                });
                window.render_frame(cx);
            })
            .map_err(|error| format!("apply scene {} failed: {error:#}", spec.file_name))?;

        // 泵多帧并等待后台 Tree-sitter DiffState / 语法高亮解析任务落盘完成。
        log_stage(&format!("render_frame({})", spec.file_name));
        for delay_ms in [40u64, 150, 90] {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms))
                .await;
            handle
                .update(cx, |_, window, cx| {
                    window.simulate_next_frame(cx);
                    window.render_frame(cx);
                })
                .map_err(|error| format!("pump frame {} failed: {error:#}", spec.file_name))?;
        }

        log_stage(&format!("render_to_image({})", spec.file_name));
        let (image, scale_factor, capture_path) = handle
            .update(cx, |_, window, cx| {
                window.render_frame(cx);
                let scale = window.scale_factor();
                match window.render_to_image() {
                    Ok(image) => Ok((image, scale, "d3d11-render_to_image")),
                    Err(primary_err) => {
                        eprintln!(
                            "[visual-snapshot] render_to_image failed for {} ({primary_err:#}); trying PrintWindow fallback",
                            spec.file_name
                        );
                        capture_window_print_window_fallback(window)
                            .map(|image| (image, scale, "win32-PrintWindow"))
                            .map_err(|fallback_err| {
                                format!(
                                    "render_to_image failed ({primary_err:#}) and PrintWindow fallback failed ({fallback_err})"
                                )
                            })
                    }
                }
            })
            .map_err(|error| format!("window update for capture {} failed: {error:#}", spec.file_name))??;

        let stats = validate_captured_image(spec, &image, scale_factor)?;
        let out_path: PathBuf = output_dir.join(spec.file_name);
        image
            .save(&out_path)
            .map_err(|error| format!("failed to save PNG {}: {error}", out_path.display()))?;

        Ok(CaptureReport {
            file_name: spec.file_name,
            width: image.width(),
            height: image.height(),
            scale_factor,
            mean_luma: stats.mean_luma,
            luma_stddev: stats.luma_stddev,
            distinct_colors: stats.distinct_colors,
            capture_path,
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
        scale_factor: f32,
    ) -> Result<ImageStats, String> {
        let (width, height) = image.dimensions();
        let expected_w = ((spec.width_px as f32) * scale_factor.max(1.0)).round() as u32;
        let expected_h = ((spec.height_px as f32) * scale_factor.max(1.0)).round() as u32;
        let min_w = expected_w.saturating_sub(24);
        let min_h = expected_h.saturating_sub(24);
        if width < min_w || height < min_h {
            return Err(format!(
                "{}: captured size {width}x{height} is smaller than expected ~{expected_w}x{expected_h} (scale={scale_factor:.2})",
                spec.file_name
            ));
        }

        let mut sample_count = 0u64;
        let mut opaque_count = 0u64;
        let mut luma_sum = 0.0f64;
        let mut luma_sq_sum = 0.0f64;
        let mut color_buckets = vec![false; 4096];

        // 每隔 2px 采样全画面，既覆盖细微矢量图标/文字，又保持 1080P 下毫秒级耗时。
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
                "{}: opaque pixel ratio {:.3} is too low (possible transparent/uninitialized render target)",
                spec.file_name, opaque_ratio
            ));
        }
        let mean_luma = luma_sum / (sample_count as f64);
        let variance = (luma_sq_sum / (sample_count as f64) - mean_luma * mean_luma).max(0.0);
        let luma_stddev = variance.sqrt();
        let distinct_colors = color_buckets.iter().filter(|&&seen| seen).count();

        if luma_stddev < 6.0 || distinct_colors < 16 {
            return Err(format!(
                "{}: image appears monochrome/blank (mean_luma={mean_luma:.1}, stddev={luma_stddev:.2}, distinct_colors={distinct_colors})",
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
            .find(|r| r.file_name == "01-welcome-desk-light.png")
            .ok_or_else(|| "missing 01-welcome-desk-light.png report".to_owned())?;
        let dark = reports
            .iter()
            .find(|r| r.file_name == "01-welcome-desk-dark.png")
            .ok_or_else(|| "missing 01-welcome-desk-dark.png report".to_owned())?;
        if light.mean_luma <= dark.mean_luma + 80.0 {
            return Err(format!(
                "theme luminance polarity check failed: light mean_luma={:.1}, dark mean_luma={:.1}",
                light.mean_luma, dark.mean_luma
            ));
        }
        Ok(())
    }

    fn extract_hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut c_void)),
            _ => None,
        }
    }

    /// 尽力将虚拟显示器切换至至少 `target_w x target_h`（失败时不报错，继续由 `SetWindowPos` 兜底）。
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
            println!(
                "[visual-snapshot] current display resolution {}x{} already >= {}x{}",
                mode.dmPelsWidth, mode.dmPelsHeight, target_w, target_h
            );
            return;
        }
        let prev_w = mode.dmPelsWidth;
        let prev_h = mode.dmPelsHeight;
        mode.dmPelsWidth = target_w;
        mode.dmPelsHeight = target_h;
        mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
        let result = unsafe { ChangeDisplaySettingsW(Some(&raw const mode), CDS_UPDATEREGISTRY) };
        if result == DISP_CHANGE_SUCCESSFUL {
            println!(
                "[visual-snapshot] upgraded virtual display resolution {prev_w}x{prev_h} -> {target_w}x{target_h}"
            );
        } else {
            println!(
                "[visual-snapshot] ChangeDisplaySettingsW({target_w}x{target_h}) returned {:?}; keeping {prev_w}x{prev_h} and forcing HWND client size",
                result
            );
        }
    }

    /// 通过 `SetWindowPos(..., SWP_NOSENDCHANGING)` 精确设定客户区物理尺寸，绕开受限虚拟屏追踪上限。
    /// 调用方必须在释放 `AppCell` / `Window` 借用后调用，避免同步 `WM_SIZE` 重入。
    fn force_exact_client_size_hwnd(hwnd: HWND, scale_factor: f32, logical_w: u32, logical_h: u32) {
        let scale = scale_factor.max(1.0);
        let desired_client_w = ((logical_w as f32) * scale).round() as i32;
        let desired_client_h = ((logical_h as f32) * scale).round() as i32;

        let mut win_rect = RECT::default();
        let mut client_rect = RECT::default();
        let (extra_w, extra_h, already_matches) = unsafe {
            if GetWindowRect(hwnd, &mut win_rect).is_ok()
                && GetClientRect(hwnd, &mut client_rect).is_ok()
            {
                let cur_win_w = win_rect.right - win_rect.left;
                let cur_win_h = win_rect.bottom - win_rect.top;
                let cur_client_w = client_rect.right - client_rect.left;
                let cur_client_h = client_rect.bottom - client_rect.top;
                (
                    (cur_win_w - cur_client_w).max(0),
                    (cur_win_h - cur_client_h).max(0),
                    cur_client_w == desired_client_w && cur_client_h == desired_client_h,
                )
            } else {
                (0, 0, false)
            }
        };
        if already_matches {
            return;
        }

        let target_outer_w = desired_client_w + extra_w;
        let target_outer_h = desired_client_h + extra_h;
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                target_outer_w,
                target_outer_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
            );
        }
    }

    /// Win32 `PrintWindow(..., PW_RENDERFULLCONTENT)` 兜底抓图路径。
    fn capture_window_print_window_fallback(window: &Window) -> Result<RgbaImage, String> {
        let hwnd = extract_hwnd(window)
            .ok_or_else(|| "failed to extract Win32 HWND from GPUI Window".to_owned())?;
        let mut rect = RECT::default();
        unsafe {
            GetClientRect(hwnd, &mut rect)
                .map_err(|error| format!("GetClientRect failed: {error}"))?;
        }
        let width = (rect.right - rect.left).max(0);
        let height = (rect.bottom - rect.top).max(0);
        if width <= 0 || height <= 0 {
            return Err(format!("invalid client rect {width}x{height}"));
        }

        unsafe {
            let window_dc = GetDC(Some(hwnd));
            if window_dc.is_invalid() {
                return Err("GetDC returned null HDC".to_owned());
            }
            let mem_dc = CreateCompatibleDC(Some(window_dc));
            if mem_dc.is_invalid() {
                ReleaseDC(Some(hwnd), window_dc);
                return Err("CreateCompatibleDC failed".to_owned());
            }
            let bitmap = CreateCompatibleBitmap(window_dc, width, height);
            if bitmap.is_invalid() {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(Some(hwnd), window_dc);
                return Err("CreateCompatibleBitmap failed".to_owned());
            }
            let previous = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let printed = PrintWindow(hwnd.0, mem_dc.0, PW_RENDERFULLCONTENT);
            if printed == 0 {
                let _ = SelectObject(mem_dc, previous);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
                ReleaseDC(Some(hwnd), window_dc);
                return Err("PrintWindow(PW_RENDERFULLCONTENT) returned FALSE".to_owned());
            }

            let mut bmi = BITMAPINFO {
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
            let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
            let scan_lines = GetDIBits(
                mem_dc,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );

            let _ = SelectObject(mem_dc, previous);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            ReleaseDC(Some(hwnd), window_dc);

            if scan_lines == 0 {
                return Err("GetDIBits failed to read bitmap scanlines".to_owned());
            }

            let all_zero_alpha = pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0);
            for px in pixels.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                if all_zero_alpha {
                    px[3] = 255;
                }
            }
            RgbaImage::from_raw(width as u32, height as u32, pixels)
                .ok_or_else(|| "RgbaImage::from_raw buffer length mismatch".to_owned())
        }
    }
}
