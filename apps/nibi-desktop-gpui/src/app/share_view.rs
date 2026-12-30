//! 会话分享浮层（W2-07 / H13）：已完成轮次选择、标题、权限模式、发布进度与结果链接，
//! 以及手工输入分享码/链接的 `.nibi-share` 导入入口。

use crate::app::*;
use crate::share::{AccessMode, LocalExportFormat, resolve_share_api_origin};
use gpui_kit::component::StyledExt as _;

fn access_mode_label(mode: AccessMode, locale: crate::i18n::Locale) -> &'static str {
    match (mode, crate::i18n::to_zh_or_en_locale(locale)) {
        (AccessMode::Private, crate::i18n::Locale::ZhCn) => "仅自己（登录后查看与导入）",
        (AccessMode::Private, _) => "Private (signed-in only)",
        (AccessMode::PublicReadonly, crate::i18n::Locale::ZhCn) => "公开只读（匿名可看，不可导入）",
        (AccessMode::PublicReadonly, _) => "Public read-only (view only)",
        (AccessMode::PublicImportable, crate::i18n::Locale::ZhCn) => {
            "公开可导入（匿名可看，可在 NIBI 继续）"
        }
        (AccessMode::PublicImportable, _) => "Public importable (continue in NIBI)",
    }
}

fn format_timestamp(ms: i64) -> String {
    // 轻量时间展示：UTC ISO 日期时间（不引入 chrono）。
    let seconds = (ms / 1000).max(0) as u64;
    let days = seconds / 86_400;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

impl NibiDesktopApp {
    fn share_input_field(
        &self,
        label: String,
        input: &Entity<TextareaState>,
        palette: theme::Palette,
    ) -> AnyElement {
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(label),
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
                            .appearance(false)
                            .bordered(false)
                            .h(px(32.)),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_share_overlay(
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
                "分享会话"
            } else {
                "Share conversation"
            }))
            .child(div().flex_1());
        if !self.share_busy && !self.share_import_busy {
            header = header.child(
                Button::new("share-close")
                    .ghost()
                    .compact()
                    .label(if zh { "关闭" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_share_panel(cx);
                    })),
            );
        }
        sections.push(header.into_any_element());
        let online_origin = resolve_share_api_origin();
        let online_configured = !online_origin.is_empty();
        sections.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "选择已完成轮次导出脱敏后的本地独立单文件 HTML 或 Markdown（本地路径与私有引用自动剥离，零云端依赖）；如需在线分享，可通过环境变量 NIBI_SHARE_API_ORIGIN 配置自建分享服务。"
                } else {
                    "Select completed turns to export a redacted standalone HTML or Markdown file locally (local paths and private refs stripped, zero cloud dependency). Set NIBI_SHARE_API_ORIGIN to enable self-hosted online sharing."
                })
                .into_any_element(),
        );
        if let Some(error) = self.share_error.clone() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error)
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.share_notice.clone() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice)
                    .into_any_element(),
            );
        }
        sections.push(self.share_input_field(
            if zh {
                "分享标题".to_owned()
            } else {
                "Share title".to_owned()
            },
            &self.share_title_input,
            palette,
        ));
        let mut turns_box = v_flex().gap_1().child(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "选择要分享的已完成轮次（可多选）"
                } else {
                    "Completed turns to include"
                }),
        );
        if self.share_turns.is_empty() {
            turns_box = turns_box.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "当前会话没有已完成的轮次。"
                    } else {
                        "No completed turns in this conversation."
                    }),
            );
        }
        for turn in &self.share_turns {
            let selected = self.share_selected_turns.contains(&turn.id);
            let id = turn.id.clone();
            let label = format!("{} {}", if selected { "☑" } else { "☐" }, turn.label);
            turns_box = turns_box.child(
                Button::new(format!("share-turn-{}", turn.id))
                    .secondary()
                    .compact()
                    .w_full()
                    .justify_start()
                    .label(label)
                    .disabled(self.share_busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_share_turn(id.clone(), cx);
                    })),
            );
        }
        sections.push(turns_box.into_any_element());
        let selected_count = self.share_selected_turns.len();
        let can_export = !self.share_busy
            && selected_count > 0
            && !self.share_turns.is_empty()
            && self.kernel.is_some();
        let mut local_export_row = h_flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("share-export-html")
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(if self.share_busy {
                        if zh { "导出中…" } else { "Exporting…" }
                    } else if zh {
                        "导出独立 HTML"
                    } else {
                        "Export standalone HTML"
                    })
                    .disabled(!can_export)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.export_current_share_local(LocalExportFormat::Html, cx);
                    })),
            )
            .child(
                Button::new("share-export-markdown")
                    .secondary()
                    .compact()
                    .label(if zh {
                        "导出 Markdown"
                    } else {
                        "Export Markdown"
                    })
                    .disabled(!can_export)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.export_current_share_local(LocalExportFormat::Markdown, cx);
                    })),
            )
            .child(
                Button::new("share-open-exports-dir")
                    .ghost()
                    .compact()
                    .label(if zh {
                        "打开导出目录"
                    } else {
                        "Open exports folder"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_local_share_exports_dir(cx);
                    })),
            );
        if let Some(phase) = &self.share_phase {
            local_export_row = local_export_row.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(phase.clone()),
            );
        }
        sections.push(local_export_row.into_any_element());

        if online_configured {
            sections.push(
                div()
                    .my_1()
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(palette.border))
                    .into_any_element(),
            );
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(if zh {
                        format!("自建在线分享（{online_origin}）")
                    } else {
                        format!("Self-hosted online share ({online_origin})")
                    })
                    .into_any_element(),
            );
            sections.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if zh { "权限模式" } else { "Access mode" }),
                    )
                    .child(
                        Button::new("share-access-mode")
                            .secondary()
                            .compact()
                            .label(access_mode_label(self.share_access_mode, self.locale))
                            .disabled(self.share_busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_share_access_mode(cx);
                            })),
                    )
                    .child(
                        Button::new("share-publish")
                            .secondary()
                            .compact()
                            .label(if self.share_busy {
                                if zh { "发布中…" } else { "Publishing…" }
                            } else if zh {
                                "发布到自建分享端"
                            } else {
                                "Publish to self-hosted server"
                            })
                            .disabled(!can_export)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.publish_share_from_input(cx);
                            })),
                    )
                    .into_any_element(),
            );
        } else {
            sections.push(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "开源版默认采用本地单文件导出，不向任何中心化服务器上传对话。如需在线分享或分享码导入，请配置环境变量 NIBI_SHARE_API_ORIGIN 指向你的自建分享服务。"
                    } else {
                        "Open-source NIBI defaults to local single-file export and uploads nothing to centralized servers. Set NIBI_SHARE_API_ORIGIN to enable self-hosted online sharing and code import."
                    })
                    .into_any_element(),
            );
        }
        if let Some(record) = &self.share_result {
            let localized = crate::share::localize_share_url(&record.share_url, zh);
            let url_for_copy = localized.clone();
            let url_for_open = localized.clone();
            let code_for_copy = record.share_code.clone();
            let expires = format_timestamp(record.expires_at);
            sections.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                        "分享已发布"
                    } else {
                        "Share published"
                    }))
                    .child(div().text_size(ui_px(11.)).child(format!(
                        "{}{}",
                        if zh { "链接：" } else { "Link: " },
                        localized
                    )))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{}{} · {} · {}",
                                if zh { "分享码：" } else { "Code: " },
                                record.share_code,
                                access_mode_label(record.access_mode, self.locale),
                                if zh {
                                    format!("过期时间：{expires}")
                                } else {
                                    format!("Expires: {expires}")
                                }
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("share-copy-url")
                                    .secondary()
                                    .compact()
                                    .label(if zh { "复制链接" } else { "Copy link" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_for_copy.clone(),
                                        ));
                                        this.share_notice = Some(if zh {
                                            "已复制分享链接。".to_owned()
                                        } else {
                                            "Share link copied.".to_owned()
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("share-open-url")
                                    .secondary()
                                    .compact()
                                    .label(if zh {
                                        "打开浏览器"
                                    } else {
                                        "Open in browser"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Err(error) = account::open_url(&url_for_open) {
                                            this.share_error = Some(error);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("share-copy-code")
                                    .ghost()
                                    .compact()
                                    .label(if zh { "复制分享码" } else { "Copy code" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_for_copy.clone(),
                                        ));
                                        this.share_notice = Some(if zh {
                                            "已复制分享码。".to_owned()
                                        } else {
                                            "Share code copied.".to_owned()
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if online_configured {
            sections.push(
                div()
                    .my_1()
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(palette.border))
                    .into_any_element(),
            );
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(if zh {
                        "从自建分享链接/分享码导入（.nibi-share）"
                    } else {
                        "Import from self-hosted share link/code (.nibi-share)"
                    })
                    .into_any_element(),
            );
            if let Some(error) = self.share_import_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.share_import_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            sections.push(self.share_input_field(
                if zh {
                    "分享链接或分享码".to_owned()
                } else {
                    "Share link or code".to_owned()
                },
                &self.share_import_code_input,
                palette,
            ));
            sections.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("share-import-run")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(if self.share_import_busy {
                                if zh { "导入中…" } else { "Importing…" }
                            } else if zh {
                                "导入分享并继续对话"
                            } else {
                                "Import & continue"
                            })
                            .disabled(self.share_import_busy || self.kernel.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_share_from_input(cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if zh {
                                "导入会在当前工作区创建会话并保留共享上下文，首条消息发送时自动附加。"
                            } else {
                                "Import creates a session in the current workspace; shared context attaches on your first message."
                            }),
                    )
                    .into_any_element(),
            );
        }

        h_flex()
            .id("share-overlay")
            .role(Role::Dialog)
            .aria_label(if zh {
                "分享会话"
            } else {
                "Share conversation"
            })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("share-panel-scroll")
                    .w(px(640.))
                    .max_h(px(620.))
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
