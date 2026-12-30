//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn toggle_account_panel(&mut self, cx: &mut Context<Self>) {
        self.account_panel_open = !self.account_panel_open;
        if self.account_panel_open {
            self.account_credentials_present = account::local_credentials_present();
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_login_process(&mut self) {
        if let Some(process) = self.login_process.take() {
            process.cancel();
        }
        self.login_id = self.login_id.wrapping_add(1);
        self.login_pending = false;
        self.login_code = None;
    }

    pub(in crate::app) fn start_nibi_login(&mut self, cx: &mut Context<Self>) {
        if self.login_pending {
            return;
        }
        if !account::has_custom_auth_origin() {
            self.login_error = None;
            self.login_notice = Some(
                "开源版 NIBI 不绑定官方账号中心，模型请求 100% 走你自己的 API Key、自定义 Base URL 或本地模型（请在「设置 → 模型提供方」配置）。如需对接自建 OIDC 服务，请设置环境变量 NIBI_AUTH_ORIGIN。".to_owned(),
            );
            cx.notify();
            return;
        }
        match crate::kernel::start_login_process() {
            Ok(process) => {
                let events = process.events();
                self.login_id = self.login_id.wrapping_add(1);
                let login_id = self.login_id;
                self.login_process = Some(process);
                self.login_pending = true;
                self.login_code = None;
                self.login_error = None;
                self.login_notice = None;
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let Some(entity) = this.upgrade() else {
                            break;
                        };
                        let keep_going = entity.update(cx, |app, cx| {
                            if app.login_id != login_id {
                                return false;
                            }
                            match event {
                                LoginEvent::Prompt { url, code } => {
                                    app.login_code = Some((url, code));
                                    app.login_pending = true;
                                    cx.notify();
                                    true
                                }
                                LoginEvent::Finished(result) => {
                                    app.login_pending = false;
                                    app.login_process = None;
                                    app.login_code = None;
                                    match result {
                                        Ok(stdout) => match account::parse_login_result(&stdout) {
                                            Ok(outcome) => {
                                                app.account_outcome = Some(outcome);
                                                app.account_credentials_present = true;
                                                app.login_notice =
                                                    Some("已登录 NIBI 账号。".to_owned());
                                                app.login_error = None;
                                                app.handle_logged_in_identity(cx);
                                            }
                                            Err(error) => {
                                                app.login_error = Some(error);
                                            }
                                        },
                                        Err(error) => {
                                            app.login_error = Some(format!("登录失败：{error}"));
                                        }
                                    }
                                    cx.notify();
                                    false
                                }
                            }
                        });
                        if !keep_going {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                self.login_error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_nibi_login(&mut self, cx: &mut Context<Self>) {
        if !self.login_pending {
            return;
        }
        self.cancel_login_process();
        self.login_error = None;
        self.login_notice = Some("已取消登录。".to_owned());
        cx.notify();
    }

    pub(in crate::app) fn logout_nibi(&mut self, cx: &mut Context<Self>) {
        if self.logging_out || self.login_pending {
            return;
        }
        self.logging_out = true;
        self.login_error = None;
        self.login_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::kernel::logout_nibi_cli() })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    app.logging_out = false;
                    match result {
                        Ok(stdout) => match account::parse_logout_result(&stdout) {
                            Ok(_) => {
                                app.account_outcome = None;
                                app.account_credentials_present = false;
                                app.login_notice = Some("已退出 NIBI 账号。".to_owned());
                                app.login_error = None;
                                app.handle_logged_out_identity(cx);
                            }
                            Err(error) => {
                                app.login_error = Some(error);
                            }
                        },
                        Err(error) => {
                            app.login_error = Some(format!("退出登录失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
