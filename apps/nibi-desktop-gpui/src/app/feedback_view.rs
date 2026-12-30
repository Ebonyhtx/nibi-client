//! 反馈中心浮层（W2-10 / AC-P1-11, H22）：登录门禁、简化提交表单（草稿/截图/联系方式/日志开关）、
//! 后台提交进度与取消/重试、我的反馈列表、详情时间线、补充评论与附件。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::app::*;
use crate::feedback::{
    FeedbackSubmitDraft, FeedbackTicketDetail, FeedbackTicketSummary, MAX_CONTACT_CHARS,
    MAX_DESCRIPTION_CHARS, MAX_SCREENSHOT_ATTACHMENTS, MAX_SUPPLEMENT_ATTACHMENTS,
    SupplementAttachmentDraft, TicketStatus,
};
use crate::feedback_submit::{FeedbackSubmissionPhase, FeedbackSubmissionResult};
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum FeedbackTab {
    #[default]
    Submit,
    Tickets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum FeedbackLoginState {
    Checking,
    LoggedOut,
    LoggedIn,
}

pub(in crate::app) struct FeedbackUi {
    pub open: bool,
    pub tab: FeedbackTab,
    pub login_state: FeedbackLoginState,
    pub login_generation: u64,
    pub description_input: Entity<TextareaState>,
    pub contact_input: Entity<TextareaState>,
    pub comment_input: Entity<TextareaState>,
    pub draft: FeedbackSubmitDraft,
    pub draft_save_generation: u64,
    pub screenshot_busy: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub submitting: bool,
    pub submission_progress: Option<FeedbackSubmissionPhase>,
    pub submission_ticket_id: Option<String>,
    pub submission_result: Option<FeedbackSubmissionResult>,
    pub submission_cancel: Option<Arc<AtomicBool>>,
    pub submission_generation: u64,
    pub submission_auto_close: bool,
    pub tickets_loading: bool,
    pub tickets_error: Option<String>,
    pub tickets: Vec<FeedbackTicketSummary>,
    pub tickets_loaded: bool,
    pub tickets_generation: u64,
    pub selected_ticket_id: Option<String>,
    pub detail_loading: bool,
    pub detail_error: Option<String>,
    pub detail: Option<FeedbackTicketDetail>,
    pub detail_generation: u64,
    pub supplement_attachments: Vec<SupplementAttachmentDraft>,
    pub supplement_busy: bool,
    pub supplement_error: Option<String>,
    pub exporting_local_bundle: bool,
    pub exported_bundle_path: Option<String>,
}

impl FeedbackUi {
    pub(in crate::app) fn new(window: &mut Window, cx: &mut Context<NibiDesktopApp>) -> Self {
        let description_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("直接写你遇到的问题：点了哪里、发生了什么、期望是什么、有没有报错…")
                .auto_grow(4, 10)
        });
        let contact_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("邮箱或其他联系方式（选填）")
                .auto_grow(1, 2)
        });
        let comment_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("补充复现步骤、截图说明、日志片段或更多线索…")
                .auto_grow(2, 6)
        });
        Self {
            open: false,
            tab: FeedbackTab::Submit,
            login_state: FeedbackLoginState::Checking,
            login_generation: 0,
            description_input,
            contact_input,
            comment_input,
            draft: FeedbackSubmitDraft::default(),
            draft_save_generation: 0,
            screenshot_busy: false,
            notice: None,
            error: None,
            submitting: false,
            submission_progress: None,
            submission_ticket_id: None,
            submission_result: None,
            submission_cancel: None,
            submission_generation: 0,
            submission_auto_close: false,
            tickets_loading: false,
            tickets_error: None,
            tickets: Vec::new(),
            tickets_loaded: false,
            tickets_generation: 0,
            selected_ticket_id: None,
            detail_loading: false,
            detail_error: None,
            detail: None,
            detail_generation: 0,
            supplement_attachments: Vec::new(),
            supplement_busy: false,
            supplement_error: None,
            exporting_local_bundle: false,
            exported_bundle_path: None,
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / 1024.0 / 1024.0)
    }
}

fn short_time(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() >= 16 {
        trimmed[..16].replace('T', " ")
    } else {
        trimmed.to_owned()
    }
}

fn status_color(status: TicketStatus, palette: theme::Palette) -> u32 {
    match status {
        TicketStatus::Rejected => palette.error,
        TicketStatus::Archived
        | TicketStatus::Resolved
        | TicketStatus::Released
        | TicketStatus::ClosedByReply => palette.success,
        TicketStatus::InDevelopment | TicketStatus::Accepted => palette.primary,
        _ => palette.ink_subtle,
    }
}

fn feedback_input_container(
    input: &Entity<TextareaState>,
    height: f32,
    aria_label: &str,
    palette: theme::Palette,
) -> AnyElement {
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.paper))
        .px_2()
        .py_1()
        .child(
            Textarea::new(input)
                .aria_label(aria_label.to_owned())
                .appearance(false)
                .bordered(false)
                .h(px(height)),
        )
        .into_any_element()
}

impl NibiDesktopApp {
    fn feedback_login_gate(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.feedback_center.login_state;
        if state == FeedbackLoginState::Checking {
            return div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "正在检查登录状态…"
                } else {
                    "Checking sign-in state…"
                })
                .into_any_element();
        }
        let mut body = v_flex()
            .gap_2()
            .p_4()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child(if zh {
                        "请先登录 NIBI 账号"
                    } else {
                        "Sign in to your NIBI account"
                    }),
            )
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "反馈仅支持登录 NIBI 账号后提交或查看；匿名与上游账号不可用。"
                    } else {
                        "Feedback requires a signed-in NIBI account; anonymous and upstream accounts are not supported."
                    }),
            );
        if let Some((url, code)) = self.login_code.as_ref() {
            let url_for_open = url.clone();
            let url_for_copy = url.clone();
            let code_for_copy = code.clone();
            body = body
                .child(div().text_size(ui_px(11.)).font_bold().child(if zh {
                    "设备码登录"
                } else {
                    "Device code sign-in"
                }))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .child(format!("{}: {url}", if zh { "登录页" } else { "URL" })),
                )
                .child(
                    div()
                        .text_size(ui_px(14.))
                        .font_bold()
                        .child(format!("{}: {code}", if zh { "验证码" } else { "Code" })),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("feedback-login-open-url")
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label(if zh {
                                    "打开登录页"
                                } else {
                                    "Open sign-in page"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = account::open_url(&url_for_open) {
                                        this.feedback_center.error = Some(error);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("feedback-login-copy-url")
                                .ghost()
                                .compact()
                                .label(if zh { "复制链接" } else { "Copy URL" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        url_for_copy.clone(),
                                    ));
                                    this.feedback_center.notice = Some(if zh {
                                        "已复制登录链接。".to_owned()
                                    } else {
                                        "Sign-in URL copied.".to_owned()
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("feedback-login-copy-code")
                                .ghost()
                                .compact()
                                .label(if zh { "复制验证码" } else { "Copy code" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        code_for_copy.clone(),
                                    ));
                                    this.feedback_center.notice = Some(if zh {
                                        "已复制验证码。".to_owned()
                                    } else {
                                        "Sign-in code copied.".to_owned()
                                    });
                                    cx.notify();
                                })),
                        ),
                );
        }
        let mut actions = h_flex().gap_2().items_center();
        actions = actions.child(
            Button::new("feedback-login-start")
                .primary()
                .compact()
                .bg(rgb(palette.primary))
                .text_color(rgb(palette.primary_foreground))
                .label(if self.login_pending {
                    if zh {
                        "等待登录完成…"
                    } else {
                        "Waiting for sign-in…"
                    }
                } else if zh {
                    "登录 NIBI 账号"
                } else {
                    "Sign in"
                })
                .disabled(self.login_pending)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.start_nibi_login(cx);
                })),
        );
        if self.login_pending {
            actions = actions.child(
                Button::new("feedback-login-cancel")
                    .ghost()
                    .compact()
                    .label(if zh { "取消登录" } else { "Cancel sign-in" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_nibi_login(cx);
                    })),
            );
        }
        body = body.child(actions);
        if let Some(error) = self.login_error.as_ref() {
            body = body.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if let Some(error) = self.feedback_center.error.as_ref() {
            body = body.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn render_feedback_submit_tab(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.feedback_center.error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.feedback_center.notice.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        let description_now = self
            .feedback_center
            .description_input
            .read(cx)
            .value()
            .to_string();
        let description_len = description_now.chars().count();
        let description_over = description_len > MAX_DESCRIPTION_CHARS;
        sections.push(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                            "问题描述"
                        } else {
                            "Description"
                        }))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(if description_over {
                                    palette.error
                                } else {
                                    palette.ink_subtle
                                }))
                                .child(format!("{description_len}/{MAX_DESCRIPTION_CHARS}")),
                        ),
                )
                .child(feedback_input_container(
                    &self.feedback_center.description_input,
                    140.,
                    if zh {
                        "反馈描述"
                    } else {
                        "Feedback description"
                    },
                    palette,
                ))
                .into_any_element(),
        );
        let screenshot_count = self.feedback_center.draft.screenshots.len();
        let mut screenshot_rows: Vec<AnyElement> = Vec::new();
        for (index, screenshot) in self.feedback_center.draft.screenshots.iter().enumerate() {
            screenshot_rows.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .child(format!(
                                "{} · {}",
                                screenshot.filename,
                                format_bytes(screenshot.size)
                            )),
                    )
                    .child(
                        Button::new(format!("feedback-screenshot-remove-{index}"))
                            .ghost()
                            .compact()
                            .label(if zh { "移除" } else { "Remove" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_feedback_screenshot(index, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        sections.push(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(if zh { "截图（可选）" } else { "Screenshots (optional)" }),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "{screenplay}/{max}",
                                    screenplay = screenshot_count,
                                    max = MAX_SCREENSHOT_ATTACHMENTS
                                )),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("feedback-screenshot-add")
                                .ghost()
                                .compact()
                                .label(if self.feedback_center.screenshot_busy {
                                    if zh {
                                        "正在处理图片…"
                                    } else {
                                        "Processing…"
                                    }
                                } else if zh {
                                    "添加截图"
                                } else {
                                    "Add screenshots"
                                })
                                .disabled(
                                    self.feedback_center.screenshot_busy
                                        || self.feedback_center.submitting
                                        || screenshot_count >= MAX_SCREENSHOT_ATTACHMENTS,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_feedback_screenshots(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "截图会在本地压缩为 JPEG（最长边 2048，≤5 MB），提交前请自行遮挡隐私信息。"
                        } else {
                            "Screenshots are compressed locally to JPEG (max edge 2048, ≤5 MB). Mask private information before submitting."
                        }),
                )
                .children(screenshot_rows)
                .into_any_element(),
        );
        let contact_len = self
            .feedback_center
            .contact_input
            .read(cx)
            .value()
            .trim()
            .chars()
            .count();
        sections.push(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                            "联系方式（选填）"
                        } else {
                            "Contact (optional)"
                        }))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(if contact_len > MAX_CONTACT_CHARS {
                                    palette.error
                                } else {
                                    palette.ink_subtle
                                }))
                                .child(format!("{contact_len}/{MAX_CONTACT_CHARS}")),
                        ),
                )
                .child(feedback_input_container(
                    &self.feedback_center.contact_input,
                    32.,
                    if zh { "联系方式" } else { "Contact" },
                    palette,
                ))
                .into_any_element(),
        );
        let include_logs = self.feedback_center.draft.include_logs;
        sections.push(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("feedback-toggle-logs")
                                .ghost()
                                .compact()
                                .label(format!(
                                    "{} {}",
                                    if include_logs { "☑" } else { "☐" },
                                    if zh {
                                        "附带完整诊断日志"
                                    } else {
                                        "Attach full diagnostic logs"
                                    }
                                ))
                                .disabled(self.feedback_center.submitting)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_feedback_logs(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "默认附带脱敏后的完整日志归档（≤32 MB）；日志是定位问题的必需材料，上传失败不会降级为成功。"
                        } else {
                            "A redacted full log archive (≤32 MB) is attached by default; it is required for diagnosis and upload failures are not treated as success."
                        }),
                )
                .into_any_element(),
        );
        if self.feedback_center.submitting
            || self.feedback_center.submission_progress.is_some()
            || self.feedback_center.submission_result.is_some()
        {
            let mut progress = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper));
            if let Some(phase) = self.feedback_center.submission_progress.as_ref() {
                progress = progress.child(div().text_size(ui_px(11.)).child(phase.label_zh()));
            }
            if let Some(ticket_id) = self.feedback_center.submission_ticket_id.as_ref() {
                progress = progress.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("工单：{ticket_id}")),
                );
            }
            if let Some(result) = self.feedback_center.submission_result.as_ref() {
                let (message, color) = match result {
                    FeedbackSubmissionResult::Success { .. } => {
                        ("反馈已提交，我们会尽快处理。".to_owned(), palette.success)
                    }
                    FeedbackSubmissionResult::Partial { message, .. }
                    | FeedbackSubmissionResult::Failed { message, .. } => {
                        (message.clone(), palette.error)
                    }
                    FeedbackSubmissionResult::Canceled => {
                        ("反馈提交已取消。".to_owned(), palette.ink_subtle)
                    }
                };
                progress = progress.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(color))
                        .child(message),
                );
            }
            let mut buttons = h_flex().gap_2().items_center();
            if self.feedback_center.submitting {
                buttons = buttons.child(
                    Button::new("feedback-submission-cancel")
                        .ghost()
                        .compact()
                        .label(if self.feedback_center.submission_ticket_id.is_some() {
                            if zh { "停止上传" } else { "Stop upload" }
                        } else if zh {
                            "取消提交"
                        } else {
                            "Cancel"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_feedback_submission(cx);
                        })),
                );
            }
            if let Some(ticket_id) = self.feedback_center.submission_ticket_id.clone() {
                if !self.feedback_center.submitting
                    && !matches!(
                        self.feedback_center.submission_result,
                        Some(FeedbackSubmissionResult::Success { .. })
                    )
                {
                    buttons = buttons.child(
                        Button::new("feedback-retry-log-upload")
                            .ghost()
                            .compact()
                            .label(if zh {
                                "重试上传日志"
                            } else {
                                "Retry log upload"
                            })
                            .on_click(cx.listener({
                                let ticket_id = ticket_id.clone();
                                move |this, _, _, cx| {
                                    this.retry_feedback_log_upload(ticket_id.clone(), cx);
                                }
                            })),
                    );
                }
                if !self.feedback_center.submitting {
                    buttons = buttons.child(
                        Button::new("feedback-open-ticket")
                            .ghost()
                            .compact()
                            .label(if zh {
                                "查看我的反馈"
                            } else {
                                "View my feedback"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_feedback_ticket(ticket_id.clone(), cx);
                            })),
                    );
                }
            }
            progress = progress.child(buttons);
            sections.push(progress.into_any_element());
        }
        sections.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("feedback-submit")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(if self.feedback_center.submitting {
                            if zh { "提交中…" } else { "Submitting…" }
                        } else if zh {
                            "提交反馈"
                        } else {
                            "Submit"
                        })
                        .disabled(
                            self.feedback_center.submitting
                                || description_now.trim().is_empty()
                                || description_over,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.start_feedback_submission(cx);
                        })),
                )
                .into_any_element(),
        );
        sections
    }

    fn render_feedback_ticket_detail(
        &self,
        detail: &FeedbackTicketDetail,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        let summary = &detail.summary;
        let mut header = h_flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("feedback-detail-back")
                    .ghost()
                    .compact()
                    .label(if zh { "返回列表" } else { "Back" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.back_feedback_tickets(cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child(summary.title.clone()),
            )
            .child(
                Button::new("feedback-detail-copy-id")
                    .ghost()
                    .compact()
                    .label(if zh { "复制 ID" } else { "Copy ID" })
                    .on_click(cx.listener({
                        let id = summary.id.clone();
                        move |this, _, _, cx| {
                            this.copy_feedback_ticket_id(id.clone(), cx);
                        }
                    })),
            )
            .child(
                Button::new("feedback-detail-refresh")
                    .ghost()
                    .compact()
                    .label(if self.feedback_center.detail_loading {
                        if zh { "刷新中…" } else { "Refreshing…" }
                    } else if zh {
                        "刷新"
                    } else {
                        "Refresh"
                    })
                    .disabled(self.feedback_center.detail_loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_feedback_detail(cx);
                    })),
            );
        let _ = &mut header;
        sections.push(header.into_any_element());
        sections.push(
            h_flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(status_color(summary.status, palette)))
                        .font_bold()
                        .child(if zh {
                            summary.status.label_zh()
                        } else {
                            summary.status.label_en()
                        }),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "{} · {} · {}",
                            summary.id,
                            if zh {
                                summary.ticket_type.label_zh()
                            } else {
                                summary.ticket_type.label_en()
                            },
                            summary
                                .severity
                                .map(|severity| severity.short_label())
                                .unwrap_or("-")
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "{} {} · {} {}",
                            if zh { "创建" } else { "created" },
                            short_time(&summary.created_at),
                            if zh { "更新" } else { "updated" },
                            short_time(&summary.updated_at)
                        )),
                )
                .into_any_element(),
        );
        sections.push(
            v_flex()
                .gap_1()
                .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                    "你的描述"
                } else {
                    "Your description"
                }))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .child(detail.description.clone()),
                )
                .into_any_element(),
        );
        if !detail.attachments.is_empty() {
            let rows: Vec<AnyElement> = detail
                .attachments
                .iter()
                .map(|attachment| {
                    let url = attachment
                        .preview_url
                        .clone()
                        .or_else(|| attachment.download_url.clone());
                    let mut row = h_flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(ui_px(10.))
                                .child(format!(
                                    "{} · {} · {}",
                                    attachment.filename,
                                    attachment.kind.as_api(),
                                    format_bytes(attachment.size)
                                )),
                        );
                    if let Some(url) = url {
                        row = row.child(
                            Button::new(format!("feedback-attachment-open-{}", attachment.id))
                                .ghost()
                                .compact()
                                .label(if zh { "打开" } else { "Open" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_feedback_url(url.clone(), cx);
                                })),
                        );
                    }
                    row.into_any_element()
                })
                .collect();
            sections.push(
                v_flex()
                    .gap_1()
                    .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                        "附件"
                    } else {
                        "Attachments"
                    }))
                    .children(rows)
                    .into_any_element(),
            );
        }
        sections.push(
            div()
                .font_bold()
                .text_size(ui_px(12.))
                .child(if zh { "处理动态" } else { "Activity" })
                .into_any_element(),
        );
        if detail.comments.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "暂无处理动态。"
                    } else {
                        "No activity yet."
                    })
                    .into_any_element(),
            );
        } else {
            let rows: Vec<AnyElement> = detail
                .comments
                .iter()
                .map(|comment| {
                    let mut card = v_flex()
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
                                        .font_bold()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(if comment.is_staff {
                                            palette.primary
                                        } else {
                                            palette.ink_subtle
                                        }))
                                        .child(if comment.is_staff {
                                            if zh { "官方回复" } else { "Support" }
                                        } else if zh {
                                            "你补充了信息"
                                        } else {
                                            "You"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(9.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(short_time(&comment.created_at)),
                                ),
                        )
                        .child(div().text_size(ui_px(11.)).child(comment.body.clone()));
                    if !comment.attachments.is_empty() {
                        let attachments: Vec<AnyElement> = comment
                            .attachments
                            .iter()
                            .map(|attachment| {
                                let url = attachment
                                    .preview_url
                                    .clone()
                                    .or_else(|| attachment.download_url.clone());
                                let mut row = h_flex().items_center().gap_2().child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {}",
                                            attachment.filename,
                                            format_bytes(attachment.size)
                                        )),
                                );
                                if let Some(url) = url {
                                    row =
                                        row.child(
                                            Button::new(format!(
                                                "feedback-comment-attachment-{}",
                                                attachment.id
                                            ))
                                            .ghost()
                                            .compact()
                                            .label(if zh { "打开" } else { "Open" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_feedback_url(url.clone(), cx);
                                            })),
                                        );
                                }
                                row.into_any_element()
                            })
                            .collect();
                        card = card.child(v_flex().gap_1().children(attachments));
                    }
                    card.into_any_element()
                })
                .collect();
            sections.extend(rows);
        }
        if let Some(error) = self.feedback_center.supplement_error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        let comment_now = self
            .feedback_center
            .comment_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let supplement_rows: Vec<AnyElement> = self
            .feedback_center
            .supplement_attachments
            .iter()
            .enumerate()
            .map(|(index, attachment)| {
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(10.))
                            .child(format!(
                                "{} · {} · {}",
                                attachment.filename,
                                attachment.kind.as_api(),
                                format_bytes(attachment.size)
                            )),
                    )
                    .child(
                        Button::new(format!("feedback-supplement-remove-{index}"))
                            .ghost()
                            .compact()
                            .label(if zh { "移除" } else { "Remove" })
                            .disabled(self.feedback_center.supplement_busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove_feedback_supplement_attachment(index, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        sections.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(if zh { "补充信息" } else { "Add information" }),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "可以补充复现步骤、截图说明、日志片段或更多线索；最多添加 6 个附件。"
                        } else {
                            "Add reproduction steps, screenshots, log excerpts or clues; up to 6 attachments."
                        }),
                )
                .child(feedback_input_container(
                    &self.feedback_center.comment_input,
                    80.,
                    if zh { "补充信息" } else { "Additional information" },
                    palette,
                ))
                .children(supplement_rows)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("feedback-supplement-add")
                                .ghost()
                                .compact()
                                .label(format!(
                                    "{} ({}/{})",
                                    if zh {
                                        "添加附件"
                                    } else {
                                        "Add attachments"
                                    },
                                    self.feedback_center.supplement_attachments.len(),
                                    MAX_SUPPLEMENT_ATTACHMENTS
                                ))
                                .disabled(
                                    self.feedback_center.supplement_busy
                                        || self.feedback_center.supplement_attachments.len()
                                            >= MAX_SUPPLEMENT_ATTACHMENTS,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pick_feedback_supplement_attachments(cx);
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("feedback-supplement-send")
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label(if self.feedback_center.supplement_busy {
                                    if zh { "发送中…" } else { "Sending…" }
                                } else if zh {
                                    "发送补充"
                                } else {
                                    "Send"
                                })
                                .disabled(
                                    self.feedback_center.supplement_busy
                                        || (comment_now.is_empty()
                                            && self
                                                .feedback_center
                                                .supplement_attachments
                                                .is_empty()),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_feedback_supplement(cx);
                                })),
                        ),
                )
                .into_any_element(),
        );
        sections
    }

    fn render_feedback_tickets_tab(
        &self,
        palette: theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(notice) = self.feedback_center.notice.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        if self.feedback_center.selected_ticket_id.is_some() {
            if let Some(detail) = self.feedback_center.detail.as_ref() {
                sections.extend(self.render_feedback_ticket_detail(detail, palette, zh, cx));
                return sections;
            }
            let mut header = h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("feedback-detail-back-loading")
                        .ghost()
                        .compact()
                        .label(if zh { "返回列表" } else { "Back" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.back_feedback_tickets(cx);
                        })),
                )
                .child(div().flex_1());
            if let Some(ticket_id) = self.feedback_center.selected_ticket_id.as_ref() {
                let id = ticket_id.clone();
                header = header.child(
                    Button::new("feedback-detail-refresh-retry")
                        .ghost()
                        .compact()
                        .label(if zh { "刷新" } else { "Refresh" })
                        .disabled(self.feedback_center.detail_loading)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_feedback_ticket(id.clone(), cx);
                        })),
                );
            }
            sections.push(header.into_any_element());
            if let Some(error) = self.feedback_center.detail_error.as_ref() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error.clone())
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "正在读取反馈详情…"
                        } else {
                            "Loading feedback detail…"
                        })
                        .into_any_element(),
                );
            }
            return sections;
        }
        sections.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("feedback-new")
                        .ghost()
                        .compact()
                        .label(if zh { "新建反馈" } else { "New feedback" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.switch_feedback_tab(FeedbackTab::Submit, cx);
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("feedback-tickets-refresh")
                        .ghost()
                        .compact()
                        .label(if self.feedback_center.tickets_loading {
                            if zh { "刷新中…" } else { "Refreshing…" }
                        } else if zh {
                            "刷新"
                        } else {
                            "Refresh"
                        })
                        .disabled(self.feedback_center.tickets_loading)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_feedback_tickets(cx);
                        })),
                )
                .into_any_element(),
        );
        if let Some(error) = self.feedback_center.tickets_error.as_ref() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if self.feedback_center.tickets_loading && self.feedback_center.tickets.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在读取我的反馈…"
                    } else {
                        "Loading my feedback…"
                    })
                    .into_any_element(),
            );
            return sections;
        }
        if self.feedback_center.tickets.is_empty() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "还没有反馈记录。遇到问题时随手提一条，我们会同步处理进度。"
                    } else {
                        "No feedback yet. Submit one when you run into an issue."
                    })
                    .into_any_element(),
            );
            return sections;
        }
        let rows: Vec<AnyElement> = self
            .feedback_center
            .tickets
            .iter()
            .map(|ticket| {
                let id = ticket.id.clone();
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(12.))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(ticket.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{} · {} · {} · {} · {}",
                                        ticket.id,
                                        if zh {
                                            ticket.ticket_type.label_zh()
                                        } else {
                                            ticket.ticket_type.label_en()
                                        },
                                        ticket
                                            .severity
                                            .map(|severity| severity.short_label())
                                            .unwrap_or("-"),
                                        if zh {
                                            ticket.status.label_zh()
                                        } else {
                                            ticket.status.label_en()
                                        },
                                        short_time(&ticket.updated_at)
                                    )),
                            ),
                    )
                    .child(
                        Button::new(format!("feedback-ticket-open-{}", ticket.id))
                            .ghost()
                            .compact()
                            .label(if zh { "查看详情" } else { "Open" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_feedback_ticket(id.clone(), cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        sections.extend(rows);
        sections
    }

    fn render_local_feedback_card(
        &self,
        palette: theme::Palette,
        zh: bool,
        show_inline_feedback: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = v_flex()
            .gap_2()
            .p_4()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(div().font_bold().text_size(ui_px(13.)).child(if zh {
                "本地脱敏诊断包与 GitHub Issues"
            } else {
                "Local redacted diagnostics & GitHub Issues"
            }))
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "开源版 NIBI 默认完全本地闭环，不向任何中心化服务器上传诊断或遥测数据。点击下方按钮一键生成本地脱敏诊断压缩包（已剥离密钥、令牌与私密路径），并前往公开 GitHub 仓库提交 Issue。"
                    } else {
                        "Open-source NIBI stays 100% local by default with zero telemetry or cloud feedback uploads. Export a redacted diagnostic zip bundle locally (keys, tokens, and private paths scrubbed) and open a GitHub Issue."
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("feedback-export-local-bundle")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(if self.feedback_center.exporting_local_bundle {
                                if zh {
                                    "正在导出诊断包…"
                                } else {
                                    "Exporting diagnostics…"
                                }
                            } else if zh {
                                "导出本地脱敏诊断包"
                            } else {
                                "Export redacted diagnostics"
                            })
                            .disabled(self.feedback_center.exporting_local_bundle)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_local_feedback_bundle(cx);
                            })),
                    )
                    .child(
                        Button::new("feedback-open-github-issues")
                            .secondary()
                            .compact()
                            .label(if zh {
                                "打开 GitHub Issues"
                            } else {
                                "Open GitHub Issues"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_github_issue_reporter(cx);
                            })),
                    ),
            );
        if let Some(path) = self.feedback_center.exported_bundle_path.clone() {
            let path_for_copy = path.clone();
            let path_for_reveal = path.clone();
            card = card
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink))
                        .child(path),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("feedback-copy-bundle-path")
                                .ghost()
                                .compact()
                                .label(if zh { "复制路径" } else { "Copy path" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path_for_copy.clone(),
                                    ));
                                    this.feedback_center.notice = Some(if zh {
                                        "已复制诊断包路径。".to_owned()
                                    } else {
                                        "Diagnostic bundle path copied.".to_owned()
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("feedback-reveal-bundle")
                                .ghost()
                                .compact()
                                .label(if zh {
                                    "打开所在目录"
                                } else {
                                    "Reveal in folder"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal_exported_feedback_bundle(
                                        path_for_reveal.clone(),
                                        cx,
                                    );
                                })),
                        ),
                );
        }
        if show_inline_feedback {
            if let Some(error) = self.feedback_center.error.as_ref() {
                card = card.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error.clone()),
                );
            }
            if let Some(notice) = self.feedback_center.notice.as_ref() {
                card = card.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice.clone()),
                );
            }
        }
        card.into_any_element()
    }

    pub(in crate::app) fn render_feedback_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let has_custom_endpoint = crate::feedback::has_custom_feedback_endpoint();
        let mut sections: Vec<AnyElement> = Vec::new();
        let header = h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().text_size(ui_px(15.)).child(if zh {
                "诊断与问题反馈"
            } else {
                "Diagnostics & Feedback"
            }))
            .child(div().flex_1())
            .child(
                Button::new("feedback-close")
                    .ghost()
                    .compact()
                    .label(if zh { "关闭" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_feedback_center(cx);
                    })),
            );
        sections.push(header.into_any_element());
        sections.push(self.render_local_feedback_card(palette, zh, !has_custom_endpoint, cx));
        if has_custom_endpoint {
            sections.push(
                div()
                    .my_1()
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(palette.border))
                    .into_any_element(),
            );
            if self.feedback_center.login_state != FeedbackLoginState::LoggedIn {
                sections.push(self.feedback_login_gate(palette, zh, cx));
            } else {
                let mut tabs = h_flex().items_center().gap_2();
                for (tab, label) in [
                    (FeedbackTab::Submit, if zh { "提交反馈" } else { "Submit" }),
                    (
                        FeedbackTab::Tickets,
                        if zh { "我的反馈" } else { "My feedback" },
                    ),
                ] {
                    let active = self.feedback_center.tab == tab;
                    tabs = tabs.child(
                        Button::new(match tab {
                            FeedbackTab::Submit => "feedback-tab-submit",
                            FeedbackTab::Tickets => "feedback-tab-tickets",
                        })
                        .ghost()
                        .compact()
                        .label(label)
                        .when(active, |button| {
                            button
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_feedback_tab(tab, cx);
                        })),
                    );
                }
                sections.push(tabs.into_any_element());
                match self.feedback_center.tab {
                    FeedbackTab::Submit => {
                        sections.extend(self.render_feedback_submit_tab(palette, zh, cx));
                    }
                    FeedbackTab::Tickets => {
                        sections.extend(self.render_feedback_tickets_tab(palette, zh, cx));
                    }
                }
            }
        } else {
            sections.push(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "提示：如需对接团队自建反馈工单后端，可配置环境变量 NIBI_FEEDBACK_API_BASE。"
                    } else {
                        "Tip: set NIBI_FEEDBACK_API_BASE if you want to connect a self-hosted feedback ticket backend."
                    })
                    .into_any_element(),
            );
        }
        h_flex()
            .id("feedback-overlay")
            .role(Role::Dialog)
            .aria_label(if zh { "反馈中心" } else { "Feedback" })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("feedback-scroll")
                    .w(px(780.))
                    .max_h(px(720.))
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
