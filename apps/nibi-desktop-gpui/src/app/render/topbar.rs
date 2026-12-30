//! Folio Desk 一体化无边框 40px「宣纸顶栏」（`TitleBar`）：
//! 左侧侧栏折叠 + 纸上鸟品牌应用菜单 + 工作区切换胶囊 + 会话标题面包屑；
//! 中段五瓣羽阵矢量 SVG + `ShimmerText` 流光四阶段运行指示器；
//! 右侧分段式检查器图标胶囊（文件树 / Git / 变更 / 终端 / 浏览器）+ 会话/工作台菜单 + 主题/设置 + 窗口控制键。

use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{GlobalState, Sizable as _, TitleBar};

use crate::app::*;
use crate::nibi_icons;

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
    pub(super) workspace_name: String,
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

fn append_owned_menu_items(
    mut menu: PopupMenu,
    items: &[gpui_kit::OwnedMenuItem],
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    for item in items {
        match item {
            gpui_kit::OwnedMenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } => {
                menu = menu.item(
                    PopupMenuItem::new(name.clone())
                        .action(action.boxed_clone())
                        .disabled(*disabled)
                        .checked(*checked),
                );
            }
            gpui_kit::OwnedMenuItem::Separator => {
                menu = menu.separator();
            }
            gpui_kit::OwnedMenuItem::Submenu(submenu) => {
                let sub_items = submenu.items.clone();
                menu = menu.submenu(submenu.name.clone(), window, cx, move |sub, window, cx| {
                    append_owned_menu_items(sub, &sub_items, window, cx)
                });
            }
            gpui_kit::OwnedMenuItem::SystemMenu(_) => {}
        }
    }
    menu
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

    /// 升级版五瓣羽阵矢量 SVG + `ShimmerText` 流光四阶段运行指示器。
    fn render_working_indicator(&self, phase: WorkingPhase, palette: theme::Palette) -> AnyElement {
        let label = self.tr(phase.i18n_key());
        let lit = phase.lit_dots();
        let reduced = self.appearance.reduced_motion;

        let mut feather_fan = div().relative().size(px(18.)).flex_shrink_0();
        for (idx, petal_path) in nibi_icons::FEATHER_PETALS.iter().enumerate() {
            let active = idx < lit;
            let is_leading = active && idx + 1 == lit;
            let color = if is_leading || (active && reduced) {
                palette.primary
            } else if active {
                palette.brand
            } else {
                palette.border_strong
            };
            let opacity = if is_leading {
                1.0
            } else if active {
                0.86
            } else {
                0.42
            };
            feather_fan = feather_fan.child(
                div().absolute().inset_0().child(
                    svg()
                        .path(*petal_path)
                        .size(px(18.))
                        .text_color(rgb(color))
                        .opacity(opacity),
                ),
            );
        }

        let label_el: AnyElement = if reduced {
            div()
                .text_size(ui_px(11.))
                .font_medium()
                .text_color(rgb(palette.ink))
                .child(label)
                .into_any_element()
        } else {
            ShimmerText::new(label)
                .id("working-phase-shimmer")
                .duration(Duration::from_millis(2200))
                .spread(0.35)
                .highlight_color(Hsla::from(rgb(palette.brand)))
                .text_size(ui_px(11.))
                .font_medium()
                .text_color(rgb(palette.ink))
                .into_any_element()
        };

        h_flex()
            .id("working-phase-indicator")
            .role(Role::Status)
            .aria_label(label)
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(8.))
            .rounded(px(999.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .flex_shrink_0()
            .child(feather_fan)
            .child(label_el)
            .into_any_element()
    }

    fn render_brand_app_menu(&self, palette: theme::Palette) -> AnyElement {
        let bird_icon = Icon::default()
            .path(nibi_icons::BIRD_MARK)
            .size(px(16.))
            .text_color(rgb(palette.primary));
        if cfg!(target_os = "macos") {
            h_flex()
                .id("topbar-brand-mark")
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .flex_shrink_0()
                .child(bird_icon)
                .into_any_element()
        } else {
            let app_menu_label = self.tr("topbar.app_menu");
            Button::new("topbar-app-menu")
                .ghost()
                .compact()
                .small()
                .rounded(px(6.))
                .icon(bird_icon)
                .tooltip(app_menu_label)
                .accessibility_label(app_menu_label)
                .dropdown_menu(move |mut menu, window, cx| {
                    let app_menus: Vec<gpui_kit::OwnedMenu> =
                        GlobalState::global(cx).app_menus().to_vec();
                    menu = menu.accessibility_label(app_menu_label);
                    for owned in app_menus {
                        let items = owned.items;
                        menu = menu.submenu(owned.name, window, cx, move |sub, window, cx| {
                            append_owned_menu_items(sub, &items, window, cx)
                        });
                    }
                    menu
                })
                .into_any_element()
        }
    }

    fn render_workspace_capsule(
        &self,
        workspace_name: &str,
        is_wide: bool,
        palette: theme::Palette,
    ) -> AnyElement {
        let short_ws = truncate_chars(workspace_name, if is_wide { 18 } else { 12 });
        let current_workspace = self.workspace.clone();
        let workspaces = self.workspaces.clone();
        let weak = self.self_weak.clone();
        let open_folder_label = self.tr("menu.open_workspace");
        let manage_projects_label = self.tr("settings.projects.title");
        let switch_tooltip = self.tr("topbar.workspace_switch");

        Button::new("topbar-workspace-capsule")
            .ghost()
            .compact()
            .small()
            .h(px(26.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .text_color(rgb(palette.ink))
            .dropdown_caret(true)
            .icon(
                Icon::new(IconName::Folder)
                    .size(px(13.))
                    .text_color(rgb(palette.ink_subtle)),
            )
            .label(short_ws)
            .tooltip(switch_tooltip)
            .accessibility_label(switch_tooltip)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.accessibility_label(switch_tooltip);
                for path in &workspaces {
                    let label = workspace_display_name(path);
                    let is_current = *path == current_workspace;
                    let target = path.clone();
                    let weak_select = weak.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(is_current).on_click(
                        move |_, _, cx| {
                            if let Some(app) = weak_select.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.switch_workspace(target.clone(), cx);
                                });
                            }
                        },
                    ));
                }
                if !workspaces.is_empty() {
                    menu = menu.separator();
                }
                let weak_open = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(open_folder_label)
                        .icon(Icon::new(IconName::FolderOpen))
                        .on_click(move |_, _, cx| {
                            if let Some(app) = weak_open.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.pick_workspace_directory(cx);
                                });
                            }
                        }),
                );
                let weak_projects = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(manage_projects_label)
                        .icon(Icon::new(IconName::LayoutDashboard))
                        .on_click(move |_, window, cx| {
                            if let Some(app) = weak_projects.upgrade() {
                                app.update(cx, |this, cx| {
                                    this.toggle_organization_panel(window, cx);
                                });
                            }
                        }),
                );
                menu
            })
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
        let show_workspace_capsule = viewport_width >= 760.0;
        let show_inspector_capsule = viewport_width >= 960.0;
        let working_phase = derive_working_phase(&self.conversation_state);

        // 左侧面包屑：会话标题（温润层级 + 点击行内重命名）+ 置顶/Worktree/远程语义胶囊
        let worktree_badge = self.selected_worktree_root.as_deref().map(|root| {
            let short = Path::new(root)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("worktree")
                .to_owned();
            truncate_chars(&short, 16)
        });
        let title_text = truncate_chars(
            &state.selected_title,
            if is_wide {
                34
            } else if show_inspector_capsule {
                20
            } else {
                14
            },
        );
        let can_rename_click = state.can_edit_session;
        let breadcrumb = h_flex()
            .gap(px(6.))
            .items_center()
            .min_w_0()
            .when(show_workspace_capsule, |this| {
                this.child(self.render_workspace_capsule(&state.workspace_name, is_wide, palette))
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.border_strong))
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
                    .font_medium()
                    .text_color(rgb(if state.show_session_actions {
                        palette.ink
                    } else {
                        palette.ink_subtle
                    }))
                    .when(can_rename_click, |this| {
                        this.cursor_pointer()
                            .rounded(px(6.))
                            .px(px(6.))
                            .py(px(2.))
                            .hover(move |style| style.bg(rgb(palette.hover)))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.prevent_default();
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.begin_rename(window, cx);
                            }))
                    })
                    .child(title_text),
            )
            .when(state.selected_pinned, |this| {
                this.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(px(999.))
                        .bg(rgb(palette.selected))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            Icon::new(IconName::StarFill)
                                .size(px(10.))
                                .text_color(rgb(palette.primary)),
                        ),
                )
            })
            .when_some(worktree_badge, |this, branch| {
                this.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(4.))
                        .px(px(6.))
                        .h(px(20.))
                        .rounded(px(999.))
                        .bg(rgb(palette.surface))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            Icon::default()
                                .path(nibi_icons::GIT_BRANCH)
                                .size(px(11.))
                                .text_color(rgb(palette.ink_subtle)),
                        )
                        .child(
                            div()
                                .font_family(theme::font_mono())
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(branch),
                        ),
                )
            })
            .when(state.is_remote, |this| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(999.))
                        .bg(rgb(palette.info_bg))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.info))
                        .child(self.tr("settings.remote.title")),
                )
            });

        // 右侧分段式检查器切换图标胶囊（文件树 / Git / 变更 / 终端 / 浏览器，全部矢量图标 + Tooltip）
        let inspector_icon_button = |id: &'static str,
                                     icon: Icon,
                                     label_key: &'static str,
                                     active: bool,
                                     palette: theme::Palette|
         -> Button {
            let label = self.tr(label_key);
            let styled_icon = icon.size(px(14.)).text_color(rgb(if active {
                palette.primary
            } else {
                palette.ink_subtle
            }));
            let button = Button::new(id)
                .compact()
                .small()
                .rounded(px(6.))
                .icon(styled_icon)
                .tooltip(label)
                .accessibility_label(label);
            if active {
                button
                    .secondary()
                    .bg(rgb(palette.card))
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
                    inspector_icon_button(
                        "file-panel-toggle",
                        Icon::default().path(nibi_icons::FOLDER_TREE),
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
                    inspector_icon_button(
                        "git-panel-toggle",
                        Icon::default().path(nibi_icons::GIT_BRANCH),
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
                    inspector_icon_button(
                        "changes-panel-toggle",
                        Icon::default().path(nibi_icons::GIT_DIFF),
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
                    inspector_icon_button(
                        "terminal-panel-toggle",
                        Icon::default().path(nibi_icons::TERMINAL),
                        "topbar.inspector.terminal",
                        self.terminal_panel_open || self.terminal_side_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_terminal_panel(window, cx);
                    })),
                )
                .child(
                    inspector_icon_button(
                        "browser-panel-toggle",
                        Icon::new(IconName::Globe),
                        "topbar.inspector.browser",
                        self.browser_panel_open,
                        palette,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_topbar_menus();
                        this.toggle_browser_panel(window, cx);
                    })),
                )
        });

        let session_btn = {
            let mut btn = Button::new("session-actions-menu-toggle")
                .compact()
                .small()
                .rounded(px(6.))
                .icon(Icon::new(IconName::Ellipsis).size(px(14.)))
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
                .small()
                .rounded(px(6.))
                .icon(Icon::new(IconName::LayoutDashboard).size(px(14.)))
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

        let inner_row = h_flex()
            .id("topbar-region")
            .role(Role::Toolbar)
            .aria_label(self.tr("a11y.topbar"))
            .flex_1()
            .h_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .pr(px(8.))
            // 左侧：侧栏折叠 + 纸上鸟应用菜单 + 工作区/会话面包屑
            .child(
                SidebarToggleButton::new()
                    .collapsed(state.sidebar_collapsed)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = !this.sidebar_collapsed;
                        cx.notify();
                    })),
            )
            .child(self.render_brand_app_menu(palette))
            .child(breadcrumb)
            // 中段：五瓣羽阵矢量 + ShimmerText 四阶段运行指示器
            .when_some(working_phase, |this, phase| {
                this.child(self.render_working_indicator(phase, palette))
            })
            // 拖拽留白区（自动继承 TitleBar 的 WindowControlArea::Drag）
            .child(div().flex_1().min_w(px(8.)))
            // 右侧：分段式检查器图标胶囊 + 微分隔线
            .when_some(inspector_capsule, |this, capsule| {
                this.child(capsule).child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .mx(px(2.))
                        .flex_shrink_0()
                        .bg(rgb(palette.border)),
                )
            })
            // 会话分享 / 会话操作 / 工作台 / 更新胶囊
            .when(state.show_session_actions && is_wide, |this| {
                this.child(
                    Button::new("share-conversation")
                        .ghost()
                        .compact()
                        .small()
                        .rounded(px(6.))
                        .icon(Icon::new(IconName::ExternalLink).size(px(14.)))
                        .tooltip(self.tr("topbar.share"))
                        .accessibility_label(self.tr("topbar.share"))
                        .disabled(state.deleting)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_topbar_menus();
                            this.open_share_panel(window, cx);
                        })),
                )
            })
            .when(state.show_session_actions, |this| this.child(session_btn))
            .child(workbench_btn)
            .when_some(update_topbar_entry, |this, pill| this.child(pill))
            // 主题快捷切换 + 设置 + 紧凑内核状态点
            .child(
                Button::new("theme-toggle")
                    .ghost()
                    .compact()
                    .small()
                    .rounded(px(6.))
                    .icon(Icon::default().path(nibi_icons::THEME_FOLIO).size(px(14.)))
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
                    .small()
                    .rounded(px(6.))
                    .icon(Icon::new(IconName::Settings).size(px(14.)))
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
                        .small()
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
                    .items_center()
                    .justify_center()
                    .size(px(22.))
                    .rounded(px(999.))
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .size(px(7.))
                            .rounded(px(999.))
                            .bg(rgb(state.dot_color)),
                    ),
            )
            .when(!cfg!(target_os = "macos"), |this| {
                this.child(
                    div()
                        .w(px(1.))
                        .h(px(16.))
                        .ml(px(2.))
                        .flex_shrink_0()
                        .bg(rgb(palette.border)),
                )
            });

        let toolbar = TitleBar::new()
            .h(px(40.))
            .when(!cfg!(target_os = "macos"), |this| this.pl(px(10.)))
            .bg(rgb(palette.paper))
            .border_color(rgb(palette.border))
            .text_color(rgb(palette.ink))
            .child(inner_row);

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
                .small()
                .icon(Icon::new(IconName::Plus).size(px(12.)))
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
                .shadow_md()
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
                )
                .child(
                    Self::menu_row_button("share-conversation-menu", self.tr("topbar.share"))
                        .disabled(state.deleting)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.session_actions_menu_open = false;
                            this.open_share_panel(window, cx);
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
                .shadow_md()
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
        let top_offset = px(44. + tab_strip_extra);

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
