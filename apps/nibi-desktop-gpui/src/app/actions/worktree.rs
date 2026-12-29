//! 受管 worktree 的窗口层动作与视图（W1-08）：
//! 创建事件订阅/结算、草稿 worktree 开关与分支选择、失败后重试/不使用 worktree/放弃、
//! 分叉到 worktree、Worktree 管理面板、退出确认、删除中任务只读与移除门禁。

use crate::app::*;
use crate::project_storage::TaskRef;
use crate::worktree::{ManagedWorktreeEntry, ManagedWorktreeGroup, same_path_resolved};
use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};

const SIDEBAR_WIDTH_EXPANDED: f32 = 256.0;
const SIDEBAR_WIDTH_COLLAPSED: f32 = 48.0;

/// 把 Host 的 worktree 错误码映射为中文提示（只按结构化 code，不解析 git 原始报错）。
pub(in crate::app) fn worktree_error_label(code: &str) -> String {
    let normalized = code
        .strip_prefix("project.worktree-")
        .or_else(|| code.strip_prefix("worktree."))
        .unwrap_or(code);
    match normalized {
        "not-repository" => "项目目录不是 Git 仓库。".to_owned(),
        "invalid-start-ref" => "所选起点无效。".to_owned(),
        "start-ref-missing-subdir" => "所选起点不包含此项目子目录。".to_owned(),
        "bucket-exhausted" => "无法分配 worktree 目录。".to_owned(),
        "worktree-dirty" => "worktree 有未提交的改动，已保留。".to_owned(),
        "worktree-in-use" => "worktree 正在使用中，已保留。".to_owned(),
        "not-managed" => "该目录不是 Nibi 管理的 worktree。".to_owned(),
        "local-only" => "worktree 仅在本机桌面版可用。".to_owned(),
        "git-failed" => "Git 未能完成 worktree 操作。".to_owned(),
        "copy-failed" => "复制文件到 worktree 失败。".to_owned(),
        "unsupported-agent" => "当前 Agent 版本不支持 worktree cwd。".to_owned(),
        "session-failed" => "无法在 worktree 中启动任务。".to_owned(),
        "carry-failed" => "未能把未提交的改动带入新 worktree。".to_owned(),
        "session-close-failed" => "无法卸载使用此 worktree 的任务。".to_owned(),
        "creating" => "worktree 仍在创建中。".to_owned(),
        "removing" => "worktree 正在删除中。".to_owned(),
        "creation-not-found" => "创建记录已不存在。".to_owned(),
        "creation-not-failed" => "创建记录没有失败。".to_owned(),
        "invalid-command" => "worktree 命令无效。".to_owned(),
        "not-primary-root" => "只能从项目主目录创建 worktree。".to_owned(),
        "requires-project" => "任务必须属于一个项目。".to_owned(),
        "agent-unavailable" => "Agent 不可用。".to_owned(),
        "query-unsupported" => "当前 Agent 版本无法确认任务状态。".to_owned(),
        "release-unsupported" => "当前 Agent 版本无法卸载 worktree 中的任务。".to_owned(),
        "slash-unsupported" => "在 worktree 中启动任务时不支持 slash 命令。".to_owned(),
        "command-unconfirmed" => "无法确认上一次任务命令是否已执行，已保留 worktree。".to_owned(),
        _ => "worktree 操作未能完成。".to_owned(),
    }
}

pub(in crate::app) fn worktree_error_text(error: &ManagedWorktreeError) -> String {
    if error.code == "worktree-in-use" {
        match error.detail.as_deref() {
            Some("terminal") => return "worktree 中仍有打开的终端，已保留。".to_owned(),
            Some("creating") => return "worktree 仍在创建中，已保留。".to_owned(),
            Some("removing") => return "worktree 正在删除中。".to_owned(),
            Some("running") => return "worktree 中仍有运行中的任务，已保留。".to_owned(),
            Some("tasks") => return "worktree 仍被任务引用，已保留。".to_owned(),
            _ => {}
        }
    }
    worktree_error_label(&error.code)
}

fn creation_status_title(creation: &ManagedWorktreeCreation) -> &'static str {
    if creation.phase == CreationPhase::Failed {
        "worktree 创建失败"
    } else if creation.phase == CreationPhase::StartingSession {
        "正在启动任务"
    } else if creation.kind == crate::worktree_service::CreationKind::Fork {
        "正在为分叉创建 worktree"
    } else {
        "正在创建 worktree"
    }
}

fn path_leaf(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_owned()
}

impl NibiDesktopApp {
    pub(in crate::app) fn spawn_worktree_listener(
        &mut self,
        receiver: Receiver<WorktreeServiceEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.handle_worktree_service_event(event, cx));
            }
        })
        .detach();
    }

    pub(in crate::app) fn spawn_worktree_reaper(&mut self, cx: &mut Context<Self>) {
        let service = self.worktree_service.clone();
        cx.spawn(async move |_, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { service.reap_orphaned_worktrees() })
                .await;
        })
        .detach();
    }

    pub(in crate::app) fn install_worktree_quit_guard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.on_window_should_close(&*cx, |window, cx| {
            let Some(root) = window.root::<NibiDesktopApp>().flatten() else {
                return true;
            };
            root.update(cx, |app, cx| {
                if app.window_closing || app.worktree_quit_allow {
                    return true;
                }
                app.handle_window_close_request(window, cx)
            })
        });
    }

    pub(in crate::app) fn cancel_worktree_quit(&mut self, cx: &mut Context<Self>) {
        self.worktree_quit_confirm = false;
        cx.notify();
    }

    pub(in crate::app) fn confirm_worktree_quit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.worktree_quit_allow = true;
        self.worktree_quit_confirm = false;
        self.explicit_quit = true;
        self.window_closing = true;
        self.window_size_persist_generation = self.window_size_persist_generation.wrapping_add(1);
        window.remove_window();
        cx.quit();
    }

    pub(in crate::app) fn handle_worktree_service_event(
        &mut self,
        event: WorktreeServiceEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            WorktreeServiceEvent::Creations(list) => {
                // 把进行中的 worktree 创建同步进 WorkspaceTabRegistry，确保退出屏障按工作区准确拦阻。
                let previous_ids: Vec<(String, String)> = self
                    .worktree_creations
                    .iter()
                    .map(|c| {
                        (
                            crate::workspace_tabs::resolve_workspace_key(None, &c.workspace_path),
                            c.id.clone(),
                        )
                    })
                    .collect();
                for (ws_key, op_id) in previous_ids {
                    if !list.iter().any(|c| {
                        c.id == op_id
                            && matches!(
                                c.phase,
                                CreationPhase::Creating | CreationPhase::StartingSession
                            )
                    }) {
                        self.workspace_tabs
                            .finish_worktree_creation(&ws_key, &op_id);
                    }
                }
                for creation in &list {
                    let ws_key = crate::workspace_tabs::resolve_workspace_key(
                        None,
                        &creation.workspace_path,
                    );
                    let target_key = if self.workspace_tabs.get(&ws_key).is_some() {
                        Some(ws_key)
                    } else if self.active_remote_profile.is_none()
                        && same_path_resolved(Path::new(&creation.workspace_path), &self.workspace)
                    {
                        let (ws_path, ws_identity) = self.active_workspace_scope();
                        let fallback_key = crate::workspace_tabs::resolve_workspace_key(
                            ws_identity.as_deref(),
                            &ws_path,
                        );
                        self.workspace_tabs.get(&fallback_key).map(|_| fallback_key)
                    } else {
                        None
                    };
                    if let Some(key) = target_key {
                        if matches!(
                            creation.phase,
                            CreationPhase::Creating | CreationPhase::StartingSession
                        ) {
                            let _ = self
                                .workspace_tabs
                                .begin_worktree_creation(&key, &creation.id);
                        } else {
                            self.workspace_tabs
                                .finish_worktree_creation(&key, &creation.id);
                        }
                    }
                }
                self.worktree_creations = list;
                cx.notify();
            }
            WorktreeServiceEvent::Settled(settlement) => match settlement {
                ManagedWorktreeCreationSettlement::SessionStarted {
                    creation_id,
                    workspace_path,
                    session_id,
                } => {
                    let ws_key =
                        crate::workspace_tabs::resolve_workspace_key(None, &workspace_path);
                    self.workspace_tabs
                        .finish_worktree_creation(&ws_key, &creation_id);
                    let record = self
                        .worktree_creations
                        .iter()
                        .find(|creation| creation.id == creation_id)
                        .cloned();
                    if self.worktree_active_creation.as_deref() == Some(creation_id.as_str()) {
                        self.worktree_active_creation = None;
                    }
                    if self.worktree_action_busy.as_deref() == Some(creation_id.as_str()) {
                        self.worktree_action_busy = None;
                    }
                    self.worktree_creation_action_error = None;
                    self.worktree_output_expanded = false;
                    if same_path_resolved(Path::new(&workspace_path), &self.workspace) {
                        let title = record
                            .and_then(|creation| creation.prompt_text)
                            .map(|text| session_title_from_input(&text))
                            .unwrap_or_else(|| "新任务".to_owned());
                        if !self.sessions.iter().any(|session| session.id == session_id) {
                            self.sessions.insert(
                                0,
                                SessionSummary {
                                    id: session_id.clone(),
                                    title,
                                    phase: "running".to_owned(),
                                    pending_kind: None,
                                    pending_tool: None,
                                    has_background_work: false,
                                    last_activity_at: now_millis(),
                                },
                            );
                            self.sync_task_index();
                        }
                        self.activate_session(session_id, cx);
                    } else {
                        crate::logging::info(
                            "worktree",
                            &format!(
                                "忽略其他工作区的 worktree 结算 creation={creation_id} workspace={workspace_path}"
                            ),
                        );
                    }
                    if self.worktree_panel_open {
                        self.reload_worktree_panel(cx);
                    }
                }
                ManagedWorktreeCreationSettlement::Dismissed {
                    creation_id,
                    workspace_path,
                    prompt_text,
                } => {
                    let ws_key =
                        crate::workspace_tabs::resolve_workspace_key(None, &workspace_path);
                    self.workspace_tabs
                        .finish_worktree_creation(&ws_key, &creation_id);
                    let active_matches =
                        self.worktree_active_creation.as_deref() == Some(creation_id.as_str());
                    if active_matches {
                        self.worktree_active_creation = None;
                    }
                    if self.worktree_action_busy.as_deref() == Some(creation_id.as_str()) {
                        self.worktree_action_busy = None;
                    }
                    self.worktree_creation_action_error = None;
                    self.worktree_output_expanded = false;
                    if active_matches
                        && same_path_resolved(Path::new(&workspace_path), &self.workspace)
                    {
                        self.start_new_session(cx);
                        self.draft_worktree_enabled = false;
                        self.draft_worktree_ref = None;
                        self.worktree_ref_menu_open = false;
                        self.pending_composer_restore =
                            prompt_text.filter(|text| !text.trim().is_empty());
                    }
                }
            },
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_worktree_support(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.kernel_status, KernelStatus::Ready) || self.kernel.is_none() {
            self.worktree_support_available = false;
            self.draft_worktree_enabled = false;
            self.draft_worktree_ref = None;
            self.worktree_ref_menu_open = false;
            cx.notify();
            return;
        }
        let service = self.worktree_service.clone();
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let workspace_for_check = workspace.clone();
            let supported = cx
                .background_executor()
                .spawn(async move {
                    crate::git::load_status(&workspace_for_check).is_ok()
                        && service.supports_worktree_cwd(None)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation || app.workspace != workspace {
                        return;
                    }
                    app.worktree_support_available = supported;
                    if !supported {
                        app.draft_worktree_enabled = false;
                        app.draft_worktree_ref = None;
                        app.worktree_ref_menu_open = false;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 草稿工作区必须正好是某个项目的主根，才允许从项目主目录创建 worktree。
    pub(in crate::app) fn draft_worktree_project_id(&self) -> Option<String> {
        self.projects
            .iter()
            .find(|project| {
                !project.deleted
                    && project
                        .roots
                        .iter()
                        .find(|root| root.is_primary)
                        .is_some_and(|root| {
                            same_path_resolved(Path::new(&root.root_path), &self.workspace)
                        })
            })
            .map(|project| project.project_id.clone())
    }

    fn project_for_current_workspace(&self) -> Option<(String, String)> {
        if let Some(project_id) = self.draft_worktree_project_id()
            && let Some(project) = self
                .projects
                .iter()
                .find(|project| project.project_id == project_id)
        {
            return Some((project.project_id.clone(), project.name.clone()));
        }
        self.projects
            .iter()
            .find(|project| {
                !project.deleted
                    && project
                        .roots
                        .iter()
                        .any(|root| same_path_resolved(Path::new(&root.root_path), &self.workspace))
            })
            .map(|project| (project.project_id.clone(), project.name.clone()))
    }

    pub(in crate::app) fn toggle_draft_worktree(&mut self, cx: &mut Context<Self>) {
        if !self.worktree_support_available || self.draft_worktree_project_id().is_none() {
            return;
        }
        self.draft_worktree_enabled = !self.draft_worktree_enabled;
        if !self.draft_worktree_enabled {
            self.draft_worktree_ref = None;
            self.worktree_ref_menu_open = false;
            self.worktree_start_refs = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_worktree_ref_menu(&mut self, cx: &mut Context<Self>) {
        if !self.draft_worktree_enabled {
            return;
        }
        self.worktree_ref_menu_open = !self.worktree_ref_menu_open;
        if self.worktree_ref_menu_open {
            let Some(project_id) = self.draft_worktree_project_id() else {
                self.worktree_ref_menu_open = false;
                cx.notify();
                return;
            };
            self.worktree_start_refs_loading = true;
            let service = self.worktree_service.clone();
            let generation = self.kernel_generation;
            let workspace = self.workspace.clone();
            cx.spawn(async move |this, cx| {
                let project_for_call = project_id.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { service.list_start_refs(&project_for_call) })
                    .await;
                if let Some(entity) = this.upgrade() {
                    entity.update(cx, |app, cx| {
                        if app.kernel_generation != generation || app.workspace != workspace {
                            return;
                        }
                        app.worktree_start_refs_loading = false;
                        match result {
                            Ok(refs) => app.worktree_start_refs = refs,
                            Err(error) => {
                                crate::logging::warn(
                                    "worktree",
                                    &format!("读取 worktree 起点候选失败：{error}"),
                                );
                            }
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        } else {
            self.worktree_start_refs = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn select_draft_worktree_ref(
        &mut self,
        reference: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.draft_worktree_ref = reference;
        self.worktree_ref_menu_open = false;
        cx.notify();
    }

    pub(in crate::app) fn refresh_selected_worktree_placement(
        &mut self,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_worktree_root = None;
        self.selected_worktree_available = true;
        let task = TaskRef {
            workspace_path: self.workspace.to_string_lossy().into_owned(),
            workspace_identity: None,
            task_id: session_id.clone(),
        };
        let cwd = match self.task_index.read_task_cwd(&task) {
            Ok(cwd) => cwd,
            Err(error) => {
                crate::logging::warn("worktree", &format!("读取任务目录失败：{error}"));
                None
            }
        };
        let Some(cwd) = cwd else {
            cx.notify();
            return;
        };
        let Some(worktree_root) = self.worktree_service.worktree_root_for_cwd(&cwd) else {
            cx.notify();
            return;
        };
        let service = self.worktree_service.clone();
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let root_for_call = worktree_root.clone();
            let available = cx
                .background_executor()
                .spawn(async move { service.is_worktree_available(Path::new(&root_for_call)) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation == generation
                        && app.selected_session.as_deref() == Some(session_id.as_str())
                        && !app.draft_mode
                    {
                        app.selected_worktree_root = Some(worktree_root);
                        app.selected_worktree_available = available;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn selected_worktree_read_only(&self) -> bool {
        self.selected_worktree_root.is_some() && !self.selected_worktree_available
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn submit_worktree_new_task(
        &mut self,
        project_id: String,
        ref_name: Option<String>,
        payload: Value,
        text_for_clear: String,
        history_before: Vec<String>,
        history_after: Vec<String>,
        history_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        let workspace_for_history = workspace.clone();
        let service = self.worktree_service.clone();
        self.sending = true;
        self.status_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let request = StartNewTaskRequest {
                project_id,
                workspace_path: workspace_for_call_string(&workspace),
                workspace_identity: None,
                ref_name,
                payload,
            };
            let result = cx
                .background_executor()
                .spawn(async move { service.start_new_task(request) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.sending = false;
                    match result {
                        Ok(creation_id) => {
                            let current = app.composer.read(cx).value().trim().to_string();
                            if current == text_for_clear.trim() {
                                app.composer
                                    .update(cx, |state, cx| state.set_value("", window, cx));
                            }
                            app.status_notice = None;
                            app.worktree_action_busy = None;
                            app.worktree_creation_action_error = None;
                            app.worktree_output_expanded = false;
                            app.worktree_active_creation = Some(creation_id.clone());
                            let ws_key = crate::workspace_tabs::resolve_workspace_key(
                                None,
                                &workspace_for_history.to_string_lossy(),
                            );
                            let _ = app
                                .workspace_tabs
                                .begin_worktree_creation(&ws_key, &creation_id);
                            app.worktree_creations = app.worktree_service.list_creations();
                            app.draft_worktree_enabled = false;
                            app.draft_worktree_ref = None;
                            app.worktree_ref_menu_open = false;
                            app.worktree_start_refs = None;
                            app.worktree_start_refs_loading = false;
                            app.model_menu_open = false;
                            app.held_queue_confirm = None;
                            app.held_queue_confirm_delivery = None;
                            app.clear_attachments();
                            app.clear_pending_quotes();
                            app.quote_comment_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.prompt_history_index = None;
                            app.editing_query = None;
                            app.editing_queue_item = None;
                        }
                        Err(error) => {
                            if history_changed && app.prompt_history == history_after {
                                app.prompt_history = history_before.clone();
                                if let Err(save_error) = crate::prompt_history::save_entries(
                                    &workspace_for_history,
                                    &app.prompt_history,
                                ) {
                                    crate::logging::warn(
                                        "prompt-history",
                                        &format!("回滚提示历史失败：{save_error}"),
                                    );
                                }
                            }
                            app.prompt_history_index = None;
                            app.status_notice = Some(format!(
                                "无法在 worktree 中启动任务：{}",
                                worktree_error_text(&error)
                            ));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn fork_session_to_worktree(&mut self, cx: &mut Context<Self>) {
        if self.forking
            || self.config_busy
            || self.draft_mode
            || !self.selected_worktree_available
            || !self.worktree_support_available
        {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(target) = self.conversation_state.latest_assistant_target() else {
            self.status_notice = Some("当前会话没有可分叉的助手回复。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再分叉。".to_owned());
            cx.notify();
            return;
        }
        let workspace_path = self.workspace.to_string_lossy().into_owned();
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        let service = self.worktree_service.clone();
        let parent_session = session_id.clone();
        self.forking = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    service.fork_to_worktree(ForkToWorktreeRequest {
                        workspace_path,
                        workspace_identity: None,
                        parent_session_id: parent_session,
                        target_row_id: target.row_id,
                        target_entity_id: target.entity_id,
                        base_revision: revision,
                        base_log_epoch: epoch,
                    })
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.forking = false;
                    match result {
                        Ok(creation_id) => {
                            app.status_notice = None;
                            app.worktree_active_creation = Some(creation_id.clone());
                            let ws_key = crate::workspace_tabs::resolve_workspace_key(
                                None,
                                &app.workspace.to_string_lossy(),
                            );
                            let _ = app
                                .workspace_tabs
                                .begin_worktree_creation(&ws_key, &creation_id);
                            app.worktree_creations = app.worktree_service.list_creations();
                            app.worktree_creation_action_error = None;
                            app.worktree_output_expanded = false;
                        }
                        Err(error) => {
                            app.status_notice = Some(format!(
                                "分叉到 worktree 失败：{}",
                                worktree_error_text(&error)
                            ));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn view_worktree_creation(
        &mut self,
        creation_id: String,
        cx: &mut Context<Self>,
    ) {
        self.worktree_active_creation = Some(creation_id);
        self.model_menu_open = false;
        self.worktree_creation_action_error = None;
        self.worktree_output_expanded = false;
        cx.notify();
    }

    pub(in crate::app) fn retry_worktree_creation(
        &mut self,
        creation_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_action_busy.is_some() {
            return;
        }
        let service = self.worktree_service.clone();
        let id_for_call = creation_id.clone();
        self.worktree_action_busy = Some(creation_id.clone());
        self.worktree_creation_action_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.retry_creation(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.worktree_action_busy.as_deref() == Some(creation_id.as_str()) {
                        app.worktree_action_busy = None;
                    }
                    if let Err(error) = result {
                        app.worktree_creation_action_error = Some(worktree_error_text(&error));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn continue_without_worktree(
        &mut self,
        creation_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_action_busy.is_some() {
            return;
        }
        let service = self.worktree_service.clone();
        let id_for_call = creation_id.clone();
        self.worktree_action_busy = Some(creation_id.clone());
        self.worktree_creation_action_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.continue_without_worktree(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.worktree_action_busy.as_deref() == Some(creation_id.as_str()) {
                        app.worktree_action_busy = None;
                    }
                    if let Err(error) = result {
                        app.worktree_creation_action_error = Some(worktree_error_text(&error));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn dismiss_worktree_creation(
        &mut self,
        creation_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_action_busy.is_some() {
            return;
        }
        let service = self.worktree_service.clone();
        let id_for_call = creation_id.clone();
        self.worktree_action_busy = Some(creation_id.clone());
        self.worktree_creation_action_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.dismiss_creation(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.worktree_action_busy.as_deref() == Some(creation_id.as_str()) {
                        app.worktree_action_busy = None;
                    }
                    if let Err(error) = result {
                        app.worktree_creation_action_error = Some(worktree_error_text(&error));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    // ── Worktree 管理面板 ───────────────────────────────────────────────────

    pub(in crate::app) fn open_worktree_panel_for_current_project(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.workspace_menu_open = false;
        let Some((project_id, name)) = self.project_for_current_workspace() else {
            self.status_notice =
                Some("当前工作区未归属项目；请先在「项目与分组」中添加项目。".to_owned());
            cx.notify();
            return;
        };
        self.open_worktree_panel(project_id, name, cx);
    }

    pub(in crate::app) fn open_worktree_panel(
        &mut self,
        project_id: String,
        project_name: String,
        cx: &mut Context<Self>,
    ) {
        self.worktree_panel_open = true;
        self.worktree_panel_project_id = Some(project_id);
        self.worktree_panel_project_name = project_name;
        self.worktree_panel_groups.clear();
        self.worktree_panel_error = None;
        self.worktree_panel_busy_path = None;
        self.worktree_panel_prune_busy = false;
        self.worktree_panel_confirm_delete = None;
        self.worktree_panel_row_errors.clear();
        self.worktree_panel_loading = true;
        self.reload_worktree_panel(cx);
    }

    pub(in crate::app) fn close_worktree_panel(&mut self, cx: &mut Context<Self>) {
        self.worktree_panel_open = false;
        self.worktree_panel_confirm_delete = None;
        cx.notify();
    }

    pub(in crate::app) fn reload_worktree_panel(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self.worktree_panel_project_id.clone() else {
            return;
        };
        let service = self.worktree_service.clone();
        self.worktree_panel_loading = true;
        self.worktree_panel_error = None;
        cx.spawn(async move |this, cx| {
            let id_for_call = project_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { service.list_worktrees(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.worktree_panel_project_id.as_deref() != Some(project_id.as_str()) {
                        return;
                    }
                    app.worktree_panel_loading = false;
                    match result {
                        Ok(groups) => {
                            app.worktree_panel_groups = groups;
                            app.worktree_panel_error = None;
                        }
                        Err(error) => {
                            app.worktree_panel_error = Some(worktree_error_label(&error));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn request_remove_worktree(&mut self, path: String, cx: &mut Context<Self>) {
        if self.worktree_panel_busy_path.is_some() {
            return;
        }
        self.worktree_panel_confirm_delete = Some(path);
        cx.notify();
    }

    pub(in crate::app) fn cancel_remove_worktree(&mut self, cx: &mut Context<Self>) {
        self.worktree_panel_confirm_delete = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_remove_worktree(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(project_id) = self.worktree_panel_project_id.clone() else {
            return;
        };
        if self.worktree_panel_busy_path.is_some() {
            return;
        }
        let force = self
            .worktree_panel_groups
            .iter()
            .flat_map(|group| group.worktrees.iter())
            .find(|entry| entry.info.path == path)
            .is_some_and(|entry| entry.info.dirty == Some(true) && entry.tasks.is_empty());
        let service = self.worktree_service.clone();
        let path_for_call = path.clone();
        let project_for_call = project_id.clone();
        self.worktree_panel_busy_path = Some(path.clone());
        self.worktree_panel_confirm_delete = None;
        self.worktree_panel_row_errors.remove(&path);
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        service.remove_worktree(&project_for_call, &path_for_call, force)
                    })
                    .await;
            if let Some(entity) = this.upgrade() {
                let selected_session = entity.read_with(cx, |app, _| app.selected_session.clone());
                entity.update(cx, |app, cx| {
                    if app.worktree_panel_busy_path.as_deref() == Some(path.as_str()) {
                        app.worktree_panel_busy_path = None;
                    }
                    match result {
                        Ok(RemoveManagedWorktreeResult::Ok) => {
                            app.worktree_panel_row_errors.remove(&path);
                            if app.worktree_panel_project_id.as_deref() == Some(project_id.as_str())
                            {
                                app.reload_worktree_panel(cx);
                            }
                            if let Some(session_id) = selected_session {
                                app.refresh_selected_worktree_placement(session_id, cx);
                            }
                        }
                        Ok(RemoveManagedWorktreeResult::Err(error)) => {
                            let message = match (error.code.as_str(), error.detail.as_deref()) {
                                ("worktree-in-use", Some("terminal")) => {
                                    "仍有终端在使用此 worktree。".to_owned()
                                }
                                ("worktree-in-use", Some("running")) => {
                                    "仍有任务在此 worktree 中运行。".to_owned()
                                }
                                ("worktree-in-use", Some("tasks")) => {
                                    "仍有任务使用此 worktree。".to_owned()
                                }
                                ("worktree-in-use", Some("creating")) => {
                                    "worktree 仍在创建中。".to_owned()
                                }
                                ("worktree-in-use", Some("removing")) => {
                                    "worktree 正在删除中。".to_owned()
                                }
                                ("worktree-dirty", _) => "worktree 有未提交的改动。".to_owned(),
                                _ => "无法删除 worktree，目录已保留。".to_owned(),
                            };
                            app.worktree_panel_row_errors.insert(path.clone(), message);
                        }
                        Err(error) => {
                            app.worktree_panel_row_errors
                                .insert(path.clone(), worktree_error_label(&error));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn prune_worktree_group(
        &mut self,
        source_root: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.worktree_panel_project_id.clone() else {
            return;
        };
        if self.worktree_panel_prune_busy {
            return;
        }
        let service = self.worktree_service.clone();
        self.worktree_panel_prune_busy = true;
        cx.spawn(async move |this, cx| {
            let project_for_call = project_id.clone();
            let source_for_call = source_root.clone();
            let result = cx
                .background_executor()
                .spawn(async move { service.prune_worktrees(&project_for_call, &source_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    app.worktree_panel_prune_busy = false;
                    match result {
                        Ok(()) => {
                            if app.worktree_panel_project_id.as_deref() == Some(project_id.as_str())
                            {
                                app.reload_worktree_panel(cx);
                            }
                        }
                        Err(error) => {
                            app.worktree_panel_error = Some(worktree_error_label(&error));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_worktree_task(
        &mut self,
        task_id: String,
        workspace_path: String,
        cx: &mut Context<Self>,
    ) {
        self.worktree_panel_open = false;
        if same_path_resolved(Path::new(&workspace_path), &self.workspace) {
            self.activate_session(task_id, cx);
        } else {
            self.pending_session_to_open = Some(task_id);
            self.switch_workspace(PathBuf::from(workspace_path), cx);
        }
    }

    // ── 视图辅助 ─────────────────────────────────────────────────────────────

    pub(in crate::app) fn active_worktree_creation(&self) -> Option<ManagedWorktreeCreation> {
        let id = self.worktree_active_creation.as_deref()?;
        self.worktree_creations
            .iter()
            .find(|creation| creation.id == id)
            .cloned()
    }

    pub(in crate::app) fn render_worktree_ref_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.theme.palette();
        let mut rows: Vec<AnyElement> = Vec::new();
        let head = self
            .worktree_start_refs
            .as_ref()
            .and_then(|refs| refs.head.as_ref());
        let head_label = head
            .map(|head| match head.branch_name.as_deref() {
                Some(branch) => branch.to_owned(),
                None => format!("游离 HEAD {}", truncate_chars(&head.sha, 7)),
            })
            .unwrap_or_else(|| "当前分支".to_owned());
        let current_selected = self.draft_worktree_ref.is_none();
        rows.push(
            Button::new("worktree-ref-head")
                .ghost()
                .compact()
                .label(format!(
                    "{}当前 HEAD（{head_label}）",
                    if current_selected { "✓ " } else { "" }
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.select_draft_worktree_ref(None, cx);
                }))
                .into_any_element(),
        );
        if self.worktree_start_refs_loading {
            rows.push(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("正在读取分支…")
                    .into_any_element(),
            );
        }
        if let Some(refs) = &self.worktree_start_refs {
            let selected = self.draft_worktree_ref.clone();
            let mut listed = 0usize;
            for (label, branches) in [
                ("本地分支", refs.local_branches.as_slice()),
                ("远端分支", refs.remote_branches.as_slice()),
            ] {
                if branches.is_empty() || listed >= 30 {
                    continue;
                }
                rows.push(
                    div()
                        .pt_1()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(label)
                        .into_any_element(),
                );
                for branch in branches {
                    if listed >= 30 {
                        break;
                    }
                    listed += 1;
                    let branch_for_click = branch.clone();
                    let active = selected.as_deref() == Some(branch.as_str());
                    rows.push(
                        Button::new(format!("worktree-ref-{listed}"))
                            .ghost()
                            .compact()
                            .label(format!(
                                "{}{}",
                                if active { "✓ " } else { "" },
                                truncate_chars(branch, 48)
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_draft_worktree_ref(Some(branch_for_click.clone()), cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
        }
        v_flex()
            .gap_1()
            .p_2()
            .max_w(px(320.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("起点"),
            )
            .children(rows)
            .child(
                div()
                    .pt_1()
                    .text_size(px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("新 worktree 从所选分支创建，不切换本地分支。"),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_worktree_creation_overlay(
        &self,
        sidebar_collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let sidebar_width = if sidebar_collapsed {
            SIDEBAR_WIDTH_COLLAPSED
        } else {
            SIDEBAR_WIDTH_EXPANDED
        };
        let Some(creation) = self.active_worktree_creation() else {
            return h_flex()
                .absolute()
                .inset_0()
                .child(div().w(px(sidebar_width)))
                .child(
                    v_flex()
                        .flex_1()
                        .h_full()
                        .bg(rgb(palette.paper))
                        .occlude()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("worktree 创建记录已结束。"),
                        ),
                )
                .into_any_element();
        };
        let failed = creation.phase == CreationPhase::Failed;
        let busy = self.worktree_action_busy.as_deref() == Some(creation.id.as_str());
        let expanded = if failed {
            true
        } else {
            self.worktree_output_expanded
        };
        let id_retry = creation.id.clone();
        let id_continue = creation.id.clone();
        let id_dismiss = creation.id.clone();
        let mut body: Vec<AnyElement> = Vec::new();
        if let Some(prompt) = creation
            .prompt_text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            body.push(
                h_flex()
                    .justify_end()
                    .child(
                        div()
                            .max_w(px(620.))
                            .p_3()
                            .rounded(px(12.))
                            .bg(rgb(palette.accent))
                            .text_size(px(13.))
                            .child(prompt.to_owned()),
                    )
                    .into_any_element(),
            );
        }
        let mut card: Vec<AnyElement> = Vec::new();
        card.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_bold()
                        .text_size(px(15.))
                        .child(creation_status_title(&creation)),
                )
                .when(!failed, |this| {
                    this.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(palette.brand))
                            .child("进行中…"),
                    )
                })
                .into_any_element(),
        );
        if !creation.output.is_empty() {
            let toggle_id = creation.id.clone();
            if failed {
                card.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("输出")
                        .into_any_element(),
                );
            } else {
                card.push(
                    Button::new(format!("worktree-output-toggle-{}", creation.id))
                        .ghost()
                        .compact()
                        .label(if expanded {
                            "收起输出"
                        } else {
                            "展开输出"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.worktree_active_creation.as_deref() == Some(toggle_id.as_str())
                            {
                                this.worktree_output_expanded = !this.worktree_output_expanded;
                                cx.notify();
                            }
                        }))
                        .into_any_element(),
                );
            }
            if expanded {
                card.push(
                    div()
                        .id("worktree-creation-output")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .font_family("monospace")
                        .text_size(px(11.))
                        .child(creation.output.clone())
                        .into_any_element(),
                );
            }
        }
        if failed {
            if let Some(error) = &creation.error {
                card.push(
                    div()
                        .text_size(px(13.))
                        .child(worktree_error_text(error))
                        .into_any_element(),
                );
                if let Some(detail) = error
                    .detail
                    .as_deref()
                    .filter(|detail| !detail.trim().is_empty())
                {
                    card.push(
                        div()
                            .font_family("monospace")
                            .text_size(px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(detail.to_owned())
                            .into_any_element(),
                    );
                }
            }
            if let Some(error) = &self.worktree_creation_action_error {
                card.push(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.error))
                        .child(error.clone())
                        .into_any_element(),
                );
            }
            let mut actions: Vec<AnyElement> = Vec::new();
            actions.push(
                Button::new("worktree-creation-retry")
                    .secondary()
                    .compact()
                    .label(if busy { "处理中…" } else { "重试" })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry_worktree_creation(id_retry.clone(), cx);
                    }))
                    .into_any_element(),
            );
            if creation.kind == crate::worktree_service::CreationKind::NewTask {
                actions.push(
                    Button::new("worktree-creation-continue-local")
                        .secondary()
                        .compact()
                        .label("不使用 worktree")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.continue_without_worktree(id_continue.clone(), cx);
                        }))
                        .into_any_element(),
                );
            }
            actions.push(
                Button::new("worktree-creation-dismiss")
                    .ghost()
                    .compact()
                    .label("放弃")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dismiss_worktree_creation(id_dismiss.clone(), cx);
                    }))
                    .into_any_element(),
            );
            card.push(h_flex().gap_2().children(actions).into_any_element());
        }
        body.push(
            v_flex()
                .gap_2()
                .p_4()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .children(card)
                .into_any_element(),
        );
        h_flex()
            .absolute()
            .inset_0()
            .child(div().w(px(sidebar_width)).flex_shrink_0())
            .child(
                v_flex()
                    .id("worktree-creation-scroll")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .bg(rgb(palette.paper))
                    .occlude()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w(px(720.))
                            .max_w_full()
                            .mx_auto()
                            .p_8()
                            .gap_4()
                            .children(body),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_worktree_panel_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.worktree_panel_loading && self.worktree_panel_groups.is_empty() {
            rows.push(
                div()
                    .py_8()
                    .w_full()
                    .text_center()
                    .text_size(px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("正在读取 worktree…")
                    .into_any_element(),
            );
        }
        let visible_groups: Vec<&ManagedWorktreeGroup> = self
            .worktree_panel_groups
            .iter()
            .filter(|group| !group.worktrees.is_empty())
            .collect();
        if !self.worktree_panel_loading && visible_groups.is_empty() {
            rows.push(
                div()
                    .py_8()
                    .w_full()
                    .text_center()
                    .text_size(px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("没有受管 worktree。")
                    .into_any_element(),
            );
        }
        for group in visible_groups {
            for entry in &group.worktrees {
                rows.push(self.render_worktree_panel_row(group, entry, cx));
            }
        }
        let mut panel_children: Vec<AnyElement> = vec![
            h_flex()
                .items_center()
                .gap_2()
                .child(div().font_bold().text_size(px(16.)).child("Worktree"))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "此项目中由 Nibi 创建的 worktree · {}",
                            self.worktree_panel_project_name
                        )),
                )
                .child(div().flex_1())
                .child(
                    Button::new("worktree-panel-close")
                        .ghost()
                        .compact()
                        .label("关闭")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_worktree_panel(cx);
                        })),
                )
                .into_any_element(),
        ];
        if let Some(error) = &self.worktree_panel_error {
            panel_children.push(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        panel_children.push(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("仅列出 Nibi 管理的 worktree。"),
                )
                .child(
                    Button::new("worktree-panel-refresh")
                        .ghost()
                        .compact()
                        .label(if self.worktree_panel_loading {
                            "刷新中…"
                        } else {
                            "刷新"
                        })
                        .disabled(self.worktree_panel_loading)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reload_worktree_panel(cx);
                        })),
                )
                .into_any_element(),
        );
        panel_children.push(
            v_flex()
                .id("worktree-panel-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .children(rows)
                .into_any_element(),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000055))
            .child(
                v_flex()
                    .w(px(700.))
                    .max_w(px(92.))
                    .max_h(px(560.))
                    .gap_3()
                    .p_5()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .children(panel_children),
            )
            .into_any_element()
    }

    fn render_worktree_panel_row(
        &self,
        group: &ManagedWorktreeGroup,
        entry: &ManagedWorktreeEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let path = entry.info.path.clone();
        let path_key = path.clone();
        let missing = entry.info.state == crate::worktree::ManagedWorktreeState::Missing;
        let confirm = self.worktree_panel_confirm_delete.as_deref() == Some(path.as_str());
        let busy = self.worktree_panel_busy_path.as_deref() == Some(path.as_str());
        let row_error = self.worktree_panel_row_errors.get(&path).cloned();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().font_bold().text_size(px(12.)).child(format!(
                    "{} · {}",
                    path_leaf(&entry.info.source_root),
                    entry.info.bucket
                )))
                .when(missing, |this| {
                    this.child(
                        div()
                            .px_1()
                            .rounded(px(4.))
                            .bg(rgb(palette.accent))
                            .text_size(px(10.))
                            .child("目录缺失"),
                    )
                })
                .when(!missing && entry.info.dirty == Some(true), |this| {
                    this.child(
                        div()
                            .px_1()
                            .rounded(px(4.))
                            .bg(rgb(palette.error_bg))
                            .text_color(rgb(palette.error))
                            .text_size(px(10.))
                            .child("未提交改动"),
                    )
                })
                .into_any_element(),
        );
        children.push(
            div()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(
                    entry
                        .info
                        .branch_name
                        .clone()
                        .or_else(|| {
                            entry
                                .info
                                .head
                                .as_deref()
                                .map(|head| truncate_chars(head, 7))
                        })
                        .unwrap_or_else(|| "游离 HEAD".to_owned()),
                )
                .into_any_element(),
        );
        children.push(
            div()
                .font_family("monospace")
                .text_size(px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(path.clone())
                .into_any_element(),
        );
        let mut chips: Vec<AnyElement> = Vec::new();
        for task in &entry.tasks {
            let task_id = task.task_id.clone();
            let workspace_path = task.workspace_path.clone();
            let title = if task.title.is_empty() {
                "未命名任务".to_owned()
            } else {
                truncate_chars(&task.title, 36)
            };
            chips.push(
                Button::new(format!("worktree-task-{}", task.task_id))
                    .ghost()
                    .compact()
                    .label(title)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_worktree_task(task_id.clone(), workspace_path.clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        if missing {
            let source_root = group.source_root.clone();
            chips.push(
                Button::new(format!("worktree-prune-{}", entry.info.bucket))
                    .secondary()
                    .compact()
                    .label("移除记录")
                    .disabled(self.worktree_panel_prune_busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.prune_worktree_group(source_root.clone(), cx);
                    }))
                    .into_any_element(),
            );
        } else {
            let remove_path = path.clone();
            let confirm_path = path.clone();
            if confirm {
                chips.push(
                    Button::new(format!("worktree-delete-confirm-{}", entry.info.bucket))
                        .secondary()
                        .compact()
                        .label("确认删除")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_remove_worktree(confirm_path.clone(), cx);
                        }))
                        .into_any_element(),
                );
                chips.push(
                    Button::new(format!("worktree-delete-cancel-{}", entry.info.bucket))
                        .ghost()
                        .compact()
                        .label("取消")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_remove_worktree(cx);
                        }))
                        .into_any_element(),
                );
            } else {
                chips.push(
                    Button::new(format!("worktree-delete-{}", entry.info.bucket))
                        .ghost()
                        .compact()
                        .label(if busy {
                            "删除中…"
                        } else if entry.creating {
                            "创建中…"
                        } else {
                            "删除"
                        })
                        .disabled(busy || entry.creating)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_remove_worktree(remove_path.clone(), cx);
                        }))
                        .into_any_element(),
                );
            }
        }
        children.push(
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(chips)
                .into_any_element(),
        );
        if confirm {
            let description = if entry.info.dirty == Some(true) && entry.tasks.is_empty() {
                "worktree 有未提交的改动，删除会丢弃这些改动。"
            } else {
                "worktree 目录将被删除。"
            };
            children.push(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.error))
                    .child(description)
                    .into_any_element(),
            );
        }
        if let Some(error) = row_error {
            children.push(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.error))
                    .child(error)
                    .into_any_element(),
            );
        }
        let _ = path_key;
        v_flex()
            .gap_1()
            .p_3()
            .border_b_1()
            .border_color(rgb(palette.border))
            .children(children)
            .into_any_element()
    }

    pub(in crate::app) fn render_worktree_quit_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let count = self.worktree_service.creating_count();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .w(px(460.))
                    .gap_3()
                    .p_6()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .font_bold()
                            .text_size(px(16.))
                            .child("仍要退出 NIBI？"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "正在新 worktree 中启动的任务：{count} 个，关闭后会丢失。"
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("worktree-quit-cancel")
                                    .secondary()
                                    .compact()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_worktree_quit(cx);
                                    })),
                            )
                            .child(
                                Button::new("worktree-quit-confirm")
                                    .primary()
                                    .compact()
                                    .label("仍然退出")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_worktree_quit(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn workspace_for_call_string(workspace: &Path) -> String {
    workspace.to_string_lossy().into_owned()
}
