//! 模型轨迹查看器动作（W2-10 / H22）：按当前会话 taskId 读取本机 `model-io` 轨迹文件。

use crate::app::*;
use crate::paths::ShellPaths;
use crate::trajectory::{DEFAULT_TRAJECTORY_LIMIT, read_model_trajectory};

impl NibiDesktopApp {
    pub(in crate::app) fn open_model_trajectory(&mut self, cx: &mut Context<Self>) {
        self.trajectory_viewer.open = true;
        self.trajectory_viewer.expanded = None;
        self.refresh_model_trajectory(cx);
    }

    pub(in crate::app) fn close_model_trajectory(&mut self, cx: &mut Context<Self>) {
        self.trajectory_viewer.open = false;
        self.trajectory_viewer.generation = self.trajectory_viewer.generation.wrapping_add(1);
        self.trajectory_viewer.loading = false;
        cx.notify();
    }

    pub(in crate::app) fn set_trajectory_query(&mut self, query: String, cx: &mut Context<Self>) {
        self.trajectory_viewer.query = query;
        cx.notify();
    }

    pub(in crate::app) fn toggle_trajectory_record(
        &mut self,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.trajectory_viewer.expanded.as_deref() == Some(request_id.as_str()) {
            self.trajectory_viewer.expanded = None;
        } else {
            self.trajectory_viewer.expanded = Some(request_id);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_model_trajectory(&mut self, cx: &mut Context<Self>) {
        self.trajectory_viewer.generation = self.trajectory_viewer.generation.wrapping_add(1);
        let generation = self.trajectory_viewer.generation;
        let task_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let Some(task_id) = task_id else {
            self.trajectory_viewer.loading = false;
            self.trajectory_viewer.error = Some("请先打开一个会话查看模型轨迹。".to_owned());
            self.trajectory_viewer.trajectory = Default::default();
            self.trajectory_viewer.task_id = None;
            cx.notify();
            return;
        };
        let Some(paths) = ShellPaths::resolve() else {
            self.trajectory_viewer.loading = false;
            self.trajectory_viewer.error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let data_root = paths.nibi_data_root();
        self.trajectory_viewer.task_id = Some(task_id.clone());
        self.trajectory_viewer.loading = true;
        self.trajectory_viewer.error = None;
        cx.spawn(async move |this, cx| {
            let task_for_call = task_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    read_model_trajectory(&data_root, &task_for_call, DEFAULT_TRAJECTORY_LIMIT)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.trajectory_viewer.generation != generation {
                    return;
                }
                app.trajectory_viewer.loading = false;
                match result {
                    Ok(trajectory) => {
                        app.trajectory_viewer.trajectory = trajectory;
                        app.trajectory_viewer.error = None;
                    }
                    Err(error) => {
                        app.trajectory_viewer.trajectory = Default::default();
                        app.trajectory_viewer.error = Some(format!("读取模型轨迹失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
