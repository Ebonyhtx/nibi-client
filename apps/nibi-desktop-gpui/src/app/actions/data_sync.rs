//! 六类数据同步设置动作（W2-07 / H19）：Skills / MCP / Commands / Hooks / Subagents / Plugins
//! 归档导出与导入（createOnly / overwrite），导入完成后刷新扩展管理快照。

use crate::app::*;
use crate::data_sync::{self, ImportMode, SyncCategory};
use crate::extensions::ExtensionPaths;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_data_sync_category(
        &mut self,
        category: SyncCategory,
        cx: &mut Context<Self>,
    ) {
        if self.data_sync_busy {
            return;
        }
        if !self.data_sync_categories.remove(&category) {
            self.data_sync_categories.insert(category);
        }
        self.data_sync_error = None;
        cx.notify();
    }

    pub(in crate::app) fn cycle_data_sync_import_mode(&mut self, cx: &mut Context<Self>) {
        if self.data_sync_busy {
            return;
        }
        self.data_sync_mode = match self.data_sync_mode {
            ImportMode::CreateOnly => ImportMode::Overwrite,
            ImportMode::Overwrite => ImportMode::CreateOnly,
        };
        cx.notify();
    }

    fn selected_data_sync_categories(&self) -> Vec<SyncCategory> {
        let mut categories: Vec<SyncCategory> = SyncCategory::ALL
            .into_iter()
            .filter(|category| self.data_sync_categories.contains(category))
            .collect();
        if categories.is_empty() {
            categories = SyncCategory::ALL.to_vec();
        }
        categories
    }

    pub(in crate::app) fn export_data_sync_archive(&mut self, cx: &mut Context<Self>) {
        if self.data_sync_busy {
            return;
        }
        let Some(paths) = ExtensionPaths::resolve(&self.workspace) else {
            self.data_sync_error = Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let categories = self.selected_data_sync_categories();
        let default_name = format!("nibi-sync-{}.nibi-sync.zip", date_stamp());
        let Some(destination) = rfd::FileDialog::new()
            .set_title("导出扩展数据同步归档")
            .set_file_name(&default_name)
            .add_filter("NIBI 数据同步归档", &["zip"])
            .save_file()
        else {
            return;
        };
        let destination = if destination
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
        {
            destination
        } else {
            destination.with_extension("nibi-sync.zip")
        };
        self.data_sync_busy = true;
        self.data_sync_error = None;
        self.data_sync_notice = None;
        self.data_sync_export = None;
        self.data_sync_import = None;
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        data_sync::export_sync_archive(&paths, &categories, &destination)
                    })
                    .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.data_sync_busy = false;
                match result {
                    Ok(summary) => {
                        app.data_sync_notice = Some(format!(
                            "已导出 {} 项扩展数据到 {}。",
                            summary.total_items,
                            summary.path.display()
                        ));
                        app.data_sync_export = Some(summary);
                    }
                    Err(error) => {
                        app.data_sync_error = Some(format!("导出失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn import_data_sync_archive(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data_sync_busy {
            return;
        }
        let Some(paths) = ExtensionPaths::resolve(&self.workspace) else {
            self.data_sync_error = Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let Some(source) = rfd::FileDialog::new()
            .set_title("选择扩展数据同步归档")
            .add_filter("NIBI 数据同步归档", &["zip"])
            .pick_file()
        else {
            return;
        };
        let categories = self.selected_data_sync_categories();
        let mode = self.data_sync_mode;
        self.data_sync_busy = true;
        self.data_sync_error = None;
        self.data_sync_notice = None;
        self.data_sync_export = None;
        self.data_sync_import = None;
        cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        data_sync::import_sync_archive(&paths, &source, &categories, mode)
                    })
                    .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.data_sync_busy = false;
                    match result {
                        Ok(summary) => {
                            app.data_sync_notice = Some(format!(
                                "导入完成：新增 {}，更新 {}，跳过 {}，冲突 {}，失败 {}。",
                                summary.created,
                                summary.updated,
                                summary.skipped,
                                summary.conflicts,
                                summary.failed
                            ));
                            app.data_sync_import = Some(summary);
                            app.refresh_extensions(window, cx);
                        }
                        Err(error) => {
                            app.data_sync_error = Some(format!("导入失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }
}

fn date_stamp() -> String {
    crate::extensions::now_iso()
        .chars()
        .take(10)
        .collect::<String>()
}
