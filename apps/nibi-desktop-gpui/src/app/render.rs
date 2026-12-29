//! app 渲染（W0-01）：`impl Render for NibiDesktopApp` 与产物图表渲染辅助函数。

use crate::app::*;

impl Render for NibiDesktopApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.pending_composer_restore.take() {
            let end = text.len();
            self.composer.update(cx, |state, cx| {
                state.set_value(&text, window, cx);
                state.set_selected_range(end..end, cx);
            });
        }
        let viewport_size = window.viewport_size();
        let viewport_height = f32::from(viewport_size.height);
        self.sync_terminal_sizes(viewport_size);
        self.sync_browser_host_layout(window);
        let palette = self.theme.palette();
        let ui_scale = self.appearance.ui_scale();
        let code_scale = f32::from(self.appearance.code_font_size_px) / 12.0;
        set_zoom_factor(crate::window_state::zoom_factor(self.zoom_level));
        set_ui_and_code_font_scale(ui_scale, code_scale);
        window.set_rem_size(px(16.0 * ui_scale));
        let unread_count = if self.settings.task_notification_enabled {
            self.task_index.unread_count()
        } else {
            0
        };
        if let Some(badge) = self.taskbar_badge.as_mut() {
            badge.set_unread(window, unread_count);
        }
        let theme_label_key = self.appearance.theme.i18n_key();
        let theme_tooltip = crate::i18n::format(
            self.locale,
            "topbar.theme_tooltip",
            &[("theme", crate::i18n::t(self.locale, theme_label_key))],
        );
        let render_now = now_millis();
        let sidebar_collapsed = self.sidebar_collapsed;
        let draft_mode = self.draft_mode;
        let draft_worktree_available = draft_mode
            && self.worktree_support_available
            && self.draft_worktree_project_id().is_some();
        let draft_worktree_enabled = self.draft_worktree_enabled;
        let draft_worktree_ref_label = self
            .draft_worktree_ref
            .clone()
            .unwrap_or_else(|| "当前 HEAD".to_owned());
        let selected_worktree_read_only = self.selected_worktree_read_only();
        let creation_view_active = self.worktree_active_creation.is_some();
        let worktree_ref_panel: Option<AnyElement> =
            (draft_worktree_available && draft_worktree_enabled && self.worktree_ref_menu_open)
                .then(|| self.render_worktree_ref_panel(cx));
        let worktree_creation_overlay = creation_view_active
            .then(|| self.render_worktree_creation_overlay(sidebar_collapsed, cx));
        let worktree_panel_overlay = self
            .worktree_panel_open
            .then(|| self.render_worktree_panel_overlay(cx));
        let worktree_quit_overlay = self
            .worktree_quit_confirm
            .then(|| self.render_worktree_quit_overlay(cx));
        let terminal_panel: Option<AnyElement> = self.terminal_panel_open.then(|| {
            let focused = self.terminal_focus.is_focused(window);
            self.render_terminal_panel(viewport_height, focused, cx)
        });
        let side_terminal_overlay: Option<AnyElement> = self.terminal_side_open.then(|| {
            let focused = self.terminal_side_focus.is_focused(window);
            self.render_side_terminal(focused, cx)
        });
        let browser_panel_overlay: Option<AnyElement> = self
            .browser_panel_open
            .then(|| self.render_browser_panel(palette, window, cx));
        let selected_title = if self.automations_view_open {
            "自动化".to_owned()
        } else if draft_mode {
            "新任务".to_owned()
        } else {
            self.selected_session
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
                .map(|session| session.title.clone())
                .unwrap_or_else(|| "未选择会话".to_owned())
        };
        let delete_title = selected_title.clone();
        let status_notice = self.status_notice.clone();
        let sending = self.sending;
        let stopping = self.stopping;
        let deleting = self.deleting;
        let loading_older = self.loading_older;
        let has_older_rows = self.conversation_state.has_older_rows();
        let editing_query_active = self.editing_query.is_some();
        let editing_queue_active = self.editing_queue_item.is_some();
        let editing_composer_active = editing_query_active || editing_queue_active;
        let rename_mode = self.rename_mode;
        let delete_confirm = self.delete_confirm;
        let cua_composer_visible = self.cua_composer_entry_visible();
        let cua_composer_label = if self.locale == crate::i18n::Locale::ZhCn {
            "电脑操控"
        } else {
            "Computer use"
        };
        let show_session_actions = self.selected_session.is_some() && !draft_mode;
        let can_edit_session = show_session_actions && !deleting && !self.config_busy;
        let can_delete_session = can_edit_session && !sending && !stopping;
        let selected_archived = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_archived(id));
        let selected_pinned = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_pinned(id));
        let selected_unread = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.unread_at(id).is_some());
        let archived_session_count = self
            .sessions
            .iter()
            .filter(|session| self.task_index.is_archived(&session.id))
            .count();
        let delete_archived_confirm = self.delete_archived_confirm;
        let delete_archived_busy = self.delete_archived_busy;
        let deletion_panel: Option<AnyElement> = if self.deletion_loading
            || self.deletion_preview.is_some()
            || self.deletion_error.is_some()
        {
            let mut rows: Vec<AnyElement> = Vec::new();
            if self.deletion_loading {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child("正在预检永久删除…")
                        .into_any_element(),
                );
            }
            if let Some(error) = self.deletion_error.clone() {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.deletion_preview.clone() {
                let title = if preview.session_id.is_empty() {
                    delete_title.clone()
                } else {
                    preview.session_id.clone()
                };
                rows.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("永久删除预检 · {title}"))
                        .into_any_element(),
                );
                if let Some(label) = preview.blocked_label() {
                    rows.push(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(format!("无法删除：{label}"))
                            .into_any_element(),
                    );
                }
                if preview.incomplete {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("上次删除未完成，将继续完成删除。")
                            .into_any_element(),
                    );
                }
                if preview.completed {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("删除已完成。")
                            .into_any_element(),
                    );
                }
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child(format!(
                            "会话 {} 个（含分支 {} 个）· 删除文件 {} 个 · 保留附件引用 {} 个",
                            preview.session_ids.len(),
                            preview.forks.len(),
                            preview.deleted_files,
                            preview.retained_artifacts.len()
                        ))
                        .into_any_element(),
                );
                for fork in preview.forks.iter().take(5) {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("分支 · {} · {}", fork.title, fork.session_id))
                            .into_any_element(),
                    );
                }
                for retained in preview.retained_artifacts.iter().take(5) {
                    let referrers: Vec<String> = retained
                        .referrers
                        .iter()
                        .map(|referrer| referrer.title.clone())
                        .collect();
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "保留附件 · {}（引用方 {}）",
                                if retained.file_name.is_empty() {
                                    &retained.artifact_id
                                } else {
                                    &retained.file_name
                                },
                                if referrers.is_empty() {
                                    "无".to_owned()
                                } else {
                                    referrers.join("、")
                                }
                            ))
                            .into_any_element(),
                    );
                }
                let busy = self.deletion_busy;
                let can_execute = preview.can_execute() && !busy;
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("deletion-cancel")
                                .secondary()
                                .compact()
                                .label("取消")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_deletion_state();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("deletion-refresh")
                                .ghost()
                                .compact()
                                .label("重新预检")
                                .disabled(busy || self.deletion_loading)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_session_deletion(cx);
                                })),
                        )
                        .child(
                            Button::new("deletion-execute")
                                .secondary()
                                .compact()
                                .label(if busy {
                                    "删除中…"
                                } else {
                                    "确认永久删除"
                                })
                                .disabled(!can_execute)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.execute_permanent_deletion(cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .bg(rgb(palette.error_bg))
                    .border_b_1()
                    .border_color(rgb(palette.border))
                    .children(rows)
                    .into_any_element(),
            )
        } else {
            None
        };
        let restarting = self.restarting;
        let restart_confirm = self.restart_confirm;
        let can_restart_session = can_edit_session && !sending && !stopping && !restarting;
        let can_edit_query = can_edit_session
            && !sending
            && !stopping
            && !self.conversation_state.can_stop()
            && self.conversation_state.latest_user_query().is_some();
        let forking = self.forking;
        let can_fork = can_edit_session
            && !sending
            && !stopping
            && !forking
            && !selected_worktree_read_only
            && !creation_view_active
            && self.conversation_state.latest_assistant_target().is_some();
        let selected_quote_ready = show_session_actions
            && self.editing_query.is_none()
            && self.editing_queue_item.is_none()
            && !self.conversation.read(cx).selected_text().trim().is_empty();
        let can_quote_selection = can_edit_session && !sending && !stopping && selected_quote_ready;
        let latest_reply = if show_session_actions {
            self.conversation_state.latest_assistant_text()
        } else {
            None
        };
        let latest_reply_for_copy = latest_reply.clone();
        let can_copy_reply = can_edit_session && !sending && latest_reply.is_some();
        let retrying_turn = self.retrying_turn;
        let retry_confirm = self.retry_confirm;
        let can_retry_turn = can_edit_session
            && !sending
            && !stopping
            && !retrying_turn
            && !forking
            && !self.conversation_state.can_stop()
            && self.conversation_state.latest_assistant_target().is_some();
        let feedback_target = if show_session_actions {
            self.conversation_state.latest_assistant_feedback_target()
        } else {
            None
        };
        let has_feedback_target = feedback_target.is_some();
        let feedback_current = feedback_target.and_then(|(_, feedback)| feedback);
        let feedback_busy = self.feedback_busy;
        let can_feedback = can_edit_session
            && !sending
            && !stopping
            && !feedback_busy
            && !self.conversation_state.can_stop()
            && has_feedback_target;
        let can_stop =
            self.selected_session.is_some() && self.conversation_state.can_stop() && !stopping;
        let attachments_ready = self.attachments.iter().all(PendingAttachment::is_ready);
        let can_send = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && attachments_ready
            && !sending
            && !stopping
            && !selected_worktree_read_only
            && !creation_view_active;
        let kernel_failed = matches!(self.kernel_status, KernelStatus::Error(_));

        let (dot_color, status_text) = match &self.kernel_status {
            KernelStatus::Starting => (palette.brand, "正在连接 Rust 内核…".to_owned()),
            KernelStatus::Error(reason) => (palette.error, format!("内核未连接：{reason}")),
            KernelStatus::Ready => {
                if draft_mode {
                    (palette.brand, "新任务 · 草稿".to_owned())
                } else if self.selected_session.is_some() {
                    let color = if self.conversation_state.phase == "running" {
                        palette.brand
                    } else {
                        palette.success
                    };
                    (
                        color,
                        format!("{} · GPUI 原生壳", self.conversation_state.phase_label()),
                    )
                } else {
                    (palette.success, "GPUI 原生壳 · 无会话".to_owned())
                }
            }
        };
        let kernel_footer = match &self.kernel_status {
            KernelStatus::Starting => "Rust 内核 · 连接中",
            KernelStatus::Ready => "Rust 内核 · 已连接",
            KernelStatus::Error(_) => "Rust 内核 · 未连接",
        };
        let workspace_name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("本地工作区")
            .to_owned();

        let config_controls_enabled = self.selected_session.is_some()
            && !draft_mode
            && !self.config_busy
            && !sending
            && !stopping;
        let thought_controls_enabled =
            config_controls_enabled && self.conversation_state.can_switch_model_config();
        let followup_controls_enabled =
            config_controls_enabled && self.conversation_state.can_set_followup_mode();
        let model_picker_enabled = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && (draft_mode || self.conversation_state.can_switch_model_config())
            && !self.config_busy
            && !sending
            && !stopping;
        let can_compact_session =
            can_edit_session && !sending && !stopping && self.conversation_state.can_compact();
        let goal_action: Option<(&'static str, &'static str, bool)> =
            match self.conversation_state.goal_status() {
                Some("active") => Some((
                    "pause-goal",
                    "暂停目标",
                    self.conversation_state.can_pause_goal(),
                )),
                Some("paused") => Some((
                    "resume-goal",
                    "恢复目标",
                    self.conversation_state.can_resume_goal(),
                )),
                _ => None,
            };
        let model_label = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| format!("{}/{}", option.provider, option.model))
                .unwrap_or_else(|| "跟随默认模型".to_owned())
        } else {
            self.conversation_state.model_label()
        };
        let current_provider = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| option.provider.clone())
                .unwrap_or_default()
        } else {
            self.conversation_state.provider().to_owned()
        };
        let current_model = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| option.model.clone())
                .unwrap_or_default()
        } else {
            self.conversation_state.model().to_owned()
        };
        let model_picker_panel: Option<AnyElement> = if self.model_menu_open {
            let model_query = self.model_search.read(cx).value().trim().to_lowercase();
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut last_provider: Option<String> = None;
            for (index, option) in self.models.iter().enumerate() {
                if !model_query.is_empty()
                    && !option.model.to_lowercase().contains(model_query.as_str())
                    && !option
                        .provider_name
                        .to_lowercase()
                        .contains(model_query.as_str())
                    && !option
                        .provider
                        .to_lowercase()
                        .contains(model_query.as_str())
                {
                    continue;
                }
                if last_provider.as_deref() != Some(option.provider.as_str()) {
                    rows.push(
                        div()
                            .px_1()
                            .pt_1()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(option.provider_name.clone())
                            .into_any_element(),
                    );
                    last_provider = Some(option.provider.clone());
                }
                let active = option.provider == current_provider && option.model == current_model;
                let label = if active {
                    format!("✓ {}", option.model)
                } else {
                    option.model.clone()
                };
                let option_for_click = option.clone();
                let button = Button::new(format!("model-option-{index}"))
                    .compact()
                    .label(label);
                let button = if active {
                    button
                        .secondary()
                        .bg(rgb(palette.accent))
                        .text_color(rgb(palette.ink))
                } else {
                    button.ghost()
                };
                rows.push(
                    div()
                        .child(button.on_click(cx.listener(move |this, _, _, cx| {
                            this.select_model(option_for_click.clone(), cx);
                        })))
                        .into_any_element(),
                );
            }
            if rows.is_empty() {
                rows.push(
                    div()
                        .px_1()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if self.models.is_empty() {
                            "未找到已配置的模型（provider_config.json）"
                        } else {
                            "没有匹配的模型。"
                        })
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.model_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(30.)),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("model-picker-list")
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(rows),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let attachment_chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                let remove_id = format!("remove-attachment-{index}");
                let retry_id = format!("retry-attachment-{index}");
                let attachment_id = attachment.id.clone();
                let (status_label, status_color) = match attachment.status {
                    AttachmentStatus::Ready => ("就绪".to_owned(), palette.ink_subtle),
                    AttachmentStatus::Queued => ("排队上传".to_owned(), palette.ink_subtle),
                    AttachmentStatus::Uploading => {
                        (format!("上传中 {}%", attachment.progress), palette.brand)
                    }
                    AttachmentStatus::Committing => {
                        (format!("提交中 {}%", attachment.progress), palette.brand)
                    }
                    AttachmentStatus::Failed => (
                        match &attachment.error {
                            Some(error) => format!("失败：{}", truncate_chars(error, 48)),
                            None => "失败".to_owned(),
                        },
                        palette.error,
                    ),
                };
                let border_color = match attachment.status {
                    AttachmentStatus::Failed => palette.error,
                    AttachmentStatus::Uploading | AttachmentStatus::Committing => palette.brand,
                    AttachmentStatus::Ready | AttachmentStatus::Queued => palette.border,
                };
                let in_progress = matches!(
                    attachment.status,
                    AttachmentStatus::Uploading | AttachmentStatus::Committing
                );
                let progress_width = (140.0 * attachment.progress as f32 / 100.0).max(0.0);
                let can_retry = attachment.status == AttachmentStatus::Failed
                    && attachment.retryable
                    && attachment.inline_bytes.is_some();
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(border_color))
                    .bg(rgb(palette.accent))
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .max_w(px(260.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(ui_px(11.))
                                    .child(attachment.display_label()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(status_color))
                                    .child(status_label),
                            )
                            .when(in_progress, |this| {
                                this.child(
                                    div()
                                        .w(px(140.))
                                        .h(px(3.))
                                        .rounded(px(2.))
                                        .bg(rgb(palette.border))
                                        .child(
                                            div()
                                                .w(px(progress_width))
                                                .h_full()
                                                .rounded(px(2.))
                                                .bg(rgb(palette.primary)),
                                        ),
                                )
                            }),
                    )
                    .when(can_retry, |this| {
                        this.child(
                            Button::new(retry_id)
                                .ghost()
                                .compact()
                                .label("重试")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.retry_attachment(attachment_id.clone(), cx);
                                })),
                        )
                    })
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .compact()
                            .label("×")
                            .tooltip("移除附件并取消在途上传")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_attachment(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let additional_directory_chips: Vec<AnyElement> = self
            .additional_directories
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let remove_id = format!("remove-additional-dir-{index}");
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| path.display().to_string());
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .max_w(px(260.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(11.))
                            .child(format!("目录 · {label}")),
                    )
                    .child(
                        Button::new(remove_id)
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if index < this.additional_directories.len() {
                                    this.additional_directories.remove(index);
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let quote_chips: Vec<AnyElement> = self
            .pending_quotes
            .iter()
            .enumerate()
            .map(|(index, quote)| {
                let active = self.quote_comment_index == Some(index);
                let comment = if quote.comment.is_empty() {
                    String::new()
                } else {
                    format!(" · 批注：{}", truncate_chars(&quote.comment, 32))
                };
                h_flex()
                    .gap_1()
                    .items_center()
                    .px_2()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .max_w(px(360.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(11.))
                            .child(format!("“{}”{comment}", quote.preview())),
                    )
                    .child(
                        Button::new(format!("quote-comment-{index}"))
                            .ghost()
                            .compact()
                            .label(if active { "批注中" } else { "批注" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_quote_comment(index, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("remove-quote-{index}"))
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_pending_quote(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let quote_comment_editor: Option<AnyElement> = if self.quote_comment_index.is_some() {
            Some(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("引用批注（可选）"),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.quote_comment_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(44.)),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let thought_levels = self.conversation_state.thought_levels();
        let current_thought = self.conversation_state.thought().to_owned();
        let current_mode = self.conversation_state.collaboration_mode();
        let current_followup = self.conversation_state.followup_mode().to_owned();
        let usage_label = self.conversation_state.context_usage_label();
        let goal_label = self.conversation_state.goal_label();
        let plan_label = self.conversation_state.plan_progress_label();
        let goal_panel: Option<AnyElement> = self.conversation_state.goal_summary().map(|goal| {
            let mut meta = format!("目标 · {}", goal.status_label);
            if goal.iteration > 0 {
                meta.push_str(&format!(" · 第 {} 轮", goal.iteration));
            }
            if goal.time_used_seconds > 0 {
                meta.push_str(&format!(
                    " · 用时 {}",
                    format_elapsed(goal.time_used_seconds)
                ));
            }
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(meta),
                )
                .child(div().text_size(ui_px(12.)).child(goal.objective))
                .into_any_element()
        });
        let plan_items = self.conversation_state.plan_items();
        let plan_panel: Option<AnyElement> = if plan_items.is_empty() {
            None
        } else {
            let completed = plan_items
                .iter()
                .filter(|item| item.status == "completed")
                .count();
            let rows: Vec<AnyElement> = plan_items
                .iter()
                .map(|item| {
                    let color = match item.status.as_str() {
                        "completed" => palette.success,
                        "inProgress" => palette.brand,
                        _ => palette.ink_subtle,
                    };
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(
                            div()
                                .w(px(44.))
                                .flex_shrink_0()
                                .text_size(ui_px(11.))
                                .text_color(rgb(color))
                                .child(item.status_label().to_owned()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_px(12.))
                                .child(item.content.clone()),
                        )
                        .into_any_element()
                })
                .collect();
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("计划 · {completed}/{}", plan_items.len())),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };
        let queued_items = self.conversation_state.queued_items();
        let auto_drain = self.conversation_state.auto_drain_enabled();
        let queue_panel: Option<AnyElement> = if queued_items.is_empty() {
            None
        } else {
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, (queue_item_id, text)) in queued_items.iter().enumerate() {
                let send_id = queue_item_id.clone();
                let delete_id = queue_item_id.clone();
                let edit_id = queue_item_id.clone();
                let up_id = queue_item_id.clone();
                let up_before = if index > 0 {
                    Some(queued_items[index - 1].0.clone())
                } else {
                    None
                };
                let down_id = queue_item_id.clone();
                let down_before = if index + 2 < queued_items.len() {
                    Some(queued_items[index + 2].0.clone())
                } else {
                    None
                };
                let can_move_up = index > 0;
                let can_move_down = index + 1 < queued_items.len();
                let lock = self.conversation_state.queue_item_edit_lock(queue_item_id);
                let locked_by_self = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id == self.editor_id)
                    || (lock.is_none()
                        && self.editing_queue_item.as_deref() == Some(queue_item_id.as_str()));
                let locked_by_other = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id != self.editor_id);
                let locked = locked_by_self || locked_by_other;
                let lock_suffix = if locked_by_self {
                    " · 编辑中".to_owned()
                } else if let Some(lock) = &lock {
                    format!(" · {}编辑中", lock.origin_label())
                } else {
                    String::new()
                };
                let release_id = queue_item_id.clone();
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(12.))
                                .child(format!("{}. {text}{lock_suffix}", index + 1)),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(
                                    Button::new(format!("queue-edit-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("编辑")
                                        .disabled(self.config_busy || locked_by_other)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.begin_edit_queue_item(edit_id.clone(), window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-up-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("上移")
                                        .disabled(self.config_busy || !can_move_up || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reorder_queue_item(
                                                up_id.clone(),
                                                up_before.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-down-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("下移")
                                        .disabled(self.config_busy || !can_move_down || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.reorder_queue_item(
                                                down_id.clone(),
                                                down_before.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-send-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("立即发送")
                                        .disabled(self.config_busy || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send_queued_now(send_id.clone(), cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-delete-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("删除")
                                        .disabled(self.config_busy || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.delete_queue_item(delete_id.clone(), cx);
                                        })),
                                )
                                .when(locked_by_other, |this| {
                                    this.child(
                                        Button::new(format!("queue-release-lock-{index}"))
                                            .ghost()
                                            .compact()
                                            .label("释放锁")
                                            .disabled(self.config_busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.release_queue_item_edit_lock(
                                                    release_id.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            let header = if auto_drain {
                format!("发送队列 · {}", queued_items.len())
            } else {
                format!("发送队列 · {} · 自动发送已暂停", queued_items.len())
            };
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(header),
                            )
                            .child(
                                Button::new("queue-toggle-drain")
                                    .ghost()
                                    .compact()
                                    .label(if auto_drain {
                                        "暂停自动发送"
                                    } else {
                                        "恢复自动发送"
                                    })
                                    .disabled(self.config_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_auto_drain(!auto_drain, cx);
                                    })),
                            ),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };
        let background_works = self.conversation_state.background_works();
        let background_panel: Option<AnyElement> = if background_works.is_empty() {
            None
        } else {
            let busy = self.config_busy;
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, work) in background_works.iter().enumerate() {
                let work_id = work.work_id.clone();
                let title = if work.title.is_empty() {
                    work.kind_label().to_owned()
                } else {
                    format!("{} · {}", work.kind_label(), work.title)
                };
                let status_color = match work.status.as_str() {
                    "running" => palette.brand,
                    "failed" => palette.error,
                    _ => palette.ink_subtle,
                };
                let status_text = if work.stalled {
                    format!("{} · 无进展", work.status_label())
                } else {
                    work.status_label().to_owned()
                };
                let showing_output = self.background_output_work_id.as_deref()
                    == Some(work.work_id.as_str())
                    && self.background_output.is_some();
                let output_work_id = work.work_id.clone();
                let row = h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(12.))
                            .child(format!("{}. {title}", index + 1)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(status_color))
                                    .child(status_text),
                            )
                            .when(work.kind == "bash", |this| {
                                this.child(
                                    Button::new(format!("background-output-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if showing_output {
                                            "收起输出"
                                        } else {
                                            "输出"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_background_output(output_work_id.clone(), cx);
                                        })),
                                )
                            })
                            .when(work.cancellable, |this| {
                                this.child(
                                    Button::new(format!("background-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.cancel_background_work(work_id.clone(), cx);
                                        })),
                                )
                            }),
                    )
                    .into_any_element();
                rows.push(row);
            }
            let mut output_rows: Vec<AnyElement> = Vec::new();
            if self.background_output_work_id.is_some() {
                if self.background_output_loading {
                    output_rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取后台输出…")
                            .into_any_element(),
                    );
                }
                if let Some(error) = self.background_output_error.clone() {
                    output_rows.push(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(view) = &self.background_output {
                    if let Some(message) = view.message() {
                        output_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(message)
                                .into_any_element(),
                        );
                    } else {
                        let mut heading = "后台输出".to_owned();
                        if let Some(status) = view.status_label() {
                            heading = format!("{heading} · {status}");
                        }
                        if view.truncated {
                            heading = format!("{heading} · 仅显示尾部");
                        }
                        output_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(heading)
                                .into_any_element(),
                        );
                        let output_text = if view.output.trim().is_empty() {
                            "（暂无输出）".to_owned()
                        } else {
                            view.output.clone()
                        };
                        output_rows.push(
                            div()
                                .id("background-output-scroll")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded(px(6.))
                                .bg(rgb(palette.sidebar))
                                .child(div().text_size(ui_px(11.)).child(output_text))
                                .into_any_element(),
                        );
                        if let Some(path) = &view.output_path {
                            output_rows.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("输出文件：{path}"))
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("后台任务 · {}", background_works.len())),
                    )
                    .children(rows)
                    .children(output_rows)
                    .into_any_element(),
            )
        };
        let conversation_error = self.conversation_state.last_error();
        let api_retry_label = self.conversation_state.api_retry_label();
        let mut status_banners: Vec<AnyElement> = Vec::new();
        if selected_worktree_read_only {
            status_banners.push(
                div()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child("此任务所在的 worktree 已被删除，任务只读。")
                    .into_any_element(),
            );
        }
        if let Some((message, code)) = conversation_error {
            let text = if code.is_empty() {
                format!("会话错误：{message}")
            } else {
                format!("会话错误：{message}（{code}）")
            };
            status_banners.push(
                div()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(text)
                    .into_any_element(),
            );
        }
        if let Some(label) = api_retry_label {
            status_banners.push(
                div()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(label)
                    .into_any_element(),
            );
        }
        if let Some(admission) =
            parse_workspace_hook_admission(&self.conversation_state.workspace_hook_admission)
            && let Some(session_id) = self.selected_session.as_deref()
        {
            let dismiss_key = admission.dismiss_key(session_id);
            if !self.hook_banner_dismissed.contains(&dismiss_key) {
                let pending_count = admission.pending_count;
                let dismiss_key_for_click = dismiss_key.clone();
                status_banners.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(format!(
                                    "当前工作区有 {pending_count} 个工作区 Hook 待审核；信任后才会执行。"
                                )),
                        )
                        .child(
                            Button::new("hook-admission-review")
                                .secondary()
                                .compact()
                                .label("审核")
                                .disabled(self.hook_review_busy || self.draft_mode)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_workspace_hook_review(cx);
                                })),
                        )
                        .child(
                            Button::new("hook-admission-dismiss")
                                .ghost()
                                .compact()
                                .label("忽略")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hook_banner_dismissed
                                        .insert(dismiss_key_for_click.clone());
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        if let Some(expected_ids) = self.held_queue_confirm.clone() {
            let count = expected_ids.len();
            let keep_ids = expected_ids.clone();
            let clear_ids = expected_ids;
            let keep_delivery = self.held_queue_confirm_delivery.clone();
            let clear_delivery = self.held_queue_confirm_delivery.clone();
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(format!(
                                "当前队列有 {count} 条待发送消息；新消息要如何处理？"
                            )),
                    )
                    .child(
                        Button::new("held-queue-keep")
                            .secondary()
                            .compact()
                            .label("保留队列并发送")
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                this.submit_message(
                                    Some("keepQueueAndSend".to_owned()),
                                    Some(keep_ids.clone()),
                                    keep_delivery.as_deref(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-clear")
                            .secondary()
                            .compact()
                            .label("清空队列并发送")
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                this.submit_message(
                                    Some("clearQueueAndSend".to_owned()),
                                    Some(clear_ids.clone()),
                                    clear_delivery.as_deref(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-cancel")
                            .ghost()
                            .compact()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(shared) = self.conversation_state.shared_context_import.clone()
            && shared.status != "discarded"
        {
            let pending = shared.is_pending();
            let mut banner_children: Vec<AnyElement> = vec![
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .font_bold()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(format!("共享会话：{}", shared.title)),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if pending {
                                format!(
                                    "状态：{} · 下一条消息将附加该共享上下文",
                                    shared.status_label()
                                )
                            } else {
                                format!("状态：{}", shared.status_label())
                            }),
                    )
                    .into_any_element(),
            ];
            if let Some(error) = self.shared_context_error.clone() {
                banner_children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if pending {
                banner_children.push(
                    Button::new("shared-context-discard")
                        .ghost()
                        .compact()
                        .label(if self.shared_context_busy {
                            "忽略中…"
                        } else {
                            "忽略"
                        })
                        .disabled(self.shared_context_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.discard_pending_shared_context(cx);
                        }))
                        .into_any_element(),
                );
            }
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .children(banner_children)
                    .into_any_element(),
            );
        }
        let settings_panel: Option<AnyElement> = if self.settings_menu_open {
            Some(self.render_settings_panel(palette, window, cx))
        } else {
            None
        };
        let resources_panel: Option<AnyElement> = if self.resource_panel_open {
            let loading = self.resource_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.resource_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("MCP 服务器 · {}", self.resources.mcp_servers.len()))
                    .into_any_element(),
            );
            if self.resources.mcp_servers.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区尚未发现 MCP 服务器。")
                        .into_any_element(),
                );
            }
            for server in &self.resources.mcp_servers {
                let status_color = match server.status.as_str() {
                    "connected" => palette.success,
                    "failed" | "needs_auth" | "needsAuth" => palette.error,
                    _ => palette.ink_subtle,
                };
                let transport = if server.transport.is_empty() {
                    "未知传输"
                } else {
                    server.transport.as_str()
                };
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(server.name.clone()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(status_color))
                                    .child(server.status_label().to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("{transport} · {} 个工具", server.tool_count)),
                    );
                if let Some(error) = &server.error {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error.clone()),
                    );
                }
                if let Some(kind) = &server.failure_kind {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("失败类型：{kind}")),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!(
                        "插件 · {} / {}",
                        self.resources.enabled_plugin_count(),
                        self.resources.plugins.len()
                    ))
                    .into_any_element(),
            );
            if self.resources.plugins.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区没有发现插件。")
                        .into_any_element(),
                );
            }
            for plugin in &self.resources.plugins {
                let mut meta = vec![plugin.plugin_id.clone()];
                if !plugin.category.is_empty() {
                    meta.push(plugin.category.clone());
                }
                meta.push(format!("技能 {}", plugin.skill_names.len()));
                meta.push(format!("MCP {}", plugin.mcp_servers.len()));
                meta.push(format!("子代理 {}", plugin.subagent_names.len()));
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(plugin.title().to_owned()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(if plugin.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if plugin.enabled {
                                        "已启用"
                                    } else {
                                        "已停用"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !plugin.description.is_empty() {
                    row = row.child(
                        div()
                            .text_size(ui_px(12.))
                            .child(plugin.description.clone()),
                    );
                }
                if plugin.conflicting {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child("存在同名插件冲突"),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!(
                        "技能 · {} / {}",
                        self.resources.enabled_skill_count(),
                        self.resources.skills.len()
                    ))
                    .into_any_element(),
            );
            if self.resources.skills.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前工作区没有发现技能。")
                        .into_any_element(),
                );
            }
            for skill in &self.resources.skills {
                let mut meta = vec![skill.scope_label().to_owned()];
                if let Some(plugin) = &skill.plugin_name {
                    meta.push(format!("来自插件 {plugin}"));
                }
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().font_bold().child(skill.name.clone()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(if skill.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if skill.enabled {
                                        "已启用"
                                    } else {
                                        "已停用"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !skill.description.is_empty() {
                    row = row.child(div().text_size(ui_px(12.)).child(skill.description.clone()));
                }
                sections.push(row.into_any_element());
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("插件与 MCP"))
                            .child(div().flex_1())
                            .child(
                                Button::new("resource-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading {
                                        "读取中…"
                                    } else {
                                        "刷新状态"
                                    })
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-connect-mcp")
                                    .secondary()
                                    .compact()
                                    .label("连接 MCP")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resource_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("resource-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let usage_panel: Option<AnyElement> = if self.usage_panel_open {
            let loading = self.usage_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.usage_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取用量…")
                        .into_any_element(),
                );
            }
            if let Some(view) = &self.usage_view {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(view.heading.clone())
                        .into_any_element(),
                );
                let metrics: Vec<AnyElement> = view
                    .metrics
                    .iter()
                    .map(|(label, value)| {
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(
                                div()
                                    .w(px(150.))
                                    .flex_shrink_0()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label.clone()),
                            )
                            .child(div().text_size(ui_px(12.)).child(value.clone()))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(metrics)
                        .into_any_element(),
                );
                if !view.models.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child("模型")
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .models
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
                if !view.tools.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child("工具")
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .tools
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("用量"))
                            .child(div().flex_1())
                            .child(
                                Button::new("usage-cycle-range")
                                    .secondary()
                                    .compact()
                                    .label(format!("范围：{}", self.usage_range.label()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_usage_range(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_usage(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("usage-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let provider_panel: Option<AnyElement> = if self.provider_panel_open {
            let loading = self.provider_loading;
            let mutating = self.provider_mutating;
            let busy = loading || mutating;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.provider_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.provider_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("已配置 Provider · {}", self.providers.len()))
                    .into_any_element(),
            );
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取 Provider 列表…")
                        .into_any_element(),
                );
            }
            if self.providers.is_empty() && !loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未配置 Provider，可从下方内置模板添加。")
                        .into_any_element(),
                );
            }
            for provider in &self.providers {
                let use_id = provider.id.clone();
                let key_id = provider.id.clone();
                let remove_id = provider.id.clone();
                let test_id = provider.id.clone();
                let test_model = provider.models.first().cloned();
                let can_test = test_model.is_some();
                let testing = self.provider_testing.as_deref() == Some(provider.id.as_str());
                let confirming =
                    self.provider_confirm_remove.as_deref() == Some(provider.id.as_str());
                let title = if provider.name.is_empty() {
                    provider.id.clone()
                } else {
                    provider.name.clone()
                };
                let meta = format!(
                    "{} · {} · {}",
                    if provider.enabled {
                        "已启用"
                    } else {
                        "已停用"
                    },
                    provider.key_label(),
                    provider.protocol_label()
                );
                let models_preview = if provider.models.is_empty() {
                    "未配置模型".to_owned()
                } else {
                    let joined = provider
                        .models
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    if provider.models.len() > 3 {
                        format!("{joined} 等 {} 个模型", provider.models.len())
                    } else {
                        joined
                    }
                };
                let mut row = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_start()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(title))
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {}",
                                                provider.id, provider.base_url
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(meta),
                                    )
                                    .when(provider.personal && !provider.account, |this| {
                                        this.child(
                                            Button::new(format!("provider-use-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label("设为默认")
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_default_provider(use_id.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-test-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if testing { "测试中…" } else { "测试" })
                                                .tooltip("向该 Provider 的首个模型发送一次 1 token 探测请求")
                                                .disabled(busy || testing || !can_test)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(model_id) = test_model.clone() {
                                                        this.test_provider_connectivity(
                                                            test_id.clone(),
                                                            model_id,
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-key-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label("更新密钥")
                                                .disabled(busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.update_provider_key(
                                                            key_id.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(format!("provider-remove-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if confirming {
                                                    "确认删除"
                                                } else {
                                                    "删除"
                                                })
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.request_remove_provider(
                                                        remove_id.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(models_preview),
                    );
                if let Some(template) = &provider.template {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("模板：{template}")),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("API Key（仅经 stdin 传给 provider CLI，不进入命令行参数）")
                    .into_any_element(),
            );
            sections.push(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py_1()
                    .child(
                        Input::new(&self.provider_key_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(34.)),
                    )
                    .into_any_element(),
            );
            let selected_template = self.provider_template_selected.as_deref().and_then(|id| {
                self.provider_templates
                    .iter()
                    .find(|template| template.id == id)
            });
            if let Some(template) = selected_template {
                let mut info = format!(
                    "{} · {} · {} 个模型",
                    template.id,
                    template.protocol_label(),
                    template.models.len()
                );
                if let Some(url) = &template.api_key_url {
                    info.push_str(&format!(" · 密钥页：{url}"));
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .font_bold()
                                        .child(format!("已选模板：{}", template.name)),
                                )
                                .child(
                                    Button::new("provider-add-template")
                                        .primary()
                                        .compact()
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .label(if mutating {
                                            "处理中…"
                                        } else {
                                            "添加所选模板"
                                        })
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_selected_provider(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink))
                                .child(info),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink))
                                .child(format!("默认地址：{}", template.base_url)),
                        )
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("内置模板 · {}", self.provider_templates.len()))
                    .into_any_element(),
            );
            for template in &self.provider_templates {
                let select_id = template.id.clone();
                let selected_here =
                    self.provider_template_selected.as_deref() == Some(template.id.as_str());
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            v_flex()
                                .gap_0()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .child(format!("{} · {}", template.name, template.id)),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {} 个模型",
                                            template.protocol_label(),
                                            template.models.len()
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("provider-template-{}", template.id))
                                .ghost()
                                .compact()
                                .label(if selected_here { "已选" } else { "选择" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_provider_template(select_id.clone(), cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("Provider"))
                            .child(div().flex_1())
                            .child(
                                Button::new("provider-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading { "读取中…" } else { "刷新" })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_providers(cx);
                                    })),
                            )
                            .child(
                                Button::new("provider-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.provider_panel_open = false;
                                        this.provider_confirm_remove = None;
                                        this.provider_key_input.update(cx, |state, cx| {
                                            state.set_value("", window, cx);
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("provider-panel-scroll")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let context_breakdown = self.conversation_state.context_breakdown();
        let context_cache_hit_rate = self.conversation_state.context_cache_hit_rate();
        let context_panel: Option<AnyElement> = if self.context_panel_open {
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(label) = &usage_label {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(label.clone())
                        .into_any_element(),
                );
            } else {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话暂无上下文占用数据。")
                        .into_any_element(),
                );
            }
            for item in &context_breakdown {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .child(item.source_label().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(item.percent)),
                        )
                        .into_any_element(),
                );
            }
            if let Some(rate) = context_cache_hit_rate {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(ui_px(12.)).child("缓存命中率"))
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(rate)),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("上下文"))
                            .child(div().flex_1())
                            .child(
                                Button::new("context-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.context_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_1().children(rows))
                    .into_any_element(),
            )
        } else {
            None
        };
        let account_panel: Option<AnyElement> = if self.account_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.login_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.login_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(outcome) = &self.account_outcome {
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(13.))
                                .child(outcome.user_label.clone()),
                        )
                        .when_some(outcome.email.clone(), |this, email| {
                            this.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(email),
                            )
                        })
                        .into_any_element(),
                );
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child(outcome.membership_label())
                        .into_any_element(),
                );
                if let Some(expiry) = outcome.expiry_label() {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(expiry)
                            .into_any_element(),
                    );
                }
                for warning in &outcome.warnings {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(format!("提示：{warning}"))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(rows)
                        .into_any_element(),
                );
            } else if self.account_credentials_present {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(
                            "本机检测到已保存的 NIBI 账号凭据（加密）。点击「登录 NIBI 账号」可刷新账号资料与会员状态。",
                        )
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未登录 NIBI 账号。")
                        .into_any_element(),
                );
            }
            if self.login_pending {
                if let Some((url, code)) = &self.login_code {
                    let url_for_open = url.clone();
                    let url_for_copy = url.clone();
                    let code_for_copy = code.clone();
                    let mut rows: Vec<AnyElement> = Vec::new();
                    rows.push(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child("设备码登录")
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("在浏览器中打开以下链接，并输入设备码：")
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .bg(rgb(palette.sidebar))
                                    .font_bold()
                                    .child(code.clone()),
                            )
                            .child(
                                Button::new("login-copy-code")
                                    .ghost()
                                    .compact()
                                    .label("复制设备码")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_for_copy.clone(),
                                        ));
                                        this.login_notice = Some("已复制设备码。".to_owned());
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(url.clone())
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("login-open-browser")
                                    .secondary()
                                    .compact()
                                    .label("打开浏览器")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Err(error) = account::open_url(&url_for_open) {
                                            this.login_error = Some(error);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("login-copy-url")
                                    .ghost()
                                    .compact()
                                    .label("复制链接")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_for_copy.clone(),
                                        ));
                                        this.login_notice = Some("已复制登录链接。".to_owned());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("login-cancel")
                                    .ghost()
                                    .compact()
                                    .label("取消登录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在请求设备码…"),
                            )
                            .child(
                                Button::new("login-cancel-pending")
                                    .ghost()
                                    .compact()
                                    .label("取消登录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            } else {
                let signed_in = self.account_outcome.is_some();
                let credentials_present = self.account_credentials_present;
                let logging_out = self.logging_out;
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("login-start")
                                .secondary()
                                .compact()
                                .label(if signed_in {
                                    "重新登录"
                                } else {
                                    "登录 NIBI 账号"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_nibi_login(cx);
                                })),
                        )
                        .when(signed_in || credentials_present, |this| {
                            this.child(
                                Button::new("logout-nibi")
                                    .ghost()
                                    .compact()
                                    .label(if logging_out {
                                        "退出中…"
                                    } else {
                                        "退出登录"
                                    })
                                    .disabled(logging_out)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.logout_nibi(cx);
                                    })),
                            )
                        })
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("NIBI 账号"))
                            .child(div().flex_1())
                            .child(
                                Button::new("account-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.account_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_2().children(sections))
                    .into_any_element(),
            )
        } else {
            None
        };
        let subagent_panel: Option<AnyElement> = if self.subagent_panel_open {
            let loading = self.subagent_loading;
            let loading_more = self.subagent_loading_more;
            let now = now_millis();
            let directory = self.subagent_directory.clone();
            let mut sections: Vec<AnyElement> = Vec::new();
            if self.subagent_return_session.is_some() {
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("subagent-return")
                                .secondary()
                                .compact()
                                .label("返回上一个会话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.return_from_subagent(cx);
                                })),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("当前查看的是子代理会话"),
                        )
                        .into_any_element(),
                );
            }
            if let Some(error) = self.subagent_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.draft_mode || self.selected_session.is_none() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("请先打开一个会话查看子代理。")
                        .into_any_element(),
                );
            } else if loading
                && directory.running.is_empty()
                && directory.ended.is_empty()
                && directory.ended_total == 0
            {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取子代理…")
                        .into_any_element(),
                );
            } else if directory.running.is_empty()
                && directory.ended.is_empty()
                && directory.ended_total == 0
            {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有子代理。")
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("运行中 · {}", directory.running.len()))
                        .into_any_element(),
                );
                if directory.running.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("没有运行中的子代理。")
                            .into_any_element(),
                    );
                } else {
                    for entry in &directory.running {
                        let title = entry.display_title().to_owned();
                        let kind = match (
                            entry.subagent_type.trim().is_empty(),
                            entry.agent_id.trim().is_empty(),
                        ) {
                            (false, false) => {
                                format!("{} · {}", entry.subagent_type, entry.agent_id)
                            }
                            (false, true) => entry.subagent_type.clone(),
                            (true, false) => entry.agent_id.clone(),
                            (true, true) => String::new(),
                        };
                        let status_color = match entry.status.as_str() {
                            "running" | "waiting" => palette.brand,
                            "failed" => palette.error,
                            "success" => palette.success,
                            _ => palette.ink_subtle,
                        };
                        let child_id = entry.child_session_id.clone();
                        let mut rows: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(status_color))
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    Button::new(format!(
                                        "subagent-open-{}",
                                        entry.child_session_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("打开")
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_subagent_session(child_id.clone(), cx);
                                        },
                                    )),
                                )
                                .into_any_element(),
                        ];
                        let mut meta: Vec<String> = Vec::new();
                        if !kind.is_empty() {
                            meta.push(kind);
                        }
                        if entry.started_at > 0 {
                            meta.push(format!(
                                "开始于 {}",
                                format_relative_time(entry.started_at, now)
                            ));
                        }
                        if !meta.is_empty() {
                            rows.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(summary) = &entry.summary {
                            rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(summary.clone())
                                    .into_any_element(),
                            );
                        }
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rows)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!(
                            "已结束 · {}/{}",
                            directory.ended.len(),
                            directory.ended_total.max(directory.ended.len() as u64)
                        ))
                        .into_any_element(),
                );
                if directory.ended.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("没有已结束的子代理。")
                            .into_any_element(),
                    );
                } else {
                    for entry in &directory.ended {
                        let title = entry.display_title().to_owned();
                        let kind = match (
                            entry.subagent_type.trim().is_empty(),
                            entry.agent_id.trim().is_empty(),
                        ) {
                            (false, false) => {
                                format!("{} · {}", entry.subagent_type, entry.agent_id)
                            }
                            (false, true) => entry.subagent_type.clone(),
                            (true, false) => entry.agent_id.clone(),
                            (true, true) => String::new(),
                        };
                        let status_color = match entry.status.as_str() {
                            "success" => palette.success,
                            "failed" => palette.error,
                            "cancelled" => palette.ink_subtle,
                            _ => palette.brand,
                        };
                        let child_id = entry.child_session_id.clone();
                        let mut rows: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(status_color))
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    Button::new(format!(
                                        "subagent-open-{}",
                                        entry.child_session_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("打开")
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.open_subagent_session(child_id.clone(), cx);
                                        },
                                    )),
                                )
                                .into_any_element(),
                        ];
                        let mut meta: Vec<String> = Vec::new();
                        if !kind.is_empty() {
                            meta.push(kind);
                        }
                        if let Some(ended_at) = entry.ended_at {
                            meta.push(format!("结束于 {}", format_relative_time(ended_at, now)));
                        }
                        if !meta.is_empty() {
                            rows.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(summary) = &entry.summary {
                            rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(summary.clone())
                                    .into_any_element(),
                            );
                        }
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rows)
                                .into_any_element(),
                        );
                    }
                }
                if directory.next_cursor.is_some() {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("subagent-load-more")
                                    .secondary()
                                    .compact()
                                    .label(if loading_more {
                                        "加载中…"
                                    } else {
                                        "加载更多已结束"
                                    })
                                    .disabled(loading || loading_more)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_more_subagents(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("子代理"))
                            .child(div().flex_1())
                            .child(
                                Button::new("subagent-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_subagents(cx);
                                    })),
                            )
                            .child(
                                Button::new("subagent-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.subagent_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("subagent-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let attachment_panel: Option<AnyElement> = if self.attachment_panel_open {
            let attachments = self.conversation_state.user_attachments();
            let selected = self.attachment_selected;
            let mut rows: Vec<AnyElement> = Vec::new();
            if attachments.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有用户附件。")
                        .into_any_element(),
                );
            } else {
                for attachment in &attachments {
                    let key = attachment.key();
                    let is_selected = selected == Some(key);
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if is_selected {
                                palette.primary
                            } else {
                                palette.border
                            }))
                            .when(is_selected, |this| this.bg(rgb(palette.accent)))
                            .child(
                                Icon::new(IconName::FileText)
                                    .size_4()
                                    .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(ui_px(12.))
                                            .font_bold()
                                            .child(attachment.file_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(attachment.meta_label()),
                                    ),
                            )
                            .child(
                                Button::new(format!(
                                    "attachment-select-{}-{}",
                                    attachment.row_id, attachment.index
                                ))
                                .ghost()
                                .compact()
                                .label(if is_selected { "已选" } else { "预览" })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.select_attachment(key, cx);
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                }
            }
            let mut preview_sections: Vec<AnyElement> = Vec::new();
            if self.attachment_loading {
                preview_sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取附件…")
                        .into_any_element(),
                );
            }
            if let Some(error) = self.attachment_error.clone() {
                preview_sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.attachment_preview.clone() {
                if let Some(caption) = preview.caption() {
                    preview_sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                if let Some(body) = render_attachment_preview_body(
                    &preview,
                    "attachment-text-preview",
                    260.,
                    &palette,
                ) {
                    preview_sections.push(body);
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("附件 · {}", attachments.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("attachment-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.attachment_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("attachment-panel-scroll")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(!preview_sections.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .gap_2()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .children(preview_sections),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        let debug_panel: Option<AnyElement> = if self.debug_panel_open {
            let snapshot = &self.debug_snapshot;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.debug_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.debug_loading
                && snapshot.rounds.is_empty()
                && snapshot.network_entries.is_empty()
                && self.debug_error.is_none()
            {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取会话诊断…")
                        .into_any_element(),
                );
            }
            let cache = snapshot.cache.as_ref();
            let metrics = [
                (
                    "请求轮次",
                    cache
                        .map(|cache| cache.request_count.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "平均缓存命中",
                    cache
                        .and_then(|cache| cache.hit_rate)
                        .map(format_rate)
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "输入 Token",
                    cache
                        .map(|cache| compact_tokens(cache.total_input_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    "缓存读取 Token",
                    cache
                        .map(|cache| compact_tokens(cache.total_cache_read_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
            ];
            sections.push(
                h_flex()
                    .gap_4()
                    .children(metrics.into_iter().map(|(label, value)| {
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label),
                            )
                            .child(div().text_size(ui_px(12.)).font_bold().child(value))
                            .into_any_element()
                    }))
                    .into_any_element(),
            );
            let lifecycle_label = self
                .session_lifecycle
                .as_ref()
                .map(LifecycleSnapshot::label)
                .unwrap_or_else(|| "未收到生命周期通知".to_owned());
            sections.push(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child("会话生命周期"),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(lifecycle_label),
                            )
                            .child(
                                Button::new("session-lifecycle-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.session_lifecycle_loading {
                                        "读取中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.session_lifecycle_loading || self.draft_mode)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_session_lifecycle(cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("遥测通知 · {}", self.telemetry_notices.len()))
                    .into_any_element(),
            );
            if self.telemetry_notices.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无遥测通知。")
                        .into_any_element(),
                );
            } else {
                let notice_rows: Vec<AnyElement> = self
                    .telemetry_notices
                    .iter()
                    .rev()
                    .take(8)
                    .map(|notice| {
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{} · {} · {}",
                                notice.badge(),
                                notice.summary,
                                format_relative_time(notice.received_at, now)
                            ))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(notice_rows)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("轮次 · {}", snapshot.rounds.len()))
                    .into_any_element(),
            );
            if snapshot.rounds.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无轮次记录。")
                        .into_any_element(),
                );
            } else {
                let round_rows: Vec<AnyElement> = snapshot
                    .rounds
                    .iter()
                    .rev()
                    .map(|round| {
                        let usage = &round.usage;
                        let mut parts = vec![
                            format!(
                                "输入 {}",
                                usage
                                    .input_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                            format!(
                                "输出 {}",
                                usage
                                    .output_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                            format!(
                                "总 {}",
                                usage
                                    .total_tokens
                                    .map(compact_tokens)
                                    .unwrap_or_else(|| "-".to_owned())
                            ),
                        ];
                        if let Some(reasoning) = usage.reasoning_tokens {
                            parts.push(format!("思考 {}", compact_tokens(reasoning)));
                        }
                        if let Some(cached) = usage.cached_input_tokens {
                            parts.push(format!("缓存读 {}", compact_tokens(cached)));
                        }
                        if let Some(write) = usage.cached_write_input_tokens {
                            parts.push(format!("缓存写 {}", compact_tokens(write)));
                        }
                        if let Some(rate) = round.hit_rate {
                            parts.push(format!("命中 {}", format_rate(rate)));
                        }
                        if let Some(tps) = round.tokens_per_second {
                            parts.push(format!("{tps:.1} t/s"));
                        }
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("#{}  {}", round.request_index, parts.join(" · ")))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(round_rows)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("网络事件 · {}", snapshot.network_entries.len()))
                    .into_any_element(),
            );
            if snapshot.network_entries.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无模型请求事件。")
                        .into_any_element(),
                );
            } else {
                let cards: Vec<AnyElement> = snapshot
                    .network_entries
                    .iter()
                    .rev()
                    .map(|entry| {
                        let mut detail = Vec::new();
                        if let Some(model) = &entry.model_id {
                            detail.push(format!("模型 {model}"));
                        }
                        if let Some(provider) = entry.provider() {
                            detail.push(format!("Provider {provider}"));
                        }
                        if let Some(transport) = &entry.transport {
                            detail.push(format!("传输 {transport}"));
                        }
                        if let Some(attempt) = entry.attempt_label() {
                            detail.push(format!("尝试 {attempt}"));
                        }
                        if let Some(code) = entry.status_code {
                            detail.push(format!("HTTP {code}"));
                        }
                        if let Some(duration) = entry.duration_ms() {
                            detail.push(format!("耗时 {}", format_duration_ms(duration)));
                        }
                        if let Some(delay) = entry.delay_ms {
                            detail.push(format!("重试延迟 {}", format_duration_ms(delay)));
                        }
                        if let Some(timeout) = entry.timeout_ms {
                            detail.push(format!("超时 {}", format_duration_ms(timeout)));
                        }
                        if let Some(retryable) = entry.retryable {
                            detail.push(format!("可重试 {}", if retryable { "是" } else { "否" }));
                        }
                        if let Some(source) = &entry.query_source {
                            detail.push(format!("来源 {source}"));
                        }
                        let mut lines: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(entry.identity().to_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format_relative_time(entry.recorded_at, now)),
                                )
                                .into_any_element(),
                        ];
                        if !detail.is_empty() {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(detail.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(reason) = &entry.reason {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("原因：{reason}"))
                                    .into_any_element(),
                            );
                        }
                        if let Some(message) = &entry.message {
                            lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .child(message.clone())
                                    .into_any_element(),
                            );
                        }
                        let mut header_lines: Vec<String> = Vec::new();
                        for (key, value) in &entry.request_headers {
                            header_lines.push(format!("请求头 {key}: {value}"));
                        }
                        for (key, value) in &entry.response_headers {
                            header_lines.push(format!("响应头 {key}: {value}"));
                        }
                        if header_lines.is_empty() {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "请求头 {} · 响应头 {}",
                                        entry.request_header_count, entry.response_header_count
                                    ))
                                    .into_any_element(),
                            );
                        } else {
                            for line in header_lines {
                                lines.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(line)
                                        .into_any_element(),
                                );
                            }
                        }
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(lines)
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(cards).into_any_element());
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("MCP 子进程 · {}", self.debug_processes.len()))
                    .into_any_element(),
            );
            if self.debug_processes.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无运行中的 MCP 子进程。")
                        .into_any_element(),
                );
            } else {
                let process_cards: Vec<AnyElement> = self
                    .debug_processes
                    .iter()
                    .map(|process| {
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .child(process.server_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(process.label()),
                            )
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(process_cards).into_any_element());
            }
            let crash_dumps = crate::paths::ShellPaths::resolve()
                .map(|paths| {
                    let crash = crate::logging::resolve_crash_capture_paths(paths.config_dir());
                    crate::logging::list_archived_crash_dumps(&crash.archive_dir)
                })
                .unwrap_or_default();
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("崩溃留档 · {}", crash_dumps.len()))
                    .into_any_element(),
            );
            if crash_dumps.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无本地崩溃留档。")
                        .into_any_element(),
                );
            } else {
                for (name, bytes) in crash_dumps {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{name} · {}",
                                crate::storage_catalog::format_storage_bytes(bytes)
                            ))
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("会话诊断"))
                            .child(div().flex_1())
                            .child(
                                Button::new("debug-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.debug_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.debug_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_debug(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-model-trajectory")
                                    .ghost()
                                    .compact()
                                    .label("模型轨迹")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_model_trajectory(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-resource-manager")
                                    .ghost()
                                    .compact()
                                    .label("资源管理器")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_resource_manager(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-feedback")
                                    .ghost()
                                    .compact()
                                    .label("反馈")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_feedback_center(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-export-logs")
                                    .ghost()
                                    .compact()
                                    .label("导出日志")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_logs(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.debug_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("debug-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let storage_panel: Option<AnyElement> = if self.storage_panel_open {
            let busy = self.storage_loading || self.storage_purging;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.storage_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.storage_loading && self.storage_measure.is_none() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在测量存储占用…")
                        .into_any_element(),
                );
            }
            if let Some(result) = self.storage_result.clone() {
                let mut detail_lines = vec![format!(
                    "已释放 {} · 删除 {} 个会话 · 清理 {} 个目录",
                    result.freed_label(),
                    result.deleted.len(),
                    result.memory.len()
                )];
                if !result.kept.is_empty() {
                    detail_lines.push(format!(
                        "保留：{}",
                        result
                            .kept
                            .iter()
                            .map(|entry| format!(
                                "{}（{}）",
                                entry.session_id,
                                entry.reason_label()
                            ))
                            .collect::<Vec<_>>()
                            .join("；")
                    ));
                }
                if !result.failed.is_empty() {
                    detail_lines.push(format!(
                        "失败：{}",
                        result
                            .failed
                            .iter()
                            .map(|entry| format!("{}（{}）", entry.target_label(), entry.code))
                            .collect::<Vec<_>>()
                            .join("；")
                    ));
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .children(
                            detail_lines.into_iter().map(|line| {
                                div().text_size(ui_px(11.)).child(line).into_any_element()
                            }),
                        )
                        .into_any_element(),
                );
            }
            if let Some(measure) = self.storage_measure.as_ref() {
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("会话存储 · {}", measure.sessions.len()))
                        .into_any_element(),
                );
                if measure.sessions.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("未发现可清理的会话存储。")
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for entry in &measure.sessions {
                        let session_id = entry.session_id.clone();
                        let toggle_id = session_id.clone();
                        let title = self
                            .sessions
                            .iter()
                            .find(|session| session.id == session_id)
                            .map(|session| session.title.clone())
                            .unwrap_or_else(|| session_id.clone());
                        let running = self
                            .sessions
                            .iter()
                            .any(|session| session.id == session_id && session.is_running());
                        let selected = self.storage_selected_sessions.contains(&session_id);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-session-{session_id}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(running || busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.storage_selected_sessions.contains(&toggle_id) {
                                                this.storage_selected_sessions.remove(&toggle_id);
                                            } else {
                                                this.storage_selected_sessions
                                                    .insert(toggle_id.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    session_id,
                                                    entry.size_label()
                                                )),
                                        ),
                                )
                                .when(running, |this| {
                                    this.child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child("运行中，不可清理"),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-sessions-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("工作区记忆 · {}", measure.memory.len()))
                        .into_any_element(),
                );
                if measure.memory.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("未发现可清理的工作区记忆文件。")
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for (index, entry) in measure.memory.iter().enumerate() {
                        let path = entry.workspace_path.clone();
                        let toggle_path = path.clone();
                        let selected = self
                            .storage_selected_directories
                            .contains(&entry.workspace_path);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-dir-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this
                                                .storage_selected_directories
                                                .contains(&toggle_path)
                                            {
                                                this.storage_selected_directories
                                                    .remove(&toggle_path);
                                            } else {
                                                this.storage_selected_directories
                                                    .insert(toggle_path.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(path),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(entry.size_label()),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-directories-scroll")
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                let (_, _, selected_bytes) = self.storage_selection();
                let selected_count =
                    self.storage_selected_sessions.len() + self.storage_selected_directories.len();
                let has_selection = selected_count > 0;
                if self.storage_purging {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在清理所选数据…")
                            .into_any_element(),
                    );
                } else if self.storage_confirm {
                    sections.push(
                        v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.error))
                            .bg(rgb(palette.error_bg))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.error))
                                    .child(format!(
                                        "确认永久删除所选数据？共 {selected_count} 项、{}；此操作不可恢复。",
                                        format_attachment_bytes(selected_bytes)
                                    )),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("storage-confirm-execute")
                                            .secondary()
                                            .compact()
                                            .label("确认清理")
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.execute_storage_purge(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("storage-confirm-cancel")
                                            .ghost()
                                            .compact()
                                            .label("取消")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.storage_confirm = false;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("storage-purge-request")
                                    .secondary()
                                    .compact()
                                    .label(format!(
                                        "清理所选（{selected_count} 项 · {}）",
                                        format_attachment_bytes(selected_bytes)
                                    ))
                                    .disabled(busy || !has_selection)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.storage_selected_sessions.is_empty()
                                            && this.storage_selected_directories.is_empty()
                                        {
                                            return;
                                        }
                                        this.storage_confirm = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("运行中或被引用的会话由内核保留；清理不可恢复。"),
                            )
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(match self.storage_measure.as_ref() {
                                        Some(measure) => format!(
                                            "存储清理 · {}",
                                            format_attachment_bytes(measure.total_bytes())
                                        ),
                                        None => "存储清理".to_owned(),
                                    }),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("storage-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.storage_loading {
                                        "测量中…"
                                    } else {
                                        "重新测量"
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_storage(cx);
                                    })),
                            )
                            .child(
                                Button::new("storage-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .disabled(self.storage_purging)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.storage_panel_open = false;
                                        this.storage_confirm = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("storage-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let file_panel: Option<AnyElement> = if self.file_panel_open {
            let relative_dir = files::relative_label(&self.file_current_dir, &self.workspace);
            let can_go_up =
                files::parent_directory(&self.file_current_dir, &self.workspace).is_some();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.file_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.file_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            let file_query = self.file_search.read(cx).value().trim().to_owned();
            let mut rows: Vec<AnyElement> = Vec::new();
            if !file_query.is_empty() {
                if self.file_search_loading {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在搜索工作区文件…")
                            .into_any_element(),
                    );
                } else if let Some(results) = self.file_search_results.clone() {
                    if results.is_empty() {
                        rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("没有匹配的工作区文件。")
                                .into_any_element(),
                        );
                    }
                    for (index, entry) in results.iter().take(100).enumerate() {
                        let entry_for_click = entry.clone();
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    Icon::new(if entry.is_dir {
                                        IconName::Folder
                                    } else {
                                        IconName::File
                                    })
                                    .size_4()
                                    .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(entry.relative.clone()),
                                )
                                .child(
                                    Button::new(format!("file-search-result-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if entry.is_dir { "进入" } else { "打开" })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_workspace_search_entry(
                                                entry_for_click.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .into_any_element(),
                        );
                    }
                    if results.len() > 100 {
                        rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("… 仅显示前 100 条（共 {} 条）", results.len()))
                                .into_any_element(),
                        );
                    }
                }
            } else if self.file_entries.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前目录为空。")
                        .into_any_element(),
                );
            } else {
                for (index, entry) in self.file_entries.iter().enumerate() {
                    let path = entry.path.clone();
                    let is_selected = self
                        .file_selected
                        .as_ref()
                        .is_some_and(|(selected, _)| selected == &entry.path);
                    let is_renaming = self
                        .file_rename_path
                        .as_ref()
                        .is_some_and(|rename| rename == &entry.path);
                    let is_delete_confirm = self
                        .file_delete_confirm_path
                        .as_ref()
                        .is_some_and(|pending| pending == &entry.path);
                    let mut action_buttons: Vec<AnyElement> = Vec::new();
                    if is_renaming {
                        action_buttons.push(
                            Button::new(format!("file-rename-confirm-{index}"))
                                .primary()
                                .compact()
                                .label("确定")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_rename_file(window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-rename-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_rename_file(cx);
                                }))
                                .into_any_element(),
                        );
                    } else if is_delete_confirm {
                        let path_for_delete = path.clone();
                        action_buttons.push(
                            Button::new(format!("file-delete-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_file_entry(path_for_delete.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-delete-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.file_delete_confirm_path = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        let path_for_open = path.clone();
                        let path_for_rename = path.clone();
                        let path_for_delete = path.clone();
                        action_buttons.push(
                            Button::new(format!("file-entry-{index}"))
                                .ghost()
                                .compact()
                                .label(if entry.is_dir { "进入" } else { "预览" })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if path_for_open.is_dir() {
                                        this.enter_file_directory(path_for_open.clone(), cx);
                                    } else {
                                        this.select_file(path_for_open.clone(), window, cx);
                                    }
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-entry-rename-{index}"))
                                .ghost()
                                .compact()
                                .label("改名")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_rename_file(path_for_rename.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-entry-delete-{index}"))
                                .ghost()
                                .compact()
                                .label("删除")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_file_entry(path_for_delete.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if is_selected {
                                palette.primary
                            } else {
                                palette.border
                            }))
                            .when(is_selected, |this| this.bg(rgb(palette.accent)))
                            .child(
                                Icon::new(if entry.is_dir {
                                    IconName::Folder
                                } else {
                                    IconName::File
                                })
                                .size_4()
                                .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .when(is_renaming, |this| {
                                        this.child(
                                            div()
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .px_2()
                                                .py_1()
                                                .child(
                                                    Textarea::new(&self.file_rename_input)
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .h(px(28.)),
                                                ),
                                        )
                                    })
                                    .when(!is_renaming, |this| {
                                        this.child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(entry.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(entry.size_label()),
                                        )
                                    }),
                            )
                            .children(action_buttons)
                            .into_any_element(),
                    );
                }
            }
            sections.push(
                div()
                    .id("file-entries-scroll")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .child(v_flex().gap_2().children(rows))
                    .into_any_element(),
            );
            if let Some((path, preview)) = self.file_selected.clone() {
                let relative_path = files::relative_label(&path, &self.workspace);
                let caption = preview.preview.caption();
                let can_edit = preview.editable && !self.file_editing;
                if let Some((start, end)) = self.file_line_focus {
                    sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.brand))
                            .child(format!("行定位：第 {start}–{end} 行"))
                            .into_any_element(),
                    );
                }
                let mut preview_sections: Vec<AnyElement> = Vec::new();
                if let Some(caption) = caption {
                    preview_sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                if self.file_editing {
                    preview_sections.push(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(
                                Textarea::new(&self.file_editor)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(180.)),
                            )
                            .into_any_element(),
                    );
                    preview_sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("file-save")
                                    .secondary()
                                    .compact()
                                    .label("保存")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-cancel-edit")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_edit_file(window, cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                } else {
                    match preview.preview.clone() {
                        AttachmentPreview::Image { image, .. } => {
                            preview_sections.push(
                                img(image)
                                    .w_full()
                                    .max_h(px(260.))
                                    .rounded(px(8.))
                                    .into_any_element(),
                            );
                        }
                        AttachmentPreview::Text { text, .. }
                        | AttachmentPreview::Document { text, .. } => {
                            let lines: Vec<String> = text
                                .split('\n')
                                .map(|line| line.trim_end_matches('\r').to_owned())
                                .collect();
                            let line_count = lines.len().max(1);
                            let focus = self.file_line_focus;
                            let row_text = rgb(palette.ink);
                            let row_subtle = rgb(palette.ink_subtle);
                            let row_highlight = rgb(palette.accent);
                            let code_line_height = code_px(16.);
                            let code_line_number_size = code_px(10.);
                            let code_text_size = code_px(11.);
                            preview_sections.push(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .child(
                                        uniform_list(
                                            "file-preview-lines",
                                            line_count,
                                            move |range, _, _| {
                                                range
                                                    .map(|index| {
                                                        let line_number = index + 1;
                                                        let highlighted =
                                                            focus.is_some_and(|(start, end)| {
                                                                line_number >= start
                                                                    && line_number <= end
                                                            });
                                                        let line = lines
                                                            .get(index)
                                                            .cloned()
                                                            .unwrap_or_default();
                                                        h_flex()
                                                            .h(code_line_height)
                                                            .flex_none()
                                                            .w_full()
                                                            .gap_2()
                                                            .items_center()
                                                            .px_2()
                                                            .when(highlighted, |row| {
                                                                row.bg(row_highlight)
                                                            })
                                                            .child(
                                                                div()
                                                                    .w(px(36.))
                                                                    .flex_none()
                                                                    .text_size(
                                                                        code_line_number_size,
                                                                    )
                                                                    .text_color(row_subtle)
                                                                    .child(line_number.to_string()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .text_ellipsis()
                                                                    .text_size(code_text_size)
                                                                    .text_color(row_text)
                                                                    .child(line),
                                                            )
                                                    })
                                                    .collect::<Vec<_>>()
                                            },
                                        )
                                        .max_h(px(220.))
                                        .track_scroll(&self.file_preview_scroll),
                                    )
                                    .into_any_element(),
                            );
                        }
                        other => {
                            if let Some(body) = render_attachment_preview_body(
                                &other,
                                "file-preview-body",
                                240.,
                                &palette,
                            ) {
                                preview_sections.push(body);
                            }
                        }
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .font_bold()
                                        .text_size(ui_px(12.))
                                        .child(relative_path),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {}",
                                            preview.mime,
                                            preview.size_label()
                                        )),
                                )
                                .when(
                                    path.extension()
                                        .and_then(|extension| extension.to_str())
                                        .is_some_and(|extension| {
                                            extension.eq_ignore_ascii_case("html")
                                                || extension.eq_ignore_ascii_case("htm")
                                        }),
                                    |this| {
                                        let path_for_browser = path.clone();
                                        this.child(
                                            Button::new("file-open-in-browser")
                                                .ghost()
                                                .compact()
                                                .label(self.tr("browser.open_in_browser"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_local_html_in_browser(
                                                            &path_for_browser,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    },
                                )
                                .when(can_edit, |this| {
                                    this.child(
                                        Button::new("file-begin-edit")
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.begin_edit_file(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("file-save-as")
                                            .ghost()
                                            .compact()
                                            .label("另存为")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_file_as(window, cx);
                                            })),
                                    )
                                })
                                .when(!self.file_editing, |this| {
                                    let path_for_copy = path.clone();
                                    let path_for_open = path.clone();
                                    let path_for_reveal = path.clone();
                                    this.child(
                                        Button::new("file-copy-path")
                                            .ghost()
                                            .compact()
                                            .label("复制路径")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    path_for_copy.to_string_lossy().into_owned(),
                                                ));
                                                this.file_notice =
                                                    Some("已复制文件路径。".to_owned());
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("file-reveal-system")
                                            .ghost()
                                            .compact()
                                            .label("在文件夹显示")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Err(error) =
                                                    crate::platform::reveal_in_file_manager(
                                                        &path_for_reveal,
                                                    )
                                                {
                                                    this.file_error = Some(error);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("file-open-system")
                                            .ghost()
                                            .compact()
                                            .label("系统打开")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this;
                                                cx.open_with_system(&path_for_open);
                                            })),
                                    )
                                }),
                        )
                        .children(preview_sections)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("工作区文件 · {relative_dir}")),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("file-new")
                                    .ghost()
                                    .compact()
                                    .label("新建文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_file(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("file-go-up")
                                    .ghost()
                                    .compact()
                                    .label("上级")
                                    .disabled(!can_go_up)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_up_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-refresh")
                                    .ghost()
                                    .compact()
                                    .label("刷新")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.file_panel_open = false;
                                        this.file_editing = false;
                                        this.file_rename_path = None;
                                        this.file_delete_confirm_path = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.card))
                            .px_2()
                            .py_1()
                            .child(
                                Textarea::new(&self.file_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(30.)),
                            ),
                    )
                    .child(
                        div()
                            .id("file-panel-scroll")
                            .max_h(px(480.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let git_panel: Option<AnyElement> = if self.git_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.git_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.git_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(status) = self.git_status.clone() {
                let can_push = !status.detached
                    && status
                        .branch
                        .as_deref()
                        .is_some_and(|branch| !branch.trim().is_empty());
                let can_pull = !status.detached && status.upstream.is_some();
                let mut header_children: Vec<AnyElement> = vec![
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("Git · {}", status.branch_label()))
                        .into_any_element(),
                ];
                if let Some(sync) = status.sync_label() {
                    header_children.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(sync)
                            .into_any_element(),
                    );
                }
                header_children.push(div().flex_1().into_any_element());
                header_children.push(
                    Button::new("git-push")
                        .ghost()
                        .compact()
                        .label("推送")
                        .disabled(self.git_busy || !can_push)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_push(cx);
                        }))
                        .into_any_element(),
                );
                header_children.push(
                    Button::new("git-pull")
                        .ghost()
                        .compact()
                        .label("拉取")
                        .disabled(self.git_busy || !can_pull)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_pull(cx);
                        }))
                        .into_any_element(),
                );
                header_children.push(
                    Button::new("git-branch-toggle")
                        .ghost()
                        .compact()
                        .label(if self.git_branch_menu_open {
                            "收起分支"
                        } else {
                            "分支"
                        })
                        .disabled(self.git_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_branch_menu_open = !this.git_branch_menu_open;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .children(header_children)
                        .into_any_element(),
                );
                if self.git_branch_menu_open {
                    let mut branch_rows: Vec<AnyElement> = Vec::new();
                    if self.git_branches.is_empty() {
                        branch_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("没有可切换的分支。")
                                .into_any_element(),
                        );
                    }
                    for (index, branch) in self.git_branches.iter().enumerate() {
                        let name = branch.name.clone();
                        let current = branch.current;
                        branch_rows.push(
                            Button::new(format!("git-branch-{index}"))
                                .ghost()
                                .compact()
                                .label(if current {
                                    format!("✓ {}", branch.name)
                                } else {
                                    branch.name.clone()
                                })
                                .disabled(current || self.git_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkout(name.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("切换分支"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .bg(rgb(palette.card))
                                            .px_2()
                                            .py_1()
                                            .child(
                                                Textarea::new(&self.git_new_branch_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .h(px(34.)),
                                            ),
                                    )
                                    .child(
                                        Button::new("git-create-branch")
                                            .ghost()
                                            .compact()
                                            .label("新建分支")
                                            .disabled(self.git_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_create_branch(window, cx);
                                            })),
                                    ),
                            )
                            .children(branch_rows)
                            .into_any_element(),
                    );
                }
                let staged_count = status.changes.iter().filter(|change| change.staged).count();
                let has_staged = staged_count > 0;
                let has_unstaged = status.changes.iter().any(|change| change.can_stage());
                if status.changes.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("工作区干净，没有待处理的更改。")
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "更改 · {} · 已暂存 {staged_count}",
                                        status.changes.len()
                                    )),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("git-stage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部暂存")
                                    .disabled(self.git_busy || !has_unstaged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_stage_all(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-unstage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部取消暂存")
                                    .disabled(self.git_busy || !has_staged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_unstage_all(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    for (index, change) in status.changes.iter().enumerate() {
                        let selected_path = self
                            .git_selected
                            .as_ref()
                            .is_some_and(|(path, _)| path == &change.path);
                        let mut actions: Vec<AnyElement> = Vec::new();
                        if change.staged {
                            let change_for_click = change.clone();
                            let selected_staged =
                                self.git_selected.as_ref().is_some_and(|(path, mode)| {
                                    path == &change.path && *mode == GitDiffMode::Staged
                                });
                            actions.push(
                                Button::new(format!("git-diff-staged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_staged {
                                        "暂存差异 ✓"
                                    } else {
                                        "暂存差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), true, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.unstaged || change.untracked {
                            let change_for_click = change.clone();
                            let selected_unstaged =
                                self.git_selected.as_ref().is_some_and(|(path, mode)| {
                                    path == &change.path && *mode == GitDiffMode::Unstaged
                                });
                            actions.push(
                                Button::new(format!("git-diff-unstaged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_unstaged {
                                        "差异 ✓"
                                    } else {
                                        "差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), false, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_stage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-stage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_stage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_unstage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-unstage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("取消暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_unstage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        let discard_staged_confirm = self
                            .git_discard_confirm
                            .as_ref()
                            .is_some_and(|(path, staged)| path == &change.path && *staged);
                        let discard_unstaged_confirm = self
                            .git_discard_confirm
                            .as_ref()
                            .is_some_and(|(path, staged)| path == &change.path && !*staged);
                        if change.staged {
                            if discard_staged_confirm {
                                let change_for_click = change.clone();
                                actions.push(
                                    Button::new(format!("git-discard-staged-confirm-{index}"))
                                        .secondary()
                                        .compact()
                                        .label("确认丢弃")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard(change_for_click.clone(), true, cx);
                                        }))
                                        .into_any_element(),
                                );
                                actions.push(
                                    Button::new(format!("git-discard-staged-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_discard_confirm = None;
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            } else {
                                let path_for_click = change.path.clone();
                                actions.push(
                                    Button::new(format!("git-discard-staged-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("丢弃暂存")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard_confirm =
                                                Some((path_for_click.clone(), true));
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        if change.unstaged || change.untracked {
                            if discard_unstaged_confirm {
                                let change_for_click = change.clone();
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-confirm-{index}"))
                                        .secondary()
                                        .compact()
                                        .label("确认丢弃")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard(change_for_click.clone(), false, cx);
                                        }))
                                        .into_any_element(),
                                );
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_discard_confirm = None;
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            } else {
                                let path_for_click = change.path.clone();
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("丢弃改动")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard_confirm =
                                                Some((path_for_click.clone(), false));
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        sections.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected_path {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected_path, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(change.display_path()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}{}",
                                                    change.status_text(),
                                                    change.index_status,
                                                    change.worktree_status
                                                )),
                                        ),
                                )
                                .children(actions)
                                .into_any_element(),
                        );
                    }
                }
                if let Some(comparison) = self.git_comparison.clone() {
                    let mut comparison_rows: Vec<AnyElement> = Vec::new();
                    if comparison.files.is_empty() {
                        comparison_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("当前分支与上游没有差异。")
                                .into_any_element(),
                        );
                    }
                    for (index, file) in comparison.files.iter().take(50).enumerate() {
                        let selected = self.git_selected.as_ref().is_some_and(|(path, mode)| {
                            path == &file.path && *mode == GitDiffMode::Branch
                        });
                        let path_for_click = file.path.clone();
                        comparison_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(11.))
                                        .child(file.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · +{} −{}",
                                            file.kind_label(),
                                            file.added,
                                            file.removed
                                        )),
                                )
                                .child(
                                    Button::new(format!("git-compare-diff-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "差异 ✓" } else { "差异" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_select_compare_diff(
                                                path_for_click.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .into_any_element(),
                        );
                    }
                    if comparison.files.len() > 50 {
                        comparison_rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "… 仅显示前 50 个文件（共 {} 个）",
                                    comparison.files.len()
                                ))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "分支比较 · {} · {} 个文件",
                                        comparison.label,
                                        comparison.files.len()
                                    )),
                            )
                            .children(comparison_rows)
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("提交信息"),
                        )
                        .child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.git_commit_message)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(44.)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("git-commit")
                                        .primary()
                                        .compact()
                                        .label(if self.git_busy {
                                            "处理中…"
                                        } else {
                                            "提交"
                                        })
                                        .disabled(self.git_busy || !has_staged)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_git_commit(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("git-generate-commit")
                                        .ghost()
                                        .compact()
                                        .label(if self.git_generating_message {
                                            "取消生成"
                                        } else {
                                            "生成提交信息"
                                        })
                                        .disabled(
                                            self.git_busy
                                                || (!self.git_generating_message && !has_staged),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.git_generating_message {
                                                this.cancel_git_commit_message(cx);
                                            } else {
                                                this.generate_git_commit_message(window, cx);
                                            }
                                        })),
                                ),
                        )
                        .into_any_element(),
                );
                let mut checkpoint_rows: Vec<AnyElement> = Vec::new();
                if self.git_checkpoints.is_empty() {
                    checkpoint_rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("还没有检查点。创建快照后可在需要时安全恢复。")
                            .into_any_element(),
                    );
                }
                for (index, checkpoint) in self.git_checkpoints.iter().enumerate() {
                    let id = checkpoint.checkpoint_id.clone();
                    let id_short: String = id.chars().take(18).collect();
                    let age = format_relative_age(checkpoint.created_at, render_now);
                    let restore_confirm =
                        self.git_checkpoint_restore_confirm.as_deref() == Some(id.as_str());
                    let force_target =
                        self.git_checkpoint_force_target.as_deref() == Some(id.as_str());
                    let delete_confirm =
                        self.git_checkpoint_delete_confirm.as_deref() == Some(id.as_str());
                    let mut checkpoint_actions: Vec<AnyElement> = Vec::new();
                    if force_target {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-force-{index}"))
                                .secondary()
                                .compact()
                                .label("强制恢复")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), true, cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-force-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_force_target = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if restore_confirm {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认恢复")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), false, cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_restore_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if delete_confirm {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_delete_checkpoint(id_for_click.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_delete_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        let id_for_restore = id.clone();
                        let id_for_delete = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-{index}"))
                                .ghost()
                                .compact()
                                .label("恢复到此")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkpoint_restore_confirm =
                                        Some(id_for_restore.clone());
                                    this.git_checkpoint_force_target = None;
                                    this.git_checkpoint_delete_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-{index}"))
                                .ghost()
                                .compact()
                                .label("删除")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkpoint_delete_confirm =
                                        Some(id_for_delete.clone());
                                    this.git_checkpoint_restore_confirm = None;
                                    this.git_checkpoint_force_target = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    checkpoint_rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(div().text_size(ui_px(11.)).font_bold().child(id_short))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(age),
                                    ),
                            )
                            .children(checkpoint_actions)
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("检查点 · {}", self.git_checkpoints.len())),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("git-create-checkpoint")
                                        .ghost()
                                        .compact()
                                        .label(if self.git_checkpoint_busy {
                                            "处理中…"
                                        } else {
                                            "创建检查点"
                                        })
                                        .disabled(self.git_checkpoint_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_create_checkpoint(cx);
                                        })),
                                ),
                        )
                        .children(checkpoint_rows)
                        .into_any_element(),
                );
                if !self.git_log.is_empty() {
                    let mut log_rows: Vec<AnyElement> = Vec::new();
                    for commit in self.git_log.iter().take(30) {
                        let short_hash: String = commit.hash.chars().take(7).collect();
                        let refs = commit
                            .refs
                            .iter()
                            .map(|reference| match reference.kind {
                                git::GitRefKind::Head => "HEAD".to_owned(),
                                git::GitRefKind::Tag => format!("tag:{}", reference.name),
                                _ => reference.name.clone(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        let when = commit
                            .authored_at_ms
                            .map(|timestamp| format_relative_age(timestamp, render_now))
                            .unwrap_or_default();
                        let meta = match (commit.author_name.as_deref(), when.as_str()) {
                            (Some(author), "") => author.to_owned(),
                            (Some(author), when) => format!("{author} · {when}"),
                            (None, "") => String::new(),
                            (None, when) => when.to_owned(),
                        };
                        log_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(short_hash),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(11.))
                                                .child(commit.subject.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(if refs.is_empty() {
                                                    meta
                                                } else if meta.is_empty() {
                                                    refs
                                                } else {
                                                    format!("{refs} · {meta}")
                                                }),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("提交日志 · 最近 {} 条", self.git_log.len())),
                            )
                            .children(log_rows)
                            .into_any_element(),
                    );
                }
            } else if self.git_loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取 Git 状态…")
                        .into_any_element(),
                );
            } else if self.git_error.is_none() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未读取 Git 状态，点击刷新重试。")
                        .into_any_element(),
                );
            }
            if let Some((path, mode)) = self.git_selected.clone() {
                let mut diff_children: Vec<AnyElement> = vec![
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(path.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(match mode {
                                    GitDiffMode::Staged => "暂存差异",
                                    GitDiffMode::Unstaged => "工作区差异",
                                    GitDiffMode::Branch => "分支比较差异",
                                }),
                        )
                        .into_any_element(),
                ];
                if self.git_diff_loading {
                    diff_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取差异…")
                            .into_any_element(),
                    );
                } else if let Some(error) = self.git_diff_error.clone() {
                    diff_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                } else if let Some(diff) = self.git_diff.clone() {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    let mut truncated = false;
                    for (index, line) in diff.lines().enumerate() {
                        if index >= 400 {
                            truncated = true;
                            break;
                        }
                        let color = if line.starts_with("+++") || line.starts_with("---") {
                            palette.ink_subtle
                        } else if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else if line.starts_with("@@") {
                            palette.brand
                        } else {
                            palette.ink
                        };
                        rows.push(
                            div()
                                .text_size(code_px(10.))
                                .text_color(rgb(color))
                                .child(line.to_owned())
                                .into_any_element(),
                        );
                    }
                    if truncated {
                        rows.push(
                            div()
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("… 其余差异未显示")
                                .into_any_element(),
                        );
                    }
                    diff_children.push(
                        div()
                            .id("git-diff-scroll")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(v_flex().gap_0().children(rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(diff_children)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("Git"))
                            .child(div().flex_1())
                            .child(
                                Button::new("git-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.git_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.git_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_panel_open = false;
                                        this.git_branch_menu_open = false;
                                        this.git_discard_confirm = None;
                                        this.git_checkpoint_restore_confirm = None;
                                        this.git_checkpoint_force_target = None;
                                        this.git_checkpoint_delete_confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("git-panel-scroll")
                            .max_h(px(560.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let plans_panel: Option<AnyElement> = if self.plans_panel_open {
            let plans = &self.plan_history;
            let selected = self
                .plan_history_selected
                .filter(|row_id| plans.entry(*row_id).is_some());
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.plans_error.clone() {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if plans.plans.is_empty() && self.plans_loading {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取历史计划…")
                        .into_any_element(),
                );
            } else if plans.plans.is_empty() && self.plans_error.is_none() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有终态的计划。")
                        .into_any_element(),
                );
            }
            for (index, entry) in plans.plans.iter().enumerate() {
                let row_id = entry.row_id;
                let is_selected = selected == Some(row_id);
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            palette.primary
                        } else {
                            palette.border
                        }))
                        .when(is_selected, |this| this.bg(rgb(palette.accent)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(entry.title()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "计划 {} · {} · {} 行",
                                            index + 1,
                                            entry.status_label(),
                                            entry.line_count()
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("plan-history-select-{row_id}"))
                                .ghost()
                                .compact()
                                .label(if is_selected { "当前" } else { "查看" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_plan_history(row_id, cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("历史计划 · {}", plans.plans.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("plans-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.plans_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.plans_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_plans(cx);
                                    })),
                            )
                            .child(
                                Button::new("plans-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.plans_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("plans-panel-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(selected.is_some(), |this| {
                        this.child(
                            v_flex()
                                .gap_1()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child("计划正文"),
                                )
                                .child(
                                    div()
                                        .id("plan-history-preview")
                                        .max_h(px(280.))
                                        .overflow_y_scroll()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_3()
                                        .child(TextView::new(&self.plan_detail).selectable(true)),
                                ),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        let artifact_panel: Option<AnyElement> = if self.artifact_panel_open {
            let artifacts = self.conversation_state.artifacts();
            let mut rows: Vec<AnyElement> = Vec::new();
            if artifacts.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有产物。")
                        .into_any_element(),
                );
            } else {
                for artifact in &artifacts {
                    let mut detail: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(ui_px(12.))
                                    .font_bold()
                                    .child(artifact.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(artifact.meta_label()),
                            )
                            .into_any_element(),
                    ];
                    if !artifact.reference.is_empty() {
                        detail.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(format!("引用：{}", artifact.reference))
                                .into_any_element(),
                        );
                    }
                    rows.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(detail)
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("产物 · {}", artifacts.len())),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("artifact-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.artifact_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("artifact-panel-scroll")
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let workflow_panel: Option<AnyElement> = if self.workflow_panel_open {
            let loading = self.workflow_loading;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.workflow_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.dir.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("目录：{}", self.workflow_list.dir))
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!(
                        "已保存工作流 · {}",
                        self.workflow_list.workflows.len()
                    ))
                    .into_any_element(),
            );
            if self.workflow_list.workflows.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            "正在读取…"
                        } else {
                            "当前范围还没有已保存的工作流。"
                        })
                        .into_any_element(),
                );
            } else {
                for (index, item) in self.workflow_list.workflows.iter().enumerate() {
                    let name_for_detail = item.name.clone();
                    let detail_open = self.workflow_detail_name.as_deref()
                        == Some(item.name.as_str())
                        && self.workflow_detail_scope.as_deref()
                            == Some(self.workflow_scope.param());
                    let mut rows: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(12.))
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(item.scope.clone()),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new(format!("workflow-detail-open-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if detail_open { "收起" } else { "详情" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_workflow_detail(name_for_detail.clone(), cx);
                                    })),
                            )
                            .into_any_element(),
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if item.description.is_empty() {
                                "（无描述）".to_owned()
                            } else {
                                item.description.clone()
                            })
                            .into_any_element(),
                    ];
                    if let Some(when) = &item.when_to_use {
                        rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("适用：{when}"))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            if let Some(detail_name) = self.workflow_detail_name.clone() {
                let detail_scope = self
                    .workflow_detail_scope
                    .clone()
                    .unwrap_or_else(|| self.workflow_scope.param().to_owned());
                let detail_busy = self.workflow_detail_busy;
                let mut detail_children: Vec<AnyElement> = Vec::new();
                detail_children.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(detail_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail_scope.clone()),
                        )
                        .child(div().flex_1())
                        .when(
                            self.workflow_detail.is_some() && !self.workflow_meta_editing,
                            |this| {
                                this.child(
                                    Button::new("workflow-meta-edit")
                                        .ghost()
                                        .compact()
                                        .label("编辑")
                                        .disabled(detail_busy || self.workflow_launching)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_workflow_meta(window, cx);
                                        })),
                                )
                            },
                        )
                        .child(
                            Button::new("workflow-detail-run")
                                .secondary()
                                .compact()
                                .label("运行")
                                .disabled(
                                    self.workflow_detail.is_none()
                                        || self.workflow_detail_loading
                                        || detail_busy
                                        || self.workflow_launching,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_workflow_launch(window, cx);
                                })),
                        )
                        .child(
                            Button::new("workflow-detail-close")
                                .ghost()
                                .compact()
                                .label("收起")
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_workflow_detail();
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
                if let Some(error) = self.workflow_detail_error.clone() {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(notice) = self.workflow_detail_notice.clone() {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.success))
                            .child(notice)
                            .into_any_element(),
                    );
                }
                if self.workflow_detail_loading {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取工作流详情…")
                            .into_any_element(),
                    );
                }
                if let Some(detail) = self.workflow_detail.clone() {
                    if !detail.path.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail.path.clone())
                                .into_any_element(),
                        );
                    }
                    if self.workflow_meta_editing {
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_size(ui_px(10.)).child("说明"))
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_description)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_size(ui_px(10.)).child("何时使用"))
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_when)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div().text_size(ui_px(10.)).child("实参声明（JSON）"),
                                        )
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_args)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Button::new("workflow-meta-save")
                                                .secondary()
                                                .compact()
                                                .label(if detail_busy {
                                                    "保存中…"
                                                } else {
                                                    "保存"
                                                })
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.save_workflow_meta(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("workflow-meta-cancel")
                                                .ghost()
                                                .compact()
                                                .label("取消")
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.workflow_meta_editing = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    } else {
                        if !detail.meta.description.trim().is_empty() {
                            detail_children.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .child(detail.meta.description.clone())
                                    .into_any_element(),
                            );
                        }
                        if let Some(when) = detail.meta.when_to_use.clone() {
                            detail_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("适用：{when}"))
                                    .into_any_element(),
                            );
                        }
                    }
                    if !detail.meta.args.is_empty() {
                        let mut arg_lines: Vec<AnyElement> = Vec::new();
                        for (name, decl) in &detail.meta.args {
                            let mut parts = vec![name.clone(), decl.arg_type.label().to_owned()];
                            if decl.required {
                                parts.push("必填".to_owned());
                            }
                            if decl.default.is_some() {
                                parts.push("有默认值".to_owned());
                            }
                            let mut line = format!("实参 · {}", parts.join(" · "));
                            if let Some(description) = &decl.description
                                && !description.trim().is_empty()
                            {
                                line.push_str(&format!(" — {}", description.trim()));
                            }
                            arg_lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(line)
                                    .into_any_element(),
                            );
                        }
                        detail_children
                            .push(v_flex().gap_1().children(arg_lines).into_any_element());
                    }
                    if !detail.script.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(ui_px(11.))
                                .font_bold()
                                .child("脚本")
                                .into_any_element(),
                        );
                        detail_children.push(
                            div()
                                .id("workflow-detail-script")
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .p_2()
                                .child(div().text_size(ui_px(10.)).child(detail.script.clone()))
                                .into_any_element(),
                        );
                    }
                    let mut actions: Vec<AnyElement> = Vec::new();
                    if detail_busy {
                        actions.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("正在处理…")
                                .into_any_element(),
                        );
                    } else if self.workflow_delete_confirm {
                        actions.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child("确认删除这个工作流？此操作不可恢复。")
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-confirm")
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_saved_workflow(cx);
                                }))
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-cancel")
                                .ghost()
                                .compact()
                                .label("取消")
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        actions.push(
                            Button::new("workflow-delete-request")
                                .ghost()
                                .compact()
                                .label("删除")
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = true;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                        if detail.scope == "global" {
                            actions.push(
                                Button::new("workflow-move-request")
                                    .ghost()
                                    .compact()
                                    .label("移到当前项目")
                                    .disabled(detail_busy || self.workflow_launching)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.move_saved_workflow(cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    detail_children.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .children(actions)
                            .into_any_element(),
                    );
                    if self.workflow_launch_open {
                        let mut launch_children: Vec<AnyElement> = Vec::new();
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .font_bold()
                                        .text_size(ui_px(11.))
                                        .child(format!("运行 · {}", detail.name)),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("workflow-launch-cancel-header")
                                        .ghost()
                                        .compact()
                                        .label("关闭")
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        let launch_scope = if detail.scope.is_empty() {
                            self.workflow_scope.param().to_owned()
                        } else {
                            detail.scope.clone()
                        };
                        if launch_scope == "global" {
                            let mut target_buttons: Vec<AnyElement> = Vec::new();
                            for (index, path) in self.workspaces.iter().enumerate() {
                                let target_path = path.clone();
                                let active = *path == self.workflow_launch_target;
                                let label = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());
                                let button = Button::new(format!("workflow-launch-target-{index}"))
                                    .label(label)
                                    .compact()
                                    .disabled(self.workflow_launching)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workflow_launch_target = target_path.clone();
                                        cx.notify();
                                    }));
                                target_buttons.push(if active {
                                    button.secondary().into_any_element()
                                } else {
                                    button.ghost().into_any_element()
                                });
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child("运行于"),
                                    )
                                    .child(h_flex().gap_1().flex_wrap().children(target_buttons))
                                    .into_any_element(),
                            );
                        } else {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("将在当前工作区的新会话中运行。")
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_launch_fields.is_empty() {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("该工作流没有声明实参。")
                                    .into_any_element(),
                            );
                        }
                        for (index, input) in self.workflow_launch_fields.iter().enumerate() {
                            let error = self.workflow_launch_field_errors.get(&input.name).cloned();
                            let mut parts =
                                vec![input.name.clone(), input.arg_type.label().to_owned()];
                            if input.required {
                                parts.push("必填".to_owned());
                            }
                            if input.has_default {
                                parts.push("有默认值".to_owned());
                            }
                            let mut field_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .child(parts.join(" · "))
                                    .into_any_element(),
                            ];
                            if let Some(description) = &input.description
                                && !description.trim().is_empty()
                            {
                                field_children.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone())
                                        .into_any_element(),
                                );
                            }
                            if let Some(text) = &input.text {
                                field_children.push(
                                    div()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_1()
                                        .child(
                                            Textarea::new(text).appearance(false).bordered(false),
                                        )
                                        .into_any_element(),
                                );
                            } else {
                                let flag = input.flag;
                                field_children.push(
                                    Button::new(format!("workflow-launch-toggle-{index}"))
                                        .secondary()
                                        .compact()
                                        .label(if flag { "true" } else { "false" })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(input) =
                                                this.workflow_launch_fields.get_mut(index)
                                            {
                                                input.flag = !input.flag;
                                            }
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                            if let Some(error) = error {
                                field_children.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error)
                                        .into_any_element(),
                                );
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .children(field_children)
                                    .into_any_element(),
                            );
                        }
                        if let Some(error) = self.workflow_launch_error.clone() {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("workflow-launch-submit")
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_launching {
                                            "启动中…"
                                        } else {
                                            "启动工作流"
                                        })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_launch(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-launch-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .children(launch_children)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(detail_children)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.invalid.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(format!("无法解析 · {}", self.workflow_list.invalid.len()))
                        .into_any_element(),
                );
                for item in &self.workflow_list.invalid {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(format!("{} · {}", item.path, item.reason))
                            .into_any_element(),
                    );
                }
            }
            let run_heading = if self.workflow_runs.truncated {
                format!(
                    "运行历史 · {}（仅显示最近 {} 条）",
                    self.workflow_runs.runs.len(),
                    self.workflow_runs.runs.len()
                )
            } else {
                format!("运行历史 · {}", self.workflow_runs.runs.len())
            };
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(run_heading)
                    .into_any_element(),
            );
            if let Some(notice) = self.workflow_run_notice.clone() {
                let error = notice.starts_with("恢复工作流运行失败");
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(if error {
                            palette.error
                        } else {
                            palette.ink_subtle
                        }))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if self.workflow_runs.runs.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            "正在读取…"
                        } else {
                            "当前范围还没有运行记录。"
                        })
                        .into_any_element(),
                );
            } else {
                for run in &self.workflow_runs.runs {
                    let status_color = match run.status.as_str() {
                        "running" => palette.brand,
                        "completed" => palette.success,
                        "errored" => palette.error,
                        _ => palette.ink_subtle,
                    };
                    let mut meta_parts: Vec<String> = vec![format_relative_time(
                        run.updated_at.max(run.created_at),
                        now,
                    )];
                    if run.spent_tokens > 0 {
                        meta_parts.push(format!("{} tokens", run.spent_tokens));
                    }
                    if run.artifact_count > 0 {
                        meta_parts.push(format!("{} 件产物", run.artifact_count));
                    }
                    if let Some(stop) = run.stop_label() {
                        meta_parts.push(stop.to_owned());
                    }
                    if self.workflow_scope == WorkflowScope::Global
                        && let Some(cwd) = &run.cwd
                    {
                        meta_parts.push(cwd.clone());
                    }
                    let showing_events =
                        self.workflow_events_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_events = run.clone();
                    let showing_artifacts =
                        self.workflow_artifacts_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_artifacts = run.clone();
                    let showing_workspace =
                        self.workflow_workspace_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_workspace = run.clone();
                    let resumable = self.conversation_state.workflow_run_resumable(&run.run_id);
                    let resume_id = run.run_id.clone();
                    let resume_name = run.name.clone();
                    let showing_save =
                        self.workflow_save_run_id.as_deref() == Some(run.run_id.as_str());
                    let save_run = run.clone();
                    let same_workspace = run
                        .cwd
                        .as_deref()
                        .is_none_or(|cwd| Path::new(cwd) == self.workspace.as_path());
                    let live_run = self
                        .conversation_state
                        .workflow_run_live(&run.run_id)
                        .cloned();
                    let live_debugger = live_run.as_ref().map(parse_live_workflow_debugger);
                    let showing_debugger = self.workflow_debug_run_id.as_deref()
                        == Some(run.run_id.as_str())
                        && live_debugger.is_some();
                    if let Some(debug) = &live_debugger {
                        if debug.pending_question_count() > 0 {
                            meta_parts
                                .push(format!("{} 个待答问题", debug.pending_question_count()));
                        }
                        if debug.waiting_hole_count() > 0 {
                            meta_parts.push(format!("{} 处留白待补全", debug.waiting_hole_count()));
                        }
                    }
                    let configurable = live_run.as_ref().is_some_and(|live| {
                        match live["status"].as_str().unwrap_or_default() {
                            "pending" | "running" | "errored" => true,
                            "stopped" => {
                                live.get("supersededBy").is_none()
                                    && live["stopReason"].as_str() != Some("superseded")
                            }
                            _ => false,
                        }
                    });
                    let showing_amend =
                        self.workflow_amend_run_id.as_deref() == Some(run.run_id.as_str());
                    let amend_run = run.clone();
                    let amend_live = live_run.clone().unwrap_or(Value::Null);
                    let mut head: Vec<AnyElement> = vec![
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(12.))
                            .font_bold()
                            .child(run.title().to_owned())
                            .into_any_element(),
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(status_color))
                            .child(run.status_label().to_owned())
                            .into_any_element(),
                    ];
                    if resumable {
                        head.push(
                            Button::new(format!("workflow-run-resume-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if self.workflow_run_busy {
                                    "恢复中…"
                                } else {
                                    "恢复"
                                })
                                .disabled(self.workflow_run_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resume_workflow_run(
                                        resume_id.clone(),
                                        resume_name.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    if same_workspace {
                        head.push(
                            Button::new(format!("workflow-run-save-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_save {
                                    "收起保存"
                                } else {
                                    "保存"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_save(&save_run.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if live_debugger.is_some() {
                        let debug_id = run.run_id.clone();
                        head.push(
                            Button::new(format!("workflow-run-debug-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_debugger {
                                    "收起调试"
                                } else {
                                    "调试"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_debugger(debug_id.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if configurable {
                        head.push(
                            Button::new(format!("workflow-run-configure-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_amend {
                                    "收起配置"
                                } else {
                                    "配置"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_amend(
                                        &amend_run.clone(),
                                        &amend_live,
                                        window,
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    let known_session = run
                        .parent_session_id
                        .clone()
                        .filter(|id| self.sessions.iter().any(|session| session.id == *id));
                    if let Some(session_id) = known_session {
                        head.push(
                            Button::new(format!("workflow-run-open-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label("打开会话")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workflow_panel_open = false;
                                    this.activate_session(session_id.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if run.parent_session_id.is_some() || self.selected_session.is_some() {
                        head.push(
                            Button::new(format!("workflow-run-artifacts-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_artifacts {
                                    "收起产物"
                                } else {
                                    "产物"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_artifacts(
                                        run_for_artifacts.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-workspace-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_workspace {
                                    "收起步骤"
                                } else {
                                    "脚本步骤"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_workspace(
                                        run_for_workspace.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-events-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_events {
                                    "收起事件"
                                } else {
                                    "查看事件"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_events(run_for_events.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(h_flex().gap_2().items_center().children(head))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta_parts.join(" · ")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("runId: {}", run.run_id)),
                            )
                            .into_any_element(),
                    );
                    if showing_debugger && let Some(debug) = live_debugger.as_ref() {
                        sections.push(render_workflow_debugger_panel(debug, palette));
                    }
                    if showing_save {
                        let project_scope = self.workflow_save_scope == "project";
                        let mut save_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(11.))
                                    .child("保存为已保存工作流"),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("名称"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_save_name)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("说明"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_save_description)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(44.)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new("workflow-save-scope-project")
                                            .compact()
                                            .label("项目")
                                            .when(project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "project".to_owned();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-save-scope-global")
                                            .compact()
                                            .label("全局")
                                            .when(!project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "global".to_owned();
                                                cx.notify();
                                            })),
                                    ),
                            );
                        if let Some(error) = self.workflow_save_error.clone() {
                            save_form = save_form.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        save_form = save_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-save-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_save_busy {
                                            "保存中…"
                                        } else if self.workflow_save_overwrite {
                                            "覆盖并保存"
                                        } else {
                                            "保存"
                                        })
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_save(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-save-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_save();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(save_form.into_any_element());
                    }
                    if showing_amend {
                        let mut amend_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(11.))
                                    .child("配置工作流运行"),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(
                                        "子代理模型（provider/model[$level]，留空回到会话模型）",
                                    ),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_amend_model)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("并发上限（留空回到默认）"),
                            )
                            .child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.workflow_amend_concurrency)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            );
                        if let Some(error) = self.workflow_amend_error.clone() {
                            amend_form = amend_form.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        amend_form = amend_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-amend-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_amend_busy {
                                            "应用中…"
                                        } else {
                                            "应用"
                                        })
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_amend(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-amend-cancel")
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_amend();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(amend_form.into_any_element());
                    }
                    if showing_artifacts {
                        let mut artifact_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_artifacts_error.clone() {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_artifacts_loading {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取运行产物…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_artifacts.is_empty()
                            && self.workflow_artifacts_error.is_none()
                        {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有用户面产物。")
                                    .into_any_element(),
                            );
                        }
                        for artifact in &self.workflow_artifacts {
                            let mut detail: Vec<String> = Vec::new();
                            if let Some(content_type) = &artifact.content_type {
                                detail.push(content_type.clone());
                            }
                            if let Some(source_path) = &artifact.source_path {
                                detail.push(source_path.clone());
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(11.))
                                                .font_bold()
                                                .child(artifact.display_title().to_owned()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(artifact.meta_label()),
                                        ),
                                );
                            if let Some(description) = &artifact.description {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone()),
                                );
                            }
                            if !detail.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.join(" · ")),
                                );
                            }
                            if artifact.kind == "file" || artifact.kind == "markdown" {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preview_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preview-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        "收起预览"
                                    } else {
                                        "预览内容"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preview(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preview_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preview_error.clone() {
                                        preview_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preview_loading {
                                        preview_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取产物内容…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(preview) = self.artifact_preview.clone() {
                                        if let Some(caption) = preview.caption() {
                                            preview_children.push(
                                                div()
                                                    .text_size(ui_px(10.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(caption)
                                                    .into_any_element(),
                                            );
                                        }
                                        if let Some(body) = render_attachment_preview_body(
                                            &preview,
                                            &format!("workflow-artifact-text-{}", artifact.id),
                                            220.,
                                            &palette,
                                        ) {
                                            preview_children.push(body);
                                        }
                                    }
                                    if !preview_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preview_children));
                                    }
                                }
                            } else if is_preset_kind(&artifact.kind) {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preset_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preset-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        "收起看板"
                                    } else {
                                        "查看看板"
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preset(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preset_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preset_error.clone() {
                                        preset_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preset_loading {
                                        preset_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取看板数据…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(model) = self.artifact_preset_model.as_ref() {
                                        preset_children.push(render_artifact_preset_model(
                                            model,
                                            &palette,
                                            artifact.id.as_str(),
                                        ));
                                    }
                                    if !preset_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preset_children));
                                    }
                                }
                            }
                            artifact_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(
                                    div().text_size(ui_px(11.)).font_bold().child(format!(
                                        "运行产物 · {}",
                                        self.workflow_artifacts.len()
                                    )),
                                )
                                .children(artifact_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_events {
                        let mut event_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_events_error.clone() {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events_loading {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取运行事件…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_events.events.is_empty()
                            && self.workflow_events_error.is_none()
                        {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有事件日志。")
                                    .into_any_element(),
                            );
                        }
                        for event in &self.workflow_events.events {
                            event_lines.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .font_bold()
                                            .child(event.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(event.payload_label()),
                                    )
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events.has_more && !self.workflow_events_loading {
                            let session_for_more = self
                                .workflow_events_session_id
                                .clone()
                                .or_else(|| run.parent_session_id.clone())
                                .or_else(|| self.selected_session.clone());
                            let last_sequence = self
                                .workflow_events
                                .events
                                .last()
                                .map(|event| event.sequence)
                                .unwrap_or(0);
                            if let Some(session_id) = session_for_more
                                && last_sequence > 0
                            {
                                let run_id_for_more = run.run_id.clone();
                                event_lines.push(
                                    Button::new(format!("workflow-run-events-more-{}", run.run_id))
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_events_more_loading {
                                            "加载中…"
                                        } else {
                                            "加载更多事件"
                                        })
                                        .disabled(self.workflow_events_more_loading)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_workflow_events(
                                                run_id_for_more.clone(),
                                                session_id.clone(),
                                                Some(last_sequence),
                                                cx,
                                            );
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(ui_px(11.)).font_bold().child(format!(
                                    "运行事件 · {}",
                                    self.workflow_events.events.len()
                                )))
                                .children(event_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_workspace {
                        let mut workspace_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_workspace_error.clone() {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace_loading {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("正在读取脚本步骤…")
                                    .into_any_element(),
                            );
                        } else if self.workflow_workspace.nodes.is_empty()
                            && self.workflow_workspace_error.is_none()
                        {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("这个运行还没有脚本步骤记录（或当前内核不支持读取）。")
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace.truncated {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("步骤列表过长，仅显示前 2000 条。")
                                    .into_any_element(),
                            );
                        }
                        for (index, node) in self.workflow_workspace.nodes.iter().enumerate() {
                            let status_color = match node.status.as_str() {
                                "running" => palette.brand,
                                "completed" => palette.success,
                                "failed" => palette.error,
                                _ => palette.ink_subtle,
                            };
                            let mut meta_parts =
                                vec![node.node_ref(), node.kind_label().to_owned()];
                            if let Some(duration) = node.duration_label() {
                                meta_parts.push(duration);
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(11.))
                                                .font_bold()
                                                .child(node.display_title()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(status_color))
                                                .child(node.status_label().to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(meta_parts.join(" · ")),
                                );
                            let args = node.args_label();
                            if !args.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("参数：{args}")),
                                );
                            }
                            if let Some(summary) = &node.summary {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("摘要：{}", summary.label())),
                                );
                            }
                            if let Some(error) = &node.error {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error.label()),
                                );
                            }
                            if node.status != "running" {
                                let selected = self.workflow_node_selected.as_ref().is_some_and(
                                    |(site_id, ordinal)| {
                                        site_id == &node.site_id && *ordinal == node.ordinal
                                    },
                                );
                                let site_for_click = node.site_id.clone();
                                let node_ordinal = node.ordinal;
                                card = card.child(
                                    Button::new(format!("workflow-node-result-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected {
                                            "收起正文"
                                        } else {
                                            "查看正文"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_workflow_node_result(
                                                site_for_click.clone(),
                                                node_ordinal,
                                                cx,
                                            );
                                        })),
                                );
                                if selected {
                                    let mut result_lines: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.workflow_node_error.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.workflow_node_loading {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child("正在读取节点正文…")
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(node_result) = self.workflow_node_result.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    node_result.status_label(),
                                                    node_result.footer_label()
                                                ))
                                                .into_any_element(),
                                        );
                                        if let Some(body) = node_result.body_text() {
                                            result_lines.push(
                                                div()
                                                    .id(format!(
                                                        "workflow-node-result-body-{index}"
                                                    ))
                                                    .max_h(px(220.))
                                                    .overflow_y_scroll()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(rgb(palette.border))
                                                    .bg(rgb(palette.card))
                                                    .p_2()
                                                    .child(div().text_size(ui_px(11.)).child(body))
                                                    .into_any_element(),
                                            );
                                        }
                                    }
                                    if !result_lines.is_empty() {
                                        card = card.child(v_flex().gap_1().children(result_lines));
                                    }
                                }
                            }
                            workspace_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(ui_px(11.)).font_bold().child(format!(
                                    "脚本步骤 · {}",
                                    self.workflow_workspace.nodes.len()
                                )))
                                .children(workspace_lines)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("工作流"))
                            .child(div().flex_1())
                            .child(
                                Button::new("workflow-cycle-scope")
                                    .secondary()
                                    .compact()
                                    .label(format!("范围：{}", self.workflow_scope.label()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_workflow_scope(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_workflows(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.workflow_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("workflow-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let changes_panel: Option<AnyElement> = if self.changes_panel_open {
            let turn_changes = self.conversation_state.turn_change_entries();
            let selected = self.changes_selected;
            let selected_entry = selected
                .and_then(|row_id| turn_changes.iter().find(|entry| entry.row_id == row_id));
            let loading = self.changes_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.changes_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.draft_mode || turn_changes.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有可展示的文件改动。")
                        .into_any_element(),
                );
            } else {
                let mut turn_buttons: Vec<AnyElement> = Vec::new();
                for entry in &turn_changes {
                    let active = selected == Some(entry.row_id);
                    let row_id = entry.row_id;
                    let label = format!("#{} · {}", entry.row_id, entry.summary());
                    let button = Button::new(format!("changes-turn-{row_id}"))
                        .compact()
                        .label(label);
                    let button = if active {
                        button
                            .secondary()
                            .bg(rgb(palette.accent))
                            .text_color(rgb(palette.ink))
                    } else {
                        button.ghost()
                    };
                    turn_buttons.push(
                        button
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_changes(Some(row_id), cx);
                            }))
                            .into_any_element(),
                    );
                }
                sections.push(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(turn_buttons)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取改动明细…")
                        .into_any_element(),
                );
            }
            for file in &self.changes_report {
                let mut lines: Vec<AnyElement> = Vec::new();
                lines.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(12.))
                                .font_bold()
                                .child(file.path.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.success))
                                .child(format!("+{}", file.additions)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child(format!("−{}", file.deletions)),
                        )
                        .into_any_element(),
                );
                lines.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(file.tools_label())
                        .into_any_element(),
                );
                if !file.patch_lines.is_empty() {
                    let mut diff_rows: Vec<AnyElement> = Vec::new();
                    for line in file.patch_lines.iter().take(80) {
                        let color = if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else {
                            palette.ink_subtle
                        };
                        diff_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(color))
                                .child(line.clone())
                                .into_any_element(),
                        );
                    }
                    if file.patch_lines.len() > 80 {
                        diff_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("… 其余 {} 行未显示", file.patch_lines.len() - 80))
                                .into_any_element(),
                        );
                    }
                    lines.push(
                        div()
                            .id(format!("changes-diff-{}", file.path))
                            .p_2()
                            .rounded(px(6.))
                            .bg(rgb(palette.sidebar))
                            .child(v_flex().gap_0().children(diff_rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(lines)
                        .into_any_element(),
                );
            }
            if let Some(entry) = selected_entry {
                if !entry.can_rewind {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("此轮改动当前不可回退（运行中或已回退）。")
                            .into_any_element(),
                    );
                } else {
                    if let Some(error) = self.rewind_error.clone() {
                        sections.push(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.error))
                                .child(error)
                                .into_any_element(),
                        );
                    }
                    if let Some(notice) = self.rewind_notice.clone() {
                        sections.push(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.success))
                                .child(notice)
                                .into_any_element(),
                        );
                    }
                    if let Some(preview) = &self.rewind_preview {
                        let rewinding = self.rewinding;
                        let confirm = self.rewind_confirm;
                        let mut rewind_rows: Vec<AnyElement> = Vec::new();
                        let status = if preview.can_apply {
                            "可应用"
                        } else {
                            "存在冲突"
                        };
                        rewind_rows.push(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(format!("文件回退 · {status}"))
                                .into_any_element(),
                        );
                        if !preview.safe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("可安全回退 · {}", preview.safe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.safe_files {
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.success))
                                                .child(item.action_label().to_owned()),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.unsafe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("无法安全回退 · {}", preview.unsafe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.unsafe_files {
                                let reason = item.reason_label().unwrap_or("无法回退").to_owned();
                                let detail = match &item.message {
                                    Some(message) if !message.trim().is_empty() => {
                                        format!("{reason} · {}", message.trim())
                                    }
                                    _ => reason,
                                };
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(detail),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.ignored_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("将忽略 · {}", preview.ignored_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.ignored_files {
                                let reason = item.reason_label().unwrap_or("已忽略").to_owned();
                                rewind_rows.push(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(reason),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.can_apply {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("存在不安全或冲突项，无法直接应用回退。")
                                    .into_any_element(),
                            );
                        }
                        let apply_disabled =
                            rewinding || !preview.can_apply || preview.safe_files.is_empty();
                        let apply_label = if rewinding {
                            "回退中…".to_owned()
                        } else if confirm {
                            format!("确认回退 {} 个文件", preview.safe_files.len())
                        } else {
                            format!("回退 {} 个文件", preview.safe_files.len())
                        };
                        let mut controls: Vec<AnyElement> = vec![
                            Button::new("rewind-apply")
                                .secondary()
                                .compact()
                                .label(apply_label)
                                .disabled(apply_disabled)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_rewind_files(cx);
                                }))
                                .into_any_element(),
                        ];
                        if confirm {
                            controls.push(
                                Button::new("rewind-cancel")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .disabled(rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rewind_confirm = false;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                        rewind_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .children(controls)
                                .into_any_element(),
                        );
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rewind_rows)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("改动"))
                            .child(div().flex_1())
                            .child(
                                Button::new("changes-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading || self.rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_changes(None, cx);
                                    })),
                            )
                            .child(
                                Button::new("changes-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changes_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("changes-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        let composer_value = self.composer.read(cx).value().to_string();
        let prompt_enhancing = self.prompt_enhancing;
        let slash_panel: Option<AnyElement> = if self.prompt_history_index.is_none()
            && let Some(query) = slash_query(&composer_value)
        {
            let mut available_slash_commands = self.slash_commands.clone();
            if self.selected_session.is_some() && !self.draft_mode {
                for (name, hint, description) in [
                    ("side", "/side [首条输入]", "创建辅助对话"),
                    ("btw", "/btw [首条输入]", "创建辅助对话（同 /side）"),
                ] {
                    if !available_slash_commands
                        .iter()
                        .any(|command| command.name.eq_ignore_ascii_case(name))
                    {
                        available_slash_commands.push(SlashCommand {
                            name: name.to_owned(),
                            description: description.to_owned(),
                            input_hint: Some(hint.to_owned()),
                            source: Some("local".to_owned()),
                        });
                    }
                }
            }
            let matches = filter_slash_commands(&available_slash_commands, query);
            if matches.is_empty() {
                None
            } else {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (index, command) in matches.iter().enumerate() {
                    let name_for_click = command.name.clone();
                    let button = Button::new(format!("slash-command-{index}"))
                        .ghost()
                        .compact()
                        .label(format!("/{}", command.name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_slash_command(&name_for_click, window, cx);
                        }));
                    let button = if let Some(hint) = &command.input_hint {
                        button.tooltip(hint.clone())
                    } else {
                        button
                    };
                    let mut row = h_flex().gap_2().items_center().child(button);
                    if !command.description.is_empty() {
                        row = row.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(command.description.clone()),
                        );
                    }
                    rows.push(row.into_any_element());
                }
                Some(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(rows)
                        .into_any_element(),
                )
            }
        } else {
            None
        };
        let mention_panel: Option<AnyElement> = if self.prompt_history_index.is_none()
            && let Some(trigger) = mentions::find_mention_trigger(&composer_value)
        {
            let key = mention_catalog_key(
                &self.workspace,
                if self.draft_mode {
                    None
                } else {
                    self.selected_session.as_deref()
                },
                self.kernel_generation,
            );
            let loaded = self.mention_catalog_key.as_deref() == Some(key.as_str());
            let mut rows: Vec<AnyElement> = Vec::new();
            if loaded {
                for (index, plugin) in self
                    .mention_plugin_catalog
                    .iter()
                    .filter(|plugin| {
                        mentions::matches_query(
                            &trigger.query,
                            &[
                                plugin.name.as_str(),
                                plugin.display_name.as_str(),
                                plugin.plugin_id.as_str(),
                            ],
                        )
                    })
                    .take(8)
                    .enumerate()
                {
                    let canonical = mentions::plugin_mention(plugin);
                    let disabled = !plugin.enabled || plugin.conflicting;
                    let detail = if plugin.conflicting {
                        "同名冲突，不可引用".to_owned()
                    } else if !plugin.enabled {
                        "已停用".to_owned()
                    } else if plugin.description.is_empty() {
                        format!("插件 · {}", plugin.marketplace)
                    } else {
                        format!("插件 · {}", truncate_chars(&plugin.description, 48))
                    };
                    let mut button = Button::new(format!("mention-plugin-{index}"))
                        .ghost()
                        .compact()
                        .label(format!("@{}", plugin.name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_mention(canonical.clone(), window, cx);
                        }));
                    if disabled {
                        button = button.disabled(true);
                    }
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(button)
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(detail),
                            )
                            .into_any_element(),
                    );
                }
                for (index, file) in self
                    .mention_files
                    .iter()
                    .filter(|file| {
                        mentions::matches_query(&trigger.query, &[file.relative.as_str()])
                    })
                    .take(8)
                    .enumerate()
                {
                    let canonical = mentions::file_mention(&file.relative);
                    let label = truncate_chars(&file.relative, 48);
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(format!("mention-file-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(format!("@{label}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply_mention(canonical.clone(), window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(if file.is_dir { "目录" } else { "文件" }),
                            )
                            .into_any_element(),
                    );
                }
                for (index, session) in self
                    .sessions
                    .iter()
                    .filter(|session| {
                        self.selected_session.as_deref() != Some(session.id.as_str())
                            && mentions::matches_query(
                                &trigger.query,
                                &[session.title.as_str(), session.id.as_str()],
                            )
                    })
                    .take(8)
                    .enumerate()
                {
                    let canonical = mentions::session_mention(session);
                    let title = truncate_chars(session.title.trim(), 32);
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(format!("mention-session-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(format!("#{title}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply_mention(canonical.clone(), window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("对话"),
                            )
                            .into_any_element(),
                    );
                }
            }
            if rows.is_empty() {
                let hint = if !loaded {
                    "正在加载引用目录…".to_owned()
                } else if let Some(error) = &self.mention_catalog_error {
                    error.clone()
                } else {
                    "没有匹配的 Plugin、文件或对话。".to_owned()
                };
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(hint)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("引用 Plugin、文件或对话（@）"),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        } else {
            None
        };
        let mut thought_buttons: Vec<AnyElement> = Vec::new();
        for (index, level) in thought_levels.iter().enumerate() {
            let active = level == &current_thought;
            let level_for_click = level.clone();
            let button = Button::new(format!("thought-{index}"))
                .compact()
                .label(thought_label(level));
            let button = if active {
                button
                    .primary()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
            } else {
                button.ghost()
            };
            thought_buttons.push(
                button
                    .disabled(!thought_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_thought_level(&level_for_click, cx);
                    }))
                    .into_any_element(),
            );
        }
        let mut mode_buttons: Vec<AnyElement> = Vec::new();
        for (mode, label) in COLLABORATION_MODES {
            let active = current_mode == mode;
            let button = Button::new(format!("mode-{mode}")).compact().label(label);
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            mode_buttons.push(
                button
                    .disabled(!config_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_collaboration_mode(mode, cx);
                    }))
                    .into_any_element(),
            );
        }

        let mut followup_buttons: Vec<AnyElement> = Vec::new();
        for (mode, label) in FOLLOWUP_MODES {
            let active = current_followup == mode;
            let button = Button::new(format!("followup-{mode}"))
                .compact()
                .label(label);
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            followup_buttons.push(
                button
                    .disabled(!followup_controls_enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_followup_mode(mode, cx);
                    }))
                    .into_any_element(),
            );
        }

        let pending_interactions = self.conversation_state.pending_interactions.clone();
        let interaction_busy = self.interaction_busy.clone();
        let hook_review_busy = self.hook_review_busy;
        let interaction_answers = self.interaction_answers.clone();
        let mut interaction_panels: Vec<AnyElement> = Vec::new();
        for (index, interaction) in pending_interactions.iter().enumerate() {
            let interaction_id = interaction["interactionId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if interaction_id.is_empty() {
                continue;
            }
            let kind = interaction["kind"].as_str().unwrap_or_default();
            let payload = &interaction["payload"];
            let busy = interaction_busy.as_deref() == Some(interaction_id.as_str());
            let mut panel = v_flex()
                .gap_2()
                .w_full()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .p_3();

            match kind {
                "permission" => {
                    let tool = payload["toolName"].as_str().unwrap_or("工具");
                    panel = panel.child(
                        div()
                            .font_bold()
                            .text_color(rgb(palette.primary))
                            .child(format!("权限请求 · {tool}")),
                    );
                    if let Some(summary) = payload["summary"].as_str().map(str::trim)
                        && !summary.is_empty()
                    {
                        panel = panel.child(div().text_size(ui_px(12.)).child(summary.to_owned()));
                    }
                    let workflow_detail =
                        crate::workflow_transcript::format_workflow_permission_detail(
                            tool,
                            &payload["detail"],
                        );
                    if let Some(detail) =
                        workflow_detail.or_else(|| format_permission_detail(&payload["detail"]))
                    {
                        panel = panel.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail),
                        );
                    }
                    let permission_feedback_enabled = payload["freeText"].as_bool() == Some(true);
                    if permission_feedback_enabled {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.permission_feedback)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(36.)),
                                ),
                        );
                    }
                    let mut options: Vec<&Value> = payload["options"]
                        .as_array()
                        .map(|options| options.iter().collect())
                        .unwrap_or_default();
                    if let Some(full) = payload
                        .get("fullAccessOption")
                        .filter(|value| value.is_object())
                    {
                        let full_id = full["optionId"].as_str();
                        if !options
                            .iter()
                            .any(|option| option["optionId"].as_str() == full_id)
                        {
                            options.push(full);
                        }
                    }
                    let mut buttons = Vec::new();
                    for (option_index, option) in options.into_iter().enumerate() {
                        let option_id = option["optionId"].as_str().unwrap_or_default().to_owned();
                        if option_id.is_empty() {
                            continue;
                        }
                        let label = option["label"].as_str().unwrap_or("选项").to_owned();
                        let primary = option["kind"].as_str() != Some("deny");
                        let id_for_click = interaction_id.clone();
                        let button = interaction_option_button(
                            palette,
                            label,
                            primary,
                            busy,
                            format!("perm-{index}-{option_index}"),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.respond_permission(
                                    id_for_click.clone(),
                                    option_id.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ));
                        buttons.push(button.into_any_element());
                    }
                    if !buttons.is_empty() {
                        panel = panel.child(h_flex().gap_2().children(buttons));
                    }
                }
                "userInput" => {
                    let tool = payload["toolName"].as_str().unwrap_or_default();
                    let prompt = payload["prompt"].as_str().unwrap_or("需要你的回答");
                    let title = if tool.eq_ignore_ascii_case("exitplanmode") {
                        "计划审批"
                    } else if tool.eq_ignore_ascii_case("askuserquestion") {
                        "需要你的回答"
                    } else {
                        "需要你的输入"
                    };
                    panel = panel.child(
                        div()
                            .font_bold()
                            .text_color(rgb(palette.primary))
                            .child(title),
                    );
                    if let Some(seconds) = auto_resolution_countdown(interaction, render_now) {
                        panel = panel.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "将在 {seconds} 秒后自动继续 · 点击选项或提交即暂停"
                                )),
                        );
                    }
                    let questions = payload["questions"].as_array().cloned().unwrap_or_default();
                    if questions.is_empty() {
                        panel = panel.child(div().text_size(ui_px(12.)).child(prompt.to_owned()));
                    } else if tool.eq_ignore_ascii_case("exitplanmode")
                        && let Some(plan) = payload["input"]["plan"].as_str()
                    {
                        let preview: String = plan.chars().take(600).collect();
                        panel = panel.child(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(preview),
                        );
                    }
                    for (question_index, question) in questions.iter().enumerate() {
                        let Some(question_text) = question["question"].as_str() else {
                            continue;
                        };
                        let header = question["header"].as_str().unwrap_or("问题");
                        panel = panel.child(
                            v_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(header.to_owned()),
                                )
                                .child(div().text_size(ui_px(13.)).child(question_text.to_owned())),
                        );
                        let multi_select = question["multiSelect"].as_bool() == Some(true);
                        let selected_values = interaction_answers
                            .get(&interaction_answer_key(&interaction_id, question_text))
                            .cloned()
                            .unwrap_or_default();
                        let mut buttons = Vec::new();
                        if let Some(options) = question["options"].as_array() {
                            for (option_index, option) in options.iter().enumerate() {
                                let value = option["value"]
                                    .as_str()
                                    .or_else(|| option["label"].as_str())
                                    .unwrap_or_default()
                                    .to_owned();
                                if value.is_empty() {
                                    continue;
                                }
                                let mut label_base =
                                    option["label"].as_str().unwrap_or(&value).to_owned();
                                if let Some(description) =
                                    option["description"].as_str().map(str::trim)
                                    && !description.is_empty()
                                {
                                    label_base = format!("{label_base} · {description}");
                                }
                                let is_selected =
                                    selected_values.iter().any(|entry| entry == &value);
                                let label = if is_selected {
                                    format!("✓ {label_base}")
                                } else {
                                    label_base
                                };
                                let id_for_click = interaction_id.clone();
                                let question_for_click = question_text.to_owned();
                                let questions_for_click = questions.clone();
                                let button = interaction_option_button(
                                    palette,
                                    label,
                                    is_selected,
                                    busy,
                                    format!("input-{index}-{question_index}-{option_index}"),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_question_option(
                                        id_for_click.clone(),
                                        question_for_click.clone(),
                                        value.clone(),
                                        questions_for_click.clone(),
                                        multi_select,
                                        cx,
                                    );
                                }));
                                buttons.push(button.into_any_element());
                            }
                        }
                        if !buttons.is_empty() {
                            panel = panel.child(h_flex().gap_2().children(buttons));
                        }
                    }
                    let mut actions = Vec::new();
                    let id_for_decline = interaction_id.clone();
                    actions.push(
                        interaction_option_button(
                            palette,
                            "拒绝 / 跳过".to_owned(),
                            false,
                            busy,
                            format!("input-decline-{index}"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.respond_interaction(
                                id_for_decline.clone(),
                                json!({"action": "decline"}),
                                cx,
                            );
                        }))
                        .into_any_element(),
                    );
                    if !questions.is_empty() {
                        let id_for_submit = interaction_id.clone();
                        let questions_for_submit = questions.clone();
                        let has_selection = questions.iter().any(|question| {
                            question["question"]
                                .as_str()
                                .and_then(|text| {
                                    interaction_answers
                                        .get(&interaction_answer_key(&interaction_id, text))
                                })
                                .is_some_and(|selected| !selected.is_empty())
                        });
                        actions.push(
                            interaction_option_button(
                                palette,
                                "提交回答".to_owned(),
                                has_selection,
                                busy,
                                format!("input-submit-{index}"),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_question_answers(
                                    id_for_submit.clone(),
                                    questions_for_submit.clone(),
                                    cx,
                                );
                            }))
                            .into_any_element(),
                        );
                    }
                    if payload["freeText"].as_bool() == Some(true) {
                        actions.push(
                            interaction_option_button(
                                palette,
                                "发送下方输入".to_owned(),
                                true,
                                busy,
                                format!("input-reply-{index}"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_interaction_reply(window, cx);
                            }))
                            .into_any_element(),
                        );
                    }
                    panel = panel.child(h_flex().gap_2().children(actions));
                    if payload["freeText"].as_bool() == Some(true) {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.interaction_reply)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(40.)),
                                ),
                        );
                    }
                }
                "workspaceHookReview" => {
                    if let Some(request) = parse_hook_review_request(payload) {
                        panel = panel.child(
                            div()
                                .font_bold()
                                .text_color(rgb(palette.primary))
                                .child(format!("工作区 Hook 审核 · {}", request.workspace_label)),
                        );
                        panel = panel.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child(
                                    "工作区 Hook 会在本机会话中执行命令；请核对来源、触发事件与完整命令后再信任。",
                                ),
                        );
                        panel = panel.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "事件 {} · Hook {} · 待审 {} · 第 {} 代",
                                    request.event_count,
                                    request.hook_count,
                                    request.pending_count,
                                    request.generation
                                )),
                        );
                        if !request.source_files.is_empty() {
                            panel = panel.child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("来源：{}", request.source_files.join("、"))),
                            );
                        }
                        let mut item_cards: Vec<AnyElement> = Vec::new();
                        for (item_index, item) in request.items.iter().enumerate() {
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(item.display_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(if item.can_trust() {
                                                    palette.error
                                                } else {
                                                    palette.ink_subtle
                                                }))
                                                .child(item.trust_label().to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .child(item.display_command.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(item.meta_label()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(format!("来源：{}", item.source_path)),
                                );
                            let mut actions: Vec<AnyElement> = Vec::new();
                            if item.can_trust() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-trust-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label("信任")
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trust_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.editable {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                let enabled = !item.configured_enabled;
                                actions.push(
                                    Button::new(format!(
                                        "hook-toggle-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if item.configured_enabled {
                                        "禁用"
                                    } else {
                                        "启用"
                                    })
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_hook_item(
                                            &request_for_click,
                                            &item_id,
                                            enabled,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.can_revoke() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-revoke-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label("撤销信任")
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.revoke_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if !actions.is_empty() {
                                card = card.child(h_flex().gap_2().children(actions));
                            }
                            item_cards.push(card.into_any_element());
                        }
                        panel = panel.child(v_flex().gap_2().children(item_cards));
                        let trustable = request.trustable_item_ids();
                        if trustable.len() > 1 {
                            let request_for_click = request.clone();
                            panel = panel.child(
                                h_flex().gap_2().child(
                                    Button::new(format!(
                                        "hook-trust-all-{}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label(format!("信任全部待审（{}）", trustable.len()))
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let ids = request_for_click.trustable_item_ids();
                                            this.trust_hook_items(&request_for_click, ids, cx);
                                        },
                                    )),
                                ),
                            );
                        }
                    } else {
                        panel = panel.child(
                            div()
                                .font_bold()
                                .text_color(rgb(palette.primary))
                                .child("工作区 Hook 审核"),
                        );
                        panel =
                            panel.child(div().text_size(ui_px(12.)).child(
                                "工作区 Hook 审核载荷无法解析；请刷新会话或重启内核后重试。",
                            ));
                    }
                }
                _ => {}
            }
            interaction_panels.push(panel.into_any_element());
        }

        let search_query = self.session_search.read(cx).value().trim().to_lowercase();
        let search_hits: BTreeMap<String, String> = if search_query.is_empty() {
            BTreeMap::new()
        } else {
            self.task_index
                .search_tasks(
                    &search_query,
                    self.session_filter == SessionFilter::Archived,
                )
                .unwrap_or_default()
                .into_iter()
                .map(|hit| {
                    (
                        hit.task_id,
                        hit.snippets.into_iter().next().unwrap_or_default(),
                    )
                })
                .collect()
        };
        let mut display_indices: Vec<usize> = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let archived = self.task_index.is_archived(&session.id);
                let matches_filter = if self.session_filter == SessionFilter::Archived {
                    archived
                } else {
                    !archived && self.session_filter.matches(session)
                };
                if !matches_filter {
                    return None;
                }
                if !search_query.is_empty()
                    && !session.title.to_lowercase().contains(search_query.as_str())
                    && !search_hits.contains_key(&session.id)
                {
                    return None;
                }
                Some(index)
            })
            .collect();
        let visible_session_count = display_indices.len();
        let search_hint = |session_id: &str| {
            search_hits
                .get(session_id)
                .filter(|snippet| !snippet.is_empty())
                .cloned()
        };
        let grouped_active = self.grouped_view_enabled
            && !self.groups.groups.is_empty()
            && search_query.is_empty()
            && self.session_filter == SessionFilter::All;
        let mut grouped_sections: Vec<SidebarGroup<SidebarMenu>> = Vec::new();
        let mut flat_session_items: Vec<SidebarMenuItem> = Vec::new();
        if grouped_active {
            let mut pinned_indices: Vec<usize> = display_indices
                .iter()
                .copied()
                .filter(|&index| self.task_index.is_pinned(&self.sessions[index].id))
                .collect();
            pinned_indices.sort_unstable();
            if !pinned_indices.is_empty() {
                let items: Vec<SidebarMenuItem> = pinned_indices
                    .iter()
                    .map(|&index| self.session_menu_item(index, None, cx))
                    .collect();
                grouped_sections.push(
                    SidebarGroup::new(format!("置顶 · {}", items.len()))
                        .child(SidebarMenu::new().children(items)),
                );
            }
            let candidates: Vec<usize> = display_indices
                .iter()
                .copied()
                .filter(|&index| !self.task_index.is_pinned(&self.sessions[index].id))
                .collect();
            let workspace_key = self.task_index.workspace_path().to_owned();
            let rows = crate::task_groups::project_grouped_rows(
                &candidates,
                &self.groups,
                |&index| {
                    serde_json::to_string(&json!([workspace_key, self.sessions[index].id]))
                        .unwrap_or_default()
                },
                |_| true,
            );
            let mut ungrouped_indices = Vec::new();
            for row in rows {
                match row {
                    crate::task_groups::GroupedRow::Group { group, tasks } => {
                        let task_count = tasks.len();
                        let group_id = group.id.clone();
                        let edit_group_id = group_id.clone();
                        let ungroup_id = group_id.clone();
                        let up_group_id = group_id.clone();
                        let down_group_id = group_id.clone();
                        let entity = cx.entity();
                        let suffix_entity = entity.clone();
                        let suffix_group_id = group_id.clone();
                        let mut items: Vec<SidebarMenuItem> = tasks
                            .into_iter()
                            .map(|index| {
                                self.session_menu_item(
                                    index,
                                    search_hint(&self.sessions[index].id),
                                    cx,
                                )
                            })
                            .collect();
                        if items.is_empty() {
                            items.push(SidebarMenuItem::new("（空分组）").disable(true));
                        }
                        let label = format!("{} · {}", group.title, task_count);
                        grouped_sections.push(
                            SidebarGroup::new(label)
                                .suffix(move |_, _| {
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            Button::new(format!("group-up-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("↑")
                                                .on_click({
                                                    let id = up_group_id.clone();
                                                    let entity = entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.move_group_order(
                                                                id.clone(),
                                                                -1,
                                                                cx,
                                                            );
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-down-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("↓")
                                                .on_click({
                                                    let id = down_group_id.clone();
                                                    let entity = entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.move_group_order(id.clone(), 1, cx);
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-edit-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("改")
                                                .on_click({
                                                    let id = edit_group_id.clone();
                                                    let entity = suffix_entity.clone();
                                                    move |_, window, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.begin_edit_group(
                                                                id.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-ungroup-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("解除")
                                                .on_click({
                                                    let id = ungroup_id.clone();
                                                    let entity = suffix_entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.ungroup_tasks(id.clone(), cx);
                                                        });
                                                    }
                                                }),
                                        )
                                        .into_any_element()
                                })
                                .child(SidebarMenu::new().children(items)),
                        );
                    }
                    crate::task_groups::GroupedRow::Task { task: index } => {
                        ungrouped_indices.push(index);
                    }
                }
            }
            if !ungrouped_indices.is_empty() {
                let items: Vec<SidebarMenuItem> = ungrouped_indices
                    .iter()
                    .map(|&index| {
                        self.session_menu_item(index, search_hint(&self.sessions[index].id), cx)
                    })
                    .collect();
                grouped_sections.push(
                    SidebarGroup::new(format!("未分组 · {}", items.len()))
                        .child(SidebarMenu::new().children(items)),
                );
            }
        } else {
            display_indices.sort_by_key(|&index| {
                (!self.task_index.is_pinned(&self.sessions[index].id), index)
            });
            flat_session_items = display_indices
                .iter()
                .map(|&index| {
                    self.session_menu_item(index, search_hint(&self.sessions[index].id), cx)
                })
                .collect();
        }

        let mut workspace_items = Vec::new();
        if self.workspace_menu_open {
            let entity = cx.entity();
            workspace_items.push(
                SidebarMenuItem::new("打开文件夹…")
                    .id("workspace-open-folder")
                    .icon(IconName::Folder)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_workspace_directory(cx);
                    })),
            );
            workspace_items.push(
                SidebarMenuItem::new("项目与分组…")
                    .id("workspace-organization-panel")
                    .icon(IconName::Settings)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.workspace_menu_open = false;
                        if !this.projects_panel_open {
                            this.toggle_organization_panel(window, cx);
                        } else {
                            cx.notify();
                        }
                    })),
            );
            workspace_items.push(
                SidebarMenuItem::new("Worktrees…")
                    .id("workspace-worktrees")
                    .icon(IconName::Folder)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_worktree_panel_for_current_project(cx);
                    })),
            );
            for (index, workspace) in self.workspaces.iter().enumerate() {
                let active = workspace == &self.workspace;
                let target = workspace.clone();
                let mut item = SidebarMenuItem::new(workspace_display_name(workspace))
                    .id(format!("workspace-item-{index}"))
                    .icon(IconName::Folder)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_workspace(target.clone(), cx);
                    }));
                if !active {
                    let remove_target = workspace.clone();
                    let entity = entity.clone();
                    item = item.suffix(move |_window, _cx| {
                        Button::new(format!("workspace-remove-{index}"))
                            .ghost()
                            .compact()
                            .label("移除")
                            .tooltip("从最近打开中移除")
                            .on_click({
                                let remove_target = remove_target.clone();
                                let entity = entity.clone();
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    entity.update(cx, |this, cx| {
                                        this.remove_recent_workspace(&remove_target, cx);
                                    });
                                }
                            })
                    });
                }
                workspace_items.push(item);
            }
        }

        let mut filter_buttons: Vec<AnyElement> = Vec::new();
        for filter in SessionFilter::ALL {
            let active = self.session_filter == filter;
            let button = Button::new(format!("session-filter-{}", filter.label()))
                .compact()
                .label(filter.label());
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
            };
            filter_buttons.push(
                button
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session_filter = filter;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        let grouped_view_active = self.grouped_view_enabled;
        let group_toggle = Button::new("session-grouped-view-toggle")
            .compact()
            .label("分组")
            .tooltip("按分组显示会话（可拖拽排序）");
        let group_toggle = if grouped_view_active {
            group_toggle
                .secondary()
                .bg(rgb(palette.accent))
                .text_color(rgb(palette.ink))
        } else {
            group_toggle.ghost()
        };
        filter_buttons.push(
            group_toggle
                .on_click(cx.listener(|this, _, _, cx| {
                    this.grouped_view_enabled = !this.grouped_view_enabled;
                    cx.notify();
                }))
                .into_any_element(),
        );
        let organization_panel: Option<AnyElement> = if self.projects_panel_open {
            Some(render_organization_panel(self, cx))
        } else {
            None
        };

        let mut sidebar = Sidebar::new("nibi-sidebar")
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(sidebar_collapsed)
            .w(px(256.))
            .bg(rgb(palette.sidebar))
            .header(
                SidebarHeader::new().child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size_7()
                                        .flex_shrink_0()
                                        .rounded(px(7.))
                                        .bg(rgb(palette.brand))
                                        .text_color(rgb(palette.primary_foreground))
                                        .child(Icon::new(IconName::GalleryVerticalEnd)),
                                )
                                .when(!sidebar_collapsed, |this| {
                                    this.child(
                                        v_flex()
                                            .flex_1()
                                            .overflow_hidden()
                                            .child(div().font_bold().child("NIBI"))
                                            .child(
                                                div()
                                                    .text_size(ui_px(11.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(self.tr("sidebar.native_shell")),
                                            ),
                                    )
                                    .child(
                                        Button::new("new-session")
                                            .ghost()
                                            .icon(IconName::Plus)
                                            .tooltip(self.tr("sidebar.new_task"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_new_session(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("subagent-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Bot)
                                            .tooltip(self.tr("sidebar.subagents"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_subagent_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("attachment-panel-toggle")
                                            .ghost()
                                            .icon(IconName::FileText)
                                            .tooltip(self.tr("sidebar.attachments"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_attachment_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("artifact-panel-toggle")
                                            .ghost()
                                            .icon(IconName::File)
                                            .tooltip(self.tr("sidebar.artifacts"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_artifact_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Network)
                                            .tooltip(self.tr("sidebar.workflows"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_workflow_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("automations-view-sidebar-toggle")
                                            .ghost()
                                            .icon(IconName::Inbox)
                                            .tooltip(self.tr("sidebar.automations"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_automations_view(cx);
                                            })),
                                    )
                                }),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.session_search)
                                            .aria_label(self.tr("a11y.session_search"))
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(30.)),
                                    ),
                            )
                            .child(h_flex().w_full().gap_1().children(filter_buttons))
                        }),
                ),
            );
        if !workspace_items.is_empty() {
            sidebar = sidebar.child(
                SidebarGroup::new(self.tr("sidebar.workspace"))
                    .child(SidebarMenu::new().children(workspace_items)),
            );
        }
        let session_header = if self.session_filter != SessionFilter::All {
            format!(
                "会话 · {} · {visible_session_count}/{}",
                self.session_filter.label(),
                self.sessions.len()
            )
        } else if search_query.is_empty() {
            format!("会话 · {}", self.sessions.len())
        } else {
            format!("会话 · {visible_session_count}/{}", self.sessions.len())
        };
        if grouped_active {
            sidebar = sidebar.children(grouped_sections);
        } else {
            let mut session_group = SidebarGroup::new(session_header)
                .child(SidebarMenu::new().children(flat_session_items));
            if self.session_filter == SessionFilter::Archived {
                let entity = cx.entity();
                session_group = session_group.suffix(move |_, _| {
                    Button::new("delete-all-archived-open")
                        .ghost()
                        .compact()
                        .label("删除全部归档…")
                        .disabled(archived_session_count == 0 || delete_archived_busy)
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |app, cx| {
                                    app.request_delete_all_archived(cx);
                                });
                            }
                        })
                        .into_any_element()
                });
            }
            sidebar = sidebar.child(session_group);
        }
        let creation_items: Vec<SidebarMenuItem> = self
            .worktree_creations
            .iter()
            .filter(|creation| {
                crate::worktree::same_path_resolved(
                    Path::new(creation.workspace_path.as_str()),
                    &self.workspace,
                )
            })
            .map(|creation| {
                let id = creation.id.clone();
                let active = self.worktree_active_creation.as_deref() == Some(creation.id.as_str());
                SidebarMenuItem::new(creation_sidebar_label(creation))
                    .id(format!("worktree-creation-{}", creation.id))
                    .icon(IconName::Folder)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view_worktree_creation(id.clone(), cx);
                    }))
            })
            .collect();
        if !creation_items.is_empty() {
            sidebar = sidebar.child(
                SidebarGroup::new(format!("Worktree 创建 · {}", creation_items.len()))
                    .child(SidebarMenu::new().children(creation_items)),
            );
        }
        let sidebar = sidebar.footer(
            SidebarFooter::new().child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("sidebar-terminal-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::SquareTerminal)
                            .tooltip(self.tr("sidebar.terminal"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_side_terminal(window, cx);
                            })),
                    )
                    .child(
                        Button::new("sidebar-browser-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::Globe)
                            .tooltip(self.tr("sidebar.browser"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_browser_panel(window, cx);
                            })),
                    )
                    .child(
                        Button::new("account-panel-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::CircleUser)
                            .tooltip(self.tr("sidebar.account"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_account_panel(cx);
                            })),
                    )
                    .when(!sidebar_collapsed, |this| {
                        this.child(
                            v_flex()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    Button::new("workspace-switcher")
                                        .ghost()
                                        .icon(IconName::Folder)
                                        .label(workspace_name)
                                        .tooltip(self.tr("sidebar.workspace_switch"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace_menu_open = !this.workspace_menu_open;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(kernel_footer),
                                ),
                        )
                    }),
            ),
        );

        let onboarding_overlay: Option<AnyElement> = self.workspace_onboarding.then(|| {
            let locale = self.locale;
            let fallback_name = workspace_display_name(&self.workspace);
            let default_path = self.workspace.to_string_lossy().into_owned();
            let selected_path = self
                .onboarding_pending_workspace
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| default_path.clone());
            let step = self.onboarding_step;
            let on = self.tr("settings.on");
            let off = self.tr("settings.off");
            let on_off = |enabled: bool| if enabled { on } else { off };
            let step_label = crate::i18n::format(
                locale,
                "onboarding.step_indicator",
                &[("step", &(step.min(1) + 1).to_string()), ("total", "2")],
            );
            let mut body = v_flex()
                .w(px(560.))
                .gap_3()
                .p_8()
                .rounded(px(16.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_size(ui_px(22.)).font_bold().child(self.tr(
                            if step == 0 {
                                "onboarding.title"
                            } else {
                                "onboarding.preferences_title"
                            },
                        )))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(step_label),
                                )
                                .child(
                                    Button::new("onboarding-close")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("onboarding.close"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_onboarding(cx);
                                        })),
                                ),
                        ),
                );
            if step == 0 {
                body = body
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.description")),
                    )
                    .child(
                        Button::new("onboarding-pick-folder")
                            .primary()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(self.tr("onboarding.pick_folder"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding_pick_workspace(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-use-default")
                            .ghost()
                            .compact()
                            .label(self.tr("onboarding.skip"))
                            .tooltip(crate::i18n::format(
                                locale,
                                "onboarding.skip_tooltip",
                                &[("workspace", fallback_name.as_str())],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding_use_default(cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.hint")),
                    );
            } else {
                body = body
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.preferences_description")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(crate::i18n::format(
                                locale,
                                "onboarding.workspace_ready",
                                &[("workspace", selected_path.as_str())],
                            )),
                    )
                    .child(
                        Button::new("onboarding-cycle-occupation")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.occupation_label",
                                &[("value", self.onboarding_occupation_label())],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_onboarding_occupation(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-memory")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.memory_label",
                                &[("state", on_off(self.onboarding_memory_enabled))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_onboarding_memory(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-proactive")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.proactive_label",
                                &[(
                                    "state",
                                    on_off(self.onboarding_proactive_suggestions_enabled),
                                )],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_onboarding_proactive(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-notifications")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_notifications",
                                &[("state", on_off(self.settings.task_notification_enabled))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_task_notifications(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-keep-awake")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_keep_awake",
                                &[("state", on_off(self.settings.keep_awake_while_running))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_keep_awake(cx);
                            })),
                    );
                if cfg!(any(target_os = "windows", target_os = "linux")) {
                    body = body.child(
                        Button::new("onboarding-toggle-close-to-tray")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_close_to_tray",
                                &[("state", on_off(self.settings.close_to_tray_on_windows))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_close_to_tray(cx);
                            })),
                    );
                }
                if let Some(notice) = self.onboarding_record_notice.clone() {
                    body = body.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(notice),
                    );
                }
                body = body.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("onboarding-back")
                                .ghost()
                                .compact()
                                .label(self.tr("onboarding.back"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_back(cx);
                                })),
                        )
                        .child(
                            Button::new("onboarding-finish")
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label(self.tr("onboarding.finish"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_finish(cx);
                                })),
                        ),
                );
            }
            h_flex()
                .id("workspace-onboarding")
                .role(Role::Dialog)
                .aria_label(self.tr("onboarding.title"))
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(rgb(palette.paper))
                .child(body)
                .into_any_element()
        });

        let about_overlay: Option<AnyElement> = self.about_open.then(|| {
            let about = &self.about_info;
            let year = about.copyright_year.to_string();
            let mut details = v_flex()
                .gap_1()
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(16.))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.version",
                            &[("version", about.version.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.copyright",
                            &[("year", year.as_str())],
                        )),
                );
            if crate::about::optimized_for_apple_silicon() {
                details = details.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("about.optimized_for_apple_silicon")),
                );
            }
            details = details
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.commit",
                            &[("commit", about.commit.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.build_time",
                            &[("time", about.build_time.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.environment",
                            &[("env", about.environment.as_str())],
                        )),
                );
            h_flex()
                .id("about-overlay")
                .role(Role::Dialog)
                .aria_label(self.tr("about.title"))
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .child(
                    v_flex()
                        .w(px(360.))
                        .gap_3()
                        .p_6()
                        .rounded(px(14.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(15.))
                                .child(self.tr("about.title")),
                        )
                        .child(details)
                        .child(
                            h_flex().justify_end().child(
                                Button::new("about-ok")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("about.ok"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_about(cx);
                                    })),
                            ),
                        ),
                )
                .into_any_element()
        });

        let share_overlay: Option<AnyElement> = self
            .share_panel_open
            .then(|| self.render_share_overlay(palette, cx));
        let external_import_overlay: Option<AnyElement> = self
            .external_import_open
            .then(|| self.render_external_import_overlay(palette, cx));
        let preinstalled_tools_overlay: Option<AnyElement> = self
            .preinstalled_tools_open
            .then(|| self.render_preinstalled_tools_overlay(palette, cx));
        let resource_manager_overlay: Option<AnyElement> = self
            .resource_manager
            .open
            .then(|| self.render_resource_manager_overlay(palette, cx));
        let trajectory_overlay: Option<AnyElement> = self
            .trajectory_viewer
            .open
            .then(|| self.render_trajectory_overlay(palette, cx));
        let feedback_overlay: Option<AnyElement> = self
            .feedback_center
            .open
            .then(|| self.render_feedback_overlay(palette, cx));
        let update_topbar_entry = self.render_update_topbar_entry(palette, cx);
        let post_update_banner = self.render_post_update_banner(palette, cx);
        let update_hover_popover = self.render_update_hover_popover(palette, cx);
        let update_dialog_overlay = self.render_update_dialog_overlay(palette, cx);
        let post_update_notes_overlay = self.render_post_update_notes_overlay(palette, cx);
        let force_update_overlay = self.render_force_update_overlay(palette, cx);
        let cua_indicator_overlay = self.render_cua_indicator_overlay(palette, window, cx);

        h_flex()
            .id("app-root")
            .role(Role::Application)
            .aria_label("NIBI Desktop")
            .relative()
            .size_full()
            .capture_key_down(cx.listener(
                |this, event: &gpui_kit::KeyDownEvent, _window, cx| {
                    this.handle_shortcut_recording_key(event, cx);
                },
            ))
            .on_mouse_move(cx.listener(
                |this, event: &MouseMoveEvent, window, cx| {
                    this.handle_terminal_resize_drag(event, window.viewport_size(), cx);
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.end_terminal_resize_drag(cx);
                }),
            )
            .bg(rgb(palette.paper))
            .text_color(rgb(palette.ink))
            .child(
                div()
                    .id("sidebar-region")
                    .role(Role::Navigation)
                    .aria_label(self.tr("a11y.sidebar"))
                    .h_full()
                    .flex_shrink_0()
                    .child(sidebar),
            )
            .child(
                v_flex()
                    .id("main-workspace")
                    .role(Role::Main)
                    .aria_label(self.tr("a11y.main"))
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .on_drop(cx.listener(
                        |this, paths: &gpui_kit::ExternalPaths, _, cx| {
                            this.attach_dropped_paths(paths.0.iter().cloned().collect(), cx);
                        },
                    ))
                    .drag_over::<gpui_kit::ExternalPaths>(move |style, _, _, _| {
                        style.bg(rgb(palette.accent))
                    })
                    .when(!cfg!(target_os = "macos"), |this| {
                        this.child(
                            h_flex()
                                .id("app-menu-bar-region")
                                .h(px(28.))
                                .flex_shrink_0()
                                .items_center()
                                .px_2()
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(self.app_menu_bar.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .id("topbar-region")
                            .role(Role::Toolbar)
                            .aria_label(self.tr("a11y.topbar"))
                            .h(px(56.))
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .px_5()
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .child(
                                SidebarToggleButton::new()
                                    .collapsed(sidebar_collapsed)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar_collapsed = !this.sidebar_collapsed;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .min_w_0()
                                    .child(div().font_bold().child("NIBI-Client"))
                                    .child(div().text_color(rgb(palette.ink_subtle)).child("/"))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(selected_title),
                                    ),
                            )
                            .child(
                                Button::new("automations-view-topbar-toggle")
                                    .ghost()
                                    .compact()
                                    .label(if self.automations_view_open {
                                        "返回会话"
                                    } else {
                                        "自动化"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_automations_view(cx);
                                    })),
                            )
                            .child(div().flex_1())
                            .when(show_session_actions, |this| {
                                this.child(
                                    Button::new("compact-session")
                                        .ghost()
                                        .compact()
                                        .label("压缩")
                                        .tooltip("压缩上下文")
                                        .disabled(!can_compact_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.compact_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("retry-last-turn")
                                        .ghost()
                                        .compact()
                                        .label(if retrying_turn {
                                            "重试中…"
                                        } else if retry_confirm {
                                            "确认重试"
                                        } else {
                                            "重试"
                                        })
                                        .tooltip("回退最后一条助手回复并用原输入重试")
                                        .disabled(!can_retry_turn)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.retry_last_turn(cx);
                                        })),
                                )
                                .child(
                                    Button::new("edit-last-query")
                                        .ghost()
                                        .compact()
                                        .label("编辑上一条")
                                        .tooltip("把最后一条用户输入载入输入框并重发")
                                        .disabled(!can_edit_query)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_last_query(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("quote-selection")
                                        .ghost()
                                        .compact()
                                        .label("引用选区")
                                        .tooltip("把会话中选中的文字作为引用加入下一条消息")
                                        .disabled(!can_quote_selection)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.quote_selection(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("copy-latest-reply")
                                        .ghost()
                                        .compact()
                                        .label("复制回复")
                                        .tooltip("复制最后一条助手回复")
                                        .disabled(!can_copy_reply)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(text) = latest_reply_for_copy.clone() {
                                                this.copy_latest_reply(text, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("export-conversation")
                                        .ghost()
                                        .compact()
                                        .label("导出")
                                        .tooltip("导出会话为 Markdown 文件")
                                        .disabled(!can_edit_session || sending)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_conversation_markdown(cx);
                                        })),
                                )
                                .child(
                                    Button::new("share-conversation")
                                        .ghost()
                                        .compact()
                                        .label("分享")
                                        .tooltip("创建会话分享链接或导入分享")
                                        .disabled(deleting)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_share_panel(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("restart-session")
                                        .ghost()
                                        .compact()
                                        .label(if restarting {
                                            "重启中…"
                                        } else if restart_confirm {
                                            "确认重启"
                                        } else {
                                            "重启"
                                        })
                                        .tooltip("重启当前会话运行实例")
                                        .disabled(!can_restart_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.restart_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("fork-assistant")
                                        .ghost()
                                        .compact()
                                        .label(if forking { "分叉中…" } else { "分叉" })
                                        .tooltip("从最后一条助手回复分叉新会话")
                                        .disabled(!can_fork)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fork_session(cx);
                                        })),
                                )
                                .when(self.worktree_support_available, |this| {
                                    this.child(
                                        Button::new("fork-assistant-worktree")
                                            .ghost()
                                            .compact()
                                            .label(if forking {
                                                "分叉中…"
                                            } else {
                                                "分叉到 worktree"
                                            })
                                            .tooltip("从最后一条助手回复分叉到新的 Git worktree")
                                            .disabled(!can_fork)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.fork_session_to_worktree(cx);
                                            })),
                                    )
                                })
                                .when(has_feedback_target, |this| {
                                    let liked = feedback_current.as_deref() == Some("like");
                                    let disliked =
                                        feedback_current.as_deref() == Some("dislike");
                                    this.child(
                                        Button::new("assistant-feedback-like")
                                            .ghost()
                                            .compact()
                                            .label(if liked { "已赞" } else { "赞" })
                                            .tooltip("赞这条助手回复")
                                            .disabled(!can_feedback)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_assistant_feedback("like", cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("assistant-feedback-dislike")
                                            .ghost()
                                            .compact()
                                            .label(if disliked { "已踩" } else { "踩" })
                                            .tooltip("踩这条助手回复")
                                            .disabled(!can_feedback)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.set_assistant_feedback("dislike", cx);
                                            })),
                                    )
                                })
                                .when_some(goal_action, |this, (id, label, allowed)| {
                                    let toggle_goal = can_edit_session
                                        && allowed
                                        && !sending
                                        && !stopping;
                                    let pause = id == "pause-goal";
                                    this.child(
                                        Button::new(id)
                                            .ghost()
                                            .compact()
                                            .label(label)
                                            .disabled(!toggle_goal)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if pause {
                                                    this.pause_goal(cx);
                                                } else {
                                                    this.resume_goal(cx);
                                                }
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("pin-session")
                                        .ghost()
                                        .compact()
                                        .label(if selected_pinned {
                                            "取消置顶"
                                        } else {
                                            "置顶"
                                        })
                                        .disabled(!can_edit_session || sending || stopping)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_pin_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("unread-session")
                                        .ghost()
                                        .compact()
                                        .label(if selected_unread {
                                            "标记已读"
                                        } else {
                                            "标记未读"
                                        })
                                        .disabled(!can_edit_session || sending || stopping)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_unread_selected(cx);
                                        })),
                                )
                                .child(
                                    Button::new("archive-session")
                                        .ghost()
                                        .compact()
                                        .label(if selected_archived {
                                            "取消归档"
                                        } else {
                                            "归档"
                                        })
                                        .disabled(!can_edit_session || sending || stopping)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_archive_session(cx);
                                        })),
                                )
                                .child(
                                    Button::new("rename-session")
                                        .ghost()
                                        .compact()
                                        .label("重命名")
                                        .disabled(!can_edit_session)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_rename(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("delete-session")
                                        .ghost()
                                        .compact()
                                        .label(if deleting { "删除中…" } else { "删除" })
                                        .disabled(!can_delete_session)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rename_mode = false;
                                            this.delete_confirm = !this.delete_confirm;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("provider-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.provider"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_provider_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.usage"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_usage_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.debug"))
                                    .tooltip("会话诊断")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_debug_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("plans-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.plans"))
                                    .tooltip("历史计划")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_plans_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.files"))
                                    .tooltip("工作区文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_file_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("browser-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.browser"))
                                    .tooltip(self.tr("sidebar.browser"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_browser_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("git-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.git"))
                                    .tooltip("工作区 Git 仓库")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_git_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("terminal-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.terminal"))
                                    .tooltip("底部终端")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_terminal_panel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("changes-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.changes"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_changes_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-panel-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.resources"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_resource_panel(cx);
                                    })),
                            )
                            .child(
                                Button::new("settings-toggle")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("topbar.settings"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_settings_menu(window, cx);
                                    })),
                            )
                            .when(kernel_failed, |this| {
                                this.child(
                                    Button::new("reconnect-kernel")
                                        .secondary()
                                        .compact()
                                        .label(self.tr("topbar.reconnect"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reconnect_kernel(cx);
                                        })),
                                )
                            })
                            .when_some(update_topbar_entry, |this, pill| this.child(pill))
                            .child(
                                Button::new("theme-toggle")
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Palette)
                                    .accessibility_label(self.tr("a11y.theme_toggle"))
                                    .tooltip(theme_tooltip)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_theme_preference(cx);
                                    })),
                            )
                            .child(
                                h_flex()
                                    .id("status-notice")
                                    .role(Role::Status)
                                    .aria_label(status_text.clone())
                                    .gap_2()
                                    .items_center()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(999.))
                                    .bg(rgb(palette.accent))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .child(div().size_2().rounded(px(999.)).bg(rgb(dot_color)))
                                    .child(
                                        div()
                                            .max_w(px(420.))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(status_text),
                                    ),
                            ),
                    )
                    .when_some(post_update_banner, |this, banner| this.child(banner))
                    .when(rename_mode, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_2()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.accent))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.card))
                                        .px_2()
                                        .py_1()
                                        .child(
                                            Textarea::new(&self.rename_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(34.)),
                                        ),
                                )
                                .child(
                                    Button::new("rename-save")
                                        .primary()
                                        .compact()
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .label("保存")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_rename(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("rename-cancel")
                                        .secondary()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.rename_mode = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when(delete_confirm, |this| {
                        let confirm_archived = selected_archived;
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_2()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.error_bg))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(ui_px(12.))
                                        .text_color(rgb(palette.error))
                                        .child(if confirm_archived {
                                            format!(
                                                "确认永久删除归档会话「{delete_title}」？此操作会删除会话数据与文件且不可恢复。"
                                            )
                                        } else {
                                            format!(
                                                "确认删除会话「{delete_title}」？此操作会关闭会话并将其软删除。"
                                            )
                                        }),
                                )
                                .child(
                                    Button::new("delete-cancel")
                                        .secondary()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.delete_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("delete-confirm")
                                        .secondary()
                                        .compact()
                                        .label(if confirm_archived {
                                            "预览并永久删除"
                                        } else {
                                            "确认删除"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if confirm_archived {
                                                this.preview_session_deletion(cx);
                                            } else {
                                                this.delete_selected_session(cx);
                                            }
                                        })),
                                ),
                        )
                    })
                    .when_some(deletion_panel, |this, panel| this.child(panel))
                    .when(delete_archived_confirm, |this| {
                        this.child(
                            h_flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap_2()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.error_bg))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(ui_px(12.))
                                        .text_color(rgb(palette.error))
                                        .child(format!(
                                            "确认删除全部 {archived_session_count} 个归档会话？此操作会逐个关闭并永久删除会话数据，不可恢复。"
                                        )),
                                )
                                .child(
                                    Button::new("delete-all-archived-cancel")
                                        .secondary()
                                        .compact()
                                        .label("取消")
                                        .disabled(delete_archived_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_delete_all_archived(cx);
                                        })),
                                )
                                .child(
                                    Button::new("delete-all-archived-confirm")
                                        .secondary()
                                        .compact()
                                        .label(if delete_archived_busy {
                                            "删除中…"
                                        } else {
                                            "确认全部删除"
                                        })
                                        .disabled(delete_archived_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.delete_all_archived_sessions(cx);
                                        })),
                                ),
                        )
                    })
                    .when_some(status_notice, |this, notice| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .px_5()
                                .py_2()
                                .bg(rgb(palette.error_bg))
                                .border_b_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .text_color(rgb(palette.error))
                                        .child(notice),
                                ),
                        )
                    })
                    .when_some(organization_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(settings_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(resources_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(usage_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(account_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(subagent_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(attachment_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(file_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(git_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(storage_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(debug_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(plans_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(artifact_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(workflow_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(changes_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(provider_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(context_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when(self.automations_view_open, |this| {
                        this.child(self.render_automations_view(palette, window, cx))
                    })
                    .when(!self.automations_view_open, |this| {
                        this.child(
                        div()
                            .id("conversation-scroll")
                            .role(Role::Document)
                            .aria_label(self.tr("a11y.conversation"))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(
                                div()
                                    .max_w(px(820.))
                                    .w_full()
                                    .mx_auto()
                                    .px_6()
                                    .py_8()
                                    .when(has_older_rows || loading_older, |this| {
                                        this.child(
                                            h_flex()
                                                .justify_center()
                                                .pb_4()
                                                .child(
                                                    Button::new("load-older-messages")
                                                        .secondary()
                                                        .compact()
                                                        .label(if loading_older {
                                                            "加载中…"
                                                        } else {
                                                            "加载更早消息"
                                                        })
                                                        .disabled(loading_older)
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.load_older_messages(cx);
                                                            },
                                                        )),
                                                ),
                                        )
                                    })
                                    .child({
                                        let app_entity = cx.entity().downgrade();
                                        TextView::new(&self.conversation)
                                            .selectable(true)
                                            .stream_fade(true)
                                            .on_link_click(move |url, _, window, cx| {
                                                let url = url.to_string();
                                                if let Some(entity) = app_entity.upgrade() {
                                                    entity.update(cx, |app, cx| {
                                                        app.open_message_link(&url, window, cx);
                                                    });
                                                }
                                            })
                                    }),
                            ),
                    )
                    })
                    .when(!interaction_panels.is_empty(), |this| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                v_flex()
                                    .gap_2()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .children(interaction_panels),
                            ),
                        )
                    })
                    .when_some(goal_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(plan_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(queue_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when_some(background_panel, |this, panel| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                div()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .child(panel),
                            ),
                        )
                    })
                    .when(!status_banners.is_empty(), |this| {
                        this.child(
                            div().flex_shrink_0().px_6().pt_3().child(
                                v_flex()
                                    .gap_2()
                                    .w_full()
                                    .max_w(px(820.))
                                    .mx_auto()
                                    .children(status_banners),
                            ),
                        )
                    })
                    .when(!self.automations_view_open, |this| {
                        this.child(
                        div().flex_shrink_0().px_6().pb_5().pt_3().child(
                            div()
                                .w_full()
                                .max_w(px(820.))
                                .mx_auto()
                                .rounded(px(14.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .p_3()
                                .capture_key_down(cx.listener(
                                    |this,
                                     event: &gpui_kit::KeyDownEvent,
                                     window,
                                     cx| {
                                        if this.handle_composer_paste_key(event, window, cx)
                                            || this.handle_prompt_history_key(event, window, cx)
                                        {
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .child(
                                    v_flex()
                                        .gap_2()
                                        .when(editing_composer_active, |this| {
                                            let edit_banner = if editing_queue_active {
                                                "正在编辑队列项 · 发送后将更新排队内容"
                                            } else {
                                                "正在编辑上一条输入 · 发送后将回退该轮并重发"
                                            };
                                            this.child(
                                                h_flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .p_2()
                                                    .rounded(px(8.))
                                                    .bg(rgb(palette.accent))
                                                    .child(
                                                        div()
                                                            .text_size(ui_px(11.))
                                                            .text_color(rgb(palette.ink))
                                                            .child(edit_banner),
                                                    )
                                                    .child(
                                                        Button::new("edit-cancel")
                                                            .ghost()
                                                            .compact()
                                                            .label("取消编辑")
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.cancel_edit_query(
                                                                        window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                        })
                                        .when_some(slash_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when_some(mention_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when_some(model_picker_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when_some(worktree_ref_panel, |this, panel| {
                                            this.child(panel)
                                        })
                                        .when(!attachment_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(attachment_chips),
                                            )
                                        })
                                        .when(!additional_directory_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(additional_directory_chips),
                                            )
                                        })
                                        .when(!quote_chips.is_empty(), move |this| {
                                            this.child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_2()
                                                    .children(quote_chips),
                                            )
                                        })
                                        .when_some(quote_comment_editor, |this, editor| {
                                            this.child(editor)
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .items_center()
                                                        .min_w_0()
                                                        .child(
                                                            Button::new("attach-files")
                                                                .ghost()
                                                                .compact()
                                                                .label("附件")
                                                                .tooltip("添加附件")
                                                                .disabled(sending || stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.attach_files(cx);
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("paste-clipboard")
                                                                .ghost()
                                                                .compact()
                                                                .label("粘贴")
                                                                .tooltip("粘贴剪贴板中的图片或文件")
                                                                .disabled(sending || stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.paste_clipboard_attachments(
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                        .when(draft_mode, |this| {
                                                            this.child(
                                                                Button::new("attach-directories")
                                                                    .ghost()
                                                                    .compact()
                                                                    .label("附加目录")
                                                                    .tooltip("为新会话添加附加工作目录")
                                                                    .disabled(sending || stopping)
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.attach_directories(
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                        })
                                                        .when(draft_worktree_available, |this| {
                                                            let ref_label =
                                                                draft_worktree_ref_label.clone();
                                                            this.child(
                                                                Button::new("worktree-toggle")
                                                                    .ghost()
                                                                    .compact()
                                                                    .label(if draft_worktree_enabled {
                                                                        "✓ worktree"
                                                                    } else {
                                                                        "worktree"
                                                                    })
                                                                    .tooltip("在独立的 Git worktree 中运行此任务")
                                                                    .disabled(sending || stopping)
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.toggle_draft_worktree(cx);
                                                                        },
                                                                    )),
                                                            )
                                                            .when(draft_worktree_enabled, |this| {
                                                                this.child(
                                                                    Button::new("worktree-ref-picker")
                                                                        .ghost()
                                                                        .compact()
                                                                        .label(format!(
                                                                            "起点 · {}",
                                                                            truncate_chars(
                                                                                &ref_label, 24
                                                                            )
                                                                        ))
                                                                        .tooltip("选择新 worktree 的起点分支")
                                                                        .disabled(sending || stopping)
                                                                        .on_click(cx.listener(
                                                                            |this, _, _, cx| {
                                                                                this.toggle_worktree_ref_menu(
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        )),
                                                                )
                                                            })
                                                        })
                                                        .child(
                                                            Button::new("prompt-enhance")
                                                                .ghost()
                                                                .compact()
                                                                .label(if prompt_enhancing {
                                                                    "停止增强"
                                                                } else {
                                                                    "增强提示"
                                                                })
                                                                .tooltip("用模型润色当前草稿")
                                                                .disabled(
                                                                    sending
                                                                        || stopping
                                                                        || (!prompt_enhancing
                                                                            && composer_value
                                                                                .trim()
                                                                                .is_empty()),
                                                                )
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        if this.prompt_enhancing {
                                                                            this.cancel_prompt_enhance(cx);
                                                                        } else {
                                                                            this.start_prompt_enhance(
                                                                                window, cx,
                                                                            );
                                                                        }
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("model-picker")
                                                                .ghost()
                                                                .compact()
                                                                .label(format!(
                                                                    "模型 · {model_label}"
                                                                ))
                                                                .tooltip("切换模型")
                                                                .disabled(!model_picker_enabled)
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.models =
                                                                            load_model_catalog();
                                                                        this.model_menu_open =
                                                                            !this.model_menu_open;
                                                                        if this.model_menu_open {
                                                                            this.model_search.update(
                                                                                cx,
                                                                                |state, cx| {
                                                                                    state.set_value(
                                                                                        "", window, cx,
                                                                                    )
                                                                                },
                                                                            );
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .when(
                                                            !thought_buttons.is_empty(),
                                                            |this| {
                                                                this.child(
                                                                    div()
                                                                        .text_size(ui_px(11.))
                                                                        .text_color(rgb(
                                                                            palette.ink_subtle
                                                                        ))
                                                                        .child("思考"),
                                                                )
                                                                .children(thought_buttons)
                                                            },
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .text_size(ui_px(11.))
                                                                .text_color(rgb(
                                                                    palette.ink_subtle,
                                                                ))
                                                                .child("跟进"),
                                                        )
                                                        .children(followup_buttons)
                                                        .children(mode_buttons),
                                                ),
                                        )
                                        .child(
                                            Textarea::new(&self.composer)
                                                .aria_label(self.tr("a11y.composer"))
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(64.)),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    h_flex()
                                                        .gap_3()
                                                        .items_center()
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .text_size(ui_px(11.))
                                                                .text_color(rgb(
                                                                    palette.ink_subtle,
                                                                ))
                                                                .child(if sending {
                                                                    "正在发送…"
                                                                } else if !attachments_ready {
                                                                    "附件未就绪，暂不能发送 · Ctrl/Cmd+Enter 反转跟进方式"
                                                                } else if editing_queue_active {
                                                                    "Enter 保存队列修改 · Shift+Enter 换行"
                                                                } else if editing_query_active {
                                                                    "Enter 保存并重发 · Shift+Enter 换行"
                                                                } else {
                                                                    "Enter 发送 · Shift+Enter 换行"
                                                                }),
                                                        )
                                                        .when_some(goal_label, |this, label| {
                                                            this.child(
                                                                div()
                                                                    .max_w(px(240.))
                                                                    .overflow_hidden()
                                                                    .text_ellipsis()
                                                                    .text_size(ui_px(11.))
                                                                    .text_color(rgb(
                                                                        palette.ink_subtle,
                                                                    ))
                                                                    .child(label),
                                                            )
                                                        })
                                                        .when_some(plan_label, |this, label| {
                                                            this.child(
                                                                div()
                                                                    .text_size(ui_px(11.))
                                                                    .text_color(rgb(
                                                                        palette.ink_subtle,
                                                                    ))
                                                                    .child(label),
                                                            )
                                                        })
                                                        .when_some(usage_label, |this, label| {
                                                            this.child(
                                                                Button::new(
                                                                    "context-panel-toggle",
                                                                )
                                                                .ghost()
                                                                .compact()
                                                                .label(label)
                                                                .tooltip("查看上下文占用明细")
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.context_panel_open =
                                                                            !this.context_panel_open;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    h_flex()
                                                        .gap_2()
                                                        .items_center()
                                                        .when(can_stop, |this| {
                                                            this.child(
                                                                Button::new("stop")
                                                                    .secondary()
                                                                    .label(if stopping {
                                                                        "停止中…"
                                                                    } else {
                                                                        "停止"
                                                                    })
                                                                    .disabled(stopping)
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            this.stop_session(cx);
                                                                        },
                                                                    )),
                                                            )
                                                        })
                                                        .when(cua_composer_visible, |this| {
                                                            this.child(
                                                                Button::new("cua-composer-entry")
                                                                    .ghost()
                                                                    .compact()
                                                                    .label(cua_composer_label)
                                                                    .tooltip(if cua_composer_label == "电脑操控" {
                                                                        "打开 设置 → 电脑操控"
                                                                    } else {
                                                                        "Open Settings → Computer use"
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        |this, _, window, cx| {
                                                                            this.open_computer_use_settings(
                                                                                window, cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                        })
                                                        .child(
                                                            Button::new("send")
                                                                .primary()
                                                                .bg(rgb(palette.primary))
                                                                .text_color(rgb(
                                                                    palette.primary_foreground
                                                                ))
                                                                .disabled(!can_send)
                                                                .label(if sending {
                                                                    "发送中…"
                                                                } else if editing_queue_active {
                                                                    "保存队列修改"
                                                                } else if editing_query_active {
                                                                    "保存并重发"
                                                                } else {
                                                                    "发送"
                                                                })
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.send_message(
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        ),
                                ),
                        ),
                    )
                    })
                    .when_some(terminal_panel, |this, panel| this.child(panel)),
            )
            .when_some(side_terminal_overlay, |this, panel| {
                this.child(panel)
            })
            .when_some(browser_panel_overlay, |this, panel| {
                this.child(panel)
            })
            .when_some(onboarding_overlay, |this, overlay| this.child(overlay))
            .when_some(worktree_creation_overlay, |this, overlay| this.child(overlay))
            .when_some(worktree_panel_overlay, |this, panel| this.child(panel))
            .when_some(worktree_quit_overlay, |this, overlay| this.child(overlay))
            .when_some(about_overlay, |this, overlay| this.child(overlay))
            .when_some(cua_indicator_overlay, |this, overlay| this.child(overlay))
            .when_some(share_overlay, |this, overlay| this.child(overlay))
            .when_some(external_import_overlay, |this, overlay| this.child(overlay))
            .when_some(preinstalled_tools_overlay, |this, overlay| this.child(overlay))
            .when_some(resource_manager_overlay, |this, overlay| this.child(overlay))
            .when_some(trajectory_overlay, |this, overlay| this.child(overlay))
            .when_some(feedback_overlay, |this, overlay| this.child(overlay))
            .when_some(update_hover_popover, |this, overlay| this.child(overlay))
            .when_some(update_dialog_overlay, |this, overlay| this.child(overlay))
            .when_some(post_update_notes_overlay, |this, overlay| {
                this.child(overlay)
            })
            .when_some(force_update_overlay, |this, overlay| this.child(overlay))
    }
}

fn creation_sidebar_label(creation: &ManagedWorktreeCreation) -> String {
    let base = creation
        .prompt_text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| truncate_chars(text.lines().next().unwrap_or_default().trim(), 32))
        .unwrap_or_else(|| "分叉任务".to_owned());
    if creation.phase == CreationPhase::Failed {
        format!("{base} · 失败")
    } else {
        base
    }
}

fn group_color_hex(color: &str) -> u32 {
    match color {
        "red" => 0xdc2626,
        "orange" => 0xea580c,
        "yellow" => 0xca8a04,
        "green" => 0x16a34a,
        "blue" => 0x2563eb,
        "purple" => 0x7c3aed,
        _ => 0x9ca3af,
    }
}

fn render_organization_panel(app: &NibiDesktopApp, cx: &mut Context<NibiDesktopApp>) -> AnyElement {
    let palette = app.theme.palette();
    let editing_project = app.project_editing_id.is_some();
    let editing_group = app.group_editing_id.is_some();
    let mut children: Vec<AnyElement> = Vec::new();
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().child("项目与分组"))
            .child(div().flex_1())
            .child(
                Button::new("org-panel-close")
                    .ghost()
                    .compact()
                    .label("收起")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.projects_panel_open = false;
                        cx.notify();
                    })),
            )
            .into_any_element(),
    );
    if let Some(error) = app.organization_error.clone() {
        children.push(
            div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.error))
                .child(error)
                .into_any_element(),
        );
    }
    if let Some(notice) = app.organization_notice.clone() {
        children.push(
            div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.ink_subtle))
                .child(notice)
                .into_any_element(),
        );
    }

    // 项目区
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child("项目（多根工作区）"),
            )
            .child(
                Button::new("org-add-current-workspace")
                    .secondary()
                    .compact()
                    .label("添加当前工作区")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_current_workspace_as_project(cx);
                    })),
            )
            .child(
                Button::new("org-new-project")
                    .ghost()
                    .compact()
                    .label("新建项目")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_new_project(window, cx);
                    })),
            )
            .into_any_element(),
    );
    children.push(
        h_flex()
            .items_start()
            .gap_2()
            .child(
                v_flex()
                    .w(px(220.))
                    .gap_1()
                    .child(div().text_size(ui_px(11.)).child("项目名称"))
                    .child(
                        Textarea::new(&app.project_name_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(36.)),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .child("根目录（每行一个，第一行为主根）"),
                    )
                    .child(
                        Textarea::new(&app.project_roots_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(64.)),
                    ),
            )
            .child(
                Button::new("org-save-project")
                    .secondary()
                    .compact()
                    .label(if editing_project {
                        "保存修改"
                    } else {
                        "保存项目"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_project_form(window, cx);
                    })),
            )
            .child(
                Button::new("org-clear-project")
                    .ghost()
                    .compact()
                    .label("清空")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_project_form(window, cx);
                    })),
            )
            .into_any_element(),
    );
    if app.projects.is_empty() {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child("暂无项目；可把当前工作区添加为项目，或新建多根项目。")
                .into_any_element(),
        );
    } else {
        let mut project_rows: Vec<AnyElement> = Vec::new();
        let project_count = app.projects.len();
        for (index, project) in app.projects.iter().enumerate() {
            let project_id = project.project_id.clone();
            let roots: Vec<String> = project
                .roots
                .iter()
                .map(|root| root.root_path.clone())
                .collect();
            let is_editing = app.project_editing_id.as_deref() == Some(project_id.as_str());
            let pin_label = if project.pinned {
                "取消置顶"
            } else {
                "置顶"
            };
            let edit_id = project_id.clone();
            let pin_id = project_id.clone();
            let worktree_id = project_id.clone();
            let worktree_name = project.name.clone();
            let open_id = project_id.clone();
            let delete_id = project_id.clone();
            let up_id = project_id.clone();
            let down_id = project_id.clone();
            let row = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(if is_editing {
                    palette.accent
                } else {
                    palette.border
                }))
                .bg(rgb(palette.card))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                            "{}{}",
                            if project.pinned { "★ " } else { "" },
                            project.name
                        )))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("{} 个根", roots.len())),
                        )
                        .child(div().flex_1())
                        .when(index > 0, |this| {
                            this.child(
                                Button::new(format!("org-project-up-{project_id}"))
                                    .ghost()
                                    .compact()
                                    .label("↑")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_project_order(up_id.clone(), -1, cx);
                                    })),
                            )
                        })
                        .when(index + 1 < project_count, |this| {
                            this.child(
                                Button::new(format!("org-project-down-{project_id}"))
                                    .ghost()
                                    .compact()
                                    .label("↓")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_project_order(down_id.clone(), 1, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new(format!("org-project-edit-{project_id}"))
                                .ghost()
                                .compact()
                                .label("编辑")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_edit_project(edit_id.clone(), window, cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-pin-{project_id}"))
                                .ghost()
                                .compact()
                                .label(pin_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_project_pinned(pin_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-worktrees-{project_id}"))
                                .ghost()
                                .compact()
                                .label("Worktrees")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_worktree_panel(
                                        worktree_id.clone(),
                                        worktree_name.clone(),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-open-{project_id}"))
                                .ghost()
                                .compact()
                                .label("打开")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_project_root(open_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-delete-{project_id}"))
                                .ghost()
                                .compact()
                                .label("删除")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_project_by_id(delete_id.clone(), cx);
                                })),
                        ),
                );
            let row = if roots.is_empty() {
                row.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("（无根目录）"),
                )
            } else {
                row.children(roots.into_iter().map(|root| {
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(root)
                        .into_any_element()
                }))
            };
            project_rows.push(row.into_any_element());
        }
        children.push(v_flex().gap_2().children(project_rows).into_any_element());
    }

    // 分组区
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child("分组（拖拽任务或分组调整顺序）"),
            )
            .child(
                Button::new("org-new-group")
                    .ghost()
                    .compact()
                    .label("新建分组")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_new_group(window, cx);
                    })),
            )
            .into_any_element(),
    );
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                v_flex()
                    .w(px(220.))
                    .gap_1()
                    .child(div().text_size(ui_px(11.)).child("分组名称"))
                    .child(
                        Textarea::new(&app.group_title_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(36.)),
                    ),
            )
            .child(
                Button::new("org-group-color")
                    .secondary()
                    .compact()
                    .label(format!("颜色：{}", app.group_color))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_group_color(cx);
                    })),
            )
            .child(
                Button::new("org-save-group")
                    .secondary()
                    .compact()
                    .label(if editing_group {
                        "保存修改"
                    } else {
                        "保存分组"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_group_form(cx);
                    })),
            )
            .into_any_element(),
    );

    let mut group_rows: Vec<AnyElement> = Vec::new();
    let workspace_path = app.task_index.workspace_path().to_owned();
    for group_id in app.group_root_order() {
        let Some(group) = app.groups.group(&group_id).cloned() else {
            continue;
        };
        let group_drag = crate::app::actions::tasks::GroupNodeDrag {
            node: crate::task_groups::GroupNode::Group {
                group_id: group.id.clone(),
            },
            label: format!("分组：{}", group.title),
        };
        let drop_group_id = group.id.clone();
        let edit_group_id = group.id.clone();
        let ungroup_id = group.id.clone();
        let up_group_id = group.id.clone();
        let down_group_id = group.id.clone();
        let member_rows: Vec<&crate::task_groups::TaskGroupMember> = app
            .groups
            .members
            .iter()
            .filter(|member| member.group_id == group.id)
            .collect();
        let member_count = member_rows.len();
        let mut group_children: Vec<AnyElement> = Vec::new();
        group_children.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size_2()
                        .rounded(px(999.))
                        .bg(rgb(group_color_hex(&group.color))),
                )
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("{} · {}", group.title, member_count)),
                )
                .child(div().flex_1())
                .child(
                    Button::new(format!("org-group-up-{}", group.id))
                        .ghost()
                        .compact()
                        .label("↑")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_group_order(up_group_id.clone(), -1, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-down-{}", group.id))
                        .ghost()
                        .compact()
                        .label("↓")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_group_order(down_group_id.clone(), 1, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-edit-{}", group.id))
                        .ghost()
                        .compact()
                        .label("改")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.begin_edit_group(edit_group_id.clone(), window, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-ungroup-{}", group.id))
                        .ghost()
                        .compact()
                        .label("解除")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ungroup_tasks(ungroup_id.clone(), cx);
                        })),
                )
                .into_any_element(),
        );
        if member_rows.is_empty() {
            group_children.push(
                div()
                    .p_2()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("（空分组，可把任务拖到这里）")
                    .into_any_element(),
            );
        }
        for member in member_rows {
            let title = app
                .sessions
                .iter()
                .find(|session| session.id == member.task_id)
                .map(|session| session.title.clone())
                .unwrap_or_else(|| member.task_id.clone());
            let drag = crate::app::actions::tasks::GroupNodeDrag {
                node: crate::task_groups::GroupNode::Task {
                    task: crate::task_groups::GroupTaskRef {
                        host_id: "local".to_owned(),
                        workspace_path: member.workspace_path.clone(),
                        workspace_identity: member.workspace_identity.clone(),
                        task_id: member.task_id.clone(),
                    },
                },
                label: format!("任务：{title}"),
            };
            let drop_task_id = member.task_id.clone();
            let drop_task_group_id = group.id.clone();
            let remove_task_id = member.task_id.clone();
            group_children.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(rgb(palette.sidebar))
                    .id(format!("org-group-task-{}-{}", group.id, member.task_id))
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                            label: drag.label.clone(),
                        })
                    })
                    .child(div().text_size(ui_px(11.)).child(format!("⋮⋮ {title}")))
                    .child(div().flex_1())
                    .child(
                        Button::new(format!("org-group-remove-{}-{}", group.id, member.task_id))
                            .ghost()
                            .compact()
                            .label("移出")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_task_to_group(remove_task_id.clone(), None, cx);
                            })),
                    )
                    .on_drop(cx.listener(
                        move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                            this.drop_group_node_on_task(
                                drag,
                                drop_task_id.clone(),
                                Some(drop_task_group_id.clone()),
                                cx,
                            );
                        },
                    ))
                    .into_any_element(),
            );
        }
        let group_row = v_flex()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .id(format!("org-group-row-{}", group.id))
            .on_drag(group_drag, |drag, _, _, cx| {
                cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                    label: drag.label.clone(),
                })
            })
            .on_drop(cx.listener(
                move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                    this.drop_group_node_on_group(drag, drop_group_id.clone(), cx);
                },
            ))
            .children(group_children);
        group_rows.push(group_row.into_any_element());
    }
    if group_rows.is_empty() {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child("暂无分组；新建分组后可把会话拖入分组，或使用“移到分组”。")
                .into_any_element(),
        );
    } else {
        children.push(v_flex().gap_2().children(group_rows).into_any_element());
    }

    // 未分组任务
    let mut ungrouped: Vec<(String, String)> = app
        .sessions
        .iter()
        .filter(|session| {
            !app.task_index.is_archived(&session.id)
                && app.groups.parent_of(&workspace_path, &session.id).is_none()
        })
        .map(|session| (session.id.clone(), session.title.clone()))
        .collect();
    ungrouped.sort_by(|a, b| a.1.cmp(&b.1));
    children.push(
        div()
            .font_bold()
            .text_size(ui_px(13.))
            .child(format!("未分组任务（{}）", ungrouped.len()))
            .into_any_element(),
    );
    children.push(
        v_flex()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .on_drop(cx.listener(
                |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                    this.drop_group_node_to_root(drag, cx);
                },
            ))
            .when(ungrouped.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("（没有未分组任务；把任务拖到这里可移出分组）"),
                )
            })
            .children(ungrouped.into_iter().map(|(task_id, title)| {
                let drag = crate::app::actions::tasks::GroupNodeDrag {
                    node: crate::task_groups::GroupNode::Task {
                        task: crate::task_groups::GroupTaskRef {
                            host_id: "local".to_owned(),
                            workspace_path: workspace_path.clone(),
                            workspace_identity: None,
                            task_id: task_id.clone(),
                        },
                    },
                    label: format!("任务：{title}"),
                };
                let drop_task_id = task_id.clone();
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(rgb(palette.sidebar))
                    .id(format!("org-ungrouped-{task_id}"))
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                            label: drag.label.clone(),
                        })
                    })
                    .child(div().text_size(ui_px(11.)).child(format!("⋮⋮ {title}")))
                    .on_drop(cx.listener(
                        move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                            this.drop_group_node_on_task(drag, drop_task_id.clone(), None, cx);
                        },
                    ))
                    .into_any_element()
            }))
            .into_any_element(),
    );

    v_flex()
        .gap_2()
        .p_3()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.card))
        .children(children)
        .into_any_element()
}

const ARTIFACT_SERIES_COLORS: [u32; 8] = [
    0x2563eb, 0x16a34a, 0xd97706, 0xdc2626, 0x7c3aed, 0x0891b2, 0xdb2777, 0x4d7c0f,
];

fn artifact_series_color(index: usize) -> u32 {
    ARTIFACT_SERIES_COLORS[index % ARTIFACT_SERIES_COLORS.len()]
}

fn artifact_preset_heading(
    title: Option<&str>,
    description: Option<&str>,
    trailing: Option<String>,
    palette: &theme::Palette,
) -> Option<AnyElement> {
    if title.is_none() && description.is_none() && trailing.is_none() {
        return None;
    }
    Some(
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .when_some(title.map(str::to_owned), |this, title| {
                        this.child(div().font_bold().text_size(ui_px(12.)).child(title))
                    })
                    .when_some(trailing, |this, trailing| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(trailing),
                        )
                    }),
            )
            .when_some(description.map(str::to_owned), |this, description| {
                this.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(description),
                )
            })
            .into_any_element(),
    )
}

fn render_artifact_chart(model: &ChartModel, palette: &theme::Palette, key: &str) -> AnyElement {
    let mut children: Vec<AnyElement> = Vec::new();
    if let Some(heading) = artifact_preset_heading(
        model.title.as_deref(),
        model.description.as_deref(),
        Some(format!(
            "{} · {} 轴",
            model.chart_type.label(),
            model.scale.label()
        )),
        palette,
    ) {
        children.push(heading);
    }
    if !model.series.is_empty() {
        let mut legend_items: Vec<AnyElement> = Vec::new();
        for series in &model.series {
            let color = artifact_series_color(series.color_index);
            legend_items.push(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(8.)).h(px(8.)).rounded(px(4.)).bg(rgb(color)))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(match series.unit.as_deref() {
                                Some(unit) => format!("{}（{unit}）", series.label),
                                None => series.label.clone(),
                            }),
                    )
                    .into_any_element(),
            );
        }
        children.push(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(legend_items)
                .into_any_element(),
        );
    }
    let Some(domain) = model.domain.clone() else {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child("暂无数据。")
                .into_any_element(),
        );
        return v_flex()
            .gap_2()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .children(children)
            .into_any_element();
    };
    let mut summary_parts = vec![format!(
        "y {} ~ {}（{}）",
        domain.y_min,
        domain.y_max,
        model.scale.label()
    )];
    if let Some(baseline) = &model.baseline {
        summary_parts.push(format!("参考线 {} = {}", baseline.label, baseline.value));
    }
    summary_parts.push(format!("{} 个点", model.points.len()));
    children.push(
        div()
            .text_size(ui_px(10.))
            .text_color(rgb(palette.ink_subtle))
            .child(summary_parts.join(" · "))
            .into_any_element(),
    );
    let plot_model = model.clone();
    let grid_color = palette.border;
    let baseline_color = palette.error;
    children.push(
        div()
            .w_full()
            .h(px(220.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let left = f32::from(bounds.origin.x) + 12.0;
                        let top = f32::from(bounds.origin.y) + 12.0;
                        let right = f32::from(bounds.origin.x + bounds.size.width) - 12.0;
                        let bottom = f32::from(bounds.origin.y + bounds.size.height) - 20.0;
                        if right <= left || bottom <= top {
                            return;
                        }
                        let plot_w = right - left;
                        let plot_h = bottom - top;
                        for step in 0..=4 {
                            let t = step as f32 / 4.0;
                            let y = bottom - t * plot_h;
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(grid_color),
                            ));
                        }
                        let x_span = (domain.x_max - domain.x_min) as f32;
                        let map_x = |x: f64| -> f32 {
                            if x_span.abs() < f32::EPSILON {
                                left + plot_w / 2.0
                            } else {
                                left + ((x - domain.x_min) as f32 / x_span) * plot_w
                            }
                        };
                        let y_transform = |value: f64| -> f32 {
                            if matches!(plot_model.scale, ChartScale::Log) {
                                value.log10() as f32
                            } else {
                                value as f32
                            }
                        };
                        let y_min = y_transform(domain.y_min);
                        let y_max = y_transform(domain.y_max);
                        let y_span = y_max - y_min;
                        let map_y = |value: f64| -> f32 {
                            let t = if y_span.abs() < 1e-6 {
                                0.5
                            } else {
                                (y_transform(value) - y_min) / y_span
                            };
                            bottom - t.clamp(0.0, 1.0) * plot_h
                        };
                        if let Some(baseline) = &plot_model.baseline {
                            let y = map_y(baseline.value);
                            window.paint_quad(fill(
                                Bounds::new(point(px(left), px(y)), size(px(plot_w), px(1.0))),
                                rgb(baseline_color),
                            ));
                        }
                        if plot_model.chart_type == ChartType::Bar {
                            let count = plot_model.points.len().max(1) as f32;
                            let group_w = plot_w / count;
                            let series_count = plot_model.series.len().max(1) as f32;
                            let bar_w = (group_w * 0.7 / series_count).max(1.0);
                            for (point_index, chart_point) in plot_model.points.iter().enumerate() {
                                let group_left =
                                    left + point_index as f32 * group_w + group_w * 0.15;
                                for (series_index, value) in chart_point.values.iter().enumerate() {
                                    let Some(value) = value else {
                                        continue;
                                    };
                                    let x = group_left + series_index as f32 * bar_w;
                                    let y = map_y(*value);
                                    let height = (bottom - y).max(0.5);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(x), px(y)),
                                            size(px((bar_w - 1.0).max(1.0)), px(height)),
                                        ),
                                        rgb(artifact_series_color(series_index)),
                                    ));
                                }
                            }
                        } else {
                            for (series_index, series) in plot_model.series.iter().enumerate() {
                                let color = artifact_series_color(series.color_index);
                                if plot_model.chart_type == ChartType::Line {
                                    let mut builder = PathBuilder::stroke(px(2.0));
                                    if series_index % 2 == 1 {
                                        builder = builder.dash_array(&[px(6.), px(4.)]);
                                    }
                                    let mut started = false;
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            started = false;
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        if started {
                                            builder.line_to(point(px(x), px(y)));
                                        } else {
                                            builder.move_to(point(px(x), px(y)));
                                            started = true;
                                        }
                                    }
                                    if let Ok(path) = builder.build() {
                                        window.paint_path(path, rgb(color));
                                    }
                                }
                                if plot_model.chart_type == ChartType::Scatter
                                    || plot_model.points.len() <= 60
                                {
                                    let radius = if plot_model.chart_type == ChartType::Scatter {
                                        4.0
                                    } else {
                                        3.0
                                    };
                                    for chart_point in &plot_model.points {
                                        let Some(value) =
                                            chart_point.values.get(series_index).and_then(|v| *v)
                                        else {
                                            continue;
                                        };
                                        let x = map_x(chart_point.x);
                                        let y = map_y(value);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(px(x - radius), px(y - radius)),
                                                size(px(radius * 2.0), px(radius * 2.0)),
                                            ),
                                            rgb(color),
                                        ));
                                    }
                                }
                            }
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    );
    let first_label = model
        .points
        .first()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    let last_label = model
        .points
        .last()
        .map(|point| point.x_label.clone())
        .unwrap_or_default();
    children.push(
        h_flex()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(first_label),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} · {}",
                        model.x_label,
                        if model.x_numeric {
                            "数值轴"
                        } else {
                            "到达顺序"
                        }
                    )),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(last_label),
            )
            .into_any_element(),
    );
    let _ = key;
    v_flex()
        .gap_2()
        .p_2()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .children(children)
        .into_any_element()
}

fn render_artifact_preset_model(
    model: &ArtifactPresetModel,
    palette: &theme::Palette,
    key: &str,
) -> AnyElement {
    match model {
        ArtifactPresetModel::Chart(chart) => render_artifact_chart(chart, palette, key),
        ArtifactPresetModel::Table(table) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                table.title.as_deref(),
                table.description.as_deref(),
                Some(format!("{} 行", table.rows.len())),
                palette,
            ) {
                children.push(heading);
            }
            if table.rows.is_empty() {
                children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无数据。")
                        .into_any_element(),
                );
            } else {
                let mut header_cells: Vec<AnyElement> = Vec::new();
                for column in &table.columns {
                    header_cells.push(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .font_bold()
                            .child(column.label.clone())
                            .into_any_element(),
                    );
                }
                let mut row_elements: Vec<AnyElement> = Vec::new();
                row_elements.push(
                    h_flex()
                        .gap_2()
                        .p_1()
                        .rounded(px(4.))
                        .bg(rgb(palette.accent))
                        .children(header_cells)
                        .into_any_element(),
                );
                for row in table.rows.iter().take(200) {
                    let cells: Vec<AnyElement> = row
                        .cells
                        .iter()
                        .map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(10.))
                                .child(cell.clone())
                                .into_any_element()
                        })
                        .collect();
                    row_elements.push(
                        h_flex()
                            .gap_2()
                            .p_1()
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .children(cells)
                            .into_any_element(),
                    );
                }
                children.push(
                    div()
                        .id(format!("artifact-preset-table-{key}"))
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(v_flex().children(row_elements))
                        .into_any_element(),
                );
                if table.rows.len() > 200 {
                    children.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("仅显示前 200 行，共 {} 行。", table.rows.len()))
                            .into_any_element(),
                    );
                }
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Metrics(metrics) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                metrics.title.as_deref(),
                metrics.description.as_deref(),
                None,
                palette,
            ) {
                children.push(heading);
            }
            let tiles: Vec<AnyElement> = metrics
                .metrics
                .iter()
                .map(|tile| {
                    let value = tile.value.clone().unwrap_or_else(|| "—".to_owned());
                    v_flex()
                        .gap_1()
                        .p_2()
                        .w(px(150.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(tile.label.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_baseline()
                                .child(div().text_size(ui_px(16.)).font_bold().child(value))
                                .when_some(tile.unit.clone(), |this, unit| {
                                    this.child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(unit),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .collect();
            children.push(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(tiles)
                    .into_any_element(),
            );
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
        ArtifactPresetModel::Board(board) => {
            let mut children: Vec<AnyElement> = Vec::new();
            if let Some(heading) = artifact_preset_heading(
                board.title.as_deref(),
                board.description.as_deref(),
                Some(format!("{} 张卡片", board.card_count)),
                palette,
            ) {
                children.push(heading);
            }
            if board.card_count == 0 {
                children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("暂无数据。")
                        .into_any_element(),
                );
            } else {
                let columns: Vec<AnyElement> = board
                    .columns
                    .iter()
                    .map(|column| {
                        let mut column_children: Vec<AnyElement> = Vec::new();
                        for card in &column.cards {
                            let mut card_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(card.title.clone())
                                    .into_any_element(),
                            ];
                            for detail in &card.details {
                                card_children.push(
                                    h_flex()
                                        .gap_1()
                                        .items_baseline()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(detail.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_right()
                                                .text_size(ui_px(10.))
                                                .child(match detail.unit.as_deref() {
                                                    Some(unit) => {
                                                        format!("{} {}", detail.value, unit)
                                                    }
                                                    None => detail.value.clone(),
                                                }),
                                        )
                                        .into_any_element(),
                                );
                            }
                            column_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .children(card_children)
                                    .into_any_element(),
                            );
                        }
                        v_flex()
                            .w(px(180.))
                            .flex_none()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .bg(rgb(palette.accent))
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_baseline()
                                    .child(div().text_size(ui_px(11.)).font_bold().child(
                                        if column.other {
                                            "其他".to_owned()
                                        } else {
                                            column.id.clone()
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(column.cards.len().to_string()),
                                    ),
                            )
                            .children(column_children)
                            .into_any_element()
                    })
                    .collect();
                children.push(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(columns)
                        .into_any_element(),
                );
            }
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .children(children)
                .into_any_element()
        }
    }
}

fn render_attachment_preview_body(
    preview: &AttachmentPreview,
    element_id: &str,
    max_height: f32,
    palette: &crate::theme::Palette,
) -> Option<AnyElement> {
    match preview {
        AttachmentPreview::Image { image, .. } => Some(
            img(image.clone())
                .w_full()
                .max_h(px(max_height))
                .rounded(px(8.))
                .into_any_element(),
        ),
        AttachmentPreview::Text { text, .. } => Some(
            div()
                .id(element_id.to_owned())
                .max_h(px(max_height))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .p_2()
                .child(div().text_size(ui_px(11.)).child(text.clone()))
                .into_any_element(),
        ),
        AttachmentPreview::Document {
            kind,
            text,
            page_count,
            truncated,
            total_bytes,
        } => {
            let mut caption = format!("{kind} 基础预览");
            if let Some(pages) = page_count {
                caption.push_str(&format!(" · {pages} 页"));
            }
            caption.push_str(&format!(
                " · {} · 文本抽取（样式与图片未渲染）",
                crate::model::format_attachment_bytes(*total_bytes)
            ));
            if *truncated {
                caption.push_str(" · 已截断");
            }
            Some(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption),
                    )
                    .child(
                        div()
                            .id(element_id.to_owned())
                            .max_h(px(max_height))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(div().text_size(ui_px(11.)).child(text.clone()))
                            .into_any_element(),
                    )
                    .into_any_element(),
            )
        }
        AttachmentPreview::Media {
            kind,
            mime,
            total_bytes,
        } => Some(
            v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(div().text_size(ui_px(12.)).font_bold().child(format!(
                    "{kind}媒体 · {mime} · {}",
                    crate::model::format_attachment_bytes(*total_bytes)
                )))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前原生壳不内嵌播放音视频；可使用「系统打开」交给本地应用。"),
                )
                .into_any_element(),
        ),
        AttachmentPreview::Unsupported { .. } => None,
    }
}

fn format_relative_age(timestamp_ms: u64, now_ms: u64) -> String {
    let elapsed_seconds = now_ms.saturating_sub(timestamp_ms) / 1000;
    if elapsed_seconds < 60 {
        "刚刚".to_owned()
    } else if elapsed_seconds < 3600 {
        format!("{} 分钟前", elapsed_seconds / 60)
    } else if elapsed_seconds < 86_400 {
        format!("{} 小时前", elapsed_seconds / 3600)
    } else {
        format!("{} 天前", elapsed_seconds / 86_400)
    }
}

fn render_workflow_debugger_panel(
    debug: &crate::workflows::WorkflowLiveDebugger,
    palette: theme::Palette,
) -> AnyElement {
    let mut lines: Vec<AnyElement> = Vec::new();
    let mut summary = format!(
        "状态：{}{} · 已用 {} tokens · {} 步",
        debug.status_label(),
        debug
            .stop_reason
            .as_deref()
            .map(|reason| format!(
                "（{}）",
                crate::workflows::workflow_stop_reason_label(reason)
            ))
            .unwrap_or_default(),
        debug.spent_tokens,
        debug.nodes_used
    );
    if let Some(limit) = debug.concurrency_limit {
        summary.push_str(&format!(" · 并发上限 {limit}"));
    }
    if let Some(ceiling) = debug.concurrency_ceiling {
        summary.push_str(&format!(" · 默认并发 {ceiling}"));
    }
    if let Some(model) = &debug.subagent_model {
        summary.push_str(&format!(" · 子代理模型 {model}"));
    }
    if debug.resumable {
        summary.push_str(" · 可恢复");
    }
    lines.push(
        div()
            .text_size(ui_px(11.))
            .font_bold()
            .child("实时调试器")
            .into_any_element(),
    );
    lines.push(
        div()
            .text_size(ui_px(11.))
            .child(summary)
            .into_any_element(),
    );
    if let Some(resumed_from) = &debug.resumed_from {
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("修订自：{resumed_from}"))
                .into_any_element(),
        );
    }
    if let Some(superseded_by) = &debug.superseded_by {
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("已被替代：{superseded_by}"))
                .into_any_element(),
        );
    }
    if let Some(error) = &debug.error {
        lines.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.error))
                .child(format!("错误：{error}"))
                .into_any_element(),
        );
    }
    if let Some(result) = &debug.result_preview {
        lines.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("结果预览：{}", truncate_chars(result, 300)))
                .into_any_element(),
        );
    }
    if !debug.declared_phases.is_empty() || !debug.phases.is_empty() {
        let mut phase_lines: Vec<AnyElement> = Vec::new();
        let mut emitted: Vec<String> = Vec::new();
        for declared in &debug.declared_phases {
            let rounds = debug
                .phases
                .iter()
                .find(|phase| phase.name == *declared)
                .map(|phase| phase.rounds);
            let mut text = match rounds {
                Some(rounds) => format!("- {declared} · {rounds} 轮"),
                None => format!("- {declared} · 未进入"),
            };
            if debug.current_phase.as_deref() == Some(declared.as_str()) {
                text.push_str(" · 当前");
            }
            emitted.push(declared.clone());
            phase_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        for phase in &debug.phases {
            if emitted.contains(&phase.name) {
                continue;
            }
            let mut text = format!("- {} · {} 轮", phase.name, phase.rounds);
            if debug.current_phase.as_deref() == Some(phase.name.as_str()) {
                text.push_str(" · 当前");
            }
            phase_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child("阶段")
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(phase_lines).into_any_element());
    }
    if !debug.questions.is_empty() {
        let mut question_lines: Vec<AnyElement> = Vec::new();
        for question in &debug.questions {
            let mut text = match &question.actor {
                Some(actor) => format!("- {actor}: {}", truncate_chars(&question.question, 160)),
                None => format!("- {}", truncate_chars(&question.question, 160)),
            };
            if let Some(context) = &question.context {
                text.push_str(&format!("（{}）", truncate_chars(context, 120)));
            }
            text.push_str(&format!(" · {}", question.qid));
            question_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("待答问题（{}）", debug.questions.len()))
                .into_any_element(),
        );
        lines.push(
            v_flex()
                .gap_0p5()
                .children(question_lines)
                .into_any_element(),
        );
    }
    if !debug.holes.is_empty() {
        let mut hole_lines: Vec<AnyElement> = Vec::new();
        for hole in &debug.holes {
            let mut text = format!(
                "- {}（{}）· {} · {}@{}",
                hole.name,
                hole.kind.as_deref().unwrap_or("hole"),
                hole.state_label(),
                hole.site_id,
                hole.ordinal
            );
            if let Some(prompt) = &hole.prompt {
                text.push_str(&format!(" — {}", truncate_chars(prompt, 100)));
            }
            hole_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("留白（{}）", debug.holes.len()))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(hole_lines).into_any_element());
    }
    if !debug.actors.is_empty() {
        let mut actor_lines: Vec<AnyElement> = Vec::new();
        for actor in &debug.actors {
            let mut text = format!(
                "- {} · {}",
                actor.label(),
                if actor.status.is_empty() {
                    "未知"
                } else {
                    actor.status.as_str()
                }
            );
            if let Some(phase) = &actor.phase_name {
                text.push_str(&format!(" · {phase}"));
            }
            if let Some(model) = &actor.model {
                text.push_str(&format!(" · {model}"));
            }
            actor_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("子代理（{}）", debug.actors.len()))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(actor_lines).into_any_element());
    }
    if !debug.nodes.is_empty() {
        let mut node_lines: Vec<AnyElement> = Vec::new();
        for node in debug.nodes.iter().take(24) {
            let mut text = format!("- {} · {}", node.label(), node.status_label());
            if let Some(outcome) = node.outcome_label() {
                text.push_str(&format!("（{outcome}）"));
            }
            if node.cached {
                text.push_str(" · 缓存");
            }
            if let Some(phase) = &node.phase_name {
                text.push_str(&format!(" · {phase}"));
            }
            if let Some(last_tool) = &node.last_tool {
                text.push_str(&format!(" · {last_tool}"));
            }
            if let Some(head) = &node.instructions_head {
                text.push_str(&format!(" · {}", truncate_chars(head, 80)));
            }
            node_lines.push(div().text_size(ui_px(10.)).child(text).into_any_element());
        }
        if debug.nodes.len() > 24 {
            node_lines.push(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("…其余 {} 个步骤", debug.nodes.len() - 24))
                    .into_any_element(),
            );
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!("步骤（{}）", debug.nodes.len()))
                .into_any_element(),
        );
        lines.push(v_flex().gap_0p5().children(node_lines).into_any_element());
    }
    if debug.reports_count > 0 || debug.artifacts_count > 0 || debug.truncated {
        let mut footer = Vec::new();
        if debug.reports_count > 0 {
            footer.push(format!("报告 {} 条", debug.reports_count));
        }
        if debug.artifacts_count > 0 {
            footer.push(format!("产物 {} 件", debug.artifacts_count));
        }
        if debug.truncated {
            footer.push("状态已截断，完整事实见事件日志".to_owned());
        }
        lines.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(footer.join(" · "))
                .into_any_element(),
        );
    }
    v_flex()
        .gap_1()
        .p_2()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .children(lines)
        .into_any_element()
}
