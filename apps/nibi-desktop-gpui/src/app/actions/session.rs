//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn sync_pending_interaction_state(&mut self) {
        if let Some(busy) = self.interaction_busy.clone()
            && !self
                .conversation_state
                .pending_interactions
                .iter()
                .any(|interaction| interaction["interactionId"].as_str() == Some(busy.as_str()))
        {
            self.interaction_busy = None;
        }
    }

    pub(in crate::app) fn ensure_countdown_timer(&mut self, cx: &mut Context<Self>) {
        if self.countdown_ticking {
            return;
        }
        self.countdown_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| {
                    let now = now_millis();
                    let mut changed = app
                        .conversation_state
                        .pending_interactions
                        .iter()
                        .any(|interaction| auto_resolution_countdown(interaction, now).is_some());
                    if app.automations_view_open {
                        let bucket = (now / 5_000) as i64;
                        if bucket != app.automations_last_refresh_bucket {
                            app.automations_last_refresh_bucket = bucket;
                            app.settle_automation_outcomes_from_sessions();
                            app.refresh_automations_silent();
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn snooze_interaction(
        &mut self,
        interaction_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(interaction) = self
            .conversation_state
            .pending_interactions
            .iter()
            .find(|interaction| interaction["interactionId"].as_str() == Some(interaction_id))
            .cloned()
        else {
            return;
        };
        let has_active_countdown = interaction
            .get("autoResolution")
            .is_some_and(|auto| !auto.is_null() && auto["state"].as_str() != Some("snoozed"));
        if !has_active_countdown || !self.snoozed_interactions.insert(interaction_id.to_owned()) {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.snoozed_interactions.remove(interaction_id);
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.snoozed_interactions.remove(interaction_id);
            return;
        };
        let generation = self.kernel_generation;
        let interaction_for_call = interaction_id.to_owned();
        let snoozed_key = interaction_id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.snooze_interaction_auto_resolution(&session_id, &interaction_for_call)
                })
                .await;
            if result.is_err()
                && let Some(entity) = this.upgrade()
            {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation == generation
                        && app.snoozed_interactions.remove(&snoozed_key)
                    {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn respond_permission(
        &mut self,
        interaction_id: String,
        option_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let feedback = self.permission_feedback.read(cx).value().trim().to_owned();
        let mut answer = json!({"optionId": option_id});
        if !feedback.is_empty() {
            self.permission_feedback
                .update(cx, |state, cx| state.set_value("", window, cx));
            let feedback: String = feedback.chars().take(4096).collect();
            answer["freeText"] = json!(feedback);
        }
        self.respond_interaction(interaction_id, answer, cx);
    }

    pub(in crate::app) fn request_workspace_hook_review(&mut self, cx: &mut Context<Self>) {
        let Some(admission) =
            parse_workspace_hook_admission(&self.conversation_state.workspace_hook_admission)
        else {
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let workspace_identity = self.workspace.to_string_lossy().into_owned();
        let payload = admission.request_payload(&session_id, &workspace_identity);
        self.send_hook_command(
            "requestWorkspaceHookReview",
            "请求工作区 Hook 审核",
            payload,
            cx,
        );
    }

    pub(in crate::app) fn trust_hook_items(
        &mut self,
        request: &HookReviewRequest,
        item_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let payload = request.trust_payload(&item_ids);
        self.send_hook_command("respondWorkspaceHookReview", "信任工作区 Hook", payload, cx);
    }

    pub(in crate::app) fn toggle_hook_item(
        &mut self,
        request: &HookReviewRequest,
        item_id: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let payload = request.toggle_payload(item_id, enabled);
        self.send_hook_command(
            "toggleWorkspaceHookReviewItem",
            if enabled {
                "启用工作区 Hook"
            } else {
                "禁用工作区 Hook"
            },
            payload,
            cx,
        );
    }

    pub(in crate::app) fn revoke_hook_items(
        &mut self,
        request: &HookReviewRequest,
        item_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let payload = request.revoke_payload(&item_ids);
        self.send_hook_command(
            "revokeWorkspaceHookTrust",
            "撤销工作区 Hook 信任",
            payload,
            cx,
        );
    }

    pub(in crate::app) fn send_hook_command(
        &mut self,
        kind: &'static str,
        action: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        if self.hook_review_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.hook_review_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.workspace_hook_command(&session_for_call, kind, payload) },
                )
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.hook_review_busy = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("{action}失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn respond_interaction(
        &mut self,
        interaction_id: String,
        answer: Value,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        self.interaction_busy = Some(interaction_id.clone());
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let interaction_for_call = interaction_id.clone();
            let session_for_call = session_id;
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.resolve_interaction(&session_for_call, &interaction_for_call, answer)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    if app.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
                        app.interaction_busy = None;
                    }
                    if let Err(error) = result {
                        app.status_notice = Some(format!("提交交互应答失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn answer_question_option(
        &mut self,
        interaction_id: String,
        question: String,
        value: String,
        questions: Vec<Value>,
        multi_select: bool,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        let key = interaction_answer_key(&interaction_id, &question);
        if multi_select {
            let selected = self.interaction_answers.entry(key).or_default();
            if let Some(position) = selected.iter().position(|entry| entry == &value) {
                selected.remove(position);
            } else {
                selected.push(value);
            }
            cx.notify();
            return;
        }
        self.interaction_answers.insert(key, vec![value]);
        let has_multi = questions
            .iter()
            .any(|entry| entry["multiSelect"].as_bool() == Some(true));
        let answer = if has_multi {
            None
        } else if questions.len() <= 1 {
            let content =
                build_question_content(&interaction_id, &questions, &self.interaction_answers);
            Some(json!({"action": "accept", "content": content}))
        } else {
            let complete = questions.iter().all(|entry| {
                entry["question"]
                    .as_str()
                    .map(|text| {
                        self.interaction_answers
                            .get(&interaction_answer_key(&interaction_id, text))
                            .is_some_and(|selected| !selected.is_empty())
                    })
                    .unwrap_or(true)
            });
            complete.then(|| {
                let content =
                    build_question_content(&interaction_id, &questions, &self.interaction_answers);
                json!({"action": "accept", "content": content})
            })
        };
        if let Some(answer) = answer {
            self.respond_interaction(interaction_id, answer, cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn submit_question_answers(
        &mut self,
        interaction_id: String,
        questions: Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        let content =
            build_question_content(&interaction_id, &questions, &self.interaction_answers);
        self.respond_interaction(
            interaction_id,
            json!({"action": "accept", "content": content}),
            cx,
        );
    }

    pub(in crate::app) fn submit_interaction_reply(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.interaction_reply.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(interaction) = self
            .conversation_state
            .pending_interactions
            .iter()
            .find(|interaction| {
                interaction["kind"].as_str() == Some("userInput")
                    && interaction["payload"]["freeText"].as_bool() == Some(true)
            })
            .cloned()
        else {
            return;
        };
        let Some(interaction_id) = interaction["interactionId"].as_str().map(str::to_owned) else {
            return;
        };
        if self.interaction_busy.as_deref() == Some(interaction_id.as_str()) {
            return;
        }
        self.snooze_interaction(&interaction_id, cx);
        self.interaction_reply
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.respond_interaction(
            interaction_id,
            json!({"action": "accept", "content": {"answer": text}}),
            cx,
        );
    }

    pub(in crate::app) fn stop_session(&mut self, cx: &mut Context<Self>) {
        if self.stopping {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let expected_foreground = self.conversation_state.foreground_execution_id();
        self.stopping = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id;
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.stop_session_with_execution(
                        &session_for_call,
                        expected_foreground.as_deref(),
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.stopping = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("停止任务失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            .unwrap_or_else(|| self.conversation_state.title.clone());
        self.rename_input
            .update(cx, |state, cx| state.set_value(title, window, cx));
        self.rename_mode = true;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.status_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn submit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rename_mode {
            return;
        }
        let title = self.rename_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.status_notice = Some("会话标题不能为空。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.rename_mode = false;
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.rename_mode = false;
        self.status_notice = None;
        self.rename_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let title_for_call = title.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.rename_session(&session_for_call, &title_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    match result {
                        Ok(_) => {
                            if let Some(session) = app
                                .sessions
                                .iter_mut()
                                .find(|session| session.id == session_id)
                            {
                                session.title = title.clone();
                            }
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                app.conversation_state.title = title;
                            }
                            app.sync_task_index();
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("重命名会话失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn clear_deletion_state(&mut self) {
        self.deletion_preview = None;
        self.deletion_loading = false;
        self.deletion_busy = false;
        self.deletion_error = None;
        self.deletion_request_seq = self.deletion_request_seq.wrapping_add(1);
    }

    pub(in crate::app) fn preview_session_deletion(&mut self, cx: &mut Context<Self>) {
        if self.deletion_loading || self.deletion_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.deletion_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        self.delete_confirm = false;
        self.deletion_loading = true;
        self.deletion_error = None;
        self.deletion_preview = None;
        self.deletion_request_seq = self.deletion_request_seq.wrapping_add(1);
        let request_id = self.deletion_request_seq;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let workspace_for_call = workspace.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { client.deletion_preview(&workspace_for_call, &session_for_call) },
                )
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.deletion_request_seq != request_id
                        || app.workspace != workspace
                    {
                        return;
                    }
                    app.deletion_loading = false;
                    match result {
                        Ok(value) => match deletion::parse_deletion_preview(&value) {
                            Ok(preview) => {
                                app.deletion_preview = Some(preview);
                                app.deletion_error = None;
                            }
                            Err(error) => {
                                app.deletion_preview = None;
                                app.deletion_error = Some(error);
                            }
                        },
                        Err(error) => {
                            app.deletion_preview = None;
                            app.deletion_error = Some(format!("删除预检失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn execute_permanent_deletion(&mut self, cx: &mut Context<Self>) {
        if self.deletion_busy {
            return;
        }
        let Some(preview) = self.deletion_preview.clone() else {
            return;
        };
        if !preview.can_execute() {
            return;
        }
        let session_id = if preview.session_id.is_empty() {
            self.selected_session.clone().unwrap_or_default()
        } else {
            preview.session_id.clone()
        };
        let Some(client) = self.kernel.clone() else {
            self.deletion_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let operation_id = format!("gpui-delete-{}", now_millis());
        self.deletion_busy = true;
        self.deletion_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let workspace_for_call = workspace.clone();
            let revision = preview.revision.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.deletion_execute(
                        &workspace_for_call,
                        &session_for_call,
                        &revision,
                        &operation_id,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation || app.workspace != workspace {
                        return;
                    }
                    app.deletion_busy = false;
                    match result {
                        Ok(value) => {
                            let executed = deletion::parse_deletion_execute(&value);
                            if executed.status == "deleted" {
                                let mut ids = executed.session_ids.clone();
                                if ids.is_empty() {
                                    ids.push(session_id.clone());
                                }
                                for id in &ids {
                                    let _ = app.task_index.forget(id);
                                }
                                app.sessions.retain(|session| !ids.contains(&session.id));
                                app.deletion_preview = None;
                                app.deletion_error = None;
                                app.delete_confirm = false;
                                let selected_removed = app
                                    .selected_session
                                    .as_deref()
                                    .is_some_and(|selected| ids.iter().any(|id| id == selected));
                                if selected_removed {
                                    app.select_next_after_deletion(cx);
                                }
                                app.status_notice = Some(format!(
                                    "已永久删除 {} 个会话（保留 {} 个附件引用）。",
                                    ids.len(),
                                    executed.retained_artifacts
                                ));
                            } else {
                                let reason = executed
                                    .reason
                                    .clone()
                                    .unwrap_or_else(|| "未知原因".to_owned());
                                app.deletion_error = Some(format!(
                                    "永久删除未完成（{}）：{reason}",
                                    executed.status
                                ));
                            }
                        }
                        Err(error) => {
                            app.deletion_error = Some(format!("永久删除失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn select_next_after_deletion(&mut self, cx: &mut Context<Self>) {
        let next = self
            .sessions
            .iter()
            .find(|session| {
                if self.session_filter == SessionFilter::Archived {
                    self.task_index.is_archived(&session.id)
                } else {
                    !self.task_index.is_archived(&session.id)
                }
            })
            .map(|session| session.id.clone());
        if let Some(next) = next {
            self.activate_session(next, cx);
        } else {
            self.start_new_session(cx);
        }
    }

    pub(in crate::app) fn delete_selected_session(&mut self, cx: &mut Context<Self>) {
        if self.deleting || self.sending || self.stopping || self.draft_mode {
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
        let generation = self.kernel_generation;
        self.delete_confirm = false;
        self.restart_confirm = false;
        self.restarting = false;
        self.retry_confirm = false;
        self.retrying_turn = false;
        self.rename_mode = false;
        self.deleting = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.delete_session(&session_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.deleting = false;
                    match result {
                        Ok(_) => {
                            let _ = app.task_index.forget(&session_id);
                            app.sessions.retain(|session| session.id != session_id);
                            if app.selected_session.as_deref() == Some(session_id.as_str()) {
                                let next = app
                                    .sessions
                                    .iter()
                                    .find(|session| !app.task_index.is_archived(&session.id))
                                    .map(|session| session.id.clone());
                                if let Some(next) = next {
                                    app.activate_session(next, cx);
                                } else {
                                    app.start_new_session(cx);
                                }
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("删除会话失败：{error}"));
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
