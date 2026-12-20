//! 模型轨迹查看器（W2-10 / H22）：读取当前会话的 `model-io-*.jsonl`，展示请求/响应、
//! 工具调用与消息内容，支持搜索、展开、来源标签与截断提示。

use crate::app::*;
use crate::trajectory::{ModelTrajectory, TrajectoryPart, TrajectoryRecord, filter_trajectory};
use gpui_kit::component::StyledExt as _;

pub(in crate::app) struct TrajectoryViewerUi {
    pub open: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub search_input: Entity<TextareaState>,
    pub query: String,
    pub trajectory: ModelTrajectory,
    pub expanded: Option<String>,
    pub generation: u64,
    pub task_id: Option<String>,
}

impl TrajectoryViewerUi {
    pub(in crate::app) fn new(window: &mut Window, cx: &mut Context<NibiDesktopApp>) -> Self {
        let search_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("搜索请求、模型、工具或消息内容…")
                .auto_grow(1, 1)
        });
        Self {
            open: false,
            loading: false,
            error: None,
            search_input,
            query: String::new(),
            trajectory: ModelTrajectory::default(),
            expanded: None,
            generation: 0,
            task_id: None,
        }
    }
}

fn trajectory_usage_text(record: &TrajectoryRecord) -> String {
    let Some(usage) = record
        .response
        .as_ref()
        .and_then(|response| response.usage.as_ref())
    else {
        return "-".to_owned();
    };
    let mut parts = Vec::new();
    if let Some(input) = usage.input_tokens {
        parts.push(format!("输入 {input}"));
    }
    if let Some(output) = usage.output_tokens {
        parts.push(format!("输出 {output}"));
    }
    if let Some(total) = usage.total_tokens {
        parts.push(format!("总 {total}"));
    }
    if let Some(cache) = usage.cache_read_tokens {
        parts.push(format!("缓存读 {cache}"));
    }
    if let Some(reasoning) = usage.reasoning_tokens {
        parts.push(format!("思考 {reasoning}"));
    }
    if parts.is_empty() {
        "-".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn format_trajectory_duration(ms: Option<u64>) -> String {
    match ms {
        Some(ms) if ms >= 1000 => format!("{:.1}s", ms as f64 / 1000.0),
        Some(ms) => format!("{ms}ms"),
        None => "-".to_owned(),
    }
}

impl NibiDesktopApp {
    fn render_trajectory_record(
        &self,
        index: usize,
        record: &TrajectoryRecord,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded =
            self.trajectory_viewer.expanded.as_deref() == Some(record.request_id.as_str());
        let status_line = if let Some(error) = &record.error {
            format!("错误：{} · {}", error.name, error.message)
        } else if let Some(response) = &record.response {
            let finish = response.finish_reason.as_deref().unwrap_or(if zh {
                "无 finish reason"
            } else {
                "no finish reason"
            });
            let mut parts = vec![format!("finish {finish}")];
            if let Some(model_id) = response.model_id.as_deref() {
                parts.push(format!("响应模型 {model_id}"));
            }
            if let Some(response_id) = response.response_id.as_deref() {
                parts.push(format!("响应 ID {response_id}"));
            }
            parts.join(" · ")
        } else {
            if zh {
                "无响应记录".to_owned()
            } else {
                "no response".to_owned()
            }
        };
        let mut card = v_flex()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_bold().text_size(ui_px(11.)).child(format!(
                        "#{} · {} · {}",
                        index + 1,
                        record.call_source.label(),
                        record.display_model()
                    )))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format_trajectory_duration(record.duration_ms)),
                    )
                    .child(
                        Button::new(format!("traj-toggle-{}", record.request_id))
                            .ghost()
                            .compact()
                            .label(if expanded {
                                if zh { "收起" } else { "Collapse" }
                            } else if zh {
                                "展开"
                            } else {
                                "Expand"
                            })
                            .on_click(cx.listener({
                                let request_id = record.request_id.clone();
                                move |this, _, _, cx| {
                                    this.toggle_trajectory_record(request_id.clone(), cx);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "request {} · attempt {} · started {}{}",
                        record.request_id,
                        record.attempt,
                        record.started_at,
                        record
                            .completed_at
                            .as_deref()
                            .map(|value| format!(" · completed {value}"))
                            .unwrap_or_default()
                    )),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(if record.error.is_some() {
                        palette.error
                    } else {
                        palette.ink_subtle
                    }))
                    .child(status_line),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} · {}",
                        trajectory_usage_text(record),
                        if record.messages.is_empty() {
                            "无请求消息".to_owned()
                        } else {
                            format!("{} 条请求消息", record.messages.len())
                        }
                    )),
            );
        if expanded {
            let mut detail: Vec<AnyElement> = Vec::new();
            if let Some(turn_id) = record.turn_id.as_deref() {
                detail.push(
                    div()
                        .text_size(ui_px(10.))
                        .child(format!("turnId: {turn_id}"))
                        .into_any_element(),
                );
            }
            if let Some(trace_id) = record.trace_id.as_deref() {
                detail.push(
                    div()
                        .text_size(ui_px(10.))
                        .child(format!("traceId: {trace_id}"))
                        .into_any_element(),
                );
            }
            if !record.tool_names.is_empty() {
                detail.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("工具表：{}", record.tool_names.join(", ")))
                        .into_any_element(),
                );
            }
            for (message_index, message) in record.messages.iter().enumerate() {
                let mut parts: Vec<AnyElement> = Vec::new();
                for (part_index, part) in message.parts.iter().enumerate() {
                    parts.push(
                        div()
                            .text_size(ui_px(10.))
                            .child(format!(
                                "[{}.{} {}] {}",
                                message_index + 1,
                                part_index + 1,
                                part.kind_label(),
                                match part {
                                    TrajectoryPart::Text { text }
                                    | TrajectoryPart::Reasoning { text } => {
                                        let preview: String = text.chars().take(2000).collect();
                                        preview
                                    }
                                    other => other.preview(2000),
                                }
                            ))
                            .into_any_element(),
                    );
                }
                detail.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(div().font_bold().text_size(ui_px(10.)).child(format!(
                            "消息 {} · {}",
                            message_index + 1,
                            message.role
                        )))
                        .children(parts)
                        .into_any_element(),
                );
            }
            if let Some(response) = record.response.as_ref() {
                if let Some(reasoning) = response.reasoning_text.as_deref()
                    && !reasoning.trim().is_empty()
                {
                    detail.push(
                        div()
                            .text_size(ui_px(10.))
                            .child(format!(
                                "思考：{}",
                                reasoning.chars().take(2000).collect::<String>()
                            ))
                            .into_any_element(),
                    );
                }
                if let Some(text) = response.text.as_deref()
                    && !text.trim().is_empty()
                {
                    detail.push(
                        div()
                            .text_size(ui_px(10.))
                            .child(format!(
                                "回复：{}",
                                text.chars().take(2000).collect::<String>()
                            ))
                            .into_any_element(),
                    );
                }
                if !response.tool_calls.is_empty() {
                    for call in &response.tool_calls {
                        detail.push(
                            div()
                                .text_size(ui_px(10.))
                                .child(format!("工具调用：{}", call.preview(500)))
                                .into_any_element(),
                        );
                    }
                }
            }
            if let Some(error) = record.error.as_ref() {
                detail.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.error))
                        .child(format!(
                            "{}: {}{}",
                            error.name,
                            error.message,
                            error
                                .stack
                                .as_deref()
                                .map(|stack| format!(
                                    "\n{}",
                                    stack.chars().take(1000).collect::<String>()
                                ))
                                .unwrap_or_default()
                        ))
                        .into_any_element(),
                );
            }
            if detail.is_empty() {
                detail.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "该记录没有更多详情。"
                        } else {
                            "No further details."
                        })
                        .into_any_element(),
                );
            }
            card = card.child(v_flex().gap_1().children(detail));
        }
        card.into_any_element()
    }

    pub(in crate::app) fn render_trajectory_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let mut sections: Vec<AnyElement> = Vec::new();
        let mut header = h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().text_size(ui_px(15.)).child(if zh {
                "模型轨迹"
            } else {
                "Model trajectory"
            }))
            .child(div().flex_1());
        if let Some(task_id) = self.trajectory_viewer.task_id.as_ref() {
            header = header.child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("task {}", task_id)),
            );
        }
        header = header
            .child(
                Button::new("traj-refresh")
                    .ghost()
                    .compact()
                    .label(if self.trajectory_viewer.loading {
                        if zh { "刷新中…" } else { "Refreshing…" }
                    } else if zh {
                        "刷新"
                    } else {
                        "Refresh"
                    })
                    .disabled(self.trajectory_viewer.loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_model_trajectory(cx);
                    })),
            )
            .child(
                Button::new("traj-close")
                    .ghost()
                    .compact()
                    .label(if zh { "关闭" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_model_trajectory(cx);
                    })),
            );
        sections.push(header.into_any_element());
        sections.push(
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .px_2()
                .py_1()
                .child(
                    Textarea::new(&self.trajectory_viewer.search_input)
                        .appearance(false)
                        .bordered(false)
                        .h(px(30.))
                        .aria_label(if zh {
                            "搜索模型轨迹"
                        } else {
                            "Search model trajectory"
                        }),
                )
                .into_any_element(),
        );
        if let Some(error) = self.trajectory_viewer.error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if self.trajectory_viewer.loading && self.trajectory_viewer.trajectory.records.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在读取模型轨迹…"
                    } else {
                        "Loading model trajectory…"
                    })
                    .into_any_element(),
            );
        }
        let trajectory = &self.trajectory_viewer.trajectory;
        if trajectory.truncated {
            sections.push(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "轨迹文件超过 32 MiB，仅读取尾部记录；列表最多显示最近 200 条请求。"
                    } else {
                        "Trajectory file exceeds 32 MiB; only the tail is read and at most the latest 200 requests are listed."
                    })
                    .into_any_element(),
            );
        }
        if !trajectory.source_files.is_empty() {
            sections.extend(trajectory.source_files.iter().map(|source| {
                div()
                    .text_size(ui_px(9.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("source: {source}"))
                    .into_any_element()
            }));
        }
        let filtered = filter_trajectory(&trajectory.records, &self.trajectory_viewer.query);
        sections.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(format!(
                    "{} {} · {} {} · {} {}",
                    if zh { "请求" } else { "requests" },
                    filtered.len(),
                    if zh { "总计" } else { "total" },
                    trajectory.records.len(),
                    if zh { "Token" } else { "tokens" },
                    trajectory.total_tokens()
                ))
                .into_any_element(),
        );
        if filtered.is_empty()
            && !self.trajectory_viewer.loading
            && self.trajectory_viewer.error.is_none()
        {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if trajectory.records.is_empty() {
                        if zh {
                            "当前会话还没有模型调用轨迹。"
                        } else {
                            "No model I/O records for this session yet."
                        }
                    } else if zh {
                        "没有匹配搜索条件的记录。"
                    } else {
                        "No records match the search query."
                    })
                    .into_any_element(),
            );
        }
        let records: Vec<AnyElement> = filtered
            .iter()
            .enumerate()
            .map(|(index, record)| self.render_trajectory_record(index, record, palette, zh, cx))
            .collect();
        sections.extend(records);
        h_flex()
            .id("trajectory-overlay")
            .role(Role::Dialog)
            .aria_label(if zh {
                "模型轨迹"
            } else {
                "Model trajectory"
            })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("trajectory-scroll")
                    .w(px(920.))
                    .max_h(px(700.))
                    .overflow_y_scroll()
                    .gap_2()
                    .p_6()
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .children(sections),
            )
            .into_any_element()
    }
}
