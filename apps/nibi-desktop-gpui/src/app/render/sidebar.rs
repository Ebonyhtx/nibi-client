//! 可折叠侧边栏、分组/置顶/归档/搜索列表、拖拽落点与工作区切换 footer。

use crate::app::*;

impl NibiDesktopApp {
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
        let mut grouped_sections: Vec<SidebarGroup<SidebarMenu>> = Vec::new();
        let mut flat_session_items: Vec<SidebarMenuItem> = Vec::new();
        if grouped_active {
            let mut pinned_indices: Vec<usize> = display_indices
                .iter()
                .copied()
                .filter(|&index| self.task_index.is_pinned(&self.sessions[index].id))
                .collect();
            pinned_indices.sort_unstable();
            if !pinned_indices.is_empty() {
                let items: Vec<SidebarMenuItem> = pinned_indices
                    .iter()
                    .map(|&index| self.session_menu_item(index, None, cx))
                    .collect();
                grouped_sections.push(
                    SidebarGroup::new(format!("置顶 · {}", items.len()))
                        .child(SidebarMenu::new().children(items)),
                );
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
            for row in rows {
                match row {
                    crate::task_groups::GroupedRow::Group { group, tasks } => {
                        let task_count = tasks.len();
                        let group_id = group.id.clone();
                        let edit_group_id = group_id.clone();
                        let ungroup_id = group_id.clone();
                        let up_group_id = group_id.clone();
                        let down_group_id = group_id.clone();
                        let entity = cx.entity();
                        let suffix_entity = entity.clone();
                        let suffix_group_id = group_id.clone();
                        let mut items: Vec<SidebarMenuItem> = tasks
                            .into_iter()
                            .map(|index| {
                                self.session_menu_item(
                                    index,
                                    search_hint(&self.sessions[index].id),
                                    cx,
                                )
                            })
                            .collect();
                        if items.is_empty() {
                            items.push(SidebarMenuItem::new("（空分组）").disable(true));
                        }
                        let label = format!("{} · {}", group.title, task_count);
                        grouped_sections.push(
                            SidebarGroup::new(label)
                                .suffix(move |_, _| {
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            Button::new(format!("group-up-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("↑")
                                                .on_click({
                                                    let id = up_group_id.clone();
                                                    let entity = entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.move_group_order(
                                                                id.clone(),
                                                                -1,
                                                                cx,
                                                            );
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-down-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("↓")
                                                .on_click({
                                                    let id = down_group_id.clone();
                                                    let entity = entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.move_group_order(id.clone(), 1, cx);
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-edit-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("改")
                                                .on_click({
                                                    let id = edit_group_id.clone();
                                                    let entity = suffix_entity.clone();
                                                    move |_, window, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.begin_edit_group(
                                                                id.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        });
                                                    }
                                                }),
                                        )
                                        .child(
                                            Button::new(format!("group-ungroup-{suffix_group_id}"))
                                                .ghost()
                                                .compact()
                                                .label("解除")
                                                .on_click({
                                                    let id = ungroup_id.clone();
                                                    let entity = suffix_entity.clone();
                                                    move |_, _, cx| {
                                                        entity.update(cx, |app, cx| {
                                                            app.ungroup_tasks(id.clone(), cx);
                                                        });
                                                    }
                                                }),
                                        )
                                        .into_any_element()
                                })
                                .child(SidebarMenu::new().children(items)),
                        );
                    }
                    crate::task_groups::GroupedRow::Task { task: index } => {
                        ungrouped_indices.push(index);
                    }
                }
            }
            if !ungrouped_indices.is_empty() {
                let items: Vec<SidebarMenuItem> = ungrouped_indices
                    .iter()
                    .map(|&index| {
                        self.session_menu_item(index, search_hint(&self.sessions[index].id), cx)
                    })
                    .collect();
                grouped_sections.push(
                    SidebarGroup::new(format!("未分组 · {}", items.len()))
                        .child(SidebarMenu::new().children(items)),
                );
            }
        } else {
            display_indices.sort_by_key(|&index| {
                (!self.task_index.is_pinned(&self.sessions[index].id), index)
            });
            flat_session_items = display_indices
                .iter()
                .map(|&index| {
                    self.session_menu_item(index, search_hint(&self.sessions[index].id), cx)
                })
                .collect();
        }

        let mut workspace_items = Vec::new();
        if self.workspace_menu_open {
            let entity = cx.entity();
            workspace_items.push(
                SidebarMenuItem::new("打开文件夹…")
                    .id("workspace-open-folder")
                    .icon(IconName::Folder)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_workspace_directory(cx);
                    })),
            );
            workspace_items.push(
                SidebarMenuItem::new("项目与分组…")
                    .id("workspace-organization-panel")
                    .icon(IconName::Settings)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.workspace_menu_open = false;
                        if !this.projects_panel_open {
                            this.toggle_organization_panel(window, cx);
                        } else {
                            cx.notify();
                        }
                    })),
            );
            workspace_items.push(
                SidebarMenuItem::new("Worktrees…")
                    .id("workspace-worktrees")
                    .icon(IconName::Folder)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_worktree_panel_for_current_project(cx);
                    })),
            );
            for (index, workspace) in self.workspaces.iter().enumerate() {
                let active = workspace == &self.workspace;
                let target = workspace.clone();
                let mut item = SidebarMenuItem::new(workspace_display_name(workspace))
                    .id(format!("workspace-item-{index}"))
                    .icon(IconName::Folder)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_workspace(target.clone(), cx);
                    }));
                if !active {
                    let remove_target = workspace.clone();
                    let entity = entity.clone();
                    item = item.suffix(move |_window, _cx| {
                        Button::new(format!("workspace-remove-{index}"))
                            .ghost()
                            .compact()
                            .label("移除")
                            .tooltip("从最近打开中移除")
                            .on_click({
                                let remove_target = remove_target.clone();
                                let entity = entity.clone();
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    entity.update(cx, |this, cx| {
                                        this.remove_recent_workspace(&remove_target, cx);
                                    });
                                }
                            })
                    });
                }
                workspace_items.push(item);
            }
        }

        let mut filter_buttons: Vec<AnyElement> = Vec::new();
        for filter in SessionFilter::ALL {
            let active = self.session_filter == filter;
            let button = Button::new(format!("session-filter-{}", filter.label()))
                .compact()
                .label(filter.label());
            let button = if active {
                button
                    .secondary()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.ink))
            } else {
                button.ghost()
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

        let grouped_view_active = self.grouped_view_enabled;
        let group_toggle = Button::new("session-grouped-view-toggle")
            .compact()
            .label("分组")
            .tooltip("按分组显示会话（可拖拽排序）");
        let group_toggle = if grouped_view_active {
            group_toggle
                .secondary()
                .bg(rgb(palette.accent))
                .text_color(rgb(palette.ink))
        } else {
            group_toggle.ghost()
        };
        filter_buttons.push(
            group_toggle
                .on_click(cx.listener(|this, _, _, cx| {
                    this.grouped_view_enabled = !this.grouped_view_enabled;
                    cx.notify();
                }))
                .into_any_element(),
        );

        let mut sidebar = Sidebar::new("nibi-sidebar")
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
                                        .rounded(px(7.))
                                        .bg(rgb(palette.brand))
                                        .text_color(rgb(palette.primary_foreground))
                                        .child(Icon::new(IconName::GalleryVerticalEnd)),
                                )
                                .when(!sidebar_collapsed, |this| {
                                    this.child(
                                        v_flex()
                                            .flex_1()
                                            .overflow_hidden()
                                            .child(div().font_bold().child("NIBI"))
                                            .child(
                                                div()
                                                    .text_size(ui_px(11.))
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(self.tr("sidebar.native_shell")),
                                            ),
                                    )
                                    .child(
                                        Button::new("new-session")
                                            .ghost()
                                            .icon(IconName::Plus)
                                            .tooltip(self.tr("sidebar.new_task"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_new_session(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("subagent-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Bot)
                                            .tooltip(self.tr("sidebar.subagents"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_subagent_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("attachment-panel-toggle")
                                            .ghost()
                                            .icon(IconName::FileText)
                                            .tooltip(self.tr("sidebar.attachments"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_attachment_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("artifact-panel-toggle")
                                            .ghost()
                                            .icon(IconName::File)
                                            .tooltip(self.tr("sidebar.artifacts"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_artifact_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("workflow-panel-toggle")
                                            .ghost()
                                            .icon(IconName::Network)
                                            .tooltip(self.tr("sidebar.workflows"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_workflow_panel(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("automations-view-sidebar-toggle")
                                            .ghost()
                                            .icon(IconName::Inbox)
                                            .tooltip(self.tr("sidebar.automations"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_automations_view(cx);
                                            })),
                                    )
                                }),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .px_2()
                                    .py_1()
                                    .child(
                                        Textarea::new(&self.session_search)
                                            .aria_label(self.tr("a11y.session_search"))
                                            .appearance(false)
                                            .bordered(false)
                                            .h(px(30.)),
                                    ),
                            )
                            .child(h_flex().w_full().gap_1().children(filter_buttons))
                        }),
                ),
            );
        if !workspace_items.is_empty() {
            sidebar = sidebar.child(
                SidebarGroup::new(self.tr("sidebar.workspace"))
                    .child(SidebarMenu::new().children(workspace_items)),
            );
        }
        let session_header = if self.session_filter != SessionFilter::All {
            format!(
                "会话 · {} · {visible_session_count}/{}",
                self.session_filter.label(),
                self.sessions.len()
            )
        } else if search_query.is_empty() {
            format!("会话 · {}", self.sessions.len())
        } else {
            format!("会话 · {visible_session_count}/{}", self.sessions.len())
        };
        if grouped_active {
            sidebar = sidebar.children(grouped_sections);
        } else {
            let mut session_group = SidebarGroup::new(session_header)
                .child(SidebarMenu::new().children(flat_session_items));
            if self.session_filter == SessionFilter::Archived {
                let entity = cx.entity();
                session_group = session_group.suffix(move |_, _| {
                    Button::new("delete-all-archived-open")
                        .ghost()
                        .compact()
                        .label("删除全部归档…")
                        .disabled(archived_session_count == 0 || delete_archived_busy)
                        .on_click({
                            let entity = entity.clone();
                            move |_, _, cx| {
                                entity.update(cx, |app, cx| {
                                    app.request_delete_all_archived(cx);
                                });
                            }
                        })
                        .into_any_element()
                });
            }
            sidebar = sidebar.child(session_group);
        }
        let creation_items: Vec<SidebarMenuItem> = self
            .worktree_creations
            .iter()
            .filter(|creation| {
                crate::worktree::same_path_resolved(
                    Path::new(creation.workspace_path.as_str()),
                    &self.workspace,
                )
            })
            .map(|creation| {
                let id = creation.id.clone();
                let active = self.worktree_active_creation.as_deref() == Some(creation.id.as_str());
                SidebarMenuItem::new(creation_sidebar_label(creation))
                    .id(format!("worktree-creation-{}", creation.id))
                    .icon(IconName::Folder)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view_worktree_creation(id.clone(), cx);
                    }))
            })
            .collect();
        if !creation_items.is_empty() {
            sidebar = sidebar.child(
                SidebarGroup::new(format!("Worktree 创建 · {}", creation_items.len()))
                    .child(SidebarMenu::new().children(creation_items)),
            );
        }
        let sidebar = sidebar.footer(
            SidebarFooter::new().child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("sidebar-terminal-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::SquareTerminal)
                            .tooltip(self.tr("sidebar.terminal"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_side_terminal(window, cx);
                            })),
                    )
                    .child(
                        Button::new("sidebar-browser-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::Globe)
                            .tooltip(self.tr("sidebar.browser"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_browser_panel(window, cx);
                            })),
                    )
                    .child(
                        Button::new("account-panel-toggle")
                            .ghost()
                            .compact()
                            .icon(IconName::CircleUser)
                            .tooltip(self.tr("sidebar.account"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_account_panel(cx);
                            })),
                    )
                    .when(!sidebar_collapsed, |this| {
                        this.child(
                            v_flex()
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    Button::new("workspace-switcher")
                                        .ghost()
                                        .icon(IconName::Folder)
                                        .label(workspace_name.to_owned())
                                        .tooltip(self.tr("sidebar.workspace_switch"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.workspace_menu_open = !this.workspace_menu_open;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(kernel_footer),
                                ),
                        )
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
        .unwrap_or_else(|| "分叉任务".to_owned());
    if creation.phase == CreationPhase::Failed {
        format!("{base} · 失败")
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
