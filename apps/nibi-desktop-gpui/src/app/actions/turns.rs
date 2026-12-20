//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use super::worktree::worktree_error_label;
use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn restart_session(&mut self, cx: &mut Context<Self>) {
        if self.restarting || self.sending || self.stopping {
            return;
        }
        if !self.restart_confirm {
            self.restart_confirm = true;
            self.status_notice = Some(
                "再次点击「重启会话」确认重启当前会话运行实例（会中断正在进行的生成）。".to_owned(),
            );
            cx.notify();
            return;
        }
        self.restart_confirm = false;
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.restarting = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.restart_session_lifecycle(&session_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.restarting = false;
                    match result {
                        Ok(_) => {
                            app.activate_session(session_id, cx);
                            app.status_notice = Some("已重启会话运行实例。".to_owned());
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重启会话失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn fork_session(&mut self, cx: &mut Context<Self>) {
        if self.forking || self.config_busy || self.draft_mode {
            return;
        }
        if self.selected_worktree_read_only() {
            self.status_notice = Some("此任务所在的 worktree 已被删除，任务只读。".to_owned());
            cx.notify();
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
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        let gate_service = self.worktree_service.clone();
        let gate_cwd = self
            .task_index
            .read_task_cwd(&crate::project_storage::TaskRef {
                workspace_path: self.workspace.to_string_lossy().into_owned(),
                workspace_identity: None,
                task_id: session_id.clone(),
            })
            .ok()
            .flatten();
        self.forking = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let source_session = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    gate_service.run_guarded_session_operation(&source_session, gate_cwd, || {
                        client.fork_assistant(
                            &source_session,
                            (target.row_id, target.entity_id.as_str()),
                            revision,
                            &epoch,
                        )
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
                        Ok(child_id) => {
                            if !app.sessions.iter().any(|session| session.id == child_id) {
                                app.sessions.insert(
                                    0,
                                    SessionSummary {
                                        id: child_id.clone(),
                                        title: "分叉会话".to_owned(),
                                        phase: "idle".to_owned(),
                                        pending_kind: None,
                                        pending_tool: None,
                                        has_background_work: false,
                                        last_activity_at: now_millis(),
                                    },
                                );
                                app.sync_task_index();
                            }
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                app.activate_session(child_id, cx);
                            }
                        }
                        Err(error) => {
                            let message = if error == "worktree.removing" {
                                worktree_error_label("removing")
                            } else {
                                error
                            };
                            app.status_notice = Some(format!("分叉失败：{message}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn export_conversation_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let title = self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.title.clone())
            .unwrap_or_else(|| "conversation".to_owned());
        let body = self
            .conversation_state
            .markdown_with_sessions(&self.sessions);
        let markdown = format!(
            "# {title}

{body}
"
        );
        let suggested = format!("{}.md", sanitize_export_filename(&title));
        let receiver = cx.prompt_for_new_path(&self.workspace, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                match result {
                    Ok(Ok(Some(path))) => match std::fs::write(&path, markdown.as_bytes()) {
                        Ok(()) => {
                            app.status_notice = Some(format!("已导出会话到 {}", path.display()));
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("导出会话失败：{error}"));
                        }
                    },
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.status_notice = Some(format!("打开保存对话框失败：{error}"));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn copy_latest_reply(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status_notice = Some("已复制最后一条助手回复。".to_owned());
        cx.notify();
    }

    pub(in crate::app) fn retry_last_turn(&mut self, cx: &mut Context<Self>) {
        if self.retrying_turn || self.forking || self.config_busy || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.sending || self.stopping || self.conversation_state.can_stop() {
            return;
        }
        let Some(target) = self.conversation_state.latest_assistant_target() else {
            self.status_notice = Some("当前会话没有可重试的助手回复。".to_owned());
            cx.notify();
            return;
        };
        if !self.retry_confirm {
            self.retry_confirm = true;
            self.status_notice =
                Some("再次点击「重试」确认：会回退最后一条助手回复并用原输入重新生成。".to_owned());
            cx.notify();
            return;
        }
        self.retry_confirm = false;
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再重试。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        self.retrying_turn = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.retry_turn(
                        &session_for_call,
                        (target.row_id, target.entity_id.as_str()),
                        revision,
                        &epoch,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.retrying_turn = false;
                    match result {
                        Ok(()) => {
                            app.status_notice = Some("已请求重试上一轮。".to_owned());
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重试失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn begin_edit_last_query(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.conversation_state.latest_user_query() else {
            self.status_notice = Some("当前会话没有可编辑的用户输入。".to_owned());
            cx.notify();
            return;
        };
        self.composer.update(cx, |state, cx| {
            state.set_value(query.text.clone(), window, cx)
        });
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.clear_attachments();
        self.release_editing_queue_lock(cx);
        self.clear_pending_quotes();
        self.editing_query = Some(query);
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.status_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn enter_queue_item_edit(
        &mut self,
        queue_item_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer
            .update(cx, |state, cx| state.set_value(text, window, cx));
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.clear_attachments();
        self.clear_pending_quotes();
        self.editing_query = None;
        self.editing_queue_item = Some(queue_item_id);
        self.held_queue_confirm = None;
        self.status_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn release_queue_lock_request(
        &self,
        session_id: String,
        queue_item_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.kernel.clone() else {
            return;
        };
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .spawn(async move {
                    let _ = client.release_queue_item_edit(&session_id, &queue_item_id);
                })
                .await;
        })
        .detach();
    }

    pub(in crate::app) fn release_editing_queue_lock(&mut self, cx: &mut Context<Self>) {
        if let Some(queue_item_id) = self.editing_queue_item.clone()
            && let Some(session_id) = self.selected_session.clone()
        {
            self.release_queue_lock_request(session_id, queue_item_id, cx);
        }
    }

    pub(in crate::app) fn begin_edit_queue_item(
        &mut self,
        queue_item_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.config_busy {
            return;
        }
        let Some(text) = self.conversation_state.queue_item_text(&queue_item_id) else {
            self.status_notice = Some("队列项已不在队列中。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先选择一个会话，再编辑队列项。".to_owned());
            cx.notify();
            return;
        };
        let existing_lock = self.conversation_state.queue_item_edit_lock(&queue_item_id);
        if let Some(lock) = &existing_lock
            && lock.editor_id != self.editor_id
        {
            self.status_notice = Some(format!(
                "该队列项正在由{}编辑，无法锁定。",
                lock.origin_label()
            ));
            cx.notify();
            return;
        }
        if self.editing_queue_item.as_deref() == Some(queue_item_id.as_str()) {
            let handle = self.composer.read(cx).focus_handle(cx);
            handle.focus(window, cx);
            cx.notify();
            return;
        }
        if existing_lock.is_some() {
            if let Some(previous) = self.editing_queue_item.clone()
                && previous != queue_item_id
            {
                self.release_queue_lock_request(session_id, previous, cx);
            }
            self.enter_queue_item_edit(queue_item_id, text, window, cx);
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let previous_for_call = self
            .editing_queue_item
            .clone()
            .filter(|previous| previous != &queue_item_id);
        let editor_id = self.editor_id.clone();
        let generation = self.kernel_generation;
        let session_for_call = session_id.clone();
        let session_for_check = session_id;
        let item_for_call = queue_item_id.clone();
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.lock_queue_item_edit(&session_for_call, &item_for_call, &editor_id)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    match result {
                        Ok(_) => {
                            if app.selected_session.as_deref() != Some(session_for_check.as_str()) {
                                app.release_queue_lock_request(
                                    session_for_check,
                                    queue_item_id,
                                    cx,
                                );
                            } else {
                                if let Some(previous) = previous_for_call {
                                    app.release_queue_lock_request(session_for_check, previous, cx);
                                }
                                let text = app
                                    .conversation_state
                                    .queue_item_text(&queue_item_id)
                                    .unwrap_or(text);
                                app.enter_queue_item_edit(queue_item_id, text, window, cx);
                                return;
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("锁定队列项编辑失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn release_queue_item_edit_lock(
        &mut self,
        queue_item_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.config_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let item_for_check = queue_item_id.clone();
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { client.release_queue_item_edit(&session_id, &queue_item_id) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    match result {
                        Ok(_) => {
                            if app.editing_queue_item.as_deref() == Some(item_for_check.as_str()) {
                                app.editing_queue_item = None;
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("释放队列项编辑锁失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn cancel_edit_query(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_editing_queue_lock(cx);
        self.editing_query = None;
        self.editing_queue_item = None;
        self.held_queue_confirm = None;
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.clear_attachments();
        self.clear_pending_quotes();
        cx.notify();
    }

    pub(in crate::app) fn load_older_messages(&mut self, cx: &mut Context<Self>) {
        if self.loading_older || self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let before = self.conversation_state.rows.keys().next().copied();
        let generation = self.kernel_generation;
        self.loading_older = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.rows_range(&session_for_call, before, 80) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.loading_older = false;
                    match result {
                        Ok(value) => {
                            if app.conversation_state.prepend_rows(&value) {
                                app.refresh_markdown(cx);
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("加载更早消息失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
