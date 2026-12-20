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

/// 在系统文件管理器中显示目标文件（Windows `explorer /select,`、macOS Finder 显示、
/// Linux 打开所在目录）。
pub fn reveal_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    let target = path
        .canonicalize()
        .map_err(|error| format!("定位文件失败：{error}"))?;
    #[cfg(target_os = "windows")]
    let mut command = {
        use std::os::windows::process::CommandExt as _;
        let mut command = Command::new("explorer.exe");
        command.raw_arg(format!("/select,\"{}\"", target.display()));
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg("-R").arg(&target);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(target.parent().unwrap_or(target.as_path()));
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_console(&mut command);
    command
        .spawn()
        .map(drop)
        .map_err(|error| format!("打开文件管理器失败：{error}"))
}

/// Windows Job Object：带 `KILL_ON_JOB_CLOSE`，把子进程绑定到当前壳进程的生命周期。
///
/// 句柄在本结构 Drop 时关闭；壳进程正常退出、崩溃或被系统结束时，Job 关闭会连带终止
/// assign 进去的子进程（内核），避免 Windows 关机/强杀路径留下孤儿 `nibi-rs`。
#[cfg(windows)]
pub struct ProcessJob {
    handle: isize,
}

#[cfg(windows)]
impl ProcessJob {
    pub fn attach(child: &std::process::Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        // SAFETY: 句柄由本结构独占拥有并在 Drop 中关闭；`info` 在调用期间存活。
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let configured = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let assigned = AssignProcessToJobObject(job, child.as_raw_handle() as _);
            if configured == 0 || assigned == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self {
                handle: job as isize,
            })
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        // SAFETY: `handle` 来自成功的 `CreateJobObjectW`，只在这里关闭一次。
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.handle as _);
        }
    }
}

#[cfg(not(windows))]
pub struct ProcessJob;

#[cfg(not(windows))]
impl ProcessJob {
    pub fn attach(_child: &std::process::Child) -> Option<Self> {
        None
    }
}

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
