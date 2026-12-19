//! AppControl 反向请求的 UI 线程处理（W1-03）：列表、打开会话、归档/置顶、归档查询与 sessionCreated。

use crate::app::*;
use crate::app_control::{
    self, AppControlAction, AppControlCall, AppControlEnvelope, AppControlRequest, OpenSessionCheck,
};

impl NibiDesktopApp {
    pub(in crate::app) fn spawn_app_control_listener(
        &mut self,
        receiver: Receiver<AppControlCall>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(call) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.handle_app_control_call(call, cx));
            }
        })
        .detach();
    }

    fn handle_app_control_call(&mut self, call: AppControlCall, cx: &mut Context<Self>) {
        let response = self.compute_app_control_response(call.request(), cx);
        call.respond(response);
    }

    fn compute_app_control_response(
        &mut self,
        request: &AppControlRequest,
        cx: &mut Context<Self>,
    ) -> Value {
        match &request.action {
            AppControlAction::ListProjects { query } => app_control::list_projects_response(
                &self.task_index,
                &self.workspace,
                query.as_deref(),
            ),
            AppControlAction::OpenSession { session_id } => {
                self.sync_task_index();
                self.handle_app_control_open_session(session_id, cx)
            }
            AppControlAction::SetSessionArchived {
                session_id,
                archived,
                request_id,
            } => {
                self.sync_task_index();
                let response = app_control::set_session_archived_response(
                    &mut self.task_index,
                    &mut self.app_control_receipts,
                    &request.envelope.caller_session_id,
                    session_id,
                    *archived,
                    request_id,
                );
                cx.notify();
                response
            }
            AppControlAction::SetSessionPinned {
                session_id,
                pinned,
                request_id,
            } => {
                self.sync_task_index();
                let response = app_control::set_session_pinned_response(
                    &mut self.task_index,
                    &mut self.app_control_receipts,
                    &request.envelope.caller_session_id,
                    session_id,
                    *pinned,
                    request_id,
                );
                cx.notify();
                response
            }
            AppControlAction::SessionArchived { session_id } => {
                self.sync_task_index();
                app_control::session_archived_response(&self.task_index, session_id)
            }
            AppControlAction::Cancel => app_control::ok_result(json!({})),
            AppControlAction::SessionCreated { session_id: _ } => {
                if self.app_control_envelope_matches_workspace(&request.envelope) {
                    self.refresh_sessions_for_app_control(cx);
                } else {
                    crate::logging::debug(
                        "app-control",
                        &format!(
                            "忽略其他工作区的 sessionCreated：{}",
                            request.envelope.workspace_path
                        ),
                    );
                }
                app_control::ok_result(json!({}))
            }
        }
    }

    fn handle_app_control_open_session(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) -> Value {
        match app_control::open_session_check(&self.task_index, session_id) {
            Ok(OpenSessionCheck::Open) => {
                // 目标不在当前筛选投影里时切回全部，确保导航后侧栏能定位到该任务。
                self.session_filter = SessionFilter::All;
                if self.selected_session.as_deref() != Some(session_id) || self.draft_mode {
                    self.activate_session(session_id.to_owned(), cx);
                } else {
                    cx.notify();
                }
                app_control::ok_result(json!({
                    "status": "opened",
                    "uiTarget": app_control::UI_TARGET,
                }))
            }
            Ok(OpenSessionCheck::Archived) => app_control::ok_result(json!({
                "status": "unavailable",
                "reason": "project.task-not-found",
            })),
            Err(error) => error.into_reply(),
        }
    }

    fn app_control_envelope_matches_workspace(&self, envelope: &AppControlEnvelope) -> bool {
        let requested = std::path::absolute(Path::new(&envelope.workspace_path))
            .unwrap_or_else(|_| PathBuf::from(&envelope.workspace_path));
        let current =
            std::path::absolute(&self.workspace).unwrap_or_else(|_| self.workspace.clone());
        if cfg!(windows) {
            requested
                .to_string_lossy()
                .replace('/', "\\")
                .eq_ignore_ascii_case(&current.to_string_lossy().replace('/', "\\"))
        } else {
            requested == current
        }
    }

    fn refresh_sessions_for_app_control(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        cx.spawn(async move |this, cx| {
            let call_workspace = workspace.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.list_sessions(&call_workspace) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation || app.workspace != workspace {
                    return;
                }
                if let Ok(sessions) = result {
                    app.apply_loaded_sessions(sessions);
                    app.reconcile_session_index(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
