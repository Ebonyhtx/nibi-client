//! Folio Desk 顶栏（`WorkspaceHeader`）：6 组清晰控件、四阶段工作指示器与分组弹出菜单。

use crate::app::*;

/// 四阶段 Agent 工作指示器语义阶段（对齐 `docs/design/folio-desk-themes.md`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkingPhase {
    Starting,
    Thinking,
    Tooling,
    Generating,
}

impl WorkingPhase {
    pub(super) fn i18n_key(self) -> &'static str {
        match self {
            Self::Starting => "chat.workingPhase.starting",
            Self::Thinking => "chat.workingPhase.thinking",
            Self::Tooling => "chat.workingPhase.tooling",
            Self::Generating => "chat.workingPhase.generating",
        }
    }

    /// 五瓣羽阵点亮数量，确保即使在无颜色区分或开启减少动效时也可识别阶段。
    fn lit_dots(self) -> usize {
        match self {
            Self::Starting => 1,
            Self::Thinking => 2,
            Self::Tooling => 3,
            Self::Generating => 4,
        }
    }
}

/// 从 `ConversationState` 只读推导四阶段工作指示器；仅在会话运行/预热期返回 `Some`。
pub(super) fn derive_working_phase(state: &ConversationState) -> Option<WorkingPhase> {
    if state.phase != "running" && state.phase != "prewarming" {
        return None;
    }
    if state.phase == "prewarming" {
        return Some(WorkingPhase::Starting);
    }
    if !state.background_works().is_empty()
        && state
            .background_works()
            .iter()
            .any(|work| work.status == "running")
    {
        return Some(WorkingPhase::Tooling);
    }
    // 检查最近一条消息行：若仍处于 tool_call / tool 活动态则归入 Tooling；
    // 若已有流式文本增量则归入 Generating；否则按 thinking/starting 归类。
    if let Some((_, row)) = state.rows.iter().next_back() {
        let row_type = row["type"].as_str().unwrap_or_default();
        let role = row["role"].as_str().unwrap_or_default();
        if row_type.contains("tool") || role == "tool" {
            let status = row["status"].as_str().unwrap_or_default();
            if status != "completed" && status != "done" && status != "error" {
                return Some(WorkingPhase::Tooling);
            }
        }
        if row_type.contains("thinking") || row_type.contains("reasoning") {
            return Some(WorkingPhase::Thinking);
        }
        if (role == "assistant" || row_type == "assistant" || row_type == "message")
            && row["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        {
            return Some(WorkingPhase::Generating);
        }
        return Some(WorkingPhase::Thinking);
    }
    Some(WorkingPhase::Starting)
}

pub(super) struct TopbarActionState {
    pub(super) sidebar_collapsed: bool,
    pub(super) selected_title: String,
    pub(super) show_session_actions: bool,
    pub(super) can_edit_session: bool,
    pub(super) can_delete_session: bool,
    pub(super) can_compact_session: bool,
    pub(super) can_retry_turn: bool,
    pub(super) can_edit_query: bool,
    pub(super) can_quote_selection: bool,
    pub(super) can_copy_reply: bool,
    pub(super) can_restart_session: bool,
    pub(super) can_fork: bool,
    pub(super) can_feedback: bool,
    pub(super) selected_pinned: bool,
    pub(super) selected_unread: bool,
    pub(super) selected_archived: bool,
    pub(super) has_feedback_target: bool,
    pub(super) feedback_current: Option<String>,
    pub(super) latest_reply_for_copy: Option<String>,
    pub(super) goal_action: Option<(&'static str, &'static str, bool)>,
    pub(super) sending: bool,
    pub(super) stopping: bool,
    pub(super) deleting: bool,
    pub(super) restarting: bool,
    pub(super) restart_confirm: bool,
    pub(super) retrying_turn: bool,
    pub(super) retry_confirm: bool,
    pub(super) forking: bool,
    pub(super) kernel_failed: bool,
    pub(super) dot_color: u32,
    pub(super) status_text: String,
    pub(super) theme_tooltip: String,
    pub(super) is_remote: bool,
}

impl NibiDesktopApp {
    /// 互斥切换顶栏 `会话 ⋯` / `工作台 ⊞` 弹出菜单，并收起 Composer `+` 菜单。
    pub(super) fn toggle_session_actions_menu(&mut self, cx: &mut Context<Self>) {
        let next = !self.session_actions_menu_open;
        self.session_actions_menu_open = next;
        if next {
            self.workbench_menu_open = false;
            self.composer_plus_menu_open = false;
        }
        cx.notify();
    }

    pub(super) fn toggle_workbench_menu(&mut self, cx: &mut Context<Self>) {
        let next = !self.workbench_menu_open;
        self.workbench_menu_open = next;
        if next {
            self.session_actions_menu_open = false;
            self.composer_plus_menu_open = false;
        }
        cx.notify();
    }

    pub(super) fn close_topbar_menus(&mut self) -> bool {
        let changed = self.session_actions_menu_open
            || self.workbench_menu_open
            || self.composer_plus_menu_open;
        self.session_actions_menu_open = false;
        self.workbench_menu_open = false;
        self.composer_plus_menu_open = false;
        changed
    }

    fn render_working_indicator(&self, phase: WorkingPhase, palette: theme::Palette) -> AnyElement {
        let label = self.tr(phase.i18n_key());
        let lit = phase.lit_dots();
        let reduced = self.appearance.reduced_motion;
        let mut dots = h_flex().items_center().gap(px(3.));
        for idx in 0..5 {
            let active = idx < lit;
            let color = if active {
                if reduced {
                    palette.primary
                } else {
                    palette.brand
                }
            } else {
                palette.border_strong
            };
            let size = if active && !reduced && idx + 1 == lit {
                px(7.)
            } else {
                px(5.)
            };
            dots = dots.child(div().size(size).rounded(px(999.)).bg(rgb(color)));
        }
        h_flex()
            .id("working-phase-indicator")
            .role(Role::Status)
            .aria_label(label)
            .items_center()
            .gap_2()
            .px_2()
            .py(px(3.))
            .rounded(px(999.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .flex_shrink_0()
            .child(dots)
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink))
                    .child(label),
            )
            .into_any_element()
    }

    pub(super) fn render_topbar(
        &self,
        state: &TopbarActionState,
        update_topbar_entry: Option<AnyElement>,
        palette: theme::Palette,
        viewport_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_wide = viewport_width >= 1280.0;
        let is_compact = (960.0..1280.0).contains(&viewport_width);
        let show_inspector_capsule = viewport_width >= 960.0;
        let working_phase = derive_working_phase(&self.conversation_state);

        // 组 1：左侧侧栏折叠 + 工作区/会话面包屑（含置顶/worktree/远程标记 + 点击标题行内重命名）
        let worktree_badge = self.selected_worktree_root.as_deref().map(|root| {
            let short = Path::new(root)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("worktree")
                .to_owned();
            truncate_chars(&short, 16)
        });
        let title_text = truncate_chars(&state.selected_title, if is_wide { 36 } else { 20 });
        let can_rename_click = state.can_edit_session;
        let breadcrumb = h_flex()
            .gap_2()
            .items_center()
            .min_w_0()
            .when(is_wide, |this| {
                this.child(
                    div()
                        .font_bold()
                        .text_size(ui_px(13.))
                        .text_color(rgb(palette.ink))
                        .flex_shrink_0()
                        .child("NIBI"),
                )
                .child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .flex_shrink_0()
                        .child("/"),
                )
            })
            .child(
                div()
                    .id("topbar-session-title")
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(ui_px(13.))
                    .text_color(rgb(if state.show_session_actions {
                        palette.ink
                    } else {
                        palette.ink_subtle
                    }))
                    .when(can_rename_click, |this| {
                        this.cursor_pointer()
                            .rounded(px(6.))
                            .px_1()
                            .hover(move |style| style.bg(rgb(palette.hover)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.begin_rename(window, cx);
                            }))
                    })
                    .child(title_text),
            )
            .when(state.selected_pinned, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.selected))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.primary))
                        .child("★"),
                )
            })
            .when_some(worktree_badge, |this, branch| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.surface))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(branch),
                )
            })
            .when(state.is_remote, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.surface))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("settings.remote.title")),
                )
            });

        // 组 3：中右侧检查器分段胶囊（文件 · Git · 变更 · 浏览器 · 终端）
        let inspector_segment = |id: &'static str,
                                 icon: IconName,
                                 label_key: &'static str,
                                 active: bool,
                                 palette: theme::Palette|
         -> Button {
            let mut button = Button::new(id)
                .compact()
                .icon(icon)
                .tooltip(self.tr(label_key));
            if is_wide {
                button = button.label(self.tr(label_key));
            } else {
                button = button.accessibility_label(self.tr(label_key));
            }
            if active {
                button
                    .secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            } else {
                button.ghost()
            }
        };

        let inspector_capsule = show_inspector_capsule.then(|| {
            h_flex()
                .id("topbar-inspector-capsule")
                .flex_shrink_0()
                .items_center()
                .gap(px(2.))
                .p(px(2.))
                .rounded(px(8.))
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(rgb(palette.border))
                .child(
                    inspector_segment(
                        "file-panel-toggle",
                        IconName::Folder,
                        "topbar.inspector.files",
                        self.file_panel_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_file_panel(window, cx);
                    })),
                )
                .child(
                    inspector_segment(
                        "git-panel-toggle",
                        IconName::Network,
                        "topbar.inspector.git",
                        self.git_panel_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_topbar_menus();
                        this.toggle_git_panel(cx);
                    })),
                )
                .child(
                    inspector_segment(
                        "changes-panel-toggle",
                        IconName::FileText,
                        "topbar.inspector.changes",
                        self.changes_panel_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_topbar_menus();
                        this.toggle_changes_panel(cx);
                    })),
                )
                .child(
                    inspector_segment(
                        "browser-panel-toggle",
                        IconName::Globe,
                        "topbar.inspector.browser",
                        self.browser_panel_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_browser_panel(window, cx);
                    })),
                )
                .child(
                    inspector_segment(
                        "terminal-panel-toggle",
                        IconName::SquareTerminal,
                        "topbar.inspector.terminal",
                        self.terminal_panel_open || self.terminal_side_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_terminal_panel(window, cx);
                    })),
                )
        });

        let short_status_label = if state.kernel_failed {
            self.tr("topbar.reconnect").to_owned()
        } else if matches!(self.kernel_status, KernelStatus::Starting) {
            "…".to_owned()
        } else {
            String::new()
        };

        let session_btn = {
            let mut btn = Button::new("session-actions-menu-toggle")
                .compact()
                .label(if is_compact {
                    "⋯".to_owned()
                } else {
                    format!("{} ⋯", self.tr("topbar.session_menu"))
                })
                .tooltip(self.tr("topbar.session_menu"))
                .accessibility_label(self.tr("topbar.session_menu"));
            btn = if self.session_actions_menu_open {
                btn.secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            } else {
                btn.ghost()
            };
            btn.on_click(cx.listener(|this, _, _, cx| {
                this.toggle_session_actions_menu(cx);
            }))
        };

        let workbench_btn = {
            let mut btn = Button::new("workbench-menu-toggle")
                .compact()
                .label(if is_compact {
                    "⊞".to_owned()
                } else {
                    format!("{} ⊞", self.tr("topbar.workbench_menu"))
                })
                .tooltip(self.tr("topbar.workbench_menu"))
                .accessibility_label(self.tr("topbar.workbench_menu"));
            btn = if self.workbench_menu_open {
                btn.secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            } else {
                btn.ghost()
            };
            btn.on_click(cx.listener(|this, _, _, cx| {
                this.toggle_workbench_menu(cx);
            }))
        };

        let toolbar = h_flex()
            .id("topbar-region")
            .role(Role::Toolbar)
            .aria_label(self.tr("a11y.topbar"))
            .h(px(52.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            // 组 1：左侧导航与面包屑
            .child(
                SidebarToggleButton::new()
                    .collapsed(state.sidebar_collapsed)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = !this.sidebar_collapsed;
                        cx.notify();
                    })),
            )
            .child(breadcrumb)
            // 组 2：四阶段运行指示器
            .when_some(working_phase, |this, phase| {
                this.child(self.render_working_indicator(phase, palette))
            })
            .child(div().flex_1().min_w(px(8.)))
            // 组 3：检查器分段胶囊
            .when_some(inspector_capsule, |this, capsule| this.child(capsule))
            // 组 4：主操作「分享」+「会话 ⋯」+「工作台 ⊞」
            .when(state.show_session_actions, |this| {
                this.child(
                    Button::new("share-conversation")
                        .secondary()
                        .compact()
                        .label(self.tr("topbar.share"))
                        .tooltip(self.tr("topbar.share"))
                        .disabled(state.deleting)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_topbar_menus();
                            this.open_share_panel(window, cx);
                        })),
                )
                .child(session_btn)
            })
            .child(workbench_btn)
            // 组 5：更新语义胶囊
            .when_some(update_topbar_entry, |this, pill| this.child(pill))
            // 组 6：快捷主题 + 设置 + 紧凑内核状态点
            .child(
                Button::new("theme-toggle")
                    .ghost()
                    .compact()
                    .icon(IconName::Palette)
                    .accessibility_label(self.tr("a11y.theme_toggle"))
                    .tooltip(state.theme_tooltip.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_topbar_menus();
                        this.cycle_theme_preference(cx);
                    })),
            )
            .child(
                Button::new("settings-toggle")
                    .ghost()
                    .compact()
                    .icon(IconName::Settings)
                    .accessibility_label(self.tr("topbar.settings"))
                    .tooltip(self.tr("topbar.settings"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_settings_menu(window, cx);
                    })),
            )
            .when(state.kernel_failed, |this| {
                this.child(
                    Button::new("reconnect-kernel")
                        .secondary()
                        .compact()
                        .label(self.tr("topbar.reconnect"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_topbar_menus();
                            this.reconnect_kernel(cx);
                        })),
                )
            })
            .child(
                h_flex()
                    .id("status-notice")
                    .role(Role::Status)
                    .aria_label(state.status_text.clone())
                    .flex_shrink_0()
                    .gap_1()
                    .items_center()
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(999.))
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .size(px(8.))
                            .rounded(px(999.))
                            .bg(rgb(state.dot_color)),
                    )
                    .when(!short_status_label.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(if state.kernel_failed {
                                    palette.error
                                } else {
                                    palette.ink_subtle
                                }))
                                .child(short_status_label),
                        )
                    }),
            );

        if self.should_show_workspace_tab_strip() {
            v_flex()
                .w_full()
                .flex_shrink_0()
                .child(toolbar)
                .child(self.render_workspace_tab_strip(palette, cx))
                .into_any_element()
        } else {
            toolbar.into_any_element()
        }
    }

    pub(super) fn should_show_workspace_tab_strip(&self) -> bool {
        self.workspace_tabs.tab_count() > 1 || self.active_remote_profile.is_some()
    }

    /// 渐进式披露多工作区标签条：单本地工作区时隐藏，多工作区或远程会话时以宣纸语义色渲染。
    fn render_workspace_tab_strip(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let projection = self.workspace_tabs.projection();
        let active_key = projection.active_tabs_by_window.get("main").cloned();
        let tab_count = projection.tabs.len();

        let mut row = h_flex()
            .id("workspace-tab-strip")
            .role(Role::TabList)
            .aria_label(self.tr("tabs.strip_label"))
            .h(px(32.))
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .px_4()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .overflow_x_scroll();

        for (index, tab) in projection.tabs.iter().enumerate() {
            let tab_key = tab.workspace_key.clone();
            let is_active = active_key.as_deref() == Some(tab.workspace_key.as_str());
            let is_remote = tab.workspace_identity.is_some();
            let label = self
                .workspace_tab_profiles
                .get(&tab.workspace_key)
                .map(|profile| profile.label.clone())
                .filter(|label| !label.trim().is_empty())
                .unwrap_or_else(|| {
                    Path::new(&tab.workspace_path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&tab.workspace_path)
                        .to_owned()
                });
            let short_label = truncate_chars(&label, 24);
            let select_key = tab_key.clone();
            let close_key = tab_key.clone();
            let unread = tab.unread_count;
            let creating_worktree = tab.creating_worktree;

            let mut item = h_flex()
                .id(format!("workspace-tab-{index}"))
                .role(Role::Tab)
                .aria_label(label)
                .flex_shrink_0()
                .items_center()
                .gap(px(6.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(if is_active {
                    palette.border_strong
                } else {
                    palette.border
                }))
                .bg(rgb(if is_active {
                    palette.card
                } else {
                    palette.surface
                }))
                .text_color(rgb(if is_active {
                    palette.ink
                } else {
                    palette.ink_subtle
                }))
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(palette.hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_topbar_menus();
                    this.select_workspace_tab(select_key.clone(), cx);
                }))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .when(is_active, |this| this.font_bold())
                        .child(short_label),
                );

            if is_remote {
                item = item.child(
                    div()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.selected))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .text_size(ui_px(9.))
                        .text_color(rgb(palette.primary))
                        .child(self.tr("tabs.remote_badge")),
                );
            }

            if creating_worktree {
                item = item.child(
                    div()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.selected))
                        .text_size(ui_px(9.))
                        .text_color(rgb(palette.brand))
                        .child(self.tr("tabs.worktree_creating")),
                );
            }

            if unread > 0 {
                let badge_text = if unread > 9 {
                    "9+".to_owned()
                } else {
                    unread.to_string()
                };
                item = item.child(
                    div()
                        .px(px(4.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.primary))
                        .text_size(ui_px(9.))
                        .text_color(rgb(palette.primary_foreground))
                        .child(badge_text),
                );
            }

            if tab_count > 1 {
                item = item.child(
                    div()
                        .id(format!("workspace-tab-close-{index}"))
                        .role(Role::Button)
                        .aria_label(self.tr("tabs.close"))
                        .px(px(3.))
                        .rounded(px(4.))
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .cursor_pointer()
                        .hover(move |style| {
                            style.bg(rgb(palette.hover)).text_color(rgb(palette.ink))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_topbar_menus();
                            this.close_workspace_tab(close_key.clone(), cx);
                        }))
                        .child("×"),
                );
            }

            row = row.child(item);
        }

        row = row.child(
            Button::new("workspace-tab-add")
                .ghost()
                .compact()
                .label("+")
                .tooltip(self.tr("tabs.new_workspace"))
                .accessibility_label(self.tr("tabs.new_workspace"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_topbar_menus();
                    this.pick_workspace_directory(cx);
                })),
        );

        row.into_any_element()
    }

    fn menu_section_label(label: &'static str, palette: theme::Palette) -> AnyElement {
        div()
            .px_2()
            .pt_2()
            .pb_1()
            .text_size(ui_px(10.))
            .font_bold()
            .text_color(rgb(palette.ink_subtle))
            .child(label)
            .into_any_element()
    }

    fn menu_divider(palette: theme::Palette) -> AnyElement {
        div()
            .my_1()
            .h(px(1.))
            .w_full()
            .bg(rgb(palette.border))
            .into_any_element()
    }

    fn menu_row_button(id: &'static str, label: impl Into<SharedString>) -> Button {
        Button::new(id)
            .ghost()
            .compact()
            .w_full()
            .justify_start()
            .rounded(px(6.))
            .label(label)
    }

    pub(super) fn render_topbar_popovers(
        &self,
        state: &TopbarActionState,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.session_actions_menu_open && !self.workbench_menu_open {
            return None;
        }

        let popover_card = if self.session_actions_menu_open && state.show_session_actions {
            let latest_reply_for_copy = state.latest_reply_for_copy.clone();
            let liked = state.feedback_current.as_deref() == Some("like");
            let disliked = state.feedback_current.as_deref() == Some("dislike");
            let mut body = v_flex()
                .id("session-actions-popover")
                .role(Role::Menu)
                .aria_label(self.tr("topbar.session_menu"))
                .occlude()
                .w(px(248.))
                .max_h(px(520.))
                .overflow_y_scroll()
                .gap(px(2.))
                .p_1()
                .rounded(px(8.))
                .bg(rgb(palette.popover))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .child(Self::menu_section_label(
                    self.tr("topbar.group.turn"),
                    palette,
                ))
                .child(
                    Self::menu_row_button("compact-session", self.tr("topbar.menu.compact"))
                        .disabled(!state.can_compact_session)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session_actions_menu_open = false;
                            this.compact_session(cx);
                        })),
                )
                .child(
                    Self::menu_row_button(
                        "retry-last-turn",
                        if state.retrying_turn {
                            self.tr("topbar.menu.retrying")
                        } else if state.retry_confirm {
                            self.tr("topbar.menu.confirm_retry")
                        } else {
                            self.tr("topbar.menu.retry")
                        },
                    )
                    .disabled(!state.can_retry_turn)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.retry_last_turn(cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "edit-last-query",
                        self.tr("topbar.menu.edit_last_query"),
                    )
                    .disabled(!state.can_edit_query)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.session_actions_menu_open = false;
                        this.begin_edit_last_query(window, cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "quote-selection",
                        self.tr("topbar.menu.quote_selection"),
                    )
                    .disabled(!state.can_quote_selection)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.session_actions_menu_open = false;
                        this.quote_selection(window, cx);
                    })),
                )
                .child(
                    Self::menu_row_button("copy-latest-reply", self.tr("topbar.menu.copy_reply"))
                        .disabled(!state.can_copy_reply)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.session_actions_menu_open = false;
                            if let Some(text) = latest_reply_for_copy.clone() {
                                this.copy_latest_reply(text, cx);
                            }
                        })),
                )
                .child(
                    Self::menu_row_button(
                        "export-conversation",
                        self.tr("topbar.menu.export_markdown"),
                    )
                    .disabled(!state.can_edit_session || state.sending)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.export_conversation_markdown(cx);
                    })),
                );

            if state.has_feedback_target {
                body = body
                    .child(
                        Self::menu_row_button(
                            "assistant-feedback-like",
                            if liked {
                                self.tr("topbar.menu.liked")
                            } else {
                                self.tr("topbar.menu.like")
                            },
                        )
                        .disabled(!state.can_feedback)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session_actions_menu_open = false;
                            this.set_assistant_feedback("like", cx);
                        })),
                    )
                    .child(
                        Self::menu_row_button(
                            "assistant-feedback-dislike",
                            if disliked {
                                self.tr("topbar.menu.disliked")
                            } else {
                                self.tr("topbar.menu.dislike")
                            },
                        )
                        .disabled(!state.can_feedback)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session_actions_menu_open = false;
                            this.set_assistant_feedback("dislike", cx);
                        })),
                    );
            }

            body = body
                .child(Self::menu_divider(palette))
                .child(Self::menu_section_label(
                    self.tr("topbar.group.branch_context"),
                    palette,
                ));

            if let Some((goal_id, goal_label, allowed)) = state.goal_action {
                let toggle_goal =
                    state.can_edit_session && allowed && !state.sending && !state.stopping;
                let pause = goal_id == "pause-goal";
                body = body.child(
                    Self::menu_row_button(goal_id, goal_label)
                        .disabled(!toggle_goal)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.session_actions_menu_open = false;
                            if pause {
                                this.pause_goal(cx);
                            } else {
                                this.resume_goal(cx);
                            }
                        })),
                );
            }

            body = body
                .child(
                    Self::menu_row_button(
                        "restart-session",
                        if state.restarting {
                            self.tr("topbar.menu.restarting")
                        } else if state.restart_confirm {
                            self.tr("topbar.menu.confirm_restart")
                        } else {
                            self.tr("topbar.menu.restart_session")
                        },
                    )
                    .disabled(!state.can_restart_session)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.restart_session(cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "fork-assistant",
                        if state.forking {
                            self.tr("topbar.menu.forking")
                        } else {
                            self.tr("topbar.menu.fork")
                        },
                    )
                    .disabled(!state.can_fork)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.fork_session(cx);
                    })),
                );

            if self.worktree_support_available {
                body = body.child(
                    Self::menu_row_button(
                        "fork-assistant-worktree",
                        if state.forking {
                            self.tr("topbar.menu.forking")
                        } else {
                            self.tr("topbar.menu.fork_worktree")
                        },
                    )
                    .disabled(!state.can_fork)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.fork_session_to_worktree(cx);
                    })),
                );
            }

            body = body
                .child(Self::menu_divider(palette))
                .child(Self::menu_section_label(
                    self.tr("topbar.group.session_manage"),
                    palette,
                ))
                .child(
                    Self::menu_row_button(
                        "pin-session",
                        if state.selected_pinned {
                            self.tr("topbar.menu.unpin")
                        } else {
                            self.tr("topbar.menu.pin")
                        },
                    )
                    .disabled(!state.can_edit_session || state.sending || state.stopping)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.toggle_pin_session(cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "unread-session",
                        if state.selected_unread {
                            self.tr("topbar.menu.mark_read")
                        } else {
                            self.tr("topbar.menu.mark_unread")
                        },
                    )
                    .disabled(!state.can_edit_session || state.sending || state.stopping)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.toggle_unread_selected(cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "archive-session",
                        if state.selected_archived {
                            self.tr("topbar.menu.unarchive")
                        } else {
                            self.tr("topbar.menu.archive")
                        },
                    )
                    .disabled(!state.can_edit_session || state.sending || state.stopping)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.toggle_archive_session(cx);
                    })),
                )
                .child(
                    Self::menu_row_button("rename-session", self.tr("topbar.menu.rename"))
                        .disabled(!state.can_edit_session)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.session_actions_menu_open = false;
                            this.begin_rename(window, cx);
                        })),
                )
                .child(
                    Self::menu_row_button(
                        "delete-session",
                        if state.deleting {
                            self.tr("topbar.menu.deleting")
                        } else {
                            self.tr("topbar.menu.delete")
                        },
                    )
                    .text_color(rgb(palette.error))
                    .disabled(!state.can_delete_session)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session_actions_menu_open = false;
                        this.rename_mode = false;
                        this.delete_confirm = !this.delete_confirm;
                        cx.notify();
                    })),
                );
            body.into_any_element()
        } else if self.workbench_menu_open {
            let mut body = v_flex()
                .id("workbench-popover")
                .role(Role::Menu)
                .aria_label(self.tr("topbar.workbench_menu"))
                .occlude()
                .w(px(236.))
                .max_h(px(520.))
                .overflow_y_scroll()
                .gap(px(2.))
                .p_1()
                .rounded(px(8.))
                .bg(rgb(palette.popover))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .child(Self::menu_section_label(
                    self.tr("topbar.workbench_menu"),
                    palette,
                ))
                .child(
                    Self::menu_row_button("provider-panel-toggle", self.tr("topbar.provider"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_provider_panel(window, cx);
                        })),
                )
                .child(
                    Self::menu_row_button("usage-panel-toggle", self.tr("topbar.usage")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_usage_panel(cx);
                        }),
                    ),
                )
                .child(
                    Self::menu_row_button("resource-panel-toggle", self.tr("topbar.resources"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_resource_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("plans-panel-toggle", self.tr("topbar.plans")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_plans_panel(cx);
                        }),
                    ),
                )
                .child(
                    Self::menu_row_button(
                        "automations-view-topbar-toggle",
                        if self.automations_view_open {
                            self.tr("common.back")
                        } else {
                            self.tr("sidebar.automations")
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workbench_menu_open = false;
                        this.toggle_automations_view(cx);
                    })),
                )
                .child(
                    Self::menu_row_button("debug-panel-toggle", self.tr("topbar.debug")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_debug_panel(cx);
                        }),
                    ),
                )
                .child(Self::menu_divider(palette))
                .child(
                    Self::menu_row_button("workbench-workflows", self.tr("sidebar.workflows"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_workflow_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("workbench-subagents", self.tr("sidebar.subagents"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_subagent_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("workbench-attachments", self.tr("sidebar.attachments"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_attachment_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("workbench-artifacts", self.tr("sidebar.artifacts"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_artifact_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("workbench-storage", self.tr("settings.storage_cleanup"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_storage_panel(cx);
                        })),
                )
                .child(
                    Self::menu_row_button("workbench-projects", self.tr("settings.projects.title"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.workbench_menu_open = false;
                            this.toggle_organization_panel(window, cx);
                        })),
                )
                .child(Self::menu_divider(palette))
                .child(
                    Self::menu_row_button("workbench-trajectory", self.tr("menu.model_trajectory"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.open_model_trajectory(cx);
                        })),
                )
                .child(
                    Self::menu_row_button(
                        "workbench-resource-manager",
                        self.tr("menu.resource_manager"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workbench_menu_open = false;
                        this.open_resource_manager(cx);
                    })),
                )
                .child(
                    Self::menu_row_button(
                        "workbench-preinstalled-tools",
                        self.tr("menu.preinstalled_tools"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workbench_menu_open = false;
                        this.open_preinstalled_tools(cx);
                    })),
                )
                .child(
                    Self::menu_row_button("workbench-feedback", self.tr("menu.feedback")).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.open_feedback_center(cx);
                        }),
                    ),
                )
                .child(
                    Self::menu_row_button(
                        "workbench-relay-pairing",
                        self.tr("settings.relay.title"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workbench_menu_open = false;
                        this.open_relay_dialog(cx);
                    })),
                );
            if state.kernel_failed {
                body = body.child(Self::menu_divider(palette)).child(
                    Self::menu_row_button("reconnect-kernel-menu", self.tr("topbar.reconnect"))
                        .text_color(rgb(palette.error))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.workbench_menu_open = false;
                            this.reconnect_kernel(cx);
                        })),
                );
            }
            body.into_any_element()
        } else {
            return None;
        };

        let tab_strip_extra = if self.should_show_workspace_tab_strip() {
            32.0
        } else {
            0.0
        };
        let top_offset = if cfg!(target_os = "macos") {
            px(56. + tab_strip_extra)
        } else {
            px(84. + tab_strip_extra)
        };

        Some(
            div()
                .id("topbar-popover-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.close_topbar_menus() {
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .top(top_offset)
                        .right(px(16.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(popover_card),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{WorkingPhase, derive_working_phase};
    use crate::model::ConversationState;
    use serde_json::json;

    #[test]
    fn derives_four_working_phases_from_conversation_state() {
        let mut state = ConversationState::default();
        assert_eq!(derive_working_phase(&state), None);

        state.phase = "prewarming".to_owned();
        assert_eq!(derive_working_phase(&state), Some(WorkingPhase::Starting));

        state.phase = "running".to_owned();
        assert_eq!(derive_working_phase(&state), Some(WorkingPhase::Starting));

        state
            .rows
            .insert(1, json!({"type": "reasoning", "text": "thinking"}));
        assert_eq!(derive_working_phase(&state), Some(WorkingPhase::Thinking));

        state
            .rows
            .insert(2, json!({"type": "tool_call", "status": "running"}));
        assert_eq!(derive_working_phase(&state), Some(WorkingPhase::Tooling));

        state.rows.insert(
            3,
            json!({"role": "assistant", "type": "message", "text": "hello"}),
        );
        assert_eq!(derive_working_phase(&state), Some(WorkingPhase::Generating));
    }

    #[test]
    fn working_phase_keys_match_i18n_contract() {
        assert_eq!(
            WorkingPhase::Starting.i18n_key(),
            "chat.workingPhase.starting"
        );
        assert_eq!(
            WorkingPhase::Thinking.i18n_key(),
            "chat.workingPhase.thinking"
        );
        assert_eq!(
            WorkingPhase::Tooling.i18n_key(),
            "chat.workingPhase.tooling"
        );
        assert_eq!(
            WorkingPhase::Generating.i18n_key(),
            "chat.workingPhase.generating"
        );
        assert_eq!(WorkingPhase::Starting.lit_dots(), 1);
        assert_eq!(WorkingPhase::Generating.lit_dots(), 4);
    }
}
