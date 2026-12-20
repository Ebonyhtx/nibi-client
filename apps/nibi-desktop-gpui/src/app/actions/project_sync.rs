//! 项目云同步设置动作（W2-07 / H23）：项目列表、创建/加入、状态、上传、拉取（含备份）、
//! 冲突逐文件选边（ours=本地 / theirs=云端）。令牌只经登录凭据读取并留在宿主内存。

use std::collections::BTreeMap;

use crate::app::*;
use crate::http::CurlTransport;
use crate::project_sync::{
    HttpProjectTransport, MergeConflictDetail, ProjectSyncClient, UploadOutcome, default_origin,
    load_access_token, read_project_manifest,
};

fn with_client<T>(token: String, task: impl FnOnce(&ProjectSyncClient<'_>) -> T) -> T {
    let http = CurlTransport;
    let transport = HttpProjectTransport::new(&http, default_origin(), token);
    let client = ProjectSyncClient::with_server_url(&transport, default_origin());
    task(&client)
}

fn conflict_choices(conflicts: &[MergeConflictDetail]) -> BTreeMap<String, String> {
    let mut choices = BTreeMap::new();
    for conflict in conflicts {
        choices.insert(conflict.path.clone(), "ours".to_owned());
    }
    choices
}

fn format_conflict(conflict: &MergeConflictDetail) -> String {
    let reason = if conflict.reason.is_empty() {
        "冲突"
    } else {
        conflict.reason.as_str()
    };
    format!("{} · {}", conflict.path, reason)
}

impl NibiDesktopApp {
    /// 进入项目设置分区时刷新：工作副本 manifest 同步读取，云项目列表异步加载。
    pub(in crate::app) fn refresh_project_sync(&mut self, cx: &mut Context<Self>) {
        self.project_sync_manifest = read_project_manifest(&self.workspace);
        self.project_sync_error = None;
        if self.project_sync_selected.is_none()
            && let Some(manifest) = &self.project_sync_manifest
        {
            self.project_sync_selected = Some(manifest.project_id.clone());
        }
        let token = match load_access_token() {
            Ok(token) => token,
            Err(_) => {
                self.project_sync_logged_in = false;
                self.project_sync_loading = false;
                self.project_sync_projects.clear();
                self.project_sync_status = None;
                cx.notify();
                return;
            }
        };
        self.project_sync_logged_in = true;
        if self.project_sync_loading {
            cx.notify();
            return;
        }
        self.project_sync_loading = true;
        let selected = self.project_sync_selected.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    with_client(token, |client| {
                        let projects = client.list_projects()?;
                        let status = match selected.as_deref() {
                            Some(project_id) if projects.iter().any(|p| p.id == project_id) => {
                                client.project_status(project_id).ok()
                            }
                            _ => None,
                        };
                        Ok::<(_, _), String>((projects, status))
                    })
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_loading = false;
                match result {
                    Ok((projects, status)) => {
                        app.project_sync_projects = projects;
                        if let Some(status) = status {
                            app.project_sync_conflicts = status.head_conflicts.clone();
                            app.project_sync_status = Some(status);
                        }
                        app.project_sync_error = None;
                    }
                    Err(error) => {
                        app.project_sync_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn select_project_sync_project(
        &mut self,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        self.project_sync_selected = Some(project_id.clone());
        self.project_sync_error = None;
        self.project_sync_notice = None;
        self.project_sync_conflicts.clear();
        self.project_sync_conflict_revision = None;
        self.project_sync_conflict_project = None;
        self.project_sync_conflict_choices.clear();
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        self.project_sync_action = Some("正在读取项目状态…".to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { with_client(token, |client| client.project_status(&project_id)) },
                )
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_action = None;
                match result {
                    Ok(status) => {
                        app.project_sync_conflicts = status.head_conflicts.clone();
                        app.project_sync_status = Some(status);
                        app.project_sync_error = None;
                    }
                    Err(error) => {
                        app.project_sync_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn create_project_sync_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_sync_action.is_some() {
            return;
        }
        let name = self
            .project_sync_name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if name.is_empty() {
            self.project_sync_error = Some("请输入项目名称。".to_owned());
            cx.notify();
            return;
        }
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        self.project_sync_action = Some("正在创建项目…".to_owned());
        self.project_sync_error = None;
        self.project_sync_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { with_client(token, |client| client.create_project(&name)) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.project_sync_action = None;
                    match result {
                        Ok((project, invite_code)) => {
                            app.project_sync_selected = Some(project.id.clone());
                            app.project_sync_name_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.project_sync_notice = Some(format!(
                                "已创建项目「{}」，邀请码：{invite_code}",
                                project.name
                            ));
                            app.project_sync_projects.push(project.clone());
                            app.select_project_sync_project(project.id, cx);
                        }
                        Err(error) => {
                            app.project_sync_error = Some(error);
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn join_project_sync_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_sync_action.is_some() {
            return;
        }
        let invite_code = self
            .project_sync_join_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if invite_code.is_empty() {
            self.project_sync_error = Some("请输入邀请码。".to_owned());
            cx.notify();
            return;
        }
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        self.project_sync_action = Some("正在加入项目…".to_owned());
        self.project_sync_error = None;
        self.project_sync_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { with_client(token, |client| client.join_project(&invite_code)) },
                )
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.project_sync_action = None;
                    match result {
                        Ok(project) => {
                            app.project_sync_selected = Some(project.id.clone());
                            app.project_sync_join_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.project_sync_notice =
                                Some(format!("已加入项目「{}」。", project.name));
                            if !app
                                .project_sync_projects
                                .iter()
                                .any(|item| item.id == project.id)
                            {
                                app.project_sync_projects.push(project.clone());
                            }
                            app.select_project_sync_project(project.id, cx);
                        }
                        Err(error) => {
                            app.project_sync_error = Some(error);
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn current_sync_project_id(&self) -> Option<String> {
        self.project_sync_selected.clone().or_else(|| {
            self.project_sync_manifest
                .as_ref()
                .map(|m| m.project_id.clone())
        })
    }

    pub(in crate::app) fn project_sync_upload(&mut self, cx: &mut Context<Self>) {
        if self.project_sync_action.is_some() {
            return;
        }
        let Some(project_id) = self.current_sync_project_id() else {
            self.project_sync_error = Some("请先选择或创建云端项目。".to_owned());
            cx.notify();
            return;
        };
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let message = self
            .project_sync_message_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        self.project_sync_action = Some("正在扫描工作区并上传…".to_owned());
        self.project_sync_error = None;
        self.project_sync_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let workspace_for_task = workspace.clone();
                    let outcome = with_client(token, |client| {
                        client.upload(&workspace_for_task, &project_id, &message)
                    });
                    let manifest = read_project_manifest(&workspace);
                    (outcome, manifest)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_action = None;
                app.project_sync_manifest = result.1;
                match result.0 {
                    Ok(UploadOutcome::Committed {
                        revision,
                        uploaded_objects,
                        reused_objects,
                    }) => {
                        app.project_sync_conflicts.clear();
                        app.project_sync_conflict_revision = None;
                        app.project_sync_conflict_project = None;
                        app.project_sync_conflict_choices.clear();
                        app.project_sync_notice = Some(format!(
                            "已提交版本 r{revision}（上传 {uploaded_objects} 个对象，复用 {reused_objects} 个）。"
                        ));
                    }
                    Ok(UploadOutcome::Merged {
                        revision,
                        merged_paths,
                        pulled,
                        pull_error,
                        ..
                    }) => {
                        app.project_sync_conflicts.clear();
                        app.project_sync_conflict_revision = None;
                        app.project_sync_conflict_project = None;
                        app.project_sync_conflict_choices.clear();
                        let mut notice = format!(
                            "服务端已合并为 r{revision}（合并 {} 个路径）。",
                            merged_paths.len()
                        );
                        if !pulled {
                            notice.push_str(&format!(
                                " 本地拉取未完成：{}",
                                pull_error.unwrap_or_default()
                            ));
                        }
                        app.project_sync_notice = Some(notice);
                    }
                    Ok(UploadOutcome::UpToDate {
                        head_version,
                        pulled,
                        pull_error,
                    }) => {
                        app.project_sync_conflicts.clear();
                        app.project_sync_conflict_revision = None;
                        app.project_sync_conflict_project = None;
                        app.project_sync_conflict_choices.clear();
                        let mut notice = format!("云端已是 r{head_version}，没有新提交。");
                        if !pulled {
                            notice.push_str(&format!(
                                " 本地拉取未完成：{}",
                                pull_error.unwrap_or_default()
                            ));
                        }
                        app.project_sync_notice = Some(notice);
                    }
                    Ok(UploadOutcome::Conflict {
                        head_version,
                        draft_revision,
                        conflicting_paths,
                        conflicts,
                        message,
                    }) => {
                        let mut list = conflicts;
                        if list.is_empty() {
                            list = conflicting_paths
                                .into_iter()
                                .map(|path| MergeConflictDetail {
                                    path,
                                    reason: "changed_on_both_sides".to_owned(),
                                    base_sha: None,
                                    head_sha: None,
                                    local_sha: None,
                                })
                                .collect();
                        }
                        app.project_sync_conflict_choices = conflict_choices(&list);
                        app.project_sync_conflict_revision = draft_revision;
                        app.project_sync_conflict_project = app.current_sync_project_id();
                        app.project_sync_conflicts = list;
                        app.project_sync_error = Some(format!(
                            "{message}（云端 head r{head_version}）"
                        ));
                    }
                    Err(error) => {
                        app.project_sync_error = Some(error);
                    }
                }
                if let Some(project_id) = app.current_sync_project_id() {
                    app.reload_project_sync_after_change(project_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reload_project_sync_after_change(&mut self, project_id: String, cx: &mut Context<Self>) {
        let Ok(token) = load_access_token() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    with_client(token, |client| {
                        let projects = client.list_projects().unwrap_or_default();
                        let status = client.project_status(&project_id).ok();
                        (projects, status)
                    })
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_projects = result.0;
                if let Some(status) = result.1 {
                    app.project_sync_status = Some(status);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn project_sync_pull(&mut self, cx: &mut Context<Self>) {
        if self.project_sync_action.is_some() {
            return;
        }
        let Some(project_id) = self.current_sync_project_id() else {
            self.project_sync_error = Some("请先选择或加入云端项目。".to_owned());
            cx.notify();
            return;
        };
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        self.project_sync_action = Some("正在拉取云端版本并备份本地改动…".to_owned());
        self.project_sync_error = None;
        self.project_sync_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let workspace_for_task = workspace.clone();
                    let pulled = with_client(token, |client| {
                        client.pull(&workspace_for_task, &project_id)
                    });
                    let manifest = read_project_manifest(&workspace);
                    (pulled, manifest)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_action = None;
                app.project_sync_manifest = result.1;
                match result.0 {
                    Ok(pull) => {
                        let mut notice = format!(
                            "已拉取 r{}：写入 {} 个文件，删除 {} 个文件。",
                            pull.revision, pull.written, pull.removed
                        );
                        if let Some(backup) = pull.backup_dir {
                            notice.push_str(&format!(" 本地原文件已备份到 {}", backup.display()));
                        }
                        app.project_sync_notice = Some(notice);
                        app.project_sync_error = None;
                        if let Some(project_id) = app.current_sync_project_id() {
                            app.reload_project_sync_after_change(project_id, cx);
                        }
                    }
                    Err(error) => {
                        app.project_sync_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn project_sync_toggle_conflict_choice(
        &mut self,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .project_sync_conflict_choices
            .get(&path)
            .map(String::as_str)
            .unwrap_or("ours");
        let next = if current == "ours" { "theirs" } else { "ours" };
        self.project_sync_conflict_choices
            .insert(path, next.to_owned());
        cx.notify();
    }

    pub(in crate::app) fn project_sync_resolve_conflicts(&mut self, cx: &mut Context<Self>) {
        if self.project_sync_action.is_some() {
            return;
        }
        let Some(project_id) = self.project_sync_conflict_project.clone() else {
            self.project_sync_error = Some("当前没有待解决的冲突。".to_owned());
            cx.notify();
            return;
        };
        let Some(revision) = self.project_sync_conflict_revision else {
            self.project_sync_error = Some("冲突草稿版本缺失，请重新上传以刷新冲突。".to_owned());
            cx.notify();
            return;
        };
        let choices = self.project_sync_conflict_choices.clone();
        if choices.is_empty()
            || choices
                .values()
                .any(|choice| choice != "ours" && choice != "theirs")
        {
            self.project_sync_error = Some("请为每个冲突文件选择保留本地或云端版本。".to_owned());
            cx.notify();
            return;
        }
        let Ok(token) = load_access_token() else {
            self.project_sync_error = Some("请先在 NIBI 客户端登录账号。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        self.project_sync_action = Some("正在提交冲突选择…".to_owned());
        self.project_sync_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let workspace_for_task = workspace.clone();
                    let resolved = with_client(token, |client| {
                        client.resolve_conflicts(
                            &workspace_for_task,
                            &project_id,
                            revision,
                            &choices,
                        )
                    });
                    let manifest = read_project_manifest(&workspace);
                    (resolved, manifest)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.project_sync_action = None;
                app.project_sync_manifest = result.1;
                match result.0 {
                    Ok(resolve) => {
                        app.project_sync_conflicts = resolve.conflicts_remaining.clone();
                        if resolve.conflicts_remaining.is_empty() {
                            app.project_sync_conflict_revision = None;
                            app.project_sync_conflict_project = None;
                            app.project_sync_conflict_choices.clear();
                        } else {
                            app.project_sync_conflict_choices =
                                conflict_choices(&resolve.conflicts_remaining);
                        }
                        let mut notice = if resolve.kind == "merge" {
                            format!(
                                "冲突已解决并合并为 r{}（处理 {} 项）。",
                                resolve.revision, resolve.resolved
                            )
                        } else {
                            format!("冲突选择已保存为草稿 r{}。", resolve.revision)
                        };
                        if resolve.kind == "merge" && !resolve.pulled {
                            notice.push_str(&format!(
                                " 本地拉取未完成：{}",
                                resolve.pull_error.unwrap_or_default()
                            ));
                        }
                        app.project_sync_notice = Some(notice);
                        app.project_sync_error = None;
                        if let Some(project_id) = app.current_sync_project_id() {
                            app.reload_project_sync_after_change(project_id, cx);
                        }
                    }
                    Err(error) => {
                        app.project_sync_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn project_sync_conflict_summary(&self) -> Vec<String> {
        self.project_sync_conflicts
            .iter()
            .map(format_conflict)
            .collect()
    }
}
