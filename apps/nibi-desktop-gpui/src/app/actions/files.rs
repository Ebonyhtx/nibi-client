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
            self.file_selected = None;
            self.file_editing = false;
            self.file_error = None;
            self.file_notice = None;
            self.file_search
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.refresh_file_directory(cx);
        } else {
            self.file_editing = false;
        }
        let _ = window;
        cx.notify();
    }

    pub(in crate::app) fn refresh_file_directory(&mut self, cx: &mut Context<Self>) {
        let dir = self.file_current_dir.clone();
        let root = self.workspace.clone();
        match files::list_directory(&dir, &root) {
            Ok(entries) => {
                self.file_entries = entries;
                self.file_error = None;
            }
            Err(error) => {
                self.file_entries.clear();
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn enter_file_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !files::is_within_root(&path, &self.workspace) {
            self.file_error = Some("路径不在当前工作区内。".to_owned());
            cx.notify();
            return;
        }
        self.file_current_dir = path;
        self.file_selected = None;
        self.file_editing = false;
        self.file_notice = None;
        self.refresh_file_directory(cx);
    }

    pub(in crate::app) fn go_up_file_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = files::parent_directory(&self.file_current_dir, &self.workspace) {
            self.file_current_dir = parent;
            self.file_selected = None;
            self.file_editing = false;
            self.file_notice = None;
            self.refresh_file_directory(cx);
        }
    }

    pub(in crate::app) fn create_new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_new_path(&self.file_current_dir, Some("untitled.md"));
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
                            if let Some(parent) = path.parent() {
                                app.file_current_dir = parent.to_path_buf();
                            }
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

    pub(in crate::app) fn select_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match files::read_file_preview(&path, &self.workspace) {
            Ok(preview) => {
                self.file_editing = false;
                self.file_notice = None;
                self.file_error = None;
                self.file_selected = Some((path, preview));
            }
            Err(error) => {
                self.file_selected = None;
                self.file_editing = false;
                self.file_error = Some(error);
            }
        }
        let _ = window;
        cx.notify();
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
                let dir = self.file_current_dir.clone();
                let root = self.workspace.clone();
                if let Ok(entries) = files::list_directory(&dir, &root) {
                    self.file_entries = entries;
                }
            }
            Err(error) => {
                self.file_error = Some(error);
            }
        }
        cx.notify();
    }
}
