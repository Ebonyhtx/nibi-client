#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod app;
mod artifact_data;
mod artifact_preview;
mod attachments;
mod commands;
mod debug;
mod deletion;
mod files;
mod git;
mod hooks;
mod host;
mod kernel;
mod mentions;
mod model;
mod models;
mod notifications;
mod paths;
mod plans;
mod platform;
mod providers;
mod resources;
mod settings;
mod storage;
mod subagents;
mod task_index;
mod theme;
mod usage;
mod workflows;

use gpui_kit::assets::Assets;
use gpui_kit::*;

fn main() {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.set_app_identity(platform::app_user_model_id(), platform::APP_NAME);
        cx.activate(true);

        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(760.)), cx)),
            ..Default::default()
        };
        gpui_kit::open_window(window_options, cx, |window, cx| {
            cx.new(|cx| app::NibiDesktopApp::new(window, cx))
        })
        .detach_and_log_err(cx);
    });
}
