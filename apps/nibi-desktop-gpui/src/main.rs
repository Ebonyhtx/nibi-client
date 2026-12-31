#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use nibi_desktop_gpui::{launch, logging, paths, single_instance, webview_shell};

fn main() {
    logging::init_logging();
    if !webview_shell::ensure_webview2_runtime_available() {
        return;
    }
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

    let shell_launch = match launch_server {
        Some(server) => {
            let (receiver, guard) = server.into_parts();
            webview_shell::ShellLaunch {
                initial,
                receiver: Some(receiver),
                guard: Some(guard),
            }
        }
        None => webview_shell::ShellLaunch {
            initial,
            receiver: None,
            guard: None,
        },
    };

    if let Err(error) = webview_shell::run_desktop_shell(shell_launch) {
        logging::error("webview-shell", &error);
        eprintln!("NIBI: {error}");
        std::process::exit(1);
    }
}
