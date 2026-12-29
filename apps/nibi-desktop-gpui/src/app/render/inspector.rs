//! 右侧 4px 可拖拽分隔检查器分栏（文件 / Git / 变更）与浏览器/侧栏终端覆盖层。

use super::artifacts::{format_relative_age, render_attachment_preview_body};
use crate::app::*;

pub(super) const INSPECTOR_DEFAULT_WIDTH: f32 = 420.0;
pub(super) const INSPECTOR_MIN_WIDTH: f32 = 320.0;
pub(super) const INSPECTOR_MAX_WIDTH: f32 = 680.0;
pub(super) const CENTRAL_MIN_WIDTH: f32 = 360.0;
pub(in crate::app) const NARROW_BREAKPOINT_PX: f32 = 960.0;

/// 计算当前视口下合法的右侧检查器宽度（默认 420px，区间 320..=680px，并为中央列保底）。
pub(super) fn clamp_inspector_width(desired: f32, viewport_width: f32) -> f32 {
    let desired = if desired.is_finite() {
        desired
    } else {
        INSPECTOR_DEFAULT_WIDTH
    };
    let dynamic_max =
        (viewport_width - CENTRAL_MIN_WIDTH).clamp(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH);
    desired.clamp(INSPECTOR_MIN_WIDTH, dynamic_max)
}

/// 纯函数判定窄屏检查器抽屉是否打开，供 WebView2 airspace 门禁与 `Escape` 处理共用。
pub(in crate::app) fn is_narrow_inspector_drawer_open(
    viewport_width: f32,
    file_panel_open: bool,
    git_panel_open: bool,
    changes_panel_open: bool,
) -> bool {
    viewport_width < NARROW_BREAKPOINT_PX
        && (file_panel_open || git_panel_open || changes_panel_open)
}

impl NibiDesktopApp {
    pub(super) fn begin_inspector_resize_drag(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.inspector_resizing = true;
        self.inspector_drag_origin_x = f32::from(event.position.x);
        self.inspector_drag_origin_width = self.inspector_width_px;
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn handle_inspector_resize_drag(
        &mut self,
        event: &MouseMoveEvent,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.inspector_resizing {
            return;
        }
        let current_x = f32::from(event.position.x);
        let delta = self.inspector_drag_origin_x - current_x;
        let next = clamp_inspector_width(
            self.inspector_drag_origin_width + delta,
            f32::from(viewport.width),
        );
        if (next - self.inspector_width_px).abs() > 0.5 {
            self.inspector_width_px = next;
            cx.notify();
        }
    }

    pub(super) fn end_inspector_resize_drag(&mut self, cx: &mut Context<Self>) {
        if self.inspector_resizing {
            self.inspector_resizing = false;
            cx.notify();
        }
    }

    pub(super) fn render_inspector_overlays(
        &mut self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let side_terminal_overlay: Option<AnyElement> = self.terminal_side_open.then(|| {
            let focused = self.terminal_side_focus.is_focused(window);
            self.render_side_terminal(focused, cx)
        });
        let browser_panel_overlay: Option<AnyElement> = self
            .browser_panel_open
            .then(|| self.render_browser_panel(palette, window, cx));
        (side_terminal_overlay, browser_panel_overlay)
    }

    /// 渲染右侧检查器面板：宽屏返回停靠列（含 4px 透明热区 + 2px 指示条），窄屏返回覆盖式抽屉。
    pub(super) fn render_inspector_pane(
        &self,
        palette: theme::Palette,
        viewport_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let draft_mode = self.draft_mode;
        let render_now = now_millis();
        let status_text = String::new();
        let _ = &status_text;
        let file_panel = self.render_file_panel(palette, window, cx);
        let git_panel = self.render_git_panel(palette, render_now, &status_text, window, cx);
        let changes_panel = self.render_changes_panel(palette, draft_mode, cx);

        let mut panels: Vec<AnyElement> = Vec::new();
        if let Some(p) = file_panel {
            panels.push(p);
        }
        if let Some(p) = git_panel {
            panels.push(p);
        }
        if let Some(p) = changes_panel {
            panels.push(p);
        }
        if panels.is_empty() {
            return (None, None);
        }

        let tab_btn = |id: &'static str, key: &'static str, active: bool| -> Button {
            let mut btn = Button::new(id).compact().label(self.tr(key));
            btn = if active {
                btn.secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            } else {
                btn.ghost()
            };
            btn
        };

        let header = h_flex()
            .id("inspector-header")
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                tab_btn(
                    "inspector-tab-files",
                    "topbar.inspector.files",
                    self.file_panel_open,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_file_panel(window, cx);
                })),
            )
            .child(
                tab_btn(
                    "inspector-tab-git",
                    "topbar.inspector.git",
                    self.git_panel_open,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_git_panel(cx);
                })),
            )
            .child(
                tab_btn(
                    "inspector-tab-changes",
                    "topbar.inspector.changes",
                    self.changes_panel_open,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_changes_panel(cx);
                })),
            )
            .child(div().flex_1())
            .child(
                Button::new("inspector-close")
                    .ghost()
                    .compact()
                    .label(self.tr("common.close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.file_panel_open = false;
                        this.git_panel_open = false;
                        this.changes_panel_open = false;
                        this.git_branch_menu_open = false;
                        cx.notify();
                    })),
            );

        let body = v_flex()
            .id("inspector-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .p_3()
            .children(panels);

        if viewport_width < NARROW_BREAKPOINT_PX {
            let drawer_width = (viewport_width - 32.0).clamp(280.0, INSPECTOR_DEFAULT_WIDTH);
            let drawer = div()
                .id("inspector-drawer-backdrop")
                .absolute()
                .inset_0()
                .bg(rgba(0x00000040))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.file_panel_open = false;
                        this.git_panel_open = false;
                        this.changes_panel_open = false;
                        this.git_branch_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    v_flex()
                        .id("inspector-pane")
                        .role(Role::Region)
                        .aria_label(self.tr("topbar.inspector.files"))
                        .occlude()
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .w(px(drawer_width))
                        .border_l_1()
                        .border_color(rgb(palette.border_strong))
                        .bg(rgb(palette.card))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(header)
                        .child(body),
                )
                .into_any_element();
            return (None, Some(drawer));
        }

        let width = clamp_inspector_width(self.inspector_width_px, viewport_width);
        let resizing = self.inspector_resizing;
        let indicator = div()
            .w(px(2.))
            .h_full()
            .bg(if resizing {
                rgb(palette.primary)
            } else {
                rgba(0x00000000)
            })
            .when(!resizing, |this| {
                this.group_hover("inspector-resize-group", move |style| {
                    style.bg(rgb(palette.border_strong))
                })
            });
        let handle = div()
            .id("inspector-resize-handle")
            .group("inspector-resize-group")
            .role(Role::Splitter)
            .aria_label(self.tr("topbar.inspector.files"))
            .w(px(4.))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.begin_inspector_resize_drag(event, cx);
                }),
            )
            .child(indicator);

        let docked = h_flex()
            .h_full()
            .flex_shrink_0()
            .child(handle)
            .child(
                v_flex()
                    .id("inspector-pane")
                    .role(Role::Region)
                    .aria_label(self.tr("topbar.inspector.files"))
                    .w(px(width))
                    .h_full()
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(header)
                    .child(body),
            )
            .into_any_element();
        (Some(docked), None)
    }

    fn render_file_panel(
        &self,
        palette: theme::Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let file_panel: Option<AnyElement> = if self.file_panel_open {
            let relative_dir = files::relative_label(&self.file_current_dir, &self.workspace);
            let can_go_up =
                files::parent_directory(&self.file_current_dir, &self.workspace).is_some();
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.file_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.file_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            let file_query = self.file_search.read(cx).value().trim().to_owned();
            let mut rows: Vec<AnyElement> = Vec::new();
            if !file_query.is_empty() {
                if self.file_search_loading {
                    rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在搜索工作区文件…")
                            .into_any_element(),
                    );
                } else if let Some(results) = self.file_search_results.clone() {
                    if results.is_empty() {
                        rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("没有匹配的工作区文件。")
                                .into_any_element(),
                        );
                    }
                    for (index, entry) in results.iter().take(100).enumerate() {
                        let entry_for_click = entry.clone();
                        rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    Icon::new(if entry.is_dir {
                                        IconName::Folder
                                    } else {
                                        IconName::File
                                    })
                                    .size_4()
                                    .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(entry.relative.clone()),
                                )
                                .child(
                                    Button::new(format!("file-search-result-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if entry.is_dir { "进入" } else { "打开" })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_workspace_search_entry(
                                                entry_for_click.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .into_any_element(),
                        );
                    }
                    if results.len() > 100 {
                        rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("… 仅显示前 100 条（共 {} 条）", results.len()))
                                .into_any_element(),
                        );
                    }
                }
            } else if self.file_entries.is_empty() {
                rows.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前目录为空。")
                        .into_any_element(),
                );
            } else {
                for (index, entry) in self.file_entries.iter().enumerate() {
                    let path = entry.path.clone();
                    let is_selected = self
                        .file_selected
                        .as_ref()
                        .is_some_and(|(selected, _)| selected == &entry.path);
                    let is_renaming = self
                        .file_rename_path
                        .as_ref()
                        .is_some_and(|rename| rename == &entry.path);
                    let is_delete_confirm = self
                        .file_delete_confirm_path
                        .as_ref()
                        .is_some_and(|pending| pending == &entry.path);
                    let mut action_buttons: Vec<AnyElement> = Vec::new();
                    if is_renaming {
                        action_buttons.push(
                            Button::new(format!("file-rename-confirm-{index}"))
                                .primary()
                                .compact()
                                .label("确定")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_rename_file(window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-rename-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_rename_file(cx);
                                }))
                                .into_any_element(),
                        );
                    } else if is_delete_confirm {
                        let path_for_delete = path.clone();
                        action_buttons.push(
                            Button::new(format!("file-delete-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_file_entry(path_for_delete.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-delete-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.file_delete_confirm_path = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        let path_for_open = path.clone();
                        let path_for_rename = path.clone();
                        let path_for_delete = path.clone();
                        action_buttons.push(
                            Button::new(format!("file-entry-{index}"))
                                .ghost()
                                .compact()
                                .label(if entry.is_dir { "进入" } else { "预览" })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if path_for_open.is_dir() {
                                        this.enter_file_directory(path_for_open.clone(), cx);
                                    } else {
                                        this.select_file(path_for_open.clone(), window, cx);
                                    }
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-entry-rename-{index}"))
                                .ghost()
                                .compact()
                                .label("改名")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_rename_file(path_for_rename.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                        action_buttons.push(
                            Button::new(format!("file-entry-delete-{index}"))
                                .ghost()
                                .compact()
                                .label("删除")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_file_entry(path_for_delete.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                    }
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
                                Icon::new(if entry.is_dir {
                                    IconName::Folder
                                } else {
                                    IconName::File
                                })
                                .size_4()
                                .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .when(is_renaming, |this| {
                                        this.child(
                                            div()
                                                .rounded(px(8.))
                                                .border_1()
                                                .border_color(rgb(palette.border))
                                                .bg(rgb(palette.paper))
                                                .px_2()
                                                .py_1()
                                                .child(
                                                    Textarea::new(&self.file_rename_input)
                                                        .appearance(false)
                                                        .bordered(false)
                                                        .h(px(28.)),
                                                ),
                                        )
                                    })
                                    .when(!is_renaming, |this| {
                                        this.child(
                                            div()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_bold()
                                                .child(entry.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(entry.size_label()),
                                        )
                                    }),
                            )
                            .children(action_buttons)
                            .into_any_element(),
                    );
                }
            }
            sections.push(
                div()
                    .id("file-entries-scroll")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .child(v_flex().gap_2().children(rows))
                    .into_any_element(),
            );
            if let Some((path, preview)) = self.file_selected.clone() {
                let relative_path = files::relative_label(&path, &self.workspace);
                let caption = preview.preview.caption();
                let can_edit = preview.editable && !self.file_editing;
                if let Some((start, end)) = self.file_line_focus {
                    sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.brand))
                            .child(format!("行定位：第 {start}–{end} 行"))
                            .into_any_element(),
                    );
                }
                let mut preview_sections: Vec<AnyElement> = Vec::new();
                if let Some(caption) = caption {
                    preview_sections.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(caption)
                            .into_any_element(),
                    );
                }
                if self.file_editing {
                    preview_sections.push(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(
                                Textarea::new(&self.file_editor)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(180.)),
                            )
                            .into_any_element(),
                    );
                    preview_sections.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("file-save")
                                    .secondary()
                                    .compact()
                                    .label("保存")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-cancel-edit")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_edit_file(window, cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                } else {
                    match preview.preview.clone() {
                        AttachmentPreview::Image { image, .. } => {
                            preview_sections.push(
                                img(image)
                                    .w_full()
                                    .max_h(px(260.))
                                    .rounded(px(8.))
                                    .into_any_element(),
                            );
                        }
                        AttachmentPreview::Text { text, .. }
                        | AttachmentPreview::Document { text, .. } => {
                            let lines: Vec<String> = text
                                .split('\n')
                                .map(|line| line.trim_end_matches('\r').to_owned())
                                .collect();
                            let line_count = lines.len().max(1);
                            let focus = self.file_line_focus;
                            let row_text = rgb(palette.ink);
                            let row_subtle = rgb(palette.ink_subtle);
                            let row_highlight = rgb(palette.accent);
                            let code_line_height = code_px(16.);
                            let code_line_number_size = code_px(10.);
                            let code_text_size = code_px(11.);
                            preview_sections.push(
                                div()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.paper))
                                    .child(
                                        uniform_list(
                                            "file-preview-lines",
                                            line_count,
                                            move |range, _, _| {
                                                range
                                                    .map(|index| {
                                                        let line_number = index + 1;
                                                        let highlighted =
                                                            focus.is_some_and(|(start, end)| {
                                                                line_number >= start
                                                                    && line_number <= end
                                                            });
                                                        let line = lines
                                                            .get(index)
                                                            .cloned()
                                                            .unwrap_or_default();
                                                        h_flex()
                                                            .h(code_line_height)
                                                            .flex_none()
                                                            .w_full()
                                                            .gap_2()
                                                            .items_center()
                                                            .px_2()
                                                            .when(highlighted, |row| {
                                                                row.bg(row_highlight)
                                                            })
                                                            .child(
                                                                div()
                                                                    .w(px(36.))
                                                                    .flex_none()
                                                                    .text_size(
                                                                        code_line_number_size,
                                                                    )
                                                                    .text_color(row_subtle)
                                                                    .child(line_number.to_string()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .text_ellipsis()
                                                                    .text_size(code_text_size)
                                                                    .text_color(row_text)
                                                                    .child(line),
                                                            )
                                                    })
                                                    .collect::<Vec<_>>()
                                            },
                                        )
                                        .max_h(px(220.))
                                        .track_scroll(&self.file_preview_scroll),
                                    )
                                    .into_any_element(),
                            );
                        }
                        other => {
                            if let Some(body) = render_attachment_preview_body(
                                &other,
                                "file-preview-body",
                                240.,
                                &palette,
                            ) {
                                preview_sections.push(body);
                            }
                        }
                    }
                }
                sections.push(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .font_bold()
                                        .text_size(ui_px(12.))
                                        .child(relative_path),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · {}",
                                            preview.mime,
                                            preview.size_label()
                                        )),
                                )
                                .when(
                                    path.extension()
                                        .and_then(|extension| extension.to_str())
                                        .is_some_and(|extension| {
                                            extension.eq_ignore_ascii_case("html")
                                                || extension.eq_ignore_ascii_case("htm")
                                        }),
                                    |this| {
                                        let path_for_browser = path.clone();
                                        this.child(
                                            Button::new("file-open-in-browser")
                                                .ghost()
                                                .compact()
                                                .label(self.tr("browser.open_in_browser"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_local_html_in_browser(
                                                            &path_for_browser,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    },
                                )
                                .when(can_edit, |this| {
                                    this.child(
                                        Button::new("file-begin-edit")
                                            .ghost()
                                            .compact()
                                            .label("编辑")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.begin_edit_file(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("file-save-as")
                                            .ghost()
                                            .compact()
                                            .label("另存为")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.save_file_as(window, cx);
                                            })),
                                    )
                                })
                                .when(!self.file_editing, |this| {
                                    let path_for_copy = path.clone();
                                    let path_for_open = path.clone();
                                    let path_for_reveal = path.clone();
                                    this.child(
                                        Button::new("file-copy-path")
                                            .ghost()
                                            .compact()
                                            .label("复制路径")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    path_for_copy.to_string_lossy().into_owned(),
                                                ));
                                                this.file_notice =
                                                    Some("已复制文件路径。".to_owned());
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("file-reveal-system")
                                            .ghost()
                                            .compact()
                                            .label("在文件夹显示")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Err(error) =
                                                    crate::platform::reveal_in_file_manager(
                                                        &path_for_reveal,
                                                    )
                                                {
                                                    this.file_error = Some(error);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new("file-open-system")
                                            .ghost()
                                            .compact()
                                            .label("系统打开")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this;
                                                cx.open_with_system(&path_for_open);
                                            })),
                                    )
                                }),
                        )
                        .children(preview_sections)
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
                            .child(
                                div()
                                    .font_bold()
                                    .child(format!("工作区文件 · {relative_dir}")),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("file-new")
                                    .ghost()
                                    .compact()
                                    .label("新建文件")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_file(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("file-go-up")
                                    .ghost()
                                    .compact()
                                    .label("上级")
                                    .disabled(!can_go_up)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.go_up_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-refresh")
                                    .ghost()
                                    .compact()
                                    .label("刷新")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_file_directory(cx);
                                    })),
                            )
                            .child(
                                Button::new("file-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.file_panel_open = false;
                                        this.file_editing = false;
                                        this.file_rename_path = None;
                                        this.file_delete_confirm_path = None;
                                        cx.notify();
                                    })),
                            ),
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
                                Textarea::new(&self.file_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(30.)),
                            ),
                    )
                    .child(
                        div()
                            .id("file-panel-scroll")
                            .max_h(px(480.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        file_panel
    }

    fn render_git_panel(
        &self,
        palette: theme::Palette,
        render_now: u64,
        status_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let _ = status_text;
        let git_panel: Option<AnyElement> = if self.git_panel_open {
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.git_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.git_notice.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(status) = self.git_status.clone() {
                let can_push = !status.detached
                    && status
                        .branch
                        .as_deref()
                        .is_some_and(|branch| !branch.trim().is_empty());
                let can_pull = !status.detached && status.upstream.is_some();
                let mut header_children: Vec<AnyElement> = vec![
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(format!("Git · {}", status.branch_label()))
                        .into_any_element(),
                ];
                if let Some(sync) = status.sync_label() {
                    header_children.push(
                        div()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(sync)
                            .into_any_element(),
                    );
                }
                header_children.push(div().flex_1().into_any_element());
                header_children.push(
                    Button::new("git-push")
                        .ghost()
                        .compact()
                        .label("推送")
                        .disabled(self.git_busy || !can_push)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_push(cx);
                        }))
                        .into_any_element(),
                );
                header_children.push(
                    Button::new("git-pull")
                        .ghost()
                        .compact()
                        .label("拉取")
                        .disabled(self.git_busy || !can_pull)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_pull(cx);
                        }))
                        .into_any_element(),
                );
                header_children.push(
                    Button::new("git-branch-toggle")
                        .ghost()
                        .compact()
                        .label(if self.git_branch_menu_open {
                            "收起分支"
                        } else {
                            "分支"
                        })
                        .disabled(self.git_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git_branch_menu_open = !this.git_branch_menu_open;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                sections.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .children(header_children)
                        .into_any_element(),
                );
                if self.git_branch_menu_open {
                    let mut branch_rows: Vec<AnyElement> = Vec::new();
                    if self.git_branches.is_empty() {
                        branch_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("没有可切换的分支。")
                                .into_any_element(),
                        );
                    }
                    for (index, branch) in self.git_branches.iter().enumerate() {
                        let name = branch.name.clone();
                        let current = branch.current;
                        branch_rows.push(
                            Button::new(format!("git-branch-{index}"))
                                .ghost()
                                .compact()
                                .label(if current {
                                    format!("✓ {}", branch.name)
                                } else {
                                    branch.name.clone()
                                })
                                .disabled(current || self.git_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkout(name.clone(), cx);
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
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("切换分支"),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .bg(rgb(palette.card))
                                            .px_2()
                                            .py_1()
                                            .child(
                                                Textarea::new(&self.git_new_branch_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .h(px(34.)),
                                            ),
                                    )
                                    .child(
                                        Button::new("git-create-branch")
                                            .ghost()
                                            .compact()
                                            .label("新建分支")
                                            .disabled(self.git_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_create_branch(window, cx);
                                            })),
                                    ),
                            )
                            .children(branch_rows)
                            .into_any_element(),
                    );
                }
                let staged_count = status.changes.iter().filter(|change| change.staged).count();
                let has_staged = staged_count > 0;
                let has_unstaged = status.changes.iter().any(|change| change.can_stage());
                if status.changes.is_empty() {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("工作区干净，没有待处理的更改。")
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
                                    .child(format!(
                                        "更改 · {} · 已暂存 {staged_count}",
                                        status.changes.len()
                                    )),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("git-stage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部暂存")
                                    .disabled(self.git_busy || !has_unstaged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_stage_all(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-unstage-all")
                                    .ghost()
                                    .compact()
                                    .label("全部取消暂存")
                                    .disabled(self.git_busy || !has_staged)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_unstage_all(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                    for (index, change) in status.changes.iter().enumerate() {
                        let selected_path = self
                            .git_selected
                            .as_ref()
                            .is_some_and(|(path, _)| path == &change.path);
                        let mut actions: Vec<AnyElement> = Vec::new();
                        if change.staged {
                            let change_for_click = change.clone();
                            let selected_staged =
                                self.git_selected.as_ref().is_some_and(|(path, mode)| {
                                    path == &change.path && *mode == GitDiffMode::Staged
                                });
                            actions.push(
                                Button::new(format!("git-diff-staged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_staged {
                                        "暂存差异 ✓"
                                    } else {
                                        "暂存差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), true, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.unstaged || change.untracked {
                            let change_for_click = change.clone();
                            let selected_unstaged =
                                self.git_selected.as_ref().is_some_and(|(path, mode)| {
                                    path == &change.path && *mode == GitDiffMode::Unstaged
                                });
                            actions.push(
                                Button::new(format!("git-diff-unstaged-{index}"))
                                    .ghost()
                                    .compact()
                                    .label(if selected_unstaged {
                                        "差异 ✓"
                                    } else {
                                        "差异"
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_select_diff(change_for_click.clone(), false, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_stage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-stage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_stage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        if change.can_unstage() {
                            let change_for_click = change.clone();
                            actions.push(
                                Button::new(format!("git-unstage-{index}"))
                                    .ghost()
                                    .compact()
                                    .label("取消暂存")
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_unstage(change_for_click.clone(), cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        let discard_staged_confirm = self
                            .git_discard_confirm
                            .as_ref()
                            .is_some_and(|(path, staged)| path == &change.path && *staged);
                        let discard_unstaged_confirm = self
                            .git_discard_confirm
                            .as_ref()
                            .is_some_and(|(path, staged)| path == &change.path && !*staged);
                        if change.staged {
                            if discard_staged_confirm {
                                let change_for_click = change.clone();
                                actions.push(
                                    Button::new(format!("git-discard-staged-confirm-{index}"))
                                        .secondary()
                                        .compact()
                                        .label("确认丢弃")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard(change_for_click.clone(), true, cx);
                                        }))
                                        .into_any_element(),
                                );
                                actions.push(
                                    Button::new(format!("git-discard-staged-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_discard_confirm = None;
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            } else {
                                let path_for_click = change.path.clone();
                                actions.push(
                                    Button::new(format!("git-discard-staged-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("丢弃暂存")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard_confirm =
                                                Some((path_for_click.clone(), true));
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        if change.unstaged || change.untracked {
                            if discard_unstaged_confirm {
                                let change_for_click = change.clone();
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-confirm-{index}"))
                                        .secondary()
                                        .compact()
                                        .label("确认丢弃")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard(change_for_click.clone(), false, cx);
                                        }))
                                        .into_any_element(),
                                );
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-cancel-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_discard_confirm = None;
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            } else {
                                let path_for_click = change.path.clone();
                                actions.push(
                                    Button::new(format!("git-discard-unstaged-{index}"))
                                        .ghost()
                                        .compact()
                                        .label("丢弃改动")
                                        .disabled(self.git_busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_discard_confirm =
                                                Some((path_for_click.clone(), false));
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                );
                            }
                        }
                        sections.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(if selected_path {
                                    palette.primary
                                } else {
                                    palette.border
                                }))
                                .when(selected_path, |this| this.bg(rgb(palette.accent)))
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
                                                .child(change.display_path()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(format!(
                                                    "{} · {}{}",
                                                    change.status_text(),
                                                    change.index_status,
                                                    change.worktree_status
                                                )),
                                        ),
                                )
                                .children(actions)
                                .into_any_element(),
                        );
                    }
                }
                if let Some(comparison) = self.git_comparison.clone() {
                    let mut comparison_rows: Vec<AnyElement> = Vec::new();
                    if comparison.files.is_empty() {
                        comparison_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("当前分支与上游没有差异。")
                                .into_any_element(),
                        );
                    }
                    for (index, file) in comparison.files.iter().take(50).enumerate() {
                        let selected = self.git_selected.as_ref().is_some_and(|(path, mode)| {
                            path == &file.path && *mode == GitDiffMode::Branch
                        });
                        let path_for_click = file.path.clone();
                        comparison_rows.push(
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
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(11.))
                                        .child(file.path.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!(
                                            "{} · +{} −{}",
                                            file.kind_label(),
                                            file.added,
                                            file.removed
                                        )),
                                )
                                .child(
                                    Button::new(format!("git-compare-diff-{index}"))
                                        .ghost()
                                        .compact()
                                        .label(if selected { "差异 ✓" } else { "差异" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.git_select_compare_diff(
                                                path_for_click.clone(),
                                                cx,
                                            );
                                        })),
                                )
                                .into_any_element(),
                        );
                    }
                    if comparison.files.len() > 50 {
                        comparison_rows.push(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!(
                                    "… 仅显示前 50 个文件（共 {} 个）",
                                    comparison.files.len()
                                ))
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
                            .bg(rgb(palette.paper))
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "分支比较 · {} · {} 个文件",
                                        comparison.label,
                                        comparison.files.len()
                                    )),
                            )
                            .children(comparison_rows)
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("提交信息"),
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
                                    Textarea::new(&self.git_commit_message)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(44.)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    Button::new("git-commit")
                                        .primary()
                                        .compact()
                                        .label(if self.git_busy {
                                            "处理中…"
                                        } else {
                                            "提交"
                                        })
                                        .disabled(self.git_busy || !has_staged)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_git_commit(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("git-generate-commit")
                                        .ghost()
                                        .compact()
                                        .label(if self.git_generating_message {
                                            "取消生成"
                                        } else {
                                            "生成提交信息"
                                        })
                                        .disabled(
                                            self.git_busy
                                                || (!self.git_generating_message && !has_staged),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if this.git_generating_message {
                                                this.cancel_git_commit_message(cx);
                                            } else {
                                                this.generate_git_commit_message(window, cx);
                                            }
                                        })),
                                ),
                        )
                        .into_any_element(),
                );
                let mut checkpoint_rows: Vec<AnyElement> = Vec::new();
                if self.git_checkpoints.is_empty() {
                    checkpoint_rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("还没有检查点。创建快照后可在需要时安全恢复。")
                            .into_any_element(),
                    );
                }
                for (index, checkpoint) in self.git_checkpoints.iter().enumerate() {
                    let id = checkpoint.checkpoint_id.clone();
                    let id_short: String = id.chars().take(18).collect();
                    let age = format_relative_age(checkpoint.created_at, render_now);
                    let restore_confirm =
                        self.git_checkpoint_restore_confirm.as_deref() == Some(id.as_str());
                    let force_target =
                        self.git_checkpoint_force_target.as_deref() == Some(id.as_str());
                    let delete_confirm =
                        self.git_checkpoint_delete_confirm.as_deref() == Some(id.as_str());
                    let mut checkpoint_actions: Vec<AnyElement> = Vec::new();
                    if force_target {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-force-{index}"))
                                .secondary()
                                .compact()
                                .label("强制恢复")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), true, cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-force-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_force_target = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if restore_confirm {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认恢复")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), false, cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_restore_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if delete_confirm {
                        let id_for_click = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-confirm-{index}"))
                                .secondary()
                                .compact()
                                .label("确认删除")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_delete_checkpoint(id_for_click.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-cancel-{index}"))
                                .ghost()
                                .compact()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_delete_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        let id_for_restore = id.clone();
                        let id_for_delete = id.clone();
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-restore-{index}"))
                                .ghost()
                                .compact()
                                .label("恢复到此")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkpoint_restore_confirm =
                                        Some(id_for_restore.clone());
                                    this.git_checkpoint_force_target = None;
                                    this.git_checkpoint_delete_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                        checkpoint_actions.push(
                            Button::new(format!("git-checkpoint-delete-{index}"))
                                .ghost()
                                .compact()
                                .label("删除")
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_checkpoint_delete_confirm =
                                        Some(id_for_delete.clone());
                                    this.git_checkpoint_restore_confirm = None;
                                    this.git_checkpoint_force_target = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    checkpoint_rows.push(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .p_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(div().text_size(ui_px(11.)).font_bold().child(id_short))
                                    .child(
                                        div()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(age),
                                    ),
                            )
                            .children(checkpoint_actions)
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
                        .bg(rgb(palette.paper))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(format!("检查点 · {}", self.git_checkpoints.len())),
                                )
                                .child(div().flex_1())
                                .child(
                                    Button::new("git-create-checkpoint")
                                        .ghost()
                                        .compact()
                                        .label(if self.git_checkpoint_busy {
                                            "处理中…"
                                        } else {
                                            "创建检查点"
                                        })
                                        .disabled(self.git_checkpoint_busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_create_checkpoint(cx);
                                        })),
                                ),
                        )
                        .children(checkpoint_rows)
                        .into_any_element(),
                );
                if !self.git_log.is_empty() {
                    let mut log_rows: Vec<AnyElement> = Vec::new();
                    for commit in self.git_log.iter().take(30) {
                        let short_hash: String = commit.hash.chars().take(7).collect();
                        let refs = commit
                            .refs
                            .iter()
                            .map(|reference| match reference.kind {
                                git::GitRefKind::Head => "HEAD".to_owned(),
                                git::GitRefKind::Tag => format!("tag:{}", reference.name),
                                _ => reference.name.clone(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ");
                        let when = commit
                            .authored_at_ms
                            .map(|timestamp| format_relative_age(timestamp, render_now))
                            .unwrap_or_default();
                        let meta = match (commit.author_name.as_deref(), when.as_str()) {
                            (Some(author), "") => author.to_owned(),
                            (Some(author), when) => format!("{author} · {when}"),
                            (None, "") => String::new(),
                            (None, when) => when.to_owned(),
                        };
                        log_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(short_hash),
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
                                                .text_size(ui_px(11.))
                                                .child(commit.subject.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(if refs.is_empty() {
                                                    meta
                                                } else if meta.is_empty() {
                                                    refs
                                                } else {
                                                    format!("{refs} · {meta}")
                                                }),
                                        ),
                                )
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
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("提交日志 · 最近 {} 条", self.git_log.len())),
                            )
                            .children(log_rows)
                            .into_any_element(),
                    );
                }
            } else if self.git_loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取 Git 状态…")
                        .into_any_element(),
                );
            } else if self.git_error.is_none() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("尚未读取 Git 状态，点击刷新重试。")
                        .into_any_element(),
                );
            }
            if let Some((path, mode)) = self.git_selected.clone() {
                let mut diff_children: Vec<AnyElement> = vec![
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(path.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(match mode {
                                    GitDiffMode::Staged => "暂存差异",
                                    GitDiffMode::Unstaged => "工作区差异",
                                    GitDiffMode::Branch => "分支比较差异",
                                }),
                        )
                        .into_any_element(),
                ];
                if self.git_diff_loading {
                    diff_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("正在读取差异…")
                            .into_any_element(),
                    );
                } else if let Some(error) = self.git_diff_error.clone() {
                    diff_children.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                } else if let Some(diff) = self.git_diff.clone() {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    let mut truncated = false;
                    for (index, line) in diff.lines().enumerate() {
                        if index >= 400 {
                            truncated = true;
                            break;
                        }
                        let color = if line.starts_with("+++") || line.starts_with("---") {
                            palette.ink_subtle
                        } else if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else if line.starts_with("@@") {
                            palette.brand
                        } else {
                            palette.ink
                        };
                        rows.push(
                            div()
                                .text_size(code_px(10.))
                                .text_color(rgb(color))
                                .child(line.to_owned())
                                .into_any_element(),
                        );
                    }
                    if truncated {
                        rows.push(
                            div()
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child("… 其余差异未显示")
                                .into_any_element(),
                        );
                    }
                    diff_children.push(
                        div()
                            .id("git-diff-scroll")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .child(v_flex().gap_0().children(rows))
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
                        .children(diff_children)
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
                            .child(div().font_bold().child("Git"))
                            .child(div().flex_1())
                            .child(
                                Button::new("git-refresh")
                                    .ghost()
                                    .compact()
                                    .label(if self.git_loading {
                                        "刷新中…"
                                    } else {
                                        "刷新"
                                    })
                                    .disabled(self.git_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_panel_open = false;
                                        this.git_branch_menu_open = false;
                                        this.git_discard_confirm = None;
                                        this.git_checkpoint_restore_confirm = None;
                                        this.git_checkpoint_force_target = None;
                                        this.git_checkpoint_delete_confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("git-panel-scroll")
                            .max_h(px(560.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        git_panel
    }

    fn render_changes_panel(
        &self,
        palette: theme::Palette,
        _draft_mode: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let changes_panel: Option<AnyElement> = if self.changes_panel_open {
            let turn_changes = self.conversation_state.turn_change_entries();
            let selected = self.changes_selected;
            let selected_entry = selected
                .and_then(|row_id| turn_changes.iter().find(|entry| entry.row_id == row_id));
            let loading = self.changes_loading;
            let mut sections: Vec<AnyElement> = Vec::new();
            if let Some(error) = self.changes_error.clone() {
                sections.push(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if self.draft_mode || turn_changes.is_empty() {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("当前会话还没有可展示的文件改动。")
                        .into_any_element(),
                );
            } else {
                let mut turn_buttons: Vec<AnyElement> = Vec::new();
                for entry in &turn_changes {
                    let active = selected == Some(entry.row_id);
                    let row_id = entry.row_id;
                    let label = format!("#{} · {}", entry.row_id, entry.summary());
                    let button = Button::new(format!("changes-turn-{row_id}"))
                        .compact()
                        .label(label);
                    let button = if active {
                        button
                            .secondary()
                            .bg(rgb(palette.accent))
                            .text_color(rgb(palette.ink))
                    } else {
                        button.ghost()
                    };
                    turn_buttons.push(
                        button
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_changes(Some(row_id), cx);
                            }))
                            .into_any_element(),
                    );
                }
                sections.push(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(turn_buttons)
                        .into_any_element(),
                );
            }
            if loading {
                sections.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child("正在读取改动明细…")
                        .into_any_element(),
                );
            }
            for file in &self.changes_report {
                let mut lines: Vec<AnyElement> = Vec::new();
                lines.push(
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
                                .child(file.path.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.success))
                                .child(format!("+{}", file.additions)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child(format!("−{}", file.deletions)),
                        )
                        .into_any_element(),
                );
                lines.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(file.tools_label())
                        .into_any_element(),
                );
                if !file.patch_lines.is_empty() {
                    let mut diff_rows: Vec<AnyElement> = Vec::new();
                    for line in file.patch_lines.iter().take(80) {
                        let color = if line.starts_with('+') {
                            palette.success
                        } else if line.starts_with('-') {
                            palette.error
                        } else {
                            palette.ink_subtle
                        };
                        diff_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(color))
                                .child(line.clone())
                                .into_any_element(),
                        );
                    }
                    if file.patch_lines.len() > 80 {
                        diff_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("… 其余 {} 行未显示", file.patch_lines.len() - 80))
                                .into_any_element(),
                        );
                    }
                    lines.push(
                        div()
                            .id(format!("changes-diff-{}", file.path))
                            .p_2()
                            .rounded(px(6.))
                            .bg(rgb(palette.sidebar))
                            .child(v_flex().gap_0().children(diff_rows))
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
                        .children(lines)
                        .into_any_element(),
                );
            }
            if let Some(entry) = selected_entry {
                if !entry.can_rewind {
                    sections.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child("此轮改动当前不可回退（运行中或已回退）。")
                            .into_any_element(),
                    );
                } else {
                    if let Some(error) = self.rewind_error.clone() {
                        sections.push(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.error))
                                .child(error)
                                .into_any_element(),
                        );
                    }
                    if let Some(notice) = self.rewind_notice.clone() {
                        sections.push(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.success))
                                .child(notice)
                                .into_any_element(),
                        );
                    }
                    if let Some(preview) = &self.rewind_preview {
                        let rewinding = self.rewinding;
                        let confirm = self.rewind_confirm;
                        let mut rewind_rows: Vec<AnyElement> = Vec::new();
                        let status = if preview.can_apply {
                            "可应用"
                        } else {
                            "存在冲突"
                        };
                        rewind_rows.push(
                            div()
                                .font_bold()
                                .text_size(ui_px(12.))
                                .child(format!("文件回退 · {status}"))
                                .into_any_element(),
                        );
                        if !preview.safe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("可安全回退 · {}", preview.safe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.safe_files {
                                rewind_rows.push(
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
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.success))
                                                .child(item.action_label().to_owned()),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.unsafe_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("无法安全回退 · {}", preview.unsafe_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.unsafe_files {
                                let reason = item.reason_label().unwrap_or("无法回退").to_owned();
                                let detail = match &item.message {
                                    Some(message) if !message.trim().is_empty() => {
                                        format!("{reason} · {}", message.trim())
                                    }
                                    _ => reason,
                                };
                                rewind_rows.push(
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
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.error))
                                                .child(detail),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.ignored_files.is_empty() {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("将忽略 · {}", preview.ignored_files.len()))
                                    .into_any_element(),
                            );
                            for item in &preview.ignored_files {
                                let reason = item.reason_label().unwrap_or("已忽略").to_owned();
                                rewind_rows.push(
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
                                                .child(item.path.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(11.))
                                                .text_color(rgb(palette.ink_subtle))
                                                .child(reason),
                                        )
                                        .into_any_element(),
                                );
                            }
                        }
                        if !preview.can_apply {
                            rewind_rows.push(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child("存在不安全或冲突项，无法直接应用回退。")
                                    .into_any_element(),
                            );
                        }
                        let apply_disabled =
                            rewinding || !preview.can_apply || preview.safe_files.is_empty();
                        let apply_label = if rewinding {
                            "回退中…".to_owned()
                        } else if confirm {
                            format!("确认回退 {} 个文件", preview.safe_files.len())
                        } else {
                            format!("回退 {} 个文件", preview.safe_files.len())
                        };
                        let mut controls: Vec<AnyElement> = vec![
                            Button::new("rewind-apply")
                                .secondary()
                                .compact()
                                .label(apply_label)
                                .disabled(apply_disabled)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_rewind_files(cx);
                                }))
                                .into_any_element(),
                        ];
                        if confirm {
                            controls.push(
                                Button::new("rewind-cancel")
                                    .ghost()
                                    .compact()
                                    .label("取消")
                                    .disabled(rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.rewind_confirm = false;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                        rewind_rows.push(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .children(controls)
                                .into_any_element(),
                        );
                        sections.push(
                            v_flex()
                                .gap_1()
                                .p_2()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .children(rewind_rows)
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
                            .child(div().font_bold().child("改动"))
                            .child(div().flex_1())
                            .child(
                                Button::new("changes-refresh")
                                    .secondary()
                                    .compact()
                                    .label("刷新")
                                    .disabled(loading || self.rewinding)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_changes(None, cx);
                                    })),
                            )
                            .child(
                                Button::new("changes-close")
                                    .ghost()
                                    .compact()
                                    .label("收起")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changes_panel_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("changes-panel-scroll")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_2().children(sections)),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        changes_panel
    }
}

#[cfg(test)]
mod tests {
    use super::{
        INSPECTOR_DEFAULT_WIDTH, INSPECTOR_MAX_WIDTH, INSPECTOR_MIN_WIDTH, NARROW_BREAKPOINT_PX,
        clamp_inspector_width, is_narrow_inspector_drawer_open,
    };

    #[test]
    fn clamps_inspector_width_within_bounds_and_viewport() {
        assert_eq!(clamp_inspector_width(420.0, 1280.0), 420.0);
        assert_eq!(clamp_inspector_width(100.0, 1280.0), INSPECTOR_MIN_WIDTH);
        assert_eq!(clamp_inspector_width(999.0, 1280.0), INSPECTOR_MAX_WIDTH);
        assert_eq!(clamp_inspector_width(600.0, 800.0), 440.0);
        assert_eq!(
            clamp_inspector_width(f32::NAN, 1280.0),
            INSPECTOR_DEFAULT_WIDTH
        );
    }

    #[test]
    fn detects_narrow_inspector_drawer_for_webview_and_escape_gates() {
        assert!(!is_narrow_inspector_drawer_open(
            NARROW_BREAKPOINT_PX,
            true,
            false,
            false
        ));
        assert!(!is_narrow_inspector_drawer_open(
            NARROW_BREAKPOINT_PX - 1.0,
            false,
            false,
            false
        ));
        assert!(is_narrow_inspector_drawer_open(
            NARROW_BREAKPOINT_PX - 1.0,
            true,
            false,
            false
        ));
        assert!(is_narrow_inspector_drawer_open(480.0, false, true, false));
        assert!(is_narrow_inspector_drawer_open(640.0, false, false, true));
    }
}
