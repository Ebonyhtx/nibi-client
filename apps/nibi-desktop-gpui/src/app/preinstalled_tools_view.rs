//! 预装工具浮层视图（W2-09 / AC-P1-15）：文档/数学建模分组、单项与整组安装、
//! 下载/解包/自检进度、失败重试、已安装入口诊断与许可摘要。

use crate::app::*;
use crate::preinstalled_tools::{
    self, BundleStatus, InstallableTool, ToolsState, format_megabytes, group_installable_tools,
    licenses,
};
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;

fn group_title(id: &str, zh: bool) -> &'static str {
    match (id, zh) {
        ("documents", true) => "文档工具",
        ("documents", false) => "Document tools",
        ("math", true) => "数学建模工具",
        ("math", false) => "Math modeling tools",
        ("other", true) => "其他工具",
        ("other", false) => "Other tools",
        (_, true) => "预装工具",
        (_, false) => "Preinstalled tools",
    }
}

fn group_description(id: &str, zh: bool) -> &'static str {
    match (id, zh) {
        ("documents", true) => "Python、PDF 处理与 Office 文档转换所需的本地工具。",
        ("documents", false) => {
            "Local tools for Python, PDF processing and Office document conversion."
        }
        ("math", true) => "数学建模插件使用的独立 Python 环境与 TeX Live。",
        ("math", false) => {
            "Dedicated Python environment and TeX Live used by the math modeling plugin."
        }
        ("other", true) => "其它随客户端提供的可选工具。",
        ("other", false) => "Other optional tools shipped with the client.",
        (_, true) => "",
        (_, false) => "",
    }
}

fn status_label(status: &str, zh: bool) -> &'static str {
    match (status, zh) {
        ("install", true) => "未安装",
        ("install", false) => "Not installed",
        ("update", true) => "可更新",
        ("update", false) => "Update available",
        ("upToDate", true) => "已安装",
        ("upToDate", false) => "Installed",
        (_, true) => "未知",
        (_, false) => "Unknown",
    }
}

fn bundle_status_label(status: &BundleStatus, zh: bool) -> String {
    match (status, zh) {
        (BundleStatus::Ready, true) => "已就绪".to_owned(),
        (BundleStatus::Ready, false) => "Ready".to_owned(),
        (BundleStatus::NotInstalled, true) => "未安装".to_owned(),
        (BundleStatus::NotInstalled, false) => "Not installed".to_owned(),
        (BundleStatus::Partial { installed, total }, true) => {
            format!("已安装 {installed}/{total}")
        }
        (BundleStatus::Partial { installed, total }, false) => {
            format!("{installed}/{total} installed")
        }
        (BundleStatus::Update { count }, true) => format!("可更新 {count} 项"),
        (BundleStatus::Update { count }, false) => format!("{count} update(s) available"),
    }
}

fn phase_label(phase: &str, zh: bool) -> String {
    let text = match (phase, zh) {
        ("builtin-catalog", true) => "内置目录",
        ("builtin-catalog", false) => "Builtin catalog",
        ("local-catalog", true) => "本地清单",
        ("local-catalog", false) => "Local catalog",
        ("download", true) => "下载",
        ("download", false) => "Download",
        ("unpack", true) => "解包",
        ("unpack", false) => "Unpack",
        ("rewrite", true) => "改写安装路径",
        ("rewrite", false) => "Rewrite paths",
        ("required-files", true) => "校验必需文件",
        ("required-files", false) => "Verify required files",
        ("publish", true) => "发布安装目录",
        ("publish", false) => "Publish install",
        ("runtime-check", true) => "运行自检",
        ("runtime-check", false) => "Runtime check",
        ("entries", true) => "写入入口",
        ("entries", false) => "Write entries",
        ("catalog-write", true) => "写入本地清单",
        ("catalog-write", false) => "Write catalog",
        ("downloading", true) => "下载中",
        ("downloading", false) => "Downloading",
        ("verifying", true) => "校验摘要",
        ("verifying", false) => "Verifying checksum",
        ("publishing", true) => "落盘归档",
        ("publishing", false) => "Publishing archive",
        ("unpacking", true) => "解包中",
        ("unpacking", false) => "Unpacking",
        ("checking", true) => "运行自检",
        ("checking", false) => "Checking runtime",
        ("registering", true) => "注册入口",
        ("registering", false) => "Registering entries",
        (other, _) => other,
    };
    text.to_owned()
}

fn format_progress(progress: &Value, zh: bool) -> String {
    let tool_id = progress["toolId"].as_str().unwrap_or_default();
    let phase = progress["phase"].as_str().unwrap_or_default();
    let mut label = format!("{tool_id} · {}", phase_label(phase, zh));
    if let (Some(bytes), Some(total)) = (
        progress.get("bytes").and_then(Value::as_u64),
        progress.get("totalBytes").and_then(Value::as_u64),
    ) && total > 0
    {
        label.push_str(&format!(
            " · {} / {} MB",
            format_megabytes(bytes),
            format_megabytes(total)
        ));
    } else if let Some(total) = progress.get("totalBytes").and_then(Value::as_u64) {
        label.push_str(&format!(" · {} MB", format_megabytes(total)));
    }
    label
}

impl NibiDesktopApp {
    fn preinstalled_busy_label(&self, zh: bool) -> String {
        match self.preinstalled_tools_busy.as_deref() {
            Some(key) if key.starts_with("group:") => {
                let id = key.trim_start_matches("group:");
                format!(
                    "{} {}…",
                    if zh { "正在安装" } else { "Installing" },
                    group_title(id, zh)
                )
            }
            Some(key) if key.starts_with("remove:") => {
                format!(
                    "{} {}…",
                    if zh { "正在移除" } else { "Removing" },
                    key.trim_start_matches("remove:")
                )
            }
            Some(key) if key.starts_with("install:") => {
                format!(
                    "{} {}…",
                    if zh { "正在安装" } else { "Installing" },
                    key.trim_start_matches("install:")
                )
            }
            Some(other) => other.to_owned(),
            None => String::new(),
        }
    }

    fn render_preinstalled_group(
        &self,
        palette: theme::Palette,
        group_id: &str,
        tools: Vec<&InstallableTool>,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.preinstalled_tools_busy.is_some();
        let status = preinstalled_tools::bundle_status(&tools);
        let pending: Vec<&InstallableTool> = tools
            .iter()
            .copied()
            .filter(|tool| tool.status != "upToDate")
            .collect();
        let total_download: u64 = pending.iter().map(|tool| tool.download_size_bytes).sum();
        let group_busy = self
            .preinstalled_tools_busy
            .as_deref()
            .is_some_and(|key| key == format!("group:{group_id}"));
        let group_button_label = if group_busy {
            if zh { "安装中…" } else { "Installing…" }.to_owned()
        } else if pending.is_empty() {
            if zh {
                "已全部安装"
            } else {
                "All installed"
            }
            .to_owned()
        } else if matches!(status, BundleStatus::Update { .. }) {
            format!(
                "{} {}",
                if zh { "更新全部" } else { "Update all" },
                pending.len()
            )
        } else if pending.len() < tools.len() {
            format!(
                "{} {}",
                if zh {
                    "安装其余"
                } else {
                    "Install remaining"
                },
                pending.len()
            )
        } else {
            format!(
                "{} {}",
                if zh { "安装全部" } else { "Install all" },
                pending.len()
            )
        };
        let group_id_owned = group_id.to_owned();
        let mut rows: Vec<AnyElement> = Vec::new();
        for tool in &tools {
            let tool_busy = self
                .preinstalled_tools_busy
                .as_deref()
                .is_some_and(|key| key == format!("install:{}", tool.tool_id));
            let action_label = if tool_busy {
                if zh { "安装中…" } else { "Installing…" }
            } else if tool.status == "upToDate" {
                if zh { "已安装" } else { "Installed" }
            } else if tool.status == "update" {
                if zh { "更新" } else { "Update" }
            } else if zh {
                "安装"
            } else {
                "Install"
            };
            let tool_id = tool.tool_id.clone();
            let mut info = v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().text_size(ui_px(12.)).child(tool.display_name.clone()))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("{} · v{}", tool.tool_id, tool.version)),
                        ),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "{} · {} MB",
                            status_label(&tool.status, zh),
                            format_megabytes(tool.download_size_bytes)
                        )),
                );
            if let Some(error) = self.preinstalled_tools_task_errors.get(&tool.tool_id) {
                info = info.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.error))
                        .child(error.clone()),
                );
            }
            let mut row = h_flex().items_center().gap_2().child(info).child(
                Button::new(format!("preinstalled-install-{}", tool.tool_id))
                    .secondary()
                    .compact()
                    .label(action_label)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_single_preinstalled_tool_action(&tool_id, cx);
                    })),
            );
            if self.preinstalled_tools_remove_confirm.as_deref() == Some(tool.tool_id.as_str()) {
                row = row.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.error))
                        .child(if zh {
                            "请在下方确认"
                        } else {
                            "Confirm below"
                        }),
                );
            }
            rows.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(row.into_any_element())
                    .into_any_element(),
            );
        }
        let card = v_flex()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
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
                                            .child(group_title(group_id, zh)),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(bundle_status_label(&status, zh)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(group_description(group_id, zh)),
                            ),
                    )
                    .child(
                        Button::new(format!("preinstalled-group-{group_id}"))
                            .secondary()
                            .compact()
                            .label(if pending.is_empty() {
                                group_button_label
                            } else {
                                format!(
                                    "{} · {} MB",
                                    group_button_label,
                                    format_megabytes(total_download)
                                )
                            })
                            .disabled(busy || pending.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.install_preinstalled_group_action(&group_id_owned, cx);
                            })),
                    ),
            )
            .children(rows);
        card.into_any_element()
    }

    fn render_preinstalled_installed(
        &self,
        palette: theme::Palette,
        state: &ToolsState,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.preinstalled_tools_busy.is_some();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            div()
                .font_bold()
                .text_size(ui_px(12.))
                .child(if zh {
                    "已安装工具"
                } else {
                    "Installed tools"
                })
                .into_any_element(),
        );
        let Some(tools) = state.tools.as_ref() else {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(
                        if zh {
                            "本地清单不可用，无法列出已安装工具（不会自动回收入口）。"
                        } else {
                            "Local catalog unavailable; installed tools cannot be listed and entries are never reclaimed automatically."
                        },
                    )
                    .into_any_element(),
            );
            return v_flex()
                .gap_2()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .children(children)
                .into_any_element();
        };
        if tools.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "尚未安装任何预装工具。"
                    } else {
                        "No preinstalled tools are installed yet."
                    })
                    .into_any_element(),
            );
        }
        for tool in tools {
            let tool_id = tool.tool_id.clone();
            let confirming =
                self.preinstalled_tools_remove_confirm.as_deref() == Some(tool.tool_id.as_str());
            let entries: Vec<AnyElement> = tool
                .entries
                .iter()
                .map(|entry| {
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(if entry.present {
                            palette.ink_subtle
                        } else {
                            palette.error
                        }))
                        .child(format!(
                            "{} → {}{}",
                            entry.name,
                            entry.target,
                            if entry.present {
                                if zh {
                                    "（入口存在）"
                                } else {
                                    " (present)"
                                }
                            } else if zh {
                                "（入口缺失）"
                            } else {
                                " (missing)"
                            }
                        ))
                        .into_any_element()
                })
                .collect();
            children.push(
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
                                                    .text_size(ui_px(12.))
                                                    .child(tool.display_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(ui_px(10.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(format!(
                                                        "{} · v{}",
                                                        tool.tool_id, tool.version
                                                    )),
                                            )
                                            .when(tool.entry_out_of_sync, |this| {
                                                this.child(
                                                    div()
                                                        .text_size(ui_px(10.))
                                                        .text_color(rgb(palette.error))
                                                        .child(if zh {
                                                            "入口不同步"
                                                        } else {
                                                            "Entries out of sync"
                                                        }),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(tool.install_dir.clone()),
                                    ),
                            )
                            .child(
                                Button::new(format!("preinstalled-remove-{}", tool.tool_id))
                                    .secondary()
                                    .compact()
                                    .label(if confirming {
                                        if zh {
                                            "再次点击确认移除"
                                        } else {
                                            "Click again to remove"
                                        }
                                    } else if zh {
                                        "移除入口"
                                    } else {
                                        "Remove entries"
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_preinstalled_tool_action(&tool_id, cx);
                                    })),
                            ),
                    )
                    .children(entries)
                    .into_any_element(),
            );
        }
        children.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "移除只删除入口文件与本地清单记录，不删除已下载的安装目录与归档。"
                } else {
                    "Removing only deletes entry files and the local catalog record; downloaded install directories and archives are kept."
                })
                .into_any_element(),
        );
        v_flex()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .children(children)
            .into_any_element()
    }

    pub(in crate::app) fn render_preinstalled_tools_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let busy = self.preinstalled_tools_busy.is_some();
        let mut sections: Vec<AnyElement> = Vec::new();

        let mut header = h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().text_size(ui_px(15.)).child(if zh {
                "预装工具"
            } else {
                "Preinstalled tools"
            }))
            .child(div().flex_1())
            .child(
                Button::new("preinstalled-refresh")
                    .ghost()
                    .compact()
                    .label(if zh { "刷新" } else { "Refresh" })
                    .disabled(busy || self.preinstalled_tools_loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_preinstalled_tools(cx);
                    })),
            )
            .child(
                Button::new("preinstalled-close")
                    .ghost()
                    .compact()
                    .label(if zh { "关闭" } else { "Close" })
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_preinstalled_tools(cx);
                    })),
            );
        if self.preinstalled_tools_loading && !busy {
            header = header.child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh { "正在读取…" } else { "Loading…" }),
            );
        }
        sections.push(header.into_any_element());
        sections.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "按需下载文档与数学建模工具并写入本机专用 bin 目录；安装后由客户端内核把该目录前置到会话 PATH。"
                } else {
                    "Download document and math modeling tools on demand into a dedicated local bin directory; the kernel prepends that directory to session PATH."
                })
                .into_any_element(),
        );

        if let Some(key) = self.preinstalled_tools_busy.clone() {
            let mut progress_text = self.preinstalled_busy_label(zh);
            if let Some(progress) = self.preinstalled_tools_progress.as_ref() {
                progress_text.push_str(" · ");
                progress_text.push_str(&format_progress(progress, zh));
            }
            let _ = key;
            sections.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().text_size(ui_px(11.)).child(progress_text))
                    .into_any_element(),
            );
        }
        if let Some(error) = self.preinstalled_tools_error.as_ref() {
            let retryable = self.preinstalled_tools_task_errors.len() == 1;
            let mut row = h_flex().items_center().gap_2().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
            if retryable {
                row = row.child(
                    Button::new("preinstalled-retry")
                        .secondary()
                        .compact()
                        .label(if zh { "重试" } else { "Retry" })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry_failed_preinstalled_tools_action(cx);
                        })),
                );
            }
            sections.push(
                v_flex()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .child(row)
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.preinstalled_tools_notice.as_ref() {
            sections.push(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }

        if let Some(state) = self.preinstalled_tools_state.as_ref() {
            if !state.catalog_available {
                sections.push(
                    div()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "本地工具清单不可用（缺失或校验失败）；为避免误删，已安装入口不会被自动回收。仍可重新安装工具以修复清单。"
                        } else {
                            "The local catalog is unavailable (missing or failed integrity check). Installed entries are never reclaimed automatically; you can still reinstall a tool to repair the catalog."
                        })
                        .into_any_element(),
                );
            }
            if !state.cdn_configured {
                sections.push(
                    div()
                        .p_2()
                        .rounded(px(8.))
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(if zh {
                            "未配置可用下载源（NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL 为空或全部非法）。"
                        } else {
                            "No usable download source is configured (NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL is empty or all entries are invalid)."
                        })
                        .into_any_element(),
                );
            }
            let groups = group_installable_tools(&state.installable);
            if groups.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "内置目录没有当前平台可安装的工具。"
                        } else {
                            "No tools in the builtin catalog match this platform."
                        })
                        .into_any_element(),
                );
            }
            for group in groups {
                let card = self.render_preinstalled_group(palette, group.id, group.tools, zh, cx);
                sections.push(card);
            }
            sections.push(self.render_preinstalled_installed(palette, state, zh, cx));

            sections.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("preinstalled-toggle-diagnostics")
                            .ghost()
                            .compact()
                            .label(if self.preinstalled_tools_show_diagnostics {
                                if zh {
                                    "收起诊断"
                                } else {
                                    "Hide diagnostics"
                                }
                            } else if zh {
                                "诊断信息"
                            } else {
                                "Diagnostics"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_preinstalled_tools_diagnostics(cx);
                            })),
                    )
                    .child(
                        Button::new("preinstalled-toggle-licenses")
                            .ghost()
                            .compact()
                            .label(if self.preinstalled_tools_show_licenses {
                                if zh { "收起许可" } else { "Hide licenses" }
                            } else if zh {
                                "第三方许可"
                            } else {
                                "Third-party licenses"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_preinstalled_tools_licenses(cx);
                            })),
                    )
                    .into_any_element(),
            );
            if self.preinstalled_tools_show_diagnostics {
                let mut diag = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .child(format!("binDir: {}", state.bin_dir)),
                    )
                    .child(div().text_size(ui_px(10.)).child(format!(
                        "{}: {}",
                        if zh {
                            "未纳管入口"
                        } else {
                            "Unmanaged entries"
                        },
                        if state.unmanaged_entry_names.is_empty() {
                            "—".to_owned()
                        } else {
                            state.unmanaged_entry_names.join(", ")
                        }
                    )));
                if let Some(tools) = state.tools.as_ref() {
                    for tool in tools {
                        for entry in &tool.entries {
                            diag = diag.child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(if entry.present {
                                        palette.ink_subtle
                                    } else {
                                        palette.error
                                    }))
                                    .child(format!(
                                        "{} [{}] {} → {}",
                                        tool.tool_id,
                                        if entry.present {
                                            if zh { "存在" } else { "present" }
                                        } else if zh {
                                            "缺失"
                                        } else {
                                            "missing"
                                        },
                                        entry.name,
                                        entry.target
                                    )),
                            );
                        }
                    }
                }
                sections.push(diag.into_any_element());
            }
            if self.preinstalled_tools_show_licenses {
                let mut list = v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper));
                if let Some(entries) = licenses() {
                    for entry in entries {
                        list = list
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .child(format!("{} · {}", entry.display_name, entry.license)),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("{} · {}", entry.source_url, entry.obligations)),
                            );
                    }
                } else {
                    list = list.child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if zh {
                                "未随包提供许可清单。"
                            } else {
                                "No bundled license list."
                            }),
                    );
                }
                sections.push(list.into_any_element());
            }
        } else if self.preinstalled_tools_error.is_none() {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在读取预装工具状态…"
                    } else {
                        "Loading preinstalled tools…"
                    })
                    .into_any_element(),
            );
        }

        h_flex()
            .id("preinstalled-tools-overlay")
            .role(Role::Dialog)
            .aria_label(if zh {
                "预装工具"
            } else {
                "Preinstalled tools"
            })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("preinstalled-tools-scroll")
                    .w(px(720.))
                    .max_h(px(660.))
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
