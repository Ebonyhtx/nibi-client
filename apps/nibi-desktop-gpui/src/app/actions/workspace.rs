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
}
