//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_git_panel(&mut self, cx: &mut Context<Self>) {
        self.git_panel_open = !self.git_panel_open;
        if self.git_panel_open && self.git_status.is_none() {
            self.refresh_git(cx);
        } else if !self.git_panel_open {
            self.git_branch_menu_open = false;
        }
        cx.notify();
    }

    pub(in crate::app) fn set_git_diff_mode(
        &mut self,
        mode: gpui_kit::component::diff::DiffMode,
        cx: &mut Context<Self>,
    ) {
        git::set_git_diff_mode(&self.workspace, mode);
        cx.notify();
    }

    pub(in crate::app) fn toggle_git_section(
        &mut self,
        section: git::GitSectionKind,
        cx: &mut Context<Self>,
    ) {
        git::toggle_git_section_collapsed(&self.workspace, section);
        cx.notify();
    }

    pub(in crate::app) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git_loading {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_loading = true;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let status = git::load_status(&workspace)?;
                    let branches = git::load_branches(&workspace).unwrap_or_default();
                    let (log, _has_more) = git::load_commit_graph(&workspace, 30, 0)
                        .unwrap_or_else(|_| (Vec::new(), false));
                    let comparison = git::load_comparison(&workspace).ok().flatten();
                    let checkpoints = git_checkpoint::GitCheckpointService::open_default()
                        .and_then(|service| service.list_checkpoints(&workspace))
                        .unwrap_or_default();
                    Ok::<_, String>((status, branches, log, comparison, checkpoints))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_loading = false;
                    match result {
                        Ok((status, branches, log, comparison, checkpoints)) => {
                            let selected_still_exists =
                                app.git_selected
                                    .as_ref()
                                    .is_some_and(|(path, mode)| match mode {
                                        GitDiffMode::Branch => {
                                            comparison.as_ref().is_some_and(|comparison| {
                                                comparison
                                                    .files
                                                    .iter()
                                                    .any(|file| &file.path == path)
                                            })
                                        }
                                        _ => {
                                            status.changes.iter().any(|change| &change.path == path)
                                        }
                                    });
                            if !selected_still_exists {
                                app.git_selected = None;
                                app.git_diff = None;
                                app.git_diff_error = None;
                            }
                            app.git_status = Some(status);
                            app.git_branches = branches;
                            app.git_log = log;
                            app.git_comparison = comparison;
                            app.git_checkpoints = checkpoints;
                            app.git_error = None;
                        }
                        Err(error) => {
                            app.git_status = None;
                            app.git_branches.clear();
                            app.git_log.clear();
                            app.git_comparison = None;
                            app.git_checkpoints.clear();
                            app.git_error = Some(format!("读取 Git 状态失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_stage(&mut self, change: git::GitChange, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::stage(&workspace, &change) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => app.refresh_git(cx),
                        Err(error) => {
                            app.git_error = Some(format!("暂存失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_unstage(&mut self, change: git::GitChange, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::unstage(&workspace, &change) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => app.refresh_git(cx),
                        Err(error) => {
                            app.git_error = Some(format!("取消暂存失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let branch_for_call = branch.clone();
            let result = cx
                .background_executor()
                .spawn(async move { git::checkout_branch(&workspace, &branch_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_branch_menu_open = false;
                            app.git_notice = Some(summary);
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("切换分支失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_select_diff(
        &mut self,
        change: git::GitChange,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let mode = if staged {
            GitDiffMode::Staged
        } else {
            GitDiffMode::Unstaged
        };
        let selected = (change.path.clone(), mode);
        self.git_selected = Some(selected.clone());
        self.git_diff = None;
        self.git_diff_error = None;
        self.git_diff_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::load_diff(&workspace, &change, staged) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check
                        || app.git_selected.as_ref() != Some(&selected)
                    {
                        return;
                    }
                    app.git_diff_loading = false;
                    match result {
                        Ok(diff) => {
                            app.git_diff = Some(diff);
                            app.git_diff_error = None;
                        }
                        Err(error) => {
                            app.git_diff = None;
                            app.git_diff_error = Some(format!("读取差异失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::stage_all(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_notice = Some("已暂存全部更改。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("暂存全部更改失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::unstage_all(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_notice = Some("已取消暂存全部更改。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("取消暂存全部更改失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_create_branch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_busy {
            return;
        }
        let name = self.git_new_branch_input.read(cx).value().trim().to_owned();
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::create_branch(&workspace, &name) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(_) => {
                            app.git_new_branch_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.git_branch_menu_open = false;
                            app.git_notice = Some("已创建并切换到新分支。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("创建分支失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_select_compare_diff(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(base_ref) = self
            .git_comparison
            .as_ref()
            .map(|comparison| comparison.base_ref.clone())
        else {
            self.git_error = Some("尚未读取分支比较信息。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let selected = (path.clone(), GitDiffMode::Branch);
        self.git_selected = Some(selected.clone());
        self.git_diff = None;
        self.git_diff_error = None;
        self.git_diff_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::load_branch_diff(&workspace, &base_ref, &path) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check
                        || app.git_selected.as_ref() != Some(&selected)
                    {
                        return;
                    }
                    app.git_diff_loading = false;
                    match result {
                        Ok(diff) => {
                            app.git_diff = Some(diff);
                            app.git_diff_error = None;
                        }
                        Err(error) => {
                            app.git_diff = None;
                            app.git_diff_error = Some(format!("读取分支比较差异失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_discard(
        &mut self,
        change: git::GitChange,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let display_path = change.display_path();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::discard(&workspace, &change, staged) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_discard_confirm = None;
                            app.git_notice = Some(format!("已丢弃更改：{display_path}"));
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("丢弃更改失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_push(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::push(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_notice = Some(summary);
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("推送失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_pull(&mut self, cx: &mut Context<Self>) {
        if self.git_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::pull(&workspace) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_notice = Some(summary);
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(error);
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_create_checkpoint(&mut self, cx: &mut Context<Self>) {
        if self.git_checkpoint_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_checkpoint_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let service = git_checkpoint::GitCheckpointService::open_default()?;
                    service.create_checkpoint(&workspace)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_checkpoint_busy = false;
                    match result {
                        Ok(_) => {
                            app.git_notice = Some("已创建 Git 检查点。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("创建检查点失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_restore_checkpoint(
        &mut self,
        checkpoint_id: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if self.git_checkpoint_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let checkpoint_for_check = checkpoint_id.clone();
        self.git_checkpoint_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let service = git_checkpoint::GitCheckpointService::open_default()?;
                    service.restore_to_checkpoint(&workspace, &checkpoint_id, force)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_checkpoint_busy = false;
                    match result {
                        Ok(outcome) if outcome.success => {
                            app.git_checkpoint_restore_confirm = None;
                            app.git_checkpoint_force_target = None;
                            app.git_checkpoint_delete_confirm = None;
                            app.git_notice = Some(if outcome.restored_paths.is_empty() {
                                "当前工作区已是该检查点状态。".to_owned()
                            } else {
                                format!("已恢复 {} 个文件到检查点。", outcome.restored_paths.len())
                            });
                            app.refresh_git(cx);
                        }
                        Ok(outcome) => {
                            let summary = outcome
                                .conflicts
                                .iter()
                                .map(|conflict| {
                                    format!(
                                        "{}（{}）",
                                        conflict.workspace_relative_path,
                                        conflict.reason.label()
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("、");
                            app.git_checkpoint_restore_confirm = None;
                            app.git_checkpoint_force_target = if force {
                                None
                            } else {
                                Some(checkpoint_for_check.clone())
                            };
                            app.git_error =
                                Some(format!("恢复检查点存在冲突，未修改文件：{summary}"));
                            cx.notify();
                        }
                        Err(error) => {
                            app.git_checkpoint_force_target = None;
                            app.git_error = Some(format!("恢复检查点失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn git_delete_checkpoint(
        &mut self,
        checkpoint_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.git_checkpoint_busy {
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_checkpoint_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let service = git_checkpoint::GitCheckpointService::open_default()?;
                    service.delete_checkpoint(&workspace, &checkpoint_id)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_checkpoint_busy = false;
                    match result {
                        Ok(()) => {
                            app.git_checkpoint_delete_confirm = None;
                            app.git_notice = Some("已删除检查点。".to_owned());
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("删除检查点失败：{error}"));
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn utility_model_selection(
        &self,
    ) -> Option<(String, String, Option<String>)> {
        if self.selected_session.is_some()
            && !self.draft_mode
            && !self.conversation_state.provider().is_empty()
            && !self.conversation_state.model().is_empty()
        {
            let thought = self.conversation_state.thought().to_owned();
            Some((
                self.conversation_state.provider().to_owned(),
                self.conversation_state.model().to_owned(),
                (!thought.is_empty()).then_some(thought),
            ))
        } else {
            self.models.first().map(|option| {
                (
                    option.provider.clone(),
                    option.model.clone(),
                    Some(default_thought_for(&option.thought_levels, "medium")),
                )
            })
        }
    }

    pub(in crate::app) fn start_prompt_enhance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.prompt_enhancing || self.sending || self.stopping {
            return;
        }
        let draft = self.composer.read(cx).value().trim().to_owned();
        if draft.is_empty() {
            self.status_notice = Some("请先输入要增强的提示词。".to_owned());
            cx.notify();
            return;
        }
        let Some((provider, model, thought)) = self.utility_model_selection() else {
            self.status_notice = Some("没有可用模型，请先配置 Provider。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let context_session = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let operation_id = format!("gpui-prompt-enhance-{}", now_millis());
        self.prompt_enhancing = true;
        self.prompt_enhance_operation_id = Some(operation_id.clone());
        self.prompt_enhance_cancelled = None;
        self.status_notice = Some("正在增强提示词…".to_owned());
        let operation_for_update = operation_id.clone();
        let draft_for_compare = draft.clone();
        let prompt = format!(
            "Rewrite the user's draft prompt so it is clearer, more specific and actionable, \
             while preserving its original intent and language. Do not add new requirements, \
             do not answer the task, and return only the rewritten prompt text without quotes \
             or explanations.\n\nUser draft:\n{draft}"
        );
        cx.spawn_in(window, async move |this, cx| {
            let operation_id = operation_for_update;
            let operation_for_compare = operation_id.clone();
            let session_for_request = context_session.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.generate_text(
                        &workspace,
                        (&provider, &model, thought.as_deref()),
                        &prompt,
                        "prompt_enhance",
                        &operation_id,
                        session_for_request.as_deref(),
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    let current_session = if app.draft_mode {
                        None
                    } else {
                        app.selected_session.clone()
                    };
                    if current_session != context_session {
                        if app.prompt_enhance_operation_id.as_deref()
                            == Some(operation_for_compare.as_str())
                        {
                            app.prompt_enhancing = false;
                            app.prompt_enhance_operation_id = None;
                            app.prompt_enhance_cancelled = None;
                        }
                        cx.notify();
                        return;
                    }
                    if app.prompt_enhance_operation_id.as_deref()
                        != Some(operation_for_compare.as_str())
                    {
                        return;
                    }
                    app.prompt_enhancing = false;
                    app.prompt_enhance_operation_id = None;
                    let cancelled = app.prompt_enhance_cancelled.as_deref()
                        == Some(operation_for_compare.as_str());
                    if cancelled {
                        app.prompt_enhance_cancelled = None;
                    }
                    if cancelled {
                        app.status_notice = Some("已取消增强提示词。".to_owned());
                    } else {
                        match result {
                            Ok(raw) => {
                                let enhanced = raw.trim().to_owned();
                                if enhanced.is_empty() {
                                    app.status_notice =
                                        Some("模型没有返回可用的提示词。".to_owned());
                                } else {
                                    let current = app.composer.read(cx).value().trim().to_owned();
                                    if current == draft_for_compare {
                                        app.composer.update(cx, |state, cx| {
                                            let cursor = enhanced.len();
                                            state.set_value(enhanced, window, cx);
                                            state.set_selected_range(cursor..cursor, cx);
                                        });
                                        app.status_notice =
                                            Some("已增强提示词，可继续编辑后发送。".to_owned());
                                    } else {
                                        app.status_notice =
                                            Some("草稿已修改，未覆盖当前输入。".to_owned());
                                    }
                                }
                            }
                            Err(error) => {
                                app.status_notice = Some(format!("增强提示词失败：{error}"));
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn cancel_prompt_enhance(&mut self, cx: &mut Context<Self>) {
        let Some(operation_id) = self.prompt_enhance_operation_id.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        self.prompt_enhance_cancelled = Some(operation_id.clone());
        self.status_notice = Some("正在取消增强提示词…".to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.cancel_generate_text(&operation_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    match result {
                        Ok(value) if value["cancelled"].as_bool() == Some(true) => {}
                        Ok(_) => {
                            if app.prompt_enhancing {
                                app.prompt_enhance_cancelled = None;
                            }
                        }
                        Err(_) => {
                            if app.prompt_enhancing {
                                app.prompt_enhance_cancelled = None;
                                app.status_notice = Some("取消增强提示词失败。".to_owned());
                            }
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn generate_git_commit_message(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_busy || self.git_generating_message {
            return;
        }
        let Some(status) = self.git_status.clone() else {
            self.git_error = Some("尚未读取 Git 状态。".to_owned());
            cx.notify();
            return;
        };
        let staged_files: Vec<String> = status
            .changes
            .iter()
            .filter(|change| change.staged)
            .take(20)
            .map(|change| format!("{} {}", change.status_text(), change.display_path()))
            .collect();
        if staged_files.is_empty() {
            self.git_error = Some("请先暂存要提交的更改。".to_owned());
            cx.notify();
            return;
        }
        let Some((provider, model, thought)) = self.utility_model_selection() else {
            self.git_error = Some("没有可用模型，请先配置 Provider。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.git_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        let branch = status.branch_label();
        let operation_id = format!("gpui-git-commit-{}", now_millis());
        self.git_generating_message = true;
        self.git_generate_operation_id = Some(operation_id.clone());
        self.git_generate_cancelled = None;
        self.git_error = None;
        self.git_notice = None;
        let operation_for_update = operation_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let operation_id = operation_for_update;
            let operation_for_compare = operation_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let diff = git::staged_diff_for_prompt(&workspace)?;
                    let prompt = format!(
                        "You are generating a git commit message for staged changes.\n\
                         Return ONLY a single Conventional Commit subject line in English \
                         (feat/fix/docs/refactor/perf/test/chore/build/ci/style/revert), \
                         at most 72 characters. No quotes, no markdown, no explanation.\n\n\
                         Branch: {branch}\nStaged files:\n- {}\n\nStaged diff:\n{diff}",
                        staged_files.join("\n- ")
                    );
                    client.generate_text(
                        &workspace,
                        (&provider, &model, thought.as_deref()),
                        &prompt,
                        "git_commit_message",
                        &operation_id,
                        None,
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_generating_message = false;
                    if app.git_generate_operation_id.as_deref()
                        == Some(operation_for_compare.as_str())
                    {
                        app.git_generate_operation_id = None;
                    }
                    let cancelled = app.git_generate_cancelled.as_deref()
                        == Some(operation_for_compare.as_str());
                    if cancelled {
                        app.git_generate_cancelled = None;
                    }
                    if cancelled {
                        app.git_notice = Some("已取消生成提交信息。".to_owned());
                    } else {
                        match result {
                            Ok(raw) => {
                                let message = git::clean_generated_commit_message(&raw);
                                if message.is_empty() {
                                    app.git_error = Some("模型没有返回可用的提交信息。".to_owned());
                                } else {
                                    app.git_commit_message.update(cx, |state, cx| {
                                        state.set_value(message, window, cx)
                                    });
                                    app.git_error = None;
                                }
                            }
                            Err(error) => {
                                app.git_error = Some(format!("生成提交信息失败：{error}"));
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn cancel_git_commit_message(&mut self, cx: &mut Context<Self>) {
        let Some(operation_id) = self.git_generate_operation_id.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        self.git_generate_cancelled = Some(operation_id.clone());
        self.git_notice = Some("正在取消生成提交信息…".to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.cancel_generate_text(&operation_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    match result {
                        Ok(value) if value["cancelled"].as_bool() == Some(true) => {
                            app.git_notice = Some("已取消生成提交信息。".to_owned());
                        }
                        Ok(_) => {
                            if app.git_generating_message {
                                app.git_generate_cancelled = None;
                            }
                            app.git_notice = Some("生成已结束，无需取消。".to_owned());
                        }
                        Err(error) => {
                            if app.git_generating_message {
                                app.git_generate_cancelled = None;
                            }
                            app.git_error = Some(format!("取消生成提交信息失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn submit_git_commit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_busy {
            return;
        }
        let message = self.git_commit_message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.git_error = Some("提交信息不能为空。".to_owned());
            cx.notify();
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.git_busy = true;
        self.git_notice = None;
        self.git_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { git::commit(&workspace, &message) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.workspace != workspace_for_check {
                        return;
                    }
                    app.git_busy = false;
                    match result {
                        Ok(summary) => {
                            app.git_notice = Some(summary);
                            app.git_commit_message
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.refresh_git(cx);
                        }
                        Err(error) => {
                            app.git_error = Some(format!("提交失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }
}
