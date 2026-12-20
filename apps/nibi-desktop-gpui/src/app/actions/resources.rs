//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_resource_panel(&mut self, cx: &mut Context<Self>) {
        self.resource_panel_open = !self.resource_panel_open;
        if self.resource_panel_open {
            self.refresh_resources(false, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_resources(&mut self, connect: bool, cx: &mut Context<Self>) {
        if self.resource_loading {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.resource_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let generation = self.kernel_generation;
        self.resource_loading = true;
        self.resource_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mcp = client.mcp_list(&workspace, connect)?;
                    let plugins = match session_id.as_deref() {
                        Some(id) => client
                            .plugin_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.plugin_reference_catalog(&workspace, None))?,
                        None => client.plugin_reference_catalog(&workspace, None)?,
                    };
                    let skills = match session_id.as_deref() {
                        Some(id) => client
                            .skill_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.skill_reference_catalog(&workspace, None))?,
                        None => client.skill_reference_catalog(&workspace, None)?,
                    };
                    Ok::<_, String>((mcp, plugins, skills))
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.resource_loading = false;
                match result {
                    Ok((mcp, plugins, skills)) => {
                        app.resources = ResourceSnapshot {
                            mcp_servers: parse_mcp_servers(&mcp),
                            plugins: parse_plugins(&plugins),
                            skills: parse_skills(&skills),
                        };
                        app.resource_error = None;
                    }
                    Err(error) => {
                        app.resource_error = Some(format!("读取插件与 MCP 失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn sync_selected_title(&mut self) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let title = self.conversation_state.title.trim();
        if title.is_empty() {
            return;
        }
        if let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            && session.title != title
        {
            session.title = title.to_owned();
        }
    }

    pub(in crate::app) fn set_markdown(&mut self, markdown: &str, cx: &mut Context<Self>) {
        let markdown = files::linkify_file_references(markdown);
        self.conversation
            .update(cx, |state, cx| state.set_text(&markdown, cx));
    }

    pub(in crate::app) fn refresh_markdown(&mut self, cx: &mut Context<Self>) {
        let conversation = self.conversation.clone();
        let markdown = files::linkify_file_references(
            &self
                .conversation_state
                .markdown_text_with_sessions(&self.sessions),
        );
        conversation.update(cx, |state, cx| state.set_text(&markdown, cx));
    }

    pub(in crate::app) fn set_assistant_feedback(&mut self, next: &str, cx: &mut Context<Self>) {
        if self.feedback_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some((target, current)) = self.conversation_state.latest_assistant_feedback_target()
        else {
            self.status_notice = Some("当前没有可反馈的助手回复。".to_owned());
            cx.notify();
            return;
        };
        let log_epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if log_epoch.is_empty() {
            self.status_notice = Some("会话日志代际未知，请刷新后再反馈。".to_owned());
            cx.notify();
            return;
        }
        let desired = if current.as_deref() == Some(next) {
            None
        } else {
            Some(next.to_owned())
        };
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let row_id = target.row_id;
        let entity_id = target.entity_id;
        let desired_for_call = desired.clone();
        self.feedback_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .set_assistant_feedback(
                            &session_for_call,
                            (row_id, &entity_id),
                            desired_for_call.as_deref(),
                            base_revision,
                            &log_epoch,
                        )
                        .map(|_| ())
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.feedback_busy = false;
                    match result {
                        Ok(()) => {
                            if let Some(row) = app.conversation_state.rows.get_mut(&row_id) {
                                row["feedback"] = desired.map(Value::String).unwrap_or(Value::Null);
                            }
                            app.status_notice = None;
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("提交反馈失败：{error}"));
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
