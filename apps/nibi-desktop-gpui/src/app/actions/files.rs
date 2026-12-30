//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_file_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_panel_open = !self.file_panel_open;
        if self.file_panel_open {
            self.file_current_dir = self.workspace.clone();
            if !files::has_demo_file_tree(&self.workspace) {
                self.file_selected = None;
                self.file_line_focus = None;
            }
            self.file_editing = false;
            self.file_rename_path = None;
            self.file_delete_confirm_path = None;
            self.file_search_results = None;
            self.file_search_loading = false;
            self.file_error = None;
            self.file_notice = None;
            self.file_search
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.refresh_file_directory(cx);
        } else {
            self.file_editing = false;
            self.file_rename_path = None;
            self.file_delete_confirm_path = None;
        }
        let _ = window;
        cx.notify();
    }

    pub(in crate::app) fn refresh_file_directory(&mut self, cx: &mut Context<Self>) {
        if !files::has_demo_file_tree(&self.workspace) {
            let root = self.workspace.clone();
            self.file_current_dir = root.clone();
            match files::list_directory(&root, &root) {
                Ok(entries) => {
                    self.file_entries = entries;
                    self.file_error = None;
                }
                Err(error) => {
                    self.file_entries.clear();
                    self.file_error = Some(error);
                }
            }
            files::refresh_expanded_tree_dirs(&root);
        }
        self.file_delete_confirm_path = None;
        cx.notify();
    }

    pub(in crate::app) fn toggle_file_tree_dir(
        &mut self,
        relative_path: String,
        abs_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match files::toggle_tree_dir(&self.workspace, &relative_path, &abs_path) {
            Ok(_) => {
                self.file_error = None;
            }
            Err(error) => {
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn collapse_all_file_tree(&mut self, cx: &mut Context<Self>) {
        files::collapse_all_tree_dirs(&self.workspace);
        cx.notify();
    }

    pub(in crate::app) fn create_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_new_file_in_dir(self.workspace.clone(), window, cx);
    }

    pub(in crate::app) fn create_new_file_in_dir(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start_dir = if files::is_within_root(&dir, &self.workspace) {
            dir
        } else {
            self.workspace.clone()
        };
        let receiver = cx.prompt_for_new_path(&start_dir, Some("untitled.md"));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| match result {
                    Ok(Ok(Some(path))) => match files::create_text_file(&path, &workspace) {
                        Ok(()) => {
                            files::expand_ancestors_for_path(&workspace, &path);
                            app.file_error = None;
                            app.file_notice = Some(format!(
                                "已创建 {}",
                                files::relative_label(&path, &workspace)
                            ));
                            app.refresh_file_directory(cx);
                            app.select_file(path, window, cx);
                        }
                        Err(error) => {
                            app.file_error = Some(error);
                            cx.notify();
                        }
                    },
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.file_error = Some(format!("打开保存对话框失败：{error}"));
                        cx.notify();
                    }
                    Err(_) => {}
                })
                .ok();
        })
        .detach();
    }

    pub(in crate::app) fn create_new_folder_in_dir(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start_dir = if files::is_within_root(&dir, &self.workspace) {
            dir
        } else {
            self.workspace.clone()
        };
        let receiver = cx.prompt_for_new_path(&start_dir, Some("new-folder"));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, _, cx| match result {
                    Ok(Ok(Some(path))) => match files::create_directory(&path, &workspace) {
                        Ok(()) => {
                            files::expand_ancestors_for_path(&workspace, &path);
                            app.file_error = None;
                            app.file_notice = Some(format!(
                                "已创建 {}",
                                files::relative_label(&path, &workspace)
                            ));
                            app.refresh_file_directory(cx);
                        }
                        Err(error) => {
                            app.file_error = Some(error);
                            cx.notify();
                        }
                    },
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.file_error = Some(format!("打开新建文件夹对话框失败：{error}"));
                        cx.notify();
                    }
                    Err(_) => {}
                })
                .ok();
        })
        .detach();
    }

    pub(in crate::app) fn copy_file_relative_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let relative = files::relative_label(path, &self.workspace);
        cx.write_to_clipboard(ClipboardItem::new_string(relative.clone()));
        self.file_notice = Some(relative);
        cx.notify();
    }

    pub(in crate::app) fn copy_selected_file_content(&mut self, cx: &mut Context<Self>) {
        let Some((_, preview)) = self.file_selected.as_ref() else {
            return;
        };
        let Some(text) = preview.text_content() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        self.file_notice = Some(self.tr("files.copy_content").to_owned());
        cx.notify();
    }

    pub(in crate::app) fn select_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_file_with_focus(path, Vec::new(), window, cx);
    }

    pub(in crate::app) fn select_file_with_focus(
        &mut self,
        path: PathBuf,
        ranges: Vec<files::FileLineRange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.file_tree_html_click_opens_browser
            && path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
                })
        {
            self.open_local_html_in_browser(&path, window, cx);
            return;
        }
        match files::read_file_preview(&path, &self.workspace) {
            Ok(preview) => {
                self.file_editing = false;
                self.file_rename_path = None;
                self.file_delete_confirm_path = None;
                self.file_notice = None;
                self.file_error = None;
                self.file_line_focus = clamp_line_focus(&preview, &ranges);
                if let Some((start, _)) = self.file_line_focus {
                    self.file_preview_scroll
                        .scroll_to_item_strict(start.saturating_sub(1), ScrollStrategy::Top);
                }
                self.file_selected = Some((path, preview));
            }
            Err(error) => {
                self.file_selected = None;
                self.file_line_focus = None;
                self.file_editing = false;
                self.file_error = Some(error);
            }
        }
        let _ = window;
        cx.notify();
    }

    /// 会话 Markdown 链接点击：本地文件进入文件面板并定位行号；http(s) 走系统浏览器。
    pub(in crate::app) fn open_message_link(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = url.trim();
        if url.is_empty() {
            return;
        }
        if url.starts_with("http://") || url.starts_with("https://") {
            if let Err(error) = crate::account::open_url(url) {
                self.status_notice = Some(error);
                cx.notify();
            }
            return;
        }
        if url.starts_with("nibi-session://") {
            if let Some(session_id) = crate::model::parse_session_link_target(url)
                && self.sessions.iter().any(|session| session.id == session_id)
            {
                self.activate_session(session_id, cx);
            } else {
                self.status_notice = Some("来源会话已删除或不可用。".to_owned());
                cx.notify();
            }
            return;
        }
        match files::resolve_file_link(&self.workspace, url) {
            Ok(target) => {
                self.file_panel_open = true;
                files::expand_ancestors_for_path(&self.workspace, &target.path);
                self.refresh_file_directory(cx);
                self.select_file_with_focus(target.path, target.line_ranges, window, cx);
            }
            Err(error) => {
                self.status_notice = Some(format!("无法打开文件链接：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn file_search_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.file_search.read(cx).value().trim().to_owned();
        self.file_search_request = self.file_search_request.wrapping_add(1);
        let request = self.file_search_request;
        if query.is_empty() {
            self.file_search_results = None;
            self.file_search_loading = false;
            cx.notify();
            return;
        }
        let workspace = self.workspace.clone();
        let workspace_for_check = workspace.clone();
        self.file_search_loading = true;
        cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    files::search_workspace_files(&workspace, &query, files::WORKSPACE_SEARCH_LIMIT)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity
                    .update_in(cx, |app, _, cx| {
                        if app.file_search_request != request
                            || app.workspace != workspace_for_check
                        {
                            return;
                        }
                        app.file_search_loading = false;
                        app.file_search_results = Some(results);
                        cx.notify();
                    })
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_workspace_search_entry(
        &mut self,
        entry: files::WorkspaceMentionFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.file_search_results = None;
        self.file_search_loading = false;
        self.file_search_request = self.file_search_request.wrapping_add(1);
        let path = self
            .workspace
            .join(entry.relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if entry.is_dir {
            files::expand_ancestors_for_path(&self.workspace, &path);
            let _ = files::toggle_tree_dir(&self.workspace, &entry.relative, &path);
            self.refresh_file_directory(cx);
        } else {
            files::expand_ancestors_for_path(&self.workspace, &path);
            self.refresh_file_directory(cx);
            self.select_file_with_focus(path, Vec::new(), window, cx);
        }
    }

    pub(in crate::app) fn begin_rename_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            self.file_error = Some("文件名不能为空。".to_owned());
            cx.notify();
            return;
        };
        self.file_rename_input
            .update(cx, |state, cx| state.set_value(name, window, cx));
        self.file_rename_path = Some(path);
        self.file_delete_confirm_path = None;
        self.file_error = None;
        self.file_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn cancel_rename_file(&mut self, cx: &mut Context<Self>) {
        self.file_rename_path = None;
        cx.notify();
    }

    pub(in crate::app) fn submit_rename_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(old_path) = self.file_rename_path.clone() else {
            return;
        };
        let new_name = self.file_rename_input.read(cx).value().trim().to_owned();
        match files::rename_path(&old_path, &new_name, &self.workspace) {
            Ok(new_path) => {
                self.file_rename_path = None;
                self.file_error = None;
                self.file_notice = Some(format!(
                    "已重命名为 {}",
                    files::relative_label(&new_path, &self.workspace)
                ));
                let selected_is_renamed = self
                    .file_selected
                    .as_ref()
                    .is_some_and(|(path, _)| path == &old_path);
                let selected_under_renamed = self
                    .file_selected
                    .as_ref()
                    .is_some_and(|(path, _)| path.starts_with(&old_path));
                self.refresh_file_directory(cx);
                if selected_is_renamed {
                    let focus = self
                        .file_line_focus
                        .map(|(start, end)| {
                            vec![files::FileLineRange {
                                start_line: start,
                                end_line: end,
                            }]
                        })
                        .unwrap_or_default();
                    self.select_file_with_focus(new_path, focus, window, cx);
                } else if selected_under_renamed {
                    self.file_selected = None;
                    self.file_line_focus = None;
                }
            }
            Err(error) => {
                self.file_error = Some(error);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn delete_file_entry(
        &mut self,
        path: PathBuf,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.file_delete_confirm_path.as_ref() != Some(&path) {
            self.file_delete_confirm_path = Some(path);
            self.file_rename_path = None;
            self.file_error = None;
            self.file_notice = Some("再次点击「确认删除」以移除该项。".to_owned());
            cx.notify();
            return;
        }
        let label = files::relative_label(&path, &self.workspace);
        match files::delete_path(&path, &self.workspace) {
            Ok(()) => {
                self.file_delete_confirm_path = None;
                let selected_removed = self
                    .file_selected
                    .as_ref()
                    .is_some_and(|(selected, _)| selected == &path || selected.starts_with(&path));
                if selected_removed {
                    self.file_selected = None;
                    self.file_line_focus = None;
                    self.file_editing = false;
                }
                self.file_error = None;
                self.file_notice = Some(format!("已删除 {label}"));
                self.refresh_file_directory(cx);
            }
            Err(error) => {
                self.file_delete_confirm_path = None;
                self.file_error = Some(error);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn save_file_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, preview)) = self.file_selected.clone() else {
            return;
        };
        if !preview.editable {
            self.file_error = Some("当前文件不可编辑或内容已截断，无法另存。".to_owned());
            cx.notify();
            return;
        }
        let content = if self.file_editing {
            self.file_editor.read(cx).value().to_string()
        } else {
            match preview.text_content() {
                Some(text) => text.to_owned(),
                None => return,
            }
        };
        let default_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled.txt".to_owned());
        let start_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.file_current_dir.clone());
        let receiver = cx.prompt_for_new_path(&start_dir, Some(&default_name));
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| match result {
                    Ok(Ok(Some(new_path))) => {
                        match files::save_text_file_as(&new_path, &workspace, &content) {
                            Ok(()) => {
                                files::expand_ancestors_for_path(&workspace, &new_path);
                                app.file_editing = false;
                                app.file_error = None;
                                app.file_notice = Some(format!(
                                    "已另存为 {}",
                                    files::relative_label(&new_path, &workspace)
                                ));
                                app.refresh_file_directory(cx);
                                app.select_file(new_path, window, cx);
                            }
                            Err(error) => {
                                app.file_error = Some(error);
                                cx.notify();
                            }
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        app.file_error = Some(format!("打开保存对话框失败：{error}"));
                        cx.notify();
                    }
                    Err(_) => {}
                })
                .ok();
        })
        .detach();
    }

    pub(in crate::app) fn begin_edit_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, preview)) = self.file_selected.clone() else {
            return;
        };
        if !preview.editable {
            return;
        }
        let Some(text) = preview.text_content().map(str::to_owned) else {
            return;
        };
        self.file_editor
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.file_editing = true;
        self.file_error = None;
        self.file_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn cancel_edit_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file_editing = false;
        self.file_notice = None;
        if let Some((_, preview)) = self.file_selected.clone()
            && let Some(text) = preview.text_content().map(str::to_owned)
        {
            self.file_editor
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
        cx.notify();
    }

    pub(in crate::app) fn save_file(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.file_selected.clone() else {
            return;
        };
        if !self.file_editing {
            return;
        }
        let content = self.file_editor.read(cx).value().to_string();
        match files::save_text_file(&path, &self.workspace, &content) {
            Ok(()) => {
                self.file_editing = false;
                match files::read_file_preview(&path, &self.workspace) {
                    Ok(preview) => {
                        self.file_error = None;
                        if let Some((start, end)) = self.file_line_focus {
                            self.file_line_focus = clamp_line_focus(
                                &preview,
                                &[files::FileLineRange {
                                    start_line: start,
                                    end_line: end,
                                }],
                            );
                        }
                        self.file_selected = Some((path.clone(), preview));
                    }
                    Err(error) => {
                        self.file_error = Some(error);
                    }
                }
                self.file_notice = Some(format!(
                    "已保存 {}",
                    files::relative_label(&path, &self.workspace)
                ));
                let root = self.workspace.clone();
                if let Ok(entries) = files::list_directory(&root, &root) {
                    self.file_entries = entries;
                }
                files::refresh_expanded_tree_dirs(&root);
            }
            Err(error) => {
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }
}

fn clamp_line_focus(
    preview: &files::FilePreview,
    ranges: &[files::FileLineRange],
) -> Option<(usize, usize)> {
    let first = ranges.first()?;
    let line_count = match &preview.preview {
        AttachmentPreview::Text { text, .. } | AttachmentPreview::Document { text, .. } => {
            text.split('\n').count().max(1)
        }
        _ => return None,
    };
    let start = first.start_line.clamp(1, line_count);
    let end = first
        .end_line
        .max(first.start_line)
        .min(line_count)
        .max(start);
    Some((start, end))
}
