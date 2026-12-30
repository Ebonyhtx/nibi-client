//! 云端 Windows `WebView2` 1080P & 960px 多主题视觉回归快照的场景矩阵、真实 Git 工作区沙盒
//! 与确定性 V4 对话投影夹具（Module 4.1）。
//!
//! 覆盖 8 大核心交互场景 × 4 套 Folio Desk 宣纸书案主题（共 26 张高清 PNG）与 `manifest.json` 校验清单。

use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::model::SessionSummary;
use crate::theme::ThemeKind;

/// 视觉回归快照覆盖的 8 个核心交互场景（与前端 `__NIBI_APPLY_SNAPSHOT_SCENE__` 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualSnapshotScene {
    /// 01：宣纸欢迎台（Paper wash 暖光、Newsreader + Noto Serif SC 标题、快捷卡、纸鸟徽标、3D Composer、无边框窗控）。
    WelcomeDesk,
    /// 02：富内容对话流（可折叠思考流、Shiki 代码块、`@pierre/diffs` 内联红绿 Diff、KaTeX 公式、子代理卡与交互提问卡）。
    ConversationRich,
    /// 03：工作区多级文件树（Material SVG 图标 + 缩进引导 + Git 状态色）+ 真实 `portable-pty` `xterm.js` 终端。
    WorkspaceFiletreeTerminal,
    /// 04：右侧检查器 Git 面板（分支胶囊、提交图谱、暂存/未暂存变更与 Diff 预览）。
    InspectorGitGraph,
    /// 05：设置页五卡 Folio Desk 主题画廊与分组控件卡片。
    SettingsThemeGallery,
    /// 06：干净插件市场（内置能力 + 添加自定义 GitHub/HTTPS 源入口，零中心化目录/零付费锁）。
    PluginMarketplaceClean,
    /// 07：自托管 BYO-Relay 对话框（自定义 `ws://`/`wss://`/Tailscale 输入 + CSPRNG 配对二维码，零 Zitadel 登录门禁）。
    ByoRelayPairing,
    /// 08：960px 窄屏响应式断点（紧凑顶栏与检查器抽屉无溢出裁切）。
    Responsive960px,
}

impl VisualSnapshotScene {
    /// 与 `rustHostBridge.ts` 中 `window.__NIBI_APPLY_SNAPSHOT_SCENE__(scene, theme)` 约定的规范场景 ID。
    pub const fn scene_id(self) -> &'static str {
        match self {
            Self::WelcomeDesk => "welcome-desk",
            Self::ConversationRich => "conversation-rich",
            Self::WorkspaceFiletreeTerminal => "workspace-filetree-terminal",
            Self::InspectorGitGraph => "inspector-git-graph",
            Self::SettingsThemeGallery => "settings-theme-gallery",
            Self::PluginMarketplaceClean => "plugin-marketplace-clean",
            Self::ByoRelayPairing => "byo-relay-pairing",
            Self::Responsive960px => "responsive-960px",
        }
    }
}

/// 单张视觉回归 PNG 快照的完整规范。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualSnapshotSpec {
    pub file_name: &'static str,
    pub scene: VisualSnapshotScene,
    pub theme: ThemeKind,
    pub width_px: u32,
    pub height_px: u32,
}

pub const RESPONSIVE_VIEWPORT_WIDTH_PX: u32 = 960;
pub const RESPONSIVE_VIEWPORT_HEIGHT_PX: u32 = 1080;

/// 完整 26 张高清 PNG 视觉回归矩阵（覆盖全部 4 套 Folio Desk 主题与 1920x1080 / 960x1080 双视口）。
pub const ALL_VISUAL_SNAPSHOTS: &[VisualSnapshotSpec] = &[
    // 01: 宣纸欢迎台（4 主题）
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-nibi-light.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-nibi-mist.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-nibi-dark.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-nibi-obsidian.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 02: 富内容对话流（4 主题）
    VisualSnapshotSpec {
        file_name: "02-conversation-rich-nibi-light.png",
        scene: VisualSnapshotScene::ConversationRich,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-rich-nibi-mist.png",
        scene: VisualSnapshotScene::ConversationRich,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-rich-nibi-dark.png",
        scene: VisualSnapshotScene::ConversationRich,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-rich-nibi-obsidian.png",
        scene: VisualSnapshotScene::ConversationRich,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 03: 多级文件树 + 真实 PTY 终端（4 主题）
    VisualSnapshotSpec {
        file_name: "03-workspace-filetree-terminal-nibi-light.png",
        scene: VisualSnapshotScene::WorkspaceFiletreeTerminal,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-workspace-filetree-terminal-nibi-mist.png",
        scene: VisualSnapshotScene::WorkspaceFiletreeTerminal,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-workspace-filetree-terminal-nibi-dark.png",
        scene: VisualSnapshotScene::WorkspaceFiletreeTerminal,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-workspace-filetree-terminal-nibi-obsidian.png",
        scene: VisualSnapshotScene::WorkspaceFiletreeTerminal,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 04: 检查器 Git 分支图谱与 Diff（4 主题）
    VisualSnapshotSpec {
        file_name: "04-inspector-git-graph-nibi-light.png",
        scene: VisualSnapshotScene::InspectorGitGraph,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-inspector-git-graph-nibi-mist.png",
        scene: VisualSnapshotScene::InspectorGitGraph,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-inspector-git-graph-nibi-dark.png",
        scene: VisualSnapshotScene::InspectorGitGraph,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-inspector-git-graph-nibi-obsidian.png",
        scene: VisualSnapshotScene::InspectorGitGraph,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 05: 设置五卡主题画廊（4 主题）
    VisualSnapshotSpec {
        file_name: "05-settings-theme-gallery-nibi-light.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "05-settings-theme-gallery-nibi-mist.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "05-settings-theme-gallery-nibi-dark.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "05-settings-theme-gallery-nibi-obsidian.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 06: 干净插件市场（浅/深 2 主题）
    VisualSnapshotSpec {
        file_name: "06-plugin-marketplace-clean-nibi-light.png",
        scene: VisualSnapshotScene::PluginMarketplaceClean,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "06-plugin-marketplace-clean-nibi-dark.png",
        scene: VisualSnapshotScene::PluginMarketplaceClean,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    // 07: BYO-Relay 自托管配对二维码（浅/深 2 主题）
    VisualSnapshotSpec {
        file_name: "07-byo-relay-pairing-nibi-light.png",
        scene: VisualSnapshotScene::ByoRelayPairing,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "07-byo-relay-pairing-nibi-dark.png",
        scene: VisualSnapshotScene::ByoRelayPairing,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    // 08: 960px 窄屏响应式断点（浅/深 2 主题）
    VisualSnapshotSpec {
        file_name: "08-responsive-960px-nibi-light.png",
        scene: VisualSnapshotScene::Responsive960px,
        theme: ThemeKind::Light,
        width_px: RESPONSIVE_VIEWPORT_WIDTH_PX,
        height_px: RESPONSIVE_VIEWPORT_HEIGHT_PX,
    },
    VisualSnapshotSpec {
        file_name: "08-responsive-960px-nibi-dark.png",
        scene: VisualSnapshotScene::Responsive960px,
        theme: ThemeKind::Dark,
        width_px: RESPONSIVE_VIEWPORT_WIDTH_PX,
        height_px: RESPONSIVE_VIEWPORT_HEIGHT_PX,
    },
];

/// 视觉快照测试使用的隔离沙盒目录集合。
#[derive(Debug, Clone)]
pub struct SnapshotSandboxPaths {
    pub data_base_dir: PathBuf,
    pub settings_dir: PathBuf,
    pub storage_dir: PathBuf,
    pub webview_data_dir: PathBuf,
    pub workspace_dir: PathBuf,
}

fn run_git_checked(dir: &Path, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "NIBI Snapshot")
        .env("GIT_AUTHOR_EMAIL", "snapshot@nibi.local")
        .env("GIT_COMMITTER_NAME", "NIBI Snapshot")
        .env("GIT_COMMITTER_EMAIL", "snapshot@nibi.local")
        .env("GIT_TERMINAL_PROMPT", "0");
    crate::platform::hide_console(&mut cmd);
    let output = cmd
        .output()
        .map_err(|e| format!("failed to spawn git {}: {e}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// 在临时目录下创建隔离配置、真实 Git 多目录工作区（含提交历史/分支/暂存/未暂存/未跟踪改动）
/// 及预填的 `tasks-index.sqlite` 分组与任务记录。
pub fn prepare_snapshot_sandbox(root: &Path) -> Result<SnapshotSandboxPaths, String> {
    let data_base_dir = root.join("data-base");
    let config_dir = data_base_dir.join(".nibi").join("v2");
    let settings_dir = root.join("settings");
    let storage_dir = root.join("storage");
    let webview_data_dir = root.join("webview-data");
    let workspace_dir = root.join("nibi-folio-workspace");

    for dir in [
        &data_base_dir,
        &config_dir,
        &settings_dir,
        &storage_dir,
        &webview_data_dir,
        &workspace_dir,
        &workspace_dir.join("src"),
        &workspace_dir.join("packages/ui/src"),
        &workspace_dir.join("docs"),
    ] {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("failed to create sandbox dir {}: {error}", dir.display()))?;
    }

    // 1. 写入多语言演示工作区源文件
    std::fs::write(
        workspace_dir.join("Cargo.toml"),
        concat!(
            "[package]\n",
            "name = \"nibi-folio-demo\"\n",
            "version = \"4.3.0\"\n",
            "edition = \"2024\"\n",
        ),
    )
    .map_err(|e| format!("write Cargo.toml: {e}"))?;
    std::fs::write(
        workspace_dir.join("README.md"),
        "# NIBI Folio Workspace\n\nPure-Rust WebView2 host + 4.3.0 Folio Desk UI.\n",
    )
    .map_err(|e| format!("write README.md: {e}"))?;
    std::fs::write(
        workspace_dir.join("src/main.rs"),
        concat!(
            "fn main() {\n",
            "    println!(\"NIBI pure-Rust WebView host ready\");\n",
            "}\n",
        ),
    )
    .map_err(|e| format!("write src/main.rs: {e}"))?;
    std::fs::write(
        workspace_dir.join("src/rpc_bridge.rs"),
        concat!(
            "pub const PROTOCOL_VERSION: u32 = 4;\n",
            "pub fn health_check() -> &'static str {\n",
            "    \"ok\"\n",
            "}\n",
        ),
    )
    .map_err(|e| format!("write src/rpc_bridge.rs: {e}"))?;
    std::fs::write(
        workspace_dir.join("packages/ui/src/FolioDesk.tsx"),
        concat!(
            "export function FolioDeskBanner({ theme }: { theme: string }) {\n",
            "  return <section data-theme={theme}>Folio Desk Workspace</section>;\n",
            "}\n",
        ),
    )
    .map_err(|e| format!("write FolioDesk.tsx: {e}"))?;
    std::fs::write(
        workspace_dir.join("docs/architecture.md"),
        "# Route B Architecture\n\nZero Electron, zero Node.js runtime.\n",
    )
    .map_err(|e| format!("write architecture.md: {e}"))?;

    // 2. 初始化真实 Git 仓库、多条提交、分支、暂存/未暂存改动与未跟踪文件
    if run_git_checked(&workspace_dir, &["init", "-b", "main"]).is_err() {
        let _ = run_git_checked(&workspace_dir, &["init"]);
        let _ = run_git_checked(&workspace_dir, &["checkout", "-b", "main"]);
    }
    let _ = run_git_checked(&workspace_dir, &["add", "."]);
    let _ = run_git_checked(
        &workspace_dir,
        &["commit", "-m", "chore: bootstrap NIBI Folio workspace"],
    );

    let _ = run_git_checked(&workspace_dir, &["checkout", "-b", "feat/route-b-webview"]);
    let _ = std::fs::write(
        workspace_dir.join("src/rpc_bridge.rs"),
        concat!(
            "pub const PROTOCOL_VERSION: u32 = 4;\n",
            "pub const LOOPBACK_BIND: &str = \"127.0.0.1:0\";\n\n",
            "pub fn health_check() -> &'static str {\n",
            "    \"ready\"\n",
            "}\n",
        ),
    );
    let _ = run_git_checked(&workspace_dir, &["add", "src/rpc_bridge.rs"]);
    let _ = run_git_checked(
        &workspace_dir,
        &[
            "commit",
            "-m",
            "feat(host): add loopback WebSocket RPC bridge",
        ],
    );

    // 暂存修改（Staged M）
    let _ = std::fs::write(
        workspace_dir.join("packages/ui/src/FolioDesk.tsx"),
        concat!(
            "export function FolioDeskBanner({ theme }: { theme: string }) {\n",
            "  return (\n",
            "    <section className=\"paper-wash\" data-theme={theme}>\n",
            "      NIBI Folio Desk · Pure-Rust WebView2 Host\n",
            "    </section>\n",
            "  );\n",
            "}\n",
        ),
    );
    let _ = run_git_checked(&workspace_dir, &["add", "packages/ui/src/FolioDesk.tsx"]);

    // 工作区未暂存修改（Unstaged M）
    let _ = std::fs::write(
        workspace_dir.join("src/main.rs"),
        concat!(
            "fn main() {\n",
            "    println!(\"NIBI pure-Rust WebView host ready (1080P visual check)\");\n",
            "}\n",
        ),
    );

    // 未跟踪新文件（Untracked U）
    let _ = std::fs::write(
        workspace_dir.join("docs/byo-relay.md"),
        "# BYO-Relay Pairing\n\nConnect over custom `wss://` or Tailscale without central login.\n",
    );

    // 3. 写入隔离 setting.json
    let workspace_str = workspace_dir.to_string_lossy().into_owned();
    let settings_json = json!({
        "uiLocale": "zh-CN",
        "uiLocalePreference": "zh-CN",
        "autoUpdateEnabled": false,
        "closeToTrayOnWindows": false,
        "taskNotificationEnabled": false,
        "messageStreamShowReasoning": true,
        "messageStreamShowTodos": false,
        "toolGroupingExploreEnabled": false,
        "toolGroupingTerminalEnabled": false,
        "toolGroupingChangesEnabled": false,
        "recentProjects": [workspace_str],
        "lastActiveWorkspace": {
            "kind": "local",
            "workspacePath": workspace_str
        }
    });
    let settings_path = settings_dir.join(crate::paths::SETTINGS_FILE);
    let bytes = serde_json::to_vec_pretty(&settings_json)
        .map_err(|error| format!("failed to serialize sandbox settings: {error}"))?;
    std::fs::write(&settings_path, bytes).map_err(|error| {
        format!(
            "failed to write sandbox settings {}: {error}",
            settings_path.display()
        )
    })?;

    // 4. 预置 tasks-index.sqlite（含任务组与多条任务记录）
    seed_snapshot_task_index(
        &config_dir.join(crate::paths::TASKS_INDEX_SQLITE),
        &config_dir.join(crate::paths::TASK_INDEX_FILE),
        &workspace_dir,
    )?;

    Ok(SnapshotSandboxPaths {
        data_base_dir,
        settings_dir,
        storage_dir,
        webview_data_dir,
        workspace_dir,
    })
}

fn seed_snapshot_task_index(
    sqlite_path: &Path,
    legacy_json_path: &Path,
    workspace_dir: &Path,
) -> Result<(), String> {
    let mut index =
        crate::task_index::load_task_index_from_db(sqlite_path, legacy_json_path, workspace_dir);
    let ws_key = std::path::absolute(workspace_dir)
        .unwrap_or_else(|_| workspace_dir.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let _ = index.save_project(&crate::project_storage::SaveProjectInput {
        name: Some("nibi-folio-workspace".to_owned()),
        roots: Some(vec![ws_key.clone()]),
        primary_root: Some(ws_key.clone()),
        pinned: Some(false),
        ..Default::default()
    });
    let sessions = demo_sessions();
    let _ = index.sync_sessions(&sessions);
    let _ = index.set_pinned(DEMO_SESSION_PINNED_ID, true);
    let _ = index.set_unread(DEMO_SESSION_UNREAD_ID, true);
    let group_ui = index
        .save_group(Some("grp-folio-desk"), Some("宣纸桌面端"), Some("orange"))
        .ok();
    let group_relay = index
        .save_group(Some("grp-self-host"), Some("自托管与中继"), Some("blue"))
        .ok();
    drop(index);

    if let Ok(conn) = Connection::open(sqlite_path) {
        let now = 1_767_050_000_000i64;
        if let Some(grp) = group_ui {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO task_group_members
                 (group_id, workspace_key, workspace_path, workspace_identity, task_id, sort_order, added_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, NULL, ?4, 0, ?5, ?5, ?5)",
                params![grp.id, ws_key, ws_key, DEMO_SESSION_RICH_ID, now],
            );
        }
        if let Some(grp) = group_relay {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO task_group_members
                 (group_id, workspace_key, workspace_path, workspace_identity, task_id, sort_order, added_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, NULL, ?4, 0, ?5, ?5, ?5)",
                params![grp.id, ws_key, ws_key, DEMO_SESSION_UNREAD_ID, now],
            );
        }
    }
    Ok(())
}

pub const DEMO_SESSION_PINNED_ID: &str = "sess-folio-theme-tokens";
pub const DEMO_SESSION_RICH_ID: &str = "sess-webview2-rich-stream";
pub const DEMO_SESSION_UNREAD_ID: &str = "sess-byo-relay-tailscale";

/// 判断是否为快照模式的预置演示会话 ID。
pub fn is_demo_session_id(session_id: &str) -> bool {
    matches!(
        session_id,
        DEMO_SESSION_PINNED_ID | DEMO_SESSION_RICH_ID | DEMO_SESSION_UNREAD_ID
    )
}

/// 演示会话列表（同时供 SQLite 预置与快照模式 RPC 响应使用）。
pub fn demo_sessions() -> Vec<SessionSummary> {
    let base_ts = 1_767_050_000_000u64;
    vec![
        SessionSummary {
            id: DEMO_SESSION_PINNED_ID.to_owned(),
            title: "宣纸书案四主题与 OFL 字体渲染验收".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts,
        },
        SessionSummary {
            id: DEMO_SESSION_RICH_ID.to_owned(),
            title: "纯 Rust WebView2 宿主与富对话流卡片".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: Some("userInput".to_owned()),
            pending_tool: Some("AskUserQuestion".to_owned()),
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(180_000),
        },
        SessionSummary {
            id: DEMO_SESSION_UNREAD_ID.to_owned(),
            title: "BYO-Relay / Tailscale 手机配对协议".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(720_000),
        },
    ]
}

/// 富对话流确定性 V4 投影夹具（严格对齐 `conversationSnapshotSchema` 与 `displayConversationRowSchema`，
/// 含思考块、Shiki 代码块、`@pierre/diffs` `file_diff` 结构化 Diff、KaTeX 公式、子代理与提问卡）。
pub fn demo_conversation_rich_snapshot() -> Value {
    demo_conversation_snapshot_for(DEMO_SESSION_RICH_ID)
}

/// 按目标 `session_id` 生成严格通过 Zod 校验的 V4 富对话快照。
pub fn demo_conversation_snapshot_for(session_id: &str) -> Value {
    let resolved_id = if session_id.trim().is_empty() {
        DEMO_SESSION_RICH_ID
    } else {
        session_id.trim()
    };
    let title = demo_sessions()
        .into_iter()
        .find(|s| s.id == resolved_id)
        .map(|s| s.title)
        .unwrap_or_else(|| "纯 Rust WebView2 宿主与富对话流卡片".to_owned());

    let base_ts = 1_767_050_000_000u64;
    let turn_id = "turn-snap-1";
    let old_snippet = concat!("pub fn bind_rpc() -> u16 {\n", "    8080\n", "}");
    let new_snippet = concat!(
        "pub fn bind_rpc() -> Result<u16, String> {\n",
        "    let listener = std::net::TcpListener::bind(\"127.0.0.1:0\")\n",
        "        .map_err(|e| e.to_string())?;\n",
        "    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())\n",
        "}"
    );
    let edit_input = json!({
        "file_path": "src/rpc_bridge.rs",
        "old_string": old_snippet,
        "new_string": new_snippet,
    });
    let edit_input_text = serde_json::to_string(&edit_input).unwrap_or_else(|_| "{}".to_owned());

    let control = json!({
        "phase": "completedSuccess",
        "sessionEnded": true,
        "canStop": false,
        "stopState": "idle",
        "stopTargetKind": "unknown",
        "activeWorks": [],
        "lastError": Value::Null,
        "apiRetry": Value::Null,
    });
    let availability = json!({
        "fork": { "allowed": true },
        "compact": { "allowed": true },
        "switchModelConfig": { "allowed": true },
        "setFollowupMode": { "allowed": true },
        "queueEdit": { "allowed": true },
        "sendQueuedNow": { "allowed": false, "reasonCode": "queue_empty" },
        "pauseGoal": { "allowed": false, "reasonCode": "no_active_goal" },
        "resumeGoal": { "allowed": false, "reasonCode": "no_paused_goal" },
    });
    let config = json!({
        "provider": "anthropic",
        "model": "claude-sonnet-4-5",
        "thought": "high",
        "thoughtLevels": ["off", "low", "medium", "high"],
        "followupMode": "queue",
        "mode": "build",
        "planEnabled": false,
    });
    let usage = json!({
        "contextWindow": {
            "usedTokens": 18420,
            "maxTokens": 200000,
            "autoCompactThresholdTokens": 160000,
        },
        "cumulative": {
            "inputTokens": 18420,
            "outputTokens": 3240,
            "cacheReadTokens": 12400,
            "cacheWriteTokens": 2100,
        },
    });
    let ask_question = json!({
        "header": "验收视口",
        "question": "是否同时采集 1920x1080 全景与 960x1080 响应式断点？",
        "multiSelect": false,
        "options": [
            {
                "value": "full",
                "label": "采集 26 张全量矩阵（4 主题 + 960px 响应式）",
                "description": "覆盖全部 Folio Desk 主题与窄屏布局",
            },
            {
                "value": "light-dark",
                "label": "仅采集浅色与深色基线",
                "description": "快速冒烟检查",
            },
        ],
    });
    let pending_interactions = json!([
        {
            "interactionId": "snap-ask-1",
            "kind": "userInput",
            "anchorRowId": 6,
            "createdAt": base_ts + 4500,
            "payload": {
                "kind": "userInput",
                "prompt": "请选择视觉回归验收视口组合",
                "freeText": false,
                "toolName": "AskUserQuestion",
                "questions": [ask_question],
            },
        },
    ]);

    let row_turn_header = json!({
        "rowId": 1,
        "turnId": turn_id,
        "entityId": "snap-turn-header-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts,
        "createdAtSeq": 1,
        "kind": "turnHeader",
        "origin": "userInput",
        "executionKind": "agent",
        "state": "completedSuccess",
        "startedAt": base_ts,
        "endedAt": base_ts + 4200,
        "activeMs": 3120,
        "outputTokens": 3240,
        "fileChanges": {
            "version": 1,
            "additions": 5,
            "deletions": 3,
            "files": 1,
            "state": "active",
        },
    });
    let row_user = json!({
        "rowId": 2,
        "turnId": turn_id,
        "entityId": "snap-user-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts + 100,
        "createdAtSeq": 2,
        "kind": "userInput",
        "origin": "realUser",
        "text": "请验证纯 Rust WebView2 回环 RPC 桥、Shiki 代码块、内联 Diff 与 KaTeX 数学公式渲染。",
    });
    let row_reasoning = json!({
        "rowId": 3,
        "turnId": turn_id,
        "entityId": "snap-reasoning-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts + 400,
        "createdAtSeq": 6,
        "kind": "reasoning",
        "assistantResponseId": "resp-snap-1",
        "state": "complete",
        "durationMs": 2600,
        "text": "核对回环 WebSocket 32 字节 CSPRNG token 常量时间校验与 `Emulation.setDeviceMetricsOverride` 精确视口截图管线。",
    });
    let edit_patch = json!([
        {
            "oldStart": 1,
            "oldLines": 3,
            "newStart": 1,
            "newLines": 5,
            "lines": [
                "-pub fn bind_rpc() -> u16 {",
                "-    8080",
                "-}",
                "+pub fn bind_rpc() -> Result<u16, String> {",
                "+    let listener = std::net::TcpListener::bind(\"127.0.0.1:0\")",
                "+        .map_err(|e| e.to_string())?;",
                "+    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())",
                "+}",
            ],
        },
    ]);
    let edit_output = json!({
        "text": "Updated src/rpc_bridge.rs (+5 / -3)",
        "display": {
            "kind": "file_diff",
            "filePath": "src/rpc_bridge.rs",
            "additions": 5,
            "deletions": 3,
            "structuredPatch": edit_patch,
        },
    });
    let row_edit = json!({
        "rowId": 4,
        "turnId": turn_id,
        "entityId": "snap-tool-edit-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts + 1500,
        "createdAtSeq": 12,
        "kind": "toolCall",
        "assistantResponseId": "resp-snap-1",
        "toolCallId": "snap-tool-edit-1",
        "toolName": "Edit",
        "status": "success",
        "inputText": edit_input_text,
        "input": edit_input,
        "output": edit_output,
        "startedAt": base_ts + 1500,
        "endedAt": base_ts + 1880,
    });
    let row_subagent = json!({
        "rowId": 5,
        "turnId": turn_id,
        "entityId": "snap-subagent-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts + 2200,
        "createdAtSeq": 18,
        "kind": "subagent",
        "subagentType": "visual-audit",
        "status": "success",
        "summaryText": "四套宣纸主题、Newsreader + Noto Serif SC、Shiki 与 KaTeX 渲染验证通过。",
        "childSessionId": DEMO_SESSION_PINNED_ID,
        "startedAt": base_ts + 2200,
        "endedAt": base_ts + 3000,
    });
    let row_assistant = json!({
        "rowId": 6,
        "turnId": turn_id,
        "entityId": "snap-assistant-1",
        "productTurnId": turn_id,
        "visibility": "visible",
        "createdAt": base_ts + 3200,
        "createdAtSeq": 24,
        "kind": "assistantText",
        "assistantResponseId": "resp-snap-1",
        "model": "claude-sonnet-4-5",
        "state": "complete",
        "text": "已完成回环 WebSocket RPC 桥与静态资产嵌入，对比度按 WCAG 相对亮度公式校验：\n\n$$L = 0.2126 R + 0.7152 G + 0.0722 B, \\quad C = \\frac{L_1 + 0.05}{L_2 + 0.05} \\ge 4.5$$\n\n```rust\nlet bridge = RpcBridge::start(config)?;\nprintln!(\"wsUrl = {}\", bridge.ws_url());\n```",
    });
    let rows = json!({
        "totalCount": 6,
        "firstRowId": 1,
        "window": [
            row_turn_header,
            row_user,
            row_reasoning,
            row_edit,
            row_subagent,
            row_assistant,
        ],
    });

    let mut root = serde_json::Map::new();
    root.insert(
        "runtimeInitialization".to_owned(),
        json!({ "status": "ready", "attemptId": "snap-init-1" }),
    );
    root.insert("protocolVersion".to_owned(), json!(1));
    root.insert("sessionId".to_owned(), json!(resolved_id));
    root.insert("logEpoch".to_owned(), json!("snapshot-epoch-1"));
    root.insert("seq".to_owned(), json!(24));
    root.insert("revision".to_owned(), json!(9));
    root.insert("control".to_owned(), control);
    root.insert("availability".to_owned(), availability);
    root.insert("inputRouting".to_owned(), json!({ "mode": "startNow" }));
    root.insert(
        "meta".to_owned(),
        json!({ "title": title, "titleSource": "custom" }),
    );
    root.insert("config".to_owned(), config);
    root.insert("modelTransition".to_owned(), Value::Null);
    root.insert("usage".to_owned(), usage);
    root.insert(
        "queue".to_owned(),
        json!({ "items": [], "autoDrain": true }),
    );
    root.insert("pendingInteractions".to_owned(), pending_interactions);
    root.insert("pendingCommands".to_owned(), json!([]));
    root.insert("backgroundWorks".to_owned(), json!([]));
    root.insert("goal".to_owned(), Value::Null);
    root.insert("plan".to_owned(), Value::Null);
    root.insert("workspaceHookAdmission".to_owned(), Value::Null);
    root.insert("rows".to_owned(), rows);
    Value::Object(root)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[test]
    fn snapshot_matrix_covers_all_26_required_png_targets() {
        assert_eq!(ALL_VISUAL_SNAPSHOTS.len(), 26);
        let names: BTreeSet<&str> = ALL_VISUAL_SNAPSHOTS
            .iter()
            .map(|spec| spec.file_name)
            .collect();
        assert_eq!(names.len(), 26, "snapshot file names must be unique");

        for expected in [
            "01-welcome-desk-nibi-light.png",
            "01-welcome-desk-nibi-mist.png",
            "01-welcome-desk-nibi-dark.png",
            "01-welcome-desk-nibi-obsidian.png",
            "02-conversation-rich-nibi-light.png",
            "02-conversation-rich-nibi-mist.png",
            "02-conversation-rich-nibi-dark.png",
            "02-conversation-rich-nibi-obsidian.png",
            "03-workspace-filetree-terminal-nibi-light.png",
            "03-workspace-filetree-terminal-nibi-mist.png",
            "03-workspace-filetree-terminal-nibi-dark.png",
            "03-workspace-filetree-terminal-nibi-obsidian.png",
            "04-inspector-git-graph-nibi-light.png",
            "04-inspector-git-graph-nibi-mist.png",
            "04-inspector-git-graph-nibi-dark.png",
            "04-inspector-git-graph-nibi-obsidian.png",
            "05-settings-theme-gallery-nibi-light.png",
            "05-settings-theme-gallery-nibi-mist.png",
            "05-settings-theme-gallery-nibi-dark.png",
            "05-settings-theme-gallery-nibi-obsidian.png",
            "06-plugin-marketplace-clean-nibi-light.png",
            "06-plugin-marketplace-clean-nibi-dark.png",
            "07-byo-relay-pairing-nibi-light.png",
            "07-byo-relay-pairing-nibi-dark.png",
            "08-responsive-960px-nibi-light.png",
            "08-responsive-960px-nibi-dark.png",
        ] {
            assert!(
                names.contains(expected),
                "missing required snapshot target: {expected}"
            );
        }

        let responsive: Vec<_> = ALL_VISUAL_SNAPSHOTS
            .iter()
            .filter(|s| s.scene == VisualSnapshotScene::Responsive960px)
            .collect();
        assert_eq!(responsive.len(), 2);
        for spec in responsive {
            assert_eq!(spec.width_px, 960);
            assert_eq!(spec.height_px, 1080);
        }
    }

    #[test]
    fn sandbox_prepares_real_git_repo_and_seeded_sqlite() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("nibi-snapshot-unit-{}-{stamp}", std::process::id()));
        let sandbox = prepare_snapshot_sandbox(&root).expect("prepare sandbox");
        assert!(sandbox.workspace_dir.join("Cargo.toml").is_file());
        assert!(
            sandbox
                .workspace_dir
                .join("packages/ui/src/FolioDesk.tsx")
                .is_file()
        );
        assert!(
            sandbox
                .settings_dir
                .join(crate::paths::SETTINGS_FILE)
                .is_file()
        );
        assert!(
            sandbox
                .data_base_dir
                .join(".nibi/v2")
                .join(crate::paths::TASKS_INDEX_SQLITE)
                .is_file()
        );
        let v2_dir = sandbox.data_base_dir.join(".nibi/v2");
        let seeded_index = crate::task_index::load_task_index_from_db(
            &v2_dir.join(crate::paths::TASKS_INDEX_SQLITE),
            &v2_dir.join(crate::paths::TASK_INDEX_FILE),
            &sandbox.workspace_dir,
        );
        let projects = seeded_index.projects().expect("seeded projects");
        assert!(
            !projects.is_empty(),
            "sandbox sqlite should contain at least one seeded local virtual project"
        );
        let status = crate::git::load_status(&sandbox.workspace_dir).expect("git status");
        assert!(
            !status.changes.is_empty(),
            "sandbox repo should have staged/unstaged/untracked changes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn demo_rich_snapshot_conforms_to_v4_strict_schema_fields() {
        let snap = demo_conversation_rich_snapshot();
        assert_eq!(snap["protocolVersion"], json!(1));
        assert_eq!(snap["sessionId"], json!(DEMO_SESSION_RICH_ID));
        assert_eq!(snap["control"]["sessionEnded"], json!(true));
        assert_eq!(snap["control"]["stopState"], json!("idle"));
        assert_eq!(snap["inputRouting"]["mode"], json!("startNow"));
        assert_eq!(snap["config"]["followupMode"], json!("queue"));
        assert_eq!(snap["queue"]["autoDrain"], json!(true));
        let window = snap["rows"]["window"].as_array().expect("rows.window");
        assert_eq!(snap["rows"]["totalCount"], json!(window.len()));
        for row in window {
            assert!(row["rowId"].is_number());
            assert!(row["turnId"].is_string());
            assert!(row["createdAt"].is_number());
            assert!(row["createdAtSeq"].is_number());
        }
        assert_eq!(
            snap["pendingInteractions"][0]["payload"]["kind"],
            json!("userInput")
        );
        assert_eq!(
            snap["pendingInteractions"][0]["payload"]["freeText"],
            json!(false)
        );
    }
}
