//! 工作区选择与最近项目动作（W1-06）：原生目录选择、首次启动引导、持久化与移除最近项目。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn pick_workspace_directory(&mut self, cx: &mut Context<Self>) {
        let current = self.workspace.clone();
        match crate::workspace::pick_workspace_directory(Some(&current)) {
            Some(workspace) => self.open_workspace(workspace, cx),
            None => {
                // 用户取消或选择的路径无效：保持当前工作区与设置不变。
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn open_workspace(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        self.workspace_menu_open = false;
        let Some(workspace) = crate::workspace::valid_workspace(&workspace) else {
            self.status_notice = Some(format!(
                "无法打开工作区（需要本机存在的绝对目录）：{}",
                workspace.display()
            ));
            cx.notify();
            return;
        };
        if workspace == self.workspace {
            self.workspace_onboarding = false;
            self.record_current_workspace(cx);
            self.refresh_workspaces();
            cx.notify();
            return;
        }
        self.switch_workspace(workspace, cx);
    }

    pub(in crate::app) fn dismiss_workspace_onboarding(&mut self, cx: &mut Context<Self>) {
        // 仅本次会话临时使用当前 cwd（conversation 工作区），不写入最近项目/历史。
        self.workspace_onboarding = false;
        self.refresh_workspaces();
        cx.notify();
    }

    pub(in crate::app) fn remove_recent_workspace(
        &mut self,
        workspace: &Path,
        cx: &mut Context<Self>,
    ) {
        if workspace == self.workspace {
            return;
        }
        match crate::workspace::remove_recent_workspace(workspace) {
            Ok(_) => {
                self.refresh_workspaces();
                cx.notify();
            }
            Err(error) => {
                crate::logging::warn("workspace", &format!("移除最近项目失败：{error}"));
                self.status_notice = Some(format!("移除最近项目失败：{error}"));
                cx.notify();
            }
        }
    }

    fn record_current_workspace(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = crate::workspace::record_workspace_opened(&self.workspace) {
            crate::logging::warn("workspace", &format!("保存工作区历史失败：{error}"));
            self.status_notice = Some(format!("保存工作区历史失败：{error}"));
        }
        cx.notify();
    }

    fn refresh_workspaces(&mut self) {
        self.workspaces = crate::workspace::recent_workspaces(
            &self.workspace,
            crate::settings::raw_json().as_ref(),
        );
    }

    /// 切换多工作区标签：远程标签重激活对应 `RemoteProfile`，本地标签切换本地路径，严禁跨身份静默回落。
    pub(in crate::app) fn select_workspace_tab(
        &mut self,
        workspace_key: String,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspace_tabs.get(&workspace_key).cloned() else {
            return;
        };
        if self.workspace_tabs.active_tab_key("main") == Some(workspace_key.as_str()) {
            return;
        }
        if let Some(profile) = self.workspace_tab_profiles.get(&workspace_key).cloned() {
            let still_exists = self
                .remote_ui
                .profiles
                .iter()
                .any(|item| item.id == profile.id);
            if !still_exists {
                self.status_notice = Some(self.tr("tabs.remote_profile_missing").to_owned());
                cx.notify();
                return;
            }
            self.activate_remote_profile(&profile.id, cx);
        } else {
            self.switch_workspace(PathBuf::from(tab.workspace_path), cx);
        }
    }

    /// 关闭指定工作区标签：拒绝关闭最后一个标签或存在退出屏障阻塞的标签；关闭活动标签时先切至相邻标签。
    pub(in crate::app) fn close_workspace_tab(
        &mut self,
        workspace_key: String,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_tabs.tab_count() <= 1 {
            self.status_notice = Some(self.tr("tabs.cannot_close_last").to_owned());
            cx.notify();
            return;
        }
        if let Some(tab) = self.workspace_tabs.get(&workspace_key)
            && (tab.is_creating_worktree() || tab.remote_cleanup_pending > 0)
        {
            self.status_notice = Some(self.tr("tabs.close_blocked").to_owned());
            cx.notify();
            return;
        }
        if self.workspace_tabs.active_tab_key("main") == Some(workspace_key.as_str()) {
            let Some(adjacent) = self.workspace_tabs.adjacent_tab_key(&workspace_key) else {
                self.status_notice = Some(self.tr("tabs.cannot_close_last").to_owned());
                cx.notify();
                return;
            };
            self.select_workspace_tab(adjacent, cx);
            if self.workspace_tabs.active_tab_key("main") == Some(workspace_key.as_str()) {
                return;
            }
        }
        self.workspace_tabs.remove_tab(&workspace_key);
        self.workspace_tab_profiles.remove(&workspace_key);
        self.push_global_unread_badge(cx);
        cx.notify();
    }
}
