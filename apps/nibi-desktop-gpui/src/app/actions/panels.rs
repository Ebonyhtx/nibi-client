//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_usage_panel(&mut self, cx: &mut Context<Self>) {
        self.usage_panel_open = !self.usage_panel_open;
        if self.usage_panel_open {
            self.refresh_usage(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_usage_range(&mut self, cx: &mut Context<Self>) {
        self.usage_range = self.usage_range.next();
        self.usage_view = None;
        self.refresh_usage(cx);
    }

    pub(in crate::app) fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.kernel.clone() else {
            self.usage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let range = self.usage_range;
        let session_id = if range == UsageRange::Session {
            self.selected_session.clone().filter(|_| !self.draft_mode)
        } else {
            None
        };
        if range == UsageRange::Session && session_id.is_none() {
            self.usage_loading = false;
            self.usage_view = None;
            self.usage_error = Some("请先打开一个会话查看本会话用量。".to_owned());
            cx.notify();
            return;
        }
        let generation = self.kernel_generation;
        self.usage_loading = true;
        self.usage_error = None;
        cx.spawn(async move |this, cx| {
            let requested_session = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match range.stats_range() {
                        Some(key) => client
                            .usage_stats(key)
                            .map(|value| format_app_usage(range.label(), &value)),
                        None => {
                            let sid = requested_session.unwrap_or_default();
                            client
                                .conversation_usage(&sid)
                                .map(|value| format_session_usage(&sid, &value))
                        }
                    }
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation || app.usage_range != range {
                        return;
                    }
                    if range == UsageRange::Session {
                        let current = if app.draft_mode {
                            None
                        } else {
                            app.selected_session.clone()
                        };
                        if current != session_id {
                            return;
                        }
                    }
                    app.usage_loading = false;
                    match result {
                        Ok(view) => {
                            app.usage_view = Some(view);
                        }
                        Err(error) => {
                            app.usage_error = Some(format!("读取用量失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn toggle_artifact_panel(&mut self, cx: &mut Context<Self>) {
        self.artifact_panel_open = !self.artifact_panel_open;
        cx.notify();
    }

    pub(in crate::app) fn reset_attachment_preview(&mut self) {
        self.attachment_request_id = self.attachment_request_id.wrapping_add(1);
        self.attachment_selected = None;
        self.attachment_loading = false;
        self.attachment_error = None;
        self.attachment_preview = None;
    }

    pub(in crate::app) fn toggle_attachment_panel(&mut self, cx: &mut Context<Self>) {
        self.attachment_panel_open = !self.attachment_panel_open;
        cx.notify();
    }

    pub(in crate::app) fn select_attachment(&mut self, key: (u64, usize), cx: &mut Context<Self>) {
        let Some(entry) = self
            .conversation_state
            .user_attachments()
            .into_iter()
            .find(|entry| entry.key() == key)
        else {
            return;
        };
        self.attachment_request_id = self.attachment_request_id.wrapping_add(1);
        let request_id = self.attachment_request_id;
        self.attachment_selected = Some(key);
        self.attachment_loading = true;
        self.attachment_error = None;
        self.attachment_preview = None;
        let Some(session_id) = self.selected_session.clone() else {
            self.attachment_loading = false;
            self.attachment_error = Some("请先打开一个会话查看附件。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.attachment_loading = false;
            self.attachment_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { load_attachment_preview(&client, &session_for_call, &entry) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.attachment_request_id != request_id
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.attachment_loading = false;
                    match result {
                        Ok(preview) => {
                            app.attachment_preview = Some(preview);
                            app.attachment_error = None;
                        }
                        Err(error) => {
                            app.attachment_preview = None;
                            app.attachment_error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn reset_plan_history(&mut self, cx: &mut Context<Self>) {
        self.plans_loading = false;
        self.plans_error = None;
        self.plan_history = PlanHistory::default();
        self.plan_history_selected = None;
        self.plan_detail
            .update(cx, |state, cx| state.set_text("", cx));
    }

    pub(in crate::app) fn toggle_plans_panel(&mut self, cx: &mut Context<Self>) {
        self.plans_panel_open = !self.plans_panel_open;
        if self.plans_panel_open {
            self.refresh_plans(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_plans(&mut self, cx: &mut Context<Self>) {
        if self.plans_loading {
            return;
        }
        if self.draft_mode {
            self.plan_history = PlanHistory::default();
            self.plan_history_selected = None;
            self.plan_detail
                .update(cx, |state, cx| state.set_text("", cx));
            self.plans_error = Some("请先打开一个会话查看历史计划。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.plans_error = Some("请先打开一个会话查看历史计划。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.plans_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.plans_loading = true;
        self.plans_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.conversation_plans(&session_for_call)?;
                    Ok::<_, String>(parse_plan_history(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(selected_session.as_str())
                    {
                        return;
                    }
                    app.plans_loading = false;
                    match result {
                        Ok(history) => {
                            let selected = app
                                .plan_history_selected
                                .filter(|row_id| history.entry(*row_id).is_some())
                                .or_else(|| history.plans.first().map(|entry| entry.row_id));
                            app.plan_history = history;
                            app.plan_history_selected = selected;
                            let markdown = selected
                                .and_then(|row_id| {
                                    app.plan_history
                                        .entry(row_id)
                                        .map(|entry| entry.markdown.clone())
                                })
                                .unwrap_or_default();
                            app.plan_detail
                                .update(cx, |state, cx| state.set_text(&markdown, cx));
                            app.plans_error = None;
                        }
                        Err(error) => {
                            app.plans_error = Some(format!("读取历史计划失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn select_plan_history(&mut self, row_id: u64, cx: &mut Context<Self>) {
        let Some(markdown) = self
            .plan_history
            .entry(row_id)
            .map(|entry| entry.markdown.clone())
        else {
            return;
        };
        self.plan_history_selected = Some(row_id);
        self.plan_detail
            .update(cx, |state, cx| state.set_text(&markdown, cx));
        cx.notify();
    }

    pub(in crate::app) fn reset_debug(&mut self) {
        self.debug_loading = false;
        self.debug_error = None;
        self.debug_snapshot = SessionDebug::default();
        self.debug_processes.clear();
    }

    pub(in crate::app) fn toggle_debug_panel(&mut self, cx: &mut Context<Self>) {
        self.debug_panel_open = !self.debug_panel_open;
        if self.debug_panel_open {
            self.refresh_debug(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn export_logs(&mut self, cx: &mut Context<Self>) {
        match crate::logging::export_logs_now() {
            Ok(path) => {
                let message = format!("已导出日志：{}", path.display());
                crate::logging::info("logs", &message);
                self.status_notice = Some(message);
            }
            Err(error) => {
                crate::logging::warn("logs", &error);
                self.status_notice = Some(format!("导出日志失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_debug(&mut self, cx: &mut Context<Self>) {
        if self.debug_loading {
            return;
        }
        if self.draft_mode {
            self.reset_debug();
            self.debug_error = Some("请先打开一个会话查看诊断。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.debug_error = Some("请先打开一个会话查看诊断。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.debug_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.debug_loading = true;
        self.debug_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.session_debug(&session_for_call)?;
                    let snapshot = parse_session_debug(&value);
                    let processes = client
                        .child_processes()
                        .map(|value| parse_child_processes(&value))
                        .unwrap_or_default();
                    Ok::<_, String>((snapshot, processes))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(selected_session.as_str())
                    {
                        return;
                    }
                    app.debug_loading = false;
                    match result {
                        Ok((snapshot, processes)) => {
                            app.debug_snapshot = snapshot;
                            app.debug_processes = processes;
                            app.debug_error = None;
                        }
                        Err(error) => {
                            app.debug_error = Some(format!("读取会话诊断失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn reset_storage_panel(&mut self) {
        self.storage_panel_open = false;
        self.storage_loading = false;
        self.storage_purging = false;
        self.storage_error = None;
        self.storage_measure = None;
        self.storage_selected_sessions.clear();
        self.storage_selected_directories.clear();
        self.storage_confirm = false;
        self.storage_result = None;
    }

    pub(in crate::app) fn toggle_storage_panel(&mut self, cx: &mut Context<Self>) {
        self.storage_panel_open = !self.storage_panel_open;
        if self.storage_panel_open {
            self.storage_confirm = false;
            self.storage_result = None;
            self.storage_error = None;
            self.refresh_storage(cx);
        } else {
            self.storage_confirm = false;
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage_loading || self.storage_purging {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.storage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let mut session_ids: Vec<String> = self
            .sessions
            .iter()
            .map(|session| session.id.clone())
            .collect();
        if let Some(selected) = &self.selected_session
            && !session_ids.contains(selected)
        {
            session_ids.push(selected.clone());
        }
        let running: BTreeSet<String> = self
            .sessions
            .iter()
            .filter(|session| session.is_running())
            .map(|session| session.id.clone())
            .collect();
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.storage_loading = true;
        self.storage_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.storage_measure(&session_ids, &workspace)?;
                    Ok::<_, String>(parse_storage_measure(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.storage_loading = false;
                    match result {
                        Ok(measure) => {
                            let (sessions, directories) =
                                default_storage_selection(&measure, &running);
                            app.storage_selected_sessions = sessions;
                            app.storage_selected_directories = directories;
                            app.storage_measure = Some(measure);
                            app.storage_error = None;
                            app.storage_confirm = false;
                        }
                        Err(error) => {
                            app.storage_error = Some(format!("测量存储占用失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn storage_selection(&self) -> (Vec<String>, Vec<String>, u64) {
        let sessions: Vec<String> = self.storage_selected_sessions.iter().cloned().collect();
        let directories: Vec<String> = self.storage_selected_directories.iter().cloned().collect();
        let bytes = self
            .storage_measure
            .as_ref()
            .map(|measure| {
                let session_bytes: u64 = measure
                    .sessions
                    .iter()
                    .filter(|entry| self.storage_selected_sessions.contains(&entry.session_id))
                    .map(|entry| entry.bytes)
                    .sum();
                let memory_bytes: u64 = measure
                    .memory
                    .iter()
                    .filter(|entry| {
                        self.storage_selected_directories
                            .contains(&entry.workspace_path)
                    })
                    .map(|entry| entry.bytes)
                    .sum();
                session_bytes + memory_bytes
            })
            .unwrap_or(0);
        (sessions, directories, bytes)
    }

    pub(in crate::app) fn execute_storage_purge(&mut self, cx: &mut Context<Self>) {
        if self.storage_purging || self.storage_loading {
            return;
        }
        let (sessions, directories, _) = self.storage_selection();
        if sessions.is_empty() && directories.is_empty() {
            self.storage_confirm = false;
            self.storage_error = Some("请先选择要清理的会话或目录。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.storage_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.storage_purging = true;
        self.storage_confirm = false;
        self.storage_error = None;
        cx.spawn(async move |this, cx| {
            let session_ids_for_call = sessions.clone();
            let directories_for_call = directories.clone();
            let result =
                cx.background_executor()
                    .spawn(async move {
                        client.storage_purge(&session_ids_for_call, &directories_for_call)
                    })
                    .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.storage_purging = false;
                    match result {
                        Ok(value) => {
                            let parsed = parse_storage_purge(&value);
                            for deleted in &parsed.deleted {
                                app.sessions
                                    .retain(|session| session.id != deleted.session_id);
                                app.storage_selected_sessions.remove(&deleted.session_id);
                            }
                            if let Some(selected) = app.selected_session.clone()
                                && parsed
                                    .deleted
                                    .iter()
                                    .any(|entry| entry.session_id == selected)
                            {
                                if let Some(next) = app.sessions.first().map(|s| s.id.clone()) {
                                    app.activate_session(next, cx);
                                } else {
                                    app.start_new_session(cx);
                                }
                            }
                            app.storage_result = Some(parsed);
                            app.storage_error = None;
                            app.refresh_storage(cx);
                        }
                        Err(error) => {
                            app.storage_error = Some(format!("清理存储失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn reset_file_panel(&mut self) {
        self.file_panel_open = false;
        self.file_current_dir = self.workspace.clone();
        self.file_entries.clear();
        self.file_error = None;
        self.file_selected = None;
        self.file_line_focus = None;
        self.file_search_results = None;
        self.file_search_loading = false;
        self.file_search_request = self.file_search_request.wrapping_add(1);
        self.file_rename_path = None;
        self.file_delete_confirm_path = None;
        self.file_editing = false;
        self.file_notice = None;
    }

    pub(in crate::app) fn reset_git_panel(&mut self) {
        self.git_panel_open = false;
        self.git_loading = false;
        self.git_busy = false;
        self.git_error = None;
        self.git_notice = None;
        self.git_status = None;
        self.git_branches.clear();
        self.git_branch_menu_open = false;
        self.git_comparison = None;
        self.git_log.clear();
        self.git_checkpoints.clear();
        self.git_checkpoint_busy = false;
        self.git_checkpoint_restore_confirm = None;
        self.git_checkpoint_force_target = None;
        self.git_checkpoint_delete_confirm = None;
        self.git_discard_confirm = None;
        self.git_selected = None;
        self.git_diff_loading = false;
        self.git_diff_error = None;
        self.git_diff = None;
        self.git_generating_message = false;
        self.git_generate_operation_id = None;
        self.git_generate_cancelled = None;
    }
}
