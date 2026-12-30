//! 可折叠侧边栏：Hover-Reveal 矢量图标、`⋯` 弹出菜单、置顶/分组/归档/搜索列表与工作区切换 footer。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Collapsible;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::sidebar::SidebarItem;

use crate::app::*;

type SidebarSectionRenderFn = Rc<dyn Fn(bool, &mut Window, &mut App) -> AnyElement>;

#[derive(Clone)]
struct FolioSidebarSection {
    collapsed: bool,
    render_fn: SidebarSectionRenderFn,
}

impl FolioSidebarSection {
    fn new(render_fn: impl Fn(bool, &mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self {
            collapsed: false,
            render_fn: Rc::new(render_fn),
        }
    }
}

impl Collapsible for FolioSidebarSection {
    fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }
}

impl SidebarItem for FolioSidebarSection {
    fn render(
        self,
        _id: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        (self.render_fn)(self.collapsed, window, cx)
    }
}

#[derive(Clone)]
struct SessionRowSpec {
    index: usize,
    id: String,
    title: String,
    active: bool,
    running: bool,
    pending: bool,
    pinned: bool,
    unread: bool,
    archived: bool,
    search_hint: Option<String>,
    group_id: Option<String>,
    prev_sibling_id: Option<String>,
    next_sibling_id: Option<String>,
}

#[derive(Clone, Copy)]
struct SessionMenuLabels {
    rename: &'static str,
    pin: &'static str,
    unpin: &'static str,
    mark_read: &'static str,
    mark_unread: &'static str,
    move_up: &'static str,
    move_down: &'static str,
    remove_from_group: &'static str,
    archive: &'static str,
    unarchive: &'static str,
    delete: &'static str,
    more_actions: &'static str,
}

fn build_session_popup_menu(
    mut menu: PopupMenu,
    spec: &SessionRowSpec,
    labels: SessionMenuLabels,
    entity: Entity<NibiDesktopApp>,
) -> PopupMenu {
    let idx = spec.index;
    let session_id = spec.id.clone();
    let pinned = spec.pinned;
    let unread = spec.unread;
    let archived = spec.archived;
    let group_id = spec.group_id.clone();
    let prev_sibling = spec.prev_sibling_id.clone();
    let next_sibling = spec.next_sibling_id.clone();

    let e_rename = entity.clone();
    menu = menu.item(
        PopupMenuItem::new(labels.rename)
            .icon(Icon::new(Lucide::Pencil))
            .on_click(move |_, window, cx| {
                e_rename.update(cx, |app, cx| {
                    app.select_session(idx, cx);
                    app.begin_rename(window, cx);
                });
            }),
    );

    let e_pin = entity.clone();
    let id_pin = session_id.clone();
    menu = menu.item(
        PopupMenuItem::new(if pinned { labels.unpin } else { labels.pin })
            .icon(Icon::new(if pinned { Lucide::PinOff } else { Lucide::Pin }))
            .on_click(move |_, _, cx| {
                e_pin.update(cx, |app, cx| {
                    let _ = app.task_index.set_pinned(&id_pin, !pinned);
                    cx.notify();
                });
            }),
    );

    let e_unread = entity.clone();
    let id_unread = session_id.clone();
    menu = menu.item(
        PopupMenuItem::new(if unread {
            labels.mark_read
        } else {
            labels.mark_unread
        })
        .icon(Icon::new(Lucide::Check))
        .on_click(move |_, _, cx| {
            e_unread.update(cx, |app, cx| {
                app.unread_tracker.user_toggled_unread(&id_unread);
                if let Some(expected) = app.task_index.unread_at(&id_unread) {
                    let _ = app.task_index.clear_unread_if_matches(&id_unread, expected);
                } else {
                    let _ = app.task_index.set_unread(&id_unread, true);
                }
                cx.notify();
            });
        }),
    );

    if let Some(gid) = group_id {
        menu = menu.separator();
        if let Some(anchor_id) = prev_sibling {
            let e_up = entity.clone();
            let id_up = session_id.clone();
            let gid_up = gid.clone();
            menu = menu.item(
                PopupMenuItem::new(labels.move_up)
                    .icon(Icon::new(Lucide::ArrowUp))
                    .on_click(move |_, _, cx| {
                        e_up.update(cx, |app, cx| {
                            app.reorder_session_in_group(
                                id_up.clone(),
                                gid_up.clone(),
                                anchor_id.clone(),
                                crate::task_groups::AnchorSide::Before,
                                cx,
                            );
                        });
                    }),
            );
        }
        if let Some(anchor_id) = next_sibling {
            let e_down = entity.clone();
            let id_down = session_id.clone();
            let gid_down = gid.clone();
            menu = menu.item(
                PopupMenuItem::new(labels.move_down)
                    .icon(Icon::new(Lucide::ArrowDown))
                    .on_click(move |_, _, cx| {
                        e_down.update(cx, |app, cx| {
                            app.reorder_session_in_group(
                                id_down.clone(),
                                gid_down.clone(),
                                anchor_id.clone(),
                                crate::task_groups::AnchorSide::After,
                                cx,
                            );
                        });
                    }),
            );
        }
        let e_rm = entity.clone();
        let id_rm = session_id.clone();
        menu = menu.item(
            PopupMenuItem::new(labels.remove_from_group)
                .icon(Icon::new(Lucide::FolderTree))
                .on_click(move |_, _, cx| {
                    e_rm.update(cx, |app, cx| {
                        app.move_task_to_group(id_rm.clone(), None, cx);
                    });
                }),
        );
    }

    let e_arch = entity.clone();
    let id_arch = session_id.clone();
    menu = menu
        .separator()
        .item(
            PopupMenuItem::new(if archived {
                labels.unarchive
            } else {
                labels.archive
            })
            .icon(Icon::new(if archived {
                Lucide::ArchiveRestore
            } else {
                Lucide::Archive
            }))
            .on_click(move |_, _, cx| {
                e_arch.update(cx, |app, cx| {
                    if app.task_index.set_archived(&id_arch, !archived).is_ok() {
                        let is_selected = app.selected_session.as_deref() == Some(id_arch.as_str());
                        let still_visible = match app.session_filter {
                            SessionFilter::Archived => !archived,
                            _ => archived,
                        };
                        if is_selected && !still_visible {
                            app.start_new_session(cx);
                        }
                    }
                    cx.notify();
                });
            }),
        )
        .item(
            PopupMenuItem::new(labels.delete)
                .icon(Icon::new(Lucide::Trash))
                .danger()
                .on_click(move |_, _, cx| {
                    entity.update(cx, |app, cx| {
                        app.select_session(idx, cx);
                        app.delete_confirm = true;
                        app.rename_mode = false;
                        cx.notify();
                    });
                }),
        );
    menu
}

fn render_session_row(
    spec: SessionRowSpec,
    collapsed: bool,
    palette: theme::Palette,
    labels: SessionMenuLabels,
    entity: Entity<NibiDesktopApp>,
) -> AnyElement {
    let idx = spec.index;
    let active = spec.active;
    let leading_icon: AnyElement = if spec.running {
        div()
            .relative()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .child(
                Icon::default()
                    .path(crate::nibi_icons::FEATHER_FAN)
                    .size(px(14.))
                    .text_color(rgb(palette.primary)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-1.))
                    .right(px(-1.))
                    .size(px(5.))
                    .rounded_full()
                    .bg(rgb(palette.brand)),
            )
            .into_any_element()
    } else if spec.pending {
        Icon::new(Lucide::MessageSquare)
            .size(px(14.))
            .text_color(rgb(palette.warning))
            .into_any_element()
    } else if spec.pinned {
        Icon::new(Lucide::Pin)
            .size(px(13.5))
            .text_color(rgb(palette.brand))
            .into_any_element()
    } else {
        Icon::new(Lucide::MessageSquare)
            .size(px(14.))
            .text_color(rgb(if active {
                palette.primary
            } else {
                palette.ink_subtle
            }))
            .into_any_element()
    };

    if collapsed {
        let e_click = entity.clone();
        return div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                Button::new(format!("session-collapsed-{}", spec.id))
                    .ghost()
                    .small()
                    .compact()
                    .rounded(px(8.))
                    .tooltip(spec.title.clone())
                    .accessibility_label(spec.title.clone())
                    .when(active, |btn| btn.bg(rgb(palette.selected)))
                    .on_click(move |_, _, cx| {
                        e_click.update(cx, |app, cx| app.select_session(idx, cx));
                    })
                    .child(leading_icon),
            )
            .into_any_element();
    }

    let row_group = SharedString::from(format!("sidebar-session-group-{}", spec.id));
    let e_click = entity.clone();
    let e_menu = entity.clone();
    let e_ctx = entity.clone();
    let spec_menu = spec.clone();
    let spec_ctx = spec.clone();

    h_flex()
        .id(format!("session-item-{}", spec.id))
        .group(row_group.clone())
        .w_full()
        .h(px(30.))
        .px_2()
        .gap_2()
        .items_center()
        .rounded(px(8.))
        .cursor_pointer()
        .when(active, |this| {
            this.bg(rgb(palette.selected))
                .text_color(rgb(palette.ink))
                .font_medium()
        })
        .when(!active, |this| {
            this.text_color(rgb(palette.ink))
                .hover(|style| style.bg(rgb(palette.hover)))
        })
        .on_click(move |_, _, cx| {
            e_click.update(cx, |app, cx| app.select_session(idx, cx));
        })
        .child(leading_icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(ui_px(12.5))
                .child(spec.title.clone()),
        )
        .when_some(spec.search_hint.clone(), |this, snippet| {
            this.child(
                div()
                    .max_w(px(76.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(snippet),
            )
        })
        .when(spec.unread, |this| {
            this.child(
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(palette.primary)),
            )
        })
        .child(
            div()
                .invisible()
                .group_hover(row_group, |style| style.visible())
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    Button::new(format!("session-more-{}", spec.id))
                        .ghost()
                        .xsmall()
                        .compact()
                        .rounded(px(5.))
                        .icon(Icon::new(Lucide::Ellipsis).size(px(14.)))
                        .tooltip(labels.more_actions)
                        .accessibility_label(labels.more_actions)
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                            build_session_popup_menu(menu, &spec_menu, labels, e_menu.clone())
                        }),
                ),
        )
        .context_menu(move |menu, _, _| {
            build_session_popup_menu(menu, &spec_ctx, labels, e_ctx.clone())
        })
        .into_any_element()
}

fn render_section_header(
    id: String,
    label: String,
    count: Option<usize>,
    dot_color: Option<u32>,
    palette: theme::Palette,
    suffix: Option<AnyElement>,
) -> AnyElement {
    let hdr_group = SharedString::from(format!("sidebar-sec-hdr-{id}"));
    h_flex()
        .id(id)
        .group(hdr_group.clone())
        .w_full()
        .h(px(26.))
        .px_2()
        .gap_1p5()
        .items_center()
        .when_some(dot_color, |this, color| {
            this.child(
                div()
                    .size(px(7.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(color)),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(ui_px(11.))
                .font_semibold()
                .text_color(rgb(palette.ink_subtle))
                .child(label),
        )
        .when_some(count, |this, n| {
            this.child(
                div()
                    .flex_shrink_0()
                    .text_size(ui_px(10.))
                    .font_family(theme::font_mono())
                    .text_color(rgb(palette.ink_subtle))
                    .child(n.to_string()),
            )
        })
        .when_some(suffix, |this, el| {
            this.child(
                div()
                    .invisible()
                    .group_hover(hdr_group, |style| style.visible())
                    .child(el),
            )
        })
        .into_any_element()
}

impl NibiDesktopApp {
    fn reorder_session_in_group(
        &mut self,
        task_id: String,
        group_id: String,
        anchor_task_id: String,
        side: crate::task_groups::AnchorSide,
        cx: &mut Context<Self>,
    ) {
        let workspace_path = self.task_index.workspace_path().to_owned();
        let input = crate::task_groups::MoveGroupNode {
            node: crate::task_groups::GroupNode::Task {
                task: crate::task_groups::GroupTaskRef {
                    host_id: "local".to_owned(),
                    workspace_path: workspace_path.clone(),
                    workspace_identity: None,
                    task_id,
                },
            },
            source_group_id: Some(group_id.clone()),
            group_id: Some(group_id),
            anchor: Some((
                crate::task_groups::GroupNode::Task {
                    task: crate::task_groups::GroupTaskRef {
                        host_id: "local".to_owned(),
                        workspace_path,
                        workspace_identity: None,
                        task_id: anchor_task_id,
                    },
                },
                side,
            )),
        };
        if self.task_index.move_group_node(&input).is_ok() {
            self.refresh_task_views();
        }
        cx.notify();
    }

    fn build_session_row_spec(
        &self,
        index: usize,
        search_hint: Option<String>,
        group_id: Option<String>,
        prev_sibling_id: Option<String>,
        next_sibling_id: Option<String>,
    ) -> Option<SessionRowSpec> {
        let session = self.sessions.get(index)?;
        Some(SessionRowSpec {
            index,
            id: session.id.clone(),
            title: session.title.clone(),
            active: self.selected_session.as_deref() == Some(session.id.as_str()),
            running: session.is_running(),
            pending: session.pending_kind.is_some(),
            pinned: self.task_index.is_pinned(&session.id),
            unread: self.task_index.unread_at(&session.id).is_some(),
            archived: self.task_index.is_archived(&session.id),
            search_hint,
            group_id,
            prev_sibling_id,
            next_sibling_id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_sidebar(
        &self,
        palette: theme::Palette,
        sidebar_collapsed: bool,
        archived_session_count: usize,
        delete_archived_busy: bool,
        workspace_name: &str,
        kernel_footer: &'static str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 保留旧 actions/tasks.rs::session_menu_item 符号引用，防止未触碰外部文件产生 dead_code 告警。
        let _keep_legacy_item: fn(
            &Self,
            usize,
            Option<String>,
            &mut Context<Self>,
        ) -> SidebarMenuItem = Self::session_menu_item;

        let entity = cx.entity();
        let menu_labels = SessionMenuLabels {
            rename: self.tr("topbar.menu.rename"),
            pin: self.tr("topbar.menu.pin"),
            unpin: self.tr("topbar.menu.unpin"),
            mark_read: self.tr("topbar.menu.mark_read"),
            mark_unread: self.tr("topbar.menu.mark_unread"),
            move_up: self.tr("sidebar.move_up"),
            move_down: self.tr("sidebar.move_down"),
            remove_from_group: self.tr("modal.projects.remove_from_group"),
            archive: self.tr("topbar.menu.archive"),
            unarchive: self.tr("topbar.menu.unarchive"),
            delete: self.tr("topbar.menu.delete"),
            more_actions: self.tr("sidebar.more_actions"),
        };

        let search_query = self.session_search.read(cx).value().trim().to_lowercase();
        let search_hits: BTreeMap<String, String> = if search_query.is_empty() {
            BTreeMap::new()
        } else {
            self.task_index
                .search_tasks(
                    &search_query,
                    self.session_filter == SessionFilter::Archived,
                )
                .unwrap_or_default()
                .into_iter()
                .map(|hit| {
                    (
                        hit.task_id,
                        hit.snippets.into_iter().next().unwrap_or_default(),
                    )
                })
                .collect()
        };
        let mut display_indices: Vec<usize> = self
            .sessions
            .iter()
            .enumerate()
            .filter_map(|(index, session)| {
                let archived = self.task_index.is_archived(&session.id);
                let matches_filter = if self.session_filter == SessionFilter::Archived {
                    archived
                } else {
                    !archived && self.session_filter.matches(session)
                };
                if !matches_filter {
                    return None;
                }
                if !search_query.is_empty()
                    && !session.title.to_lowercase().contains(search_query.as_str())
                    && !search_hits.contains_key(&session.id)
                {
                    return None;
                }
                Some(index)
            })
            .collect();
        let visible_session_count = display_indices.len();
        let search_hint = |session_id: &str| {
            search_hits
                .get(session_id)
                .filter(|snippet| !snippet.is_empty())
                .cloned()
        };

        let grouped_active = self.grouped_view_enabled
            && !self.groups.groups.is_empty()
            && search_query.is_empty()
            && self.session_filter == SessionFilter::All;

        let mut sections: Vec<FolioSidebarSection> = Vec::new();

        // 工作区弹出列表区
        if self.workspace_menu_open {
            let ws_title = self.tr("sidebar.workspace").to_owned();
            let lbl_open_folder = self.tr("sidebar.open_folder");
            let lbl_org = self.tr("modal.projects.title");
            let lbl_remove = self.tr("sidebar.remove_recent");
            let workspaces = self.workspaces.clone();
            let active_ws = self.workspace.clone();
            let e_ws = entity.clone();
            sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                if collapsed {
                    return div().into_any_element();
                }
                let e_pick = e_ws.clone();
                let e_org = e_ws.clone();
                let e_wt = e_ws.clone();
                let mut rows: Vec<AnyElement> = vec![
                    h_flex()
                        .id("workspace-open-folder")
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .on_click(move |_, _, cx| {
                            e_pick.update(cx, |app, cx| app.pick_workspace_directory(cx));
                        })
                        .child(
                            Icon::new(Lucide::FolderOpen)
                                .size(px(14.))
                                .text_color(rgb(palette.primary)),
                        )
                        .child(div().text_size(ui_px(12.)).child(lbl_open_folder))
                        .into_any_element(),
                    h_flex()
                        .id("workspace-organization-panel")
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .on_click(move |_, window, cx| {
                            e_org.update(cx, |app, cx| {
                                app.workspace_menu_open = false;
                                if !app.projects_panel_open {
                                    app.toggle_organization_panel(window, cx);
                                } else {
                                    cx.notify();
                                }
                            });
                        })
                        .child(
                            Icon::new(Lucide::Layers)
                                .size(px(14.))
                                .text_color(rgb(palette.ink_subtle)),
                        )
                        .child(div().text_size(ui_px(12.)).child(lbl_org))
                        .into_any_element(),
                    h_flex()
                        .id("workspace-worktrees")
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .on_click(move |_, _, cx| {
                            e_wt.update(cx, |app, cx| {
                                app.open_worktree_panel_for_current_project(cx);
                            });
                        })
                        .child(
                            Icon::new(Lucide::FolderGit2)
                                .size(px(14.))
                                .text_color(rgb(palette.ink_subtle)),
                        )
                        .child(div().text_size(ui_px(12.)).child("Worktrees"))
                        .into_any_element(),
                ];
                for (index, ws) in workspaces.iter().enumerate() {
                    let active = ws == &active_ws;
                    let target = ws.clone();
                    let rm_target = ws.clone();
                    let e_open = e_ws.clone();
                    let e_rm = e_ws.clone();
                    let row_group = SharedString::from(format!("ws-recent-group-{index}"));
                    rows.push(
                        h_flex()
                            .id(format!("workspace-item-{index}"))
                            .group(row_group.clone())
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(7.))
                            .cursor_pointer()
                            .when(active, |this| this.bg(rgb(palette.selected)).font_medium())
                            .when(!active, |this| this.hover(|s| s.bg(rgb(palette.hover))))
                            .on_click(move |_, _, cx| {
                                e_open.update(cx, |app, cx| {
                                    app.open_workspace(target.clone(), cx);
                                });
                            })
                            .child(Icon::new(Lucide::Folder).size(px(14.)).text_color(rgb(
                                if active {
                                    palette.primary
                                } else {
                                    palette.ink_subtle
                                },
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(ui_px(12.))
                                    .child(workspace_display_name(ws)),
                            )
                            .when(!active, |this| {
                                this.child(
                                    div()
                                        .invisible()
                                        .group_hover(row_group, |s| s.visible())
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            Button::new(format!("workspace-remove-{index}"))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(5.))
                                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                                .tooltip(lbl_remove)
                                                .accessibility_label(lbl_remove)
                                                .on_click(move |_, _, cx| {
                                                    e_rm.update(cx, |app, cx| {
                                                        app.remove_recent_workspace(&rm_target, cx);
                                                    });
                                                }),
                                        ),
                                )
                            })
                            .into_any_element(),
                    );
                }
                v_flex()
                    .gap(px(2.))
                    .child(render_section_header(
                        "sidebar-workspace-hdr".to_owned(),
                        ws_title.clone(),
                        None,
                        None,
                        palette,
                        None,
                    ))
                    .children(rows)
                    .into_any_element()
            }));
        }

        // 会话列表（分组或平铺）
        if grouped_active {
            let mut pinned_indices: Vec<usize> = display_indices
                .iter()
                .copied()
                .filter(|&index| self.task_index.is_pinned(&self.sessions[index].id))
                .collect();
            pinned_indices.sort_unstable();
            if !pinned_indices.is_empty() {
                let specs: Vec<SessionRowSpec> = pinned_indices
                    .iter()
                    .filter_map(|&index| self.build_session_row_spec(index, None, None, None, None))
                    .collect();
                let title = self.tr("sidebar.pinned").to_owned();
                let e_sec = entity.clone();
                sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                    let rows: Vec<AnyElement> = specs
                        .iter()
                        .cloned()
                        .map(|spec| {
                            render_session_row(spec, collapsed, palette, menu_labels, e_sec.clone())
                        })
                        .collect();
                    v_flex()
                        .gap(px(2.))
                        .when(!collapsed, |this| {
                            this.child(render_section_header(
                                "sidebar-pinned-hdr".to_owned(),
                                title.clone(),
                                Some(specs.len()),
                                None,
                                palette,
                                None,
                            ))
                        })
                        .children(rows)
                        .into_any_element()
                }));
            }

            let candidates: Vec<usize> = display_indices
                .iter()
                .copied()
                .filter(|&index| !self.task_index.is_pinned(&self.sessions[index].id))
                .collect();
            let workspace_key = self.task_index.workspace_path().to_owned();
            let rows = crate::task_groups::project_grouped_rows(
                &candidates,
                &self.groups,
                |&index| {
                    serde_json::to_string(&json!([workspace_key, self.sessions[index].id]))
                        .unwrap_or_default()
                },
                |_| true,
            );
            let mut ungrouped_indices = Vec::new();
            let lbl_up = self.tr("sidebar.move_up");
            let lbl_down = self.tr("sidebar.move_down");
            let lbl_rename = self.tr("topbar.menu.rename");
            let lbl_ungroup = self.tr("modal.projects.ungroup");
            let lbl_more = self.tr("sidebar.more_actions");

            for row in rows {
                match row {
                    crate::task_groups::GroupedRow::Group { group, tasks } => {
                        let task_ids: Vec<String> = tasks
                            .iter()
                            .filter_map(|&idx| self.sessions.get(idx).map(|s| s.id.clone()))
                            .collect();
                        let specs: Vec<SessionRowSpec> = tasks
                            .iter()
                            .enumerate()
                            .filter_map(|(pos, &index)| {
                                let prev =
                                    pos.checked_sub(1).and_then(|p| task_ids.get(p)).cloned();
                                let next = task_ids.get(pos + 1).cloned();
                                self.build_session_row_spec(
                                    index,
                                    search_hint(&self.sessions[index].id),
                                    Some(group.id.clone()),
                                    prev,
                                    next,
                                )
                            })
                            .collect();
                        let group_id = group.id.clone();
                        let group_title = group.title.clone();
                        let dot_hex = group_color_hex(&group.color);
                        let e_grp = entity.clone();
                        sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                            let gid_up = group_id.clone();
                            let gid_down = group_id.clone();
                            let gid_edit = group_id.clone();
                            let gid_ungroup = group_id.clone();
                            let e_menu = e_grp.clone();
                            let suffix = Button::new(format!("group-more-{group_id}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(5.))
                                .icon(Icon::new(Lucide::Ellipsis).size(px(14.)))
                                .tooltip(lbl_more)
                                .accessibility_label(lbl_more)
                                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                    let e1 = e_menu.clone();
                                    let e2 = e_menu.clone();
                                    let e3 = e_menu.clone();
                                    let e4 = e_menu.clone();
                                    let g1 = gid_up.clone();
                                    let g2 = gid_down.clone();
                                    let g3 = gid_edit.clone();
                                    let g4 = gid_ungroup.clone();
                                    menu.item(
                                        PopupMenuItem::new(lbl_up)
                                            .icon(Icon::new(Lucide::ArrowUp))
                                            .on_click(move |_, _, cx| {
                                                e1.update(cx, |app, cx| {
                                                    app.move_group_order(g1.clone(), -1, cx);
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(lbl_down)
                                            .icon(Icon::new(Lucide::ArrowDown))
                                            .on_click(move |_, _, cx| {
                                                e2.update(cx, |app, cx| {
                                                    app.move_group_order(g2.clone(), 1, cx);
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(lbl_rename)
                                            .icon(Icon::new(Lucide::Pencil))
                                            .on_click(move |_, window, cx| {
                                                e3.update(cx, |app, cx| {
                                                    app.begin_edit_group(g3.clone(), window, cx);
                                                });
                                            }),
                                    )
                                    .separator()
                                    .item(
                                        PopupMenuItem::new(lbl_ungroup)
                                            .icon(Icon::new(Lucide::Layers))
                                            .danger()
                                            .on_click(move |_, _, cx| {
                                                e4.update(cx, |app, cx| {
                                                    app.ungroup_tasks(g4.clone(), cx);
                                                });
                                            }),
                                    )
                                })
                                .into_any_element();
                            let item_rows: Vec<AnyElement> = specs
                                .iter()
                                .cloned()
                                .map(|spec| {
                                    render_session_row(
                                        spec,
                                        collapsed,
                                        palette,
                                        menu_labels,
                                        e_grp.clone(),
                                    )
                                })
                                .collect();
                            v_flex()
                                .gap(px(2.))
                                .when(!collapsed, |this| {
                                    this.child(render_section_header(
                                        format!("sidebar-group-{group_id}"),
                                        group_title.clone(),
                                        Some(specs.len()),
                                        Some(dot_hex),
                                        palette,
                                        Some(suffix),
                                    ))
                                })
                                .children(item_rows)
                                .into_any_element()
                        }));
                    }
                    crate::task_groups::GroupedRow::Task { task: index } => {
                        ungrouped_indices.push(index);
                    }
                }
            }

            if !ungrouped_indices.is_empty() {
                let specs: Vec<SessionRowSpec> = ungrouped_indices
                    .iter()
                    .filter_map(|&index| {
                        self.build_session_row_spec(
                            index,
                            search_hint(&self.sessions[index].id),
                            None,
                            None,
                            None,
                        )
                    })
                    .collect();
                let title = self.tr("sidebar.ungrouped").to_owned();
                let e_ung = entity.clone();
                sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                    let rows: Vec<AnyElement> = specs
                        .iter()
                        .cloned()
                        .map(|spec| {
                            render_session_row(spec, collapsed, palette, menu_labels, e_ung.clone())
                        })
                        .collect();
                    v_flex()
                        .gap(px(2.))
                        .when(!collapsed, |this| {
                            this.child(render_section_header(
                                "sidebar-ungrouped-hdr".to_owned(),
                                title.clone(),
                                Some(specs.len()),
                                None,
                                palette,
                                None,
                            ))
                        })
                        .children(rows)
                        .into_any_element()
                }));
            }
        } else {
            display_indices.sort_by_key(|&index| {
                (!self.task_index.is_pinned(&self.sessions[index].id), index)
            });
            let specs: Vec<SessionRowSpec> = display_indices
                .iter()
                .filter_map(|&index| {
                    self.build_session_row_spec(
                        index,
                        search_hint(&self.sessions[index].id),
                        None,
                        None,
                        None,
                    )
                })
                .collect();
            let header_title = if self.session_filter != SessionFilter::All {
                format!(
                    "{} · {}",
                    self.tr("sidebar.sessions"),
                    self.session_filter.label()
                )
            } else {
                self.tr("sidebar.sessions").to_owned()
            };
            let is_archived_filter = self.session_filter == SessionFilter::Archived;
            let lbl_del_arch = self.tr("sidebar.delete_all_archived");
            let e_flat = entity.clone();
            sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                let suffix = is_archived_filter.then(|| {
                    let e_del = e_flat.clone();
                    Button::new("delete-all-archived-open")
                        .ghost()
                        .xsmall()
                        .compact()
                        .rounded(px(5.))
                        .icon(Icon::new(Lucide::Trash).size(px(13.)))
                        .tooltip(lbl_del_arch)
                        .accessibility_label(lbl_del_arch)
                        .disabled(archived_session_count == 0 || delete_archived_busy)
                        .on_click(move |_, _, cx| {
                            e_del.update(cx, |app, cx| app.request_delete_all_archived(cx));
                        })
                        .into_any_element()
                });
                let rows: Vec<AnyElement> = specs
                    .iter()
                    .cloned()
                    .map(|spec| {
                        render_session_row(spec, collapsed, palette, menu_labels, e_flat.clone())
                    })
                    .collect();
                v_flex()
                    .gap(px(2.))
                    .when(!collapsed, |this| {
                        this.child(render_section_header(
                            "sidebar-sessions-hdr".to_owned(),
                            header_title.clone(),
                            Some(visible_session_count),
                            None,
                            palette,
                            suffix,
                        ))
                    })
                    .children(rows)
                    .into_any_element()
            }));
        }

        // Worktree 创建记录
        let creations: Vec<(String, String, bool, bool)> = self
            .worktree_creations
            .iter()
            .filter(|creation| {
                crate::worktree::same_path_resolved(
                    Path::new(creation.workspace_path.as_str()),
                    &self.workspace,
                )
            })
            .map(|creation| {
                (
                    creation.id.clone(),
                    creation_sidebar_label(creation),
                    self.worktree_active_creation.as_deref() == Some(creation.id.as_str()),
                    creation.phase == CreationPhase::Failed,
                )
            })
            .collect();
        if !creations.is_empty() {
            let wt_title = self.tr("sidebar.worktree_creations").to_owned();
            let e_wt = entity.clone();
            sections.push(FolioSidebarSection::new(move |collapsed, _, _| {
                if collapsed {
                    return div().into_any_element();
                }
                let rows: Vec<AnyElement> = creations
                    .iter()
                    .map(|(id, label, active, failed)| {
                        let id_click = id.clone();
                        let e_click = e_wt.clone();
                        h_flex()
                            .id(format!("worktree-creation-{id}"))
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .when(*active, |this| this.bg(rgb(palette.selected)).font_medium())
                            .when(!*active, |this| this.hover(|s| s.bg(rgb(palette.hover))))
                            .on_click(move |_, _, cx| {
                                e_click.update(cx, |app, cx| {
                                    app.view_worktree_creation(id_click.clone(), cx);
                                });
                            })
                            .child(Icon::new(Lucide::FolderGit2).size(px(14.)).text_color(rgb(
                                if *failed {
                                    palette.error
                                } else {
                                    palette.brand
                                },
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(ui_px(12.))
                                    .child(label.clone()),
                            )
                            .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(rgb(
                                if *failed {
                                    palette.error
                                } else {
                                    palette.primary
                                },
                            )))
                            .into_any_element()
                    })
                    .collect();
                v_flex()
                    .gap(px(2.))
                    .child(render_section_header(
                        "sidebar-wt-hdr".to_owned(),
                        wt_title.clone(),
                        Some(creations.len()),
                        None,
                        palette,
                        None,
                    ))
                    .children(rows)
                    .into_any_element()
            }));
        }

        let mut filter_buttons: Vec<AnyElement> = Vec::new();
        for filter in SessionFilter::ALL {
            let active = self.session_filter == filter;
            let button = Button::new(format!("session-filter-{}", filter.label()))
                .xsmall()
                .compact()
                .rounded(px(6.))
                .label(filter.label());
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost().text_color(rgb(palette.ink_subtle))
            };
            filter_buttons.push(
                button
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session_filter = filter;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let group_toggle = Button::new("session-grouped-view-toggle")
            .xsmall()
            .compact()
            .rounded(px(6.))
            .icon(Icon::new(Lucide::Layers).size(px(13.)))
            .tooltip(self.tr("sidebar.group_view"))
            .accessibility_label(self.tr("sidebar.group_view"));
        let group_toggle = if self.grouped_view_enabled {
            group_toggle
                .secondary()
                .bg(rgb(palette.selected))
                .text_color(rgb(palette.primary))
        } else {
            group_toggle.ghost().text_color(rgb(palette.ink_subtle))
        };
        filter_buttons.push(
            group_toggle
                .on_click(cx.listener(|this, _, _, cx| {
                    this.grouped_view_enabled = !this.grouped_view_enabled;
                    cx.notify();
                }))
                .into_any_element(),
        );

        let sidebar = Sidebar::new("nibi-sidebar")
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(sidebar_collapsed)
            .w(px(256.))
            .bg(rgb(palette.sidebar))
            .header(
                SidebarHeader::new().child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size_7()
                                        .flex_shrink_0()
                                        .rounded(px(8.))
                                        .bg(rgb(palette.primary))
                                        .text_color(rgb(palette.primary_foreground))
                                        .child(
                                            Icon::default()
                                                .path(crate::nibi_icons::BIRD_MARK)
                                                .size(px(16.))
                                                .text_color(rgb(palette.primary_foreground)),
                                        ),
                                )
                                .when(!sidebar_collapsed, |this| {
                                    this.child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .font_family(theme::font_display())
                                                    .font_semibold()
                                                    .text_size(ui_px(15.))
                                                    .whitespace_nowrap()
                                                    .child("NIBI"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(ui_px(10.5))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(self.tr("sidebar.native_shell")),
                                            ),
                                    )
                                    .child(
                                        Button::new("new-session")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(7.))
                                            .bg(rgb(palette.card))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .icon(Icon::new(Lucide::Plus).size(px(14.)))
                                            .tooltip(self.tr("sidebar.new_task"))
                                            .accessibility_label(self.tr("sidebar.new_task"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_new_session(cx);
                                            })),
                                    )
                                }),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .px_1()
                                    .py(px(2.))
                                    .rounded(px(8.))
                                    .bg(rgb(palette.surface))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .child(
                                        Button::new("subagent-panel-toggle")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(6.))
                                            .icon(Icon::new(Lucide::Bot).size(px(14.)))
                                            .tooltip(self.tr("sidebar.subagents"))
                                            .accessibility_label(self.tr("sidebar.subagents"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_subagent_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("attachment-panel-toggle")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(6.))
                                            .icon(Icon::new(Lucide::FileText).size(px(14.)))
                                            .tooltip(self.tr("sidebar.attachments"))
                                            .accessibility_label(self.tr("sidebar.attachments"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_attachment_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("artifact-panel-toggle")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(6.))
                                            .icon(Icon::new(Lucide::File).size(px(14.)))
                                            .tooltip(self.tr("sidebar.artifacts"))
                                            .accessibility_label(self.tr("sidebar.artifacts"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_artifact_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-panel-toggle")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(6.))
                                            .icon(Icon::new(IconName::Network).size(px(14.)))
                                            .tooltip(self.tr("sidebar.workflows"))
                                            .accessibility_label(self.tr("sidebar.workflows"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_workflow_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("automations-view-sidebar-toggle")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(6.))
                                            .icon(Icon::new(Lucide::Inbox).size(px(14.)))
                                            .tooltip(self.tr("sidebar.automations"))
                                            .accessibility_label(self.tr("sidebar.automations"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_automations_view(cx);
                                            })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py(px(2.))
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(px(13.))
                                            .text_color(rgb(palette.ink_subtle)),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Textarea::new(&self.session_search)
                                                .aria_label(self.tr("a11y.session_search"))
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(26.)),
                                        ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .children(filter_buttons),
                            )
                        }),
                ),
            )
            .children(sections)
            .footer(
                SidebarFooter::new().child(
                    div()
                        .w_full()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(palette.border))
                        .child(if sidebar_collapsed {
                            v_flex()
                                .w_full()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("sidebar-terminal-toggle")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(6.))
                                        .icon(Icon::new(Lucide::SquareTerminal).size(px(14.)))
                                        .tooltip(self.tr("sidebar.terminal"))
                                        .accessibility_label(self.tr("sidebar.terminal"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_side_terminal(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("sidebar-browser-toggle")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(6.))
                                        .icon(Icon::new(Lucide::Globe).size(px(14.)))
                                        .tooltip(self.tr("sidebar.browser"))
                                        .accessibility_label(self.tr("sidebar.browser"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_browser_panel(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("account-panel-toggle")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(6.))
                                        .icon(Icon::new(IconName::CircleUser).size(px(14.)))
                                        .tooltip(self.tr("sidebar.account"))
                                        .accessibility_label(self.tr("sidebar.account"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_account_panel(cx);
                                        })),
                                )
                                .into_any_element()
                        } else {
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    h_flex()
                                        .id("workspace-switcher")
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .px_1p5()
                                        .py_1()
                                        .rounded(px(7.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(rgb(palette.hover)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace_menu_open = !this.workspace_menu_open;
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(Lucide::Folder)
                                                .size(px(14.))
                                                .text_color(rgb(palette.primary)),
                                        )
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .font_medium()
                                                        .text_size(ui_px(12.))
                                                        .text_color(rgb(palette.ink))
                                                        .child(workspace_name.to_owned()),
                                                )
                                                .child(
                                                    div()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .font_family(theme::font_mono())
                                                        .text_size(ui_px(9.5))
                                                        .text_color(rgb(palette.ink_subtle))
                                                        .child(kernel_footer),
                                                ),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .items_center()
                                        .gap(px(2.))
                                        .child(
                                            Button::new("sidebar-terminal-toggle")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(6.))
                                                .icon(
                                                    Icon::new(Lucide::SquareTerminal).size(px(14.)),
                                                )
                                                .tooltip(self.tr("sidebar.terminal"))
                                                .accessibility_label(self.tr("sidebar.terminal"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.toggle_side_terminal(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("sidebar-browser-toggle")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(6.))
                                                .icon(Icon::new(Lucide::Globe).size(px(14.)))
                                                .tooltip(self.tr("sidebar.browser"))
                                                .accessibility_label(self.tr("sidebar.browser"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.toggle_browser_panel(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("account-panel-toggle")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(6.))
                                                .icon(Icon::new(IconName::CircleUser).size(px(14.)))
                                                .tooltip(self.tr("sidebar.account"))
                                                .accessibility_label(self.tr("sidebar.account"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_account_panel(cx);
                                                })),
                                        ),
                                )
                                .into_any_element()
                        }),
                ),
            );

        sidebar.into_any_element()
    }
}

fn creation_sidebar_label(creation: &ManagedWorktreeCreation) -> String {
    let base = creation
        .prompt_text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| truncate_chars(text.lines().next().unwrap_or_default().trim(), 32))
        .unwrap_or_else(|| "Worktree".to_owned());
    if creation.phase == CreationPhase::Failed {
        format!("{base} · !")
    } else {
        base
    }
}

pub(super) fn group_color_hex(color: &str) -> u32 {
    match color {
        "red" => 0xdc2626,
        "orange" => 0xea580c,
        "yellow" => 0xca8a04,
        "green" => 0x16a34a,
        "blue" => 0x2563eb,
        "purple" => 0x7c3aed,
        _ => 0x9ca3af,
    }
}
