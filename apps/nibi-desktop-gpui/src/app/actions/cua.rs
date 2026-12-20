//! 电脑操控（CUA）Host 动作（W2-09 / AC-P1-15）：内核操作事件、横幅/光标指示器、
//! macOS 权限状态与 onboarding 会话、PiP 焦点路由与 Helper 活动轮询。

use crate::app::*;
use crate::cua::{
    self, CuaOnboardingStep, CuaOsSupport, CuaPermissionKind, CuaPermissionObservation,
    CuaWorkspaceTarget,
};
use crate::paths::ShellPaths;
use std::time::Duration;

pub(in crate::app) fn current_cua_os_support() -> CuaOsSupport {
    let platform = crate::preinstalled_tools::host_platform();
    if platform != "darwin" {
        return cua::resolve_cua_os_support(platform, "");
    }
    let release = std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    cua::resolve_cua_os_support(platform, &release)
}

fn resolve_cua_broker_socket() -> Option<String> {
    let paths = ShellPaths::resolve()?;
    let data_root = paths.nibi_data_root();
    let env = crate::preinstalled_tools::current_env_pairs();
    let platform = crate::preinstalled_tools::host_platform();
    if platform != "darwin" && platform != "win32" {
        return None;
    }
    let storage_root = data_root.to_string_lossy();
    Some(cua::resolve_stable_broker_socket_from_env(
        &env,
        Some(&storage_root),
        platform,
        &std::env::temp_dir(),
        cua::current_uid(),
    ))
}

fn open_macos_settings_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("open")
            .arg(url)
            .status()
            .map_err(|error| format!("打开系统设置失败：{error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("打开系统设置失败：退出码 {status}"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = url;
        Err("电脑操控权限引导仅支持 macOS".to_owned())
    }
}

impl NibiDesktopApp {
    pub(in crate::app) fn ensure_cua_indicator_timer(&mut self, cx: &mut Context<Self>) {
        if self.cua_indicator_ticking {
            return;
        }
        self.cua_indicator_ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| {
                    let now = cua::now_millis();
                    let before = app.cua_indicator.snapshot(now);
                    app.cua_indicator.tick(now);
                    let after = app.cua_indicator.snapshot(now);
                    if before != after {
                        cx.notify();
                    }
                    if app.cua_indicator.banner_visible(now)
                        || app.cua_operation_tracker.has_active_turn()
                    {
                        app.maybe_poll_cua_activity(now, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn maybe_poll_cua_activity(&mut self, now: u64, cx: &mut Context<Self>) {
        if self.cua_activity_inflight || now.saturating_sub(self.cua_last_activity_poll) < 1_000 {
            return;
        }
        let Some(socket) = resolve_cua_broker_socket() else {
            return;
        };
        self.cua_last_activity_poll = now;
        self.cua_activity_inflight = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { cua::fetch_helper_activity(&socket, Duration::from_millis(700)) },
                )
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.cua_activity_inflight = false;
                if let Ok(event) = result {
                    let now = cua::now_millis();
                    let before = app.cua_indicator.snapshot(now);
                    app.cua_indicator.handle_activity(now, event);
                    let after = app.cua_indicator.snapshot(now);
                    if before != after {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn clear_cua_runtime_state(&mut self) {
        self.cua_operation_tracker.clear_all();
        self.cua_indicator.clear_all();
        self.cua_last_active_session = None;
        self.cua_activity_inflight = false;
        self.cua_observation = None;
        self.cua_observation_dismissed = None;
    }

    pub(in crate::app) fn handle_cua_operation_event(
        &mut self,
        payload: &Value,
        cx: &mut Context<Self>,
    ) {
        let now = cua::now_millis();
        let target = CuaWorkspaceTarget {
            workspace_path: self.workspace.to_string_lossy().into_owned(),
            workspace_identity: None,
        };
        let batch = self.cua_operation_tracker.accept(&target, payload);
        let source = format!("kernel:{}", self.kernel_generation);
        for state in &batch.states {
            self.cua_indicator
                .handle_operation_state(&source, now, state);
        }
        if batch.active_count > 0 {
            if let Some(session_id) = payload["sessionId"].as_str().filter(|id| !id.is_empty()) {
                self.cua_last_active_session = Some(session_id.to_owned());
            }
        } else if batch.became_idle {
            self.cua_last_active_session = None;
        }
        if batch.became_active || batch.became_idle || !batch.states.is_empty() {
            self.ensure_cua_indicator_timer(cx);
            let window_id = self.window_handle.window_id().as_u64();
            let active = self
                .cua_last_active_session
                .clone()
                .or_else(|| self.selected_session.clone());
            let _ = self.cua_pip_router.update_active_session(window_id, active);
        }
        if batch.became_active
            || batch.became_idle
            || !batch.states.is_empty()
            || !batch.pip_events.is_empty()
        {
            cx.notify();
        }
    }

    pub(in crate::app) fn handle_cua_permission_observation(
        &mut self,
        payload: &Value,
        cx: &mut Context<Self>,
    ) {
        match cua::parse_permission_observation(payload) {
            Ok(observation) => {
                if observation.missing_permissions().is_empty() {
                    return;
                }
                self.cua_observation = Some(observation);
                cx.notify();
            }
            Err(error) => {
                crate::logging::warn("cua", &format!("忽略非法权限观测：{error}"));
            }
        }
    }

    pub(in crate::app) fn handle_cua_window_focus(&mut self, active: bool) {
        let window_id = self.window_handle.window_id().as_u64();
        if active {
            let session = self
                .cua_last_active_session
                .clone()
                .or_else(|| self.selected_session.clone());
            let _ = self
                .cua_pip_router
                .update_active_session(window_id, session);
            let _ = self.cua_pip_router.focus_window(window_id);
        } else {
            let _ = self.cua_pip_router.blur_window(window_id);
        }
    }

    pub(in crate::app) fn refresh_cua_permission_status(&mut self, cx: &mut Context<Self>) {
        if self.cua_permission_querying {
            return;
        }
        self.cua_permission_error = None;
        if current_cua_os_support() != CuaOsSupport::Supported {
            self.cua_permission_status = None;
            cx.notify();
            return;
        }
        if crate::preinstalled_tools::host_platform() != "darwin" {
            self.cua_permission_status = None;
            cx.notify();
            return;
        }
        let Some(socket) = resolve_cua_broker_socket() else {
            self.cua_permission_error = Some("无法解析 CUA broker 端点".to_owned());
            cx.notify();
            return;
        };
        self.cua_permission_querying = true;
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        cua::fetch_permission_status(&socket, Duration::from_millis(900))
                    })
                    .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.cua_permission_querying = false;
                match result {
                    Ok(status) => {
                        app.cua_permission_status = Some(status);
                        app.cua_permission_error = None;
                    }
                    Err(error) => {
                        app.cua_permission_status = None;
                        app.cua_permission_error = Some(error.message());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn handle_cua_onboarding_step(&mut self, step: CuaOnboardingStep, cx: &mut Context<Self>) {
        match step {
            CuaOnboardingStep::OpenSettings {
                session_id,
                permission,
                url,
            } => {
                self.cua_onboarding_stage = Some((session_id, permission));
                self.cua_onboarding_result = None;
                self.cua_onboarding_error = None;
                self.cua_onboarding_notice = Some(format!(
                    "请在系统设置中授权「{}」，完成后点击「已返回」",
                    match permission {
                        CuaPermissionKind::Accessibility => "辅助功能",
                        CuaPermissionKind::ScreenRecording => "屏幕录制",
                    }
                ));
                if let Err(error) = open_macos_settings_url(url) {
                    self.cua_onboarding_error = Some(error);
                }
            }
            CuaOnboardingStep::Complete(result) => {
                self.cua_onboarding_stage = None;
                self.cua_onboarding_result = Some(result.clone());
                if result.success {
                    self.cua_onboarding_error = None;
                    self.cua_onboarding_notice =
                        Some("权限引导完成；Helper 将在下次启动时使用新权限。".to_owned());
                    // 重新查询一次权限状态。
                    self.refresh_cua_permission_status(cx);
                } else {
                    self.cua_onboarding_notice = None;
                    self.cua_onboarding_error =
                        Some(result.error.unwrap_or_else(|| "权限引导未完成".to_owned()));
                }
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn begin_cua_permission_onboarding(&mut self, cx: &mut Context<Self>) {
        let platform = crate::preinstalled_tools::host_platform();
        let identity = self.workspace.to_string_lossy().into_owned();
        let required: Vec<CuaPermissionKind> =
            if let Some(status) = self.cua_permission_status.as_ref() {
                cua::required_permissions_for_status(status)
            } else if let Some(observation) = self.cua_observation.as_ref() {
                observation.missing_permissions()
            } else {
                CuaPermissionKind::STAGE_ORDER.to_vec()
            };
        if platform == "darwin" && required.is_empty() {
            self.cua_onboarding_error = None;
            self.cua_onboarding_notice = Some("系统权限已完整，无需继续授权。".to_owned());
            cx.notify();
            return;
        }
        let step = self.cua_permission_manager.begin(
            platform,
            "settings",
            None,
            &identity,
            None,
            Some(&required),
        );
        self.handle_cua_onboarding_step(step, cx);
    }

    pub(in crate::app) fn cua_permission_onboarding_returned(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, _permission)) = self.cua_onboarding_stage.clone() else {
            return;
        };
        let step = self
            .cua_permission_manager
            .settings_returned(&session_id, "settings");
        match step {
            Some(step) => self.handle_cua_onboarding_step(step, cx),
            None => {
                self.cua_onboarding_stage = None;
                self.cua_onboarding_error = Some("权限引导会话已结束，请重新开始".to_owned());
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn cancel_cua_permission_onboarding(&mut self, cx: &mut Context<Self>) {
        let Some((session_id, _permission)) = self.cua_onboarding_stage.clone() else {
            return;
        };
        let step = self
            .cua_permission_manager
            .cancel(&session_id, "settings", "user canceled");
        match step {
            Some(step) => self.handle_cua_onboarding_step(step, cx),
            None => {
                self.cua_onboarding_stage = None;
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn dismiss_cua_permission_observation(&mut self, cx: &mut Context<Self>) {
        if let Some(observation) = self.cua_observation.as_ref() {
            let key = self.workspace.to_string_lossy().into_owned();
            self.cua_observation_dismissed = Some(observation.dedupe_key(&key));
        }
        cx.notify();
    }

    pub(in crate::app) fn handle_cua_observation_action(
        &mut self,
        observation: &CuaPermissionObservation,
        cx: &mut Context<Self>,
    ) {
        let missing = observation.missing_permissions();
        if missing.is_empty() {
            return;
        }
        let platform = crate::preinstalled_tools::host_platform();
        let identity = self.workspace.to_string_lossy().into_owned();
        let step = self.cua_permission_manager.begin(
            platform,
            "settings",
            None,
            &identity,
            None,
            Some(&missing),
        );
        self.handle_cua_onboarding_step(step, cx);
    }

    pub(in crate::app) fn toggle_computer_use_composer_entry_hidden(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.computer_use_composer_entry_hidden;
        self.toggle_bool_setting(
            "computerUseComposerEntryHidden",
            current,
            |settings, next, _| settings.computer_use_composer_entry_hidden = next,
            cx,
        );
    }

    pub(in crate::app) fn toggle_computer_use_full_access_hint_dismissed(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.computer_use_full_access_hint_dismissed;
        self.toggle_bool_setting(
            "computerUseFullAccessHintDismissed",
            current,
            |settings, next, _| settings.computer_use_full_access_hint_dismissed = next,
            cx,
        );
    }

    pub(in crate::app) fn toggle_cua_plugin_enabled_action(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cua_plugin().is_none() {
            self.cua_settings_error =
                Some(format!("未检测到官方电脑操控插件（{}）", cua::PLUGIN_ID));
            self.cua_settings_notice = None;
            cx.notify();
            return;
        }
        self.cua_settings_error = None;
        self.cua_settings_notice =
            Some("插件状态已更新；CUA 运行环境在下一次内核启动时生效。".to_owned());
        self.toggle_plugin_enabled_action(cua::PLUGIN_ID, enabled, window, cx);
    }

    pub(in crate::app) fn cua_plugin(&self) -> Option<&crate::extensions::PluginRecord> {
        self.extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == cua::PLUGIN_ID)
    }

    pub(in crate::app) fn cua_composer_entry_visible(&self) -> bool {
        let plugin_enabled = self
            .cua_plugin()
            .map(|plugin| plugin.enabled)
            .or_else(|| {
                self.resources
                    .plugins
                    .iter()
                    .find(|plugin| plugin.plugin_id == cua::PLUGIN_ID)
                    .map(|plugin| plugin.enabled)
            })
            .unwrap_or(false);
        cua::composer_entry_visible_for(
            self.settings.computer_use_composer_entry_hidden,
            &current_cua_os_support(),
            crate::preinstalled_tools::host_platform(),
            plugin_enabled,
        )
    }

    pub(in crate::app) fn open_computer_use_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_menu_open = true;
        self.set_settings_section(
            crate::settings_nav::SettingsSection::ComputerUse,
            window,
            cx,
        );
        cx.notify();
    }
}
