//! NIBI Desktop（GPUI）库根：窗口层 `app`、随包字体与定制 SVG 资源源及 Host/协议/平台/启动/日志模块。
//!
//! 二进制入口在 `src/main.rs`；库目标供集成测试（fake-kernel 契约、视觉快照、启动参数等）直接使用。

mod about;
mod account;
pub mod app;
pub mod app_control;
pub mod appearance;
mod artifact_data;
mod artifact_preview;
mod attachment_upload;
mod attachments;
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
mod commands;
mod credentials;
pub mod cua;
mod data_root;
pub mod data_sync;
mod debug;
mod deletion;
mod documents;
pub mod dwf_sidecar;
pub mod extensions;
pub mod external_import;
pub mod feedback;
mod feedback_archive;
pub mod feedback_submit;
mod files;
pub mod force_update;
mod git;
mod git_checkpoint;
mod hooks;
pub mod host;
pub mod http;
pub mod i18n;
pub mod kernel;
pub mod launch;
pub mod logging;
pub mod mcp_trust;
mod mentions;
mod model;
mod models;
pub mod native_shell;
mod network;
mod notifications;
pub mod onboarding_record;
pub mod paths;
pub mod perf_telemetry;
mod plans;
pub mod platform;
pub mod plugin_host_rust;
pub mod plugin_runtime;
pub mod plugin_security;
pub mod plugin_ui_bridge;
pub mod preinstalled_tools;
mod project_storage;
pub mod project_sync;
mod prompt_history;
mod providers;
pub mod qr_code;
pub mod relay_v2;
pub mod remote_workspace;
pub mod resource_monitor;
mod resources;
pub mod reverse;
mod session_lifecycle;
pub mod settings;
pub mod settings_nav;
pub mod share;
mod shortcuts;
pub mod single_instance;
mod storage;
pub mod storage_catalog;
mod subagents;
mod task_groups;
pub mod task_index;
mod task_notifications;
pub mod terminal;
pub mod theme;
pub mod trajectory;
pub mod update_install;
pub mod updater;
mod usage;
pub mod visual_snapshot;
pub mod window_state;
mod workflow_transcript;
mod workflows;
mod workspace;
pub mod workspace_tabs;
mod worktree;
mod worktree_service;
pub mod ws_client;

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

const INTER_VARIABLE_TTF: &[u8] = include_bytes!("../assets/fonts/Inter-Variable.ttf");
const NEWSREADER_VARIABLE_TTF: &[u8] = include_bytes!("../assets/fonts/Newsreader-Variable.ttf");
const JETBRAINS_MONO_VARIABLE_TTF: &[u8] =
    include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf");

/// NIBI 定制内嵌 SVG 图标路径常量，供 `Icon::default().path(...)` 或 `svg().path(...)` 使用。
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

/// NIBI Desktop 统一资产源：优先提供内嵌于 `assets/icons/*.svg` 的定制矢量图标，
/// 未命中则委托 `gpui_kit::assets::AllAssets`（覆盖组件默认图标及完整 Lucide 矢量图标库）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NibiAssets;

impl AssetSource for NibiAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        if let Some((_, bytes)) = BUNDLED_CUSTOM_ICONS
            .iter()
            .find(|(candidate, _)| *candidate == path)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_kit::assets::AllAssets.list(path)?;
        for (icon_path, _) in BUNDLED_CUSTOM_ICONS {
            if icon_path.starts_with(path) {
                let shared: SharedString = (*icon_path).into();
                if !names.contains(&shared) {
                    names.push(shared);
                }
            }
        }
        Ok(names)
    }
}

fn resolve_font_family(
    available: &[String],
    exact_candidates: &[&str],
    prefix_lower: &str,
    fallback: &str,
) -> String {
    for candidate in exact_candidates {
        if let Some(found) = available
            .iter()
            .find(|name| name.eq_ignore_ascii_case(candidate))
        {
            return found.clone();
        }
    }
    if let Some(found) = available
        .iter()
        .find(|name| name.to_ascii_lowercase().starts_with(prefix_lower))
    {
        return found.clone();
    }
    if let Some(found) = available
        .iter()
        .find(|name| name.eq_ignore_ascii_case(fallback))
    {
        return found.clone();
    }
    fallback.to_owned()
}

/// 注册随包分发的 OFL 三族可变字体（Inter / Newsreader / JetBrains Mono），
/// 并从平台文本系统探测真实注册成功的字族名写入 `theme` 缓存。
pub fn register_bundled_fonts(cx: &mut gpui_kit::App) {
    let fonts = vec![
        Cow::Borrowed(INTER_VARIABLE_TTF),
        Cow::Borrowed(NEWSREADER_VARIABLE_TTF),
        Cow::Borrowed(JETBRAINS_MONO_VARIABLE_TTF),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        logging::warn("fonts", &format!("注册随包 OFL 字体失败：{error}"));
    }

    let available = cx.text_system().all_font_names();
    let sans = resolve_font_family(
        &available,
        &["Inter", "Inter Variable", "Inter Regular"],
        "inter",
        theme::platform_fallback_sans(),
    );
    let display = resolve_font_family(
        &available,
        &[
            "Newsreader",
            "Newsreader 16pt",
            "Newsreader Variable",
            "Newsreader Optical Size",
        ],
        "newsreader",
        theme::platform_fallback_serif(),
    );
    let mono = resolve_font_family(
        &available,
        &[
            "JetBrains Mono",
            "JetBrainsMono",
            "JetBrains Mono Variable",
            "JetBrains Mono NL",
        ],
        "jetbrains",
        theme::platform_fallback_mono(),
    );
    theme::set_resolved_font_families(sans.clone(), display.clone(), mono.clone());
    logging::info(
        "fonts",
        &format!(
            "bundled OFL fonts resolved: sans={sans}, display={display}, mono={mono} (cjk_sans={:?}, cjk_serif={:?})",
            theme::cjk_fallback_sans(),
            theme::cjk_fallback_serif(),
        ),
    );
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
    fn nibi_assets_serves_custom_svgs_and_delegates_to_kit_assets() {
        for (path, _) in BUNDLED_CUSTOM_ICONS {
            let loaded = NibiAssets
                .load(path)
                .expect("custom icon load")
                .expect("custom icon bytes");
            let text = std::str::from_utf8(&loaded).expect("utf-8 svg");
            assert!(text.contains("<svg"), "{path} must be a valid SVG");
        }
        let kit_palette = NibiAssets
            .load("icons/palette.svg")
            .expect("delegated icon load")
            .expect("delegated icon bytes");
        assert!(!kit_palette.is_empty());

        let listed = NibiAssets.list("icons/nibi-").expect("list custom icons");
        assert_eq!(listed.len(), BUNDLED_CUSTOM_ICONS.len());
    }

    #[test]
    fn resolve_font_family_prefers_exact_then_prefix_then_fallback() {
        let names = vec![
            "Inter".to_owned(),
            "Newsreader 16pt".to_owned(),
            "JetBrains Mono".to_owned(),
        ];
        assert_eq!(
            resolve_font_family(&names, &["Inter", "Inter Variable"], "inter", "Segoe UI"),
            "Inter"
        );
        assert_eq!(
            resolve_font_family(
                &names,
                &["Newsreader", "Newsreader 16pt"],
                "newsreader",
                "Georgia"
            ),
            "Newsreader 16pt"
        );
        assert_eq!(
            resolve_font_family(
                &["Newsreader Optical".to_owned()],
                &["Newsreader"],
                "newsreader",
                "Georgia"
            ),
            "Newsreader Optical"
        );
        assert_eq!(
            resolve_font_family(&[], &["Inter"], "inter", "Microsoft YaHei UI"),
            "Microsoft YaHei UI"
        );
    }
}
