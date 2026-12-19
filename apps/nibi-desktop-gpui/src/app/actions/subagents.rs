//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_subagent_panel(&mut self, cx: &mut Context<Self>) {
        self.subagent_panel_open = !self.subagent_panel_open;
        if self.subagent_panel_open {
            self.refresh_subagents(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_subagents(&mut self, cx: &mut Context<Self>) {
        if self.subagent_loading {
            return;
        }
        if self.draft_mode {
            self.subagent_loading = false;
            self.subagent_loading_more = false;
            self.subagent_directory = SubagentDirectory::default();
            self.subagent_error = Some("请先打开一个会话查看子代理。".to_owned());
            cx.notify();
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.subagent_loading = false;
            self.subagent_loading_more = false;
            self.subagent_directory = SubagentDirectory::default();
            self.subagent_error = Some("请先打开一个会话查看子代理。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.subagent_loading = false;
            self.subagent_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.subagent_loading = true;
        self.subagent_loading_more = false;
        self.subagent_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.list_subagents(&session_id, 20, None)?;
                    Ok::<_, String>(parse_subagent_directory(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                    {
                        return;
                    }
                    app.subagent_loading = false;
                    match result {
                        Ok(directory) => {
                            app.subagent_directory = directory;
                            app.subagent_error = None;
                        }
                        Err(error) => {
                            app.subagent_directory = SubagentDirectory::default();
                            app.subagent_error = Some(format!("读取子代理失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn load_more_subagents(&mut self, cx: &mut Context<Self>) {
        if self.subagent_loading || self.subagent_loading_more {
            return;
        }
        let Some(cursor) = self.subagent_directory.next_cursor.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.subagent_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_session = session_id.clone();
        self.subagent_loading_more = true;
        self.subagent_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.list_subagents(&session_id, 20, Some(cursor.as_str()))?;
                    Ok::<_, String>(parse_subagent_directory(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                    {
                        return;
                    }
                    app.subagent_loading_more = false;
                    match result {
                        Ok(page) => {
                            app.subagent_directory.append_page(page);
                            app.subagent_error = None;
                        }
                        Err(error) => {
                            app.subagent_error = Some(format!("加载更多子代理失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_subagent_session(
        &mut self,
        child_session_id: String,
        cx: &mut Context<Self>,
    ) {
        if child_session_id.trim().is_empty() {
            return;
        }
        let parent = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        self.activate_session(child_session_id, cx);
        self.subagent_return_session = parent;
        cx.notify();
    }

    pub(in crate::app) fn return_from_subagent(&mut self, cx: &mut Context<Self>) {
        let Some(parent) = self.subagent_return_session.take() else {
            return;
        };
        self.activate_session(parent, cx);
    }
}
