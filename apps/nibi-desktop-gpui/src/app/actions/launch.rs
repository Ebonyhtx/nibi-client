//! 外部启动请求动作（W0-05）：冷启动参数、第二实例转交与 `nibi://` 深链路由。

use crate::app::*;

const MAX_PENDING_SHARE_IMPORTS: usize = 8;

impl NibiDesktopApp {
    pub(in crate::app) fn spawn_launch_listener(
        &mut self,
        receiver: Receiver<LaunchRequest>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(request) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.handle_launch_request(request, cx));
            }
        })
        .detach();
    }

    pub(in crate::app) fn handle_launch_request(
        &mut self,
        request: LaunchRequest,
        cx: &mut Context<Self>,
    ) {
        self.focus_window(cx);
        if request.is_empty() {
            cx.notify();
            return;
        }
        match request.route() {
            Some(LaunchRoute::OpenWorkspace(path)) => self.open_external_workspace(&path, cx),
            Some(LaunchRoute::DeepLink(route)) => self.handle_deep_link(route, cx),
            None => cx.notify(),
        }
    }

    fn focus_window(&self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, cx| {
            window.activate_window();
            cx.activate(true);
        });
    }

    fn open_external_workspace(&mut self, path: &str, cx: &mut Context<Self>) {
        if !crate::launch::is_valid_local_workspace_directory(path) {
            self.status_notice = Some(format!("无法打开工作区（需要本机存在的绝对目录）：{path}"));
            cx.notify();
            return;
        }
        let workspace = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
        if workspace == self.workspace {
            self.status_notice = Some(format!("已打开工作区：{}", workspace.display()));
            cx.notify();
            return;
        }
        self.switch_workspace(workspace, cx);
        self.status_notice = Some(format!("已切换到工作区：{}", self.workspace.display()));
        cx.notify();
    }

    fn handle_deep_link(&mut self, route: DeepLinkRoute, cx: &mut Context<Self>) {
        let url = route.url().to_owned();
        match route {
            DeepLinkRoute::WorkspaceOpen { path, .. } => match path {
                Some(path) => self.open_external_workspace(&path, cx),
                None => {
                    self.status_notice = Some("打开工作区链接缺少 path 参数。".to_owned());
                    cx.notify();
                }
            },
            DeepLinkRoute::OAuthCallback { .. } => {
                self.pending_oauth_callback = Some(url);
                self.status_notice = Some("已收到 NIBI 登录回调。".to_owned());
                cx.notify();
            }
            DeepLinkRoute::PaymentCallback { .. } => {
                self.pending_payment_callback = Some(url);
                self.status_notice = Some("已收到 NIBI 支付回调。".to_owned());
                cx.notify();
            }
            DeepLinkRoute::ShareImport { code, .. } => match code {
                Some(code) => {
                    if !self.pending_share_imports.contains(&code) {
                        if self.pending_share_imports.len() >= MAX_PENDING_SHARE_IMPORTS {
                            self.pending_share_imports.remove(0);
                        }
                        self.pending_share_imports.push(code.clone());
                    }
                    self.status_notice = Some(format!("已收到分享导入请求（{code}）。"));
                    cx.notify();
                }
                None => {
                    self.status_notice = Some("分享导入链接的 code 无效。".to_owned());
                    cx.notify();
                }
            },
            DeepLinkRoute::Unknown { .. } => {
                self.status_notice = Some(format!("无法识别的 NIBI 链接：{url}"));
                cx.notify();
            }
        }
    }
}
