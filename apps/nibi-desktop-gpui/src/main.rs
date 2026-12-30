#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use nibi_desktop_gpui::{
    NibiAssets, app, launch, logging, paths, platform, register_bundled_fonts, single_instance,
    theme,
};

fn main() {
    logging::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let initial = launch::LaunchRequest::from_args(&args);
    let mut launch_server = None;
    if let Some(paths) = paths::ShellPaths::resolve() {
        match single_instance::LaunchServer::try_acquire(paths.config_dir()) {
            Ok(Some(server)) => launch_server = Some(server),
            Ok(None) => {
                // 第二实例：把深链/工作区参数转交给主实例后立即退出。
                if let Err(error) = single_instance::forward_to_primary(
                    paths.config_dir(),
                    &initial,
                    single_instance::FORWARD_RETRY_TIMEOUT,
                ) {
                    logging::warn("single-instance", &error);
                    eprintln!("NIBI: {error}");
                }
                return;
            }
            Err(error) => {
                logging::warn("single-instance", &format!("单实例锁不可用：{error}"));
                eprintln!("NIBI: 单实例锁不可用：{error}");
            }
        }
    }
    let mut launch = Some(match launch_server {
        Some(server) => {
            let (receiver, guard) = server.into_parts();
            app::AppLaunch {
                initial,
                receiver: Some(receiver),
                guard: Some(guard),
            }
        }
        None => app::AppLaunch {
            initial,
            receiver: None,
            guard: None,
        },
    });

    gpui_kit::application()
        .with_assets(NibiAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            register_bundled_fonts(cx);
            let initial_appearance = theme::load_appearance();
            let system_dark = matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            );
            let initial_theme = initial_appearance.theme.resolve(system_dark);
            let initial_palette =
                initial_theme.palette_with_contrast(initial_appearance.high_contrast);
            theme::sync_gpui_component_theme(
                initial_theme,
                &initial_palette,
                &initial_appearance,
                None,
                cx,
            );
            cx.set_app_identity(platform::app_user_model_id(), platform::APP_NAME);
            cx.activate(true);

            let window_options = WindowOptions {
                titlebar: Some(TitleBar::title_bar_options()),
                app_owns_titlebar_drag: true,
                window_bounds: Some(app::startup_window_bounds(cx)),
                window_min_size: Some(app::min_window_size()),
                ..Default::default()
            };
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let launch = launch.take().expect("open primary window once");
                cx.new(|cx| app::NibiDesktopApp::new(window, cx, launch))
            })
            .detach_and_log_err(cx);
        });
}
