//! 宣纸书案会话画布、草稿欢迎台、消息流与状态/交互横幅。

use crate::app::*;

impl NibiDesktopApp {
    fn render_welcome_desk(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let workspace_path = self.workspace.to_string_lossy().into_owned();
        let worktree_ready =
            self.worktree_support_available && self.draft_worktree_project_id().is_some();

        let starter_card =
            |id: &'static str, icon: IconName, title_key: &'static str, badge: &'static str| {
                v_flex()
                    .id(id)
                    .cursor_pointer()
                    .flex_1()
                    .min_w(px(180.))
                    .gap_2()
                    .p_4()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .hover(move |style| {
                        style
                            .bg(rgb(palette.hover))
                            .border_color(rgb(palette.border_strong))
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .size_7()
                                    .rounded(px(8.))
                                    .bg(rgb(palette.surface))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(palette.primary))
                                    .child(Icon::new(icon).size(px(14.))),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(badge),
                            ),
                    )
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink))
                            .child(self.tr(title_key)),
                    )
            };

        let recent_sessions: Vec<(usize, String)> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| !self.task_index.is_archived(&session.id))
            .take(4)
            .map(|(index, session)| (index, truncate_chars(&session.title, 44)))
            .collect();

        v_flex()
            .id("welcome-desk")
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .gap_5()
            .py_6()
            .child(
                v_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded(px(999.))
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .max_w_full()
                            .child(Icon::new(IconName::Folder).size(px(12.)))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(code_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(workspace_path),
                            ),
                    )
                    .child(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(ui_px(20.))
                            .text_color(rgb(palette.ink))
                            .child(self.tr("welcome.greeting")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("welcome.subtitle")),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                starter_card(
                                    "welcome-card-code",
                                    IconName::FileText,
                                    "welcome.card.code",
                                    "01",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if !this.draft_mode && this.selected_session.is_none() {
                                            this.start_new_session(cx);
                                        }
                                        let handle = this.composer.read(cx).focus_handle(cx);
                                        handle.focus(window, cx);
                                    },
                                )),
                            )
                            .child(
                                starter_card(
                                    "welcome-card-worktree",
                                    IconName::Network,
                                    "welcome.card.worktree",
                                    "02",
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if worktree_ready {
                                            if !this.draft_mode {
                                                this.start_new_session(cx);
                                            }
                                            if !this.draft_worktree_enabled {
                                                this.toggle_draft_worktree(cx);
                                            }
                                            let handle = this.composer.read(cx).focus_handle(cx);
                                            handle.focus(window, cx);
                                        } else {
                                            this.open_worktree_panel_for_current_project(cx);
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                starter_card(
                                    "welcome-card-workflow",
                                    IconName::GalleryVerticalEnd,
                                    "welcome.card.workflow",
                                    "/workflow",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if !this.draft_mode && this.selected_session.is_none() {
                                            this.start_new_session(cx);
                                        }
                                        this.composer.update(cx, |state, cx| {
                                            state.set_value("/workflow ", window, cx);
                                            state.set_selected_range(10..10, cx);
                                        });
                                        let handle = this.composer.read(cx).focus_handle(cx);
                                        handle.focus(window, cx);
                                    },
                                )),
                            )
                            .child(
                                starter_card(
                                    "welcome-card-automation",
                                    IconName::Inbox,
                                    "welcome.card.automation",
                                    "04",
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.toggle_automations_view(cx);
                                    },
                                )),
                            ),
                    ),
            )
            .when_some(
                {
                    let locale = self.locale;
                    (!self
                        .bots_cloud
                        .read(cx)
                        .recommended_scenes(locale)
                        .is_empty())
                    .then(|| {
                        self.bots_cloud.update(cx, |ui, ui_cx| {
                            ui.render_recommended_scenes_strip(palette, locale, ui_cx)
                        })
                    })
                },
                |this, strip| this.child(strip),
            )
            .when(!recent_sessions.is_empty(), |this| {
                let mut list = v_flex().gap_1();
                for (index, title) in recent_sessions {
                    list = list.child(
                        Button::new(format!("welcome-recent-{index}"))
                            .ghost()
                            .compact()
                            .w_full()
                            .justify_start()
                            .rounded(px(8.))
                            .icon(IconName::File)
                            .label(title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_session(index, cx);
                            })),
                    );
                }
                this.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.surface))
                        .child(
                            div()
                                .px_1()
                                .text_size(ui_px(11.))
                                .font_bold()
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("welcome.recent_sessions")),
                        )
                        .child(list),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_conversation_region(
        &self,
        palette: theme::Palette,
        render_now: u64,
        draft_mode: bool,
        selected_worktree_read_only: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loading_older = self.loading_older;
        let has_older_rows = self.conversation_state.has_older_rows();
        let show_welcome = !loading_older
            && !has_older_rows
            && (draft_mode || self.conversation_state.rows.is_empty());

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

        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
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
                            .py_6()
                            .when(show_welcome, |this| {
                                this.child(self.render_welcome_desk(palette, cx))
                            })
                            .when(!show_welcome, |this| {
                                this.when(has_older_rows || loading_older, |this| {
                                    this.child(
                                        h_flex().justify_center().pb_4().child(
                                            Button::new("load-older-messages")
                                                .secondary()
                                                .compact()
                                                .label(if loading_older {
                                                    "加载中…"
                                                } else {
                                                    "加载更早消息"
                                                })
                                                .disabled(loading_older)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.load_older_messages(cx);
                                                })),
                                        ),
                                    )
                                })
                                .child({
                                    let app_entity = cx.entity().downgrade();
                                    TextView::new(&self.conversation)
                                        .selectable(true)
                                        .stream_fade(!self.appearance.reduced_motion)
                                        .on_link_click(move |url, _, window, cx| {
                                            let url = url.to_string();
                                            if let Some(entity) = app_entity.upgrade() {
                                                entity.update(cx, |app, cx| {
                                                    app.open_message_link(&url, window, cx);
                                                });
                                            }
                                        })
                                })
                            }),
                    ),
            )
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
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(plan_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(queue_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(background_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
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
            .into_any_element()
    }
}
