//! 右侧 4px 可拖拽分隔检查器分栏（真·多级文件树 + Tree-sitter 代码预览 / 精细 Git & Diff / 变更）
//! 与浏览器/侧栏终端覆盖层。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::diff::{Diff, DiffHoverHighlight, DiffMode, DiffState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};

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

fn hash_str(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn git_status_color(status: files::FileTreeGitStatus, palette: &theme::Palette) -> u32 {
    match status {
        files::FileTreeGitStatus::Modified => palette.git_modified,
        files::FileTreeGitStatus::Added => palette.git_added,
        files::FileTreeGitStatus::Deleted => palette.git_deleted,
        files::FileTreeGitStatus::Renamed => palette.git_renamed,
        files::FileTreeGitStatus::Untracked => palette.git_untracked,
    }
}

fn file_icon_for_path(path: &Path, palette: &theme::Palette) -> (Lucide, u32) {
    match files::detect_file_icon_kind(path) {
        files::FileIconKind::Rust => (Lucide::FileCode, palette.primary),
        files::FileIconKind::TypeScript => (Lucide::FileCode, palette.info),
        files::FileIconKind::JavaScript => (Lucide::FileCode, palette.warning),
        files::FileIconKind::Json => (Lucide::FileBraces, palette.warning),
        files::FileIconKind::Toml | files::FileIconKind::Yaml | files::FileIconKind::Config => {
            (Lucide::FileCog, palette.ink_subtle)
        }
        files::FileIconKind::Markdown => (Lucide::FileText, palette.info),
        files::FileIconKind::Web => (Lucide::Globe, palette.brand),
        files::FileIconKind::Python => (Lucide::FileCode, palette.success),
        files::FileIconKind::Go => (Lucide::FileCode, palette.info),
        files::FileIconKind::Shell => (Lucide::FileTerminal, palette.success),
        files::FileIconKind::Sql => (Lucide::FileCode, palette.brand),
        files::FileIconKind::Image => (Lucide::FileImage, palette.brand),
        files::FileIconKind::Document => (Lucide::FileText, palette.primary),
        files::FileIconKind::Text => (Lucide::FileText, palette.ink_subtle),
        files::FileIconKind::Generic => (Lucide::File, palette.ink_subtle),
    }
}

fn split_parent_and_name(path: &str) -> (Option<&str>, &str) {
    match path.rsplit_once('/') {
        Some((parent, name)) if !parent.is_empty() => (Some(parent), name),
        _ => (None, path),
    }
}

fn change_badge_letter_and_color(
    change: &git::GitChange,
    staged_group: bool,
    palette: &theme::Palette,
) -> (&'static str, u32) {
    if change.conflict {
        return ("!", palette.error);
    }
    if change.untracked {
        return ("U", palette.git_untracked);
    }
    let ch = if staged_group {
        change.index_status
    } else {
        change.worktree_status
    };
    match ch {
        'A' => ("A", palette.git_added),
        'D' => ("D", palette.git_deleted),
        'R' | 'C' => ("R", palette.git_renamed),
        _ => ("M", palette.git_modified),
    }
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
        let file_panel = self.render_file_panel(palette, window, cx);
        let git_panel = self.render_git_panel(palette, render_now, window, cx);
        let changes_panel = self.render_changes_panel(palette, draft_mode, window, cx);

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

        let git_dirty_count = self
            .git_status
            .as_ref()
            .map(|s| s.changes.len())
            .unwrap_or(0);
        let changes_count = self.changes_report.len();

        let tab_btn = |id: &'static str,
                       icon: Lucide,
                       key: &'static str,
                       badge: usize,
                       active: bool|
         -> Button {
            let label = if badge > 0 {
                format!("{} · {badge}", self.tr(key))
            } else {
                self.tr(key).to_owned()
            };
            let btn = Button::new(id)
                .small()
                .compact()
                .rounded(px(7.))
                .icon(Icon::new(icon).size_3p5())
                .label(label);
            if active {
                btn.secondary()
                    .bg(rgb(palette.selected))
                    .text_color(rgb(palette.ink))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            } else {
                btn.ghost().text_color(rgb(palette.ink_subtle))
            }
        };

        let header = h_flex()
            .id("inspector-header")
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2p5()
            .py_1p5()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                tab_btn(
                    "inspector-tab-files",
                    Lucide::FolderTree,
                    "topbar.inspector.files",
                    0,
                    self.file_panel_open,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_file_panel(window, cx);
                })),
            )
            .child(
                tab_btn(
                    "inspector-tab-git",
                    Lucide::GitBranch,
                    "topbar.inspector.git",
                    git_dirty_count,
                    self.git_panel_open,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_git_panel(cx);
                })),
            )
            .child(
                tab_btn(
                    "inspector-tab-changes",
                    Lucide::FileDiff,
                    "topbar.inspector.changes",
                    changes_count,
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
                    .xsmall()
                    .compact()
                    .rounded(px(6.))
                    .icon(Icon::new(Lucide::X).size_3p5())
                    .accessibility_label(self.tr("common.close"))
                    .tooltip(self.tr("common.close"))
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
            let top_offset = if self.should_show_workspace_tab_strip() {
                72.0
            } else {
                40.0
            };
            let drawer_width = (viewport_width * 0.44)
                .clamp(320.0, 420.0)
                .min((viewport_width - 24.0).max(280.0));
            let drawer = div()
                .id("inspector-drawer-backdrop")
                .absolute()
                .top(px(top_offset))
                .left_0()
                .right_0()
                .bottom_0()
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
                        .shadow_lg()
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

    fn theme_highlight_cache_key(&self) -> u8 {
        let base = match self.theme {
            theme::ThemeKind::Light => 0,
            theme::ThemeKind::Mist => 1,
            theme::ThemeKind::Dark => 2,
            theme::ThemeKind::Obsidian => 3,
        };
        if self.appearance.high_contrast {
            base | 4
        } else {
            base
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_diff_viewer(
        &self,
        diff_id: &str,
        path: &str,
        raw_diff: &str,
        diff_mode: DiffMode,
        palette: theme::Palette,
        max_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(files) = git::parse_diff_files(path, raw_diff) else {
            let trimmed = raw_diff.trim();
            return div()
                .w_full()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .p_3()
                .text_size(ui_px(11.5))
                .text_color(rgb(palette.ink_subtle))
                .child(if trimmed.is_empty() {
                    self.tr("modal.common.none").to_owned()
                } else {
                    trimmed.to_owned()
                })
                .into_any_element();
        };
        let estimated_lines = git::diff_estimated_lines(&files);
        let height = (estimated_lines as f32 * 23.0 + 52.0).clamp(150.0, max_height);
        let diff_hash = hash_str(raw_diff);
        let state_key = SharedString::from(format!("nibi-diff:{diff_id}:{path}:{diff_hash}"));
        let diff_state = window.use_keyed_state(state_key, cx, |_, cx| {
            DiffState::new(files, cx).with_mode(diff_mode)
        });
        if diff_state.read(cx).mode() != diff_mode {
            diff_state.update(cx, |state, cx| state.set_mode(diff_mode, cx));
        }
        div()
            .w_full()
            .h(px(height))
            .rounded(px(8.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                Diff::new(&diff_state)
                    .line_number(true)
                    .syntax_highlight(true)
                    .header_visible(false)
                    .sticky_header(false)
                    .change_background(true)
                    .soft_wrap(diff_mode == DiffMode::Unified)
                    .hover_highlight(DiffHoverHighlight::Line)
                    .size_full(),
            )
            .into_any_element()
    }

    fn render_diff_mode_switch(
        &self,
        id_prefix: &'static str,
        current_mode: DiffMode,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_unified = current_mode == DiffMode::Unified;
        h_flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                Button::new(format!("{id_prefix}-unified"))
                    .ghost()
                    .xsmall()
                    .compact()
                    .rounded(px(5.))
                    .icon(Icon::new(Lucide::Rows2).size_3p5())
                    .tooltip(self.tr("git.diff_unified"))
                    .accessibility_label(self.tr("git.diff_unified"))
                    .when(is_unified, |btn| {
                        btn.bg(rgb(palette.selected)).text_color(rgb(palette.ink))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_git_diff_mode(DiffMode::Unified, cx);
                    })),
            )
            .child(
                Button::new(format!("{id_prefix}-split"))
                    .ghost()
                    .xsmall()
                    .compact()
                    .rounded(px(5.))
                    .icon(Icon::new(Lucide::Columns2).size_3p5())
                    .tooltip(self.tr("git.diff_split"))
                    .accessibility_label(self.tr("git.diff_split"))
                    .when(!is_unified, |btn| {
                        btn.bg(rgb(palette.selected)).text_color(rgb(palette.ink))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_git_diff_mode(DiffMode::Split, cx);
                    })),
            )
            .into_any_element()
    }

    // ── 文件面板：多级可展开文件树 + Tree-sitter 代码预览 ──

    fn render_file_panel(
        &self,
        palette: theme::Palette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.file_panel_open {
            return None;
        }
        let workspace_name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("workspace")
            .to_owned();
        let mono_font = theme::font_mono();
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.file_error.clone() {
            sections.push(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.error))
                    .child(error)
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.file_notice.clone() {
            sections.push(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded(px(8.))
                    .bg(rgb(palette.success_bg))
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
                        .px_2()
                        .py_2()
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("files.searching"))
                        .into_any_element(),
                );
            } else if let Some(results) = self.file_search_results.clone() {
                if results.is_empty() {
                    rows.push(
                        div()
                            .px_2()
                            .py_2()
                            .text_size(ui_px(11.5))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("files.no_matches"))
                            .into_any_element(),
                    );
                }
                for (index, entry) in results.iter().take(100).enumerate() {
                    let entry_for_click = entry.clone();
                    let path_for_copy = self
                        .workspace
                        .join(entry.relative.replace('/', std::path::MAIN_SEPARATOR_STR));
                    let (icon, icon_color) = if entry.is_dir {
                        (Lucide::Folder, palette.brand)
                    } else {
                        file_icon_for_path(Path::new(&entry.relative), &palette)
                    };
                    let (parent, name) = split_parent_and_name(&entry.relative);
                    let group_name = SharedString::from(format!("file-search-row-{index}"));
                    rows.push(
                        h_flex()
                            .id(format!("file-search-result-{index}"))
                            .group(group_name.clone())
                            .cursor_pointer()
                            .h(px(28.))
                            .gap_1p5()
                            .items_center()
                            .px_2()
                            .rounded(px(6.))
                            .hover(|style| style.bg(rgb(palette.hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_workspace_search_entry(
                                    entry_for_click.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .child(Icon::new(icon).size_3p5().text_color(rgb(icon_color)))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink))
                                    .font_medium()
                                    .whitespace_nowrap()
                                    .child(name.to_owned()),
                            )
                            .when_some(parent, |this, parent_dir| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.5))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(parent_dir.to_owned()),
                                )
                            })
                            .when(parent.is_none(), |this| this.child(div().flex_1()))
                            .child(
                                div()
                                    .invisible()
                                    .group_hover(group_name, |style| style.visible())
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        Button::new(format!("file-search-copy-{index}"))
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(5.))
                                            .icon(Icon::new(Lucide::Copy).size(px(13.)))
                                            .tooltip(self.tr("files.copy_relative_path"))
                                            .accessibility_label(
                                                self.tr("files.copy_relative_path"),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_file_relative_path(&path_for_copy, cx);
                                            })),
                                    ),
                            )
                            .into_any_element(),
                    );
                }
            }
        } else {
            let git_changes = self
                .git_status
                .as_ref()
                .map(|s| s.changes.as_slice())
                .unwrap_or(&[]);
            let tree_rows =
                files::visible_file_tree_rows(&self.workspace, &self.file_entries, git_changes);
            if tree_rows.is_empty() {
                rows.push(
                    div()
                        .px_2()
                        .py_3()
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("files.empty_dir"))
                        .into_any_element(),
                );
            } else {
                let entity = cx.entity();
                let lbl_new_file = self.tr("files.new_file");
                let lbl_new_folder = self.tr("files.new_folder");
                let lbl_rename = self.tr("topbar.menu.rename");
                let lbl_copy_rel = self.tr("files.copy_relative_path");
                let lbl_copy_path = self.tr("files.copy_path");
                let lbl_reveal = self.tr("files.reveal_in_folder");
                let lbl_open_sys = self.tr("files.open_with_system");
                let lbl_delete = self.tr("topbar.menu.delete");
                let lbl_confirm_delete = self.tr("modal.common.confirm_delete");
                let lbl_save = self.tr("common.save");
                let lbl_cancel = self.tr("common.cancel");

                for (index, row) in tree_rows.iter().enumerate() {
                    let path = row.path.clone();
                    let rel_path = row.relative_path.clone();
                    let is_dir = row.is_dir;
                    let is_expanded = row.expanded;
                    let depth = row.depth;
                    let is_selected = self
                        .file_selected
                        .as_ref()
                        .is_some_and(|(selected, _)| selected == &row.path);
                    let is_renaming = self
                        .file_rename_path
                        .as_ref()
                        .is_some_and(|rename| rename == &row.path);
                    let is_delete_confirm = self
                        .file_delete_confirm_path
                        .as_ref()
                        .is_some_and(|pending| pending == &row.path);

                    let display_status = row.git_status.or(row.descendant_git_status);
                    let name_color = display_status
                        .map(|status| git_status_color(status, &palette))
                        .unwrap_or(palette.ink);
                    let is_deleted = row.git_status == Some(files::FileTreeGitStatus::Deleted);
                    let (item_icon, icon_color) = if is_dir {
                        (
                            if is_expanded {
                                Lucide::FolderOpen
                            } else {
                                Lucide::Folder
                            },
                            if row.descendant_git_status.is_some() {
                                palette.git_modified
                            } else {
                                palette.brand
                            },
                        )
                    } else {
                        file_icon_for_path(&row.path, &palette)
                    };

                    let row_group = SharedString::from(format!("file-tree-row-group-{index}"));
                    let indent_left = 8.0 + depth as f32 * 16.0;

                    let guides: Vec<AnyElement> = (0..depth)
                        .map(|level| {
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(14.0 + level as f32 * 16.0))
                                .w(px(1.))
                                .bg(rgb(palette.border))
                                .into_any_element()
                        })
                        .collect();

                    let mut trailing: Vec<AnyElement> = Vec::new();
                    if is_renaming {
                        trailing.push(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    h_flex()
                                        .gap(px(2.))
                                        .items_center()
                                        .child(
                                            Button::new(format!("file-rename-confirm-{index}"))
                                                .primary()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(5.))
                                                .icon(Icon::new(Lucide::Check).size(px(12.)))
                                                .tooltip(lbl_save)
                                                .accessibility_label(lbl_save)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.submit_rename_file(window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("file-rename-cancel-{index}"))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(5.))
                                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                                .tooltip(lbl_cancel)
                                                .accessibility_label(lbl_cancel)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_rename_file(cx);
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    } else if is_delete_confirm {
                        let path_for_del = path.clone();
                        trailing.push(
                            div()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    h_flex()
                                        .gap(px(2.))
                                        .items_center()
                                        .child(
                                            Button::new(format!("file-delete-confirm-{index}"))
                                                .danger()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(5.))
                                                .label(lbl_confirm_delete)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.delete_file_entry(
                                                            path_for_del.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new(format!("file-delete-cancel-{index}"))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .rounded(px(5.))
                                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                                .tooltip(lbl_cancel)
                                                .accessibility_label(lbl_cancel)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.file_delete_confirm_path = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    } else {
                        // Hover-Reveal 14px 矢量操作图标组（彻底告别直白文字按钮）
                        let mut hover_icons: Vec<AnyElement> = Vec::new();
                        if is_dir {
                            let dir_for_file = path.clone();
                            let dir_for_folder = path.clone();
                            hover_icons.push(
                                Button::new(format!("tree-new-file-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::FilePlus).size(px(13.)))
                                    .tooltip(lbl_new_file)
                                    .accessibility_label(lbl_new_file)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.create_new_file_in_dir(
                                            dir_for_file.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                            );
                            hover_icons.push(
                                Button::new(format!("tree-new-folder-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::FolderPlus).size(px(13.)))
                                    .tooltip(lbl_new_folder)
                                    .accessibility_label(lbl_new_folder)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.create_new_folder_in_dir(
                                            dir_for_folder.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                            );
                        } else {
                            let path_for_copy = path.clone();
                            hover_icons.push(
                                Button::new(format!("tree-copy-rel-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::Copy).size(px(13.)))
                                    .tooltip(lbl_copy_rel)
                                    .accessibility_label(lbl_copy_rel)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_file_relative_path(&path_for_copy, cx);
                                    }))
                                    .into_any_element(),
                            );
                        }
                        let path_for_rename = path.clone();
                        let path_for_delete = path.clone();
                        hover_icons.push(
                            Button::new(format!("tree-rename-{index}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(5.))
                                .icon(Icon::new(Lucide::Pencil).size(px(13.)))
                                .tooltip(lbl_rename)
                                .accessibility_label(lbl_rename)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.begin_rename_file(path_for_rename.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );
                        hover_icons.push(
                            Button::new(format!("tree-delete-{index}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(5.))
                                .icon(Icon::new(Lucide::Trash).size(px(13.)))
                                .tooltip(lbl_delete)
                                .accessibility_label(lbl_delete)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_file_entry(path_for_delete.clone(), window, cx);
                                }))
                                .into_any_element(),
                        );

                        trailing.push(
                            div()
                                .invisible()
                                .group_hover(row_group.clone(), |style| style.visible())
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(h_flex().gap(px(2.)).items_center().children(hover_icons))
                                .into_any_element(),
                        );

                        if let Some(status) = row.git_status {
                            let color = git_status_color(status, &palette);
                            trailing.push(
                                div()
                                    .w(px(14.))
                                    .flex()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .font_family(mono_font.clone())
                                    .font_bold()
                                    .text_size(ui_px(10.5))
                                    .text_color(rgb(color))
                                    .child(status.badge_letter())
                                    .into_any_element(),
                            );
                        } else if is_dir && let Some(desc_status) = row.descendant_git_status {
                            let dot_color = git_status_color(desc_status, &palette);
                            trailing.push(
                                div()
                                    .w(px(14.))
                                    .flex()
                                    .justify_center()
                                    .items_center()
                                    .flex_shrink_0()
                                    .child(div().size(px(6.)).rounded_full().bg(rgb(dot_color)))
                                    .into_any_element(),
                            );
                        }
                    }

                    let path_for_click = path.clone();
                    let rel_for_click = rel_path.clone();
                    let path_for_ctx = path.clone();
                    let ctx_entity = entity.clone();

                    let row_div = h_flex()
                        .id(format!("file-tree-row-{index}"))
                        .group(row_group)
                        .relative()
                        .w_full()
                        .h(if is_renaming { px(34.) } else { px(27.) })
                        .items_center()
                        .gap_1p5()
                        .pl(px(indent_left))
                        .pr_1p5()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(is_selected, |this| {
                            this.bg(rgb(palette.selected))
                                .border_1()
                                .border_color(rgb(palette.border_strong))
                        })
                        .when(!is_selected, |this| {
                            this.hover(|style| style.bg(rgb(palette.hover)))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if is_renaming {
                                return;
                            }
                            if is_dir {
                                this.toggle_file_tree_dir(
                                    rel_for_click.clone(),
                                    path_for_click.clone(),
                                    cx,
                                );
                            } else if !is_deleted {
                                this.select_file(path_for_click.clone(), window, cx);
                            }
                        }))
                        .children(guides)
                        .child(if is_dir {
                            div()
                                .w(px(14.))
                                .h(px(14.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(
                                    Icon::new(if is_expanded {
                                        Lucide::ChevronDown
                                    } else {
                                        Lucide::ChevronRight
                                    })
                                    .size(px(12.))
                                    .text_color(rgb(palette.ink_subtle)),
                                )
                                .into_any_element()
                        } else {
                            div().w(px(14.)).flex_shrink_0().into_any_element()
                        })
                        .child(
                            Icon::new(item_icon)
                                .size(px(14.))
                                .text_color(rgb(icon_color)),
                        )
                        .child(if is_renaming {
                            div()
                                .flex_1()
                                .min_w_0()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.focus_ring))
                                .bg(rgb(palette.paper))
                                .px_1p5()
                                .py(px(1.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    Textarea::new(&self.file_rename_input)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(24.)),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(ui_px(12.5))
                                .text_color(rgb(name_color))
                                .when(is_selected, |this| this.font_medium())
                                .when(is_deleted, |this| this.line_through())
                                .child(row.name.clone())
                                .into_any_element()
                        })
                        .children(trailing)
                        .context_menu(move |mut menu, _window, _cx| {
                            if is_dir {
                                let p1 = path_for_ctx.clone();
                                let e1 = ctx_entity.clone();
                                let p2 = path_for_ctx.clone();
                                let e2 = ctx_entity.clone();
                                menu = menu
                                    .item(
                                        PopupMenuItem::new(lbl_new_file)
                                            .icon(Icon::new(Lucide::FilePlus))
                                            .on_click(move |_, window, cx| {
                                                e1.update(cx, |app, cx| {
                                                    app.create_new_file_in_dir(
                                                        p1.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(lbl_new_folder)
                                            .icon(Icon::new(Lucide::FolderPlus))
                                            .on_click(move |_, window, cx| {
                                                e2.update(cx, |app, cx| {
                                                    app.create_new_folder_in_dir(
                                                        p2.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .separator();
                            }
                            let p_rel = path_for_ctx.clone();
                            let e_rel = ctx_entity.clone();
                            let p_abs = path_for_ctx.clone();
                            let e_abs = ctx_entity.clone();
                            let p_rev = path_for_ctx.clone();
                            let e_rev = ctx_entity.clone();
                            let p_sys = path_for_ctx.clone();
                            let p_ren = path_for_ctx.clone();
                            let e_ren = ctx_entity.clone();
                            let p_del = path_for_ctx.clone();
                            let e_del = ctx_entity.clone();
                            menu = menu
                                .item(
                                    PopupMenuItem::new(lbl_copy_rel)
                                        .icon(Icon::new(Lucide::Copy))
                                        .on_click(move |_, _, cx| {
                                            e_rel.update(cx, |app, cx| {
                                                app.copy_file_relative_path(&p_rel, cx);
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(lbl_copy_path)
                                        .icon(Icon::new(Lucide::Copy))
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                p_abs.to_string_lossy().into_owned(),
                                            ));
                                            e_abs.update(cx, |app, cx| {
                                                app.file_notice = Some(lbl_copy_path.to_owned());
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(lbl_reveal)
                                        .icon(Icon::new(Lucide::FolderOpen))
                                        .on_click(move |_, _, cx| {
                                            if let Err(error) =
                                                crate::platform::reveal_in_file_manager(&p_rev)
                                            {
                                                e_rev.update(cx, |app, cx| {
                                                    app.file_error = Some(error);
                                                    cx.notify();
                                                });
                                            }
                                        }),
                                );
                            if !is_dir {
                                menu = menu.item(
                                    PopupMenuItem::new(lbl_open_sys)
                                        .icon(Icon::new(Lucide::ExternalLink))
                                        .on_click(move |_, _, cx| {
                                            cx.open_with_system(&p_sys);
                                        }),
                                );
                            }
                            menu.separator()
                                .item(
                                    PopupMenuItem::new(lbl_rename)
                                        .icon(Icon::new(Lucide::Pencil))
                                        .on_click(move |_, window, cx| {
                                            e_ren.update(cx, |app, cx| {
                                                app.begin_rename_file(p_ren.clone(), window, cx);
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(lbl_delete)
                                        .icon(Icon::new(Lucide::Trash))
                                        .danger()
                                        .on_click(move |_, window, cx| {
                                            e_del.update(cx, |app, cx| {
                                                app.delete_file_entry(p_del.clone(), window, cx);
                                            });
                                        }),
                                )
                        });

                    rows.push(row_div.into_any_element());
                }
            }
        }

        sections.push(
            div()
                .id("file-entries-scroll")
                .max_h(px(260.))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .p_1()
                .child(v_flex().gap(px(1.)).children(rows))
                .into_any_element(),
        );

        // ── 语法高亮代码预览区 ──
        if let Some((path, preview)) = self.file_selected.clone() {
            let relative_path = files::relative_label(&path, &self.workspace);
            let (_, lang_badge) = files::detect_syntax_language(&path);
            let caption = match &preview.preview {
                AttachmentPreview::Text { truncated, .. }
                | AttachmentPreview::Document { truncated, .. }
                    if !*truncated =>
                {
                    None
                }
                _ => preview.preview.caption(),
            };
            let focus_badge = self.file_line_focus.map(|(start, end)| {
                crate::i18n::format(
                    self.locale,
                    "files.line_focus",
                    &[("start", &start.to_string()), ("end", &end.to_string())],
                )
            });
            let can_edit = preview.editable && !self.file_editing;
            let is_html = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
                });
            let mut preview_sections: Vec<AnyElement> = Vec::new();
            let (parent_dir, _) = split_parent_and_name(&relative_path);
            if parent_dir.is_some() || focus_badge.is_some() {
                preview_sections.push(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(mono_font.clone())
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(relative_path.clone()),
                        )
                        .when_some(focus_badge, |this, focus_text| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(rgb(palette.warning_bg))
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.primary))
                                    .child(focus_text),
                            )
                        })
                        .into_any_element(),
                );
            }
            if let Some(caption) = caption {
                preview_sections.push(
                    div()
                        .text_size(ui_px(10.5))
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
                        .border_color(rgb(palette.focus_ring))
                        .bg(rgb(palette.paper))
                        .p_2()
                        .child(
                            Textarea::new(&self.file_editor)
                                .appearance(false)
                                .bordered(false)
                                .h(px(220.)),
                        )
                        .into_any_element(),
                );
                preview_sections.push(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            Button::new("file-save")
                                .primary()
                                .small()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::Check).size_3p5())
                                .label(self.tr("common.save"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_file(cx);
                                })),
                        )
                        .child(
                            Button::new("file-cancel-edit")
                                .ghost()
                                .small()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::X).size_3p5())
                                .label(self.tr("common.cancel"))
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
                        let theme_key = self.theme_highlight_cache_key();
                        let highlighted = files::highlight_code_lines(
                            &self.workspace,
                            &path,
                            &text,
                            theme_key,
                            cx.theme().highlight_theme.as_ref(),
                        );
                        let line_count = highlighted.len().max(1);
                        let focus = self.file_line_focus;
                        let row_text = rgb(palette.ink);
                        let row_subtle = rgb(palette.ink_subtle);
                        let gutter_bg = rgb(palette.surface);
                        let gutter_border = rgb(palette.border);
                        let focus_bg = rgb(palette.warning_bg);
                        let focus_num = rgb(palette.primary);
                        let code_line_height = code_px(19.0);
                        let code_line_number_size = code_px(10.5);
                        let code_text_size = code_px(11.0);
                        let list_mono = mono_font.clone();
                        let height_px = (line_count as f32 * 19.0 + 18.0).clamp(160.0, 440.0);
                        preview_sections.push(
                            div()
                                .rounded(px(8.))
                                .overflow_hidden()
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
                                                    let is_focused =
                                                        focus.is_some_and(|(start, end)| {
                                                            line_number >= start
                                                                && line_number <= end
                                                        });
                                                    let line_entry = highlighted.get(index);
                                                    let code_el: AnyElement = match line_entry {
                                                        Some(entry)
                                                            if !entry.highlights.is_empty() =>
                                                        {
                                                            StyledText::new(entry.text.clone())
                                                                .with_highlights(
                                                                    entry.highlights.clone(),
                                                                )
                                                                .into_any_element()
                                                        }
                                                        Some(entry) => {
                                                            entry.text.clone().into_any_element()
                                                        }
                                                        None => "".into_any_element(),
                                                    };
                                                    h_flex()
                                                        .h(code_line_height)
                                                        .flex_none()
                                                        .min_w_full()
                                                        .items_center()
                                                        .font_family(list_mono.clone())
                                                        .when(is_focused, |row| row.bg(focus_bg))
                                                        .child(
                                                            div()
                                                                .w(px(34.))
                                                                .h_full()
                                                                .flex()
                                                                .items_center()
                                                                .justify_end()
                                                                .pr_2()
                                                                .flex_none()
                                                                .bg(gutter_bg)
                                                                .border_r_1()
                                                                .border_color(gutter_border)
                                                                .text_size(code_line_number_size)
                                                                .text_color(if is_focused {
                                                                    focus_num
                                                                } else {
                                                                    row_subtle
                                                                })
                                                                .child(line_number.to_string()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .pl_2()
                                                                .pr_3()
                                                                .whitespace_nowrap()
                                                                .text_size(code_text_size)
                                                                .text_color(row_text)
                                                                .child(code_el),
                                                        )
                                                })
                                                .collect::<Vec<_>>()
                                        },
                                    )
                                    .h(px(height_px))
                                    .with_horizontal_sizing_behavior(
                                        ListHorizontalSizingBehavior::Unconstrained,
                                    )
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

            let entity = cx.entity();
            let path_for_menu = path.clone();
            let lbl_save_as = self.tr("files.save_as");
            let lbl_copy_rel = self.tr("files.copy_relative_path");
            let lbl_copy_path = self.tr("files.copy_path");
            let lbl_reveal = self.tr("files.reveal_in_folder");
            let lbl_open_sys = self.tr("files.open_with_system");

            // 紧凑等宽标题：优先保持文件名完整可读，父目录按需省略
            let (_, file_name) = split_parent_and_name(&relative_path);
            let (preview_icon, preview_icon_color) = file_icon_for_path(&path, &palette);
            let breadcrumb = h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap_1p5()
                .child(
                    Icon::new(preview_icon)
                        .size(px(13.5))
                        .text_color(rgb(preview_icon_color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(mono_font.clone())
                        .font_semibold()
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink))
                        .child(file_name.to_owned()),
                );

            sections.push(
                v_flex()
                    .gap_2()
                    .p_2p5()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(breadcrumb)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.card))
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("{lang_badge} · {}", preview.size_label())),
                            )
                            .when(preview.text_content().is_some() && !self.file_editing, |this| {
                                this.child(
                                    Button::new("file-copy-content")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(5.))
                                        .icon(Icon::new(Lucide::Copy).size(px(13.)))
                                        .tooltip(self.tr("files.copy_content"))
                                        .accessibility_label(self.tr("files.copy_content"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.copy_selected_file_content(cx);
                                        })),
                                )
                            })
                            .when(is_html, |this| {
                                let path_for_browser = path.clone();
                                this.child(
                                    Button::new("file-open-in-browser")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(5.))
                                        .icon(Icon::new(Lucide::Globe).size(px(13.)))
                                        .tooltip(self.tr("browser.open_in_browser"))
                                        .accessibility_label(self.tr("browser.open_in_browser"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_local_html_in_browser(
                                                &path_for_browser,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .when(can_edit, |this| {
                                this.child(
                                    Button::new("file-begin-edit")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(5.))
                                        .icon(Icon::new(Lucide::Pencil).size(px(13.)))
                                        .tooltip(self.tr("modal.common.edit"))
                                        .accessibility_label(self.tr("modal.common.edit"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.begin_edit_file(window, cx);
                                        })),
                                )
                            })
                            .when(!self.file_editing, |this| {
                                this.child(
                                    Button::new("file-preview-more")
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .rounded(px(5.))
                                        .icon(Icon::new(Lucide::Ellipsis).size(px(13.)))
                                        .tooltip(self.tr("sidebar.more_actions"))
                                        .accessibility_label(self.tr("sidebar.more_actions"))
                                        .dropdown_menu_with_anchor(
                                            Anchor::TopRight,
                                            move |mut menu, _, _| {
                                                let e_rel = entity.clone();
                                                let p_rel = path_for_menu.clone();
                                                let e_abs = entity.clone();
                                                let p_abs = path_for_menu.clone();
                                                let e_rev = entity.clone();
                                                let p_rev = path_for_menu.clone();
                                                let p_sys = path_for_menu.clone();
                                                if can_edit {
                                                    let e_save = entity.clone();
                                                    menu = menu
                                                        .item(
                                                            PopupMenuItem::new(lbl_save_as)
                                                                .icon(Icon::new(Lucide::FilePlus))
                                                                .on_click(move |_, window, cx| {
                                                                    e_save.update(cx, |app, cx| {
                                                                        app.save_file_as(
                                                                            window, cx,
                                                                        );
                                                                    });
                                                                }),
                                                        )
                                                        .separator();
                                                }
                                                menu.item(
                                                    PopupMenuItem::new(lbl_copy_rel)
                                                        .icon(Icon::new(Lucide::Copy))
                                                        .on_click(move |_, _, cx| {
                                                            e_rel.update(cx, |app, cx| {
                                                                app.copy_file_relative_path(
                                                                    &p_rel, cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(lbl_copy_path)
                                                        .icon(Icon::new(Lucide::Copy))
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    p_abs
                                                                        .to_string_lossy()
                                                                        .into_owned(),
                                                                ),
                                                            );
                                                            e_abs.update(cx, |app, cx| {
                                                                app.file_notice =
                                                                    Some(lbl_copy_path.to_owned());
                                                                cx.notify();
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(lbl_reveal)
                                                        .icon(Icon::new(Lucide::FolderOpen))
                                                        .on_click(move |_, _, cx| {
                                                            if let Err(error) =
                                                                crate::platform::reveal_in_file_manager(
                                                                    &p_rev,
                                                                )
                                                            {
                                                                e_rev.update(cx, |app, cx| {
                                                                    app.file_error = Some(error);
                                                                    cx.notify();
                                                                });
                                                            }
                                                        }),
                                                )
                                                .item(
                                                    PopupMenuItem::new(lbl_open_sys)
                                                        .icon(Icon::new(Lucide::ExternalLink))
                                                        .on_click(move |_, _, cx| {
                                                            cx.open_with_system(&p_sys);
                                                        }),
                                                )
                                            },
                                        ),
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
                        .gap_1p5()
                        .child(
                            Icon::new(Lucide::FolderTree)
                                .size_4()
                                .text_color(rgb(palette.primary)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_semibold()
                                .text_size(ui_px(13.))
                                .child(workspace_name),
                        )
                        .child(
                            Button::new("file-new")
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::FilePlus).size(px(14.)))
                                .tooltip(self.tr("files.new_file"))
                                .accessibility_label(self.tr("files.new_file"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_new_file(window, cx);
                                })),
                        )
                        .child(
                            Button::new("file-new-folder")
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::FolderPlus).size(px(14.)))
                                .tooltip(self.tr("files.new_folder"))
                                .accessibility_label(self.tr("files.new_folder"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let root = this.workspace.clone();
                                    this.create_new_folder_in_dir(root, window, cx);
                                })),
                        )
                        .child(
                            Button::new("file-collapse-all")
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::ChevronsDownUp).size(px(14.)))
                                .tooltip(self.tr("files.collapse_all"))
                                .accessibility_label(self.tr("files.collapse_all"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.collapse_all_file_tree(cx);
                                })),
                        )
                        .child(
                            Button::new("file-refresh")
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::RefreshCw).size(px(13.)))
                                .tooltip(self.tr("modal.common.refresh"))
                                .accessibility_label(self.tr("modal.common.refresh"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_file_directory(cx);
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
                        .bg(rgb(palette.paper))
                        .px_2()
                        .py(px(2.))
                        .child(
                            Icon::new(IconName::Search)
                                .size(px(13.))
                                .text_color(rgb(palette.ink_subtle)),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Textarea::new(&self.file_search)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(px(26.)),
                            ),
                        )
                        .when(!file_query.is_empty(), |this| {
                            this.child(
                                Button::new("file-search-clear")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::X).size(px(12.)))
                                    .tooltip(self.tr("modal.common.clear"))
                                    .accessibility_label(self.tr("modal.common.clear"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.file_search.update(cx, |state, cx| {
                                            state.set_value("", window, cx);
                                        });
                                        this.file_search_results = None;
                                        this.file_search_loading = false;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(v_flex().gap_2().children(sections))
                .into_any_element(),
        )
    }

    // ── Git 面板：精致分支胶囊 + 紧凑提交框 + 可折叠 Staged/Unstaged 分组 + Diff 组件 ──

    fn render_git_change_row(
        &self,
        id_prefix: &'static str,
        index: usize,
        change: &git::GitChange,
        staged_group: bool,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mono_font = theme::font_mono();
        let target_mode = if staged_group {
            GitDiffMode::Staged
        } else {
            GitDiffMode::Unstaged
        };
        let is_selected = self
            .git_selected
            .as_ref()
            .is_some_and(|(path, mode)| path == &change.path && *mode == target_mode);
        let is_discard_confirm = self
            .git_discard_confirm
            .as_ref()
            .is_some_and(|(path, staged)| path == &change.path && *staged == staged_group);
        let (badge_letter, badge_color) =
            change_badge_letter_and_color(change, staged_group, &palette);
        let (file_icon, file_icon_color) = file_icon_for_path(Path::new(&change.path), &palette);
        let display_path = change.display_path();
        let (parent_dir, file_name) = split_parent_and_name(&display_path);
        let row_group = SharedString::from(format!("git-row-{id_prefix}-{index}"));

        let change_for_select = change.clone();
        let change_for_action = change.clone();
        let change_for_discard = change.clone();
        let path_for_discard_arm = change.path.clone();

        h_flex()
            .id(format!("git-item-{id_prefix}-{index}"))
            .group(row_group.clone())
            .w_full()
            .h(px(28.))
            .items_center()
            .gap_1p5()
            .px_2()
            .rounded(px(6.))
            .cursor_pointer()
            .when(is_selected, |this| {
                this.bg(rgb(palette.selected))
                    .border_1()
                    .border_color(rgb(palette.border_strong))
            })
            .when(!is_selected, |this| {
                this.hover(|style| style.bg(rgb(palette.hover)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.git_select_diff(change_for_select.clone(), staged_group, cx);
            }))
            .child(
                Icon::new(file_icon)
                    .size(px(14.))
                    .text_color(rgb(file_icon_color)),
            )
            .child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .when(is_selected, |d| d.font_semibold())
                    .when(!is_selected, |d| d.font_medium())
                    .whitespace_nowrap()
                    .child(file_name.to_owned()),
            )
            .when_some(parent_dir, |this, dir| {
                this.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(mono_font.clone())
                        .text_size(ui_px(10.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(dir.to_owned()),
                )
            })
            .when(parent_dir.is_none(), |this| this.child(div().flex_1()))
            .child(if is_discard_confirm {
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .items_center()
                            .child(
                                Button::new(format!("git-discard-ok-{id_prefix}-{index}"))
                                    .danger()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .label(self.tr("git.confirm_discard"))
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_discard(
                                            change_for_discard.clone(),
                                            staged_group,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(format!("git-discard-cancel-{id_prefix}-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::X).size(px(12.)))
                                    .tooltip(self.tr("common.cancel"))
                                    .accessibility_label(self.tr("common.cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_discard_confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .invisible()
                    .group_hover(row_group, |style| style.visible())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .items_center()
                            .child(if staged_group {
                                Button::new(format!("git-unstage-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::Minus).size(px(13.)))
                                    .tooltip(self.tr("git.unstage"))
                                    .accessibility_label(self.tr("git.unstage"))
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_unstage(change_for_action.clone(), cx);
                                    }))
                            } else {
                                Button::new(format!("git-stage-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::Plus).size(px(13.)))
                                    .tooltip(self.tr("git.stage"))
                                    .accessibility_label(self.tr("git.stage"))
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_stage(change_for_action.clone(), cx);
                                    }))
                            })
                            .child(
                                Button::new(format!("git-discard-{id_prefix}-{index}"))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(5.))
                                    .icon(Icon::new(Lucide::RotateCcw).size(px(12.5)))
                                    .tooltip(self.tr("git.discard"))
                                    .accessibility_label(self.tr("git.discard"))
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_discard_confirm =
                                            Some((path_for_discard_arm.clone(), staged_group));
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .child(
                div()
                    .w(px(14.))
                    .flex()
                    .justify_center()
                    .flex_shrink_0()
                    .font_family(mono_font)
                    .font_bold()
                    .text_size(ui_px(10.5))
                    .text_color(rgb(badge_color))
                    .child(badge_letter),
            )
            .into_any_element()
    }

    fn render_git_panel(
        &self,
        palette: theme::Palette,
        render_now: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.git_panel_open {
            return None;
        }
        let mono_font = theme::font_mono();
        let diff_mode = git::git_diff_mode(&self.workspace);
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.git_error.clone() {
            sections.push(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.error))
                    .child(error)
                    .into_any_element(),
            );
        }
        if let Some(notice) = self.git_notice.clone() {
            sections.push(
                div()
                    .px_2p5()
                    .py_1()
                    .rounded(px(8.))
                    .bg(rgb(palette.success_bg))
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

            // 顶部精致分支胶囊
            let sync_subtitle = status.sync_label();
            sections.push(
                v_flex()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_1p5()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.surface))
                            .child(
                                Icon::new(Lucide::GitBranch)
                                    .size(px(14.))
                                    .text_color(rgb(palette.primary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(mono_font.clone())
                                    .font_semibold()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink))
                                    .child(status.branch_label()),
                            )
                            .when(status.ahead > 0, |this| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(999.))
                                        .bg(rgb(palette.success_bg))
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.success))
                                        .child(format!("↑{}", status.ahead)),
                                )
                            })
                            .when(status.behind > 0, |this| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(999.))
                                        .bg(rgb(palette.warning_bg))
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.warning))
                                        .child(format!("↓{}", status.behind)),
                                )
                            })
                            .child(
                                Button::new("git-pull")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(6.))
                                    .icon(Icon::new(Lucide::Download).size(px(13.)))
                                    .tooltip(self.tr("git.pull"))
                                    .accessibility_label(self.tr("git.pull"))
                                    .disabled(self.git_busy || !can_pull)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_pull(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-push")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(6.))
                                    .icon(Icon::new(Lucide::Upload).size(px(13.)))
                                    .tooltip(self.tr("git.push"))
                                    .accessibility_label(self.tr("git.push"))
                                    .disabled(self.git_busy || !can_push)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_push(cx);
                                    })),
                            )
                            .child(
                                Button::new("git-branch-toggle")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(6.))
                                    .icon(Icon::new(Lucide::GitBranchPlus).size(px(13.)))
                                    .tooltip(self.tr("git.switch_branch"))
                                    .accessibility_label(self.tr("git.switch_branch"))
                                    .when(self.git_branch_menu_open, |btn| {
                                        btn.bg(rgb(palette.selected))
                                    })
                                    .disabled(self.git_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git_branch_menu_open = !this.git_branch_menu_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("git-refresh")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .rounded(px(6.))
                                    .icon(Icon::new(Lucide::RefreshCw).size(px(13.)))
                                    .tooltip(self.tr("modal.common.refresh"))
                                    .accessibility_label(self.tr("modal.common.refresh"))
                                    .disabled(self.git_loading)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git(cx);
                                    })),
                            ),
                    )
                    .when_some(sync_subtitle, |this, sync| {
                        this.child(
                            div()
                                .px_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(mono_font.clone())
                                .text_size(ui_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(sync),
                        )
                    })
                    .into_any_element(),
            );

            // 分支切换与新建抽屉
            if self.git_branch_menu_open {
                let mut branch_rows: Vec<AnyElement> = Vec::new();
                for (index, branch) in self.git_branches.iter().enumerate() {
                    let name = branch.name.clone();
                    let current = branch.current;
                    branch_rows.push(
                        h_flex()
                            .id(format!("git-branch-{index}"))
                            .w_full()
                            .h(px(26.))
                            .px_2()
                            .gap_1p5()
                            .items_center()
                            .rounded(px(6.))
                            .when(current, |this| this.bg(rgb(palette.selected)))
                            .when(!current && !self.git_busy, |this| {
                                this.cursor_pointer()
                                    .hover(|style| style.bg(rgb(palette.hover)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_checkout(name.clone(), cx);
                                    }))
                            })
                            .child(
                                Icon::new(if current {
                                    Lucide::Check
                                } else {
                                    Lucide::GitBranch
                                })
                                .size(px(12.5))
                                .text_color(rgb(if current {
                                    palette.primary
                                } else {
                                    palette.ink_subtle
                                })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.5))
                                    .text_color(rgb(palette.ink))
                                    .child(branch.name.clone()),
                            )
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .gap_1p5()
                        .p_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .bg(rgb(palette.card))
                                        .px_2()
                                        .py(px(2.))
                                        .child(
                                            Textarea::new(&self.git_new_branch_input)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(26.)),
                                        ),
                                )
                                .child(
                                    Button::new("git-create-branch")
                                        .secondary()
                                        .small()
                                        .compact()
                                        .rounded(px(6.))
                                        .icon(Icon::new(Lucide::Plus).size(px(13.)))
                                        .label(self.tr("git.create_branch"))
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

            let staged_changes: Vec<git::GitChange> = status
                .changes
                .iter()
                .filter(|change| change.staged)
                .cloned()
                .collect();
            let unstaged_changes: Vec<git::GitChange> = status
                .changes
                .iter()
                .filter(|change| change.unstaged || change.untracked || change.conflict)
                .cloned()
                .collect();
            let has_staged = !staged_changes.is_empty();

            // 紧凑提交框
            sections.push(
                v_flex()
                    .gap_1p5()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        Textarea::new(&self.git_commit_message)
                            .appearance(false)
                            .bordered(false)
                            .h(px(44.)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .pt_1()
                            .border_t_1()
                            .border_color(rgb(palette.border))
                            .child(
                                Button::new("git-generate-commit")
                                    .ghost()
                                    .small()
                                    .compact()
                                    .rounded(px(6.))
                                    .icon(Icon::new(Lucide::Sparkles).size(px(13.)))
                                    .label(if self.git_generating_message {
                                        self.tr("git.cancel_generate")
                                    } else {
                                        self.tr("git.generate_commit")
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
                            )
                            .child(
                                Button::new("git-commit")
                                    .primary()
                                    .small()
                                    .compact()
                                    .rounded(px(6.))
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .icon(Icon::new(Lucide::Check).size(px(13.)))
                                    .label(if self.git_busy {
                                        self.tr("modal.common.processing")
                                    } else {
                                        self.tr("git.commit")
                                    })
                                    .disabled(self.git_busy || !has_staged)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_git_commit(window, cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );

            // 可折叠的暂存更改（Staged）与未暂存更改（Unstaged）分组
            if status.changes.is_empty() {
                sections.push(
                    div()
                        .px_2p5()
                        .py_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("git.clean_workspace"))
                        .into_any_element(),
                );
            } else {
                // Staged 分组
                let staged_collapsed =
                    git::is_git_section_collapsed(&self.workspace, git::GitSectionKind::Staged);
                let mut staged_rows: Vec<AnyElement> = Vec::new();
                if !staged_collapsed {
                    for (ix, change) in staged_changes.iter().enumerate() {
                        staged_rows.push(
                            self.render_git_change_row("staged", ix, change, true, palette, cx),
                        );
                    }
                }
                if !staged_changes.is_empty() {
                    sections.push(
                        v_flex()
                            .gap(px(2.))
                            .p_1p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                h_flex()
                                    .id("git-section-staged-hdr")
                                    .cursor_pointer()
                                    .px_1p5()
                                    .py_1()
                                    .gap_1p5()
                                    .items_center()
                                    .rounded(px(5.))
                                    .hover(|style| style.bg(rgb(palette.hover)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_git_section(git::GitSectionKind::Staged, cx);
                                    }))
                                    .child(
                                        Icon::new(if staged_collapsed {
                                            Lucide::ChevronRight
                                        } else {
                                            Lucide::ChevronDown
                                        })
                                        .size(px(12.))
                                        .text_color(rgb(palette.ink_subtle)),
                                    )
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_size(ui_px(11.5))
                                            .text_color(rgb(palette.ink))
                                            .child(self.tr("git.staged")),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded(px(999.))
                                            .bg(rgb(palette.success_bg))
                                            .font_family(mono_font.clone())
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.success))
                                            .child(staged_changes.len().to_string()),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(
                                                Button::new("git-unstage-all")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .rounded(px(5.))
                                                    .icon(Icon::new(Lucide::Minus).size(px(13.)))
                                                    .tooltip(self.tr("git.unstage_all"))
                                                    .accessibility_label(self.tr("git.unstage_all"))
                                                    .disabled(self.git_busy)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.git_unstage_all(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .children(staged_rows)
                            .into_any_element(),
                    );
                }

                // Unstaged 分组
                let unstaged_collapsed =
                    git::is_git_section_collapsed(&self.workspace, git::GitSectionKind::Unstaged);
                let mut unstaged_rows: Vec<AnyElement> = Vec::new();
                if !unstaged_collapsed {
                    for (ix, change) in unstaged_changes.iter().enumerate() {
                        unstaged_rows.push(
                            self.render_git_change_row("unstaged", ix, change, false, palette, cx),
                        );
                    }
                }
                if !unstaged_changes.is_empty() {
                    sections.push(
                        v_flex()
                            .gap(px(2.))
                            .p_1p5()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .child(
                                h_flex()
                                    .id("git-section-unstaged-hdr")
                                    .cursor_pointer()
                                    .px_1p5()
                                    .py_1()
                                    .gap_1p5()
                                    .items_center()
                                    .rounded(px(5.))
                                    .hover(|style| style.bg(rgb(palette.hover)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_git_section(git::GitSectionKind::Unstaged, cx);
                                    }))
                                    .child(
                                        Icon::new(if unstaged_collapsed {
                                            Lucide::ChevronRight
                                        } else {
                                            Lucide::ChevronDown
                                        })
                                        .size(px(12.))
                                        .text_color(rgb(palette.ink_subtle)),
                                    )
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_size(ui_px(11.5))
                                            .text_color(rgb(palette.ink))
                                            .child(self.tr("git.unstaged")),
                                    )
                                    .child(
                                        div()
                                            .px_1p5()
                                            .rounded(px(999.))
                                            .bg(rgb(palette.warning_bg))
                                            .font_family(mono_font.clone())
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.warning))
                                            .child(unstaged_changes.len().to_string()),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        div()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(
                                                Button::new("git-stage-all")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .rounded(px(5.))
                                                    .icon(Icon::new(Lucide::Plus).size(px(13.)))
                                                    .tooltip(self.tr("git.stage_all"))
                                                    .accessibility_label(self.tr("git.stage_all"))
                                                    .disabled(self.git_busy)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.git_stage_all(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .children(unstaged_rows)
                            .into_any_element(),
                    );
                }
            }

            // 选中文件的精美 Diff 视图（Tree-sitter + 行号 + Unified/Split 图标切换）
            if let Some((path, mode)) = self.git_selected.clone() {
                let mode_tag = match mode {
                    GitDiffMode::Staged => self.tr("git.staged"),
                    GitDiffMode::Unstaged => self.tr("git.unstaged"),
                    GitDiffMode::Branch => self.tr("git.branch_compare"),
                };
                let diff_body: AnyElement = if self.git_diff_loading {
                    div()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("git.diff_loading"))
                        .into_any_element()
                } else if let Some(error) = self.git_diff_error.clone() {
                    div()
                        .p_2p5()
                        .rounded(px(8.))
                        .bg(rgb(palette.error_bg))
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element()
                } else if let Some(diff) = self.git_diff.clone() {
                    self.render_diff_viewer(
                        "git", &path, &diff, diff_mode, palette, 500.0, window, cx,
                    )
                } else {
                    div().into_any_element()
                };

                sections.push(
                    v_flex()
                        .gap_1p5()
                        .p_2()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.surface))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Icon::new(Lucide::FileDiff)
                                        .size(px(13.5))
                                        .text_color(rgb(palette.primary)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(mono_font.clone())
                                        .font_semibold()
                                        .text_size(ui_px(11.5))
                                        .text_color(rgb(palette.ink))
                                        .child(path),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(rgb(palette.card))
                                        .border_1()
                                        .border_color(rgb(palette.border))
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(mode_tag),
                                )
                                .child(self.render_diff_mode_switch(
                                    "git-diff-mode",
                                    diff_mode,
                                    palette,
                                    cx,
                                )),
                        )
                        .child(diff_body)
                        .into_any_element(),
                );
            }

            // 可折叠分支比较
            if let Some(comparison) = self.git_comparison.clone()
                && !comparison.files.is_empty()
            {
                let collapsed =
                    git::is_git_section_collapsed(&self.workspace, git::GitSectionKind::Comparison);
                let mut rows: Vec<AnyElement> = Vec::new();
                if !collapsed {
                    for (index, file) in comparison.files.iter().take(50).enumerate() {
                        let selected = self.git_selected.as_ref().is_some_and(|(path, mode)| {
                            path == &file.path && *mode == GitDiffMode::Branch
                        });
                        let path_for_click = file.path.clone();
                        let (icon, icon_color) =
                            file_icon_for_path(Path::new(&file.path), &palette);
                        rows.push(
                            h_flex()
                                .id(format!("git-compare-row-{index}"))
                                .w_full()
                                .h(px(26.))
                                .px_2()
                                .gap_1p5()
                                .items_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .when(selected, |this| this.bg(rgb(palette.selected)))
                                .when(!selected, |this| {
                                    this.hover(|style| style.bg(rgb(palette.hover)))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_select_compare_diff(path_for_click.clone(), cx);
                                }))
                                .child(Icon::new(icon).size(px(13.)).text_color(rgb(icon_color)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(11.))
                                        .child(file.path.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1()
                                        .rounded(px(4.))
                                        .bg(rgb(palette.surface))
                                        .text_size(ui_px(9.5))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(file.kind_label().to_owned()),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.diff_added_fg))
                                        .child(format!("+{}", file.added)),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.diff_removed_fg))
                                        .child(format!("−{}", file.removed)),
                                )
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap(px(2.))
                        .p_1p5()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            h_flex()
                                .id("git-section-compare-hdr")
                                .cursor_pointer()
                                .px_1p5()
                                .py_1()
                                .gap_1p5()
                                .items_center()
                                .rounded(px(5.))
                                .hover(|style| style.bg(rgb(palette.hover)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_git_section(git::GitSectionKind::Comparison, cx);
                                }))
                                .child(
                                    Icon::new(if collapsed {
                                        Lucide::ChevronRight
                                    } else {
                                        Lucide::ChevronDown
                                    })
                                    .size(px(12.))
                                    .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(
                                    Icon::new(Lucide::GitCompare)
                                        .size(px(13.))
                                        .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(11.5))
                                        .font_medium()
                                        .child(format!(
                                            "{} · {}",
                                            self.tr("git.branch_compare"),
                                            comparison.label
                                        )),
                                ),
                        )
                        .children(rows)
                        .into_any_element(),
                );
            }

            // 可折叠检查点
            let cp_collapsed =
                git::is_git_section_collapsed(&self.workspace, git::GitSectionKind::Checkpoints);
            let mut cp_rows: Vec<AnyElement> = Vec::new();
            if !cp_collapsed {
                for (index, checkpoint) in self.git_checkpoints.iter().enumerate() {
                    let id = checkpoint.checkpoint_id.clone();
                    let id_short: String = id.chars().take(16).collect();
                    let age = format_relative_age(checkpoint.created_at, render_now);
                    let restore_confirm =
                        self.git_checkpoint_restore_confirm.as_deref() == Some(id.as_str());
                    let force_target =
                        self.git_checkpoint_force_target.as_deref() == Some(id.as_str());
                    let delete_confirm =
                        self.git_checkpoint_delete_confirm.as_deref() == Some(id.as_str());
                    let row_group = SharedString::from(format!("git-cp-row-{index}"));
                    let mut cp_actions: Vec<AnyElement> = Vec::new();
                    if force_target {
                        let id_for_click = id.clone();
                        cp_actions.push(
                            Button::new(format!("git-cp-force-{index}"))
                                .danger()
                                .xsmall()
                                .compact()
                                .label(self.tr("git.force_restore"))
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), true, cx);
                                }))
                                .into_any_element(),
                        );
                        cp_actions.push(
                            Button::new(format!("git-cp-force-cancel-{index}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_force_target = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if restore_confirm {
                        let id_for_click = id.clone();
                        cp_actions.push(
                            Button::new(format!("git-cp-restore-ok-{index}"))
                                .primary()
                                .xsmall()
                                .compact()
                                .label(self.tr("git.restore_checkpoint"))
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_restore_checkpoint(id_for_click.clone(), false, cx);
                                }))
                                .into_any_element(),
                        );
                        cp_actions.push(
                            Button::new(format!("git-cp-restore-cancel-{index}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_restore_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else if delete_confirm {
                        let id_for_click = id.clone();
                        cp_actions.push(
                            Button::new(format!("git-cp-del-ok-{index}"))
                                .danger()
                                .xsmall()
                                .compact()
                                .label(self.tr("modal.common.confirm_delete"))
                                .disabled(self.git_checkpoint_busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git_delete_checkpoint(id_for_click.clone(), cx);
                                }))
                                .into_any_element(),
                        );
                        cp_actions.push(
                            Button::new(format!("git-cp-del-cancel-{index}"))
                                .ghost()
                                .xsmall()
                                .compact()
                                .icon(Icon::new(Lucide::X).size(px(12.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git_checkpoint_delete_confirm = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    } else {
                        let id_r = id.clone();
                        let id_d = id.clone();
                        cp_actions.push(
                            div()
                                .invisible()
                                .group_hover(row_group.clone(), |style| style.visible())
                                .child(
                                    h_flex()
                                        .gap(px(2.))
                                        .child(
                                            Button::new(format!("git-cp-restore-{index}"))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .icon(Icon::new(Lucide::RotateCcw).size(px(12.5)))
                                                .tooltip(self.tr("git.restore_checkpoint"))
                                                .accessibility_label(
                                                    self.tr("git.restore_checkpoint"),
                                                )
                                                .disabled(self.git_checkpoint_busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.git_checkpoint_restore_confirm =
                                                        Some(id_r.clone());
                                                    this.git_checkpoint_force_target = None;
                                                    this.git_checkpoint_delete_confirm = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(format!("git-cp-del-{index}"))
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .icon(Icon::new(Lucide::Trash).size(px(12.5)))
                                                .tooltip(self.tr("topbar.menu.delete"))
                                                .accessibility_label(self.tr("topbar.menu.delete"))
                                                .disabled(self.git_checkpoint_busy)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.git_checkpoint_delete_confirm =
                                                        Some(id_d.clone());
                                                    this.git_checkpoint_restore_confirm = None;
                                                    this.git_checkpoint_force_target = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    cp_rows.push(
                        h_flex()
                            .id(format!("git-cp-{index}"))
                            .group(row_group)
                            .h(px(26.))
                            .px_2()
                            .gap_1p5()
                            .items_center()
                            .rounded(px(6.))
                            .hover(|style| style.bg(rgb(palette.hover)))
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink))
                                    .child(id_short),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(age),
                            )
                            .children(cp_actions)
                            .into_any_element(),
                    );
                }
            }
            sections.push(
                v_flex()
                    .gap(px(2.))
                    .p_1p5()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        h_flex()
                            .id("git-section-checkpoints-hdr")
                            .cursor_pointer()
                            .px_1p5()
                            .py_1()
                            .gap_1p5()
                            .items_center()
                            .rounded(px(5.))
                            .hover(|style| style.bg(rgb(palette.hover)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_git_section(git::GitSectionKind::Checkpoints, cx);
                            }))
                            .child(
                                Icon::new(if cp_collapsed {
                                    Lucide::ChevronRight
                                } else {
                                    Lucide::ChevronDown
                                })
                                .size(px(12.))
                                .text_color(rgb(palette.ink_subtle)),
                            )
                            .child(div().text_size(ui_px(11.5)).font_medium().child(format!(
                                "{} · {}",
                                self.tr("git.checkpoints"),
                                self.git_checkpoints.len()
                            )))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        Button::new("git-create-checkpoint")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .rounded(px(5.))
                                            .icon(Icon::new(Lucide::Plus).size(px(13.)))
                                            .tooltip(self.tr("git.create_checkpoint"))
                                            .accessibility_label(self.tr("git.create_checkpoint"))
                                            .disabled(self.git_checkpoint_busy)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git_create_checkpoint(cx);
                                            })),
                                    ),
                            ),
                    )
                    .children(cp_rows)
                    .into_any_element(),
            );

            // 可折叠提交日志
            if !self.git_log.is_empty() {
                let log_collapsed =
                    git::is_git_section_collapsed(&self.workspace, git::GitSectionKind::Log);
                let mut log_rows: Vec<AnyElement> = Vec::new();
                if !log_collapsed {
                    for commit in self.git_log.iter().take(20) {
                        let short_hash: String = commit.hash.chars().take(7).collect();
                        let ref_badges: Vec<AnyElement> = commit
                            .refs
                            .iter()
                            .take(2)
                            .map(|reference| {
                                let (bg, fg, label) = match reference.kind {
                                    git::GitRefKind::Head => {
                                        (palette.selected, palette.primary, "HEAD".to_owned())
                                    }
                                    git::GitRefKind::Tag => (
                                        palette.warning_bg,
                                        palette.warning,
                                        format!("tag:{}", reference.name),
                                    ),
                                    git::GitRefKind::Branch => {
                                        (palette.info_bg, palette.info, reference.name.clone())
                                    }
                                    git::GitRefKind::Remote => (
                                        palette.surface,
                                        palette.ink_subtle,
                                        reference.name.clone(),
                                    ),
                                };
                                div()
                                    .flex_shrink_0()
                                    .px_1()
                                    .rounded(px(4.))
                                    .bg(rgb(bg))
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(9.5))
                                    .text_color(rgb(fg))
                                    .child(label)
                                    .into_any_element()
                            })
                            .collect();
                        let when = commit
                            .authored_at_ms
                            .map(|ts| format_relative_age(ts, render_now))
                            .unwrap_or_default();
                        let meta = match (commit.author_name.as_deref(), when.as_str()) {
                            (Some(author), "") => author.to_owned(),
                            (Some(author), age) => format!("{author} · {age}"),
                            (None, age) => age.to_owned(),
                        };
                        log_rows.push(
                            h_flex()
                                .px_2()
                                .py_1()
                                .gap_1p5()
                                .items_center()
                                .rounded(px(6.))
                                .hover(|style| style.bg(rgb(palette.hover)))
                                .child(
                                    Icon::new(Lucide::GitCommitHorizontal)
                                        .size(px(13.))
                                        .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_size(ui_px(10.5))
                                        .text_color(rgb(palette.primary))
                                        .flex_shrink_0()
                                        .child(short_hash),
                                )
                                .children(ref_badges)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(ui_px(11.5))
                                        .text_color(rgb(palette.ink))
                                        .child(commit.subject.clone()),
                                )
                                .when(!meta.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(ui_px(10.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(meta),
                                    )
                                })
                                .into_any_element(),
                        );
                    }
                }
                sections.push(
                    v_flex()
                        .gap(px(2.))
                        .p_1p5()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            h_flex()
                                .id("git-section-log-hdr")
                                .cursor_pointer()
                                .px_1p5()
                                .py_1()
                                .gap_1p5()
                                .items_center()
                                .rounded(px(5.))
                                .hover(|style| style.bg(rgb(palette.hover)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_git_section(git::GitSectionKind::Log, cx);
                                }))
                                .child(
                                    Icon::new(if log_collapsed {
                                        Lucide::ChevronRight
                                    } else {
                                        Lucide::ChevronDown
                                    })
                                    .size(px(12.))
                                    .text_color(rgb(palette.ink_subtle)),
                                )
                                .child(div().text_size(ui_px(11.5)).font_medium().child(format!(
                                    "{} · {}",
                                    self.tr("git.commit_log"),
                                    self.git_log.len()
                                ))),
                        )
                        .children(log_rows)
                        .into_any_element(),
                );
            }
        } else if self.git_loading {
            sections.push(
                div()
                    .p_3()
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("modal.common.loading"))
                    .into_any_element(),
            );
        } else if self.git_error.is_none() {
            sections.push(
                div()
                    .p_3()
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("git.clean_workspace"))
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
                .children(sections)
                .into_any_element(),
        )
    }

    // ── 变更面板：轮次变更 + Tree-sitter Diff 视图 + 安全回退 ──

    fn render_changes_panel(
        &self,
        palette: theme::Palette,
        _draft_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.changes_panel_open {
            return None;
        }
        let mono_font = theme::font_mono();
        let diff_mode = git::git_diff_mode(&self.workspace);
        let turn_changes = self.conversation_state.turn_change_entries();
        let selected = self.changes_selected;
        let selected_entry =
            selected.and_then(|row_id| turn_changes.iter().find(|entry| entry.row_id == row_id));
        let loading = self.changes_loading;
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(error) = self.changes_error.clone() {
            sections.push(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(8.))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.error))
                    .child(error)
                    .into_any_element(),
            );
        }
        if self.draft_mode || turn_changes.is_empty() {
            sections.push(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("git.changes_empty"))
                    .into_any_element(),
            );
        } else {
            let mut turn_buttons: Vec<AnyElement> = Vec::new();
            for entry in &turn_changes {
                let active = selected == Some(entry.row_id);
                let row_id = entry.row_id;
                let label = format!("#{} · {}", entry.row_id, entry.summary());
                let button = Button::new(format!("changes-turn-{row_id}"))
                    .small()
                    .compact()
                    .rounded(px(7.))
                    .label(label);
                let button = if active {
                    button
                        .secondary()
                        .bg(rgb(palette.selected))
                        .text_color(rgb(palette.ink))
                        .border_1()
                        .border_color(rgb(palette.border_strong))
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
                    .text_size(ui_px(11.5))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("modal.common.loading"))
                    .into_any_element(),
            );
        }

        for (index, file) in self.changes_report.iter().enumerate() {
            let (file_icon, icon_color) = file_icon_for_path(Path::new(&file.path), &palette);
            let mut card_children: Vec<AnyElement> = vec![
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        Icon::new(file_icon)
                            .size(px(14.))
                            .text_color(rgb(icon_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(mono_font.clone())
                            .font_semibold()
                            .text_size(ui_px(11.5))
                            .text_color(rgb(palette.ink))
                            .child(file.path.clone()),
                    )
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .text_size(ui_px(10.5))
                            .text_color(rgb(palette.diff_added_fg))
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .text_size(ui_px(10.5))
                            .text_color(rgb(palette.diff_removed_fg))
                            .child(format!("−{}", file.deletions)),
                    )
                    .into_any_element(),
                div()
                    .text_size(ui_px(10.5))
                    .text_color(rgb(palette.ink_subtle))
                    .child(file.tools_label())
                    .into_any_element(),
            ];
            if !file.patch_lines.is_empty() {
                let raw_patch = file.patch_lines.join("\n");
                let diff_id = format!("changes-{index}");
                card_children.push(self.render_diff_viewer(
                    &diff_id, &file.path, &raw_patch, diff_mode, palette, 320.0, window, cx,
                ));
            }
            sections.push(
                v_flex()
                    .gap_1p5()
                    .p_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .children(card_children)
                    .into_any_element(),
            );
        }

        if let Some(entry) = selected_entry
            && entry.can_rewind
        {
            if let Some(error) = self.rewind_error.clone() {
                sections.push(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .bg(rgb(palette.error_bg))
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if let Some(notice) = self.rewind_notice.clone() {
                sections.push(
                    div()
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .bg(rgb(palette.success_bg))
                        .text_size(ui_px(11.5))
                        .text_color(rgb(palette.success))
                        .child(notice)
                        .into_any_element(),
                );
            }
            if let Some(preview) = &self.rewind_preview {
                let rewinding = self.rewinding;
                let confirm = self.rewind_confirm;
                let count_str = preview.safe_files.len().to_string();
                let apply_disabled =
                    rewinding || !preview.can_apply || preview.safe_files.is_empty();
                let apply_label = if rewinding {
                    self.tr("modal.common.processing").to_owned()
                } else if confirm {
                    crate::i18n::format(self.locale, "git.confirm_rewind", &[("count", &count_str)])
                } else {
                    crate::i18n::format(self.locale, "git.rewind_files", &[("count", &count_str)])
                };
                let mut rewind_rows: Vec<AnyElement> = Vec::new();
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
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.))
                                    .child(item.path.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.5))
                                    .text_color(rgb(palette.success))
                                    .child(item.action_label().to_owned()),
                            )
                            .into_any_element(),
                    );
                }
                for item in &preview.unsafe_files {
                    let reason = item.reason_label().unwrap_or("conflict").to_owned();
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
                                    .font_family(mono_font.clone())
                                    .text_size(ui_px(11.))
                                    .child(item.path.clone()),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.5))
                                    .text_color(rgb(palette.error))
                                    .child(reason),
                            )
                            .into_any_element(),
                    );
                }
                let mut controls: Vec<AnyElement> = vec![
                    Button::new("rewind-apply")
                        .secondary()
                        .small()
                        .compact()
                        .rounded(px(6.))
                        .icon(Icon::new(Lucide::RotateCcw).size(px(13.)))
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
                            .small()
                            .compact()
                            .rounded(px(6.))
                            .label(self.tr("common.cancel"))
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
                        .gap_1p5()
                        .pt_1()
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
                        .bg(rgb(palette.paper))
                        .children(rewind_rows)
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
                        .gap_1p5()
                        .child(
                            Icon::new(Lucide::FileDiff)
                                .size_4()
                                .text_color(rgb(palette.primary)),
                        )
                        .child(
                            div()
                                .font_semibold()
                                .text_size(ui_px(13.))
                                .child(self.tr("topbar.inspector.changes")),
                        )
                        .child(div().flex_1())
                        .child(self.render_diff_mode_switch(
                            "changes-diff-mode",
                            diff_mode,
                            palette,
                            cx,
                        ))
                        .child(
                            Button::new("changes-refresh")
                                .ghost()
                                .xsmall()
                                .compact()
                                .rounded(px(6.))
                                .icon(Icon::new(Lucide::RefreshCw).size(px(13.)))
                                .tooltip(self.tr("modal.common.refresh"))
                                .accessibility_label(self.tr("modal.common.refresh"))
                                .disabled(loading || self.rewinding)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_changes(None, cx);
                                })),
                        ),
                )
                .children(sections)
                .into_any_element(),
        )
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
