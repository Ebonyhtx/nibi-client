//! NIBI Desktop 纯 Rust 桌面宿主库根（`tao` + `wry` WebView2 / WebKit2GTK 4.1）。
//!
//! 零 Electron / 零 Node.js 运行时：编译期静态内嵌 Vite 前端资源，运行时通过回环
//! WebSocket JSON-RPC 桥直接连接纯 Rust 业务服务与 `nibi-rs` 内核。

pub mod about;
pub mod account;
pub mod app_control;
pub mod appearance;
pub mod artifact_data;
pub mod artifact_preview;
pub mod attachment_upload;
pub mod attachments;
pub mod automation;
pub mod automation_scheduler;
pub mod bots;
pub mod browser;
pub mod browser_data;
pub mod browser_design;
mod browser_design_source;
pub mod browser_host;
pub mod browser_preview;
pub mod cloud_config;
pub mod commands;
pub mod credentials;
pub mod cua;
pub mod data_root;
pub mod data_sync;
pub mod debug;
pub mod deletion;
pub mod documents;
pub mod dwf_sidecar;
pub mod embedded_assets;
pub mod extensions;
pub mod external_import;
pub mod feedback;
mod feedback_archive;
pub mod feedback_submit;
pub mod files;
pub mod force_update;
pub mod git;
pub mod git_checkpoint;
pub mod hooks;
pub mod host;
pub mod http;
pub mod i18n;
pub mod kernel;
pub mod launch;
pub mod logging;
pub mod mcp_trust;
pub mod mentions;
pub mod model;
pub mod models;
pub mod native_shell;
pub mod network;
pub mod notifications;
pub mod onboarding_record;
pub mod paths;
pub mod perf_telemetry;
pub mod plans;
pub mod platform;
pub mod plugin_host_rust;
pub mod plugin_runtime;
pub mod plugin_security;
pub mod plugin_ui_bridge;
pub mod preinstalled_tools;
pub mod project_storage;
pub mod project_sync;
pub mod prompt_history;
pub mod providers;
pub mod qr_code;
pub mod relay_v2;
pub mod remote_workspace;
pub mod resource_monitor;
pub mod resources;
pub mod reverse;
pub mod rpc;
pub mod rpc_bridge;
pub mod session_lifecycle;
pub mod settings;
pub mod settings_nav;
pub mod share;
pub mod shortcuts;
pub mod single_instance;
pub mod storage;
pub mod storage_catalog;
pub mod subagents;
pub mod task_groups;
pub mod task_index;
pub mod task_notifications;
pub mod terminal;
pub mod theme;
pub mod trajectory;
pub mod update_install;
pub mod updater;
pub mod usage;
pub mod visual_snapshot;
pub mod webview_shell;
pub mod window_state;
pub mod workflow_transcript;
pub mod workflows;
pub mod workspace;
pub mod workspace_tabs;
pub mod worktree;
pub mod worktree_service;
pub mod ws_client;

pub use rpc as rpc_dispatch;

pub const INTER_VARIABLE_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Variable.ttf");
pub const NEWSREADER_VARIABLE_TTF: &[u8] =
    include_bytes!("../assets/fonts/Newsreader-Variable.ttf");
pub const JETBRAINS_MONO_VARIABLE_TTF: &[u8] =
    include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf");

/// NIBI 定制内嵌 SVG 图标路径常量与字节表。
pub mod nibi_icons {
    pub const BIRD_MARK: &str = "icons/nibi-bird-mark.svg";
    pub const APP_MARK: &str = "icons/nibi-app-mark.svg";
    pub const FEATHER_1: &str = "icons/nibi-feather-1.svg";
    pub const FEATHER_2: &str = "icons/nibi-feather-2.svg";
    pub const FEATHER_3: &str = "icons/nibi-feather-3.svg";
    pub const FEATHER_4: &str = "icons/nibi-feather-4.svg";
    pub const FEATHER_5: &str = "icons/nibi-feather-5.svg";
    pub const FEATHER_PETALS: [&str; 5] = [FEATHER_1, FEATHER_2, FEATHER_3, FEATHER_4, FEATHER_5];
    pub const FEATHER_FAN: &str = "icons/nibi-feather-fan.svg";
    pub const SPARKLES: &str = "icons/nibi-sparkles.svg";
    pub const GIT_BRANCH: &str = "icons/nibi-git-branch.svg";
    pub const GIT_DIFF: &str = "icons/nibi-git-diff.svg";
    pub const FILE_CODE: &str = "icons/nibi-file-code.svg";
    pub const FOLDER_TREE: &str = "icons/nibi-folder-tree.svg";
    pub const TERMINAL: &str = "icons/nibi-terminal.svg";
    pub const THEME_FOLIO: &str = "icons/nibi-theme-folio.svg";
}

const BUNDLED_CUSTOM_ICONS: &[(&str, &[u8])] = &[
    (
        nibi_icons::BIRD_MARK,
        include_bytes!("../assets/icons/nibi-bird-mark.svg"),
    ),
    (
        nibi_icons::APP_MARK,
        include_bytes!("../assets/icons/nibi-app-mark.svg"),
    ),
    (
        nibi_icons::FEATHER_1,
        include_bytes!("../assets/icons/nibi-feather-1.svg"),
    ),
    (
        nibi_icons::FEATHER_2,
        include_bytes!("../assets/icons/nibi-feather-2.svg"),
    ),
    (
        nibi_icons::FEATHER_3,
        include_bytes!("../assets/icons/nibi-feather-3.svg"),
    ),
    (
        nibi_icons::FEATHER_4,
        include_bytes!("../assets/icons/nibi-feather-4.svg"),
    ),
    (
        nibi_icons::FEATHER_5,
        include_bytes!("../assets/icons/nibi-feather-5.svg"),
    ),
    (
        nibi_icons::FEATHER_FAN,
        include_bytes!("../assets/icons/nibi-feather-fan.svg"),
    ),
    (
        nibi_icons::SPARKLES,
        include_bytes!("../assets/icons/nibi-sparkles.svg"),
    ),
    (
        nibi_icons::GIT_BRANCH,
        include_bytes!("../assets/icons/nibi-git-branch.svg"),
    ),
    (
        nibi_icons::GIT_DIFF,
        include_bytes!("../assets/icons/nibi-git-diff.svg"),
    ),
    (
        nibi_icons::FILE_CODE,
        include_bytes!("../assets/icons/nibi-file-code.svg"),
    ),
    (
        nibi_icons::FOLDER_TREE,
        include_bytes!("../assets/icons/nibi-folder-tree.svg"),
    ),
    (
        nibi_icons::TERMINAL,
        include_bytes!("../assets/icons/nibi-terminal.svg"),
    ),
    (
        nibi_icons::THEME_FOLIO,
        include_bytes!("../assets/icons/nibi-theme-folio.svg"),
    ),
];

/// 按逻辑路径查询随包内嵌的定制 SVG 图标。
pub fn load_bundled_icon(path: &str) -> Option<&'static [u8]> {
    BUNDLED_CUSTOM_ICONS
        .iter()
        .find(|(candidate, _)| *candidate == path)
        .map(|(_, bytes)| *bytes)
}

#[cfg(test)]
mod asset_and_font_tests {
    use super::*;

    fn is_valid_ttf_or_otf(bytes: &[u8]) -> bool {
        bytes.len() >= 12
            && matches!(
                &bytes[..4],
                b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"ttcf"
            )
    }

    #[test]
    fn bundled_ofl_fonts_have_valid_sfnt_headers() {
        assert!(is_valid_ttf_or_otf(INTER_VARIABLE_TTF));
        assert!(is_valid_ttf_or_otf(NEWSREADER_VARIABLE_TTF));
        assert!(is_valid_ttf_or_otf(JETBRAINS_MONO_VARIABLE_TTF));
    }

    #[test]
    fn bundled_custom_svgs_are_valid_utf8_xml() {
        for (path, _) in BUNDLED_CUSTOM_ICONS {
            let loaded = load_bundled_icon(path).expect("custom icon bytes");
            let text = std::str::from_utf8(loaded).expect("utf-8 svg");
            assert!(text.contains("<svg"), "{path} must be a valid SVG");
        }
    }
}
