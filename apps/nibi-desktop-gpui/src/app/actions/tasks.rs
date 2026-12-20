//! 任务组织与状态动作（W1-05）：项目 CRUD/多根、分组拖拽、未读、自动归档、
//! 删除全部归档与会话正文搜索索引同步。

use crate::app::*;

const AUTO_ARCHIVE_INTERVAL: Duration = Duration::from_secs(5 * 60);
const SEARCHABLE_TEXT_LIMIT: usize = 20_000;

#[derive(Clone)]
pub(in crate::app) struct GroupNodeDrag {
    pub(in crate::app) node: crate::task_groups::GroupNode,
    pub(in crate::app) label: String,
}

pub(in crate::app) struct GroupDragPreview {
    pub(in crate::app) label: String,
}

impl Render for GroupDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .border_1()
            .child(self.label.clone())
    }
}

impl NibiDesktopApp {
    pub(in crate::app) fn refresh_task_views(&mut self) {
        match self.task_index.projects() {
            Ok(projects) => self.projects = projects,
            Err(error) => crate::logging::warn("task-org", &format!("读取项目失败：{error}")),
        }
        match self.task_index.group_structure() {
            Ok(structure) => self.groups = structure,
            Err(error) => crate::logging::warn("task-org", &format!("读取分组失败：{error}")),
        }
    }

    pub(in crate::app) fn toggle_organization_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects_panel_open = !self.projects_panel_open;
        if self.projects_panel_open {
            self.refresh_task_views();
            self.project_editing_id = None;
            self.group_editing_id = None;
            self.organization_error = None;
            self.organization_notice = None;
            self.project_name_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.project_roots_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.group_title_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.group_color = "gray".to_owned();
        }
        cx.notify();
    }

    fn set_project_form(
        &mut self,
        name: &str,
        roots: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_name_input
            .update(cx, |state, cx| state.set_value(name, window, cx));
        self.project_roots_input
            .update(cx, |state, cx| state.set_value(roots, window, cx));
    }

    pub(in crate::app) fn begin_new_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_editing_id = None;
        self.organization_error = None;
        self.organization_notice = None;
        let current = self.workspace.to_string_lossy().into_owned();
        self.set_project_form("", &current, window, cx);
        cx.notify();
    }

    pub(in crate::app) fn begin_edit_project(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .projects
            .iter()
            .find(|project| project.project_id == project_id)
            .cloned()
        else {
            return;
        };
        self.project_editing_id = Some(project.project_id);
        self.organization_error = None;
        self.organization_notice = None;
        let roots = project
            .roots
            .iter()
            .map(|root| root.root_path.clone())
            .collect::<Vec<_>>()
            .join("\n");
        self.set_project_form(&project.name, &roots, window, cx);
        cx.notify();
    }

    pub(in crate::app) fn clear_project_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_editing_id = None;
        self.set_project_form("", "", window, cx);
        cx.notify();
    }

    pub(in crate::app) fn save_project_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.project_name_input.read(cx).value().trim().to_owned();
        let roots_text = self.project_roots_input.read(cx).value().to_owned();
        let roots: Vec<String> = roots_text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        if roots.is_empty() && name.is_empty() {
            self.organization_error = Some("请填写项目名称或至少一个根目录。".to_owned());
            cx.notify();
            return;
        }
        let input = crate::project_storage::SaveProjectInput {
            id: self.project_editing_id.clone(),
            name: (!name.is_empty()).then_some(name),
            roots: Some(roots),
            primary_root: None,
            ..Default::default()
        };
        match self.task_index.save_project(&input) {
            Ok(project) => {
                self.organization_error = None;
                self.organization_notice = Some(format!("已保存项目：{}", project.name));
                self.project_editing_id = None;
                self.set_project_form("", "", window, cx);
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_notice = None;
                self.organization_error = Some(format!("保存项目失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn add_current_workspace_as_project(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace.to_string_lossy().into_owned();
        self.organization_error = None;
        let existing = self
            .projects
            .iter()
            .any(|project| project.roots.iter().any(|root| root.root_path == workspace));
        if existing {
            self.organization_notice = Some("当前工作区已在项目列表中。".to_owned());
            cx.notify();
            return;
        }
        let input = crate::project_storage::SaveProjectInput {
            roots: Some(vec![workspace]),
            ..Default::default()
        };
        match self.task_index.save_project(&input) {
            Ok(project) => {
                self.organization_notice = Some(format!("已添加项目：{}", project.name));
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("添加项目失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn delete_project_by_id(
        &mut self,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        match self.task_index.delete_project(&project_id) {
            Ok(()) => {
                if self.project_editing_id.as_deref() == Some(project_id.as_str()) {
                    self.project_editing_id = None;
                }
                self.organization_error = None;
                self.organization_notice = Some("已删除项目（保留历史任务归属）。".to_owned());
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("删除项目失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_project_pinned(
        &mut self,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self
            .projects
            .iter()
            .find(|project| project.project_id == project_id)
            .cloned()
        else {
            return;
        };
        let input = crate::project_storage::SaveProjectInput {
            id: Some(project.project_id.clone()),
            pinned: Some(!project.pinned),
            ..Default::default()
        };
        match self.task_index.save_project(&input) {
            Ok(_) => {
                self.organization_error = None;
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("更新项目置顶失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn move_project_order(
        &mut self,
        project_id: String,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        let mut ids: Vec<String> = self
            .projects
            .iter()
            .map(|project| project.project_id.clone())
            .collect();
        let Some(index) = ids.iter().position(|id| id == &project_id) else {
            return;
        };
        let target = index as i32 + delta;
        if target < 0 || target as usize >= ids.len() {
            return;
        }
        ids.swap(index, target as usize);
        match self.task_index.reorder_projects(&ids) {
            Ok(()) => {
                self.organization_error = None;
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("调整项目顺序失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn open_project_root(&mut self, project_id: String, cx: &mut Context<Self>) {
        let Some(root) = self
            .projects
            .iter()
            .find(|project| project.project_id == project_id)
            .and_then(|project| project.roots.first())
            .map(|root| root.root_path.clone())
        else {
            self.organization_error = Some("项目没有根目录。".to_owned());
            cx.notify();
            return;
        };
        self.projects_panel_open = false;
        self.open_workspace(PathBuf::from(root), cx);
    }

    pub(in crate::app) fn begin_new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.group_editing_id = None;
        self.organization_error = None;
        self.organization_notice = None;
        self.group_color = "gray".to_owned();
        self.group_title_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    pub(in crate::app) fn begin_edit_group(
        &mut self,
        group_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(group) = self.groups.group(&group_id).cloned() else {
            return;
        };
        self.group_editing_id = Some(group.id);
        self.group_color = group.color;
        self.organization_error = None;
        self.organization_notice = None;
        self.group_title_input
            .update(cx, |state, cx| state.set_value(&group.title, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn cycle_group_color(&mut self, cx: &mut Context<Self>) {
        let current = crate::task_groups::GROUP_COLORS
            .iter()
            .position(|color| *color == self.group_color)
            .unwrap_or(0);
        self.group_color = crate::task_groups::GROUP_COLORS
            [(current + 1) % crate::task_groups::GROUP_COLORS.len()]
        .to_owned();
        cx.notify();
    }

    pub(in crate::app) fn save_group_form(&mut self, cx: &mut Context<Self>) {
        let title = self.group_title_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.organization_error = Some("分组名称不能为空。".to_owned());
            cx.notify();
            return;
        }
        let color = self.group_color.clone();
        match self.task_index.save_group(
            self.group_editing_id.as_deref(),
            Some(&title),
            Some(&color),
        ) {
            Ok(group) => {
                self.organization_error = None;
                self.organization_notice = Some(format!("已保存分组：{}", group.title));
                self.group_editing_id = None;
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_notice = None;
                self.organization_error = Some(format!("保存分组失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn ungroup_tasks(&mut self, group_id: String, cx: &mut Context<Self>) {
        match self.task_index.ungroup_tasks(&group_id) {
            Ok(()) => {
                if self.group_editing_id.as_deref() == Some(group_id.as_str()) {
                    self.group_editing_id = None;
                }
                self.organization_error = None;
                self.organization_notice = Some("已取消分组。".to_owned());
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("取消分组失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn group_root_order(&self) -> Vec<String> {
        let mut groups: Vec<String> = self
            .groups
            .order
            .iter()
            .filter(|node| node.node_type == "group" && self.groups.group(&node.node_key).is_some())
            .map(|node| node.node_key.clone())
            .collect();
        for group in &self.groups.groups {
            if !groups.contains(&group.id) {
                groups.push(group.id.clone());
            }
        }
        groups
    }

    pub(in crate::app) fn move_group_order(
        &mut self,
        group_id: String,
        delta: i32,
        cx: &mut Context<Self>,
    ) {
        let order = self.group_root_order();
        let Some(index) = order.iter().position(|id| id == &group_id) else {
            return;
        };
        let target = index as i32 + delta;
        if target < 0 || target as usize >= order.len() {
            return;
        }
        let anchor_id = order[target as usize].clone();
        let side = if delta < 0 {
            crate::task_groups::AnchorSide::Before
        } else {
            crate::task_groups::AnchorSide::After
        };
        let input = crate::task_groups::MoveGroupNode {
            node: crate::task_groups::GroupNode::Group {
                group_id: group_id.clone(),
            },
            source_group_id: None,
            group_id: None,
            anchor: Some((
                crate::task_groups::GroupNode::Group {
                    group_id: anchor_id,
                },
                side,
            )),
        };
        match self.task_index.move_group_node(&input) {
            Ok(()) => {
                self.organization_error = None;
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("调整分组顺序失败：{error}"));
                self.refresh_task_views();
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn move_task_to_group(
        &mut self,
        task_id: String,
        group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let workspace_path = self.task_index.workspace_path().to_owned();
        let source_group_id = self.groups.parent_of(&workspace_path, &task_id);
        let input = crate::task_groups::MoveGroupNode {
            node: crate::task_groups::GroupNode::Task {
                task: crate::task_groups::GroupTaskRef {
                    host_id: "local".to_owned(),
                    workspace_path,
                    workspace_identity: None,
                    task_id,
                },
            },
            source_group_id,
            group_id,
            anchor: None,
        };
        match self.task_index.move_group_node(&input) {
            Ok(()) => {
                self.organization_error = None;
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("移动任务分组失败：{error}"));
                self.refresh_task_views();
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn drop_group_node_on_group(
        &mut self,
        drag: &GroupNodeDrag,
        group_id: String,
        cx: &mut Context<Self>,
    ) {
        let workspace_path = self.task_index.workspace_path().to_owned();
        match &drag.node {
            crate::task_groups::GroupNode::Task { task } => {
                let source_group_id = self.groups.parent_of(&task.workspace_key(), &task.task_id);
                let input = crate::task_groups::MoveGroupNode {
                    node: drag.node.clone(),
                    source_group_id,
                    group_id: Some(group_id),
                    anchor: None,
                };
                self.apply_group_move(input, cx);
            }
            crate::task_groups::GroupNode::Group { group_id: dragged } => {
                if dragged == &group_id {
                    return;
                }
                let _ = workspace_path;
                let input = crate::task_groups::MoveGroupNode {
                    node: drag.node.clone(),
                    source_group_id: None,
                    group_id: None,
                    anchor: Some((
                        crate::task_groups::GroupNode::Group { group_id },
                        crate::task_groups::AnchorSide::Before,
                    )),
                };
                self.apply_group_move(input, cx);
            }
        }
    }

    pub(in crate::app) fn drop_group_node_on_task(
        &mut self,
        drag: &GroupNodeDrag,
        target_task_id: String,
        target_group_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let workspace_path = self.task_index.workspace_path().to_owned();
        match &drag.node {
            crate::task_groups::GroupNode::Task { task } => {
                if task.task_id == target_task_id {
                    return;
                }
                let source_group_id = self.groups.parent_of(&task.workspace_key(), &task.task_id);
                let input = crate::task_groups::MoveGroupNode {
                    node: drag.node.clone(),
                    source_group_id,
                    group_id: target_group_id,
                    anchor: Some((
                        crate::task_groups::GroupNode::Task {
                            task: crate::task_groups::GroupTaskRef {
                                host_id: "local".to_owned(),
                                workspace_path,
                                workspace_identity: None,
                                task_id: target_task_id,
                            },
                        },
                        crate::task_groups::AnchorSide::Before,
                    )),
                };
                self.apply_group_move(input, cx);
            }
            crate::task_groups::GroupNode::Group { group_id } => {
                if let Some(target_group_id) = target_group_id
                    && group_id != &target_group_id
                {
                    let input = crate::task_groups::MoveGroupNode {
                        node: drag.node.clone(),
                        source_group_id: None,
                        group_id: None,
                        anchor: Some((
                            crate::task_groups::GroupNode::Group {
                                group_id: target_group_id,
                            },
                            crate::task_groups::AnchorSide::Before,
                        )),
                    };
                    self.apply_group_move(input, cx);
                }
            }
        }
    }

    pub(in crate::app) fn drop_group_node_to_root(
        &mut self,
        drag: &GroupNodeDrag,
        cx: &mut Context<Self>,
    ) {
        let input = match &drag.node {
            crate::task_groups::GroupNode::Task { task } => {
                let source_group_id = self.groups.parent_of(&task.workspace_key(), &task.task_id);
                crate::task_groups::MoveGroupNode {
                    node: drag.node.clone(),
                    source_group_id,
                    group_id: None,
                    anchor: None,
                }
            }
            crate::task_groups::GroupNode::Group { .. } => crate::task_groups::MoveGroupNode {
                node: drag.node.clone(),
                source_group_id: None,
                group_id: None,
                anchor: None,
            },
        };
        self.apply_group_move(input, cx);
    }

    fn apply_group_move(
        &mut self,
        input: crate::task_groups::MoveGroupNode,
        cx: &mut Context<Self>,
    ) {
        match self.task_index.move_group_node(&input) {
            Ok(()) => {
                self.organization_error = None;
                self.organization_notice = Some("已更新分组顺序。".to_owned());
                self.refresh_task_views();
            }
            Err(error) => {
                self.organization_error = Some(format!("移动分组节点失败：{error}"));
                self.refresh_task_views();
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn clear_session_unread(&mut self, session_id: &str) {
        let Some(expected) = self.task_index.unread_at(session_id) else {
            return;
        };
        if let Err(error) = self
            .task_index
            .clear_unread_if_matches(session_id, expected)
        {
            crate::logging::warn("task-unread", &format!("清除未读失败：{error}"));
        }
    }

    pub(in crate::app) fn toggle_unread_selected(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        if self.draft_mode {
            return;
        }
        self.unread_tracker.user_toggled_unread(&session_id);
        if let Some(expected) = self.task_index.unread_at(&session_id) {
            match self
                .task_index
                .clear_unread_if_matches(&session_id, expected)
            {
                Ok(_) => {
                    self.status_notice = Some("已标记为已读。".to_owned());
                }
                Err(error) => {
                    self.status_notice = Some(format!("标记已读失败：{error}"));
                }
            }
        } else {
            match self.task_index.set_unread(&session_id, true) {
                Ok(_) => {
                    self.status_notice = Some("已标记为未读。".to_owned());
                }
                Err(error) => {
                    self.status_notice = Some(format!("标记未读失败：{error}"));
                }
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn ensure_auto_archive_scheduler(&mut self, cx: &mut Context<Self>) {
        if self.auto_archive_scheduler_started {
            return;
        }
        self.auto_archive_scheduler_started = true;
        self.run_auto_archive_scan(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTO_ARCHIVE_INTERVAL).await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.run_auto_archive_scan(cx));
            }
        })
        .detach();
    }

    pub(in crate::app) fn run_auto_archive_scan(&mut self, cx: &mut Context<Self>) {
        if !self.settings.task_auto_archive_enabled {
            return;
        }
        let days = self.settings.task_auto_archive_older_than_days.max(1) as u64;
        let cutoff =
            crate::task_index::now_millis().saturating_sub(days.saturating_mul(86_400_000) as i64);
        let workspace_path = self.task_index.workspace_path().to_owned();
        let active: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter(|session| !session.is_terminal_phase())
            .map(|session| (workspace_path.clone(), session.id.clone()))
            .collect();
        match self.task_index.archive_inactive(cutoff, &active) {
            Ok(archived) if !archived.is_empty() => {
                self.status_notice = Some(format!("已自动归档 {} 个旧会话。", archived.len()));
                self.refresh_task_views();
                cx.notify();
            }
            Ok(_) => {}
            Err(error) => {
                crate::logging::warn("task-auto-archive", &format!("自动归档扫描失败：{error}"));
            }
        }
    }

    pub(in crate::app) fn toggle_task_auto_archive(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.task_auto_archive_enabled;
        match crate::settings::update_field("taskAutoArchiveEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.task_auto_archive_enabled = next;
                self.status_notice = None;
                if next {
                    self.run_auto_archive_scan(cx);
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_task_auto_archive_days(&mut self, cx: &mut Context<Self>) {
        let days = self.settings.next_auto_archive_days();
        match crate::settings::update_field("taskAutoArchiveOlderThanDays", Some(json!(days))) {
            Ok(()) => {
                self.settings.task_auto_archive_older_than_days = days;
                self.status_notice = None;
                self.run_auto_archive_scan(cx);
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn request_delete_all_archived(&mut self, cx: &mut Context<Self>) {
        if self.delete_archived_busy {
            return;
        }
        let count = self
            .sessions
            .iter()
            .filter(|session| self.task_index.is_archived(&session.id))
            .count();
        if count == 0 {
            self.status_notice = Some("没有可删除的归档任务。".to_owned());
            self.delete_archived_confirm = false;
        } else {
            self.delete_archived_confirm = true;
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_delete_all_archived(&mut self, cx: &mut Context<Self>) {
        self.delete_archived_confirm = false;
        cx.notify();
    }

    pub(in crate::app) fn delete_all_archived_sessions(&mut self, cx: &mut Context<Self>) {
        if self.delete_archived_busy {
            return;
        }
        let ids: Vec<String> = self
            .sessions
            .iter()
            .filter(|session| self.task_index.is_archived(&session.id))
            .map(|session| session.id.clone())
            .collect();
        if ids.is_empty() {
            self.delete_archived_confirm = false;
            self.status_notice = Some("没有可删除的归档任务。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let workspace = self.workspace.clone();
        self.delete_archived_confirm = false;
        self.delete_archived_busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut results = Vec::new();
                    for id in ids {
                        let outcome = client.delete_session(&id);
                        results.push((id, outcome));
                    }
                    results
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation || app.workspace != workspace {
                        return;
                    }
                    app.delete_archived_busy = false;
                    let mut deleted = 0usize;
                    let mut failed = 0usize;
                    for (id, outcome) in result {
                        match outcome {
                            Ok(_) => {
                                let _ = app.task_index.forget(&id);
                                app.sessions.retain(|session| session.id != id);
                                deleted += 1;
                            }
                            Err(error) => {
                                crate::logging::warn(
                                    "task-delete",
                                    &format!("删除归档任务失败（{id}）：{error}"),
                                );
                                failed += 1;
                            }
                        }
                    }
                    let selected_removed =
                        app.selected_session.as_deref().is_some_and(|selected| {
                            !app.sessions.iter().any(|session| session.id == selected)
                        });
                    if selected_removed {
                        app.select_next_after_deletion(cx);
                    }
                    app.status_notice =
                        Some(format!("已删除 {deleted} 个归档会话，失败 {failed} 个。"));
                    app.refresh_task_views();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn sync_searchable_text(&mut self) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let markdown = self
            .conversation_state
            .markdown_text_with_sessions(&self.sessions);
        let text: String = markdown.chars().take(SEARCHABLE_TEXT_LIMIT).collect();
        if let Err(error) = self.task_index.set_searchable_text(&session_id, &text) {
            crate::logging::warn("task-search", &format!("更新搜索正文失败：{error}"));
        }
    }

    pub(in crate::app) fn session_menu_item(
        &self,
        index: usize,
        search_hint: Option<String>,
        cx: &mut Context<Self>,
    ) -> SidebarMenuItem {
        let Some(session) = self.sessions.get(index) else {
            return SidebarMenuItem::new("未命名任务");
        };
        let palette = self.theme.palette();
        let active = self.selected_session.as_deref() == Some(session.id.as_str());
        let pinned = self.task_index.is_pinned(&session.id);
        let unread = self.task_index.unread_at(&session.id).is_some();
        let mut title = if session.pending_kind.is_some() {
            format!("● {}", session.title)
        } else if session.is_running() {
            format!("◐ {}", session.title)
        } else {
            session.title.clone()
        };
        if pinned {
            title = format!("★ {title}");
        }
        if unread {
            title = format!("• {title}");
        }
        let mut item = SidebarMenuItem::new(title)
            .id(format!("session-item-{}", session.id))
            .icon(IconName::Inbox)
            .active(active)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_session(index, cx);
            }));
        if let Some(snippet) = search_hint {
            let snippet_color = rgb(palette.ink_subtle);
            item = item.suffix(move |_, _| {
                div()
                    .max_w(px(110.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(10.))
                    .text_color(snippet_color)
                    .child(snippet.clone())
                    .into_any_element()
            });
        }
        item
    }
}
