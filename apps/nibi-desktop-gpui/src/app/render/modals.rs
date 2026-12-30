//! 居中纸墨模态抽屉宿主（rounded-2xl + 遮罩 + `.occlude()`）与系统级覆盖层。

use super::artifacts::{
    render_artifact_preset_model, render_attachment_preview_body, render_workflow_debugger_panel,
};
use super::sidebar::group_color_hex;
use crate::app::*;
use crate::nibi_icons;
use gpui_kit::component::Sizable as _;

struct ModalFrame {
    id: &'static str,
    title: String,
    max_w_px: f32,
    viewport: (f32, f32),
}

impl NibiDesktopApp {
    /// 按与 `render_active_modal_drawer` 相同的优先级关闭当前最顶层居中模态抽屉。
    pub(super) fn close_topmost_modal_drawer(&mut self) -> bool {
        if self.settings_menu_open {
            self.settings_menu_open = false;
        } else if self.provider_panel_open {
            self.provider_panel_open = false;
        } else if self.usage_panel_open {
            self.usage_panel_open = false;
        } else if self.resource_panel_open {
            self.resource_panel_open = false;
        } else if self.plans_panel_open {
            self.plans_panel_open = false;
        } else if self.debug_panel_open {
            self.debug_panel_open = false;
        } else if self.storage_panel_open {
            self.storage_panel_open = false;
        } else if self.projects_panel_open {
            self.projects_panel_open = false;
        } else if self.workflow_panel_open {
            self.workflow_panel_open = false;
        } else if self.artifact_panel_open {
            self.artifact_panel_open = false;
        } else if self.attachment_panel_open {
            self.attachment_panel_open = false;
        } else if self.subagent_panel_open {
            self.subagent_panel_open = false;
        } else if self.account_panel_open {
            self.account_panel_open = false;
        } else if self.context_panel_open {
            self.context_panel_open = false;
        } else if self.deletion_loading
            || self.deletion_preview.is_some()
            || self.deletion_error.is_some()
        {
            self.clear_deletion_state();
        } else {
            return false;
        }
        true
    }

    fn wrap_modal_drawer(
        &self,
        frame: ModalFrame,
        palette: theme::Palette,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (viewport_width, viewport_height) = frame.viewport;
        let is_narrow = viewport_width < 640.0;
        let card_max_w =
            (viewport_width - if is_narrow { 20.0 } else { 32.0 }).clamp(300.0, frame.max_w_px);
        let card_max_h =
            (viewport_height - if is_narrow { 32.0 } else { 48.0 }).clamp(240.0, 780.0);
        let backdrop_scrim = if self.theme.is_dark() {
            rgba(0x00000073)
        } else {
            rgba(0x1c2b424d)
        };
        let id = frame.id;
        let title = frame.title;
        h_flex()
            .id(format!("{id}-backdrop"))
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .p(px(if is_narrow { 10. } else { 16. }))
            .bg(backdrop_scrim)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.close_topmost_modal_drawer() {
                        cx.notify();
                    }
                }),
            )
            .child(
                v_flex()
                    .id(id)
                    .role(Role::Dialog)
                    .aria_label(title.clone())
                    .occlude()
                    .w_full()
                    .max_w(px(card_max_w))
                    .max_h(px(card_max_h))
                    .min_h_0()
                    .overflow_hidden()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
                    .bg(rgb(palette.card))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px(px(if is_narrow { 16. } else { 20. }))
                            .py_3()
                            .bg(rgb(palette.surface))
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .font_family(theme::font_display())
                                    .font_semibold()
                                    .text_size(ui_px(16.))
                                    .text_color(rgb(palette.ink))
                                    .child(title),
                            )
                            .child(
                                Button::new(format!("{id}-close"))
                                    .ghost()
                                    .compact()
                                    .small()
                                    .rounded(px(6.))
                                    .icon(Icon::new(IconName::Close).size(px(14.)))
                                    .tooltip(self.tr("common.close"))
                                    .accessibility_label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.close_topmost_modal_drawer() {
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .id(format!("{id}-scroll"))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(if is_narrow { 12. } else { 20. }))
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    /// 渲染当前优先级最高的单个居中模态抽屉（避免多层遮罩叠加）。
    pub(super) fn render_active_modal_drawer(
        &self,
        palette: theme::Palette,
        delete_title: &str,
        draft_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewport = window.viewport_size();
        let size = (f32::from(viewport.width), f32::from(viewport.height));
        let (id, title_key, max_w_px, body): (&'static str, &'static str, f32, AnyElement) =
            if self.settings_menu_open {
                (
                    "modal-settings",
                    "settings.title",
                    900.0,
                    self.render_settings_panel(palette, window, cx),
                )
            } else if let Some(body) = self.render_provider_panel(palette, window, cx) {
                ("modal-provider", "topbar.provider", 820.0, body)
            } else if let Some(body) = self.render_usage_panel(palette, cx) {
                ("modal-usage", "topbar.usage", 820.0, body)
            } else if let Some(body) = self.render_resources_panel(palette, cx) {
                ("modal-resources", "topbar.resources", 860.0, body)
            } else if let Some(body) = self.render_plans_panel(palette, cx) {
                ("modal-plans", "topbar.plans", 820.0, body)
            } else if let Some(body) = self.render_debug_panel(palette, draft_mode, cx) {
                ("modal-debug", "topbar.debug", 860.0, body)
            } else if let Some(body) = self.render_storage_panel(palette, cx) {
                ("modal-storage", "settings.storage_cleanup", 820.0, body)
            } else if self.projects_panel_open {
                (
                    "modal-projects",
                    "settings.projects.title",
                    820.0,
                    render_organization_panel(self, cx),
                )
            } else if let Some(body) = self.render_workflow_panel(palette, window, cx) {
                ("modal-workflow", "sidebar.workflows", 900.0, body)
            } else if let Some(body) = self.render_artifact_panel(palette, cx) {
                ("modal-artifact", "sidebar.artifacts", 820.0, body)
            } else if let Some(body) = self.render_attachment_panel(palette, cx) {
                ("modal-attachment", "sidebar.attachments", 820.0, body)
            } else if let Some(body) = self.render_subagent_panel(palette, draft_mode, cx) {
                ("modal-subagent", "sidebar.subagents", 820.0, body)
            } else if let Some(body) = self.render_account_panel(palette, cx) {
                ("modal-account", "sidebar.account", 680.0, body)
            } else if let Some(body) = self.render_context_panel(palette, cx) {
                ("modal-context", "topbar.group.branch_context", 760.0, body)
            } else {
                let body = self.render_deletion_panel(palette, delete_title, cx)?;
                ("modal-deletion", "topbar.group.session_manage", 640.0, body)
            };
        Some(self.wrap_modal_drawer(
            ModalFrame {
                id,
                title: self.tr(title_key).to_owned(),
                max_w_px,
                viewport: size,
            },
            palette,
            body,
            cx,
        ))
    }

    pub(super) fn render_system_overlays(
        &self,
        palette: theme::Palette,
        sidebar_collapsed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays: Vec<AnyElement> = Vec::new();
        if let Some(ov) = self.render_onboarding_overlay(palette, cx) {
            overlays.push(ov);
        }
        if self.worktree_active_creation.is_some() {
            overlays.push(self.render_worktree_creation_overlay(sidebar_collapsed, cx));
        }
        if self.worktree_panel_open {
            overlays.push(self.render_worktree_panel_overlay(cx));
        }
        if self.worktree_quit_confirm {
            overlays.push(self.render_worktree_quit_overlay(cx));
        }
        if let Some(ov) = self.render_about_overlay(palette, cx) {
            overlays.push(ov);
        }
        if let Some(ov) = self.render_cua_indicator_overlay(palette, window, cx) {
            overlays.push(ov);
        }
        if self.share_panel_open {
            overlays.push(self.render_share_overlay(palette, cx));
        }
        if self.external_import_open {
            overlays.push(self.render_external_import_overlay(palette, cx));
        }
        if self.preinstalled_tools_open {
            overlays.push(self.render_preinstalled_tools_overlay(palette, cx));
        }
        if self.resource_manager.open {
            overlays.push(self.render_resource_manager_overlay(palette, cx));
        }
        if self.trajectory_viewer.open {
            overlays.push(self.render_trajectory_overlay(palette, cx));
        }
        if self.feedback_center.open {
            overlays.push(self.render_feedback_overlay(palette, cx));
        }
        if let Some(ov) = self.render_update_hover_popover(palette, cx) {
            overlays.push(ov);
        }
        if let Some(ov) = self.render_update_dialog_overlay(palette, cx) {
            overlays.push(ov);
        }
        if let Some(ov) = self.render_post_update_notes_overlay(palette, cx) {
            overlays.push(ov);
        }
        if let Some(ov) = self.render_force_update_overlay(palette, cx) {
            overlays.push(ov);
        }
        if self.relay_v2.has_blocking_overlay() {
            overlays.push(self.render_relay_pairing_dialog(palette, cx));
        }
        overlays
    }

    fn render_deletion_panel(
        &self,
        palette: theme::Palette,
        delete_title: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let delete_title = delete_title.to_owned();
        let deletion_panel: Option<AnyElement> = if self.deletion_loading
            || self.deletion_preview.is_some()
            || self.deletion_error.is_some()
        {
            let mut rows: Vec<AnyElement> = Vec::new();
            if self.deletion_loading {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child(self.tr("modal.deletion.loading"))
                        .into_any_element(),
                );
            }
            if let Some(error) = self.deletion_error.clone() {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.deletion_preview.clone() {
                let title = if preview.session_id.is_empty() {
                    delete_title.clone()
                } else {
                    preview.session_id.clone()
                };
                rows.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(self.trf("modal.deletion.heading", &[("title", &title)]))
                        .into_any_element(),
                );
                if let Some(label) = preview.blocked_label() {
                    rows.push(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(self.trf("modal.deletion.blocked", &[("label", label)]))
                            .into_any_element(),
                    );
                }
                if preview.incomplete {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.deletion.incomplete"))
                            .into_any_element(),
                    );
                }
                if preview.completed {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.deletion.completed"))
                            .into_any_element(),
                    );
                }
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child(self.trf(
                            "modal.deletion.summary",
                            &[
                                ("sessions", &preview.session_ids.len().to_string()),
                                ("forks", &preview.forks.len().to_string()),
                                ("files", &preview.deleted_files.to_string()),
                                ("retained", &preview.retained_artifacts.len().to_string()),
                            ],
                        ))
                        .into_any_element(),
                );
                for fork in preview.forks.iter().take(5) {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.trf(
                                "modal.deletion.fork_row",
                                &[("title", &fork.title), ("id", &fork.session_id)],
                            ))
                            .into_any_element(),
                    );
                }
                for retained in preview.retained_artifacts.iter().take(5) {
                    let referrers: Vec<String> = retained
                        .referrers
                        .iter()
                        .map(|referrer| referrer.title.clone())
                        .collect();
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.trf(
                                "modal.deletion.retained_row",
                                &[
                                    (
                                        "name",
                                        if retained.file_name.is_empty() {
                                            &retained.artifact_id
                                        } else {
                                            &retained.file_name
                                        },
                                    ),
                                    (
                                        "referrers",
                                        &if referrers.is_empty() {
                                            self.tr("modal.common.none").to_owned()
                                        } else {
                                            referrers.join(", ")
                                        },
                                    ),
                                ],
                            ))
                            .into_any_element(),
                    );
                }
                let busy = self.deletion_busy;
                let can_execute = preview.can_execute() && !busy;
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("deletion-cancel")
                                .secondary()
                                .compact()
                                .label(self.tr("common.cancel"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_deletion_state();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("deletion-refresh")
                                .ghost()
                                .compact()
                                .label(self.tr("modal.deletion.recheck"))
                                .disabled(busy || self.deletion_loading)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_session_deletion(cx);
                                })),
                        )
                        .child(
                            Button::new("deletion-execute")
                                .secondary()
                                .compact()
                                .label(if busy {
                                    self.tr("topbar.menu.deleting")
                                } else {
                                    self.tr("modal.deletion.confirm")
                                })
                                .disabled(!can_execute)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.execute_permanent_deletion(cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_5()
                    .py_3()
                    .bg(rgb(palette.error_bg))
                    .border_b_1()
                    .border_color(rgb(palette.border))
                    .children(rows)
                    .into_any_element(),
            )
        } else {
            None
        };
        deletion_panel
    }

    fn render_resources_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let resources_panel: Option<AnyElement> = if self.resource_panel_open {
            let loading = self.resource_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.resource_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.resources.mcp_heading",
                        &[("count", &self.resources.mcp_servers.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if self.resources.mcp_servers.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.resources.mcp_empty"))
                        .into_any_element(),
                );
            }
            for server in &self.resources.mcp_servers {
                let status_color = match server.status.as_str() {
                    "connected" => palette.success,
                    "failed" | "needs_auth" | "needsAuth" => palette.error,
                    _ => palette.ink_subtle,
                };
                let transport = if server.transport.is_empty() {
                    self.tr("modal.resources.unknown_transport")
                } else {
                    server.transport.as_str()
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
                            .items_center()
                            .child(div().font_bold().child(server.name.clone()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(status_color))
                                    .child(server.status_label().to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.trf(
                                "modal.resources.mcp_tools",
                                &[
                                    ("transport", transport),
                                    ("count", &server.tool_count.to_string()),
                                ],
                            )),
                    );
                if let Some(error) = &server.error {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error.clone()),
                    );
                }
                if let Some(kind) = &server.failure_kind {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.trf("modal.resources.failure_kind", &[("kind", kind)])),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.resources.plugins_heading",
                        &[
                            (
                                "enabled",
                                &self.resources.enabled_plugin_count().to_string(),
                            ),
                            ("total", &self.resources.plugins.len().to_string()),
                        ],
                    ))
                    .into_any_element(),
            );
            if self.resources.plugins.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.resources.plugins_empty"))
                        .into_any_element(),
                );
            }
            for plugin in &self.resources.plugins {
                let mut meta = vec![plugin.plugin_id.clone()];
                if !plugin.category.is_empty() {
                    meta.push(plugin.category.clone());
                }
                meta.push(self.trf(
                    "modal.resources.skill_count",
                    &[("count", &plugin.skill_names.len().to_string())],
                ));
                meta.push(format!("MCP {}", plugin.mcp_servers.len()));
                meta.push(self.trf(
                    "modal.resources.subagent_count",
                    &[("count", &plugin.subagent_names.len().to_string())],
                ));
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
                            .items_center()
                            .child(div().font_bold().child(plugin.title().to_owned()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(if plugin.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if plugin.enabled {
                                        self.tr("modal.common.enabled")
                                    } else {
                                        self.tr("modal.common.disabled")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !plugin.description.is_empty() {
                    row = row.child(
                        div()
                            .text_size(ui_px(12.))
                            .child(plugin.description.clone()),
                    );
                }
                if plugin.conflicting {
                    row = row.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(self.tr("modal.resources.plugin_conflict")),
                    );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.resources.skills_heading",
                        &[
                            ("enabled", &self.resources.enabled_skill_count().to_string()),
                            ("total", &self.resources.skills.len().to_string()),
                        ],
                    ))
                    .into_any_element(),
            );
            if self.resources.skills.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.resources.skills_empty"))
                        .into_any_element(),
                );
            }
            for skill in &self.resources.skills {
                let mut meta = vec![skill.scope_label().to_owned()];
                if let Some(plugin) = &skill.plugin_name {
                    meta.push(self.trf("modal.resources.from_plugin", &[("plugin", plugin)]));
                }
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
                            .items_center()
                            .child(div().font_bold().child(skill.name.clone()))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(if skill.enabled {
                                        palette.success
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if skill.enabled {
                                        self.tr("modal.common.enabled")
                                    } else {
                                        self.tr("modal.common.disabled")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    );
                if !skill.description.is_empty() {
                    row = row.child(div().text_size(ui_px(12.)).child(skill.description.clone()));
                }
                sections.push(row.into_any_element());
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("modal.resources.title")))
                            .child(div().flex_1())
                            .child(
                                Button::new("resource-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading {
                                        self.tr("modal.common.reading_short")
                                    } else {
                                        self.tr("modal.resources.refresh_status")
                                    })
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-connect-mcp")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("modal.resources.connect_mcp"))
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_resources(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("resource-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resource_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("resource-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        resources_panel
    }

    fn render_usage_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let usage_panel: Option<AnyElement> = if self.usage_panel_open {
            let loading = self.usage_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.usage_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.usage.loading"))
                        .into_any_element(),
                );
            }
            if let Some(view) = &self.usage_view {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(view.heading.clone())
                        .into_any_element(),
                );
                let metrics: Vec<AnyElement> = view
                    .metrics
                    .iter()
                    .map(|(label, value)| {
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(
                                div()
                                    .w(px(150.))
                                    .flex_shrink_0()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label.clone()),
                            )
                            .child(div().text_size(ui_px(12.)).child(value.clone()))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(metrics)
                        .into_any_element(),
                );
                if !view.models.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.tr("modal.usage.models"))
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .models
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
                if !view.tools.is_empty() {
                    sections.push(
                        div()
                            .pt_1()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.tr("modal.usage.tools"))
                            .into_any_element(),
                    );
                    let rows: Vec<AnyElement> = view
                        .tools
                        .iter()
                        .map(|(name, detail)| {
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.clone()),
                                )
                                .into_any_element()
                        })
                        .collect();
                    sections.push(v_flex().gap_1().children(rows).into_any_element());
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("topbar.usage")))
                            .child(div().flex_1())
                            .child(
                                Button::new("usage-cycle-range")
                                    .secondary()
                                    .compact()
                                    .label(self.trf(
                                        "modal.common.scope_label",
                                        &[("scope", self.usage_range.label())],
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_usage_range(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-refresh")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("modal.common.refresh"))
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_usage(cx);
                                    })),
                            )
                            .child(
                                Button::new("usage-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.usage_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("usage-panel-scroll")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        usage_panel
    }

    fn render_provider_panel(
        &self,
        palette: theme::Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let provider_panel: Option<AnyElement> = if self.provider_panel_open {
            let loading = self.provider_loading;
            let mutating = self.provider_mutating;
            let busy = loading || mutating;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.provider_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.provider_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.provider.configured_heading",
                        &[("count", &self.providers.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.provider.loading"))
                        .into_any_element(),
                );
            }
            if self.providers.is_empty() && !loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.provider.empty"))
                        .into_any_element(),
                );
            }
            for provider in &self.providers {
                let use_id = provider.id.clone();
                let key_id = provider.id.clone();
                let remove_id = provider.id.clone();
                let test_id = provider.id.clone();
                let test_model = provider.models.first().cloned();
                let can_test = test_model.is_some();
                let testing = self.provider_testing.as_deref() == Some(provider.id.as_str());
                let confirming =
                    self.provider_confirm_remove.as_deref() == Some(provider.id.as_str());
                let title = if provider.name.is_empty() {
                    provider.id.clone()
                } else {
                    provider.name.clone()
                };
                let meta = format!(
                    "{} · {} · {}",
                    if provider.enabled {
                        self.tr("modal.common.enabled")
                    } else {
                        self.tr("modal.common.disabled")
                    },
                    provider.key_label(),
                    provider.protocol_label()
                );
                let models_preview = if provider.models.is_empty() {
                    self.tr("modal.provider.no_models").to_owned()
                } else {
                    let joined = provider
                        .models
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    if provider.models.len() > 3 {
                        self.trf(
                            "modal.provider.more_models",
                            &[
                                ("joined", &joined),
                                ("count", &provider.models.len().to_string()),
                            ],
                        )
                    } else {
                        joined
                    }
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
                                    .child(div().font_bold().child(title))
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(format!(
                                                "{} · {}",
                                                provider.id, provider.base_url
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(meta),
                                    )
                                    .when(provider.personal && !provider.account, |this| {
                                        this.child(
                                            Button::new(format!("provider-use-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(self.tr("modal.provider.set_default"))
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_default_provider(use_id.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-test-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if testing {
                                                    self.tr("modal.provider.testing")
                                                } else {
                                                    self.tr("modal.provider.test")
                                                })
                                                .tooltip(self.tr("modal.provider.test_tooltip"))
                                                .disabled(busy || testing || !can_test)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(model_id) = test_model.clone() {
                                                        this.test_provider_connectivity(
                                                            test_id.clone(),
                                                            model_id,
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("provider-key-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(self.tr("modal.provider.update_key"))
                                                .disabled(busy)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.update_provider_key(
                                                            key_id.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(format!("provider-remove-{}", provider.id))
                                                .ghost()
                                                .compact()
                                                .label(if confirming {
                                                    self.tr("modal.common.confirm_delete")
                                                } else {
                                                    self.tr("topbar.menu.delete")
                                                })
                                                .disabled(busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.request_remove_provider(
                                                        remove_id.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(models_preview),
                    );
                if let Some(template) = &provider.template {
                    row =
                        row.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.trf(
                                    "modal.provider.template_label",
                                    &[("template", template)],
                                )),
                        );
                }
                sections.push(row.into_any_element());
            }
            sections.push(
                div()
                    .pt_1()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("modal.provider.api_key_note"))
                    .into_any_element(),
            );
            sections.push(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py_1()
                    .child(
                        Input::new(&self.provider_key_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(34.)),
                    )
                    .into_any_element(),
            );
            let selected_template = self.provider_template_selected.as_deref().and_then(|id| {
                self.provider_templates
                    .iter()
                    .find(|template| template.id == id)
            });
            if let Some(template) = selected_template {
                let mut info = self.trf(
                    "modal.provider.template_meta",
                    &[
                        ("id", &template.id),
                        ("protocol", template.protocol_label()),
                        ("count", &template.models.len().to_string()),
                    ],
                );
                if let Some(url) = &template.api_key_url {
                    info.push_str(&self.trf("modal.provider.key_page", &[("url", url)]));
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(div().font_bold().child(self.trf(
                                    "modal.provider.selected_template",
                                    &[("name", &template.name)],
                                )))
                                .child(
                                    Button::new("provider-add-template")
                                        .primary()
                                        .compact()
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .label(if mutating {
                                            self.tr("modal.common.processing")
                                        } else {
                                            self.tr("modal.provider.add_template")
                                        })
                                        .disabled(busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_selected_provider(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink))
                                .child(info),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink))
                                .child(self.trf(
                                    "modal.provider.default_url",
                                    &[("url", &template.base_url)],
                                )),
                        )
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .pt_1()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.provider.templates_heading",
                        &[("count", &self.provider_templates.len().to_string())],
                    ))
                    .into_any_element(),
            );
            for template in &self.provider_templates {
                let select_id = template.id.clone();
                let selected_here =
                    self.provider_template_selected.as_deref() == Some(template.id.as_str());
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            v_flex()
                                .gap_0()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .child(format!("{} · {}", template.name, template.id)),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(self.trf(
                                            "modal.provider.template_models",
                                            &[
                                                ("id", template.protocol_label()),
                                                ("count", &template.models.len().to_string()),
                                            ],
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("provider-template-{}", template.id))
                                .ghost()
                                .compact()
                                .label(if selected_here {
                                    self.tr("modal.common.selected")
                                } else {
                                    self.tr("modal.common.select")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_provider_template(select_id.clone(), cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child("Provider"))
                            .child(div().flex_1())
                            .child(
                                Button::new("provider-refresh")
                                    .secondary()
                                    .compact()
                                    .label(if loading {
                                        self.tr("modal.common.reading_short")
                                    } else {
                                        self.tr("modal.common.refresh")
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_providers(cx);
                                    })),
                            )
                            .child(
                                Button::new("provider-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.provider_panel_open = false;
                                        this.provider_confirm_remove = None;
                                        this.provider_key_input.update(cx, |state, cx| {
                                            state.set_value("", window, cx);
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("provider-panel-scroll")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        provider_panel
    }

    fn render_context_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let usage_label = self.conversation_state.context_usage_label();
        let context_breakdown = self.conversation_state.context_breakdown();
        let context_cache_hit_rate = self.conversation_state.context_cache_hit_rate();
        let context_panel: Option<AnyElement> = if self.context_panel_open {
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(label) = &usage_label {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(label.clone())
                        .into_any_element(),
                );
            } else {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.context.empty"))
                        .into_any_element(),
                );
            }
            for item in &context_breakdown {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .child(item.source_label().to_owned()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(item.percent)),
                        )
                        .into_any_element(),
                );
            }
            if let Some(rate) = context_cache_hit_rate {
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .child(self.tr("modal.context.cache_hit_rate")),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_rate(rate)),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("modal.context.title")))
                            .child(div().flex_1())
                            .child(
                                Button::new("context-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.context_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_1().children(rows))
                    .into_any_element(),
            )
        } else {
            None
        };
        context_panel
    }

    fn render_account_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let account_panel: Option<AnyElement> = if self.account_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.login_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.login_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(outcome) = &self.account_outcome {
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(13.))
                                .child(outcome.user_label.clone()),
                        )
                        .when_some(outcome.email.clone(), |this, email| {
                            this.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(email),
                            )
                        })
                        .into_any_element(),
                );
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .child(outcome.membership_label())
                        .into_any_element(),
                );
                if let Some(expiry) = outcome.expiry_label() {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(expiry)
                            .into_any_element(),
                    );
                }
                for warning in &outcome.warnings {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(self.trf("modal.common.notice_prefix", &[("warning", warning)]))
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(rows)
                        .into_any_element(),
                );
            } else if self.account_credentials_present {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.account.credentials_found"))
                        .into_any_element(),
                );
            } else {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.account.not_signed_in"))
                        .into_any_element(),
                );
            }
            if self.login_pending {
                if let Some((url, code)) = &self.login_code {
                    let url_for_open = url.clone();
                    let url_for_copy = url.clone();
                    let code_for_copy = code.clone();
                    let mut rows: Vec<AnyElement> = Vec::new();
                    rows.push(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.tr("modal.account.device_login"))
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.account.device_instructions"))
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .bg(rgb(palette.sidebar))
                                    .font_bold()
                                    .child(code.clone()),
                            )
                            .child(
                                Button::new("login-copy-code")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.account.copy_code"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_for_copy.clone(),
                                        ));
                                        this.login_notice =
                                            Some(this.tr("modal.account.copied_code").to_owned());
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    );
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(url.clone())
                            .into_any_element(),
                    );
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("login-open-browser")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("modal.account.open_browser"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Err(error) = account::open_url(&url_for_open) {
                                            this.login_error = Some(error);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("login-copy-url")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.account.copy_link"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            url_for_copy.clone(),
                                        ));
                                        this.login_notice =
                                            Some(this.tr("modal.account.copied_link").to_owned());
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("login-cancel")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.account.cancel_login"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.account.requesting_code")),
                            )
                            .child(
                                Button::new("login-cancel-pending")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.account.cancel_login"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_nibi_login(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            } else {
                let signed_in = self.account_outcome.is_some();
                let credentials_present = self.account_credentials_present;
                let logging_out = self.logging_out;
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("login-start")
                                .secondary()
                                .compact()
                                .label(if signed_in {
                                    self.tr("modal.account.relogin")
                                } else {
                                    self.tr("modal.account.sign_in")
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_nibi_login(cx);
                                })),
                        )
                        .when(signed_in || credentials_present, |this| {
                            this.child(
                                Button::new("logout-nibi")
                                    .ghost()
                                    .compact()
                                    .label(if logging_out {
                                        self.tr("modal.account.signing_out")
                                    } else {
                                        self.tr("modal.account.sign_out")
                                    })
                                    .disabled(logging_out)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.logout_nibi(cx);
                                    })),
                            )
                        })
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("modal.account.title")))
                            .child(div().flex_1())
                            .child(
                                Button::new("account-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.account_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(v_flex().gap_2().children(sections))
                    .into_any_element(),
            )
        } else {
            None
        };
        account_panel
    }

    fn render_subagent_panel(
        &self,
        palette: theme::Palette,
        _draft_mode: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let subagent_panel: Option<AnyElement> =
            if self.subagent_panel_open {
                let loading = self.subagent_loading;
                let loading_more = self.subagent_loading_more;
                let now = now_millis();
                let directory = self.subagent_directory.clone();
                let mut sections: Vec<AnyElement> = Vec::new();
                if self.subagent_return_session.is_some() {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("subagent-return")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("modal.subagents.return_prev"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.return_from_subagent(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.subagents.viewing_subagent")),
                            )
                            .into_any_element(),
                    );
                }
                if let Some(error) = self.subagent_error.clone() {
                    sections.push(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if self.draft_mode || self.selected_session.is_none() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.subagents.open_session_first"))
                            .into_any_element(),
                    );
                } else if loading
                    && directory.running.is_empty()
                    && directory.ended.is_empty()
                    && directory.ended_total == 0
                {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.subagents.loading"))
                            .into_any_element(),
                    );
                } else if directory.running.is_empty()
                    && directory.ended.is_empty()
                    && directory.ended_total == 0
                {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.subagents.empty"))
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.trf(
                                "modal.subagents.running_heading",
                                &[("count", &directory.running.len().to_string())],
                            ))
                            .into_any_element(),
                    );
                    if directory.running.is_empty() {
                        sections.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("modal.subagents.running_empty"))
                                .into_any_element(),
                        );
                    } else {
                        for entry in &directory.running {
                            let title = entry.display_title().to_owned();
                            let kind = match (
                                entry.subagent_type.trim().is_empty(),
                                entry.agent_id.trim().is_empty(),
                            ) {
                                (false, false) => {
                                    format!("{} · {}", entry.subagent_type, entry.agent_id)
                                }
                                (false, true) => entry.subagent_type.clone(),
                                (true, false) => entry.agent_id.clone(),
                                (true, true) => String::new(),
                            };
                            let status_color = match entry.status.as_str() {
                                "running" | "waiting" => palette.brand,
                                "failed" => palette.error,
                                "success" => palette.success,
                                _ => palette.ink_subtle,
                            };
                            let child_id = entry.child_session_id.clone();
                            let mut rows: Vec<AnyElement> =
                                vec![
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
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(status_color))
                                                .child(entry.status_label().to_owned()),
                                        )
                                        .child(
                                            Button::new(format!(
                                                "subagent-open-{}",
                                                entry.child_session_id
                                            ))
                                            .ghost()
                                            .compact()
                                            .label(self.tr("modal.common.open"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_subagent_session(child_id.clone(), cx);
                                            })),
                                        )
                                        .into_any_element(),
                                ];
                            let mut meta: Vec<String> = Vec::new();
                            if !kind.is_empty() {
                                meta.push(kind);
                            }
                            if entry.started_at > 0 {
                                meta.push(self.trf(
                                    "modal.subagents.started_at",
                                    &[("time", &format_relative_time(entry.started_at, now))],
                                ));
                            }
                            if !meta.is_empty() {
                                rows.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(meta.join(" · "))
                                        .into_any_element(),
                                );
                            }
                            if let Some(summary) = &entry.summary {
                                rows.push(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(summary.clone())
                                        .into_any_element(),
                                );
                            }
                            sections.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .children(rows)
                                    .into_any_element(),
                            );
                        }
                    }
                    sections.push(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(
                                self.trf(
                                    "modal.subagents.finished_heading",
                                    &[
                                        ("shown", &directory.ended.len().to_string()),
                                        (
                                            "total",
                                            &directory
                                                .ended_total
                                                .max(directory.ended.len() as u64)
                                                .to_string(),
                                        ),
                                    ],
                                ),
                            )
                            .into_any_element(),
                    );
                    if directory.ended.is_empty() {
                        sections.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("modal.subagents.finished_empty"))
                                .into_any_element(),
                        );
                    } else {
                        for entry in &directory.ended {
                            let title = entry.display_title().to_owned();
                            let kind = match (
                                entry.subagent_type.trim().is_empty(),
                                entry.agent_id.trim().is_empty(),
                            ) {
                                (false, false) => {
                                    format!("{} · {}", entry.subagent_type, entry.agent_id)
                                }
                                (false, true) => entry.subagent_type.clone(),
                                (true, false) => entry.agent_id.clone(),
                                (true, true) => String::new(),
                            };
                            let status_color = match entry.status.as_str() {
                                "success" => palette.success,
                                "failed" => palette.error,
                                "cancelled" => palette.ink_subtle,
                                _ => palette.brand,
                            };
                            let child_id = entry.child_session_id.clone();
                            let mut rows: Vec<AnyElement> =
                                vec![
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
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(status_color))
                                                .child(entry.status_label().to_owned()),
                                        )
                                        .child(
                                            Button::new(format!(
                                                "subagent-open-{}",
                                                entry.child_session_id
                                            ))
                                            .ghost()
                                            .compact()
                                            .label(self.tr("modal.common.open"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_subagent_session(child_id.clone(), cx);
                                            })),
                                        )
                                        .into_any_element(),
                                ];
                            let mut meta: Vec<String> = Vec::new();
                            if !kind.is_empty() {
                                meta.push(kind);
                            }
                            if let Some(ended_at) = entry.ended_at {
                                meta.push(self.trf(
                                    "modal.subagents.ended_at",
                                    &[("time", &format_relative_time(ended_at, now))],
                                ));
                            }
                            if !meta.is_empty() {
                                rows.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(meta.join(" · "))
                                        .into_any_element(),
                                );
                            }
                            if let Some(summary) = &entry.summary {
                                rows.push(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(summary.clone())
                                        .into_any_element(),
                                );
                            }
                            sections.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .children(rows)
                                    .into_any_element(),
                            );
                        }
                    }
                    if directory.next_cursor.is_some() {
                        sections.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("subagent-load-more")
                                        .secondary()
                                        .compact()
                                        .label(if loading_more {
                                            self.tr("modal.common.loading")
                                        } else {
                                            self.tr("modal.subagents.load_more")
                                        })
                                        .disabled(loading || loading_more)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.load_more_subagents(cx);
                                        })),
                                )
                                .into_any_element(),
                        );
                    }
                }
                Some(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(div().font_bold().child(self.tr("modal.subagents.title")))
                                .child(div().flex_1())
                                .child(
                                    Button::new("subagent-refresh")
                                        .secondary()
                                        .compact()
                                        .label(self.tr("modal.common.refresh"))
                                        .disabled(loading)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_subagents(cx);
                                        })),
                                )
                                .child(
                                    Button::new("subagent-close")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("common.close"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.subagent_panel_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("subagent-panel-scroll")
                                .max_h(px(320.))
                                .overflow_y_scroll()
                                .child(v_flex().gap_2().children(sections)),
                        )
                        .into_any_element(),
                )
            } else {
                None
            };
        subagent_panel
    }

    fn render_attachment_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let attachment_panel: Option<AnyElement> = if self.attachment_panel_open {
            let attachments = self.conversation_state.user_attachments();
            let selected = self.attachment_selected;
            let mut rows: Vec<AnyElement> = Vec::new();
            if attachments.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.attachments.empty"))
                        .into_any_element(),
                );
            } else {
                for attachment in &attachments {
                    let key = attachment.key();
                    let is_selected = selected == Some(key);
                    rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(if is_selected {
                                palette.primary
                            } else {
                                palette.border
                            }))
                            .when(is_selected, |this| this.bg(rgb(palette.accent)))
                            .child(
                                Icon::new(IconName::FileText)
                                    .size_4()
                                    .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(ui_px(12.))
                                            .font_bold()
                                            .child(attachment.file_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(attachment.meta_label()),
                                    ),
                            )
                            .child(
                                Button::new(format!(
                                    "attachment-select-{}-{}",
                                    attachment.row_id, attachment.index
                                ))
                                .ghost()
                                .compact()
                                .label(if is_selected {
                                    self.tr("modal.common.selected")
                                } else {
                                    self.tr("modal.attachments.preview")
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.select_attachment(key, cx);
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                }
            }
            let mut preview_sections: Vec<AnyElement> = Vec::new();
            if self.attachment_loading {
                preview_sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.attachments.loading"))
                        .into_any_element(),
                );
            }
            if let Some(error) = self.attachment_error.clone() {
                preview_sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(preview) = self.attachment_preview.clone() {
                if let Some(caption) = preview.caption() {
                    preview_sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                if let Some(body) = render_attachment_preview_body(
                    &preview,
                    "attachment-text-preview",
                    260.,
                    &palette,
                ) {
                    preview_sections.push(body);
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.trf(
                                "modal.attachments.heading",
                                &[("count", &attachments.len().to_string())],
                            )))
                            .child(div().flex_1())
                            .child(
                                Button::new("attachment-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.attachment_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("attachment-panel-scroll")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(!preview_sections.is_empty(), |this| {
                        this.child(
                            v_flex()
                                .gap_2()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .children(preview_sections),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        attachment_panel
    }

    fn render_debug_panel(
        &self,
        palette: theme::Palette,
        _draft_mode: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let debug_panel: Option<AnyElement> = if self.debug_panel_open {
            let snapshot = &self.debug_snapshot;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.debug_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.debug_loading
                && snapshot.rounds.is_empty()
                && snapshot.network_entries.is_empty()
                && self.debug_error.is_none()
            {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.loading"))
                        .into_any_element(),
                );
            }
            let cache = snapshot.cache.as_ref();
            let metrics = [
                (
                    self.tr("modal.debug.request_rounds"),
                    cache
                        .map(|cache| cache.request_count.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    self.tr("modal.debug.avg_cache_hit"),
                    cache
                        .and_then(|cache| cache.hit_rate)
                        .map(format_rate)
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    self.tr("modal.debug.input_tokens"),
                    cache
                        .map(|cache| compact_tokens(cache.total_input_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
                (
                    self.tr("modal.debug.cache_read_tokens"),
                    cache
                        .map(|cache| compact_tokens(cache.total_cache_read_tokens))
                        .unwrap_or_else(|| "-".to_owned()),
                ),
            ];
            sections.push(
                h_flex()
                    .gap_4()
                    .children(metrics.into_iter().map(|(label, value)| {
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(label),
                            )
                            .child(div().text_size(ui_px(12.)).font_bold().child(value))
                            .into_any_element()
                    }))
                    .into_any_element(),
            );
            let lifecycle_label = self
                .session_lifecycle
                .as_ref()
                .map(LifecycleSnapshot::label)
                .unwrap_or_else(|| self.tr("modal.debug.lifecycle_none").to_owned());
            sections.push(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.tr("modal.debug.lifecycle_heading")),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(lifecycle_label),
                            )
                            .child(
                                Button::new("session-lifecycle-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.session_lifecycle_loading {
                                        self.tr("modal.common.reading_short")
                                    } else {
                                        self.tr("modal.common.refresh")
                                    })
                                    .disabled(self.session_lifecycle_loading || self.draft_mode)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_session_lifecycle(cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.debug.telemetry_heading",
                        &[("count", &self.telemetry_notices.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if self.telemetry_notices.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.telemetry_empty"))
                        .into_any_element(),
                );
            } else {
                let notice_rows: Vec<AnyElement> = self
                    .telemetry_notices
                    .iter()
                    .rev()
                    .take(8)
                    .map(|notice| {
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{} · {} · {}",
                                notice.badge(),
                                notice.summary,
                                format_relative_time(notice.received_at, now)
                            ))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(notice_rows)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.debug.rounds_heading",
                        &[("count", &snapshot.rounds.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if snapshot.rounds.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.rounds_empty"))
                        .into_any_element(),
                );
            } else {
                let round_rows: Vec<AnyElement> = snapshot
                    .rounds
                    .iter()
                    .rev()
                    .map(|round| {
                        let usage = &round.usage;
                        let mut parts = vec![
                            self.trf(
                                "modal.debug.tok_in",
                                &[(
                                    "val",
                                    &usage
                                        .input_tokens
                                        .map(compact_tokens)
                                        .unwrap_or_else(|| "-".to_owned()),
                                )],
                            ),
                            self.trf(
                                "modal.debug.tok_out",
                                &[(
                                    "val",
                                    &usage
                                        .output_tokens
                                        .map(compact_tokens)
                                        .unwrap_or_else(|| "-".to_owned()),
                                )],
                            ),
                            self.trf(
                                "modal.debug.tok_total",
                                &[(
                                    "val",
                                    &usage
                                        .total_tokens
                                        .map(compact_tokens)
                                        .unwrap_or_else(|| "-".to_owned()),
                                )],
                            ),
                        ];
                        if let Some(reasoning) = usage.reasoning_tokens {
                            parts.push(self.trf(
                                "modal.debug.tok_reasoning",
                                &[("val", &compact_tokens(reasoning))],
                            ));
                        }
                        if let Some(cached) = usage.cached_input_tokens {
                            parts.push(self.trf(
                                "modal.debug.tok_cache_read",
                                &[("val", &compact_tokens(cached))],
                            ));
                        }
                        if let Some(write) = usage.cached_write_input_tokens {
                            parts.push(self.trf(
                                "modal.debug.tok_cache_write",
                                &[("val", &compact_tokens(write))],
                            ));
                        }
                        if let Some(rate) = round.hit_rate {
                            parts.push(
                                self.trf("modal.debug.tok_hit", &[("val", &format_rate(rate))]),
                            );
                        }
                        if let Some(tps) = round.tokens_per_second {
                            parts.push(format!("{tps:.1} t/s"));
                        }
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("#{}  {}", round.request_index, parts.join(" · ")))
                            .into_any_element()
                    })
                    .collect();
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .children(round_rows)
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.debug.network_heading",
                        &[("count", &snapshot.network_entries.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if snapshot.network_entries.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.network_empty"))
                        .into_any_element(),
                );
            } else {
                let cards: Vec<AnyElement> = snapshot
                    .network_entries
                    .iter()
                    .rev()
                    .map(|entry| {
                        let mut detail = Vec::new();
                        if let Some(model) = &entry.model_id {
                            detail.push(self.trf("modal.debug.net_model", &[("model", model)]));
                        }
                        if let Some(provider) = entry.provider() {
                            detail.push(format!("Provider {provider}"));
                        }
                        if let Some(transport) = &entry.transport {
                            detail.push(
                                self.trf("modal.debug.net_transport", &[("transport", transport)]),
                            );
                        }
                        if let Some(attempt) = entry.attempt_label() {
                            detail.push(
                                self.trf("modal.debug.net_attempt", &[("attempt", &attempt)]),
                            );
                        }
                        if let Some(code) = entry.status_code {
                            detail.push(format!("HTTP {code}"));
                        }
                        if let Some(duration) = entry.duration_ms() {
                            detail.push(self.trf(
                                "modal.debug.net_duration",
                                &[("val", &format_duration_ms(duration))],
                            ));
                        }
                        if let Some(delay) = entry.delay_ms {
                            detail.push(self.trf(
                                "modal.debug.net_retry_delay",
                                &[("val", &format_duration_ms(delay))],
                            ));
                        }
                        if let Some(timeout) = entry.timeout_ms {
                            detail.push(self.trf(
                                "modal.debug.net_timeout",
                                &[("val", &format_duration_ms(timeout))],
                            ));
                        }
                        if let Some(retryable) = entry.retryable {
                            detail.push(self.trf(
                                "modal.debug.net_retryable",
                                &[(
                                    "val",
                                    if retryable {
                                        self.tr("modal.common.yes")
                                    } else {
                                        self.tr("modal.common.no")
                                    },
                                )],
                            ));
                        }
                        if let Some(source) = &entry.query_source {
                            detail.push(self.trf("modal.debug.net_source", &[("source", source)]));
                        }
                        let mut lines: Vec<AnyElement> = vec![
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(entry.status_label().to_owned()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(entry.identity().to_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format_relative_time(entry.recorded_at, now)),
                                )
                                .into_any_element(),
                        ];
                        if !detail.is_empty() {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(detail.join(" · "))
                                    .into_any_element(),
                            );
                        }
                        if let Some(reason) = &entry.reason {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(
                                        self.trf("modal.debug.net_reason", &[("reason", reason)]),
                                    )
                                    .into_any_element(),
                            );
                        }
                        if let Some(message) = &entry.message {
                            lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .child(message.clone())
                                    .into_any_element(),
                            );
                        }
                        let mut header_lines: Vec<String> = Vec::new();
                        for (key, value) in &entry.request_headers {
                            header_lines.push(
                                self.trf(
                                    "modal.debug.req_header",
                                    &[("key", key), ("value", value)],
                                ),
                            );
                        }
                        for (key, value) in &entry.response_headers {
                            header_lines.push(
                                self.trf(
                                    "modal.debug.resp_header",
                                    &[("key", key), ("value", value)],
                                ),
                            );
                        }
                        if header_lines.is_empty() {
                            lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.trf(
                                        "modal.debug.header_counts",
                                        &[
                                            ("req", &entry.request_header_count.to_string()),
                                            ("res", &entry.response_header_count.to_string()),
                                        ],
                                    ))
                                    .into_any_element(),
                            );
                        } else {
                            for line in header_lines {
                                lines.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(line)
                                        .into_any_element(),
                                );
                            }
                        }
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(lines)
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(cards).into_any_element());
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.debug.mcp_procs_heading",
                        &[("count", &self.debug_processes.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if self.debug_processes.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.mcp_procs_empty"))
                        .into_any_element(),
                );
            } else {
                let process_cards: Vec<AnyElement> = self
                    .debug_processes
                    .iter()
                    .map(|process| {
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .child(process.server_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(process.label()),
                            )
                            .into_any_element()
                    })
                    .collect();
                sections.push(v_flex().gap_2().children(process_cards).into_any_element());
            }
            let crash_dumps = crate::paths::ShellPaths::resolve()
                .map(|paths| {
                    let crash = crate::logging::resolve_crash_capture_paths(paths.config_dir());
                    crate::logging::list_archived_crash_dumps(&crash.archive_dir)
                })
                .unwrap_or_default();
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.debug.crash_dumps_heading",
                        &[("count", &crash_dumps.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if crash_dumps.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.debug.crash_dumps_empty"))
                        .into_any_element(),
                );
            } else {
                for (name, bytes) in crash_dumps {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{name} · {}",
                                crate::storage_catalog::format_storage_bytes(bytes)
                            ))
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("modal.debug.title")))
                            .child(div().flex_1())
                            .child(
                                Button::new("debug-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.debug_loading {
                                        self.tr("modal.common.refreshing")
                                    } else {
                                        self.tr("modal.common.refresh")
                                    })
                                    .disabled(self.debug_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_debug(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-model-trajectory")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.debug.trajectory"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_model_trajectory(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-resource-manager")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.debug.resource_manager"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_resource_manager(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-feedback")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.debug.feedback"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_feedback_center(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-export-logs")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.debug.export_logs"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_logs(cx);
                                    })),
                            )
                            .child(
                                Button::new("debug-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.debug_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("debug-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        debug_panel
    }

    fn render_storage_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let storage_panel: Option<AnyElement> = if self.storage_panel_open {
            let busy = self.storage_loading || self.storage_purging;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.storage_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.storage_loading && self.storage_measure.is_none() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.storage.measuring"))
                        .into_any_element(),
                );
            }
            if let Some(result) = self.storage_result.clone() {
                let mut detail_lines = vec![self.trf(
                    "modal.storage.result_summary",
                    &[
                        ("freed", &result.freed_label()),
                        ("sessions", &result.deleted.len().to_string()),
                        ("dirs", &result.memory.len().to_string()),
                    ],
                )];
                if !result.kept.is_empty() {
                    detail_lines.push(
                        self.trf(
                            "modal.storage.retained",
                            &[(
                                "items",
                                &result
                                    .kept
                                    .iter()
                                    .map(|entry| {
                                        format!("{} ({})", entry.session_id, entry.reason_label())
                                    })
                                    .collect::<Vec<_>>()
                                    .join("; "),
                            )],
                        ),
                    );
                }
                if !result.failed.is_empty() {
                    detail_lines.push(
                        self.trf(
                            "modal.storage.failed",
                            &[(
                                "items",
                                &result
                                    .failed
                                    .iter()
                                    .map(|entry| {
                                        format!("{} ({})", entry.target_label(), entry.code)
                                    })
                                    .collect::<Vec<_>>()
                                    .join("; "),
                            )],
                        ),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.accent))
                        .children(
                            detail_lines.into_iter().map(|line| {
                                div().text_size(ui_px(11.)).child(line).into_any_element()
                            }),
                        )
                        .into_any_element(),
                );
            }
            if let Some(measure) = self.storage_measure.as_ref() {
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(self.trf(
                            "modal.storage.sessions_heading",
                            &[("count", &measure.sessions.len().to_string())],
                        ))
                        .into_any_element(),
                );
                if measure.sessions.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.storage.sessions_empty"))
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for entry in &measure.sessions {
                        let session_id = entry.session_id.clone();
                        let toggle_id = session_id.clone();
                        let title = self
                            .sessions
                            .iter()
                            .find(|session| session.id == session_id)
                            .map(|session| session.title.clone())
                            .unwrap_or_else(|| session_id.clone());
                        let running = self
                            .sessions
                            .iter()
                            .any(|session| session.id == session_id && session.is_running());
                        let selected = self.storage_selected_sessions.contains(&session_id);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-session-{session_id}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(running || busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.storage_selected_sessions.contains(&toggle_id) {
                                                this.storage_selected_sessions.remove(&toggle_id);
                                            } else {
                                                this.storage_selected_sessions
                                                    .insert(toggle_id.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    session_id,
                                                    entry.size_label()
                                                )),
                                        ),
                                )
                                .when(running, |this| {
                                    this.child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(self.tr("modal.storage.running_locked")),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-sessions-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                sections.push(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(self.trf(
                            "modal.storage.memory_heading",
                            &[("count", &measure.memory.len().to_string())],
                        ))
                        .into_any_element(),
                );
                if measure.memory.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.storage.memory_empty"))
                            .into_any_element(),
                    );
                } else {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for (index, entry) in measure.memory.iter().enumerate() {
                        let path = entry.workspace_path.clone();
                        let toggle_path = path.clone();
                        let selected = self
                            .storage_selected_directories
                            .contains(&entry.workspace_path);
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected, |this| this.bg(rgb(palette.accent)))
                                .child(
                                    Button::new(format!("storage-dir-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "☑" } else { "☐" })
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this
                                                .storage_selected_directories
                                                .contains(&toggle_path)
                                            {
                                                this.storage_selected_directories
                                                    .remove(&toggle_path);
                                            } else {
                                                this.storage_selected_directories
                                                    .insert(toggle_path.clone());
                                            }
                                            this.storage_confirm = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(path),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(entry.size_label()),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        div()
                            .id("storage-directories-scroll")
                            .max_h(px(120.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows))
                            .into_any_element(),
                    );
                }
                let (_, _, selected_bytes) = self.storage_selection();
                let selected_count =
                    self.storage_selected_sessions.len() + self.storage_selected_directories.len();
                let has_selection = selected_count > 0;
                if self.storage_purging {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.storage.purging"))
                            .into_any_element(),
                    );
                } else if self.storage_confirm {
                    sections.push(
                        v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.error))
                            .bg(rgb(palette.error_bg))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.error))
                                    .child(self.trf(
                                        "modal.storage.confirm_prompt",
                                        &[
                                            ("count", &selected_count.to_string()),
                                            ("size", &format_attachment_bytes(selected_bytes)),
                                        ],
                                    )),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("storage-confirm-execute")
                                            .secondary()
                                            .compact()
                                            .label(self.tr("modal.storage.confirm_purge"))
                                            .disabled(busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.execute_storage_purge(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("storage-confirm-cancel")
                                            .ghost()
                                            .compact()
                                            .label(self.tr("common.cancel"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.storage_confirm = false;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .into_any_element(),
                    );
                } else {
                    sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("storage-purge-request")
                                    .secondary()
                                    .compact()
                                    .label(self.trf(
                                        "modal.storage.purge_selected",
                                        &[
                                            ("count", &selected_count.to_string()),
                                            ("size", &format_attachment_bytes(selected_bytes)),
                                        ],
                                    ))
                                    .disabled(busy || !has_selection)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.storage_selected_sessions.is_empty()
                                            && this.storage_selected_directories.is_empty()
                                        {
                                            return;
                                        }
                                        this.storage_confirm = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.storage.retention_note")),
                            )
                            .into_any_element(),
                    );
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .child(match self.storage_measure.as_ref() {
                                        Some(measure) => self.trf(
                                            "modal.storage.title_with_size",
                                            &[(
                                                "size",
                                                &format_attachment_bytes(measure.total_bytes()),
                                            )],
                                        ),
                                        None => self.tr("modal.storage.title").to_owned(),
                                    }),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("storage-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.storage_loading {
                                        self.tr("modal.storage.measure_busy")
                                    } else {
                                        self.tr("modal.storage.remeasure")
                                    })
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_storage(cx);
                                    })),
                            )
                            .child(
                                Button::new("storage-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .disabled(self.storage_purging)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.storage_panel_open = false;
                                        this.storage_confirm = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("storage-panel-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        storage_panel
    }

    fn render_plans_panel(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let plans_panel: Option<AnyElement> = if self.plans_panel_open {
            let plans = &self.plan_history;
            let selected = self
                .plan_history_selected
                .filter(|row_id| plans.entry(*row_id).is_some());
            let mut rows: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.plans_error.clone() {
                rows.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if plans.plans.is_empty() && self.plans_loading {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.plans.loading"))
                        .into_any_element(),
                );
            } else if plans.plans.is_empty() && self.plans_error.is_none() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("modal.plans.empty"))
                        .into_any_element(),
                );
            }
            for (index, entry) in plans.plans.iter().enumerate() {
                let row_id = entry.row_id;
                let is_selected = selected == Some(row_id);
                rows.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(if is_selected {
                            palette.primary
                        } else {
                            palette.border
                        }))
                        .when(is_selected, |this| this.bg(rgb(palette.accent)))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .font_bold()
                                        .child(entry.title()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(self.trf(
                                            "modal.plans.row_meta",
                                            &[
                                                ("index", &(index + 1).to_string()),
                                                ("status", entry.status_label()),
                                                ("lines", &entry.line_count().to_string()),
                                            ],
                                        )),
                                ),
                        )
                        .child(
                            Button::new(format!("plan-history-select-{row_id}"))
                                .ghost()
                                .compact()
                                .label(if is_selected {
                                    self.tr("modal.common.current")
                                } else {
                                    self.tr("modal.common.view")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_plan_history(row_id, cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.trf(
                                "modal.plans.heading",
                                &[("count", &plans.plans.len().to_string())],
                            )))
                            .child(div().flex_1())
                            .child(
                                Button::new("plans-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.plans_loading {
                                        self.tr("modal.common.refreshing")
                                    } else {
                                        self.tr("modal.common.refresh")
                                    })
                                    .disabled(self.plans_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_plans(cx);
                                    })),
                            )
                            .child(
                                Button::new("plans-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.plans_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("plans-panel-scroll")
                            .max_h(px(180.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(rows)),
                    )
                    .when(selected.is_some(), |this| {
                        this.child(
                            v_flex()
                                .gap_1()
                                .pt_1()
                                .border_t_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(self.tr("modal.plans.body")),
                                )
                                .child(
                                    div()
                                        .id("plan-history-preview")
                                        .max_h(px(280.))
                                        .overflow_y_scroll()
                                        .rounded(px(8.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_3()
                                        .child(TextView::new(&self.plan_detail).selectable(true)),
                                ),
                        )
                    })
                    .into_any_element(),
            )
        } else {
            None
        };
        plans_panel
    }

    fn render_workflow_panel(
        &self,
        palette: theme::Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let workflow_panel: Option<AnyElement> = if self.workflow_panel_open {
            let loading = self.workflow_loading;
            let now = now_millis();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.workflow_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.dir.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.trf("modal.workflows.dir", &[("dir", &self.workflow_list.dir)]))
                        .into_any_element(),
                );
            }
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(self.trf(
                        "modal.workflows.saved_heading",
                        &[("count", &self.workflow_list.workflows.len().to_string())],
                    ))
                    .into_any_element(),
            );
            if self.workflow_list.workflows.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            self.tr("modal.common.reading")
                        } else {
                            self.tr("modal.workflows.saved_empty")
                        })
                        .into_any_element(),
                );
            } else {
                for (index, item) in self.workflow_list.workflows.iter().enumerate() {
                    let name_for_detail = item.name.clone();
                    let detail_open = self.workflow_detail_name.as_deref()
                        == Some(item.name.as_str())
                        && self.workflow_detail_scope.as_deref()
                            == Some(self.workflow_scope.param());
                    let mut rows: Vec<AnyElement> = vec![
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(12.))
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(item.scope.clone()),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new(format!("workflow-detail-open-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if detail_open {
                                        self.tr("common.close")
                                    } else {
                                        self.tr("modal.workflows.details")
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_workflow_detail(name_for_detail.clone(), cx);
                                    })),
                            )
                            .into_any_element(),
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if item.description.is_empty() {
                                self.tr("modal.workflows.no_desc").to_owned()
                            } else {
                                item.description.clone()
                            })
                            .into_any_element(),
                    ];
                    if let Some(when) = &item.when_to_use {
                        rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.trf("modal.workflows.when", &[("when", when)]))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .children(rows)
                            .into_any_element(),
                    );
                }
            }
            if let Some(detail_name) = self.workflow_detail_name.clone() {
                let detail_scope = self
                    .workflow_detail_scope
                    .clone()
                    .unwrap_or_else(|| self.workflow_scope.param().to_owned());
                let detail_busy = self.workflow_detail_busy;
                let mut detail_children: Vec<AnyElement> = Vec::new();
                detail_children.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(detail_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail_scope.clone()),
                        )
                        .child(div().flex_1())
                        .when(
                            self.workflow_detail.is_some() && !self.workflow_meta_editing,
                            |this| {
                                this.child(
                                    Button::new("workflow-meta-edit")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("modal.common.edit"))
                                        .disabled(detail_busy || self.workflow_launching)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_workflow_meta(window, cx);
                                        })),
                                )
                            },
                        )
                        .child(
                            Button::new("workflow-detail-run")
                                .secondary()
                                .compact()
                                .label(self.tr("modal.workflows.run"))
                                .disabled(
                                    self.workflow_detail.is_none()
                                        || self.workflow_detail_loading
                                        || detail_busy
                                        || self.workflow_launching,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_workflow_launch(window, cx);
                                })),
                        )
                        .child(
                            Button::new("workflow-detail-close")
                                .ghost()
                                .compact()
                                .label(self.tr("common.close"))
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reset_workflow_detail();
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
                if let Some(error) = self.workflow_detail_error.clone() {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(notice) = self.workflow_detail_notice.clone() {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.success))
                            .child(notice)
                            .into_any_element(),
                    );
                }
                if self.workflow_detail_loading {
                    detail_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("modal.workflows.detail_loading"))
                            .into_any_element(),
                    );
                }
                if let Some(detail) = self.workflow_detail.clone() {
                    if !detail.path.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail.path.clone())
                                .into_any_element(),
                        );
                    }
                    if self.workflow_meta_editing {
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .child(self.tr("modal.common.description")),
                                        )
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_description)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .child(self.tr("modal.workflows.when_to_use")),
                                        )
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_when)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .child(self.tr("modal.workflows.args_json")),
                                        )
                                        .child(
                                            div()
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .p_1()
                                                .child(
                                                    Textarea::new(&self.workflow_meta_args)
                                                        .appearance(false)
                                                        .bordered(false),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            Button::new("workflow-meta-save")
                                                .secondary()
                                                .compact()
                                                .label(if detail_busy {
                                                    self.tr("modal.common.saving")
                                                } else {
                                                    self.tr("common.save")
                                                })
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.save_workflow_meta(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("workflow-meta-cancel")
                                                .ghost()
                                                .compact()
                                                .label(self.tr("common.cancel"))
                                                .disabled(detail_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.workflow_meta_editing = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    } else {
                        if !detail.meta.description.trim().is_empty() {
                            detail_children.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .child(detail.meta.description.clone())
                                    .into_any_element(),
                            );
                        }
                        if let Some(when) = detail.meta.when_to_use.clone() {
                            detail_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.trf("modal.workflows.when", &[("when", &when)]))
                                    .into_any_element(),
                            );
                        }
                    }
                    if !detail.meta.args.is_empty() {
                        let mut arg_lines: Vec<AnyElement> = Vec::new();
                        for (name, decl) in &detail.meta.args {
                            let mut parts = vec![name.clone(), decl.arg_type.label().to_owned()];
                            if decl.required {
                                parts.push(self.tr("modal.workflows.required").to_owned());
                            }
                            if decl.default.is_some() {
                                parts.push(self.tr("modal.workflows.has_default").to_owned());
                            }
                            let mut line = self
                                .trf("modal.workflows.arg_line", &[("parts", &parts.join(" · "))]);
                            if let Some(description) = &decl.description
                                && !description.trim().is_empty()
                            {
                                line.push_str(&format!(" — {}", description.trim()));
                            }
                            arg_lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(line)
                                    .into_any_element(),
                            );
                        }
                        detail_children
                            .push(v_flex().gap_1().children(arg_lines).into_any_element());
                    }
                    if !detail.script.is_empty() {
                        detail_children.push(
                            div()
                                .text_size(ui_px(11.))
                                .font_bold()
                                .child(self.tr("modal.workflows.script"))
                                .into_any_element(),
                        );
                        detail_children.push(
                            div()
                                .id("workflow-detail-script")
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .p_2()
                                .child(div().text_size(ui_px(10.)).child(detail.script.clone()))
                                .into_any_element(),
                        );
                    }
                    let mut actions: Vec<AnyElement> = Vec::new();
                    if detail_busy {
                        actions.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("modal.common.processing"))
                                .into_any_element(),
                        );
                    } else if self.workflow_delete_confirm {
                        actions.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child(self.tr("modal.workflows.confirm_delete_prompt"))
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-confirm")
                                .secondary()
                                .compact()
                                .label(self.tr("modal.common.confirm_delete"))
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_saved_workflow(cx);
                                }))
                                .into_any_element(),
                        );
                        actions.push(
                            Button::new("workflow-delete-cancel")
                                .ghost()
                                .compact()
                                .label(self.tr("common.cancel"))
                                .disabled(self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        actions.push(
                            Button::new("workflow-delete-request")
                                .ghost()
                                .compact()
                                .label(self.tr("topbar.menu.delete"))
                                .disabled(detail_busy || self.workflow_launching)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workflow_delete_confirm = true;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                        if detail.scope == "global" {
                            actions.push(
                                Button::new("workflow-move-request")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("modal.workflows.move_to_project"))
                                    .disabled(detail_busy || self.workflow_launching)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.move_saved_workflow(cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    detail_children.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .children(actions)
                            .into_any_element(),
                    );
                    if self.workflow_launch_open {
                        let mut launch_children: Vec<AnyElement> = Vec::new();
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().font_bold().text_size(ui_px(11.)).child(
                                    self.trf(
                                        "modal.workflows.run_title",
                                        &[("name", &detail.name)],
                                    ),
                                ))
                                .child(div().flex_1())
                                .child(
                                    Button::new("workflow-launch-cancel-header")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("modal.common.dismiss_close"))
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        let launch_scope = if detail.scope.is_empty() {
                            self.workflow_scope.param().to_owned()
                        } else {
                            detail.scope.clone()
                        };
                        if launch_scope == "global" {
                            let mut target_buttons: Vec<AnyElement> = Vec::new();
                            for (index, path) in self.workspaces.iter().enumerate() {
                                let target_path = path.clone();
                                let active = *path == self.workflow_launch_target;
                                let label = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());
                                let button = Button::new(format!("workflow-launch-target-{index}"))
                                    .label(label)
                                    .compact()
                                    .disabled(self.workflow_launching)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.workflow_launch_target = target_path.clone();
                                        cx.notify();
                                    }));
                                target_buttons.push(if active {
                                    button.secondary().into_any_element()
                                } else {
                                    button.ghost().into_any_element()
                                });
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(self.tr("modal.workflows.run_on")),
                                    )
                                    .child(h_flex().gap_1().flex_wrap().children(target_buttons))
                                    .into_any_element(),
                            );
                        } else {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.run_in_new_session"))
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_launch_fields.is_empty() {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.no_args"))
                                    .into_any_element(),
                            );
                        }
                        for (index, input) in self.workflow_launch_fields.iter().enumerate() {
                            let error = self.workflow_launch_field_errors.get(&input.name).cloned();
                            let mut parts =
                                vec![input.name.clone(), input.arg_type.label().to_owned()];
                            if input.required {
                                parts.push(self.tr("modal.workflows.required").to_owned());
                            }
                            if input.has_default {
                                parts.push(self.tr("modal.workflows.has_default").to_owned());
                            }
                            let mut field_children: Vec<AnyElement> = vec![
                                div()
                                    .text_size(ui_px(11.))
                                    .font_bold()
                                    .child(parts.join(" · "))
                                    .into_any_element(),
                            ];
                            if let Some(description) = &input.description
                                && !description.trim().is_empty()
                            {
                                field_children.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone())
                                        .into_any_element(),
                                );
                            }
                            if let Some(text) = &input.text {
                                field_children.push(
                                    div()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.paper))
                                        .p_1()
                                        .child(
                                            Textarea::new(text).appearance(false).bordered(false),
                                        )
                                        .into_any_element(),
                                );
                            } else {
                                let flag = input.flag;
                                field_children.push(
                                    Button::new(format!("workflow-launch-toggle-{index}"))
                                        .secondary()
                                        .compact()
                                        .label(if flag { "true" } else { "false" })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(input) =
                                                this.workflow_launch_fields.get_mut(index)
                                            {
                                                input.flag = !input.flag;
                                            }
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                            if let Some(error) = error {
                                field_children.push(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error)
                                        .into_any_element(),
                                );
                            }
                            launch_children.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .children(field_children)
                                    .into_any_element(),
                            );
                        }
                        if let Some(error) = self.workflow_launch_error.clone() {
                            launch_children.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        launch_children.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("workflow-launch-submit")
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_launching {
                                            self.tr("modal.workflows.launching")
                                        } else {
                                            self.tr("modal.workflows.launch")
                                        })
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_launch(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-launch-cancel")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("common.cancel"))
                                        .disabled(self.workflow_launching)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workflow_launch_open = false;
                                            this.workflow_launch_error = None;
                                            this.workflow_launch_field_errors.clear();
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                        );
                        detail_children.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .children(launch_children)
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .children(detail_children)
                        .into_any_element(),
                );
            }
            if !self.workflow_list.invalid.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(self.trf(
                            "modal.workflows.invalid_heading",
                            &[("count", &self.workflow_list.invalid.len().to_string())],
                        ))
                        .into_any_element(),
                );
                for item in &self.workflow_list.invalid {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(format!("{} · {}", item.path, item.reason))
                            .into_any_element(),
                    );
                }
            }
            let run_heading = if self.workflow_runs.truncated {
                self.trf(
                    "modal.workflows.runs_truncated",
                    &[
                        ("count", &self.workflow_runs.runs.len().to_string()),
                        ("shown", &self.workflow_runs.runs.len().to_string()),
                    ],
                )
            } else {
                self.trf(
                    "modal.workflows.runs_heading",
                    &[("count", &self.workflow_runs.runs.len().to_string())],
                )
            };
            sections.push(
                div()
                    .font_bold()
                    .text_size(ui_px(12.))
                    .child(run_heading)
                    .into_any_element(),
            );
            if let Some(notice) = self.workflow_run_notice.clone() {
                let error = notice.starts_with("恢复工作流运行失败");
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(if error {
                            palette.error
                        } else {
                            palette.ink_subtle
                        }))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if self.workflow_runs.runs.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if loading {
                            self.tr("modal.common.reading")
                        } else {
                            self.tr("modal.workflows.runs_empty")
                        })
                        .into_any_element(),
                );
            } else {
                for run in &self.workflow_runs.runs {
                    let status_color = match run.status.as_str() {
                        "running" => palette.brand,
                        "completed" => palette.success,
                        "errored" => palette.error,
                        _ => palette.ink_subtle,
                    };
                    let mut meta_parts: Vec<String> = vec![format_relative_time(
                        run.updated_at.max(run.created_at),
                        now,
                    )];
                    if run.spent_tokens > 0 {
                        meta_parts.push(format!("{} tokens", run.spent_tokens));
                    }
                    if run.artifact_count > 0 {
                        meta_parts.push(self.trf(
                            "modal.workflows.artifacts_count",
                            &[("count", &run.artifact_count.to_string())],
                        ));
                    }
                    if let Some(stop) = run.stop_label() {
                        meta_parts.push(stop.to_owned());
                    }
                    if self.workflow_scope == WorkflowScope::Global
                        && let Some(cwd) = &run.cwd
                    {
                        meta_parts.push(cwd.clone());
                    }
                    let showing_events =
                        self.workflow_events_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_events = run.clone();
                    let showing_artifacts =
                        self.workflow_artifacts_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_artifacts = run.clone();
                    let showing_workspace =
                        self.workflow_workspace_run_id.as_deref() == Some(run.run_id.as_str());
                    let run_for_workspace = run.clone();
                    let resumable = self.conversation_state.workflow_run_resumable(&run.run_id);
                    let resume_id = run.run_id.clone();
                    let resume_name = run.name.clone();
                    let showing_save =
                        self.workflow_save_run_id.as_deref() == Some(run.run_id.as_str());
                    let save_run = run.clone();
                    let same_workspace = run
                        .cwd
                        .as_deref()
                        .is_none_or(|cwd| Path::new(cwd) == self.workspace.as_path());
                    let live_run = self
                        .conversation_state
                        .workflow_run_live(&run.run_id)
                        .cloned();
                    let live_debugger = live_run.as_ref().map(parse_live_workflow_debugger);
                    let showing_debugger = self.workflow_debug_run_id.as_deref()
                        == Some(run.run_id.as_str())
                        && live_debugger.is_some();
                    if let Some(debug) = &live_debugger {
                        if debug.pending_question_count() > 0 {
                            meta_parts.push(self.trf(
                                "modal.workflows.pending_questions",
                                &[("count", &debug.pending_question_count().to_string())],
                            ));
                        }
                        if debug.waiting_hole_count() > 0 {
                            meta_parts.push(self.trf(
                                "modal.workflows.waiting_holes",
                                &[("count", &debug.waiting_hole_count().to_string())],
                            ));
                        }
                    }
                    let configurable = live_run.as_ref().is_some_and(|live| {
                        match live["status"].as_str().unwrap_or_default() {
                            "pending" | "running" | "errored" => true,
                            "stopped" => {
                                live.get("supersededBy").is_none()
                                    && live["stopReason"].as_str() != Some("superseded")
                            }
                            _ => false,
                        }
                    });
                    let showing_amend =
                        self.workflow_amend_run_id.as_deref() == Some(run.run_id.as_str());
                    let amend_run = run.clone();
                    let amend_live = live_run.clone().unwrap_or(Value::Null);
                    let mut head: Vec<AnyElement> = vec![
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(ui_px(12.))
                            .font_bold()
                            .child(run.title().to_owned())
                            .into_any_element(),
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(status_color))
                            .child(run.status_label().to_owned())
                            .into_any_element(),
                    ];
                    if resumable {
                        head.push(
                            Button::new(format!("workflow-run-resume-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if self.workflow_run_busy {
                                    self.tr("modal.workflows.resuming")
                                } else {
                                    self.tr("modal.workflows.resume")
                                })
                                .disabled(self.workflow_run_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resume_workflow_run(
                                        resume_id.clone(),
                                        resume_name.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    if same_workspace {
                        head.push(
                            Button::new(format!("workflow-run-save-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_save {
                                    self.tr("modal.workflows.hide_save")
                                } else {
                                    self.tr("common.save")
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_save(&save_run.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if live_debugger.is_some() {
                        let debug_id = run.run_id.clone();
                        head.push(
                            Button::new(format!("workflow-run-debug-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_debugger {
                                    self.tr("modal.workflows.hide_debug")
                                } else {
                                    self.tr("modal.workflows.debug")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_debugger(debug_id.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if configurable {
                        head.push(
                            Button::new(format!("workflow-run-configure-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_amend {
                                    self.tr("modal.workflows.hide_config")
                                } else {
                                    self.tr("modal.workflows.config")
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_workflow_amend(
                                        &amend_run.clone(),
                                        &amend_live,
                                        window,
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                    }
                    let known_session = run
                        .parent_session_id
                        .clone()
                        .filter(|id| self.sessions.iter().any(|session| session.id == *id));
                    if let Some(session_id) = known_session {
                        head.push(
                            Button::new(format!("workflow-run-open-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(self.tr("modal.common.open_session"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.workflow_panel_open = false;
                                    this.activate_session(session_id.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    if run.parent_session_id.is_some() || self.selected_session.is_some() {
                        head.push(
                            Button::new(format!("workflow-run-artifacts-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_artifacts {
                                    self.tr("modal.workflows.hide_artifacts")
                                } else {
                                    self.tr("modal.workflows.artifacts")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_artifacts(
                                        run_for_artifacts.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-workspace-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_workspace {
                                    self.tr("modal.workflows.hide_steps")
                                } else {
                                    self.tr("modal.workflows.steps")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_workspace(
                                        run_for_workspace.clone(),
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        );
                        head.push(
                            Button::new(format!("workflow-run-events-{}", run.run_id))
                                .ghost()
                                .compact()
                                .label(if showing_events {
                                    self.tr("modal.workflows.hide_events")
                                } else {
                                    self.tr("modal.workflows.view_events")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_workflow_run_events(run_for_events.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                    }
                    sections.push(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(h_flex().gap_2().items_center().children(head))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(meta_parts.join(" · ")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("runId: {}", run.run_id)),
                            )
                            .into_any_element(),
                    );
                    if showing_debugger && let Some(debug) = live_debugger.as_ref() {
                        sections.push(render_workflow_debugger_panel(debug, palette));
                    }
                    if showing_save {
                        let project_scope = self.workflow_save_scope == "project";
                        let mut save_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(11.))
                                    .child(self.tr("modal.workflows.save_as_title")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.common.name")),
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
                                        Textarea::new(&self.workflow_save_name)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.common.description")),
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
                                        Textarea::new(&self.workflow_save_description)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(44.)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        Button::new("workflow-save-scope-project")
                                            .compact()
                                            .label(self.tr("modal.common.project"))
                                            .when(project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "project".to_owned();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-save-scope-global")
                                            .compact()
                                            .label(self.tr("modal.common.global"))
                                            .when(!project_scope, |button| {
                                                button.secondary().bg(rgb(palette.accent))
                                            })
                                            .disabled(self.workflow_save_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.workflow_save_scope = "global".to_owned();
                                                cx.notify();
                                            })),
                                    ),
                            );
                        if let Some(error) = self.workflow_save_error.clone() {
                            save_form = save_form.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        save_form = save_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-save-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_save_busy {
                                            self.tr("modal.common.saving")
                                        } else if self.workflow_save_overwrite {
                                            self.tr("modal.workflows.overwrite_save")
                                        } else {
                                            self.tr("common.save")
                                        })
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_save(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-save-cancel")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("common.cancel"))
                                        .disabled(self.workflow_save_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_save();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(save_form.into_any_element());
                    }
                    if showing_amend {
                        let mut amend_form = v_flex()
                            .gap_2()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(11.))
                                    .child(self.tr("modal.workflows.configure_run")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.subagent_model_label")),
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
                                        Textarea::new(&self.workflow_amend_model)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.concurrency_label")),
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
                                        Textarea::new(&self.workflow_amend_concurrency)
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(34.)),
                                    ),
                            );
                        if let Some(error) = self.workflow_amend_error.clone() {
                            amend_form = amend_form.child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error),
                            );
                        }
                        amend_form = amend_form.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new(format!("workflow-amend-submit-{}", run.run_id))
                                        .primary()
                                        .compact()
                                        .label(if self.workflow_amend_busy {
                                            self.tr("modal.common.applying")
                                        } else {
                                            self.tr("modal.common.apply")
                                        })
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.submit_workflow_amend(cx);
                                        })),
                                )
                                .child(
                                    Button::new("workflow-amend-cancel")
                                        .ghost()
                                        .compact()
                                        .label(self.tr("common.cancel"))
                                        .disabled(self.workflow_amend_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_workflow_amend();
                                            cx.notify();
                                        })),
                                ),
                        );
                        sections.push(amend_form.into_any_element());
                    }
                    if showing_artifacts {
                        let mut artifact_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_artifacts_error.clone() {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_artifacts_loading {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.artifacts_loading"))
                                    .into_any_element(),
                            );
                        } else if self.workflow_artifacts.is_empty()
                            && self.workflow_artifacts_error.is_none()
                        {
                            artifact_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.artifacts_empty"))
                                    .into_any_element(),
                            );
                        }
                        for artifact in &self.workflow_artifacts {
                            let mut detail: Vec<String> = Vec::new();
                            if let Some(content_type) = &artifact.content_type {
                                detail.push(content_type.clone());
                            }
                            if let Some(source_path) = &artifact.source_path {
                                detail.push(source_path.clone());
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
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
                                                .text_size(ui_px(11.))
                                                .font_bold()
                                                .child(artifact.display_title().to_owned()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(artifact.meta_label()),
                                        ),
                                );
                            if let Some(description) = &artifact.description {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(description.clone()),
                                );
                            }
                            if !detail.is_empty() {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(detail.join(" · ")),
                                );
                            }
                            if artifact.kind == "file" || artifact.kind == "markdown" {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preview_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preview-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        self.tr("modal.workflows.hide_preview")
                                    } else {
                                        self.tr("modal.workflows.preview_content")
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preview(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preview_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preview_error.clone() {
                                        preview_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preview_loading {
                                        preview_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(
                                                    self.tr(
                                                        "modal.workflows.artifact_content_loading",
                                                    ),
                                                )
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(preview) = self.artifact_preview.clone() {
                                        if let Some(caption) = preview.caption() {
                                            preview_children.push(
                                                div()
                                                    .text_size(ui_px(10.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(caption)
                                                    .into_any_element(),
                                            );
                                        }
                                        if let Some(body) = render_attachment_preview_body(
                                            &preview,
                                            &format!("workflow-artifact-text-{}", artifact.id),
                                            220.,
                                            &palette,
                                        ) {
                                            preview_children.push(body);
                                        }
                                    }
                                    if !preview_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preview_children));
                                    }
                                }
                            } else if is_preset_kind(&artifact.kind) {
                                let artifact_id = artifact.id.clone();
                                let selected = self.artifact_preset_selected.as_deref()
                                    == Some(artifact.id.as_str());
                                card = card.child(
                                    Button::new(format!(
                                        "workflow-artifact-preset-{}",
                                        artifact.id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if selected {
                                        self.tr("modal.workflows.hide_board")
                                    } else {
                                        self.tr("modal.workflows.view_board")
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_workflow_artifact_preset(
                                                artifact_id.clone(),
                                                cx,
                                            );
                                        },
                                    )),
                                );
                                if selected {
                                    let mut preset_children: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.artifact_preset_error.clone() {
                                        preset_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.artifact_preset_loading {
                                        preset_children.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(self.tr("modal.workflows.board_loading"))
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(model) = self.artifact_preset_model.as_ref() {
                                        preset_children.push(render_artifact_preset_model(
                                            model,
                                            &palette,
                                            artifact.id.as_str(),
                                        ));
                                    }
                                    if !preset_children.is_empty() {
                                        card =
                                            card.child(v_flex().gap_1().children(preset_children));
                                    }
                                }
                            }
                            artifact_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(ui_px(11.)).font_bold().child(self.trf(
                                    "modal.workflows.artifacts_heading",
                                    &[("count", &self.workflow_artifacts.len().to_string())],
                                )))
                                .children(artifact_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_events {
                        let mut event_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_events_error.clone() {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events_loading {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.events_loading"))
                                    .into_any_element(),
                            );
                        } else if self.workflow_events.events.is_empty()
                            && self.workflow_events_error.is_none()
                        {
                            event_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.events_empty"))
                                    .into_any_element(),
                            );
                        }
                        for event in &self.workflow_events.events {
                            event_lines.push(
                                v_flex()
                                    .gap_1()
                                    .p_2()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .font_bold()
                                            .child(event.label()),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(event.payload_label()),
                                    )
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_events.has_more && !self.workflow_events_loading {
                            let session_for_more = self
                                .workflow_events_session_id
                                .clone()
                                .or_else(|| run.parent_session_id.clone())
                                .or_else(|| self.selected_session.clone());
                            let last_sequence = self
                                .workflow_events
                                .events
                                .last()
                                .map(|event| event.sequence)
                                .unwrap_or(0);
                            if let Some(session_id) = session_for_more
                                && last_sequence > 0
                            {
                                let run_id_for_more = run.run_id.clone();
                                event_lines.push(
                                    Button::new(format!("workflow-run-events-more-{}", run.run_id))
                                        .secondary()
                                        .compact()
                                        .label(if self.workflow_events_more_loading {
                                            self.tr("modal.common.loading")
                                        } else {
                                            self.tr("modal.workflows.load_more_events")
                                        })
                                        .disabled(self.workflow_events_more_loading)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.load_workflow_events(
                                                run_id_for_more.clone(),
                                                session_id.clone(),
                                                Some(last_sequence),
                                                cx,
                                            );
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(ui_px(11.)).font_bold().child(self.trf(
                                    "modal.workflows.events_heading",
                                    &[("count", &self.workflow_events.events.len().to_string())],
                                )))
                                .children(event_lines)
                                .into_any_element(),
                        );
                    }
                    if showing_workspace {
                        let mut workspace_lines: Vec<AnyElement> = Vec::new();
                        if let Some(error) = self.workflow_workspace_error.clone() {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.error))
                                    .child(error)
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace_loading {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.steps_loading"))
                                    .into_any_element(),
                            );
                        } else if self.workflow_workspace.nodes.is_empty()
                            && self.workflow_workspace_error.is_none()
                        {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.steps_empty"))
                                    .into_any_element(),
                            );
                        }
                        if self.workflow_workspace.truncated {
                            workspace_lines.push(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("modal.workflows.steps_truncated"))
                                    .into_any_element(),
                            );
                        }
                        for (index, node) in self.workflow_workspace.nodes.iter().enumerate() {
                            let status_color = match node.status.as_str() {
                                "running" => palette.brand,
                                "completed" => palette.success,
                                "failed" => palette.error,
                                _ => palette.ink_subtle,
                            };
                            let mut meta_parts =
                                vec![node.node_ref(), node.kind_label().to_owned()];
                            if let Some(duration) = node.duration_label() {
                                meta_parts.push(duration);
                            }
                            let mut card = v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(6.))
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
                                                .text_size(ui_px(11.))
                                                .font_bold()
                                                .child(node.display_title()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(status_color))
                                                .child(node.status_label().to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(meta_parts.join(" · ")),
                                );
                            let args = node.args_label();
                            if !args.is_empty() {
                                card =
                                    card.child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(self.trf(
                                                "modal.workflows.step_args",
                                                &[("args", &args)],
                                            )),
                                    );
                            }
                            if let Some(summary) = &node.summary {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(self.trf(
                                            "modal.workflows.step_summary",
                                            &[("summary", &summary.label())],
                                        )),
                                );
                            }
                            if let Some(error) = &node.error {
                                card = card.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.error))
                                        .child(error.label()),
                                );
                            }
                            if node.status != "running" {
                                let selected = self.workflow_node_selected.as_ref().is_some_and(
                                    |(site_id, ordinal)| {
                                        site_id == &node.site_id && *ordinal == node.ordinal
                                    },
                                );
                                let site_for_click = node.site_id.clone();
                                let node_ordinal = node.ordinal;
                                card = card.child(
                                    Button::new(format!("workflow-node-result-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected {
                                            self.tr("modal.workflows.hide_node_body")
                                        } else {
                                            self.tr("modal.workflows.view_node_body")
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_workflow_node_result(
                                                site_for_click.clone(),
                                                node_ordinal,
                                                cx,
                                            );
                                        })),
                                );
                                if selected {
                                    let mut result_lines: Vec<AnyElement> = Vec::new();
                                    if let Some(error) = self.workflow_node_error.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(error)
                                                .into_any_element(),
                                        );
                                    }
                                    if self.workflow_node_loading {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(self.tr("modal.workflows.node_body_loading"))
                                                .into_any_element(),
                                        );
                                    }
                                    if let Some(node_result) = self.workflow_node_result.clone() {
                                        result_lines.push(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}",
                                                    node_result.status_label(),
                                                    node_result.footer_label()
                                                ))
                                                .into_any_element(),
                                        );
                                        if let Some(body) = node_result.body_text() {
                                            result_lines.push(
                                                div()
                                                    .id(format!(
                                                        "workflow-node-result-body-{index}"
                                                    ))
                                                    .max_h(px(220.))
                                                    .overflow_y_scroll()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(rgb(palette.border))
                                                    .bg(rgb(palette.card))
                                                    .p_2()
                                                    .child(div().text_size(ui_px(11.)).child(body))
                                                    .into_any_element(),
                                            );
                                        }
                                    }
                                    if !result_lines.is_empty() {
                                        card = card.child(v_flex().gap_1().children(result_lines));
                                    }
                                }
                            }
                            workspace_lines.push(card.into_any_element());
                        }
                        sections.push(
                            v_flex()
                                .gap_2()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.card))
                                .child(div().text_size(ui_px(11.)).font_bold().child(self.trf(
                                    "modal.workflows.steps_heading",
                                    &[("count", &self.workflow_workspace.nodes.len().to_string())],
                                )))
                                .children(workspace_lines)
                                .into_any_element(),
                        );
                    }
                }
            }
            Some(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_bold().child(self.tr("modal.workflows.title")))
                            .child(div().flex_1())
                            .child(
                                Button::new("workflow-cycle-scope")
                                    .secondary()
                                    .compact()
                                    .label(self.trf(
                                        "modal.common.scope_label",
                                        &[("scope", self.workflow_scope.label())],
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_workflow_scope(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-refresh")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("modal.common.refresh"))
                                    .disabled(loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_workflows(cx);
                                    })),
                            )
                            .child(
                                Button::new("workflow-close")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("common.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.workflow_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("workflow-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        workflow_panel
    }

    fn render_onboarding_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let onboarding_overlay: Option<AnyElement> = self.workspace_onboarding.then(|| {
            let locale = self.locale;
            let fallback_name = workspace_display_name(&self.workspace);
            let default_path = self.workspace.to_string_lossy().into_owned();
            let selected_path = self
                .onboarding_pending_workspace
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| default_path.clone());
            let step = self.onboarding_step;
            let on = self.tr("settings.on");
            let off = self.tr("settings.off");
            let on_off = |enabled: bool| if enabled { on } else { off };
            let step_label = crate::i18n::format(
                locale,
                "onboarding.step_indicator",
                &[("step", &(step.min(1) + 1).to_string()), ("total", "2")],
            );
            let mut body = v_flex()
                .w_full()
                .max_w(px(560.))
                .gap_4()
                .p_6()
                .rounded(px(16.))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .bg(rgb(palette.card))
                .shadow_lg()
                .occlude()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    Icon::default()
                                        .path(nibi_icons::APP_MARK)
                                        .size(px(28.))
                                        .text_color(rgb(palette.primary)),
                                )
                                .child(
                                    div()
                                        .font_family(theme::font_display())
                                        .text_size(ui_px(20.))
                                        .font_semibold()
                                        .text_color(rgb(palette.ink))
                                        .child(self.tr(if step == 0 {
                                            "onboarding.title"
                                        } else {
                                            "onboarding.preferences_title"
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(step_label),
                                )
                                .child(
                                    Button::new("onboarding-close")
                                        .ghost()
                                        .compact()
                                        .small()
                                        .icon(Icon::new(IconName::Close).size(px(14.)))
                                        .tooltip(self.tr("onboarding.close"))
                                        .accessibility_label(self.tr("onboarding.close"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_onboarding(cx);
                                        })),
                                ),
                        ),
                );
            if step == 0 {
                body = body
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.description")),
                    )
                    .child(
                        Button::new("onboarding-pick-folder")
                            .primary()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(self.tr("onboarding.pick_folder"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding_pick_workspace(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-use-default")
                            .ghost()
                            .compact()
                            .label(self.tr("onboarding.skip"))
                            .tooltip(crate::i18n::format(
                                locale,
                                "onboarding.skip_tooltip",
                                &[("workspace", fallback_name.as_str())],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.onboarding_use_default(cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.hint")),
                    );
            } else {
                body = body
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("onboarding.preferences_description")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(crate::i18n::format(
                                locale,
                                "onboarding.workspace_ready",
                                &[("workspace", selected_path.as_str())],
                            )),
                    )
                    .child(
                        Button::new("onboarding-cycle-occupation")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.occupation_label",
                                &[("value", self.onboarding_occupation_label())],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_onboarding_occupation(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-memory")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.memory_label",
                                &[("state", on_off(self.onboarding_memory_enabled))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_onboarding_memory(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-proactive")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.proactive_label",
                                &[(
                                    "state",
                                    on_off(self.onboarding_proactive_suggestions_enabled),
                                )],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_onboarding_proactive(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-notifications")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_notifications",
                                &[("state", on_off(self.settings.task_notification_enabled))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_task_notifications(cx);
                            })),
                    )
                    .child(
                        Button::new("onboarding-toggle-keep-awake")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_keep_awake",
                                &[("state", on_off(self.settings.keep_awake_while_running))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_keep_awake(cx);
                            })),
                    );
                if cfg!(any(target_os = "windows", target_os = "linux")) {
                    body = body.child(
                        Button::new("onboarding-toggle-close-to-tray")
                            .secondary()
                            .compact()
                            .label(crate::i18n::format(
                                locale,
                                "onboarding.summary_close_to_tray",
                                &[("state", on_off(self.settings.close_to_tray_on_windows))],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_close_to_tray(cx);
                            })),
                    );
                }
                if let Some(notice) = self.onboarding_record_notice.clone() {
                    body = body.child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(notice),
                    );
                }
                body = body.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("onboarding-back")
                                .ghost()
                                .compact()
                                .label(self.tr("onboarding.back"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_back(cx);
                                })),
                        )
                        .child(
                            Button::new("onboarding-finish")
                                .primary()
                                .compact()
                                .bg(rgb(palette.primary))
                                .text_color(rgb(palette.primary_foreground))
                                .label(self.tr("onboarding.finish"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding_finish(cx);
                                })),
                        ),
                );
            }
            h_flex()
                .id("workspace-onboarding")
                .role(Role::Dialog)
                .aria_label(self.tr("onboarding.title"))
                .absolute()
                .inset_0()
                .p_4()
                .items_center()
                .justify_center()
                .bg(rgb(palette.paper))
                .occlude()
                .child(body)
                .into_any_element()
        });

        onboarding_overlay
    }

    fn render_about_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let about_overlay: Option<AnyElement> = self.about_open.then(|| {
            let about = &self.about_info;
            let year = about.copyright_year.to_string();
            let mut details = v_flex()
                .gap_1()
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(16.))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.version",
                            &[("version", about.version.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.copyright",
                            &[("year", year.as_str())],
                        )),
                );
            if crate::about::optimized_for_apple_silicon() {
                details = details.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("about.optimized_for_apple_silicon")),
                );
            }
            details = details
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.commit",
                            &[("commit", about.commit.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.build_time",
                            &[("time", about.build_time.as_str())],
                        )),
                )
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(crate::i18n::format(
                            self.locale,
                            "about.environment",
                            &[("env", about.environment.as_str())],
                        )),
                );
            let scrim = if self.theme.is_dark() {
                rgba(0x00000073)
            } else {
                rgba(0x1c2b424d)
            };
            h_flex()
                .id("about-overlay")
                .role(Role::Dialog)
                .aria_label(self.tr("about.title"))
                .absolute()
                .inset_0()
                .p_4()
                .items_center()
                .justify_center()
                .bg(scrim)
                .occlude()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(380.))
                        .gap_4()
                        .p_6()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(rgb(palette.border_strong))
                        .bg(rgb(palette.card))
                        .shadow_lg()
                        .occlude()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    Icon::default()
                                        .path(nibi_icons::APP_MARK)
                                        .size(px(32.))
                                        .text_color(rgb(palette.primary)),
                                )
                                .child(
                                    div()
                                        .font_family(theme::font_display())
                                        .font_semibold()
                                        .text_size(ui_px(18.))
                                        .text_color(rgb(palette.ink))
                                        .child(self.tr("about.title")),
                                ),
                        )
                        .child(details)
                        .child(
                            h_flex().justify_end().child(
                                Button::new("about-ok")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("about.ok"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_about(cx);
                                    })),
                            ),
                        ),
                )
                .into_any_element()
        });

        about_overlay
    }
}

fn render_organization_panel(app: &NibiDesktopApp, cx: &mut Context<NibiDesktopApp>) -> AnyElement {
    let palette = app
        .theme
        .palette_with_contrast(app.appearance.high_contrast);
    let editing_project = app.project_editing_id.is_some();
    let editing_group = app.group_editing_id.is_some();
    let mut children: Vec<AnyElement> = Vec::new();
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(div().font_bold().child(app.tr("modal.projects.title")))
            .child(div().flex_1())
            .child(
                Button::new("org-panel-close")
                    .ghost()
                    .compact()
                    .label(app.tr("common.close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.projects_panel_open = false;
                        cx.notify();
                    })),
            )
            .into_any_element(),
    );
    if let Some(error) = app.organization_error.clone() {
        children.push(
            div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.error))
                .child(error)
                .into_any_element(),
        );
    }
    if let Some(notice) = app.organization_notice.clone() {
        children.push(
            div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.ink_subtle))
                .child(notice)
                .into_any_element(),
        );
    }

    // 项目区
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child(app.tr("modal.projects.section")),
            )
            .child(
                Button::new("org-add-current-workspace")
                    .secondary()
                    .compact()
                    .label(app.tr("modal.projects.add_current"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.add_current_workspace_as_project(cx);
                    })),
            )
            .child(
                Button::new("org-new-project")
                    .ghost()
                    .compact()
                    .label(app.tr("modal.projects.new_project"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_new_project(window, cx);
                    })),
            )
            .into_any_element(),
    );
    children.push(
        h_flex()
            .items_start()
            .gap_2()
            .child(
                v_flex()
                    .w(px(220.))
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .child(app.tr("modal.projects.name_label")),
                    )
                    .child(
                        Textarea::new(&app.project_name_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(36.)),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .child(app.tr("modal.projects.roots_label")),
                    )
                    .child(
                        Textarea::new(&app.project_roots_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(64.)),
                    ),
            )
            .child(
                Button::new("org-save-project")
                    .secondary()
                    .compact()
                    .label(if editing_project {
                        app.tr("modal.common.save_changes")
                    } else {
                        app.tr("modal.projects.save_project")
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.save_project_form(window, cx);
                    })),
            )
            .child(
                Button::new("org-clear-project")
                    .ghost()
                    .compact()
                    .label(app.tr("modal.common.clear"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_project_form(window, cx);
                    })),
            )
            .into_any_element(),
    );
    if app.projects.is_empty() {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(app.tr("modal.projects.empty"))
                .into_any_element(),
        );
    } else {
        let mut project_rows: Vec<AnyElement> = Vec::new();
        let project_count = app.projects.len();
        for (index, project) in app.projects.iter().enumerate() {
            let project_id = project.project_id.clone();
            let roots: Vec<String> = project
                .roots
                .iter()
                .map(|root| root.root_path.clone())
                .collect();
            let is_editing = app.project_editing_id.as_deref() == Some(project_id.as_str());
            let pin_label = if project.pinned {
                app.tr("topbar.menu.unpin")
            } else {
                app.tr("topbar.menu.pin")
            };
            let edit_id = project_id.clone();
            let pin_id = project_id.clone();
            let worktree_id = project_id.clone();
            let worktree_name = project.name.clone();
            let open_id = project_id.clone();
            let delete_id = project_id.clone();
            let up_id = project_id.clone();
            let down_id = project_id.clone();
            let row = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(if is_editing {
                    palette.accent
                } else {
                    palette.border
                }))
                .bg(rgb(palette.card))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().font_bold().text_size(ui_px(12.)).child(format!(
                            "{}{}",
                            if project.pinned { "★ " } else { "" },
                            project.name
                        )))
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(app.trf(
                                    "modal.projects.roots_count",
                                    &[("count", &roots.len().to_string())],
                                )),
                        )
                        .child(div().flex_1())
                        .when(index > 0, |this| {
                            this.child(
                                Button::new(format!("org-project-up-{project_id}"))
                                    .ghost()
                                    .compact()
                                    .label("↑")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_project_order(up_id.clone(), -1, cx);
                                    })),
                            )
                        })
                        .when(index + 1 < project_count, |this| {
                            this.child(
                                Button::new(format!("org-project-down-{project_id}"))
                                    .ghost()
                                    .compact()
                                    .label("↓")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.move_project_order(down_id.clone(), 1, cx);
                                    })),
                            )
                        })
                        .child(
                            Button::new(format!("org-project-edit-{project_id}"))
                                .ghost()
                                .compact()
                                .label(app.tr("modal.common.edit"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_edit_project(edit_id.clone(), window, cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-pin-{project_id}"))
                                .ghost()
                                .compact()
                                .label(pin_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_project_pinned(pin_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-worktrees-{project_id}"))
                                .ghost()
                                .compact()
                                .label("Worktrees")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_worktree_panel(
                                        worktree_id.clone(),
                                        worktree_name.clone(),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-open-{project_id}"))
                                .ghost()
                                .compact()
                                .label(app.tr("modal.common.open"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_project_root(open_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new(format!("org-project-delete-{project_id}"))
                                .ghost()
                                .compact()
                                .label(app.tr("topbar.menu.delete"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_project_by_id(delete_id.clone(), cx);
                                })),
                        ),
                );
            let row = if roots.is_empty() {
                row.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(app.tr("modal.projects.no_roots")),
                )
            } else {
                row.children(roots.into_iter().map(|root| {
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(root)
                        .into_any_element()
                }))
            };
            project_rows.push(row.into_any_element());
        }
        children.push(v_flex().gap_2().children(project_rows).into_any_element());
    }

    // 分组区
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .child(app.tr("modal.projects.groups_section")),
            )
            .child(
                Button::new("org-new-group")
                    .ghost()
                    .compact()
                    .label(app.tr("modal.projects.new_group"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_new_group(window, cx);
                    })),
            )
            .into_any_element(),
    );
    children.push(
        h_flex()
            .items_center()
            .gap_2()
            .child(
                v_flex()
                    .w(px(220.))
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .child(app.tr("modal.projects.group_name_label")),
                    )
                    .child(
                        Textarea::new(&app.group_title_input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(36.)),
                    ),
            )
            .child(
                Button::new("org-group-color")
                    .secondary()
                    .compact()
                    .label(app.trf("modal.projects.group_color", &[("color", &app.group_color)]))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_group_color(cx);
                    })),
            )
            .child(
                Button::new("org-save-group")
                    .secondary()
                    .compact()
                    .label(if editing_group {
                        app.tr("modal.common.save_changes")
                    } else {
                        app.tr("modal.projects.save_group")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_group_form(cx);
                    })),
            )
            .into_any_element(),
    );

    let mut group_rows: Vec<AnyElement> = Vec::new();
    let workspace_path = app.task_index.workspace_path().to_owned();
    for group_id in app.group_root_order() {
        let Some(group) = app.groups.group(&group_id).cloned() else {
            continue;
        };
        let group_drag = crate::app::actions::tasks::GroupNodeDrag {
            node: crate::task_groups::GroupNode::Group {
                group_id: group.id.clone(),
            },
            label: app.trf("modal.projects.group_drag", &[("title", &group.title)]),
        };
        let drop_group_id = group.id.clone();
        let edit_group_id = group.id.clone();
        let ungroup_id = group.id.clone();
        let up_group_id = group.id.clone();
        let down_group_id = group.id.clone();
        let member_rows: Vec<&crate::task_groups::TaskGroupMember> = app
            .groups
            .members
            .iter()
            .filter(|member| member.group_id == group.id)
            .collect();
        let member_count = member_rows.len();
        let mut group_children: Vec<AnyElement> = Vec::new();
        group_children.push(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size_2()
                        .rounded(px(999.))
                        .bg(rgb(group_color_hex(&group.color))),
                )
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("{} · {}", group.title, member_count)),
                )
                .child(div().flex_1())
                .child(
                    Button::new(format!("org-group-up-{}", group.id))
                        .ghost()
                        .compact()
                        .label("↑")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_group_order(up_group_id.clone(), -1, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-down-{}", group.id))
                        .ghost()
                        .compact()
                        .label("↓")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_group_order(down_group_id.clone(), 1, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-edit-{}", group.id))
                        .ghost()
                        .compact()
                        .label(app.tr("modal.projects.rename_short"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.begin_edit_group(edit_group_id.clone(), window, cx);
                        })),
                )
                .child(
                    Button::new(format!("org-group-ungroup-{}", group.id))
                        .ghost()
                        .compact()
                        .label(app.tr("modal.projects.ungroup"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ungroup_tasks(ungroup_id.clone(), cx);
                        })),
                )
                .into_any_element(),
        );
        if member_rows.is_empty() {
            group_children.push(
                div()
                    .p_2()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(app.tr("modal.projects.group_empty"))
                    .into_any_element(),
            );
        }
        for member in member_rows {
            let title = app
                .sessions
                .iter()
                .find(|session| session.id == member.task_id)
                .map(|session| session.title.clone())
                .unwrap_or_else(|| member.task_id.clone());
            let drag = crate::app::actions::tasks::GroupNodeDrag {
                node: crate::task_groups::GroupNode::Task {
                    task: crate::task_groups::GroupTaskRef {
                        host_id: "local".to_owned(),
                        workspace_path: member.workspace_path.clone(),
                        workspace_identity: member.workspace_identity.clone(),
                        task_id: member.task_id.clone(),
                    },
                },
                label: app.trf("modal.projects.task_drag", &[("title", &title)]),
            };
            let drop_task_id = member.task_id.clone();
            let drop_task_group_id = group.id.clone();
            let remove_task_id = member.task_id.clone();
            group_children.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(rgb(palette.sidebar))
                    .id(format!("org-group-task-{}-{}", group.id, member.task_id))
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                            label: drag.label.clone(),
                        })
                    })
                    .child(div().text_size(ui_px(11.)).child(format!("⋮⋮ {title}")))
                    .child(div().flex_1())
                    .child(
                        Button::new(format!("org-group-remove-{}-{}", group.id, member.task_id))
                            .ghost()
                            .compact()
                            .label(app.tr("modal.projects.remove_from_group"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_task_to_group(remove_task_id.clone(), None, cx);
                            })),
                    )
                    .on_drop(cx.listener(
                        move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                            this.drop_group_node_on_task(
                                drag,
                                drop_task_id.clone(),
                                Some(drop_task_group_id.clone()),
                                cx,
                            );
                        },
                    ))
                    .into_any_element(),
            );
        }
        let group_row = v_flex()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .id(format!("org-group-row-{}", group.id))
            .on_drag(group_drag, |drag, _, _, cx| {
                cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                    label: drag.label.clone(),
                })
            })
            .on_drop(cx.listener(
                move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                    this.drop_group_node_on_group(drag, drop_group_id.clone(), cx);
                },
            ))
            .children(group_children);
        group_rows.push(group_row.into_any_element());
    }
    if group_rows.is_empty() {
        children.push(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(palette.ink_subtle))
                .child(app.tr("modal.projects.groups_empty"))
                .into_any_element(),
        );
    } else {
        children.push(v_flex().gap_2().children(group_rows).into_any_element());
    }

    // 未分组任务
    let mut ungrouped: Vec<(String, String)> = app
        .sessions
        .iter()
        .filter(|session| {
            !app.task_index.is_archived(&session.id)
                && app.groups.parent_of(&workspace_path, &session.id).is_none()
        })
        .map(|session| (session.id.clone(), session.title.clone()))
        .collect();
    ungrouped.sort_by(|a, b| a.1.cmp(&b.1));
    children.push(
        div()
            .font_bold()
            .text_size(ui_px(13.))
            .child(app.trf(
                "modal.projects.ungrouped_heading",
                &[("count", &ungrouped.len().to_string())],
            ))
            .into_any_element(),
    );
    children.push(
        v_flex()
            .gap_1()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .on_drop(cx.listener(
                |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                    this.drop_group_node_to_root(drag, cx);
                },
            ))
            .when(ungrouped.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(app.tr("modal.projects.ungrouped_empty")),
                )
            })
            .children(ungrouped.into_iter().map(|(task_id, title)| {
                let drag = crate::app::actions::tasks::GroupNodeDrag {
                    node: crate::task_groups::GroupNode::Task {
                        task: crate::task_groups::GroupTaskRef {
                            host_id: "local".to_owned(),
                            workspace_path: workspace_path.clone(),
                            workspace_identity: None,
                            task_id: task_id.clone(),
                        },
                    },
                    label: app.trf("modal.projects.task_drag", &[("title", &title)]),
                };
                let drop_task_id = task_id.clone();
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(rgb(palette.sidebar))
                    .id(format!("org-ungrouped-{task_id}"))
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| crate::app::actions::tasks::GroupDragPreview {
                            label: drag.label.clone(),
                        })
                    })
                    .child(div().text_size(ui_px(11.)).child(format!("⋮⋮ {title}")))
                    .on_drop(cx.listener(
                        move |this, drag: &crate::app::actions::tasks::GroupNodeDrag, _, cx| {
                            this.drop_group_node_on_task(drag, drop_task_id.clone(), None, cx);
                        },
                    ))
                    .into_any_element()
            }))
            .into_any_element(),
    );

    v_flex()
        .gap_2()
        .p_3()
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.card))
        .children(children)
        .into_any_element()
}
