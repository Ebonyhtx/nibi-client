//! 云端 1080P/HiDPI 自动视觉回归截图的场景枚举、规范清单与纯数据演示夹具。
//!
//! 所有演示数据均纯内存构造，不依赖本地 `nibi-rs` 内核进程、磁盘 Git 命令或外部网络请求，
//! 确保 GitHub Actions `windows-latest`（DirectX 11.1 WARP）可 100% 确定性渲染全部 19 张高清 PNG。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::model::SessionSummary;
use crate::models::ModelOption;
use crate::task_groups::{TaskGroup, TaskGroupMember, TaskGroupOrder, TaskGroupStructure};
use crate::theme::{ThemeKind, ThemePreference};
use crate::worktree_service::{CreationKind, CreationPhase, ManagedWorktreeCreation};

/// 视觉回归截图覆盖的 6 个核心交互界面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualSnapshotScene {
    /// 01：宣纸顶栏、多分组侧边栏（含置顶、运行中羽阵点、未读点、Worktree）、衬线欢迎台与立体 Composer。
    WelcomeDesk,
    /// 02：含附件用户气泡、折叠/展开思考卡、内联红绿语法高亮 Diff 工具卡、终端/子代理/提问/队列卡 + 右侧多级文件树与 Rust 代码预览。
    ConversationDiffFiletree,
    /// 03：顶栏五瓣羽阵矢量工作指示器运行中 + 右侧检查器切至 Git 面板（分支胶囊、Staged/Unstaged 与行级语法高亮 Diff）。
    InspectorGitWorking,
    /// 04：设置五卡主题画廊（跟随系统 + 四套宣纸纸墨卡）与分组控件卡片。
    SettingsThemeGallery,
    /// 05：自建中继（BYO-Relay / `nibi-rs serve` / Tailscale）配置与一次性 CSPRNG 配对二维码面板。
    ByoRelayPairing,
    /// 06：窄屏响应式断点（`< 960px` 触发浮动检查器抽屉与紧凑顶栏）。
    Responsive960pxDrawer,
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

/// 窄屏断点检查视口宽度：严格低于 `inspector::NARROW_BREAKPOINT_PX` (`960.0`) 以真实触发窄屏抽屉覆盖层。
pub const RESPONSIVE_DRAWER_WIDTH_PX: u32 = 958;
pub const RESPONSIVE_DRAWER_HEIGHT_PX: u32 = 900;

/// 必须覆盖全部 4 套主题与 6 大核心视觉面的完整 19 张高清 PNG 矩阵。
pub const ALL_VISUAL_SNAPSHOTS: &[VisualSnapshotSpec] = &[
    // 01: 宣纸欢迎台（4 套主题）
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-light.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-mist.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-dark.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "01-welcome-desk-obsidian.png",
        scene: VisualSnapshotScene::WelcomeDesk,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 02: 结构化对话卡片流 + 内联 Diff + 多级文件树与代码预览（4 套主题）
    VisualSnapshotSpec {
        file_name: "02-conversation-diff-filetree-light.png",
        scene: VisualSnapshotScene::ConversationDiffFiletree,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-diff-filetree-mist.png",
        scene: VisualSnapshotScene::ConversationDiffFiletree,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-diff-filetree-dark.png",
        scene: VisualSnapshotScene::ConversationDiffFiletree,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "02-conversation-diff-filetree-obsidian.png",
        scene: VisualSnapshotScene::ConversationDiffFiletree,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 03: 五瓣羽阵工作态 + 右侧 Git 变更 Diff 检查器（4 套主题）
    VisualSnapshotSpec {
        file_name: "03-inspector-git-working-light.png",
        scene: VisualSnapshotScene::InspectorGitWorking,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-inspector-git-working-mist.png",
        scene: VisualSnapshotScene::InspectorGitWorking,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-inspector-git-working-dark.png",
        scene: VisualSnapshotScene::InspectorGitWorking,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "03-inspector-git-working-obsidian.png",
        scene: VisualSnapshotScene::InspectorGitWorking,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 04: 设置五卡主题画廊与分组控件卡片（4 套主题）
    VisualSnapshotSpec {
        file_name: "04-settings-theme-gallery-light.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-settings-theme-gallery-mist.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Mist,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-settings-theme-gallery-dark.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "04-settings-theme-gallery-obsidian.png",
        scene: VisualSnapshotScene::SettingsThemeGallery,
        theme: ThemeKind::Obsidian,
        width_px: 1920,
        height_px: 1080,
    },
    // 05: 自建中继 BYO-Relay 与一次性 CSPRNG 配对二维码（浅/深 2 套主题）
    VisualSnapshotSpec {
        file_name: "05-byo-relay-pairing-light.png",
        scene: VisualSnapshotScene::ByoRelayPairing,
        theme: ThemeKind::Light,
        width_px: 1920,
        height_px: 1080,
    },
    VisualSnapshotSpec {
        file_name: "05-byo-relay-pairing-dark.png",
        scene: VisualSnapshotScene::ByoRelayPairing,
        theme: ThemeKind::Dark,
        width_px: 1920,
        height_px: 1080,
    },
    // 06: 960px 窄屏响应式抽屉断点检查（1 张）
    VisualSnapshotSpec {
        file_name: "06-responsive-960px-drawer-light.png",
        scene: VisualSnapshotScene::Responsive960pxDrawer,
        theme: ThemeKind::Light,
        width_px: RESPONSIVE_DRAWER_WIDTH_PX,
        height_px: RESPONSIVE_DRAWER_HEIGHT_PX,
    },
];

/// 视觉快照测试使用的隔离沙盒目录集合。
#[derive(Debug, Clone)]
pub struct SnapshotSandboxPaths {
    pub data_base_dir: PathBuf,
    pub settings_dir: PathBuf,
    pub storage_dir: PathBuf,
    pub workspace_dir: PathBuf,
}

/// 在临时目录下初始化独立配置、数据与演示工作区，避免读取或污染宿主用户目录。
pub fn prepare_snapshot_sandbox(root: &Path) -> Result<SnapshotSandboxPaths, String> {
    let data_base_dir = root.join("data-base");
    let settings_dir = root.join("settings");
    let storage_dir = root.join("storage");
    let workspace_dir = root.join("nibi-client");

    for dir in [&data_base_dir, &settings_dir, &storage_dir, &workspace_dir] {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("failed to create sandbox dir {}: {error}", dir.display()))?;
    }

    let workspace_str = workspace_dir.to_string_lossy().into_owned();
    let settings_json = json!({
        "locale": "zh-CN",
        "autoUpdateEnabled": false,
        "closeToTrayOnWindows": false,
        "taskNotificationEnabled": false,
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

    Ok(SnapshotSandboxPaths {
        data_base_dir,
        settings_dir,
        storage_dir,
        workspace_dir,
    })
}

pub(crate) const DEMO_SESSION_PINNED_ID: &str = "sess-gpui-theme-tokens";
pub(crate) const DEMO_SESSION_DIFF_ID: &str = "sess-gpui-diff-demo";
pub(crate) const DEMO_SESSION_WORKING_ID: &str = "sess-gpui-working-demo";
pub(crate) const DEMO_SESSION_UNREAD_ID: &str = "sess-byo-relay-tailscale";

pub(crate) const DEMO_REASONING_COLLAPSED_ID: &str = "demo-reasoning-collapsed";
pub(crate) const DEMO_REASONING_EXPANDED_ID: &str = "demo-reasoning-expanded";
pub(crate) const DEMO_TOOL_EDIT_DIFF_ID: &str = "demo-tool-edit-diff";
pub(crate) const DEMO_TOOL_BASH_ID: &str = "demo-tool-bash";
pub(crate) const DEMO_WORKING_REASONING_ID: &str = "demo-working-reasoning";

pub(crate) const DEMO_QUESTION_ID: &str = "demo-ask-breakpoint";
pub(crate) const DEMO_QUESTION_TEXT: &str = "是否同时采集 960px 窄屏检查器抽屉断点？";
pub(crate) const DEMO_QUESTION_SELECTED_VALUE: &str = "both";

pub(crate) const DEMO_BYO_RELAY_URL: &str = "wss://devbox.tailnet.ts.net";
pub(crate) const DEMO_BYO_RELAY_TOKEN_HINT: &str = "demo-token-1234";

pub(crate) fn theme_preference_for(kind: ThemeKind) -> ThemePreference {
    match kind {
        ThemeKind::Light => ThemePreference::Light,
        ThemeKind::Mist => ThemePreference::Mist,
        ThemeKind::Dark => ThemePreference::Dark,
        ThemeKind::Obsidian => ThemePreference::Obsidian,
    }
}

pub(crate) fn demo_models() -> Vec<ModelOption> {
    vec![
        ModelOption {
            provider: "anthropic".to_owned(),
            provider_name: "Anthropic (BYO Key)".to_owned(),
            model: "claude-sonnet-4-5".to_owned(),
            thought_levels: vec![
                "low".to_owned(),
                "medium".to_owned(),
                "high".to_owned(),
                "max".to_owned(),
            ],
        },
        ModelOption {
            provider: "openai".to_owned(),
            provider_name: "OpenAI Compatible".to_owned(),
            model: "gpt-5.4".to_owned(),
            thought_levels: vec!["medium".to_owned(), "high".to_owned()],
        },
        ModelOption {
            provider: "ollama".to_owned(),
            provider_name: "Local Ollama".to_owned(),
            model: "qwen3-coder:32b".to_owned(),
            thought_levels: vec!["minimal".to_owned(), "medium".to_owned()],
        },
    ]
}

pub(crate) fn demo_sessions() -> Vec<SessionSummary> {
    let base_ts = 1_767_050_000_000u64;
    vec![
        SessionSummary {
            id: DEMO_SESSION_PINNED_ID.to_owned(),
            title: "宣纸书案四主题与 OFL 三族字体定型".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts,
        },
        SessionSummary {
            id: DEMO_SESSION_DIFF_ID.to_owned(),
            title: "工具调用内联语法高亮 Diff 与文件树".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: Some("userInput".to_owned()),
            pending_tool: Some("AskUserQuestion".to_owned()),
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(180_000),
        },
        SessionSummary {
            id: DEMO_SESSION_WORKING_ID.to_owned(),
            title: "校验 Git 暂存区 Diff 与 Clippy 门禁".to_owned(),
            phase: "running".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: true,
            last_activity_at: base_ts.saturating_sub(360_000),
        },
        SessionSummary {
            id: DEMO_SESSION_UNREAD_ID.to_owned(),
            title: "自建 BYO-Relay / Tailscale 配对协议".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(720_000),
        },
        SessionSummary {
            id: "sess-ci-windows-warp".to_owned(),
            title: "GitHub Actions windows-latest 1080P 截图".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(1_440_000),
        },
        SessionSummary {
            id: "sess-subagent-audit".to_owned(),
            title: "只读对比度与开源合规交叉审计".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: base_ts.saturating_sub(2_160_000),
        },
    ]
}

pub(crate) fn demo_task_groups(workspace_key: &str, workspace_path: &str) -> TaskGroupStructure {
    let created = 1_767_040_000_000i64;
    let group_ui = "grp-gpui-folio".to_owned();
    let group_remote = "grp-byo-relay".to_owned();
    let ungrouped_key = serde_json::to_string(&json!([workspace_key, "sess-subagent-audit"]))
        .unwrap_or_else(|_| format!("[\"{workspace_key}\",\"sess-subagent-audit\"]"));

    TaskGroupStructure {
        groups: vec![
            TaskGroup {
                id: group_ui.clone(),
                title: "GPUI 宣纸桌面端".to_owned(),
                color: "orange".to_owned(),
                created_at: created,
                updated_at: created,
            },
            TaskGroup {
                id: group_remote.clone(),
                title: "自托管与 CI 门禁".to_owned(),
                color: "blue".to_owned(),
                created_at: created + 1,
                updated_at: created + 1,
            },
        ],
        members: vec![
            TaskGroupMember {
                group_id: group_ui.clone(),
                workspace_key: workspace_key.to_owned(),
                workspace_path: workspace_path.to_owned(),
                workspace_identity: None,
                task_id: DEMO_SESSION_DIFF_ID.to_owned(),
                sort_order: 0,
            },
            TaskGroupMember {
                group_id: group_ui.clone(),
                workspace_key: workspace_key.to_owned(),
                workspace_path: workspace_path.to_owned(),
                workspace_identity: None,
                task_id: DEMO_SESSION_WORKING_ID.to_owned(),
                sort_order: 1,
            },
            TaskGroupMember {
                group_id: group_remote.clone(),
                workspace_key: workspace_key.to_owned(),
                workspace_path: workspace_path.to_owned(),
                workspace_identity: None,
                task_id: DEMO_SESSION_UNREAD_ID.to_owned(),
                sort_order: 0,
            },
            TaskGroupMember {
                group_id: group_remote.clone(),
                workspace_key: workspace_key.to_owned(),
                workspace_path: workspace_path.to_owned(),
                workspace_identity: None,
                task_id: "sess-ci-windows-warp".to_owned(),
                sort_order: 1,
            },
        ],
        order: vec![
            TaskGroupOrder {
                node_type: "group".to_owned(),
                node_key: group_ui,
                sort_order: 0,
            },
            TaskGroupOrder {
                node_type: "group".to_owned(),
                node_key: group_remote,
                sort_order: 1,
            },
            TaskGroupOrder {
                node_type: "task".to_owned(),
                node_key: ungrouped_key,
                sort_order: 2,
            },
        ],
    }
}

pub(crate) fn demo_worktree_creations(workspace_path: &str) -> Vec<ManagedWorktreeCreation> {
    vec![ManagedWorktreeCreation {
        id: "wt-demo-d3d11-warp".to_owned(),
        kind: CreationKind::NewTask,
        project_id: "proj-nibi-client".to_owned(),
        workspace_path: workspace_path.to_owned(),
        phase: CreationPhase::StartingSession,
        ref_name: Some("feat/gpui-desktop".to_owned()),
        worktree_path: Some(format!("{workspace_path}/.worktrees/d3d11-warp")),
        output: "Prepared worktree at feat/gpui-desktop".to_owned(),
        error: None,
        prompt_text: Some("验证 Windows WARP 离屏像素读回与四主题对比度".to_owned()),
        parent_session_id: None,
        created_at: 1_767_050_000_000,
    }]
}

pub(crate) fn demo_conversation_diff_snapshot() -> Value {
    let old_snippet = concat!(
        "fn render_code_diff(palette: &Palette, raw: &str) -> AnyElement {\n",
        "    div()\n",
        "        .text_color(rgb(palette.ink))\n",
        "        .child(raw.to_owned())\n",
        "        .into_any_element()\n",
        "}"
    );
    let new_snippet = concat!(
        "fn render_code_diff(state: &Entity<DiffState>, palette: &Palette) -> AnyElement {\n",
        "    Diff::new(state)\n",
        "        .line_number(true)\n",
        "        .syntax_highlight(true)\n",
        "        .bg(rgb(palette.card))\n",
        "        .into_any_element()\n",
        "}"
    );

    json!({
        "sessionId": DEMO_SESSION_DIFF_ID,
        "seq": 28,
        "revision": 12,
        "logEpoch": "demo-epoch-1",
        "meta": {
            "title": "工具调用内联语法高亮 Diff 与文件树"
        },
        "control": {
            "phase": "completedSuccess",
            "mode": "build",
            "planEnabled": false,
            "activeModel": {
                "providerId": "anthropic",
                "modelId": "claude-sonnet-4-5",
                "options": { "reasoningLevel": "high" }
            }
        },
        "config": {
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "thought": "high",
            "thoughtLevels": ["minimal", "medium", "high"],
            "mode": "build",
            "planEnabled": false,
            "followupMode": "queue",
            "modelSelection": {
                "providerId": "anthropic",
                "modelId": "claude-sonnet-4-5",
                "options": { "reasoningLevel": "high" }
            }
        },
        "rows": {
            "firstRowId": 1,
            "window": [
                {
                    "rowId": 1,
                    "entityId": "demo-user-1",
                    "kind": "userInput",
                    "origin": "realUser",
                    "text": "请为 GPUI 文件编辑工具卡接入带行号的 Tree-sitter 内联 Diff，并检查四套宣纸主题与右侧目录树高亮。",
                    "attachments": [
                        {
                            "fileName": "renderer-trace.png",
                            "mime": "image/png",
                            "bytes": 48320,
                            "ref": "nibi-artifact://demo/renderer-trace.png"
                        },
                        {
                            "fileName": "Cargo.toml",
                            "mime": "text/plain",
                            "bytes": 3140,
                            "ref": "apps/nibi-desktop-gpui/Cargo.toml"
                        }
                    ]
                },
                {
                    "rowId": 2,
                    "entityId": DEMO_REASONING_COLLAPSED_ID,
                    "kind": "reasoning",
                    "status": "completed",
                    "durationMs": 3400,
                    "text": "先核验 gpui-component DiffState 的 Tree-sitter 异步高亮管线与四套宣纸主题的 diff_added_bg / diff_removed_bg 对比度，确保浅色与暗色均达到 WCAG AA 以上。"
                },
                {
                    "rowId": 3,
                    "entityId": DEMO_REASONING_EXPANDED_ID,
                    "kind": "reasoning",
                    "status": "completed",
                    "durationMs": 2100,
                    "text": "将 `Edit` 工具卡的 `old_string` / `new_string` 合成为标准 Unified Diff 并缓存 `Entity<DiffState>`；在 16ms 流式合并窗口内复用语法高亮状态避免闪烁。"
                },
                {
                    "rowId": 4,
                    "entityId": DEMO_TOOL_EDIT_DIFF_ID,
                    "toolCallId": DEMO_TOOL_EDIT_DIFF_ID,
                    "kind": "toolCall",
                    "toolName": "Edit",
                    "status": "completed",
                    "durationMs": 420,
                    "input": {
                        "file_path": "apps/nibi-desktop-gpui/src/app/render/inspector.rs",
                        "old_string": old_snippet,
                        "new_string": new_snippet
                    },
                    "output": "Updated apps/nibi-desktop-gpui/src/app/render/inspector.rs (+6 / -5)"
                },
                {
                    "rowId": 5,
                    "entityId": DEMO_TOOL_BASH_ID,
                    "toolCallId": DEMO_TOOL_BASH_ID,
                    "kind": "toolCall",
                    "toolName": "Bash",
                    "status": "completed",
                    "durationMs": 1840,
                    "input": {
                        "command": "cargo test --locked --test visual_snapshots -- --nocapture"
                    },
                    "output": "visual_snapshots: captured and verified 19 PNG snapshot(s)"
                },
                {
                    "rowId": 6,
                    "workId": "demo-subagent-verifier",
                    "entityId": "demo-subagent-verifier",
                    "kind": "subagent",
                    "title": "gpui-verifier",
                    "subagentType": "visual-audit",
                    "status": "completed",
                    "summaryText": "四套宣纸主题 AA/AAA 对比度、行号 Diff 高亮与窄屏抽屉边界均验证通过。",
                    "childSessionId": "sess-subagent-audit"
                },
                {
                    "rowId": 7,
                    "entityId": "demo-assistant-1",
                    "assistantResponseId": "resp-demo-1",
                    "kind": "assistantText",
                    "model": "claude-sonnet-4-5",
                    "status": "completed",
                    "text": "已接入带行号红绿语法高亮的内联 `Diff` 工具卡，并在右侧文件树同步了 Git `M`/`A`/`D`/`U` 状态色与 Rust 代码预览。"
                }
            ]
        },
        "pendingInteractions": [
            {
                "interactionId": DEMO_QUESTION_ID,
                "kind": "userInput",
                "payload": {
                    "toolName": "AskUserQuestion",
                    "prompt": "请选择云端视觉回归截图覆盖范围",
                    "questions": [
                        {
                            "header": "断点策略",
                            "question": DEMO_QUESTION_TEXT,
                            "multiSelect": false,
                            "options": [
                                {
                                    "value": DEMO_QUESTION_SELECTED_VALUE,
                                    "label": "采集 1080P + 960px 窄屏抽屉断点（推荐）",
                                    "description": "同时覆盖宽屏停靠检查器与窄屏覆盖式抽屉"
                                },
                                {
                                    "value": "1080p",
                                    "label": "仅采集 1920x1080 宽屏主题矩阵",
                                    "description": "跳过 960px 窄屏断点检查"
                                }
                            ]
                        }
                    ]
                }
            }
        ],
        "queue": {
            "items": [
                {
                    "queueItemId": "demo-queue-1",
                    "kind": "userInput",
                    "text": "在 windows-latest 上传 19 张 PNG 并核对四套主题对比度",
                    "dispatch": { "state": "queued" }
                }
            ]
        },
        "backgroundWorks": []
    })
}

pub(crate) fn demo_conversation_working_snapshot() -> Value {
    json!({
        "sessionId": DEMO_SESSION_WORKING_ID,
        "seq": 14,
        "revision": 6,
        "logEpoch": "demo-epoch-2",
        "meta": {
            "title": "校验 Git 暂存区 Diff 与 Clippy 门禁"
        },
        "control": {
            "phase": "running",
            "mode": "build",
            "planEnabled": false,
            "activeModel": {
                "providerId": "anthropic",
                "modelId": "claude-sonnet-4-5",
                "options": { "reasoningLevel": "high" }
            }
        },
        "config": {
            "provider": "anthropic",
            "model": "claude-sonnet-4-5",
            "thought": "high",
            "thoughtLevels": ["minimal", "medium", "high"],
            "mode": "build",
            "planEnabled": false,
            "followupMode": "queue",
            "modelSelection": {
                "providerId": "anthropic",
                "modelId": "claude-sonnet-4-5",
                "options": { "reasoningLevel": "high" }
            }
        },
        "rows": {
            "firstRowId": 1,
            "window": [
                {
                    "rowId": 1,
                    "entityId": "demo-working-user-1",
                    "kind": "userInput",
                    "origin": "realUser",
                    "text": "复核当前分支 Staged / Unstaged 差异并执行全目标静态检查。"
                },
                {
                    "rowId": 2,
                    "entityId": DEMO_WORKING_REASONING_ID,
                    "kind": "reasoning",
                    "status": "completed",
                    "durationMs": 1900,
                    "text": "检查 inspector.rs 与 files.rs 暂存区变更，同时并行触发 cargo clippy 全目标检查。"
                },
                {
                    "rowId": 3,
                    "entityId": "demo-working-tool-bash",
                    "toolCallId": "demo-working-tool-bash",
                    "kind": "toolCall",
                    "type": "toolCall",
                    "toolName": "Bash",
                    "status": "running",
                    "input": {
                        "command": "cargo clippy --locked --all-targets -- -D warnings"
                    }
                }
            ]
        },
        "pendingInteractions": [],
        "queue": { "items": [] },
        "backgroundWorks": [
            {
                "workId": "bg-clippy-all-targets",
                "kind": "bash",
                "title": "cargo clippy --locked --all-targets -- -D warnings",
                "status": "running",
                "stalled": false,
                "cancellable": true
            }
        ]
    })
}

pub(crate) fn demo_rust_preview_source() -> &'static str {
    concat!(
        "//! NIBI Folio Desk 四主题色阶与 gpui_component::Theme 同步。\n",
        "\n",
        "use gpui_kit::component::{HighlightTheme, Theme as ComponentTheme, ThemeMode};\n",
        "use gpui_kit::{App, Hsla, Window, px, rgb};\n",
        "\n",
        "pub struct ThemeSyncConfig {\n",
        "    pub kind: ThemeKind,\n",
        "    pub high_contrast: bool,\n",
        "    pub reduced_motion: bool,\n",
        "}\n",
        "\n",
        "pub fn sync_folio_surface(\n",
        "    cfg: &ThemeSyncConfig,\n",
        "    palette: &Palette,\n",
        "    window: Option<&mut Window>,\n",
        "    cx: &mut App,\n",
        ") {\n",
        "    let mode = if cfg.kind.is_dark() {\n",
        "        ThemeMode::Dark\n",
        "    } else {\n",
        "        ThemeMode::Light\n",
        "    };\n",
        "    ComponentTheme::change(mode, window, cx);\n",
        "    ComponentTheme::update(cx, |theme| {\n",
        "        theme.font_family = font_sans();\n",
        "        theme.mono_font_family = font_mono();\n",
        "        theme.colors.background = Hsla::from(rgb(palette.paper));\n",
        "        theme.colors.foreground = Hsla::from(rgb(palette.ink));\n",
        "    });\n",
        "}\n",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::model::{ConversationCard, ConversationState};

    use super::*;

    #[test]
    fn snapshot_matrix_covers_all_19_required_png_targets() {
        assert_eq!(ALL_VISUAL_SNAPSHOTS.len(), 19);
        let names: BTreeSet<&str> = ALL_VISUAL_SNAPSHOTS
            .iter()
            .map(|spec| spec.file_name)
            .collect();
        assert_eq!(names.len(), 19, "snapshot file names must be unique");

        for expected in [
            "01-welcome-desk-light.png",
            "01-welcome-desk-mist.png",
            "01-welcome-desk-dark.png",
            "01-welcome-desk-obsidian.png",
            "02-conversation-diff-filetree-light.png",
            "02-conversation-diff-filetree-mist.png",
            "02-conversation-diff-filetree-dark.png",
            "02-conversation-diff-filetree-obsidian.png",
            "03-inspector-git-working-light.png",
            "03-inspector-git-working-mist.png",
            "03-inspector-git-working-dark.png",
            "03-inspector-git-working-obsidian.png",
            "04-settings-theme-gallery-light.png",
            "04-settings-theme-gallery-mist.png",
            "04-settings-theme-gallery-dark.png",
            "04-settings-theme-gallery-obsidian.png",
            "05-byo-relay-pairing-light.png",
            "05-byo-relay-pairing-dark.png",
            "06-responsive-960px-drawer-light.png",
        ] {
            assert!(
                names.contains(expected),
                "missing required snapshot target: {expected}"
            );
        }

        let responsive = ALL_VISUAL_SNAPSHOTS
            .iter()
            .find(|spec| spec.file_name == "06-responsive-960px-drawer-light.png")
            .expect("responsive spec");
        assert!(
            responsive.width_px < 960,
            "narrow drawer snapshot must trigger strict < 960px breakpoint"
        );
        assert_eq!(responsive.height_px, 900);
    }

    #[test]
    fn demo_conversation_diff_fixture_projects_all_rich_cards() {
        let sessions = demo_sessions();
        let mut state = ConversationState::default();
        state.apply_snapshot(&demo_conversation_diff_snapshot());
        state.set_reasoning_expanded(DEMO_REASONING_COLLAPSED_ID, false);
        state.set_reasoning_expanded(DEMO_REASONING_EXPANDED_ID, true);
        state.set_tool_expanded(DEMO_TOOL_EDIT_DIFF_ID, true);
        state.set_tool_expanded(DEMO_TOOL_BASH_ID, false);

        let cards = state.projected_cards(&sessions);
        assert!(cards.iter().any(|card| matches!(
            card,
            ConversationCard::UserBubble(user) if user.attachments.len() == 2
        )));
        assert!(cards.iter().any(|card| matches!(
            card,
            ConversationCard::Reasoning(r)
                if r.card_id == DEMO_REASONING_COLLAPSED_ID && r.duration_ms == Some(3400)
        )));
        assert!(cards.iter().any(|card| matches!(
            card,
            ConversationCard::ToolCall(tool)
                if tool.card_id == DEMO_TOOL_EDIT_DIFF_ID && tool.diff.is_some()
        )));
        assert!(cards.iter().any(|card| matches!(
            card,
            ConversationCard::Subagent(sub) if sub.label == "gpui-verifier"
        )));
        assert_eq!(state.pending_interactions.len(), 1);
        assert_eq!(state.queued_items().len(), 1);
        assert_eq!(
            state.model_selection(),
            Some((
                "anthropic".to_owned(),
                "claude-sonnet-4-5".to_owned(),
                "high".to_owned(),
            ))
        );
        assert_eq!(
            state.thought_levels(),
            vec!["minimal".to_owned(), "medium".to_owned(), "high".to_owned()]
        );
        assert!(!state.is_reasoning_expanded(DEMO_REASONING_COLLAPSED_ID));
        assert!(state.is_reasoning_expanded(DEMO_REASONING_EXPANDED_ID));
        assert!(state.is_tool_expanded(DEMO_TOOL_EDIT_DIFF_ID, true));
    }

    #[test]
    fn demo_working_fixture_activates_running_phase_and_background_work() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&demo_conversation_working_snapshot());
        assert_eq!(state.phase, "running");
        assert_eq!(
            state.model_selection(),
            Some((
                "anthropic".to_owned(),
                "claude-sonnet-4-5".to_owned(),
                "high".to_owned(),
            ))
        );
        assert!(
            state
                .background_works()
                .iter()
                .any(|work| work.status == "running")
        );
    }

    #[test]
    fn sandbox_preparation_writes_clean_deterministic_settings() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-visual-snapshot-unit-{}-{stamp}",
            std::process::id()
        ));
        let paths = prepare_snapshot_sandbox(&root).expect("prepare sandbox");
        let content = std::fs::read_to_string(paths.settings_dir.join(crate::paths::SETTINGS_FILE))
            .expect("read sandbox setting.json");
        let parsed: Value = serde_json::from_str(&content).expect("valid json");
        assert_eq!(parsed["locale"], json!("zh-CN"));
        assert_eq!(parsed["autoUpdateEnabled"], json!(false));
        assert_eq!(parsed["closeToTrayOnWindows"], json!(false));
        let _ = std::fs::remove_dir_all(&root);
    }
}
