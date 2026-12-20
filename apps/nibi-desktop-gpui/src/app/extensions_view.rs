//! 设置页扩展管理视图（W2-03）：插件/市场、MCP、技能、命令、子代理、Hooks、
//! 记忆、输出样式与用户级 AGENTS.md。数据读写全部经 `extensions.rs`。

use crate::app::*;
use crate::extensions::{ExtensionKind, ExtensionScope};
use gpui_kit::component::StyledExt as _;

impl NibiDesktopApp {
    pub(in crate::app) fn render_extension_manager(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.extension_kind_for_section() {
            Some(ExtensionKind::Plugin) => self.render_plugin_manager(palette, cx),
            Some(ExtensionKind::Mcp) => self.render_mcp_manager(palette, cx),
            Some(ExtensionKind::Skill) => self.render_skill_manager(palette, cx),
            Some(ExtensionKind::Command) => self.render_command_manager(palette, cx),
            Some(ExtensionKind::Subagent) => self.render_subagent_manager(palette, cx),
            Some(ExtensionKind::Hook) => self.render_hook_manager(palette, cx),
            Some(ExtensionKind::Memory) => self.render_memory_manager(palette, cx),
            Some(ExtensionKind::OutputStyle) => self.render_personalization_manager(palette, cx),
            None => div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child("当前分区没有扩展管理内容。")
                .into_any_element(),
        }
    }

    fn extension_banner(&self, palette: theme::Palette) -> Vec<AnyElement> {
        let mut banners = Vec::new();
        if let Some(error) = &self.extension_error {
            banners.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if let Some(notice) = &self.extension_notice {
            banners.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        banners
    }

    fn extension_field(
        &self,
        label: &'static str,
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
                            .h(px(height)),
                    ),
            )
            .into_any_element()
    }

    fn extension_scope_button(
        &self,
        _palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Button::new("extensions-scope-toggle")
            .secondary()
            .compact()
            .label(format!("作用域：{}", self.extension_scope.label()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.extension_toggle_scope(cx);
            }))
            .into_any_element()
    }

    fn extension_editor_actions(
        &self,
        palette: theme::Palette,
        save_label: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editing = self.extension_editing_id.is_some();
        h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("extensions-editor-save")
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(save_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.extension_save_current(window, cx);
                    })),
            )
            .child(
                Button::new("extensions-editor-new")
                    .ghost()
                    .compact()
                    .label(if editing {
                        "取消编辑"
                    } else {
                        "清空表单"
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if editing {
                            this.reset_extension_editor(window, cx);
                        } else {
                            this.extension_begin_new(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    // ── 插件与市场 ─────────────────────────────────────────────────────────

    fn render_plugin_manager(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children = self.extension_banner(palette);
        let snapshot = &self.extension_snapshot;
        let header_extra = Button::new("extensions-open-resource-panel")
            .secondary()
            .compact()
            .label("会话资源面板")
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_resource_panel_from_settings(cx);
            }))
            .into_any_element();
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "插件",
                "启用/停用、卸载与恢复内置插件；权限确认与审计事件写入现有 plugin-consents / plugin-audit 文件。",
                Some(header_extra),
                cx,
            ),
        );

        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!("已发现插件 · {}", snapshot.plugins.len()))
                .into_any_element(),
        );
        if snapshot.plugins.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("当前配置中没有发现插件；可添加本地市场源或检查工作区配置。")
                    .into_any_element(),
            );
        }
        for plugin in &snapshot.plugins {
            let plugin_id = plugin.id.clone();
            let consent_key = format!("plugin-consent:{}", plugin.id);
            let uninstall_key = format!("uninstall:{}", plugin.id);
            let consent_pending = self.extension_confirm.as_deref() == Some(consent_key.as_str());
            let uninstall_confirm =
                self.extension_confirm.as_deref() == Some(uninstall_key.as_str());
            let trust_label = match plugin.trust.as_str() {
                "official" => "官方",
                "builtin" => "内置",
                "local" => "本地",
                _ => "社区",
            };
            let status_label = if plugin.suppressed {
                "已卸载（可恢复）"
            } else if plugin.enabled {
                "已启用"
            } else {
                "已停用"
            };
            let status_color = if plugin.suppressed {
                palette.error
            } else if plugin.enabled {
                palette.success
            } else {
                palette.ink_subtle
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
                                .child(div().font_bold().child(plugin.title.clone()))
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · v{} · {} · {}",
                                            plugin.id, plugin.version, trust_label, status_label
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(status_color))
                                .child(status_label),
                        ),
                );
            if !plugin.description.is_empty() {
                row = row.child(
                    div()
                        .text_size(ui_px(12.))
                        .child(plugin.description.clone()),
                );
            }
            let mut meta = vec![format!(
                "技能 {} · MCP {} · 子代理 {}",
                plugin.skills.len(),
                plugin.mcp_servers.len(),
                plugin.subagents.len()
            )];
            if plugin.conflicting {
                meta.push("存在同名冲突".to_owned());
            }
            row = row.child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(meta.join(" · ")),
            );
            if !plugin.permissions.is_empty() {
                row = row.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!(
                            "权限声明：{} · 同意状态：{}",
                            plugin.permissions.join(", "),
                            if plugin.consent_granted {
                                "已同意当前版本"
                            } else {
                                "未同意"
                            }
                        )),
                );
            }
            if !plugin.capabilities.is_empty() {
                row = row.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("能力声明：{}", plugin.capabilities.join(", "))),
                );
            }
            if consent_pending {
                row = row.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child("启用前请确认上述权限声明与能力声明"),
                        )
                        .child(
                            Button::new(format!("plugin-consent-confirm-{}", plugin.id))
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label("同意并启用")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.confirm_plugin_consent_action(&plugin_id, window, cx);
                                })),
                        )
                        .child(
                            Button::new(format!("plugin-consent-cancel-{}", plugin.id))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.extension_confirm = None;
                                    this.extension_notice = None;
                                    cx.notify();
                                })),
                        ),
                );
            } else {
                let mut actions = h_flex().gap_1().items_center();
                if plugin.restorable {
                    let restore_id = plugin.id.clone();
                    actions = actions.child(
                        Button::new(format!("plugin-restore-{}", plugin.id))
                            .secondary()
                            .compact()
                            .label("恢复内置")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.restore_builtin_plugin_action(&restore_id, window, cx);
                            })),
                    );
                } else {
                    let toggle_id = plugin.id.clone();
                    let enable = !plugin.enabled;
                    actions = actions.child(
                        Button::new(format!("plugin-toggle-{}", plugin.id))
                            .secondary()
                            .compact()
                            .label(if plugin.enabled { "停用" } else { "启用" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_plugin_enabled_action(&toggle_id, enable, window, cx);
                            })),
                    );
                    if plugin.installed || plugin.builtin {
                        let uninstall_id = plugin.id.clone();
                        actions = actions.child(
                            Button::new(format!("plugin-uninstall-{}", plugin.id))
                                .ghost()
                                .compact()
                                .label(if uninstall_confirm {
                                    "确认卸载"
                                } else {
                                    "卸载"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.uninstall_plugin_action(&uninstall_id, window, cx);
                                })),
                        );
                    }
                }
                row = row.child(actions);
            }
            children.push(row.into_any_element());
        }

        // 市场源
        children.push(
            div()
                .pt_2()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!("插件市场源 · {}", snapshot.marketplaces.len()))
                .into_any_element(),
        );
        children.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child("支持本地目录 / marketplace.json 源与已缓存清单安装；网络刷新、签名与付费门禁归后续阶段。")
                .into_any_element(),
        );
        for market in &snapshot.marketplaces {
            let remove_key = format!("marketplace-remove:{}", market.id);
            let remove_confirm = self.extension_confirm.as_deref() == Some(remove_key.as_str());
            let mut actions = h_flex().gap_1().items_center();
            if market.refreshable {
                let refresh_id = market.id.clone();
                actions = actions.child(
                    Button::new(format!("marketplace-refresh-{}", market.id))
                        .ghost()
                        .compact()
                        .label("刷新")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.refresh_marketplace_action(&refresh_id, window, cx);
                        })),
                );
            }
            if !market.is_builtin {
                let remove_id = market.id.clone();
                actions = actions.child(
                    Button::new(format!("marketplace-remove-{}", market.id))
                        .ghost()
                        .compact()
                        .label(if remove_confirm {
                            "确认删除"
                        } else {
                            "删除市场"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_marketplace_action(&remove_id, window, cx);
                        })),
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
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_bold()
                                            .text_size(ui_px(12.))
                                            .child(market.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {} · {} 个插件",
                                                market.id, market.source_label, market.plugin_count
                                            )),
                                    ),
                            )
                            .child(actions),
                    )
                    .into_any_element(),
            );
        }
        children.push(
            h_flex()
                .gap_2()
                .items_end()
                .child(div().flex_1().min_w_0().child(self.extension_field(
                    "市场 id",
                    &self.extension_marketplace_id_input,
                    30.,
                    palette,
                )))
                .child(div().flex_1().min_w_0().child(self.extension_field(
                    "本地市场目录或清单路径",
                    &self.extension_marketplace_source_input,
                    30.,
                    palette,
                )))
                .child(
                    Button::new("marketplace-add")
                        .secondary()
                        .compact()
                        .label("添加市场源")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_marketplace_action(window, cx);
                        })),
                )
                .into_any_element(),
        );

        if !snapshot.marketplace_plugins.is_empty() {
            children.push(
                div()
                    .pt_2()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!("市场条目 · {}", snapshot.marketplace_plugins.len()))
                    .into_any_element(),
            );
            for entry in &snapshot.marketplace_plugins {
                let marketplace = entry.marketplace.clone();
                let name = entry.name.clone();
                let confirm_key =
                    format!("marketplace-install:{}:{}", entry.marketplace, entry.name);
                let consent_pending =
                    self.extension_confirm.as_deref() == Some(confirm_key.as_str());
                let mut row = h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        v_flex()
                            .gap_0()
                            .min_w_0()
                            .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                                "{}{} · v{}",
                                entry.name,
                                if entry.paid { "（付费）" } else { "" },
                                entry.version
                            )))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{}{}",
                                        entry.marketplace,
                                        if entry.description.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · {}", entry.description)
                                        }
                                    )),
                            ),
                    );
                let outdated = entry.installed
                    && entry
                        .installed_version
                        .as_deref()
                        .is_some_and(|installed| installed != entry.version);
                if entry.installed && !outdated {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.success))
                            .child("已安装"),
                    );
                } else if entry.installed || entry.installable {
                    if entry.installable {
                        let marketplace_for_click = marketplace.clone();
                        let name_for_click = name.clone();
                        row = row.child(
                            Button::new(format!("marketplace-install-{}-{}", marketplace, name))
                                .secondary()
                                .compact()
                                .label(if consent_pending {
                                    "同意并安装"
                                } else if outdated {
                                    "更新"
                                } else {
                                    "安装"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.install_marketplace_plugin_action(
                                        &marketplace_for_click,
                                        &name_for_click,
                                        consent_pending,
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    } else {
                        row = row.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "已安装 {}；更新需联网/签名源，后续阶段支持",
                                    entry.installed_version.as_deref().unwrap_or("旧版本")
                                )),
                        );
                    }
                } else {
                    row = row.child(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("源需联网/签名，后续阶段支持"),
                    );
                }
                children.push(row.into_any_element());
            }
        }

        if !snapshot.audit.is_empty() {
            children.push(
                div()
                    .pt_2()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child("最近插件审计")
                    .into_any_element(),
            );
            for event in snapshot.audit.iter().take(8) {
                let mut text = format!("{} · {} · {}", event.at, event.event_type, event.plugin_id);
                if !event.permissions.is_empty() {
                    text.push_str(&format!(" · {}", event.permissions.join(", ")));
                }
                children.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(text)
                        .into_any_element(),
                );
            }
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── MCP ────────────────────────────────────────────────────────────────

    fn render_mcp_manager(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children = self.extension_banner(palette);
        let connect_button = Button::new("extensions-mcp-connect")
            .secondary()
            .compact()
            .label("连接并刷新 MCP 状态")
            .on_click(cx.listener(|this, _, _, cx| {
                this.refresh_resources(true, cx);
            }))
            .into_any_element();
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "MCP 服务器",
                "用户/工作区 config.json 的 mcp.servers 增删改与启停；状态来自内核 mcp/list 投影。",
                Some(connect_button),
                cx,
            ),
        );
        let mut form = v_flex()
            .gap_2()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_bold().text_size(ui_px(12.)).child(
                        if self.extension_editing_id.is_some() {
                            "编辑 MCP 服务器"
                        } else {
                            "新增 MCP 服务器"
                        },
                    ))
                    .child(self.extension_scope_button(palette, cx)),
            )
            .child(self.extension_field("名称", &self.extension_name_input, 30., palette))
            .child(self.extension_field(
                "配置 JSON（stdio: command/args/env；http/sse/streamableHttp: url/headers/oauth）",
                &self.extension_config_input,
                110.,
                palette,
            ))
            .child(self.extension_editor_actions(palette, self.tr("common.save"), cx));
        if let Some(editing) = &self.extension_editing_id {
            form = form.child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("正在编辑：{editing}")),
            );
        }
        children.push(form.into_any_element());
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "已配置 MCP 服务器 · {}",
                    self.extension_snapshot.mcp_servers.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.mcp_servers.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("尚未配置 MCP 服务器。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.mcp_servers {
            let selector =
                crate::app::actions::extensions::mcp_selector(record.scope, &record.name);
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Mcp, &selector);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let transport = record
                .config
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    if record.config.get("command").is_some() {
                        "stdio"
                    } else {
                        "http"
                    }
                });
            let summary = record
                .config
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| record.config.get("command").and_then(Value::as_str))
                .unwrap_or("未填写地址/命令");
            let kernel_status = self
                .resources
                .mcp_servers
                .iter()
                .find(|server| server.name == record.name)
                .map(|server| server.status_label().to_owned());
            let name_for_toggle = record.name.clone();
            let name_for_delete = record.name.clone();
            let selector_for_edit = selector.clone();
            let name_for_edit = record.name.clone();
            let scope_for_edit = record.scope;
            let toggle_scope = record.scope;
            let delete_scope = record.scope;
            let enabled = record.enabled;
            let mut actions = h_flex().gap_1().items_center();
            actions = actions.child(
                Button::new(format!("mcp-toggle-{selector}"))
                    .secondary()
                    .compact()
                    .label(if enabled { "停用" } else { "启用" })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.extension_toggle_enabled(
                            ExtensionKind::Mcp,
                            &crate::app::actions::extensions::mcp_selector(
                                toggle_scope,
                                &name_for_toggle,
                            ),
                            !enabled,
                            window,
                            cx,
                        );
                    })),
            );
            actions = actions.child(
                Button::new(format!("mcp-edit-{selector}"))
                    .ghost()
                    .compact()
                    .label("编辑")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = (name_for_edit.as_str(), scope_for_edit);
                        this.extension_edit_item(
                            ExtensionKind::Mcp,
                            &selector_for_edit,
                            window,
                            cx,
                        );
                    })),
            );
            actions = actions.child(
                Button::new(format!("mcp-delete-{selector}"))
                    .ghost()
                    .compact()
                    .label(if delete_confirm {
                        "确认删除"
                    } else {
                        "删除"
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = (delete_scope, name_for_delete.as_str());
                        this.extension_delete_item(ExtensionKind::Mcp, &selector, window, cx);
                    })),
            );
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(record.name.clone()))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{}{} · {} · {}",
                                                record.scope.label(),
                                                if record.enabled {
                                                    " · 已启用"
                                                } else {
                                                    " · 已停用"
                                                },
                                                transport,
                                                summary
                                            )),
                                    ),
                            )
                            .child(actions),
                    )
                    .when_some(kernel_status, |this, status| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("内核状态：{status}")),
                        )
                    })
                    .into_any_element(),
            );
        }
        children.push(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child("OAuth 配置保存在 server 配置的 oauth 字段；工作区 MCP trust 审核与跨设备共享开关归后续阶段。")
                .into_any_element(),
        );
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Skills ─────────────────────────────────────────────────────────────

    fn render_skill_manager(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children = self.extension_banner(palette);
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "技能",
                "在用户/工作区 .nibi/skills 目录创建、编辑、启停与删除技能；插件技能由插件管理。",
                None,
                cx,
            ),
        );
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().font_bold().text_size(ui_px(12.)).child(
                            if self.extension_editing_id.is_some() {
                                "编辑技能"
                            } else {
                                "新增技能"
                            },
                        ))
                        .child(self.extension_scope_button(palette, cx)),
                )
                .child(self.extension_field("技能名称", &self.extension_name_input, 30., palette))
                .child(self.extension_field(
                    "描述",
                    &self.extension_description_input,
                    44.,
                    palette,
                ))
                .child(self.extension_field(
                    "SKILL.md 正文",
                    &self.extension_content_input,
                    140.,
                    palette,
                ))
                .child(self.extension_editor_actions(palette, self.tr("common.save"), cx))
                .into_any_element(),
        );
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "本地技能 · {}",
                    self.extension_snapshot.skills.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.skills.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("尚未发现本地技能。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.skills {
            let id = record.id.clone();
            let edit_id = id.clone();
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Skill, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let toggle_id = id.clone();
            let enabled = record.enabled;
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(record.name.clone()))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {} · {}",
                                                record.scope.label(),
                                                record.source,
                                                record.id
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new(format!("skill-toggle-{id}"))
                                            .secondary()
                                            .compact()
                                            .label(if enabled { "停用" } else { "启用" })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_toggle_enabled(
                                                    ExtensionKind::Skill,
                                                    &toggle_id,
                                                    !enabled,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("skill-edit-{id}"))
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_edit_item(
                                                    ExtensionKind::Skill,
                                                    &edit_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("skill-delete-{id}"))
                                            .ghost()
                                            .compact()
                                            .label(if delete_confirm {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_delete_item(
                                                    ExtensionKind::Skill,
                                                    &id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .when(!record.description.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .child(record.description.clone()),
                        )
                    })
                    .into_any_element(),
            );
        }
        if !self.resources.skills.is_empty() {
            children.push(
                div()
                    .pt_2()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(format!(
                        "内核技能目录（只读投影）· {}",
                        self.resources.skills.len()
                    ))
                    .into_any_element(),
            );
            for skill in self.resources.skills.iter().take(20) {
                let mut meta = vec![skill.scope_label().to_owned()];
                if let Some(plugin) = &skill.plugin_name {
                    meta.push(format!("插件 {plugin}"));
                }
                meta.push(
                    if skill.enabled {
                        "已启用"
                    } else {
                        "已停用"
                    }
                    .to_owned(),
                );
                children.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("{} · {}", skill.name, meta.join(" · ")))
                        .into_any_element(),
                );
            }
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Commands ───────────────────────────────────────────────────────────

    fn render_command_manager(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut children = self.extension_banner(palette);
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "命令",
                "在用户/工作区 .nibi/commands 目录创建、编辑、启停与删除 Markdown 斜杠命令。",
                None,
                cx,
            ),
        );
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().font_bold().text_size(ui_px(12.)).child(
                            if self.extension_editing_id.is_some() {
                                "编辑命令"
                            } else {
                                "新增命令"
                            },
                        ))
                        .child(self.extension_scope_button(palette, cx)),
                )
                .child(self.extension_field(
                    "命令名（如 /review 或 /team/check）",
                    &self.extension_name_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "描述",
                    &self.extension_description_input,
                    44.,
                    palette,
                ))
                .child(self.extension_field(
                    "参数提示（argument-hint，可选）",
                    &self.extension_config_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "提示词正文",
                    &self.extension_content_input,
                    140.,
                    palette,
                ))
                .child(self.extension_editor_actions(palette, self.tr("common.save"), cx))
                .into_any_element(),
        );
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "本地命令 · {}",
                    self.extension_snapshot.commands.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.commands.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("尚未发现本地命令。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.commands {
            let id = record.id.clone();
            let edit_id = id.clone();
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Command, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let toggle_id = id.clone();
            let enabled = record.enabled;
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(record.name.clone()))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{}{}{}",
                                                record.scope.label(),
                                                if record.enabled {
                                                    " · 已启用"
                                                } else {
                                                    " · 已停用"
                                                },
                                                if record.argument_hint.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!(" · 参数提示 {}", record.argument_hint)
                                                }
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new(format!("command-toggle-{id}"))
                                            .secondary()
                                            .compact()
                                            .label(if enabled { "停用" } else { "启用" })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_toggle_enabled(
                                                    ExtensionKind::Command,
                                                    &toggle_id,
                                                    !enabled,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("command-edit-{id}"))
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_edit_item(
                                                    ExtensionKind::Command,
                                                    &edit_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("command-delete-{id}"))
                                            .ghost()
                                            .compact()
                                            .label(if delete_confirm {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_delete_item(
                                                    ExtensionKind::Command,
                                                    &id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .when(!record.description.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .child(record.description.clone()),
                        )
                    })
                    .into_any_element(),
            );
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Subagents ──────────────────────────────────────────────────────────

    fn render_subagent_manager(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut children = self.extension_banner(palette);
        let panel_button = Button::new("extensions-open-subagent-panel")
            .secondary()
            .compact()
            .label("运行中子代理面板")
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_subagent_panel_from_settings(cx);
            }))
            .into_any_element();
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "子代理",
                "在用户/工作区 agents 目录创建、编辑、启停与删除 Markdown 子代理配置。",
                Some(panel_button),
                cx,
            ),
        );
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().font_bold().text_size(ui_px(12.)).child(
                            if self.extension_editing_id.is_some() {
                                "编辑子代理"
                            } else {
                                "新增子代理"
                            },
                        ))
                        .child(self.extension_scope_button(palette, cx)),
                )
                .child(self.extension_field(
                    "名称（3–50 位字母/数字/连字符，不得使用内置保留名）",
                    &self.extension_name_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "描述",
                    &self.extension_description_input,
                    44.,
                    palette,
                ))
                .child(self.extension_field(
                    "系统提示词",
                    &self.extension_content_input,
                    140.,
                    palette,
                ))
                .child(self.extension_editor_actions(palette, self.tr("common.save"), cx))
                .into_any_element(),
        );
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "本地子代理 · {}",
                    self.extension_snapshot.subagents.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.subagents.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("尚未发现本地子代理配置。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.subagents {
            let id = record.id.clone();
            let edit_id = id.clone();
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Subagent, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let toggle_id = id.clone();
            let enabled = record.enabled;
            let can_toggle = record.scope == ExtensionScope::User;
            let mut actions = h_flex().gap_1().items_center();
            if can_toggle {
                actions = actions.child(
                    Button::new(format!("subagent-toggle-{id}"))
                        .secondary()
                        .compact()
                        .label(if enabled { "停用" } else { "启用" })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.extension_toggle_enabled(
                                ExtensionKind::Subagent,
                                &toggle_id,
                                !enabled,
                                window,
                                cx,
                            );
                        })),
                );
            }
            actions = actions
                .child(
                    Button::new(format!("subagent-edit-{id}"))
                        .ghost()
                        .compact()
                        .label("编辑")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.extension_edit_item(ExtensionKind::Subagent, &edit_id, window, cx);
                        })),
                )
                .child(
                    Button::new(format!("subagent-delete-{id}"))
                        .ghost()
                        .compact()
                        .label(if delete_confirm {
                            "确认删除"
                        } else {
                            "删除"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.extension_delete_item(ExtensionKind::Subagent, &id, window, cx);
                        })),
                );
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(record.name.clone()))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {}",
                                                record.scope.label(),
                                                if record.enabled {
                                                    "已启用"
                                                } else {
                                                    "已停用"
                                                }
                                            )),
                                    ),
                            )
                            .child(actions),
                    )
                    .when(!record.description.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui_px(11.))
                                .child(record.description.clone()),
                        )
                    })
                    .into_any_element(),
            );
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Hooks ──────────────────────────────────────────────────────────────

    fn render_hook_manager(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children = self.extension_banner(palette);
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "Hooks",
                "在用户/工作区 .nibi/config.json 的 hooks.events 中管理声明式钩子；工作区 Hook 信任审核仍由内核评审流处理。",
                None,
                cx,
            ),
        );
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().font_bold().text_size(ui_px(12.)).child(
                            if self.extension_editing_id.is_some() {
                                "编辑 Hook"
                            } else {
                                "新增 Hook"
                            },
                        ))
                        .child(self.extension_scope_button(palette, cx))
                        .child(
                            Button::new("hook-event-cycle")
                                .secondary()
                                .compact()
                                .label(format!("事件：{}", self.extension_event))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cycle_extension_event(cx);
                                })),
                        ),
                )
                .child(self.extension_field(
                    "matcher（可选，如 Bash）",
                    &self.extension_name_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "类型（process 或 command）",
                    &self.extension_description_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field("命令", &self.extension_config_input, 44., palette))
                .child(self.extension_editor_actions(palette, self.tr("common.save"), cx))
                .into_any_element(),
        );
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "已配置 Hooks · {}",
                    self.extension_snapshot.hooks.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.hooks.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("尚未配置 Hooks。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.hooks {
            let id = record.id.clone();
            let edit_id = id.clone();
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Hook, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let toggle_id = id.clone();
            let enabled = record.enabled;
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(div().font_bold().child(format!(
                                        "{} · {}{}",
                                        record.event,
                                        record.hook_type,
                                        if record.matcher.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · matcher {}", record.matcher)
                                        }
                                    )))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {} · {}",
                                                record.scope.label(),
                                                if record.enabled {
                                                    "已启用"
                                                } else {
                                                    "已停用"
                                                },
                                                record.command
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new(format!("hook-toggle-{id}"))
                                            .secondary()
                                            .compact()
                                            .label(if enabled { "停用" } else { "启用" })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_toggle_enabled(
                                                    ExtensionKind::Hook,
                                                    &toggle_id,
                                                    !enabled,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("hook-edit-{id}"))
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_edit_item(
                                                    ExtensionKind::Hook,
                                                    &edit_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("hook-delete-{id}"))
                                            .ghost()
                                            .compact()
                                            .label(if delete_confirm {
                                                "确认删除"
                                            } else {
                                                "删除"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_delete_item(
                                                    ExtensionKind::Hook,
                                                    &id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Memory ─────────────────────────────────────────────────────────────

    fn render_memory_manager(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut children = self.extension_banner(palette);
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "记忆",
                "全局记忆开关、用户级 MEMORY.md 与项目记忆文件（.nibi/cli/memories/projects）。",
                None,
                cx,
            ),
        );
        let memory_enabled = self.settings.memory_enabled;
        children.push(
            h_flex()
                .justify_between()
                .items_center()
                .gap_3()
                .px_2()
                .py_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .child(self.tr("settings.memory.workspaceMemory")),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("settings.memoryDescription")),
                        ),
                )
                .child(
                    Button::new("memory-manager-toggle")
                        .secondary()
                        .compact()
                        .label(format!(
                            "{}: {}",
                            self.tr("settings.memoryTitle"),
                            if memory_enabled {
                                "已开启"
                            } else {
                                "已关闭"
                            }
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_memory_enabled(cx);
                        })),
                )
                .into_any_element(),
        );
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(div().font_bold().text_size(ui_px(12.)).child(
                    if self.extension_editing_id.is_some() {
                        "编辑记忆文件"
                    } else {
                        "记忆编辑器"
                    },
                ))
                .child(self.extension_field(
                    "文件名（项目记忆需 .md，例如 MEMORY.md）",
                    &self.extension_name_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "项目 workspace id（保存用户记忆时留空）",
                    &self.extension_config_input,
                    30.,
                    palette,
                ))
                .child(self.extension_field(
                    "记忆内容",
                    &self.extension_content_input,
                    140.,
                    palette,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("memory-save-user")
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label("保存用户记忆")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_user_memory_action(window, cx);
                                })),
                        )
                        .child(
                            Button::new("memory-save-project")
                                .secondary()
                                .compact()
                                .label("保存项目记忆")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_project_memory_action(window, cx);
                                })),
                        )
                        .child(
                            Button::new("memory-editor-new")
                                .ghost()
                                .compact()
                                .label("清空表单")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reset_extension_editor(window, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        );
        children.push(
            div()
                .pt_1()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "记忆文件 · {}",
                    self.extension_snapshot.memory.len()
                ))
                .into_any_element(),
        );
        if self.extension_snapshot.memory.is_empty() {
            children.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("暂无记忆文件。")
                    .into_any_element(),
            );
        }
        for record in &self.extension_snapshot.memory {
            let id = record.id.clone();
            let edit_id = id.clone();
            let delete_id = id.clone();
            let is_user_memory = record.is_user_memory;
            let delete_key = crate::app::extension_delete_key(ExtensionKind::Memory, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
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
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_bold()
                                            .text_size(ui_px(12.))
                                            .child(record.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} 字符",
                                                record.content.chars().count()
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new(format!("memory-edit-{id}"))
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_edit_item(
                                                    ExtensionKind::Memory,
                                                    &edit_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new(format!("memory-delete-{id}"))
                                            .ghost()
                                            .compact()
                                            .label(if delete_confirm {
                                                if is_user_memory {
                                                    "确认清空"
                                                } else {
                                                    "确认删除"
                                                }
                                            } else if is_user_memory {
                                                "清空"
                                            } else {
                                                "删除"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.extension_delete_item(
                                                    ExtensionKind::Memory,
                                                    &delete_id,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }
        v_flex().gap_2().children(children).into_any_element()
    }

    // ── Personalization + Output Styles ────────────────────────────────────

    fn render_personalization_manager(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut children = self.extension_banner(palette);
        children.insert(
            0,
            self.extension_title_block(
                palette,
                "个性化",
                "用户级 AGENTS.md（最多 100 KB）与 ~/.claude/output-styles 输出样式管理。",
                None,
                cx,
            ),
        );
        let bytes = self.extension_content_input.read(cx).value().len();
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child("用户级 AGENTS.md"),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(if bytes > 100 * 1024 {
                                    palette.error
                                } else {
                                    palette.ink_subtle
                                }))
                                .child(format!("{bytes} / 102400 字节")),
                        ),
                )
                .child(self.extension_field(
                    "AGENTS.md 内容",
                    &self.extension_content_input,
                    180.,
                    palette,
                ))
                .child(
                    Button::new("personalization-save-agents")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label("保存 AGENTS.md")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_personalization_action(window, cx);
                        })),
                )
                .into_any_element(),
        );
        children.push(
            div()
                .pt_2()
                .font_bold()
                .text_size(ui_px(12.))
                .child(format!(
                    "输出样式 · {}",
                    self.extension_snapshot.output_styles.len()
                ))
                .into_any_element(),
        );
        for record in &self.extension_snapshot.output_styles {
            let id = record.id.clone();
            let set_id = id.clone();
            let edit_id = id.clone();
            let delete_id = id.clone();
            let delete_key = crate::app::extension_delete_key(ExtensionKind::OutputStyle, &id);
            let delete_confirm = self.extension_confirm.as_deref() == Some(delete_key.as_str());
            let mut actions = h_flex().gap_1().items_center();
            if !record.active {
                actions = actions.child(
                    Button::new(format!("output-style-activate-{id}"))
                        .secondary()
                        .compact()
                        .label("设为激活")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_active_output_style_action(&set_id, window, cx);
                        })),
                );
            }
            if !record.is_builtin {
                actions = actions.child(
                    Button::new(format!("output-style-edit-{id}"))
                        .ghost()
                        .compact()
                        .label("编辑")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.extension_edit_item(
                                ExtensionKind::OutputStyle,
                                &edit_id,
                                window,
                                cx,
                            );
                        })),
                );
                actions = actions.child(
                    Button::new(format!("output-style-delete-{id}"))
                        .ghost()
                        .compact()
                        .label(if delete_confirm {
                            "确认删除"
                        } else {
                            "删除"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.extension_delete_item(
                                ExtensionKind::OutputStyle,
                                &delete_id,
                                window,
                                cx,
                            );
                        })),
                );
            }
            children.push(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        v_flex()
                            .gap_0()
                            .min_w_0()
                            .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                                "{}{}",
                                record.name,
                                if record.active {
                                    "（当前激活）"
                                } else {
                                    ""
                                }
                            )))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{}{}",
                                        if record.is_builtin {
                                            "内置"
                                        } else {
                                            "自定义"
                                        },
                                        if record.description.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" · {}", record.description)
                                        }
                                    )),
                            ),
                    )
                    .child(actions)
                    .into_any_element(),
            );
        }
        children.push(
            v_flex()
                .gap_2()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(div().font_bold().text_size(ui_px(12.)).child(
                    if self.extension_editing_id.is_some() {
                        "编辑输出样式"
                    } else {
                        "新增输出样式"
                    },
                ))
                .child(self.extension_field("样式名称", &self.extension_name_input, 30., palette))
                .child(self.extension_field(
                    "描述",
                    &self.extension_description_input,
                    44.,
                    palette,
                ))
                .child(self.extension_field(
                    "样式指令正文",
                    &self.extension_content_input,
                    120.,
                    palette,
                ))
                .child(self.extension_editor_actions(palette, self.tr("common.save"), cx))
                .into_any_element(),
        );
        v_flex().gap_2().children(children).into_any_element()
    }

    fn extension_title_block(
        &self,
        palette: theme::Palette,
        title: &str,
        subtitle: &str,
        extra: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loading = self.extension_loading;
        let mut row = h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(14.))
                    .child(title.to_owned()),
            )
            .child(div().flex_1().min_w_0());
        if let Some(extra) = extra {
            row = row.child(extra);
        }
        row.child(
            Button::new("extensions-refresh")
                .secondary()
                .compact()
                .label(if loading { "读取中…" } else { "刷新" })
                .disabled(loading)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.refresh_extensions(window, cx);
                })),
        )
        .child(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(subtitle.to_owned()),
        )
        .into_any_element()
    }
}
