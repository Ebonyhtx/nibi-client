//! 完整设置与系统集成动作（W2-02）：分区/搜索跳转、代理与 CA、集成终端 Shell、
//! 更新与硬件加速兼容开关、窗口复位、两步首次引导与面板跳转。

use crate::app::*;
use crate::settings::{self, IntegratedTerminalShellSelection, WindowSizeSettings};
use crate::settings_nav::{self, SettingsPlatform, SettingsSection};

impl NibiDesktopApp {
    fn remember_settings_section(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.settings_section != section;
        self.settings_section = section;
        self.settings_highlight = None;
        self.settings.last_settings_section = Some(section.id().to_owned());
        if let Err(error) = settings::update_field("lastSettingsSection", Some(json!(section.id())))
        {
            crate::logging::warn("settings", &format!("保存设置分区失败：{error}"));
        }
        if changed {
            self.reset_extension_editor(window, cx);
        }
        if self.extension_kind_for_section().is_some() {
            self.refresh_extensions(window, cx);
        }
        if section == SettingsSection::Projects {
            self.refresh_project_sync(cx);
        }
        if section == SettingsSection::ComputerUse {
            self.refresh_extensions(window, cx);
            self.refresh_cua_permission_status(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn set_settings_section(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember_settings_section(section, window, cx);
    }

    pub(in crate::app) fn activate_settings_search_result(
        &mut self,
        entry: settings_nav::SettingsSearchEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remember_settings_section(entry.section, window, cx);
        self.settings_highlight = Some(entry.target_id);
        self.settings_search_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    pub(in crate::app) fn submit_settings_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.settings_search_input.read(cx).value();
        if let Some(entry) =
            settings_nav::search_settings(&query, self.locale, SettingsPlatform::current())
                .into_iter()
                .next()
        {
            self.activate_settings_search_result(entry, window, cx);
        }
    }

    fn report_settings_save_failure(&mut self, key: &'static str, error: String) {
        self.status_notice = Some(crate::i18n::format(
            self.locale,
            key,
            &[("error", error.as_str())],
        ));
    }

    pub(in crate::app) fn cycle_http_proxy_mode(&mut self, cx: &mut Context<Self>) {
        let next = if self.settings.resolved_http_proxy_mode() == "manual" {
            "system"
        } else {
            "manual"
        };
        match settings::update_field("httpProxyMode", Some(json!(next))) {
            Ok(()) => {
                self.settings.http_proxy_mode = Some(next.to_owned());
                self.status_notice = None;
            }
            Err(error) => {
                self.report_settings_save_failure("settings.save_proxy_mode_failed", error)
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn save_http_proxy(&mut self, cx: &mut Context<Self>) {
        let value = self.http_proxy_input.read(cx).value().trim().to_owned();
        match settings::update_optional_string_field("httpProxy", Some(value.as_str())) {
            Ok(_) => {
                self.settings.http_proxy = (!value.is_empty()).then_some(value);
                self.status_notice = None;
            }
            Err(error) => self.report_settings_save_failure("settings.save_proxy_failed", error),
        }
        cx.notify();
    }

    pub(in crate::app) fn save_http_proxy_no_proxy(&mut self, cx: &mut Context<Self>) {
        let raw = self.http_proxy_no_proxy_input.read(cx).value();
        let normalized = crate::network::normalize_no_proxy_value(Some(raw.as_str()));
        match settings::update_optional_string_field("httpProxyNoProxy", normalized.as_deref()) {
            Ok(_) => {
                self.settings.http_proxy_no_proxy = normalized;
                self.status_notice = None;
            }
            Err(error) => self.report_settings_save_failure("settings.save_proxy_failed", error),
        }
        cx.notify();
    }

    pub(in crate::app) fn save_http_proxy_ca_cert_path(&mut self, cx: &mut Context<Self>) {
        let value = self
            .http_proxy_ca_cert_path_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        match settings::update_optional_string_field("httpProxyCaCertPath", Some(value.as_str())) {
            Ok(_) => {
                self.settings.http_proxy_ca_cert_path = (!value.is_empty()).then_some(value);
                self.status_notice = None;
            }
            Err(error) => self.report_settings_save_failure("settings.save_proxy_failed", error),
        }
        cx.notify();
    }

    pub(in crate::app) fn pick_http_proxy_ca_cert(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = rfd::FileDialog::new()
            .set_title(self.tr("settings.httpProxyCaCertPath"))
            .add_filter("PEM", &["pem", "crt", "cer"]);
        if let Some(path) = dialog.pick_file() {
            let text = path.to_string_lossy().into_owned();
            self.http_proxy_ca_cert_path_input
                .update(cx, |state, cx| state.set_value(text, window, cx));
            self.save_http_proxy_ca_cert_path(cx);
        }
    }

    pub(in crate::app) fn cycle_integrated_terminal_shell(&mut self, cx: &mut Context<Self>) {
        let current_index =
            self.settings
                .integrated_terminal_shell
                .as_ref()
                .and_then(|selection| {
                    self.terminal_shell_options
                        .iter()
                        .position(|option| option.id == selection.id)
                });
        let next =
            match current_index {
                None => self.terminal_shell_options.first().map(|option| {
                    IntegratedTerminalShellSelection {
                        dialect: option.dialect.clone(),
                        id: option.id.clone(),
                        label: option.label.clone(),
                        path: option.path.clone(),
                    }
                }),
                Some(index) => self.terminal_shell_options.get(index + 1).map(|option| {
                    IntegratedTerminalShellSelection {
                        dialect: option.dialect.clone(),
                        id: option.id.clone(),
                        label: option.label.clone(),
                        path: option.path.clone(),
                    }
                }),
            };
        match settings::update_integrated_terminal_shell(next.as_ref()) {
            Ok(_) => {
                self.settings.integrated_terminal_shell = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.report_settings_save_failure("settings.save_terminal_shell_failed", error)
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_bool_setting(
        &mut self,
        key: &str,
        current: bool,
        commit: impl FnOnce(&mut NativeSettings, bool, String),
        cx: &mut Context<Self>,
    ) {
        let next = !current;
        match settings::update_field(key, Some(json!(next))) {
            Ok(()) => {
                let mut settings = self.settings.clone();
                commit(&mut settings, next, key.to_owned());
                self.settings = settings;
                self.status_notice = None;
            }
            Err(error) => self.report_settings_save_failure("settings.save_settings_failed", error),
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_receive_preview_updates(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.receive_preview_updates;
        self.toggle_bool_setting(
            "receivePreviewUpdates",
            current,
            |settings, next, _| settings.receive_preview_updates = next,
            cx,
        );
        let updated = self.settings.receive_preview_updates;
        if updated != current {
            self.notify_updater_preview_channel_changed(updated, cx);
        }
    }

    pub(in crate::app) fn toggle_auto_download_updates(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.auto_download_and_install_updates;
        self.toggle_bool_setting(
            "autoDownloadAndInstallUpdates",
            current,
            |settings, next, _| settings.auto_download_and_install_updates = next,
            cx,
        );
        let updated = self.settings.auto_download_and_install_updates;
        if updated != current {
            self.notify_updater_auto_download_changed(updated, cx);
        }
    }

    pub(in crate::app) fn toggle_hardware_acceleration(&mut self, cx: &mut Context<Self>) {
        let current = self.settings.desktop_chromium_hardware_acceleration_enabled;
        self.toggle_bool_setting(
            "desktopChromiumHardwareAccelerationEnabled",
            current,
            |settings, next, _| settings.desktop_chromium_hardware_acceleration_enabled = next,
            cx,
        );
    }

    pub(in crate::app) fn reset_window_size(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.is_maximized() {
            window.zoom_window();
        }
        window.resize(size(
            px(crate::window_state::DEFAULT_WINDOW_WIDTH),
            px(crate::window_state::DEFAULT_WINDOW_HEIGHT),
        ));
        self.last_window_maximized = false;
        self.persist_window_size(
            WindowSizeSettings {
                width: crate::window_state::DEFAULT_WINDOW_WIDTH as u32,
                height: crate::window_state::DEFAULT_WINDOW_HEIGHT as u32,
                maximized: false,
            },
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn open_onboarding_from_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_menu_open = false;
        self.workspace_onboarding = true;
        self.onboarding_step = 0;
        self.onboarding_pending_workspace = None;
        self.onboarding_record_notice = None;
        self.prefill_onboarding_from_record(cx);
    }

    pub(in crate::app) fn toggle_onboarding_from_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.workspace_onboarding {
            self.close_onboarding(cx);
        } else {
            self.open_onboarding_from_settings(cx);
        }
    }

    pub(in crate::app) fn onboarding_pick_workspace(&mut self, cx: &mut Context<Self>) {
        let current = self.workspace.clone();
        if let Some(workspace) = crate::workspace::pick_workspace_directory(Some(&current)) {
            self.onboarding_pending_workspace = Some(workspace);
            self.onboarding_step = 1;
        }
        cx.notify();
    }

    pub(in crate::app) fn onboarding_use_default(&mut self, cx: &mut Context<Self>) {
        self.onboarding_pending_workspace = None;
        self.onboarding_step = 1;
        cx.notify();
    }

    pub(in crate::app) fn onboarding_back(&mut self, cx: &mut Context<Self>) {
        self.onboarding_step = self.onboarding_step.saturating_sub(1);
        cx.notify();
    }

    pub(in crate::app) fn onboarding_finish(&mut self, cx: &mut Context<Self>) {
        if !self.complete_onboarding_record(cx) {
            return;
        }
        let pending = self.onboarding_pending_workspace.take();
        self.onboarding_step = 0;
        if let Some(workspace) = pending {
            self.open_workspace(workspace, cx);
            return;
        }
        let _ = crate::workspace::record_workspace_opened(&self.workspace);
        self.dismiss_workspace_onboarding(cx);
    }

    pub(in crate::app) fn close_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding_step = 0;
        self.onboarding_pending_workspace = None;
        self.dismiss_onboarding_record(cx);
        self.dismiss_workspace_onboarding(cx);
    }

    pub(in crate::app) fn open_provider_panel_from_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_menu_open = false;
        if !self.provider_panel_open {
            self.toggle_provider_panel(window, cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_resource_panel_from_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_menu_open = false;
        if !self.resource_panel_open {
            self.toggle_resource_panel(cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_usage_panel_from_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_menu_open = false;
        if !self.usage_panel_open {
            self.toggle_usage_panel(cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_subagent_panel_from_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_menu_open = false;
        if !self.subagent_panel_open {
            self.toggle_subagent_panel(cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_storage_panel_from_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_menu_open = false;
        if !self.storage_panel_open {
            self.toggle_storage_panel(cx);
        } else {
            cx.notify();
        }
    }
}
