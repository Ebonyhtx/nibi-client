//! GPUI 宣纸书案（Folio Desk）渲染根编排模块。
//!
//! 拆分为 7 个内聚子模块：
//! - `topbar`：40px 一体化无边框「宣纸顶栏」（`TitleBar`）、纸上鸟应用菜单、五瓣羽阵流光指示器与分组弹出菜单
//! - `sidebar`：可折叠侧边栏、分组拖拽、Worktree 创建记录与工作区切换 footer
//! - `conversation`：宣纸书案草稿欢迎台、消息卡片流与状态/交互横幅
//! - `composer`：立体器物感输入卡、`+` 弹出菜单、附件/引用/slash/mention 与发送条
//! - `inspector`：右侧 4px 可拖拽分隔检查器（文件/Git/变更）与浏览器/侧栏终端覆盖层
//! - `modals`：统一居中 `rounded-2xl` 纸墨模态抽屉宿主与系统级覆盖层
//! - `artifacts`：产物面板、图表/预设模型渲染、附件预览与实时工作流调试器

mod artifacts;
mod composer;
mod conversation;
mod inspector;
mod modals;
mod sidebar;
mod topbar;

use crate::app::*;
use gpui_kit::component::window_corner_radii;

pub(in crate::app) use self::inspector::is_narrow_inspector_drawer_open;
use self::topbar::TopbarActionState;

impl NibiDesktopApp {
    /// 全局 `Escape` 按 Z-order 关闭最顶层弹出菜单、模态抽屉、浮层子菜单或窄屏检查器抽屉（不干扰快捷键录制）。
    fn handle_escape_dismiss(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.shortcut_recording.is_some() || !event.keystroke.key.eq_ignore_ascii_case("escape")
        {
            return;
        }
        if self.close_topbar_menus() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.relay_v2.has_blocking_overlay() {
            self.close_relay_dialog(cx);
            cx.stop_propagation();
            return;
        }
        if self.close_topmost_modal_drawer() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.model_menu_open
            || self.workspace_menu_open
            || self.worktree_ref_menu_open
            || self.git_branch_menu_open
        {
            self.model_menu_open = false;
            self.workspace_menu_open = false;
            self.worktree_ref_menu_open = false;
            self.git_branch_menu_open = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if is_narrow_inspector_drawer_open(
            f32::from(window.viewport_size().width),
            self.file_panel_open,
            self.git_panel_open,
            self.changes_panel_open,
        ) {
            self.file_panel_open = false;
            self.git_panel_open = false;
            self.changes_panel_open = false;
            self.git_branch_menu_open = false;
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for NibiDesktopApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.pending_composer_restore.take() {
            let end = text.len();
            self.composer.update(cx, |state, cx| {
                state.set_value(&text, window, cx);
                state.set_selected_range(end..end, cx);
            });
        }
        let viewport_size = window.viewport_size();
        let viewport_width = f32::from(viewport_size.width);
        let viewport_height = f32::from(viewport_size.height);
        self.sync_terminal_sizes(viewport_size);
        self.sync_browser_host_layout(window);

        let palette = self
            .theme
            .palette_with_contrast(self.appearance.high_contrast);
        // 同步宣纸书案主题色、随包三族字体、明暗模式与减少动效到 gpui_component::Theme（按需去重防循环刷新）。
        theme::sync_gpui_component_theme_if_needed(
            self.theme,
            &palette,
            &self.appearance,
            Some(window),
            cx,
        );

        let ui_scale = self.appearance.ui_scale();
        let code_scale = f32::from(self.appearance.code_font_size_px) / 12.0;
        set_zoom_factor(crate::window_state::zoom_factor(self.zoom_level));
        set_ui_and_code_font_scale(ui_scale, code_scale);
        window.set_rem_size(px(16.0 * ui_scale));

        // 多工作区或远程标签严格以 global_unread_badge 的 max-dedup 聚合值为权威，
        // 仅在单本地标签启动尚未收到首次会话同步时回退取 local unread_count 的最大值避免角标闪烁归零。
        let unread_count = if self.settings.task_notification_enabled {
            compute_taskbar_unread_badge(
                self.workspace_tabs.projection().global_unread_badge,
                self.task_index.unread_count(),
                self.active_remote_profile.is_some(),
                self.workspace_tabs.tab_count(),
            )
        } else {
            0
        };
        if let Some(badge) = self.taskbar_badge.as_mut() {
            badge.set_unread(window, unread_count);
        }

        let theme_label_key = self.appearance.theme.i18n_key();
        let theme_tooltip = crate::i18n::format(
            self.locale,
            "topbar.theme_tooltip",
            &[("theme", crate::i18n::t(self.locale, theme_label_key))],
        );
        let render_now = now_millis();
        let sidebar_collapsed = self.sidebar_collapsed;
        let draft_mode = self.draft_mode;
        let selected_worktree_read_only = self.selected_worktree_read_only();
        let creation_view_active = self.worktree_active_creation.is_some();

        let selected_title = if self.automations_view_open {
            self.tr("sidebar.automations").to_owned()
        } else if draft_mode {
            self.tr("sidebar.new_task").to_owned()
        } else {
            self.selected_session
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
                .map(|session| session.title.clone())
                .unwrap_or_else(|| self.tr("welcome.greeting").to_owned())
        };
        let delete_title = selected_title.clone();
        let status_notice = self.status_notice.clone();
        let sending = self.sending;
        let stopping = self.stopping;
        let deleting = self.deleting;
        let rename_mode = self.rename_mode;
        let delete_confirm = self.delete_confirm;

        let show_session_actions = self.selected_session.is_some() && !draft_mode;
        let can_edit_session = show_session_actions && !deleting && !self.config_busy;
        let can_delete_session = can_edit_session && !sending && !stopping;
        let selected_archived = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_archived(id));
        let selected_pinned = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.is_pinned(id));
        let selected_unread = show_session_actions
            && self
                .selected_session
                .as_deref()
                .is_some_and(|id| self.task_index.unread_at(id).is_some());
        let archived_session_count = self
            .sessions
            .iter()
            .filter(|session| self.task_index.is_archived(&session.id))
            .count();
        let delete_archived_confirm = self.delete_archived_confirm;
        let delete_archived_busy = self.delete_archived_busy;

        let restarting = self.restarting;
        let restart_confirm = self.restart_confirm;
        let can_restart_session = can_edit_session && !sending && !stopping && !restarting;
        let can_edit_query = can_edit_session
            && !sending
            && !stopping
            && self.conversation_state.latest_user_query().is_some();
        let forking = self.forking;
        let can_fork = can_edit_session
            && !sending
            && !stopping
            && !forking
            && !selected_worktree_read_only
            && self.conversation_state.latest_assistant_target().is_some();
        let selected_quote_ready =
            show_session_actions && !self.conversation.read(cx).selected_text().trim().is_empty();
        let can_quote_selection = can_edit_session && !sending && !stopping && selected_quote_ready;
        let latest_reply = if show_session_actions {
            self.conversation_state.latest_assistant_text()
        } else {
            None
        };
        let can_copy_reply = can_edit_session && !sending && latest_reply.is_some();
        let retrying_turn = self.retrying_turn;
        let retry_confirm = self.retry_confirm;
        let can_retry_turn = can_edit_session
            && !sending
            && !stopping
            && !retrying_turn
            && self.conversation_state.latest_user_query().is_some();
        let feedback_target = if show_session_actions {
            self.conversation_state.latest_assistant_feedback_target()
        } else {
            None
        };
        let has_feedback_target = feedback_target.is_some();
        let feedback_current = feedback_target.and_then(|(_, feedback)| feedback);
        let feedback_busy = self.feedback_busy;
        let can_feedback =
            can_edit_session && !sending && !stopping && !feedback_busy && has_feedback_target;
        let can_compact_session =
            can_edit_session && !sending && !stopping && self.conversation_state.can_compact();
        let goal_action: Option<(&'static str, &'static str, bool)> =
            match self.conversation_state.goal_status() {
                Some("active") => Some((
                    "pause-goal",
                    self.tr("topbar.goal.pause"),
                    self.conversation_state.can_pause_goal(),
                )),
                Some("paused") => Some((
                    "resume-goal",
                    self.tr("topbar.goal.resume"),
                    self.conversation_state.can_resume_goal(),
                )),
                _ => None,
            };
        let kernel_failed = matches!(self.kernel_status, KernelStatus::Error(_));
        let (dot_color, status_text) = match &self.kernel_status {
            KernelStatus::Starting => (
                palette.brand,
                self.tr("topbar.kernel.connecting").to_owned(),
            ),
            KernelStatus::Error(reason) => (
                palette.error,
                self.trf("topbar.kernel.disconnected", &[("reason", reason.as_str())]),
            ),
            KernelStatus::Ready => {
                if draft_mode {
                    (palette.brand, self.tr("sidebar.new_task").to_owned())
                } else if self.selected_session.is_some() {
                    let color = if self.conversation_state.phase == "running" {
                        palette.brand
                    } else {
                        palette.success
                    };
                    (
                        color,
                        format!("{} · GPUI", self.conversation_state.phase_label()),
                    )
                } else {
                    (palette.success, "GPUI".to_owned())
                }
            }
        };
        let kernel_footer = match &self.kernel_status {
            KernelStatus::Starting => "Rust · …",
            KernelStatus::Ready => "Rust · OK",
            KernelStatus::Error(_) => "Rust · ERR",
        };
        let workspace_name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace")
            .to_owned();
        let is_remote = self.workspace.to_string_lossy().contains("://");

        let topbar_state = TopbarActionState {
            sidebar_collapsed,
            workspace_name: workspace_name.clone(),
            selected_title,
            show_session_actions,
            can_edit_session,
            can_delete_session,
            can_compact_session,
            can_retry_turn,
            can_edit_query,
            can_quote_selection,
            can_copy_reply,
            can_restart_session,
            can_fork,
            can_feedback,
            selected_pinned,
            selected_unread,
            selected_archived,
            has_feedback_target,
            feedback_current,
            latest_reply_for_copy: latest_reply,
            goal_action,
            sending,
            stopping,
            deleting,
            restarting,
            restart_confirm,
            retrying_turn,
            retry_confirm,
            forking,
            kernel_failed,
            dot_color,
            status_text,
            theme_tooltip,
            is_remote,
        };

        let update_topbar_entry = self.render_update_topbar_entry(palette, cx);
        let post_update_banner = self.render_post_update_banner(palette, cx);
        let topbar = self.render_topbar(
            &topbar_state,
            update_topbar_entry,
            palette,
            viewport_width,
            cx,
        );
        let topbar_popover = self.render_topbar_popovers(&topbar_state, palette, cx);
        let sidebar = self.render_sidebar(
            palette,
            sidebar_collapsed,
            archived_session_count,
            delete_archived_busy,
            &workspace_name,
            kernel_footer,
            window,
            cx,
        );
        let terminal_panel: Option<AnyElement> = self.terminal_panel_open.then(|| {
            let focused = self.terminal_focus.is_focused(window);
            self.render_terminal_panel(viewport_height, focused, cx)
        });
        let (inspector_docked, inspector_drawer) =
            self.render_inspector_pane(palette, viewport_width, window, cx);
        let (side_terminal_overlay, browser_panel_overlay) =
            self.render_inspector_overlays(palette, window, cx);

        let central_body: AnyElement = if self.automations_view_open {
            v_flex()
                .flex_1()
                .h_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(self.render_automations_view(palette, window, cx))
                .into_any_element()
        } else {
            let conversation_area = self.render_conversation_region(
                palette,
                render_now,
                draft_mode,
                selected_worktree_read_only,
                window,
                cx,
            );
            let composer_area = self.render_composer_region(
                palette,
                draft_mode,
                selected_worktree_read_only,
                creation_view_active,
                window,
                cx,
            );
            v_flex()
                .flex_1()
                .h_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(conversation_area)
                .child(composer_area)
                .into_any_element()
        };

        let active_modal_drawer =
            self.render_active_modal_drawer(palette, &delete_title, draft_mode, window, cx);
        let system_overlays = self.render_system_overlays(palette, sidebar_collapsed, window, cx);
        // `gpui_kit::open_window` 已由 `gpui-component` 的 Root 插件统一包裹 `window_border()`，
        // 此处按窗口实际圆角裁切根表面（避免 Linux 客户端装饰双层阴影边距），并继承随包 Inter 字族。
        let radii = window_corner_radii(window, cx);

        v_flex()
            .id("app-root")
            .role(Role::Application)
            .aria_label("NIBI Desktop")
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .font_family(theme::font_sans())
            .capture_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    this.handle_shortcut_recording_key(event, cx);
                    this.handle_escape_dismiss(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let viewport = window.viewport_size();
                this.handle_terminal_resize_drag(event, viewport, cx);
                this.handle_inspector_resize_drag(event, viewport, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.end_terminal_resize_drag(cx);
                    this.end_inspector_resize_drag(cx);
                }),
            )
            .bg(rgb(palette.paper))
            .text_color(rgb(palette.ink))
            // 顶部整幅 40px 无边框「宣纸顶栏」（macOS 交通灯 / Linux 左侧窗口键 / Windows 右上窗口控制键统一承接）
            .child(topbar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_stretch()
                    .child(
                        div()
                            .id("sidebar-region")
                            .role(Role::Navigation)
                            .aria_label(self.tr("a11y.sidebar"))
                            .h_full()
                            .flex_shrink_0()
                            .child(sidebar),
                    )
                    .child(
                        v_flex()
                            .id("main-workspace")
                            .role(Role::Main)
                            .aria_label(self.tr("a11y.main"))
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
                                this.attach_dropped_paths(paths.0.iter().cloned().collect(), cx);
                            }))
                            .drag_over::<gpui_kit::ExternalPaths>(move |style, _, _, _| {
                                style.bg(rgb(palette.accent))
                            })
                            .when_some(post_update_banner, |this, banner| this.child(banner))
                            .when(rename_mode, |this| {
                                this.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .bg(rgb(palette.surface))
                                        .border_b_1()
                                        .border_color(rgb(palette.border))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(rgb(palette.border_strong))
                                                .bg(rgb(palette.card))
                                                .px_2()
                                                .py_1()
                                                .child(
                                                    Textarea::new(&self.rename_input)
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .h(px(34.)),
                                                ),
                                        )
                                        .child(
                                            Button::new("rename-save")
                                                .primary()
                                                .compact()
                                                .bg(rgb(palette.primary))
                                                .text_color(rgb(palette.primary_foreground))
                                                .label(self.tr("common.save"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.submit_rename(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("rename-cancel")
                                                .secondary()
                                                .compact()
                                                .label(self.tr("common.cancel"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.rename_mode = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .when(delete_confirm, |this| {
                                let confirm_archived = selected_archived;
                                let confirm_prompt = if confirm_archived {
                                    self.trf(
                                        "topbar.delete_confirm.archived",
                                        &[("title", delete_title.as_str())],
                                    )
                                } else {
                                    self.trf(
                                        "topbar.delete_confirm.active",
                                        &[("title", delete_title.as_str())],
                                    )
                                };
                                this.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .bg(rgb(palette.error_bg))
                                        .border_b_1()
                                        .border_color(rgb(palette.border))
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(ui_px(12.))
                                                .text_color(rgb(palette.error))
                                                .child(confirm_prompt),
                                        )
                                        .child(
                                            Button::new("delete-cancel")
                                                .secondary()
                                                .compact()
                                                .label(self.tr("common.cancel"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.delete_confirm = false;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("delete-confirm")
                                                .secondary()
                                                .compact()
                                                .label(if confirm_archived {
                                                    self.tr(
                                                        "topbar.delete_confirm.preview_permanent",
                                                    )
                                                } else {
                                                    self.tr("modal.common.confirm_delete")
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if confirm_archived {
                                                        this.preview_session_deletion(cx);
                                                    } else {
                                                        this.delete_selected_session(cx);
                                                    }
                                                })),
                                        ),
                                )
                            })
                            .when(delete_archived_confirm, |this| {
                                let count_str = archived_session_count.to_string();
                                this.child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .bg(rgb(palette.error_bg))
                                        .border_b_1()
                                        .border_color(rgb(palette.border))
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(ui_px(12.))
                                                .text_color(rgb(palette.error))
                                                .child(self.trf(
                                                    "topbar.delete_archived_all.confirm_prompt",
                                                    &[("count", count_str.as_str())],
                                                )),
                                        )
                                        .child(
                                            Button::new("delete-all-archived-cancel")
                                                .secondary()
                                                .compact()
                                                .label(self.tr("common.cancel"))
                                                .disabled(delete_archived_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_delete_all_archived(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("delete-all-archived-confirm")
                                                .secondary()
                                                .compact()
                                                .label(if delete_archived_busy {
                                                    self.tr("topbar.menu.deleting")
                                                } else {
                                                    self.tr(
                                                        "topbar.delete_archived_all.confirm_action",
                                                    )
                                                })
                                                .disabled(delete_archived_busy)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.delete_all_archived_sessions(cx);
                                                })),
                                        ),
                                )
                            })
                            .when_some(status_notice, |this, notice| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_4()
                                        .py_2()
                                        .bg(rgb(palette.error_bg))
                                        .border_b_1()
                                        .border_color(rgb(palette.border))
                                        .child(
                                            div()
                                                .text_size(ui_px(12.))
                                                .text_color(rgb(palette.error))
                                                .child(notice),
                                        ),
                                )
                            })
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .items_stretch()
                                    .overflow_hidden()
                                    .child(central_body)
                                    .when_some(inspector_docked, |this, pane| this.child(pane)),
                            )
                            .when_some(terminal_panel, |this, panel| this.child(panel)),
                    ),
            )
            // 右侧窄屏覆盖抽屉与既有右边缘覆盖层（保活终端 PTY / 精确 WebView2 HWND 对齐）
            .when_some(inspector_drawer, |this, drawer| this.child(drawer))
            .when_some(side_terminal_overlay, |this, panel| this.child(panel))
            .when_some(browser_panel_overlay, |this, panel| this.child(panel))
            // 顶栏分组弹出菜单（.occlude() + 点击空白关闭）
            .when_some(topbar_popover, |this, popover| this.child(popover))
            // 居中纸墨模态抽屉层（rounded-2xl + .occlude()）
            .when_some(active_modal_drawer, |this, modal| this.child(modal))
            // 系统级与独立浮层视图（onboarding/worktree/about/share/import/tools/manager/trajectory/feedback/update/cua）
            .children(system_overlays)
    }
}

fn compute_taskbar_unread_badge(
    global_unread_badge: usize,
    local_unread_count: usize,
    has_remote_profile: bool,
    tab_count: usize,
) -> usize {
    if !has_remote_profile && tab_count <= 1 {
        global_unread_badge.max(local_unread_count)
    } else {
        global_unread_badge
    }
}

#[cfg(test)]
mod tests {
    use super::compute_taskbar_unread_badge;

    #[test]
    fn taskbar_unread_badge_falls_back_only_for_single_local_tab() {
        // 单本地标签且无远端档案：保留启动期未同步前 local unread_count 回退
        assert_eq!(compute_taskbar_unread_badge(0, 3, false, 0), 3);
        assert_eq!(compute_taskbar_unread_badge(0, 3, false, 1), 3);
        assert_eq!(compute_taskbar_unread_badge(5, 3, false, 1), 5);

        // 多工作区标签：严格服从 global_unread_badge（max-dedup 权威）
        assert_eq!(compute_taskbar_unread_badge(2, 9, false, 2), 2);
        assert_eq!(compute_taskbar_unread_badge(0, 4, false, 3), 0);

        // 远程标签：即便单标签也严格服从 global_unread_badge
        assert_eq!(compute_taskbar_unread_badge(1, 7, true, 1), 1);
        assert_eq!(compute_taskbar_unread_badge(0, 7, true, 1), 0);
    }
}
