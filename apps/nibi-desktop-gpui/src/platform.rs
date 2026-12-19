//! 原生壳平台身份与进程启动形态（W0-04）。

use std::process::Command;

pub const APP_NAME: &str = "NIBI";

/// Windows AppUserModelID。
///
/// GPUI 壳与 Electron 4.3.0 并行分发期间使用独立身份，避免两个壳互相覆盖开始菜单 /
/// 通知 / 任务栏身份；W4-07 默认切换时改为与打包身份一致的 `dev.nibi.app` /
/// `dev.nibi.app.preview`。
pub fn app_user_model_id() -> &'static str {
    if cfg!(debug_assertions) {
        "dev.nibi.app.gpui.dev"
    } else {
        "dev.nibi.app.gpui"
    }
}

/// Windows：给子进程加 `CREATE_NO_WINDOW`，避免 GUI 壳弹出控制台黑框。
/// 其他平台为 no-op。
#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_stable_per_profile() {
        if cfg!(debug_assertions) {
            assert_eq!(app_user_model_id(), "dev.nibi.app.gpui.dev");
        } else {
            assert_eq!(app_user_model_id(), "dev.nibi.app.gpui");
        }
        assert_eq!(APP_NAME, "NIBI");
    }
}
