//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_changes_panel(&mut self, cx: &mut Context<Self>) {
        self.changes_panel_open = !self.changes_panel_open;
        self.rewind_confirm = false;
        if self.changes_panel_open {
            self.changes_error = None;
            self.refresh_changes(None, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn selected_change_entry(&self) -> Option<TurnChangeEntry> {
        let selected = self.changes_selected?;
        self.conversation_state
            .turn_change_entries()
            .into_iter()
            .find(|entry| entry.row_id == selected)
    }

    pub(in crate::app) fn refresh_changes(&mut self, row_id: Option<u64>, cx: &mut Context<Self>) {
        self.rewind_confirm = false;
        self.rewind_preview = None;
        self.rewind_error = None;
        self.rewind_notice = None;
        if self.draft_mode {
            self.changes_loading = false;
            self.changes_selected = None;
            self.changes_report.clear();
            self.changes_error = Some("请先打开一个会话查看文件改动。".to_owned());
            cx.notify();
            return;
        }
        let entries = self.conversation_state.turn_change_entries();
        let desired = row_id
            .or(self.changes_selected)
            .and_then(|row_id| entries.iter().find(|entry| entry.row_id == row_id).cloned())
            .or_else(|| entries.first().cloned());
        let Some(entry) = desired else {
            self.changes_loading = false;
            self.changes_selected = None;
            self.changes_report.clear();
            self.changes_error = None;
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("请先打开一个会话查看文件改动。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.changes_loading = false;
            self.changes_report.clear();
            self.changes_error = Some("会话日志代际未知，请刷新后再查看改动。".to_owned());
            cx.notify();
            return;
        }
        let revision = self.conversation_state.revision;
        let generation = self.kernel_generation;
        let target_row_id = entry.row_id;
        let target_entity_id = entry.entity_id.clone();
        let can_rewind = entry.can_rewind;
        let selected_session = session_id.clone();
        self.changes_selected = Some(target_row_id);
        self.changes_loading = true;
        self.changes_error = None;
        self.changes_report.clear();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.conversation_file_changes(
                        &session_id,
                        (target_row_id, target_entity_id.as_str()),
                        revision,
                        &epoch,
                    )?;
                    let report = parse_file_changes_report(&value);
                    let mut preview = None;
                    let mut preview_error = None;
                    if can_rewind {
                        match client.conversation_file_rewind_preview(
                            &session_id,
                            (target_row_id, target_entity_id.as_str()),
                            revision,
                            &epoch,
                        ) {
                            Ok(value) => preview = Some(parse_rewind_preview(&value)),
                            Err(error) => {
                                preview_error = Some(format!("读取回退预览失败：{error}"));
                            }
                        }
                    }
                    Ok::<_, String>((report, preview, preview_error))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.changes_selected != Some(target_row_id)
                    {
                        return;
                    }
                    app.changes_loading = false;
                    match result {
                        Ok((report, preview, preview_error)) => {
                            app.changes_report = report;
                            app.rewind_preview = preview;
                            app.rewind_error = preview_error;
                            app.changes_error = None;
                        }
                        Err(error) => {
                            app.changes_report.clear();
                            app.changes_error = Some(format!("读取文件改动失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn request_rewind_files(&mut self, cx: &mut Context<Self>) {
        if self.rewinding {
            return;
        }
        let Some(preview) = self.rewind_preview.as_ref() else {
            return;
        };
        if !preview.can_apply || preview.safe_files.is_empty() {
            return;
        }
        let safe_count = preview.safe_files.len();
        if !self.rewind_confirm {
            self.rewind_confirm = true;
            cx.notify();
            return;
        }
        let Some(entry) = self
            .selected_change_entry()
            .filter(|entry| entry.can_rewind)
        else {
            self.rewind_confirm = false;
            self.rewind_error = Some("当前选中的轮次不可回退，请刷新后重试。".to_owned());
            cx.notify();
            return;
        };
        let Some(session_id) = self.selected_session.clone() else {
            self.rewind_confirm = false;
            self.rewind_error = Some("请先打开一个会话。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.rewind_confirm = false;
            self.rewind_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        if epoch.is_empty() {
            self.rewind_confirm = false;
            self.rewind_error = Some("会话日志代际未知，请刷新后再试。".to_owned());
            cx.notify();
            return;
        }
        let revision = self.conversation_state.revision;
        let generation = self.kernel_generation;
        let target_row_id = entry.row_id;
        let target_entity_id = entry.entity_id;
        let selected_session = session_id.clone();
        self.rewind_confirm = false;
        self.rewinding = true;
        self.rewind_error = None;
        self.rewind_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.apply_file_rewind(
                        &session_id,
                        (target_row_id, target_entity_id.as_str()),
                        revision,
                        &epoch,
                    )
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.changes_selected != Some(target_row_id)
                    {
                        return;
                    }
                    app.rewinding = false;
                    match result {
                        Ok(value) => {
                            if value["applied"].as_bool() == Some(true) {
                                app.rewind_preview = None;
                                app.rewind_error = None;
                                app.rewind_notice = Some(format!(
                                    "已回退 {safe_count} 个文件，可点击刷新查看最新状态。"
                                ));
                            } else {
                                let response = value["response"]
                                    .as_str()
                                    .map(str::trim)
                                    .unwrap_or_default();
                                app.rewind_error = Some(if response.is_empty() {
                                    "未应用回退：存在无法安全回退的文件。".to_owned()
                                } else {
                                    format!("未应用回退：{response}")
                                });
                                if !value["preview"].is_null() {
                                    app.rewind_preview =
                                        Some(parse_rewind_preview(&value["preview"]));
                                }
                            }
                        }
                        Err(error) => {
                            app.rewind_error = Some(format!("回退文件失败：{error}"));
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
