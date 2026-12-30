//! 立体器物感 Folio Desk Composer 输入卡、`+` 弹出菜单、附件/引用胶囊、slash/mention 与操作条。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

use crate::app::*;

impl NibiDesktopApp {
    pub(super) fn render_composer_region(
        &self,
        palette: theme::Palette,
        draft_mode: bool,
        selected_worktree_read_only: bool,
        creation_view_active: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = theme::font_mono();
        let composer_focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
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

        // 模型选择浮层面板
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
                            .px_1p5()
                            .pt_1()
                            .text_size(ui_px(10.5))
                            .font_semibold()
                            .text_color(rgb(palette.ink_subtle))
                            .child(option.provider_name.clone())
                            .into_any_element(),
                    );
                    last_provider = Some(option.provider.clone());
                }
                let active = option.provider == current_provider && option.model == current_model;
                let option_for_click = option.clone();
                rows.push(
                    h_flex()
                        .id(format!("model-option-{index}"))
                        .h(px(28.))
                        .px_2()
                        .gap_1p5()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(active, |this| this.bg(rgb(palette.selected)).font_medium())
                        .when(!active, |this| this.hover(|s| s.bg(rgb(palette.hover))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_model(option_for_click.clone(), cx);
                        }))
                        .child(
                            Icon::new(if active { Lucide::Check } else { Lucide::Cpu })
                                .size(px(13.))
                                .text_color(rgb(if active {
                                    palette.primary
                                } else {
                                    palette.ink_subtle
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_family(mono_font.clone())
                                .text_size(ui_px(11.5))
                                .child(option.model.clone()),
                        )
                        .into_any_element(),
                );
            }
            if rows.is_empty() {
                rows.push(
                    div()
                        .px_2()
                        .py_2()
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.common.none"))
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_1p5()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
                    .bg(rgb(palette.popover))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .rounded(px(7.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .px_2()
                            .py(px(2.))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(13.))
                                    .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Textarea::new(&self.model_search)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(26.)),
                                ),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("model-picker-list")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .gap(px(2.))
                            .children(rows),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        // 顶栏紧凑附件 / 图片缩略胶囊（带 Hover-Reveal `×` 移除图标）
        let lbl_retry = self.tr("composer.retry");
        let lbl_remove_att = self.tr("composer.remove_attachment");
        let attachment_chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                let remove_id = format!("remove-attachment-{index}");
                let retry_id = format!("retry-attachment-{index}");
                let attachment_id = attachment.id.clone();
                let chip_group = SharedString::from(format!("att-chip-group-{index}"));
                let is_image = attachment.mime.starts_with("image/");
                let (status_color, border_color) = match attachment.status {
                    AttachmentStatus::Failed => (palette.error, palette.error),
                    AttachmentStatus::Uploading | AttachmentStatus::Committing => {
                        (palette.brand, palette.brand)
                    }
                    AttachmentStatus::Ready | AttachmentStatus::Queued => {
                        (palette.ink_subtle, palette.border)
                    }
                };
                let in_progress = matches!(
                    attachment.status,
                    AttachmentStatus::Uploading | AttachmentStatus::Committing
                );
                let progress_width = (96.0 * attachment.progress as f32 / 100.0).max(0.0);
                let can_retry = attachment.status == AttachmentStatus::Failed
                    && attachment.retryable
                    && attachment.inline_bytes.is_some();
                let thumb_icon = if is_image {
                    Lucide::FileImage
                } else if attachment.mime.contains("pdf") || attachment.mime.starts_with("text/") {
                    Lucide::FileText
                } else {
                    Lucide::Paperclip
                };

                h_flex()
                    .id(format!("composer-attachment-{index}"))
                    .group(chip_group.clone())
                    .gap_1p5()
                    .items_center()
                    .pl_1p5()
                    .pr_1()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(border_color))
                    .bg(rgb(palette.surface))
                    .child(
                        div()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .rounded(px(6.))
                            .bg(rgb(if is_image {
                                palette.selected
                            } else {
                                palette.card
                            }))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(Icon::new(thumb_icon).size(px(13.)).text_color(rgb(
                                if is_image {
                                    palette.primary
                                } else {
                                    status_color
                                },
                            ))),
                    )
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .min_w_0()
                            .child(
                                div()
                                    .max_w(px(180.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(ui_px(11.))
                                    .font_medium()
                                    .text_color(rgb(palette.ink))
                                    .child(attachment.display_label()),
                            )
                            .when(in_progress, |this| {
                                this.child(
                                    div()
                                        .w(px(96.))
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
                            })
                            .when(attachment.status == AttachmentStatus::Failed, |this| {
                                this.child(
                                    div()
                                        .max_w(px(180.))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(9.5))
                                        .text_color(rgb(palette.error))
                                        .child(
                                            attachment
                                                .error
                                                .as_deref()
                                                .map(|e| truncate_chars(e, 32))
                                                .unwrap_or_else(|| "!".to_owned()),
                                        ),
                                )
                            }),
                    )
                    .when(can_retry, |this| {
                        this.child(
                            Button::new(retry_id)
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(5.))
                                .icon(Icon::new(Lucide::RotateCcw).size(px(12.)))
                                .tooltip(lbl_retry)
                                .accessibility_label(lbl_retry)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.retry_attachment(attachment_id.clone(), cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .invisible()
                            .group_hover(chip_group, |s| s.visible())
                            .child(
                                Button::new(remove_id)
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::X).size(px(12.)))
                                    .tooltip(lbl_remove_att)
                                    .accessibility_label(lbl_remove_att)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_attachment(index, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        // 附加目录胶囊
        let additional_directory_chips: Vec<AnyElement> = self
            .additional_directories
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let chip_group = SharedString::from(format!("dir-chip-group-{index}"));
                let label = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| path.display().to_string());
                h_flex()
                    .id(format!("composer-dir-{index}"))
                    .group(chip_group.clone())
                    .gap_1p5()
                    .items_center()
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .child(
                        Icon::new(Lucide::Folder)
                            .size(px(13.))
                            .text_color(rgb(palette.brand)),
                    )
                    .child(
                        div()
                            .max_w(px(180.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono_font.clone())
                            .text_size(ui_px(11.))
                            .child(label),
                    )
                    .child(
                        div()
                            .invisible()
                            .group_hover(chip_group, |s| s.visible())
                            .child(
                                Button::new(format!("remove-additional-dir-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::X).size(px(12.)))
                                    .tooltip(lbl_remove_att)
                                    .accessibility_label(lbl_remove_att)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if index < this.additional_directories.len() {
                                            this.additional_directories.remove(index);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        // 引用胶囊
        let lbl_annotate = self.tr("composer.quote_comment");
        let quote_chips: Vec<AnyElement> = self
            .pending_quotes
            .iter()
            .enumerate()
            .map(|(index, quote)| {
                let active = self.quote_comment_index == Some(index);
                let chip_group = SharedString::from(format!("quote-chip-group-{index}"));
                let text = if quote.comment.is_empty() {
                    quote.preview()
                } else {
                    format!(
                        "{} · {}",
                        quote.preview(),
                        truncate_chars(&quote.comment, 24)
                    )
                };
                h_flex()
                    .id(format!("composer-quote-{index}"))
                    .group(chip_group.clone())
                    .gap_1p5()
                    .items_center()
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(if active {
                        palette.focus_ring
                    } else {
                        palette.border
                    }))
                    .bg(rgb(palette.selected))
                    .child(
                        Icon::new(Lucide::Quote)
                            .size(px(12.5))
                            .text_color(rgb(palette.primary)),
                    )
                    .child(
                        div()
                            .max_w(px(280.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(text),
                    )
                    .child(
                        div()
                            .invisible()
                            .group_hover(chip_group, |s| s.visible())
                            .child(
                                h_flex()
                                    .gap(px(2.))
                                    .child(
                                        Button::new(format!("quote-comment-{index}"))
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(5.))
                                            .icon(Icon::new(Lucide::Pencil).size(px(12.)))
                                            .tooltip(lbl_annotate)
                                            .accessibility_label(lbl_annotate)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.select_quote_comment(index, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("remove-quote-{index}"))
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(5.))
                                            .icon(Icon::new(Lucide::X).size(px(12.)))
                                            .tooltip(lbl_remove_att)
                                            .accessibility_label(lbl_remove_att)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_pending_quote(index, cx);
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let quote_comment_editor: Option<AnyElement> = self.quote_comment_index.map(|_| {
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_size(ui_px(10.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(lbl_annotate),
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
                            Textarea::new(&self.quote_comment_input)
                                .appearance(false)
                                .bordered(false)
                                .h(px(40.)),
                        ),
                )
                .into_any_element()
        });

        let thought_levels = self.conversation_state.thought_levels();
        let current_thought = self.conversation_state.thought().to_owned();
        let current_mode = self.conversation_state.collaboration_mode();
        let current_followup = self.conversation_state.followup_mode().to_owned();
        let usage_label = self.conversation_state.context_usage_label();
        let goal_label = self.conversation_state.goal_label();
        let plan_label = self.conversation_state.plan_progress_label();
        let composer_value = self.composer.read(cx).value().to_string();
        let prompt_enhancing = self.prompt_enhancing;

        // Slash 命令建议面板
        let slash_panel: Option<AnyElement> = if self.prompt_history_index.is_none()
            && let Some(query) = slash_query(&composer_value)
        {
            let mut available_slash_commands = self.slash_commands.clone();
            if self.selected_session.is_some() && !self.draft_mode {
                for (name, hint, description) in [
                    ("side", "/side [prompt]", "Side conversation"),
                    ("btw", "/btw [prompt]", "Side conversation (/side)"),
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
                let rows: Vec<AnyElement> = matches
                    .iter()
                    .enumerate()
                    .map(|(index, command)| {
                        let name_for_click = command.name.clone();
                        h_flex()
                            .id(format!("slash-command-{index}"))
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(palette.hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_slash_command(&name_for_click, window, cx);
                            }))
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .font_semibold()
                                    .text_size(ui_px(11.5))
                                    .text_color(rgb(palette.primary))
                                    .child(format!("/{}", command.name)),
                            )
                            .when(!command.description.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(command.description.clone()),
                                )
                            })
                            .into_any_element()
                    })
                    .collect();
                Some(
                    v_flex()
                        .gap(px(2.))
                        .p_1p5()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border_strong))
                        .bg(rgb(palette.popover))
                        .children(rows)
                        .into_any_element(),
                )
            }
        } else {
            None
        };

        // `@` 引用建议面板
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
                    let detail = if plugin.description.is_empty() {
                        plugin.marketplace.clone()
                    } else {
                        truncate_chars(&plugin.description, 44)
                    };
                    rows.push(
                        h_flex()
                            .id(format!("mention-plugin-{index}"))
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(6.))
                            .when(!disabled, |this| {
                                this.cursor_pointer()
                                    .hover(|s| s.bg(rgb(palette.hover)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.apply_mention(canonical.clone(), window, cx);
                                    }))
                            })
                            .when(disabled, |this| this.opacity(0.5))
                            .child(
                                Icon::new(Lucide::Zap)
                                    .size(px(13.))
                                    .text_color(rgb(palette.brand)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.5))
                                    .child(format!("@{}", plugin.name)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(ui_px(10.5))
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
                            .id(format!("mention-file-{index}"))
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(palette.hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_mention(canonical.clone(), window, cx);
                            }))
                            .child(
                                Icon::new(if file.is_dir {
                                    Lucide::Folder
                                } else {
                                    Lucide::FileCode
                                })
                                .size(px(13.))
                                .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.5))
                                    .child(format!("@{label}")),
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
                    let title = truncate_chars(session.title.trim(), 36);
                    rows.push(
                        h_flex()
                            .id(format!("mention-session-{index}"))
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(palette.hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_mention(canonical.clone(), window, cx);
                            }))
                            .child(
                                Icon::new(Lucide::MessageSquare)
                                    .size(px(13.))
                                    .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(ui_px(11.5))
                                    .child(format!("#{title}")),
                            )
                            .into_any_element(),
                    );
                }
            }
            if rows.is_empty() {
                let hint = if !loaded {
                    self.tr("modal.common.loading").to_owned()
                } else if let Some(error) = &self.mention_catalog_error {
                    error.clone()
                } else {
                    self.tr("modal.common.none").to_owned()
                };
                rows.push(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(hint)
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap(px(2.))
                    .p_1p5()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
                    .bg(rgb(palette.popover))
                    .children(rows)
                    .into_any_element(),
            )
        } else {
            None
        };

        // 底部工具栏：`+` 附件弹出菜单（syncs `composer_plus_menu_open` for WebView2 airspace）
        let entity = cx.entity();
        let e_plus = entity.clone();
        let e_plus_state = entity.clone();
        let lbl_attach = self.tr("composer.attach");
        let lbl_paste = self.tr("composer.paste");
        let lbl_extra_dir = self.tr("composer.extra_dir");
        let lbl_enhance = if prompt_enhancing {
            self.tr("composer.enhance_stop")
        } else {
            self.tr("composer.enhance")
        };
        let enhance_disabled =
            sending || stopping || (!prompt_enhancing && composer_value.trim().is_empty());

        let plus_menu_button = Button::new("composer-plus-menu-toggle")
            .ghost()
            .small()
            .compact()
            .rounded(px(8.))
            .icon(Icon::new(Lucide::Plus).size(px(15.)))
            .accessibility_label(self.tr("composer.plus_menu"))
            .tooltip(self.tr("composer.plus_menu"))
            .disabled(sending || stopping)
            .bg(rgb(if self.composer_plus_menu_open {
                palette.selected
            } else {
                palette.surface
            }))
            .border_1()
            .border_color(rgb(if self.composer_plus_menu_open {
                palette.border_strong
            } else {
                palette.border
            }))
            .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                let e1 = e_plus.clone();
                let e2 = e_plus.clone();
                let e3 = e_plus.clone();
                let e4 = e_plus.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(lbl_attach)
                            .icon(Icon::new(Lucide::Paperclip))
                            .on_click(move |_, _, cx| {
                                e1.update(cx, |app, cx| {
                                    app.composer_plus_menu_open = false;
                                    app.attach_files(cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(lbl_paste)
                            .icon(Icon::new(Lucide::Copy))
                            .on_click(move |_, _, cx| {
                                e2.update(cx, |app, cx| {
                                    app.composer_plus_menu_open = false;
                                    app.paste_clipboard_attachments(cx);
                                });
                            }),
                    );
                if draft_mode {
                    menu = menu.item(
                        PopupMenuItem::new(lbl_extra_dir)
                            .icon(Icon::new(Lucide::FolderPlus))
                            .on_click(move |_, _, cx| {
                                e3.update(cx, |app, cx| {
                                    app.composer_plus_menu_open = false;
                                    app.attach_directories(cx);
                                });
                            }),
                    );
                }
                menu.separator().item(
                    PopupMenuItem::new(lbl_enhance)
                        .icon(Icon::new(Lucide::Sparkles))
                        .disabled(enhance_disabled)
                        .on_click(move |_, window, cx| {
                            e4.update(cx, |app, cx| {
                                app.composer_plus_menu_open = false;
                                if app.prompt_enhancing {
                                    app.cancel_prompt_enhance(cx);
                                } else {
                                    app.start_prompt_enhance(window, cx);
                                }
                            });
                        }),
                )
            })
            .on_open_change(move |open, _, cx| {
                e_plus_state.update(cx, |app, cx| {
                    app.composer_plus_menu_open = *open;
                    if *open {
                        app.session_actions_menu_open = false;
                        app.workbench_menu_open = false;
                    }
                    cx.notify();
                });
            });

        // 思考深度胶囊弹出菜单
        let thought_pill: Option<AnyElement> = (!thought_levels.is_empty()).then(|| {
            let e_th = entity.clone();
            let levels = thought_levels.clone();
            let current = current_thought.clone();
            let active_label = thought_label(&current_thought).to_owned();
            Button::new("composer-thought-picker")
                .ghost()
                .small()
                .compact()
                .rounded(px(999.))
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(rgb(palette.border))
                .icon(
                    Icon::new(Lucide::Brain)
                        .size(px(13.))
                        .text_color(rgb(palette.primary)),
                )
                .label(active_label)
                .tooltip(self.tr("composer.thinking"))
                .disabled(!thought_controls_enabled)
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    for level in &levels {
                        let checked = level == &current;
                        let level_click = level.clone();
                        let e_lvl = e_th.clone();
                        menu = menu.item(
                            PopupMenuItem::new(thought_label(level))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    e_lvl.update(cx, |app, cx| {
                                        app.set_thought_level(&level_click, cx);
                                    });
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        });

        // 协作模式与追问行为合并胶囊菜单
        let mode_pill: Option<AnyElement> = config_controls_enabled.then(|| {
            let e_mode = entity.clone();
            let mode_display = COLLABORATION_MODES
                .iter()
                .find(|(m, _)| *m == current_mode)
                .map(|(_, label)| *label)
                .unwrap_or("Default");
            let cur_mode = current_mode;
            let cur_followup = current_followup.clone();
            let lbl_followup = self.tr("composer.followup");
            Button::new("composer-mode-picker")
                .ghost()
                .small()
                .compact()
                .rounded(px(999.))
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(rgb(palette.border))
                .icon(
                    Icon::new(Lucide::SlidersHorizontal)
                        .size(px(13.))
                        .text_color(rgb(palette.ink_subtle)),
                )
                .label(mode_display)
                .tooltip(lbl_followup)
                .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                    for (mode, label) in COLLABORATION_MODES {
                        let e_m = e_mode.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(mode == cur_mode)
                                .on_click(move |_, _, cx| {
                                    e_m.update(cx, |app, cx| {
                                        app.set_collaboration_mode(mode, cx);
                                    });
                                }),
                        );
                    }
                    if followup_controls_enabled {
                        menu = menu.separator().label(lbl_followup);
                        for (mode, label) in FOLLOWUP_MODES {
                            let e_f = e_mode.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label)
                                    .checked(mode == cur_followup.as_str())
                                    .on_click(move |_, _, cx| {
                                        e_f.update(cx, |app, cx| {
                                            app.set_followup_mode(mode, cx);
                                        });
                                    }),
                            );
                        }
                    }
                    menu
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

        let send_tooltip = if sending {
            self.tr("composer.sending")
        } else if editing_queue_active {
            self.tr("composer.save_queue")
        } else if editing_query_active {
            self.tr("composer.save_edit")
        } else {
            self.tr("composer.send")
        };

        let display_model_raw = if !current_model.is_empty() {
            current_model.as_str()
        } else {
            model_label.as_str()
        };
        let short_model = if display_model_raw.chars().count() > 34 {
            format!("{}…", truncate_chars(display_model_raw, 33))
        } else {
            display_model_raw.to_owned()
        };
        let model_tooltip = if !model_label.is_empty() && model_label != self.tr("composer.model") {
            format!("{} · {model_label}", self.tr("composer.model"))
        } else {
            self.tr("composer.model").to_owned()
        };
        let has_top_tray = !attachment_chips.is_empty()
            || !additional_directory_chips.is_empty()
            || !quote_chips.is_empty();

        // 立体宣纸器物双层外框（聚焦时点亮 focus_ring 柔环）
        let outer_ring_border = if composer_focused {
            palette.focus_ring
        } else {
            palette.border
        };
        let inner_card_border = if composer_focused {
            palette.focus_ring
        } else {
            palette.border_strong
        };

        div()
            .flex_shrink_0()
            .px_6()
            .pb_5()
            .pt_2()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .gap_1p5()
                    .when_some(slash_panel, |this, panel| this.child(panel))
                    .when_some(mention_panel, |this, panel| this.child(panel))
                    .when_some(model_picker_panel, |this, panel| this.child(panel))
                    .when_some(worktree_ref_panel, |this, panel| this.child(panel))
                    .child(
                        div()
                            .w_full()
                            .rounded(px(14.))
                            .p(px(2.))
                            .bg(rgb(if composer_focused {
                                palette.selected
                            } else {
                                palette.surface
                            }))
                            .border_1()
                            .border_color(rgb(outer_ring_border))
                            .child(
                                v_flex()
                                    .w_full()
                                    .rounded(px(12.))
                                    .border_1()
                                    .border_color(rgb(inner_card_border))
                                    .bg(rgb(palette.card))
                                    .px_3()
                                    .py_2p5()
                                    .gap_2()
                                    .capture_key_down(cx.listener(
                                        |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                                            if this.handle_composer_paste_key(event, window, cx)
                                                || this.handle_prompt_history_key(event, window, cx)
                                            {
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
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
                                                .px_2p5()
                                                .py_1p5()
                                                .rounded(px(8.))
                                                .bg(rgb(palette.surface))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .child(
                                                    div()
                                                        .text_size(ui_px(11.5))
                                                        .text_color(rgb(palette.ink))
                                                        .child(edit_banner),
                                                )
                                                .child(
                                                    Button::new("edit-cancel")
                                                        .ghost()
                                                        .xsmall()
                                                        .compact()
                                                        .rounded(px(6.))
                                                        .icon(Icon::new(Lucide::X).size(px(12.5)))
                                                        .label(self.tr("composer.cancel_edit"))
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.cancel_edit_query(window, cx);
                                                            },
                                                        )),
                                                ),
                                        )
                                    })
                                    .when(has_top_tray, |this| {
                                        this.child(
                                            h_flex()
                                                .flex_wrap()
                                                .gap_1p5()
                                                .children(attachment_chips)
                                                .children(additional_directory_chips)
                                                .children(quote_chips),
                                        )
                                    })
                                    .when_some(quote_comment_editor, |this, editor| {
                                        this.child(editor)
                                    })
                                    .child(
                                        div().px_1().child(
                                            Textarea::new(&self.composer)
                                                .aria_label(self.tr("a11y.composer"))
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(66.)),
                                        ),
                                    )
                                    // 底部精致紧凑矢量胶囊工具条
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .pt_2()
                                            .border_t_1()
                                            .border_color(rgb(palette.border))
                                            .child(
                                                h_flex()
                                                    .flex_wrap()
                                                    .gap_1p5()
                                                    .items_center()
                                                    .min_w_0()
                                                    .child(plus_menu_button)
                                                    .child(
                                                        Button::new("model-picker")
                                                            .ghost()
                                                            .small()
                                                            .compact()
                                                            .rounded(px(999.))
                                                            .bg(rgb(palette.surface))
                                                            .border_1()
                                                            .border_color(rgb(palette.border))
                                                            .icon(
                                                                Icon::new(Lucide::Cpu)
                                                                    .size(px(13.))
                                                                    .text_color(rgb(
                                                                        palette.ink_subtle,
                                                                    )),
                                                            )
                                                            .label(short_model)
                                                            .tooltip(model_tooltip)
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
                                                    .when_some(thought_pill, |this, pill| {
                                                        this.child(pill)
                                                    })
                                                    .when_some(mode_pill, |this, pill| {
                                                        this.child(pill)
                                                    })
                                                    .when(draft_worktree_available, |this| {
                                                        let ref_chip = truncate_chars(
                                                            &draft_worktree_ref_label,
                                                            16,
                                                        );
                                                        this.child(
                                                            Button::new("worktree-toggle")
                                                                .ghost()
                                                                .small()
                                                                .compact()
                                                                .rounded(px(999.))
                                                                .bg(rgb(if draft_worktree_enabled {
                                                                    palette.selected
                                                                } else {
                                                                    palette.surface
                                                                }))
                                                                .border_1()
                                                                .border_color(rgb(
                                                                    if draft_worktree_enabled {
                                                                        palette.border_strong
                                                                    } else {
                                                                        palette.border
                                                                    },
                                                                ))
                                                                .icon(
                                                                    Icon::new(Lucide::FolderGit2)
                                                                        .size(px(13.))
                                                                        .text_color(rgb(
                                                                            if draft_worktree_enabled
                                                                            {
                                                                                palette.primary
                                                                            } else {
                                                                                palette.ink_subtle
                                                                            },
                                                                        )),
                                                                )
                                                                .label("Worktree")
                                                                .tooltip(
                                                                    self.tr("composer.worktree"),
                                                                )
                                                                .disabled(sending || stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.toggle_draft_worktree(
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                        .when(draft_worktree_enabled, |this| {
                                                            this.child(
                                                                Button::new("worktree-ref-picker")
                                                                    .ghost()
                                                                    .small()
                                                                    .compact()
                                                                    .rounded(px(999.))
                                                                    .bg(rgb(palette.surface))
                                                                    .border_1()
                                                                    .border_color(rgb(
                                                                        palette.border,
                                                                    ))
                                                                    .icon(
                                                                        Icon::new(
                                                                            Lucide::GitBranch,
                                                                        )
                                                                        .size(px(12.5)),
                                                                    )
                                                                    .label(ref_chip)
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
                                                    .when(cua_composer_visible, |this| {
                                                        this.child(
                                                            Button::new("cua-composer-entry")
                                                                .ghost()
                                                                .small()
                                                                .compact()
                                                                .rounded(px(999.))
                                                                .bg(rgb(palette.surface))
                                                                .border_1()
                                                                .border_color(rgb(palette.border))
                                                                .icon(
                                                                    Icon::new(Lucide::Monitor)
                                                                        .size(px(13.))
                                                                        .text_color(rgb(
                                                                            palette.ink_subtle,
                                                                        )),
                                                                )
                                                                .label(cua_composer_label)
                                                                .tooltip(cua_composer_label)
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
                                                        Button::new("prompt-enhance")
                                                            .ghost()
                                                            .small()
                                                            .compact()
                                                            .rounded(px(8.))
                                                            .icon(
                                                                Icon::new(Lucide::Sparkles)
                                                                    .size(px(14.))
                                                                    .text_color(rgb(
                                                                        if prompt_enhancing {
                                                                            palette.primary
                                                                        } else {
                                                                            palette.ink_subtle
                                                                        },
                                                                    )),
                                                            )
                                                            .tooltip(lbl_enhance)
                                                            .accessibility_label(lbl_enhance)
                                                            .disabled(enhance_disabled)
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    if this.prompt_enhancing {
                                                                        this.cancel_prompt_enhance(
                                                                            cx,
                                                                        );
                                                                    } else {
                                                                        this.start_prompt_enhance(
                                                                            window, cx,
                                                                        );
                                                                    }
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .gap_1p5()
                                                    .items_center()
                                                    .when_some(usage_label, |this, label| {
                                                        this.child(
                                                            Button::new("context-panel-toggle")
                                                                .ghost()
                                                                .xsmall()
                                                                .compact()
                                                                .rounded(px(999.))
                                                                .label(label)
                                                                .tooltip(self.tr(
                                                                    "topbar.group.branch_context",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.context_panel_open =
                                                                            !this.context_panel_open;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child(Kbd::label("Enter"))
                                                    .when(can_stop, |this| {
                                                        this.child(
                                                            Button::new("stop")
                                                                .danger()
                                                                .small()
                                                                .compact()
                                                                .rounded(px(8.))
                                                                .icon(
                                                                    Icon::new(Lucide::Square)
                                                                        .size(px(13.)),
                                                                )
                                                                .tooltip(if stopping {
                                                                    self.tr("composer.stopping")
                                                                } else {
                                                                    self.tr("composer.stop")
                                                                })
                                                                .accessibility_label(
                                                                    self.tr("composer.stop"),
                                                                )
                                                                .disabled(stopping)
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.stop_session(cx);
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .child(
                                                        Button::new("send")
                                                            .primary()
                                                            .small()
                                                            .compact()
                                                            .rounded(px(8.))
                                                            .bg(rgb(palette.primary))
                                                            .text_color(rgb(
                                                                palette.primary_foreground,
                                                            ))
                                                            .icon(
                                                                Icon::new(Lucide::ArrowUp)
                                                                    .size(px(15.)),
                                                            )
                                                            .tooltip(send_tooltip)
                                                            .accessibility_label(send_tooltip)
                                                            .disabled(!can_send)
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.send_message(window, cx);
                                                                },
                                                            )),
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_size(ui_px(10.5))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(hint_text),
                                    ),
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
                                                .text_size(ui_px(10.5))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(label),
                                        )
                                    })
                                    .when_some(plan_label, |this, label| {
                                        this.child(
                                            div()
                                                .text_size(ui_px(10.5))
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
