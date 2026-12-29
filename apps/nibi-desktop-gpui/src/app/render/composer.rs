//! 立体器物感 Folio Desk Composer 输入卡、`+` 弹出菜单、附件/引用/slash/mention 与操作条。

use crate::app::*;

impl NibiDesktopApp {
    fn toggle_composer_plus_menu(&mut self, cx: &mut Context<Self>) {
        let next = !self.composer_plus_menu_open;
        self.composer_plus_menu_open = next;
        if next {
            self.session_actions_menu_open = false;
            self.workbench_menu_open = false;
        }
        cx.notify();
    }

    pub(super) fn render_composer_region(
        &self,
        palette: theme::Palette,
        draft_mode: bool,
        selected_worktree_read_only: bool,
        creation_view_active: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sending = self.sending;
        let stopping = self.stopping;
        let editing_query_active = self.editing_query.is_some();
        let editing_queue_active = self.editing_queue_item.is_some();
        let editing_composer_active = editing_query_active || editing_queue_active;
        let cua_composer_visible = self.cua_composer_entry_visible();
        let cua_composer_label = self.tr("settings.computerUse.title");
        let draft_worktree_available = draft_mode
            && self.worktree_support_available
            && self.draft_worktree_project_id().is_some();
        let draft_worktree_enabled = self.draft_worktree_enabled;
        let draft_worktree_ref_label = self
            .draft_worktree_ref
            .clone()
            .unwrap_or_else(|| "HEAD".to_owned());
        let worktree_ref_panel: Option<AnyElement> =
            (draft_worktree_available && draft_worktree_enabled && self.worktree_ref_menu_open)
                .then(|| self.render_worktree_ref_panel(cx));
        let can_stop = self.selected_session.is_some()
            && !draft_mode
            && (self.conversation_state.can_stop() || stopping);
        let attachments_ready = self.attachments.iter().all(PendingAttachment::is_ready);
        let can_send = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && attachments_ready
            && !sending
            && !stopping
            && !selected_worktree_read_only
            && !creation_view_active;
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
        let model_label = if draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| format!("{}/{}", option.provider, option.model))
                .unwrap_or_else(|| self.tr("composer.model").to_owned())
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

        let plus_popover: Option<AnyElement> = self.composer_plus_menu_open.then(|| {
            let ref_label = draft_worktree_ref_label.clone();
            v_flex()
                .id("composer-plus-popover")
                .role(Role::Menu)
                .aria_label(self.tr("composer.plus_menu"))
                .occlude()
                .w(px(236.))
                .gap(px(2.))
                .p_1()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .bg(rgb(palette.popover))
                .child(
                    Button::new("attach-files")
                        .ghost()
                        .compact()
                        .w_full()
                        .justify_start()
                        .rounded(px(6.))
                        .icon(IconName::File)
                        .label(self.tr("composer.attach"))
                        .disabled(sending || stopping)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.composer_plus_menu_open = false;
                            this.attach_files(cx);
                        })),
                )
                .child(
                    Button::new("paste-clipboard")
                        .ghost()
                        .compact()
                        .w_full()
                        .justify_start()
                        .rounded(px(6.))
                        .icon(IconName::FileText)
                        .label(self.tr("composer.paste"))
                        .disabled(sending || stopping)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.composer_plus_menu_open = false;
                            this.paste_clipboard_attachments(cx);
                        })),
                )
                .when(draft_mode, |this| {
                    this.child(
                        Button::new("attach-directories")
                            .ghost()
                            .compact()
                            .w_full()
                            .justify_start()
                            .rounded(px(6.))
                            .icon(IconName::Folder)
                            .label(self.tr("composer.extra_dir"))
                            .disabled(sending || stopping)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.composer_plus_menu_open = false;
                                this.attach_directories(cx);
                            })),
                    )
                })
                .when(draft_worktree_available, |this| {
                    this.child(
                        Button::new("worktree-toggle")
                            .ghost()
                            .compact()
                            .w_full()
                            .justify_start()
                            .rounded(px(6.))
                            .icon(IconName::Network)
                            .label(if draft_worktree_enabled {
                                "✓ Worktree"
                            } else {
                                "Worktree"
                            })
                            .disabled(sending || stopping)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.composer_plus_menu_open = false;
                                this.toggle_draft_worktree(cx);
                            })),
                    )
                    .when(draft_worktree_enabled, |this| {
                        this.child(
                            Button::new("worktree-ref-picker")
                                .ghost()
                                .compact()
                                .w_full()
                                .justify_start()
                                .rounded(px(6.))
                                .label(truncate_chars(&ref_label, 24))
                                .disabled(sending || stopping)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.composer_plus_menu_open = false;
                                    this.toggle_worktree_ref_menu(cx);
                                })),
                        )
                    })
                })
                .into_any_element()
        });

        let hint_text = if sending {
            self.tr("composer.sending")
        } else if !attachments_ready {
            self.tr("composer.hint_attachments_pending")
        } else if editing_queue_active {
            self.tr("composer.hint_queue")
        } else if editing_query_active {
            self.tr("composer.hint_edit")
        } else {
            self.tr("composer.hint_default")
        };

        let send_label = if sending {
            self.tr("composer.sending")
        } else if editing_queue_active {
            self.tr("composer.save_queue")
        } else if editing_query_active {
            self.tr("composer.save_edit")
        } else {
            self.tr("composer.send")
        };

        let short_model = truncate_chars(&model_label, 26);
        let has_secondary_controls =
            !thought_buttons.is_empty() || !mode_buttons.is_empty() || !followup_buttons.is_empty();

        div()
            .flex_shrink_0()
            .px_6()
            .pb_5()
            .pt_2()
            .child(
                div()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
                    .bg(rgb(palette.card))
                    .p_3()
                    .capture_key_down(cx.listener(
                        |this, event: &gpui_kit::KeyDownEvent, window, cx| {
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
                                    self.tr("composer.hint_queue")
                                } else {
                                    self.tr("composer.hint_edit")
                                };
                                this.child(
                                    h_flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .p_2()
                                        .rounded(px(8.))
                                        .bg(rgb(palette.surface))
                                        .border_1()
                                        .border_color(rgb(palette.border))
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
                                                .label(self.tr("composer.cancel_edit"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.cancel_edit_query(window, cx);
                                                })),
                                        ),
                                )
                            })
                            .when_some(slash_panel, |this, panel| this.child(panel))
                            .when_some(mention_panel, |this, panel| this.child(panel))
                            .when_some(model_picker_panel, |this, panel| this.child(panel))
                            .when_some(worktree_ref_panel, |this, panel| this.child(panel))
                            .when_some(plus_popover, |this, panel| this.child(panel))
                            .when(!attachment_chips.is_empty(), move |this| {
                                this.child(h_flex().flex_wrap().gap_2().children(attachment_chips))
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
                                this.child(h_flex().flex_wrap().gap_2().children(quote_chips))
                            })
                            .when_some(quote_comment_editor, |this, editor| this.child(editor))
                            .child(
                                div()
                                    .px_1()
                                    .py_1()
                                    .rounded(px(8.))
                                    .bg(rgb(palette.card))
                                    .child(
                                        Textarea::new(&self.composer)
                                            .aria_label(self.tr("a11y.composer"))
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(68.)),
                                    ),
                            )
                            .when(has_secondary_controls, |this| {
                                this.child(
                                    h_flex()
                                        .flex_wrap()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(8.))
                                        .bg(rgb(palette.surface))
                                        .child(h_flex().flex_wrap().gap_1().items_center().when(
                                            !thought_buttons.is_empty(),
                                            |this| {
                                                this.child(
                                                    div()
                                                        .text_size(ui_px(10.))
                                                        .text_color(rgb(palette.ink_subtle))
                                                        .child(self.tr("composer.thinking")),
                                                )
                                                .children(thought_buttons)
                                            },
                                        ))
                                        .child(
                                            h_flex()
                                                .flex_wrap()
                                                .gap_1()
                                                .items_center()
                                                .child(
                                                    div()
                                                        .text_size(ui_px(10.))
                                                        .text_color(rgb(palette.ink_subtle))
                                                        .child(self.tr("composer.followup")),
                                                )
                                                .children(followup_buttons)
                                                .children(mode_buttons),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .pt_1()
                                    .border_t_1()
                                    .border_color(rgb(palette.border))
                                    .child(
                                        h_flex()
                                            .gap_1()
                                            .items_center()
                                            .min_w_0()
                                            .child(
                                                Button::new("composer-plus-menu-toggle")
                                                    .compact()
                                                    .rounded(px(8.))
                                                    .icon(IconName::Plus)
                                                    .accessibility_label(
                                                        self.tr("composer.plus_menu"),
                                                    )
                                                    .tooltip(self.tr("composer.plus_menu"))
                                                    .disabled(sending || stopping)
                                                    .bg(rgb(if self.composer_plus_menu_open {
                                                        palette.selected
                                                    } else {
                                                        palette.surface
                                                    }))
                                                    .border_1()
                                                    .border_color(rgb(
                                                        if self.composer_plus_menu_open {
                                                            palette.border_strong
                                                        } else {
                                                            palette.border
                                                        },
                                                    ))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_composer_plus_menu(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("prompt-enhance")
                                                    .ghost()
                                                    .compact()
                                                    .rounded(px(8.))
                                                    .label(if prompt_enhancing {
                                                        self.tr("composer.enhance_stop")
                                                    } else {
                                                        self.tr("composer.enhance")
                                                    })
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
                                            .when(cua_composer_visible, |this| {
                                                this.child(
                                                    Button::new("cua-composer-entry")
                                                        .ghost()
                                                        .compact()
                                                        .rounded(px(8.))
                                                        .label(cua_composer_label)
                                                        .tooltip(
                                                            self.tr("settings.computerUse.title"),
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.open_computer_use_settings(
                                                                    window, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                Button::new("model-picker")
                                                    .secondary()
                                                    .compact()
                                                    .rounded(px(999.))
                                                    .bg(rgb(palette.surface))
                                                    .border_1()
                                                    .border_color(rgb(palette.border))
                                                    .label(short_model)
                                                    .tooltip(self.tr("composer.model"))
                                                    .disabled(!model_picker_enabled)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.models = load_model_catalog();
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
                                            .when_some(usage_label, |this, label| {
                                                this.child(
                                                    Button::new("context-panel-toggle")
                                                        .ghost()
                                                        .compact()
                                                        .rounded(px(999.))
                                                        .label(label)
                                                        .tooltip(
                                                            self.tr("topbar.group.branch_context"),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.context_panel_open =
                                                                !this.context_panel_open;
                                                            cx.notify();
                                                        })),
                                                )
                                            })
                                            .when(can_stop, |this| {
                                                this.child(
                                                    Button::new("stop")
                                                        .secondary()
                                                        .compact()
                                                        .rounded(px(8.))
                                                        .label(if stopping {
                                                            self.tr("composer.stopping")
                                                        } else {
                                                            self.tr("composer.stop")
                                                        })
                                                        .disabled(stopping)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.stop_session(cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("send")
                                                    .primary()
                                                    .compact()
                                                    .rounded(px(8.))
                                                    .bg(rgb(palette.primary))
                                                    .text_color(rgb(palette.primary_foreground))
                                                    .disabled(!can_send)
                                                    .label(send_label)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.send_message(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .pt_1()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(hint_text),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .when_some(goal_label, |this, label| {
                                        this.child(
                                            div()
                                                .max_w(px(220.))
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(label),
                                        )
                                    })
                                    .when_some(plan_label, |this, label| {
                                        this.child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(label),
                                        )
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}
