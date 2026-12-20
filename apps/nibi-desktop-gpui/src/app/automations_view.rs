//! 自动化主视图（W2-06）：列表、状态过滤、创建/编辑、调度规则 builder、历史与 Run Now。

use crate::app::actions::automations::{
    automation_mode_label, automation_now_millis, automation_run_status_label,
    automation_status_kind, automation_status_label, local_datetime_label,
};
use crate::app::*;
use crate::automation::{AUTOMATION_CREATE_LIMIT, AutomationRecord, format_gmt_offset};
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;

fn input_field(
    label: &str,
    input: &Entity<TextareaState>,
    height: f32,
    palette: theme::Palette,
) -> AnyElement {
    v_flex()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(label.to_owned()),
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
                    Textarea::new(input)
                        .aria_label(label.to_owned())
                        .appearance(false)
                        .bordered(false)
                        .h(px(height)),
                ),
        )
        .into_any_element()
}

fn status_chip(label: &str, kind: &str, palette: theme::Palette) -> AnyElement {
    let color = match kind {
        "failed" => palette.error,
        "completed" => palette.success,
        "paused" => palette.ink_subtle,
        _ => palette.primary,
    };
    div()
        .px_2()
        .py_0p5()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(color))
        .text_size(ui_px(10.))
        .text_color(rgb(color))
        .child(label.to_owned())
        .into_any_element()
}

fn schedule_summary(record: &AutomationRecord) -> String {
    match &record.schedule_rule {
        Some(rule) => format!("{}（scheduleRule）", rule.summary()),
        None => format!("Cron：{}", record.cron_expr),
    }
}

fn run_trigger_label(trigger: &str) -> &'static str {
    if trigger == "manual" {
        "立即运行"
    } else {
        "定时触发"
    }
}

impl NibiDesktopApp {
    pub(in crate::app) fn render_automations_view(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = v_flex().gap_3().w_full();
        if let Some(error) = &self.automations_error {
            body = body.child(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if let Some(notice) = &self.automations_notice {
            body = body.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_2()
                    .rounded(px(8.))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink))
                    .child(notice.clone())
                    .when_some(self.automations_last_run_session.clone(), |this, _| {
                        this.child(
                            Button::new("automation-open-last-run-session")
                                .secondary()
                                .compact()
                                .label("打开运行会话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_last_automation_run_session(cx);
                                })),
                        )
                    }),
            );
        }
        if let Some(confirm_id) = self.automation_delete_confirm.clone() {
            let title = self
                .automations
                .iter()
                .find(|record| record.automation_id == confirm_id)
                .map(|record| record.title.clone())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| confirm_id.clone());
            body = body.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(format!(
                                "确认删除定时任务「{title}」？此操作不会删除历史会话。"
                            )),
                    )
                    .child(
                        Button::new("automation-delete-confirm")
                            .primary()
                            .compact()
                            .bg(rgb(palette.error))
                            .text_color(rgb(palette.primary_foreground))
                            .label("确认删除")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_delete_automation(cx);
                            })),
                    )
                    .child(
                        Button::new("automation-delete-cancel")
                            .ghost()
                            .compact()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_delete_automation(cx);
                            })),
                    ),
            );
        }
        if self.automation_editor_open {
            body = body.child(self.render_automation_editor(palette, window, cx));
        } else {
            body = body.child(self.render_automation_list(palette, window, cx));
        }
        div()
            .id("automations-view")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div().max_w(px(960.)).w_full().mx_auto().px_6().py_6().child(
                    v_flex()
                        .gap_3()
                        .w_full()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .font_bold()
                                        .text_size(ui_px(18.))
                                        .child("自动化"),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{}/{} · 本地时区 {}",
                                            self.automations.len(),
                                            AUTOMATION_CREATE_LIMIT,
                                            self.automation_timezone_label()
                                        )),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("automations-refresh")
                                        .ghost()
                                        .compact()
                                        .label("刷新")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_automations(cx);
                                        })),
                                )
                                .when(!self.automation_editor_open, |this| {
                                    this.child(
                                        Button::new("automations-new")
                                            .primary()
                                            .compact()
                                            .bg(rgb(palette.primary))
                                            .text_color(rgb(palette.primary_foreground))
                                            .label("新建定时任务")
                                            .disabled(!self.automations.is_empty()
                                                && self.automations.len() >= AUTOMATION_CREATE_LIMIT)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.begin_new_automation(window, cx);
                                            })),
                                    )
                                }),
                        )
                        .when(
                            self.automations.len() >= AUTOMATION_CREATE_LIMIT,
                            |this| {
                                this.child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child("已保留 20 个定时任务（含暂停、完成与失败）；删除一个后才能新建。"),
                                )
                            },
                        )
                        .child(body),
                ),
            )
            .into_any_element()
    }

    fn render_automation_list(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut container = v_flex().gap_2().w_full();
        let filter_buttons = [
            ("all", "全部"),
            ("inProgress", "进行中"),
            ("completed", "已完成"),
            ("failed", "失败"),
        ]
        .into_iter()
        .map(|(key, label)| {
            let active = self.automation_filter == key;
            let count = self
                .automations
                .iter()
                .filter(|record| match key {
                    "completed" => automation_status_kind(record) == "completed",
                    "failed" => automation_status_kind(record) == "failed",
                    "inProgress" => {
                        matches!(automation_status_kind(record), "active" | "paused")
                    }
                    _ => true,
                })
                .count();
            let button = if active {
                Button::new(format!("automation-filter-{key}"))
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(format!("{label} {count}"))
            } else {
                Button::new(format!("automation-filter-{key}"))
                    .ghost()
                    .compact()
                    .label(format!("{label} {count}"))
            };
            button
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.automation_filter = key.to_owned();
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect::<Vec<_>>();
        container = container.child(h_flex().gap_1().items_center().children(filter_buttons));

        let records = self.automation_records_for_filter();
        if self.automations.is_empty() {
            container = container.child(
                v_flex()
                    .gap_2()
                    .items_start()
                    .p_4()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .child("还没有定时任务"),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("用 5 段 cron 或自定义重复规则创建定时任务，也可以在会话里让 Agent 用 CronCreate 创建（绑定当前会话）。"),
                    )
                    .child(
                        Button::new("automations-empty-new")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label("新建定时任务")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.begin_new_automation(window, cx);
                            })),
                    ),
            );
        } else if records.is_empty() {
            container = container.child(
                div()
                    .p_3()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("当前筛选下没有定时任务。"),
            );
        } else {
            let now = automation_now_millis();
            for record in records {
                container =
                    container.child(self.render_automation_card(&record, now, palette, window, cx));
            }
        }
        container.into_any_element()
    }

    fn render_automation_card(
        &self,
        record: &AutomationRecord,
        now: i64,
        palette: theme::Palette,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = automation_status_kind(record);
        let title = if record.title.trim().is_empty() {
            "未命名定时任务"
        } else {
            &record.title
        };
        let prompt_preview = crate::model::truncate_chars(record.prompt.trim(), 180);
        let next_label = if matches!(kind, "active" | "paused")
            && let Some(next) = record.next_run_at
            && next > now
        {
            format!("下次运行：{}", local_datetime_label(next))
        } else {
            String::new()
        };
        let last_label = record
            .last_run_at
            .map(|last| format!("上次运行：{}", local_datetime_label(last)))
            .unwrap_or_default();
        let schedule_text = schedule_summary(record);
        let tz = format_gmt_offset(crate::automation::local_offset_minutes(now));
        let id_run = record.automation_id.clone();
        let id_toggle = record.automation_id.clone();
        let id_restart = record.automation_id.clone();
        let id_edit = record.automation_id.clone();
        let id_delete = record.automation_id.clone();
        let enabled = record.enabled;
        let can_toggle = !matches!(record.lifecycle_status.as_str(), "completed" | "failed");
        let is_failed = record.lifecycle_status == "failed";
        h_flex()
            .gap_3()
            .items_start()
            .p_3()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(13.))
                                    .child(title.to_owned()),
                            )
                            .child(status_chip(automation_status_label(record), kind, palette))
                            .when(record.target_task_id.is_some(), |this| {
                                this.child(status_chip("绑定会话", "active", palette))
                            })
                            .when(record.bot_delivery_target.is_some(), |this| {
                                this.child(status_chip("Bot 回推", "active", palette))
                            }),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("{schedule_text} · {tz}")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "已运行 {} 次 · {}{}{}",
                                record.run_count,
                                last_label,
                                if !next_label.is_empty() && !last_label.is_empty() {
                                    " · "
                                } else {
                                    ""
                                },
                                next_label
                            )),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(prompt_preview),
                    )
                    .when_some(record.last_error.clone(), |this, error| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.error))
                                .child(format!(
                                    "最近错误：{}",
                                    crate::model::truncate_chars(&error, 180)
                                )),
                        )
                    })
                    .when_some(record.target_task_id.clone(), |this, task_id| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("目标会话：{task_id}")),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .flex_wrap()
                    .child(
                        Button::new(format!("automation-run-{}", record.automation_id))
                            .secondary()
                            .compact()
                            .label(if self.automation_action_busy {
                                "运行中…"
                            } else {
                                "立即运行"
                            })
                            .disabled(self.automation_action_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_automation_now(id_run.clone(), cx);
                            })),
                    )
                    .when(can_toggle, |this| {
                        let id_toggle = id_toggle.clone();
                        this.child(
                            Button::new(format!("automation-toggle-{}", record.automation_id))
                                .ghost()
                                .compact()
                                .label(if enabled { "暂停" } else { "继续" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_automation_enabled(id_toggle.clone(), cx);
                                })),
                        )
                    })
                    .when(is_failed, |this| {
                        let id_restart = id_restart.clone();
                        this.child(
                            Button::new(format!("automation-restart-{}", record.automation_id))
                                .ghost()
                                .compact()
                                .label("重启")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.restart_automation(id_restart.clone(), cx);
                                })),
                        )
                    })
                    .child(
                        Button::new(format!("automation-edit-{}", record.automation_id))
                            .ghost()
                            .compact()
                            .label("编辑")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.begin_edit_automation(id_edit.clone(), window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("automation-delete-{}", record.automation_id))
                            .ghost()
                            .compact()
                            .label("删除")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_automation(id_delete.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_automation_editor(
        &self,
        palette: theme::Palette,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = self.automation_editing_id.is_some();
        let editing_record = self
            .automation_editing_id
            .as_deref()
            .and_then(|id| {
                self.automations
                    .iter()
                    .find(|record| record.automation_id == id)
            })
            .cloned();
        let mut header = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("automation-editor-back")
                    .ghost()
                    .compact()
                    .label("← 返回列表")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_automation_editor(cx);
                    })),
            )
            .child(div().font_bold().text_size(ui_px(14.)).child(if editing {
                "编辑定时任务"
            } else {
                "新建定时任务"
            }))
            .child(div().flex_1());
        if let Some(record) = &editing_record {
            let id_run = record.automation_id.clone();
            header = header.child(
                Button::new("automation-editor-run-now")
                    .secondary()
                    .compact()
                    .label(if self.automation_action_busy {
                        "运行中…"
                    } else {
                        "立即运行"
                    })
                    .disabled(self.automation_action_busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_automation_now(id_run.clone(), cx);
                    })),
            );
            if !matches!(record.lifecycle_status.as_str(), "completed" | "failed") {
                let id_toggle = record.automation_id.clone();
                let enabled = record.enabled;
                header = header.child(
                    Button::new("automation-editor-toggle")
                        .ghost()
                        .compact()
                        .label(if enabled { "暂停" } else { "继续" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_automation_enabled(id_toggle.clone(), cx);
                        })),
                );
            }
            if record.lifecycle_status == "failed" {
                let id_restart = record.automation_id.clone();
                header = header.child(
                    Button::new("automation-editor-restart")
                        .ghost()
                        .compact()
                        .label("重启")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restart_automation(id_restart.clone(), cx);
                        })),
                );
            }
            let id_delete = record.automation_id.clone();
            header = header.child(
                Button::new("automation-editor-delete")
                    .ghost()
                    .compact()
                    .label("删除")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_automation(id_delete.clone(), cx);
                    })),
            );
        }
        let tabs = h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("automation-tab-settings")
                    .when(!self.automation_editor_history_tab, |button| {
                        button
                            .primary()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                    })
                    .when(self.automation_editor_history_tab, |button| button.ghost())
                    .compact()
                    .label("设置")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_automation_history_tab(false, cx);
                    })),
            )
            .child(
                Button::new("automation-tab-history")
                    .when(self.automation_editor_history_tab, |button| {
                        button
                            .primary()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                    })
                    .when(!self.automation_editor_history_tab, |button| button.ghost())
                    .compact()
                    .label("历史")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_automation_history_tab(true, cx);
                    })),
            );
        let content = if self.automation_editor_history_tab {
            self.render_automation_history(palette, cx)
        } else {
            self.render_automation_form(editing, palette, cx)
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(header)
            .child(tabs)
            .child(content)
            .into_any_element()
    }

    fn render_automation_form(
        &self,
        editing: bool,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tz = self.automation_timezone_label();
        let now = automation_now_millis();
        let anchor = self.automation_form_anchor_at.unwrap_or(now);
        let mut form = v_flex().gap_3().w_full();
        if let Some(error) = &self.automation_form_error {
            form = form.child(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        form = form
            .child(input_field(
                "标题",
                &self.automation_title_input,
                30.0,
                palette,
            ))
            .child(input_field(
                "指令（每次运行时发送给 Agent 的正文）",
                &self.automation_prompt_input,
                90.0,
                palette,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("工作区：{}", self.workspace.display())),
                    )
                    .when_some(self.automation_form_target_task_id.clone(), |this, task| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("绑定会话：{task}")),
                        )
                    })
                    .when(self.automation_form_has_bot_target, |this| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("Bot 回推目标：已配置（仅内部保存）"),
                        )
                    }),
            )
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(12.))
                                    .child("调度与重复规则"),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "本地时区 {tz} · 锚点 {}{}",
                                        local_datetime_label(anchor),
                                        if editing {
                                            "（规则定义不变时保留旧锚点）"
                                        } else {
                                            "（创建时按服务端时间重新锚定）"
                                        }
                                    )),
                            ),
                    )
                    .child(input_field(
                        "Cron 表达式（5 段；scheduleRule 存在时作兼容展示）",
                        &self.automation_cron_input,
                        30.0,
                        palette,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("automation-form-use-rule")
                                    .secondary()
                                    .compact()
                                    .label(if self.automation_form_use_rule {
                                        "✓ 自定义重复规则（scheduleRule / carrier）"
                                    } else {
                                        "使用自定义重复规则（scheduleRule / carrier）"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_automation_form_use_rule(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("关闭时按 cron 计算；打开后可表达每分钟/每 50 小时/每 40 天/每 13 个月等锚点推进规则。"),
                            ),
                    )
                    .when(self.automation_form_use_rule, |this| {
                        this.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .flex_wrap()
                                .child(
                                    Button::new("automation-form-unit")
                                        .secondary()
                                        .compact()
                                        .label(format!("单位：{}", self.automation_form_unit.label()))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cycle_automation_form_unit(cx);
                                        })),
                                )
                                .when(
                                    self.automation_form_unit
                                        == crate::automation::ScheduleUnit::Monthly,
                                    |this| {
                                        this.child(
                                            Button::new("automation-form-monthly-mode")
                                                .secondary()
                                                .compact()
                                                .label(if self.automation_form_monthly_weekday {
                                                    "按月：每周第 1 个星期X"
                                                } else {
                                                    "按月：指定日期"
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_automation_form_monthly_weekday(cx);
                                                })),
                                        )
                                    },
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_start()
                                .flex_wrap()
                                .child(
                                    div().w(px(180.)).child(input_field(
                                        "重复间隔（1-200；月度≤1200）",
                                        &self.automation_interval_input,
                                        30.0,
                                        palette,
                                    )),
                                )
                                .child(
                                    div().w(px(120.)).child(input_field(
                                        "小时 0-23",
                                        &self.automation_hour_input,
                                        30.0,
                                        palette,
                                    )),
                                )
                                .child(
                                    div().w(px(120.)).child(input_field(
                                        "分钟 0-59",
                                        &self.automation_minute_input,
                                        30.0,
                                        palette,
                                    )),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_start()
                                .flex_wrap()
                                .when(
                                    matches!(
                                        self.automation_form_unit,
                                        crate::automation::ScheduleUnit::Weekly
                                    ) || (self.automation_form_unit
                                        == crate::automation::ScheduleUnit::Monthly
                                        && self.automation_form_monthly_weekday),
                                    |this| {
                                        this.child(
                                            div().w(px(200.)).child(input_field(
                                                "星期 0-6（0=周日）",
                                                &self.automation_weekdays_input,
                                                30.0,
                                                palette,
                                            )),
                                        )
                                    },
                                )
                                .when(
                                    matches!(
                                        self.automation_form_unit,
                                        crate::automation::ScheduleUnit::Monthly
                                    ) && !self.automation_form_monthly_weekday
                                        || self.automation_form_unit
                                            == crate::automation::ScheduleUnit::Yearly,
                                    |this| {
                                        this.child(
                                            div().w(px(180.)).child(input_field(
                                                "日期 1-31（逗号分隔）",
                                                &self.automation_monthdays_input,
                                                30.0,
                                                palette,
                                            )),
                                        )
                                    },
                                )
                                .when(
                                    self.automation_form_unit
                                        == crate::automation::ScheduleUnit::Yearly,
                                    |this| {
                                        this.child(
                                            div().w(px(180.)).child(input_field(
                                                "月份 1-12",
                                                &self.automation_months_input,
                                                30.0,
                                                palette,
                                            )),
                                        )
                                    },
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .child(
                                Button::new("automation-form-recurring")
                                    .secondary()
                                    .compact()
                                    .label(if self.automation_form_recurring {
                                        "✓ 无限循环"
                                    } else {
                                        "有限次数（不循环）"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_automation_form_recurring(cx);
                                    })),
                            )
                            .when(!self.automation_form_recurring, |this| {
                                this.child(
                                    div().w(px(200.)).child(input_field(
                                        "最大运行次数（留空按 1 次）",
                                        &self.automation_max_runs_input,
                                        30.0,
                                        palette,
                                    )),
                                )
                            })
                            .child(
                                div().w(px(250.)).child(input_field(
                                    "截止日期 YYYY-MM-DD（留空=永不结束）",
                                    &self.automation_end_at_input,
                                    30.0,
                                    palette,
                                )),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .flex_wrap()
                    .child(
                        div().w(px(300.)).child(input_field(
                            "模型选择 provider/model$thought（留空跟随工作区默认）",
                            &self.automation_model_input,
                            30.0,
                            palette,
                        )),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("权限模式"),
                            )
                            .child(
                                Button::new("automation-form-mode")
                                    .secondary()
                                    .compact()
                                    .label(automation_mode_label(
                                        self.automation_form_mode.as_deref(),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_automation_form_mode(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("automation-form-save")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label("保存")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_automation_form(false, cx);
                            })),
                    )
                    .when(editing, |this| {
                        this.child(
                            Button::new("automation-form-save-run")
                                .secondary()
                                .compact()
                                .label("保存并运行")
                                .disabled(self.automation_action_busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_automation_form(true, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("automation-form-cancel")
                            .ghost()
                            .compact()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_automation_editor(cx);
                            })),
                    ),
            );
        form.into_any_element()
    }

    fn render_automation_history(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = self.automation_editing_id.is_some();
        let mut history = v_flex().gap_2().w_full();
        let header = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("运行历史（{}）", self.automation_editor_runs.len())),
            )
            .when(editing, |this| {
                this.child(
                    Button::new("automation-history-refresh")
                        .ghost()
                        .compact()
                        .label("刷新历史")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.load_automation_runs_for_editing(cx);
                        })),
                )
            });
        history = history.child(header);
        if let Some(error) = &self.automation_runs_error {
            history = history.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if !editing {
            history = history.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("保存并运行后，这里会出现运行历史与结算结果。"),
            );
            return history.into_any_element();
        }
        if self.automation_editor_runs.is_empty() {
            history = history.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("暂无运行记录。"),
            );
            return history.into_any_element();
        }
        for run in &self.automation_editor_runs {
            let status = automation_run_status_label(run);
            let trigger = run_trigger_label(&run.trigger);
            let scheduled = run
                .scheduled_at
                .map(local_datetime_label)
                .unwrap_or_else(|| local_datetime_label(run.created_at));
            let duration = (run.updated_at - run.created_at).max(0);
            let session_button = run.session_id.clone().map(|session_id| {
                Button::new(format!("automation-run-open-{}", run.run_id))
                    .secondary()
                    .compact()
                    .label("打开会话")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_automation_run_session(session_id.clone(), cx);
                    }))
                    .into_any_element()
            });
            let delete_id = run.run_id.clone();
            history = history.child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .font_bold()
                                            .text_size(ui_px(11.))
                                            .child(format!("{trigger} · {status}")),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "计划/触发：{scheduled} · 耗时 {duration} ms · 尝试 {} 次",
                                                run.attempts
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "runId：{}{}",
                                        run.run_id,
                                        run.session_id
                                            .as_ref()
                                            .map(|id| format!(" · 会话：{id}"))
                                            .unwrap_or_default()
                                    )),
                            )
                            .when_some(run.error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(format!(
                                            "错误/原因：{}",
                                            crate::model::truncate_chars(&error, 240)
                                        )),
                                )
                            }),
                    )
                    .children(session_button)
                    .child(
                        Button::new(format!("automation-run-delete-{}", run.run_id))
                            .ghost()
                            .compact()
                            .label("删除")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_automation_run(delete_id.clone(), cx);
                            })),
                    ),
            );
        }
        history.into_any_element()
    }
}
