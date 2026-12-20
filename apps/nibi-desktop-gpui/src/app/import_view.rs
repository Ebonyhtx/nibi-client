//! W2-07 视图：外部 Agent 导入浮层、六类数据同步设置分区与项目云同步设置分区。

use crate::app::*;
use crate::data_sync::{ImportMode as DataImportMode, SyncCategory};
use crate::external_import::{ImportCategory, ImportMode as ExternalImportMode, ImportScope};
use gpui_kit::component::StyledExt as _;

fn is_zh(locale: crate::i18n::Locale) -> bool {
    locale == crate::i18n::Locale::ZhCn
}

fn category_label(category: ImportCategory, locale: crate::i18n::Locale) -> &'static str {
    match (category, is_zh(locale)) {
        (ImportCategory::Skills, true) => "技能",
        (ImportCategory::Skills, false) => "Skills",
        (ImportCategory::Commands, true) => "命令",
        (ImportCategory::Commands, false) => "Commands",
        (ImportCategory::Plugins, true) => "插件",
        (ImportCategory::Plugins, false) => "Plugins",
        (ImportCategory::McpServers, true) => "MCP 服务器",
        (ImportCategory::McpServers, false) => "MCP servers",
    }
}

fn scope_label(scope: ImportScope, locale: crate::i18n::Locale) -> &'static str {
    match (scope, is_zh(locale)) {
        (ImportScope::Global, true) => "全局",
        (ImportScope::Global, false) => "Global",
        (ImportScope::Project, true) => "项目",
        (ImportScope::Project, false) => "Project",
    }
}

fn target_scope_label(scope: Option<ImportScope>, locale: crate::i18n::Locale) -> &'static str {
    match (scope, is_zh(locale)) {
        (None, true) => "跟随来源",
        (None, false) => "Same as source",
        (Some(ImportScope::Global), true) => "全局",
        (Some(ImportScope::Global), false) => "Global",
        (Some(ImportScope::Project), true) => "项目",
        (Some(ImportScope::Project), false) => "Project",
    }
}

fn external_mode_label(mode: ExternalImportMode, locale: crate::i18n::Locale) -> &'static str {
    match (mode, is_zh(locale)) {
        (ExternalImportMode::Copy, true) => "直接复制",
        (ExternalImportMode::Copy, false) => "Copy",
        (ExternalImportMode::Symlink, true) => "软链接（symlink）",
        (ExternalImportMode::Symlink, false) => "Symlink",
    }
}

fn skip_reason_label(reason: &str, locale: crate::i18n::Locale) -> &'static str {
    match (reason, is_zh(locale)) {
        ("targetExists", true) => "目标已存在",
        ("targetExists", false) => "Target exists",
        ("sameNameExists", true) => "同名项已存在",
        ("sameNameExists", false) => "Name already exists",
        (_, true) => "已跳过",
        (_, false) => "Skipped",
    }
}

fn sync_category_label(category: SyncCategory, locale: crate::i18n::Locale) -> &'static str {
    match (category, is_zh(locale)) {
        (SyncCategory::Skills, true) => "技能（Skills）",
        (SyncCategory::Skills, false) => "Skills",
        (SyncCategory::Mcp, true) => "MCP 服务器",
        (SyncCategory::Mcp, false) => "MCP servers",
        (SyncCategory::Commands, true) => "斜杠命令（Commands）",
        (SyncCategory::Commands, false) => "Commands",
        (SyncCategory::Hooks, true) => "钩子（Hooks）",
        (SyncCategory::Hooks, false) => "Hooks",
        (SyncCategory::Subagents, true) => "子代理（Subagents）",
        (SyncCategory::Subagents, false) => "Subagents",
        (SyncCategory::Plugins, true) => "内联插件（Plugins）",
        (SyncCategory::Plugins, false) => "Plugins",
    }
}

impl NibiDesktopApp {
    fn import_input_field(
        &self,
        label: &'static str,
        input: &Entity<TextareaState>,
        palette: theme::Palette,
    ) -> AnyElement {
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .text_size(ui_px(10.))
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
                            .aria_label(label)
                            .appearance(false)
                            .bordered(false)
                            .h(px(30.)),
                    ),
            )
            .into_any_element()
    }

    // ── 外部 Agent 导入浮层 ──────────────────────────────────────────────

    pub(in crate::app) fn render_external_import_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let zh = is_zh(locale);
        let busy = self.external_import_busy;
        let mut sections: Vec<AnyElement> = Vec::new();
        let mut header = h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().text_size(ui_px(15.)).child(if zh {
                "从外部 Agent 导入"
            } else {
                "Import from external agents"
            }))
            .child(div().flex_1());
        if !busy {
            header = header.child(
                Button::new("external-import-close")
                    .ghost()
                    .compact()
                    .label(if zh { "关闭" } else { "Close" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_external_import(cx);
                    })),
            );
        }
        sections.push(header.into_any_element());
        sections.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "扫描本机已安装的 Claude Code / Codex / OpenCode 等外部 Agent 配置；勾选后导入到 NIBI 的用户级或工作区级配置。"
                } else {
                    "Scan configs from Claude Code / Codex / OpenCode and other agents, then import selected items into NIBI user or workspace config."
                })
                .into_any_element(),
        );
        let mut tabs = h_flex().gap_1().items_center();
        for category in ImportCategory::ALL {
            let active = self.external_import_category == category;
            let button = if active {
                Button::new(format!("external-import-tab-{}", category.as_str()))
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(category_label(category, locale))
            } else {
                Button::new(format!("external-import-tab-{}", category.as_str()))
                    .ghost()
                    .compact()
                    .label(category_label(category, locale))
            };
            tabs = tabs.child(button.disabled(busy).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.set_external_import_category(category, cx);
                },
            )));
        }
        sections.push(tabs.into_any_element());
        sections.push(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("external-import-target-scope")
                        .secondary()
                        .compact()
                        .label(format!(
                            "{}{}",
                            if zh {
                                "目标作用域："
                            } else {
                                "Target scope: "
                            },
                            target_scope_label(self.external_import_target_scope, locale)
                        ))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_external_import_target_scope(cx);
                        })),
                )
                .child(
                    Button::new("external-import-mode")
                        .secondary()
                        .compact()
                        .label(format!(
                            "{}{}",
                            if zh { "导入方式：" } else { "Mode: " },
                            external_mode_label(self.external_import_mode, locale)
                        ))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_external_import_mode(cx);
                        })),
                )
                .child(
                    Button::new("external-import-select-all")
                        .ghost()
                        .compact()
                        .label(if zh {
                            "全选/清空"
                        } else {
                            "Select all / clear"
                        })
                        .disabled(busy || self.external_import_result.is_none())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_external_import_select_all(cx);
                        })),
                )
                .child(
                    Button::new("external-import-rescan")
                        .ghost()
                        .compact()
                        .label(if zh { "重新扫描" } else { "Rescan" })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_external_import(this.external_import_category, cx);
                        })),
                )
                .into_any_element(),
        );
        if let Some(error) = &self.external_import_error {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if busy {
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "正在扫描/导入…"
                    } else {
                        "Scanning / importing…"
                    })
                    .into_any_element(),
            );
        }
        if let Some(discovery) = &self.external_import_result {
            let importable = discovery.importable_count(None);
            sections.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        format!(
                            "共发现 {} 个可导入项（已选 {}）",
                            importable,
                            self.external_import_selected.len()
                        )
                    } else {
                        format!(
                            "{} importable items ({} selected)",
                            importable,
                            self.external_import_selected.len()
                        )
                    })
                    .into_any_element(),
            );
            if discovery.agents.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "未发现该类别下的外部 Agent 配置。"
                        } else {
                            "No external agent configs found for this category."
                        })
                        .into_any_element(),
                );
            }
            let mut flat_index = 0usize;
            for agent in &discovery.agents {
                sections.push(
                    div()
                        .pt_1()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(agent.agent.label().to_owned())
                        .into_any_element(),
                );
                for root in &agent.source_roots {
                    sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{} · {}",
                                scope_label(root.scope, locale),
                                root.path
                            ))
                            .into_any_element(),
                    );
                    for item in &root.items {
                        let id = flat_index;
                        flat_index += 1;
                        let selected = self.external_import_selected.contains(&item.path);
                        let mut label =
                            format!("{} {}", if selected { "☑" } else { "☐" }, item.name);
                        if let Some(version) = &item.version {
                            label.push_str(&format!(" · v{version}"));
                        }
                        if let Some(reason) = item.skip_reason {
                            label.push_str(&format!(" · {}", skip_reason_label(reason, locale)));
                        } else if let Some(description) = item.description.as_deref()
                            && !description.trim().is_empty()
                        {
                            let short: String = description.trim().chars().take(40).collect();
                            label.push_str(&format!(" · {short}"));
                        }
                        let path = item.path.clone();
                        let importable = item.importable;
                        sections.push(
                            Button::new(format!("external-import-item-{id}"))
                                .secondary()
                                .compact()
                                .w_full()
                                .justify_start()
                                .label(label)
                                .disabled(busy || !importable)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_external_import_path(path.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        let selected_count = self.external_import_selected.len();
        sections.push(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("external-import-run")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(if zh {
                            format!("导入所选 {selected_count} 项")
                        } else {
                            format!("Import {selected_count} selected")
                        })
                        .disabled(busy || selected_count == 0)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_external_import(window, cx);
                        })),
                )
                .into_any_element(),
        );
        if let Some(summary) = &self.external_import_summary {
            sections.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().font_bold().text_size(ui_px(12.)).child(if zh {
                        format!(
                            "导入结果：成功 {}，跳过 {}，失败 {}",
                            summary.success_count, summary.skipped_count, summary.failed_count
                        )
                    } else {
                        format!(
                            "Result: {} imported, {} skipped, {} failed",
                            summary.success_count, summary.skipped_count, summary.failed_count
                        )
                    }))
                    .children(summary.task_results.iter().flat_map(|task| {
                        let mut rows: Vec<AnyElement> = Vec::new();
                        rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .child(format!(
                                    "{} · {} · {}",
                                    task.agent.label(),
                                    category_label(task.category, locale),
                                    task.status
                                ))
                                .into_any_element(),
                        );
                        for item in &task.items {
                            let mut text = format!("- {} [{}]", item.name, item.status);
                            if let Some(reason) = item.skip_reason {
                                text.push_str(&format!(
                                    "（{}）",
                                    skip_reason_label(reason, locale)
                                ));
                            }
                            if let Some(error) = &item.error {
                                text.push_str(&format!("：{error}"));
                            }
                            rows.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(if item.error.is_some() {
                                        palette.error
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(text)
                                    .into_any_element(),
                            );
                        }
                        rows
                    }))
                    .into_any_element(),
            );
        }

        h_flex()
            .id("external-import-overlay")
            .role(Role::Dialog)
            .aria_label(if zh {
                "从外部 Agent 导入"
            } else {
                "Import from external agents"
            })
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .child(
                v_flex()
                    .id("external-import-scroll")
                    .w(px(760.))
                    .max_h(px(640.))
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

    // ── 数据同步设置分区 ────────────────────────────────────────────────

    pub(in crate::app) fn render_data_sync_section(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let zh = is_zh(locale);
        let busy = self.data_sync_busy;
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            div()
                .font_bold()
                .text_size(ui_px(14.))
                .child(if zh { "数据同步" } else { "Data sync" })
                .into_any_element(),
        );
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "把本机 Skills / MCP / Commands / Hooks / Subagents / 内联插件导出为单个 .nibi-sync.zip 归档，或在另一台设备导入；导入默认只新增不覆盖，可切换为覆盖冲突项。"
                } else {
                    "Export Skills / MCP / Commands / Hooks / Subagents / inline plugins as one .nibi-sync.zip archive and import it on another device."
                })
                .into_any_element(),
        );
        let mut categories = h_flex().gap_2().items_center().flex_wrap();
        for category in SyncCategory::ALL {
            let selected = self.data_sync_categories.contains(&category);
            categories = categories.child(
                Button::new(format!("data-sync-category-{}", category.as_str()))
                    .secondary()
                    .compact()
                    .label(format!(
                        "{} {}",
                        if selected { "☑" } else { "☐" },
                        sync_category_label(category, locale)
                    ))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_data_sync_category(category, cx);
                    })),
            );
        }
        children.push(categories.into_any_element());
        children.push(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("data-sync-import-mode")
                        .secondary()
                        .compact()
                        .label(format!(
                            "{}{}",
                            if zh {
                                "导入冲突策略："
                            } else {
                                "Conflict policy: "
                            },
                            match (self.data_sync_mode, zh) {
                                (DataImportMode::CreateOnly, true) => "只新增，跳过已有项",
                                (DataImportMode::CreateOnly, false) =>
                                    "Create only (skip existing)",
                                (DataImportMode::Overwrite, true) => "覆盖已有项",
                                (DataImportMode::Overwrite, false) => "Overwrite existing",
                            }
                        ))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_data_sync_import_mode(cx);
                        })),
                )
                .child(
                    Button::new("data-sync-export")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(if busy {
                            if zh { "处理中…" } else { "Working…" }
                        } else if zh {
                            "导出归档…"
                        } else {
                            "Export archive…"
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.export_data_sync_archive(cx);
                        })),
                )
                .child(
                    Button::new("data-sync-import")
                        .secondary()
                        .compact()
                        .label(if zh {
                            "导入归档…"
                        } else {
                            "Import archive…"
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.import_data_sync_archive(window, cx);
                        })),
                )
                .into_any_element(),
        );
        if let Some(error) = &self.data_sync_error {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = &self.data_sync_notice {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        if let Some(export) = &self.data_sync_export {
            let per_category: Vec<String> = export
                .per_category
                .iter()
                .map(|(key, count)| format!("{key}: {count}"))
                .collect();
            children.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                        "{} {} · {} {}",
                        if zh {
                            "导出路径："
                        } else {
                            "Export path: "
                        },
                        export.path.display(),
                        if zh { "条目" } else { "items" },
                        export.total_items
                    )))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(per_category.join("，"))
                            .into_any_element(),
                    )
                    .into_any_element(),
            );
        }
        if let Some(import) = &self.data_sync_import {
            let mut items: Vec<AnyElement> = import
                .items
                .iter()
                .map(|item| {
                    let mut text = format!(
                        "{} / {} · {}",
                        sync_category_label(item.category, locale),
                        item.name,
                        item.status
                    );
                    if let Some(message) = &item.message {
                        text.push_str(&format!("：{message}"));
                    }
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(text)
                        .into_any_element()
                })
                .collect();
            if items.is_empty() {
                items.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "归档里没有所选类别的条目。"
                        } else {
                            "No selected items in the archive."
                        })
                        .into_any_element(),
                );
            }
            children.push(
                v_flex()
                    .gap_1()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                        "{} {} / {} / {} / {} / {}",
                        if zh {
                            "导入：新增"
                        } else {
                            "Import: created"
                        },
                        import.created,
                        if zh { "更新" } else { "updated" },
                        import.updated,
                        if zh { "跳过" } else { "skipped" },
                        import.skipped
                    )))
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{} {} · {} {}",
                                if zh { "冲突" } else { "conflicts" },
                                import.conflicts,
                                if zh { "失败" } else { "failed" },
                                import.failed
                            )),
                    )
                    .children(items)
                    .into_any_element(),
            );
        }
        v_flex()
            .id("settings-data-sync")
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .children(children)
            .into_any_element()
    }

    // ── 项目云同步设置分区 ──────────────────────────────────────────────

    pub(in crate::app) fn render_projects_section(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let zh = is_zh(locale);
        let busy = self.project_sync_action.is_some();
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            div()
                .font_bold()
                .text_size(ui_px(14.))
                .child(if zh {
                    "项目云同步（Project Sync）"
                } else {
                    "Project Sync"
                })
                .into_any_element(),
        );
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(if zh {
                    "把当前工作区文件按 50 MiB 单文件上限扫描并上传为云端版本；拉取前会备份将被覆盖/删除的本地文件到 .nibi-project-backups/，冲突可逐文件选择保留本地或云端。"
                } else {
                    "Scan the current workspace (50 MiB per-file limit) and upload versions; pulls back up overwritten/deleted local files under .nibi-project-backups/ and let you resolve conflicts per file."
                })
                .into_any_element(),
        );
        if !self.project_sync_logged_in {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "请先在 NIBI 客户端登录账号后再使用项目云同步。"
                    } else {
                        "Sign in to your NIBI account to use Project Sync."
                    })
                    .into_any_element(),
            );
            children.push(
                Button::new("project-sync-open-account")
                    .secondary()
                    .compact()
                    .label(if zh {
                        "打开账号面板"
                    } else {
                        "Open account panel"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_account_panel(cx);
                    }))
                    .into_any_element(),
            );
            children.push(
                Button::new("project-sync-retry-login")
                    .ghost()
                    .compact()
                    .label(if zh { "已登录，刷新" } else { "Refresh" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_project_sync(cx);
                    }))
                    .into_any_element(),
            );
        } else {
            children.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("project-sync-refresh")
                            .ghost()
                            .compact()
                            .label(if self.project_sync_loading {
                                if zh { "刷新中…" } else { "Refreshing…" }
                            } else if zh {
                                "刷新项目列表"
                            } else {
                                "Refresh projects"
                            })
                            .disabled(self.project_sync_loading || busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_project_sync(cx);
                            })),
                    )
                    .when_some(self.project_sync_action.clone(), |this, action| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(action),
                        )
                    })
                    .into_any_element(),
            );
            children.push(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if zh {
                                "我的云项目"
                            } else {
                                "Cloud projects"
                            }),
                    )
                    .children(self.project_sync_projects.iter().map(|project| {
                        let selected = self.project_sync_selected.as_deref() == Some(&project.id);
                        let id = project.id.clone();
                        let conflict_suffix = if project.head_conflicts.is_empty() {
                            String::new()
                        } else {
                            format!(" · {} 冲突", project.head_conflicts.len())
                        };
                        let label = format!(
                            "{} {} · {} · r{}{conflict_suffix}",
                            if selected { "●" } else { "○" },
                            project.name,
                            project.role,
                            project.head_version,
                        );
                        Button::new(format!("project-sync-project-{}", project.id))
                            .secondary()
                            .compact()
                            .w_full()
                            .justify_start()
                            .label(label)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_project_sync_project(id.clone(), cx);
                            }))
                            .into_any_element()
                    }))
                    .when(self.project_sync_projects.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(if zh {
                                    "还没有云项目：在下方创建新项目，或输入邀请码加入。"
                                } else {
                                    "No cloud projects yet: create one or join with an invite code."
                                }),
                        )
                    })
                    .into_any_element(),
            );
            children.push(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(div().w(px(240.)).child(self.import_input_field(
                        if zh {
                            "新建项目名称"
                        } else {
                            "New project name"
                        },
                        &self.project_sync_name_input,
                        palette,
                    )))
                    .child(
                        Button::new("project-sync-create")
                            .secondary()
                            .compact()
                            .label(if zh { "创建项目" } else { "Create" })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_project_sync_project(window, cx);
                            })),
                    )
                    .child(div().w(px(200.)).child(self.import_input_field(
                        if zh { "邀请码" } else { "Invite code" },
                        &self.project_sync_join_input,
                        palette,
                    )))
                    .child(
                        Button::new("project-sync-join")
                            .secondary()
                            .compact()
                            .label(if zh { "加入项目" } else { "Join" })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.join_project_sync_project(window, cx);
                            })),
                    )
                    .into_any_element(),
            );
            if let Some(manifest) = &self.project_sync_manifest {
                children.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                            "{} {} · base r{} · {} {}",
                            if zh {
                                "工作区副本："
                            } else {
                                "Workspace copy: "
                            },
                            manifest.project_id,
                            manifest.base_version,
                            manifest.base_files.len(),
                            if zh { "个文件" } else { "files" }
                        )))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "{} · {}",
                                    manifest.server_url,
                                    manifest.updated_at.clone().unwrap_or_default()
                                ))
                                .into_any_element(),
                        )
                        .into_any_element(),
                );
            } else {
                children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "当前工作区尚未关联云项目（首次上传后会写入 .nibi-project.json 清单）。"
                        } else {
                            "This workspace is not linked to a cloud project yet (upload writes .nibi-project.json)."
                        })
                        .into_any_element(),
                );
            }
            if let Some(status) = &self.project_sync_status {
                children.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                            "{} {} · r{} · head {} · {} {}",
                            if zh {
                                "项目状态："
                            } else {
                                "Project status: "
                            },
                            status.project.name,
                            status.head_version,
                            status.head_kind.clone().unwrap_or_else(|| "—".to_owned()),
                            status.members.len(),
                            if zh { "名成员" } else { "members" }
                        )))
                        .into_any_element(),
                );
            }
            children.push(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(div().flex_1().child(self.import_input_field(
                        if zh {
                            "版本说明（可选）"
                        } else {
                            "Version message (optional)"
                        },
                        &self.project_sync_message_input,
                        palette,
                    )))
                    .child(
                        Button::new("project-sync-upload")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(if zh {
                                "上传当前工作区"
                            } else {
                                "Upload workspace"
                            })
                            .disabled(busy || self.project_sync_selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.project_sync_upload(cx);
                            })),
                    )
                    .child(
                        Button::new("project-sync-pull")
                            .secondary()
                            .compact()
                            .label(if zh {
                                "拉取云端版本"
                            } else {
                                "Pull cloud version"
                            })
                            .disabled(busy || self.project_sync_selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.project_sync_pull(cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.project_sync_error {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = &self.project_sync_notice {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        if let Some(revision) = self.project_sync_conflict_revision {
            let mut conflict_box = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.error))
                .bg(rgb(palette.card))
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(if zh {
                            format!(
                                "云端已更新，存在 {} 个冲突（草稿 r{revision}）",
                                self.project_sync_conflicts.len()
                            )
                        } else {
                            format!(
                                "Cloud updated: {} conflicts (draft r{revision})",
                                self.project_sync_conflicts.len()
                            )
                        }),
                );
            let mut seen = BTreeSet::new();
            for conflict in &self.project_sync_conflicts {
                if !seen.insert(conflict.path.clone()) {
                    continue;
                }
                let path = conflict.path.clone();
                let choice = self
                    .project_sync_conflict_choices
                    .get(&conflict.path)
                    .map(String::as_str)
                    .unwrap_or("ours");
                let choice_label = if choice == "theirs" {
                    if zh {
                        "保留云端（theirs）"
                    } else {
                        "Keep cloud (theirs)"
                    }
                } else if zh {
                    "保留本地（ours）"
                } else {
                    "Keep local (ours)"
                };
                conflict_box = conflict_box.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_px(11.))
                                .child(conflict.path.clone()),
                        )
                        .child(
                            Button::new(format!("project-sync-conflict-{}", conflict.path))
                                .secondary()
                                .compact()
                                .label(choice_label)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.project_sync_toggle_conflict_choice(path.clone(), cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            conflict_box = conflict_box.child(
                Button::new("project-sync-resolve")
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(if zh {
                        "提交冲突选择"
                    } else {
                        "Resolve conflicts"
                    })
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.project_sync_resolve_conflicts(cx);
                    })),
            );
            children.push(conflict_box.into_any_element());
        } else if !self.project_sync_conflicts.is_empty() {
            let lines: Vec<String> = self.project_sync_conflict_summary().into_iter().collect();
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} {}",
                        if zh {
                            "云端 head 存在未合并冲突："
                        } else {
                            "Head has unresolved conflicts: "
                        },
                        lines.join("；")
                    ))
                    .into_any_element(),
            );
        }
        v_flex()
            .id("settings-projects")
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .children(children)
            .into_any_element()
    }
}
