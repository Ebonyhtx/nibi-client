//! 内置浏览器动作（W2-08）：面板/标签/导航/视口/权限/设计模式/导出/Chrome 导入与清理。

use crate::app::*;
use crate::browser::{
    BROWSER_TAB_LIMIT, BrowserExportFormat, BrowserViewportMode, BrowserViewportPreference,
    BrowserViewportSize, BrowserViewportZoom, PermissionPromptAction, SitePermissionValue,
    build_browser_export_file_name, display_browser_url, element_capture_file_name,
};
use crate::browser_data::{
    BrowserDataClearMode, ChromeDiscoveryEnv, ChromePlatform, ChromeProfileDiscovery,
    discover_chrome_local_storage_origins, discover_chrome_profile, finish_chrome_import,
};
use crate::browser_design::{
    DesignElementEdit, DesignRuntimeEvent, DesignSaveState, DesignWriteEntry,
    DesignWriteFailureReason, design_command_script, design_dispose_command,
    design_go_to_slide_command, design_install_script, design_runtime_reply_is_ok,
    design_select_parent_command, design_set_mode_command, design_set_variant_command,
    design_signals_script, is_design_source_page_url, parse_design_page_info,
    parse_design_page_signals, parse_design_runtime_reply, plan_element_commit,
    plan_variable_commit, read_design_source_file, should_auto_show_design_tools,
    to_design_page_key, write_design_source_file,
};
use crate::browser_host::{BrowserHostEvent, BrowserHostRect};
use std::time::{Duration, Instant};

const BROWSER_EXPORT_TIMEOUT: Duration = Duration::from_secs(15);

#[cfg(windows)]
fn browser_window_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn browser_window_hwnd(_window: &Window) -> Option<isize> {
    None
}

fn parse_script_result_json(result: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(result).ok()?;
    match value {
        serde_json::Value::String(inner) => serde_json::from_str(&inner).ok(),
        other => Some(other),
    }
}

fn ensure_extension(mut path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    path
}

impl NibiDesktopApp {
    pub(in crate::app) fn browser_workspace_key(&self) -> String {
        self.workspace.to_string_lossy().to_string()
    }

    fn set_browser_textarea(
        &self,
        input: &Entity<TextareaState>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = text.len();
        input.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_selected_range(end..end, cx);
        });
    }

    fn sync_browser_address_text(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let display = display_browser_url(text);
        self.set_browser_textarea(&self.browser_address_input, &display, window, cx);
    }

    pub(in crate::app) fn spawn_browser_event_listener(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(90)).await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let _ = entity.update_in(cx, |app, window, cx| {
                    app.drain_browser_events(window, cx);
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn toggle_browser_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser_panel_open {
            self.close_browser_panel(window, cx);
            return;
        }
        self.terminal_side_open = false;
        self.browser_panel_open = true;
        self.browser_error = None;
        if self.browser_tabs.is_empty() {
            self.new_browser_tab(window, cx);
        } else if let Some(tab) = self.browser_active_tab().cloned() {
            self.sync_browser_address_text(&tab.url, window, cx);
        }
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn close_browser_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser_panel_open = false;
        self.browser_permission_prompt = None;
        self.browser_permission_queue.clear();
        for tab in &self.browser_tabs {
            self.browser_host.set_tab_visible(&tab.id, false);
        }
        let _ = window;
        cx.notify();
    }

    pub(in crate::app) fn new_browser_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser_tabs.len() >= BROWSER_TAB_LIMIT {
            self.browser_error = Some(self.tr("browser.error.tab_limit").to_owned());
            cx.notify();
            return;
        }
        let id = format!("browser-tab-{}", self.browser_next_tab_id);
        self.browser_next_tab_id += 1;
        self.browser_tabs.push(BrowserTab::new(id.clone()));
        self.browser_active_tab_id = Some(id);
        self.browser_sites_open = false;
        self.browser_error = None;
        self.set_browser_textarea(&self.browser_address_input, "", window, cx);
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn select_browser_tab(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser_tab_by_id(tab_id).is_none() {
            return;
        }
        self.browser_active_tab_id = Some(tab_id.to_owned());
        self.browser_sites_open = false;
        if let Some(tab) = self.browser_tab_by_id(tab_id).cloned() {
            self.sync_browser_address_text(&tab.url, window, cx);
            self.browser_error = tab.error.clone();
        }
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn close_browser_tab(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser_host.close_tab(tab_id);
        let Some(index) = self.browser_tabs.iter().position(|tab| tab.id == tab_id) else {
            return;
        };
        self.browser_tabs.remove(index);
        if self.browser_active_tab_id.as_deref() == Some(tab_id) {
            let next = if self.browser_tabs.is_empty() {
                None
            } else {
                let pick = index.min(self.browser_tabs.len() - 1);
                Some(self.browser_tabs[pick].id.clone())
            };
            self.browser_active_tab_id = next;
            if let Some(tab) = self.browser_active_tab().cloned() {
                self.sync_browser_address_text(&tab.url, window, cx);
            } else {
                self.set_browser_textarea(&self.browser_address_input, "", window, cx);
            }
        }
        if self
            .browser_permission_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.tab_id == tab_id)
        {
            self.browser_permission_prompt = None;
        }
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn submit_browser_address(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self
            .browser_address_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if input.is_empty() {
            return;
        }
        self.open_browser_url(&input, window, cx);
    }

    fn browser_host_rect_for_window(&self, window: &Window) -> BrowserHostRect {
        let (geometry, layout) = self.browser_webview_viewport_layout(window);
        geometry.webview_rect(&layout)
    }

    pub(in crate::app) fn open_browser_url(
        &mut self,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.browser_panel_open {
            self.terminal_side_open = false;
            self.browser_panel_open = true;
        }
        self.browser_error = None;
        let prepared = match self.browser_host.prepare_navigation(input) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.browser_error = Some(error);
                cx.notify();
                return;
            }
        };
        if self.browser_active_tab_id.is_none() || self.browser_active_tab().is_none() {
            self.new_browser_tab(window, cx);
        }
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        if !self.browser_host.is_supported() {
            let unsupported = self.tr("browser.error.unsupported").to_owned();
            if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                tab.url = prepared.clone();
                tab.navigated = false;
                tab.error = Some(unsupported.clone());
                tab.loading = false;
            }
            self.browser_error = Some(unsupported);
            self.sync_browser_address_text(&prepared, window, cx);
            cx.notify();
            return;
        }
        let Some(hwnd) = browser_window_hwnd(window) else {
            self.browser_error = Some(self.tr("browser.error.no_window").to_owned());
            cx.notify();
            return;
        };
        if self.browser_host.has_tab(&tab_id) {
            match self.browser_host.navigate(&tab_id, &prepared) {
                Ok(resolved) => {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.url = resolved.clone();
                        tab.loading = true;
                        tab.error = None;
                        tab.cert_error = false;
                        tab.guest_failure = None;
                    }
                    self.sync_browser_address_text(&resolved, window, cx);
                }
                Err(error) => {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.error = Some(error.clone());
                        tab.loading = false;
                    }
                    self.browser_error = Some(error);
                }
            }
        } else {
            let rect = self.browser_host_rect_for_window(window);
            match self
                .browser_host
                .create_tab(hwnd, &tab_id, &prepared, rect, false)
            {
                Ok(resolved) => {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.url = resolved.clone();
                        tab.navigated = true;
                        tab.loading = true;
                        tab.ready = false;
                        tab.error = None;
                        tab.cert_error = false;
                        tab.load_error_code = None;
                        tab.guest_failure = None;
                    }
                    self.sync_browser_address_text(&resolved, window, cx);
                }
                Err(error) => {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.error = Some(error.clone());
                        tab.loading = false;
                    }
                    self.browser_error = Some(error);
                }
            }
        }
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn browser_go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.browser_active_tab_id.clone()
            && self.browser_host.go_back(&tab_id).is_ok()
        {
            self.browser_error = None;
            self.sync_browser_host_layout(window);
            cx.notify();
        }
    }

    pub(in crate::app) fn browser_go_forward(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab_id) = self.browser_active_tab_id.clone()
            && self.browser_host.go_forward(&tab_id).is_ok()
        {
            self.browser_error = None;
            self.sync_browser_host_layout(window);
            cx.notify();
        }
    }

    pub(in crate::app) fn browser_reload_or_stop(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        let loading = self
            .browser_tab_by_id(&tab_id)
            .is_some_and(|tab| tab.loading);
        if loading {
            let _ = self.browser_host.stop(&tab_id);
            if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                tab.loading = false;
            }
            cx.notify();
        } else {
            self.browser_reload_active(window, cx);
        }
    }

    pub(in crate::app) fn browser_reload_active(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        self.browser_reload_tab(&tab_id);
        cx.notify();
    }

    fn browser_reload_tab(&mut self, tab_id: &str) {
        if let Some(tab) = self.browser_tab_by_id_mut(tab_id) {
            tab.loading = true;
            tab.error = None;
            tab.cert_error = false;
            tab.load_error_code = None;
            tab.guest_failure = None;
        }
        if self.browser_host.has_tab(tab_id) {
            let _ = self.browser_host.reload(tab_id);
        } else if let Some(tab) = self.browser_tab_by_id(tab_id).cloned()
            && !tab.url.is_empty()
        {
            let prepared = tab.url.clone();
            let _ = self.browser_host.navigate(tab_id, &prepared);
        }
    }

    pub(in crate::app) fn browser_recover_guest_failure(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
            tab.guest_failure = None;
            tab.error = None;
        }
        self.browser_reload_tab(&tab_id);
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn browser_open_local_file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = rfd::FileDialog::new()
            .set_title(self.tr("browser.new_tab.open_file"))
            .add_filter("HTML", &["html", "htm"])
            .pick_file()
        else {
            return;
        };
        self.open_local_html_in_browser(&path, window, cx);
    }

    /// 从文件树/预览打开本地 HTML；有已导航标签时新开标签，避免覆盖当前页面。
    pub(in crate::app) fn open_local_html_in_browser(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Ok(url) = url::Url::from_file_path(&canonical) else {
            self.browser_error = Some(self.tr("browser.error.local_file").to_owned());
            cx.notify();
            return;
        };
        if !self.browser_panel_open {
            self.terminal_side_open = false;
            self.browser_panel_open = true;
        }
        let active_navigated = self
            .browser_active_tab()
            .is_some_and(|tab| tab.navigated || tab.error.is_some());
        if self.browser_active_tab().is_none() || active_navigated {
            self.new_browser_tab(window, cx);
        }
        self.open_browser_url(url.as_str(), window, cx);
    }

    pub(in crate::app) fn browser_cycle_viewport(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.settings.embedded_browser_viewport_preference;
        let next = match current.mode {
            BrowserViewportMode::Normal => BrowserViewportPreference {
                mode: BrowserViewportMode::Responsive,
                viewport: BrowserViewportSize {
                    width: 390,
                    height: 844,
                },
                zoom: BrowserViewportZoom::Fit,
            },
            BrowserViewportMode::Responsive => {
                let next_viewport = match current.viewport.preset_id() {
                    "phone" => BrowserViewportSize {
                        width: 834,
                        height: 1112,
                    },
                    "tablet" => BrowserViewportSize {
                        width: 1440,
                        height: 900,
                    },
                    "desktop" => BrowserViewportSize {
                        width: 1920,
                        height: 1080,
                    },
                    "slide" | "custom" => {
                        // 走完预设后回到常规模式。
                        self.apply_browser_viewport_preference(
                            BrowserViewportPreference {
                                mode: BrowserViewportMode::Normal,
                                viewport: current.viewport,
                                zoom: BrowserViewportZoom::Fit,
                            },
                            window,
                            cx,
                        );
                        return;
                    }
                    _ => BrowserViewportSize {
                        width: 390,
                        height: 844,
                    },
                };
                BrowserViewportPreference {
                    mode: BrowserViewportMode::Responsive,
                    viewport: next_viewport,
                    zoom: BrowserViewportZoom::Fit,
                }
            }
        };
        self.apply_browser_viewport_preference(next, window, cx);
    }

    pub(in crate::app) fn browser_cycle_zoom(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.settings.embedded_browser_viewport_preference;
        next.zoom = next.zoom.next();
        self.apply_browser_viewport_preference(next, window, cx);
    }

    fn apply_browser_viewport_preference(
        &mut self,
        preference: BrowserViewportPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.embedded_browser_viewport_preference = preference;
        if let Err(error) = settings::update_field(
            "embeddedBrowserViewportPreference",
            Some(preference.to_json()),
        ) {
            self.browser_error = Some(error);
        }
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn browser_toggle_sites(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser_sites_open = !self.browser_sites_open;
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn browser_apply_permission_prompt(
        &mut self,
        origin: &str,
        permission: &str,
        action: PermissionPromptAction,
        cx: &mut Context<Self>,
    ) {
        let prompt = self.browser_permission_prompt.clone();
        if let Err(error) = self
            .browser_permissions
            .apply_prompt(origin, permission, action)
        {
            self.browser_error = Some(error);
            cx.notify();
            return;
        }
        self.browser_shared.mark_prompt_resolved(origin, permission);
        self.browser_shared
            .sync_permissions(&self.browser_permissions);
        let reload_tab = prompt.as_ref().map(|prompt| prompt.tab_id.clone());
        self.browser_permission_prompt = self.browser_permission_queue.pop_front();
        if matches!(
            action,
            PermissionPromptAction::AllowAlways | PermissionPromptAction::AllowSession
        ) && let Some(tab_id) = reload_tab
        {
            self.browser_reload_tab(&tab_id);
            self.browser_notice = Some(self.tr("browser.permission.granted_reloading").to_owned());
        }
        cx.notify();
    }

    pub(in crate::app) fn browser_write_site_permission(
        &mut self,
        origin: &str,
        permission: &str,
        value: Option<SitePermissionValue>,
        cx: &mut Context<Self>,
    ) {
        let result = match value {
            Some(value) => self.browser_permissions.write(origin, permission, value),
            None => self.browser_permissions.remove(origin, permission),
        };
        if let Err(error) = result {
            self.browser_error = Some(error);
        } else {
            self.browser_shared
                .sync_permissions(&self.browser_permissions);
        }
        cx.notify();
    }

    pub(in crate::app) fn browser_clear_all_site_permissions(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.browser_permissions.clear() {
            self.browser_error = Some(error);
        } else {
            self.browser_shared
                .sync_permissions(&self.browser_permissions);
            self.browser_notice = Some(self.tr("browser.sites.cleared").to_owned());
        }
        cx.notify();
    }

    // ── 设计模式 ────────────────────────────────────────────────────────────

    fn design_plugin_enabled(&mut self) -> bool {
        let has_plugin = self
            .extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == "design@nibi-official");
        if let Some(plugin) = has_plugin {
            return plugin.enabled && !plugin.suppressed;
        }
        let Ok(paths) = crate::extensions::ExtensionPaths::resolve(&self.workspace)
            .ok_or_else(|| "无法解析用户目录".to_owned())
        else {
            return false;
        };
        let Ok(snapshot) = crate::extensions::load_snapshot(&paths, &self.resources.plugins) else {
            return false;
        };
        self.extension_snapshot = snapshot;
        self.extension_snapshot
            .plugins
            .iter()
            .find(|plugin| plugin.id == "design@nibi-official")
            .is_some_and(|plugin| plugin.enabled && !plugin.suppressed)
    }

    fn browser_design_request(&mut self, tab_id: &str, js: String, request: BrowserScriptRequest) {
        let request_id = format!("browser-req-{}", self.browser_request_seq);
        self.browser_request_seq += 1;
        self.browser_script_requests
            .insert(request_id.clone(), request);
        self.browser_host
            .evaluate_script_with_request(tab_id, &request_id, &js);
    }

    fn browser_design_send_command(
        &mut self,
        tab_id: &str,
        command: &serde_json::Value,
        command_type: &str,
    ) {
        let js = design_command_script(command);
        self.browser_design_request(
            tab_id,
            js,
            BrowserScriptRequest::DesignCommand {
                tab_id: tab_id.to_owned(),
                command_type: command_type.to_owned(),
            },
        );
    }

    fn browser_design_refresh_page_state(&mut self, tab_id: &str) {
        let signals_js = design_signals_script();
        self.browser_design_request(
            tab_id,
            signals_js,
            BrowserScriptRequest::ReadDesignSignals {
                tab_id: tab_id.to_owned(),
            },
        );
        let info_js = design_command_script(&serde_json::json!({"type": "read-info"}));
        self.browser_design_request(
            tab_id,
            info_js,
            BrowserScriptRequest::ReadDesignInfo {
                tab_id: tab_id.to_owned(),
            },
        );
    }

    pub(in crate::app) fn browser_toggle_design_mode(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        let Some(tab) = self.browser_tab_by_id(&tab_id).cloned() else {
            return;
        };
        if tab.design_source_path.is_none() || !is_design_source_page_url(&tab.url) {
            self.browser_error = Some(self.tr("browser.design.source.pageUnavailable").to_owned());
            cx.notify();
            return;
        }
        if tab.design.panel_open {
            let dispose = design_command_script(&design_dispose_command());
            let _ = self.browser_host.evaluate_script(&tab_id, &dispose);
            if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                let source_path = tab.design_source_path.clone();
                let history = std::mem::take(&mut tab.design_history);
                tab.design = crate::browser_design::BrowserDesignState::default();
                tab.design_source_path = source_path;
                tab.design_history = history;
            }
            self.browser_selected_variable = None;
            self.browser_error = None;
            cx.notify();
            return;
        }
        if !self.design_plugin_enabled() {
            self.browser_error = Some(self.tr("browser.design.plugin_required").to_owned());
            cx.notify();
            return;
        }
        if !self.browser_host.has_tab(&tab_id) {
            self.browser_error = Some(self.tr("browser.design.source.pageUnavailable").to_owned());
            cx.notify();
            return;
        }
        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
            tab.design.panel_open = true;
        }
        self.browser_error = None;
        let install_js = design_install_script();
        self.browser_design_request(
            &tab_id,
            install_js,
            BrowserScriptRequest::InstallDesignRuntime {
                tab_id: tab_id.clone(),
            },
        );
        cx.notify();
    }

    pub(in crate::app) fn browser_design_set_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        let mode = if mode == "select" {
            "select"
        } else if mode == "text" {
            "text"
        } else {
            "off"
        };
        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
            tab.design.mode = mode.to_owned();
        }
        self.browser_design_send_command(&tab_id, &design_set_mode_command(mode), "set-mode");
        cx.notify();
    }

    pub(in crate::app) fn browser_design_select_parent(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        self.browser_design_send_command(&tab_id, &design_select_parent_command(), "select-parent");
        cx.notify();
    }

    pub(in crate::app) fn browser_design_set_variant(
        &mut self,
        variant: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
            tab.design.variant = variant.map(str::to_owned);
        }
        self.browser_design_send_command(
            &tab_id,
            &design_set_variant_command(variant),
            "set-variant",
        );
        cx.notify();
    }

    pub(in crate::app) fn browser_design_step_slide(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(tab_id) = self.browser_active_tab_id.clone() else {
            return;
        };
        let Some((index, count)) = self
            .browser_tab_by_id(&tab_id)
            .map(|tab| (tab.design.slide_index, tab.design.slide_count))
        else {
            return;
        };
        if count == 0 {
            return;
        }
        let next = (index as i32 + delta).clamp(0, count.saturating_sub(1) as i32) as usize;
        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
            tab.design.slide_index = next;
        }
        self.browser_design_send_command(&tab_id, &design_go_to_slide_command(next), "go-to-slide");
        cx.notify();
    }

    pub(in crate::app) fn browser_design_select_property(
        &mut self,
        property: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_active_tab().cloned() else {
            return;
        };
        if let Some(tab_mut) = self.browser_tab_by_id_mut(&tab.id) {
            tab_mut.design.style_property = property.to_owned();
        }
        let value = tab
            .design
            .selections
            .last()
            .map(|selection| selection.style_value(property).to_owned())
            .unwrap_or_default();
        self.set_browser_textarea(&self.browser_style_input, &value, window, cx);
        cx.notify();
    }

    pub(in crate::app) fn browser_design_select_variable(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser_selected_variable = Some(name.to_owned());
        let value = self
            .browser_active_tab()
            .and_then(|tab| tab.design.variable_preview.get(name).cloned())
            .unwrap_or_default();
        self.set_browser_textarea(&self.browser_variable_input, &value, window, cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn browser_design_commit(
        &mut self,
        tab_id: &str,
        path: &Path,
        before: &str,
        after: &str,
        elements: Vec<crate::browser_design::ElementChange>,
        variables: Vec<crate::browser_design::VariableChange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = window;
        match write_design_source_file(&self.workspace, path, before, after) {
            Ok(true) => {
                if let Some(tab) = self.browser_tab_by_id_mut(tab_id) {
                    tab.design_history.record_commit(DesignWriteEntry {
                        path: path.to_path_buf(),
                        before: before.to_owned(),
                        after: after.to_owned(),
                        elements,
                        variables,
                    });
                    tab.design.save_state = DesignSaveState::Saved;
                    tab.design.save_error = None;
                    tab.design.undo_depth = tab.design_history.undo.len();
                    tab.design.redo_depth = tab.design_history.redo.len();
                }
                self.browser_notice = Some(self.tr("browser.design.saved_reloading").to_owned());
                self.browser_reload_tab(tab_id);
            }
            Ok(false) => {
                let message = self.tr("browser.design.save.changed").to_owned();
                if let Some(tab) = self.browser_tab_by_id_mut(tab_id) {
                    tab.design.save_state = DesignSaveState::Error;
                    tab.design.save_error = Some(message);
                }
            }
            Err(error) => {
                if let Some(tab) = self.browser_tab_by_id_mut(tab_id) {
                    tab.design.save_state = DesignSaveState::Error;
                    tab.design.save_error = Some(error);
                }
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn browser_design_fail(
        &mut self,
        tab_id: &str,
        reason: DesignWriteFailureReason,
        cx: &mut Context<Self>,
    ) {
        let message = self.tr(reason.message_id()).to_owned();
        if let Some(tab) = self.browser_tab_by_id_mut(tab_id) {
            tab.design.save_state = DesignSaveState::Error;
            tab.design.save_error = Some(message);
        }
        cx.notify();
    }

    pub(in crate::app) fn browser_design_apply_style(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_active_tab().cloned() else {
            return;
        };
        let Some(path) = tab.design_source_path.clone() else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::NotLocal, cx);
            return;
        };
        let Some(primary) = tab.design.selections.last().cloned() else {
            return;
        };
        if let Some(tab_mut) = self.browser_tab_by_id_mut(&tab.id) {
            tab_mut.design.save_state = DesignSaveState::Saving;
            tab_mut.design.save_error = None;
        }
        let value = self.browser_style_input.read(cx).value().trim().to_owned();
        let source = match read_design_source_file(&self.workspace, &path) {
            Ok(source) => source,
            Err(_) => {
                self.browser_design_fail(&tab.id, DesignWriteFailureReason::Read, cx);
                return;
            }
        };
        let property = tab.design.style_property.clone();
        let mut styles = std::collections::BTreeMap::new();
        styles.insert(property, if value.is_empty() { None } else { Some(value) });
        let edit = DesignElementEdit {
            selector: primary.selector.clone(),
            source: primary.source.clone(),
            styles,
            text: None,
            fallback_style: primary.style_attribute.clone(),
            fallback_text: None,
        };
        let Some(plan) = plan_element_commit(&source, &[edit]) else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::Stale, cx);
            return;
        };
        self.browser_design_commit(
            &tab.id,
            &path,
            &source,
            &plan.after,
            plan.changes,
            Vec::new(),
            window,
            cx,
        );
    }

    pub(in crate::app) fn browser_design_apply_text(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_active_tab().cloned() else {
            return;
        };
        let Some(path) = tab.design_source_path.clone() else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::NotLocal, cx);
            return;
        };
        let Some(primary) = tab.design.selections.last().cloned() else {
            return;
        };
        let value = self.browser_text_input.read(cx).value().to_owned();
        if value.trim().is_empty() {
            let message = self.tr("browser.design.text.empty").to_owned();
            if let Some(tab_mut) = self.browser_tab_by_id_mut(&tab.id) {
                tab_mut.design.save_state = DesignSaveState::Error;
                tab_mut.design.save_error = Some(message);
            }
            cx.notify();
            return;
        }
        let source = match read_design_source_file(&self.workspace, &path) {
            Ok(source) => source,
            Err(_) => {
                self.browser_design_fail(&tab.id, DesignWriteFailureReason::Read, cx);
                return;
            }
        };
        let edit = DesignElementEdit {
            selector: primary.selector.clone(),
            source: primary.source.clone(),
            styles: std::collections::BTreeMap::new(),
            text: Some(value.to_string()),
            fallback_style: None,
            fallback_text: primary.editable_text.clone(),
        };
        let Some(plan) = plan_element_commit(&source, &[edit]) else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::Stale, cx);
            return;
        };
        self.browser_design_commit(
            &tab.id,
            &path,
            &source,
            &plan.after,
            plan.changes,
            Vec::new(),
            window,
            cx,
        );
    }

    pub(in crate::app) fn browser_design_apply_variable(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_active_tab().cloned() else {
            return;
        };
        let Some(path) = tab.design_source_path.clone() else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::NotLocal, cx);
            return;
        };
        let value = self
            .browser_variable_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let source = match read_design_source_file(&self.workspace, &path) {
            Ok(source) => source,
            Err(_) => {
                self.browser_design_fail(&tab.id, DesignWriteFailureReason::Read, cx);
                return;
            }
        };
        let Some((after, change)) = plan_variable_commit(&source, name, &value) else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::Stale, cx);
            return;
        };
        self.browser_design_commit(
            &tab.id,
            &path,
            &source,
            &after,
            Vec::new(),
            vec![change],
            window,
            cx,
        );
    }

    pub(in crate::app) fn browser_design_undo_redo(
        &mut self,
        redo: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_active_tab().cloned() else {
            return;
        };
        let Some(path) = tab.design_source_path.clone() else {
            self.browser_design_fail(&tab.id, DesignWriteFailureReason::NotLocal, cx);
            return;
        };
        let current = match read_design_source_file(&self.workspace, &path) {
            Ok(current) => current,
            Err(_) => {
                self.browser_design_fail(&tab.id, DesignWriteFailureReason::Read, cx);
                return;
            }
        };
        let prepared = {
            let Some(tab_mut) = self.browser_tab_by_id_mut(&tab.id) else {
                return;
            };
            tab_mut.design_history.prepare_step(&path, &current, redo)
        };
        match prepared {
            Ok(Some(plan)) => {
                let target = plan.target.clone();
                match write_design_source_file(&self.workspace, &path, &current, &target) {
                    Ok(true) => {
                        if let Some(tab_mut) = self.browser_tab_by_id_mut(&tab.id) {
                            tab_mut.design_history.apply_step(plan);
                            tab_mut.design.save_state = DesignSaveState::Saved;
                            tab_mut.design.save_error = None;
                            tab_mut.design.undo_depth = tab_mut.design_history.undo.len();
                            tab_mut.design.redo_depth = tab_mut.design_history.redo.len();
                        }
                        self.browser_notice = Some(
                            self.tr(if redo {
                                "browser.design.redone"
                            } else {
                                "browser.design.undone"
                            })
                            .to_owned(),
                        );
                        self.browser_reload_tab(&tab.id);
                    }
                    Ok(false) | Err(_) => {
                        self.browser_design_fail(&tab.id, DesignWriteFailureReason::Changed, cx);
                        return;
                    }
                }
            }
            Ok(None) => {}
            Err(reason) => {
                self.browser_design_fail(&tab.id, reason, cx);
                return;
            }
        }
        cx.notify();
    }

    // ── 导出与截图 ──────────────────────────────────────────────────────────

    fn browser_export_ready(&mut self) -> Option<BrowserTab> {
        let Some(tab) = self.browser_active_tab().cloned() else {
            self.browser_error = Some(self.tr("browser.error.no_tab").to_owned());
            return None;
        };
        if !tab.ready || tab.loading || tab.guest_failure.is_some() || tab.error.is_some() {
            self.browser_error = Some(self.tr("browser.error.not_ready").to_owned());
            return None;
        }
        if self.browser_pending_export.is_some() {
            self.browser_notice = Some(self.tr("browser.export.busy").to_owned());
            return None;
        }
        Some(tab)
    }

    fn begin_browser_export(&mut self) -> String {
        let request_id = format!("browser-export-{}", self.browser_request_seq);
        self.browser_request_seq += 1;
        self.browser_pending_export = Some(BrowserPendingExport {
            request_id: request_id.clone(),
            started_at: Instant::now(),
        });
        request_id
    }

    pub(in crate::app) fn browser_export_png_dialog(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_export_ready() else {
            cx.notify();
            return;
        };
        let display_url = display_browser_url(&tab.url);
        let default_name =
            build_browser_export_file_name(&tab.title, &display_url, BrowserExportFormat::Png);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PNG 图片", &["png"])
            .save_file()
        else {
            return;
        };
        let path = ensure_extension(path, "png");
        let request_id = self.begin_browser_export();
        self.browser_notice = Some(self.tr("browser.export.exporting").to_owned());
        self.browser_host
            .export_page_png(&tab.id, &request_id, path);
        cx.notify();
    }

    pub(in crate::app) fn browser_export_pdf_dialog(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_export_ready() else {
            cx.notify();
            return;
        };
        let display_url = display_browser_url(&tab.url);
        let default_name =
            build_browser_export_file_name(&tab.title, &display_url, BrowserExportFormat::Pdf);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PDF 文档", &["pdf"])
            .save_file()
        else {
            return;
        };
        let path = ensure_extension(path, "pdf");
        let request_id = self.begin_browser_export();
        self.browser_notice = Some(self.tr("browser.export.exporting").to_owned());
        self.browser_host
            .export_pdf(&tab.id, &request_id, path, true, true);
        cx.notify();
    }

    pub(in crate::app) fn browser_capture_selected_element(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.browser_export_ready() else {
            cx.notify();
            return;
        };
        let Some(selection) = tab.design.selections.last() else {
            self.browser_error = Some(self.tr("browser.design.no_selection").to_owned());
            cx.notify();
            return;
        };
        let Some(rect) = selection.rect else {
            self.browser_error = Some(self.tr("browser.design.capture_unavailable").to_owned());
            cx.notify();
            return;
        };
        let display_url = display_browser_url(&tab.url);
        let default_name = element_capture_file_name(&tab.title, &display_url);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PNG 图片", &["png"])
            .save_file()
        else {
            return;
        };
        let path = ensure_extension(path, "png");
        let request_id = self.begin_browser_export();
        self.browser_notice = Some(self.tr("browser.export.exporting").to_owned());
        self.browser_host.capture_element(
            &tab.id,
            &request_id,
            path,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
        );
        cx.notify();
    }

    // ── Chrome 数据导入 / 清理 ───────────────────────────────────────────────

    pub(in crate::app) fn browser_import_chrome_data(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.browser_import_busy {
            return;
        }
        if !self.browser_host.is_supported() {
            self.browser_import_status = Some(self.tr("browser.error.unsupported").to_owned());
            cx.notify();
            return;
        }
        let Some(hwnd) = browser_window_hwnd(window) else {
            self.browser_import_status = Some(self.tr("browser.error.no_window").to_owned());
            cx.notify();
            return;
        };
        self.browser_import_busy = true;
        self.browser_import_status = Some(self.tr("browser.settings.importing").to_owned());
        cx.notify();
        let platform = ChromePlatform::current();
        let env = ChromeDiscoveryEnv::from_process();
        let status = match discover_chrome_profile(&env) {
            ChromeProfileDiscovery::Error(code) => {
                format!("{}：{code}", self.tr("browser.settings.import_failed"))
            }
            ChromeProfileDiscovery::Found(source) => {
                let origins = discover_chrome_local_storage_origins(&source.profile_path);
                match self.browser_host.import_chrome_cookies(
                    hwnd,
                    platform,
                    &source.profile_path,
                    false,
                ) {
                    Ok(outcome) => {
                        let local_storage = self
                            .browser_host
                            .import_chrome_local_storage(hwnd, &source.profile_path);
                        let result =
                            finish_chrome_import(outcome.as_ref(), local_storage, origins.len());
                        let mut text = if result.success {
                            format!(
                                "{}：Cookie 导入 {}，跳过 {}，失败 {}",
                                self.tr("browser.settings.import_done"),
                                result.cookies.imported,
                                result.cookies.skipped,
                                result.cookies.failed
                            )
                        } else {
                            format!(
                                "{}：{}",
                                self.tr("browser.settings.import_failed"),
                                result
                                    .error
                                    .or(result.local_storage.error)
                                    .unwrap_or("chrome_browser_data_import_unavailable")
                            )
                        };
                        if !origins.is_empty() {
                            text.push_str(&format!(
                                "；LocalStorage 导入 {} 个来源/{} 条，跳过 {}，失败 {}",
                                result.local_storage.origins_imported,
                                result.local_storage.entries_imported,
                                result.local_storage.origins_skipped,
                                result.local_storage.origins_failed
                            ));
                        }
                        if !result.issues.is_empty() {
                            text.push_str(&format!("；问题：{}", result.issues.join(", ")));
                        }
                        text
                    }
                    Err(error) => format!("{}：{error}", self.tr("browser.settings.import_failed")),
                }
            }
        };
        self.browser_import_busy = false;
        self.browser_import_status = Some(status.clone());
        self.browser_notice = Some(status);
        cx.notify();
    }

    pub(in crate::app) fn browser_clear_data_request(
        &mut self,
        mode: BrowserDataClearMode,
        confirm: bool,
        cx: &mut Context<Self>,
    ) {
        if self.browser_clear_busy {
            return;
        }
        if mode == BrowserDataClearMode::All && confirm && !self.browser_clear_all_confirm {
            self.browser_clear_all_confirm = true;
            cx.notify();
            return;
        }
        self.browser_clear_all_confirm = false;
        self.browser_clear_busy = true;
        self.browser_notice = Some(self.tr("browser.settings.clearing").to_owned());
        self.browser_host.clear_browsing_data(mode);
        cx.notify();
    }

    // ── Host 事件处理 ────────────────────────────────────────────────────────

    pub(in crate::app) fn drain_browser_events(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let events = self.browser_shared.drain_events();
        let mut changed = false;
        for event in events {
            changed |= self.handle_browser_host_event(event, window, cx);
        }
        if let Some(pending) = &self.browser_pending_export
            && pending.started_at.elapsed() > BROWSER_EXPORT_TIMEOUT
        {
            self.browser_pending_export = None;
            self.browser_error = Some(self.tr("browser.export.timeout").to_owned());
            changed = true;
        }
        if changed {
            self.sync_browser_host_layout(window);
            cx.notify();
        }
        changed
    }

    fn handle_browser_host_event(
        &mut self,
        event: BrowserHostEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            BrowserHostEvent::NavigationStarted { tab_id, url } => {
                if url == "about:blank"
                    && self
                        .browser_tab_by_id(&tab_id)
                        .is_some_and(|tab| !tab.url.is_empty() && tab.url != "about:blank")
                {
                    return false;
                }
                let active = self.browser_active_tab_id.as_deref() == Some(tab_id.as_str());
                if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                    tab.loading = true;
                    tab.error = None;
                    tab.cert_error = false;
                    tab.guest_failure = None;
                    if !url.is_empty() {
                        tab.url = url.clone();
                    }
                }
                if active && !url.is_empty() {
                    self.sync_browser_address_text(&url, window, cx);
                }
                true
            }
            BrowserHostEvent::NavigationCompleted {
                tab_id,
                url,
                success,
                error_code,
                cert_error,
                error_message,
            } => {
                if url == "about:blank"
                    && self
                        .browser_tab_by_id(&tab_id)
                        .is_some_and(|tab| !tab.url.is_empty() && tab.url != "about:blank")
                {
                    return false;
                }
                if error_code == Some(-3) {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.loading = false;
                    }
                    return true;
                }
                let active = self.browser_active_tab_id.as_deref() == Some(tab_id.as_str());
                if success {
                    let navigation = self.browser_host.tab_navigation(&tab_id);
                    let current_url = if !url.is_empty() {
                        url.clone()
                    } else {
                        navigation
                            .as_ref()
                            .map(|nav| nav.url.clone())
                            .unwrap_or_default()
                    };
                    let workspace_key = self.browser_workspace_key();
                    let title_after;
                    {
                        let Some(tab) = self.browser_tab_by_id_mut(&tab_id) else {
                            return true;
                        };
                        tab.loading = false;
                        tab.ready = true;
                        tab.navigated = true;
                        tab.error = None;
                        tab.cert_error = false;
                        tab.load_error_code = None;
                        tab.guest_failure = None;
                        if !current_url.is_empty() {
                            tab.url = current_url.clone();
                        }
                        if let Some(navigation) = &navigation {
                            tab.can_go_back = navigation.can_go_back;
                            tab.can_go_forward = navigation.can_go_forward;
                        }
                        // 页面切换时重置设计状态与历史。
                        let display_url = display_browser_url(&tab.url);
                        let page_key = to_design_page_key(&display_url);
                        if tab.design.page_key != page_key {
                            let keep_history = false;
                            let _ = keep_history;
                            tab.design = crate::browser_design::BrowserDesignState::default();
                            tab.design.page_key = page_key;
                            tab.design_history = Default::default();
                            tab.design_signals = Default::default();
                        }
                        tab.design_source_path =
                            crate::browser_design::design_source_path_for_browser_url(&tab.url);
                        title_after = tab.title.clone();
                    }
                    let display_url = self
                        .browser_tab_by_id(&tab_id)
                        .map(|tab| display_browser_url(&tab.url))
                        .unwrap_or_default();
                    if url::Url::parse(&display_url)
                        .ok()
                        .is_some_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
                    {
                        self.browser_recent_visits.record(
                            &display_url,
                            &workspace_key,
                            (!title_after.trim().is_empty()).then_some(title_after),
                            None,
                            None,
                        );
                    }
                    let local = self
                        .browser_tab_by_id(&tab_id)
                        .is_some_and(|tab| tab.design_source_path.is_some());
                    if local && self.browser_host.has_tab(&tab_id) {
                        self.browser_design_request(
                            &tab_id,
                            design_install_script(),
                            BrowserScriptRequest::InstallDesignRuntime {
                                tab_id: tab_id.clone(),
                            },
                        );
                    }
                    if active && !display_url.is_empty() {
                        self.sync_browser_address_text(&display_url, window, cx);
                    }
                    self.browser_error = None;
                } else {
                    let fallback = self.tr("browser.error.load_failed").to_owned();
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.loading = false;
                        tab.ready = false;
                        tab.cert_error = cert_error;
                        tab.load_error_code = error_code;
                        tab.error = Some(error_message.unwrap_or(fallback));
                        if !url.is_empty() {
                            tab.url = url.clone();
                        }
                    }
                    if active {
                        let message = self
                            .browser_tab_by_id(&tab_id)
                            .and_then(|tab| tab.error.clone());
                        self.browser_error = message;
                    }
                }
                self.sync_browser_host_layout(window);
                true
            }
            BrowserHostEvent::TitleChanged { tab_id, title } => {
                if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                    tab.title = title;
                }
                true
            }
            BrowserHostEvent::DesignEvents { tab_id, events } => {
                self.apply_browser_design_events(&tab_id, events, window, cx)
            }
            BrowserHostEvent::DesignUndoShortcut { tab_id, redo } => {
                if self.browser_active_tab_id.as_deref() == Some(tab_id.as_str())
                    && self
                        .browser_active_tab()
                        .is_some_and(|tab| tab.design.panel_open)
                {
                    self.browser_design_undo_redo(redo, window, cx);
                    true
                } else {
                    false
                }
            }
            BrowserHostEvent::PermissionRequested {
                tab_id,
                origin,
                permission,
                media_types,
            } => {
                let prompt = BrowserPermissionPrompt {
                    tab_id,
                    origin,
                    permission,
                    media_types,
                };
                if let Some(current) = &self.browser_permission_prompt {
                    if current.origin == prompt.origin && current.permission == prompt.permission {
                        return false;
                    }
                    let duplicate = self.browser_permission_queue.iter().any(|item| {
                        item.origin == prompt.origin && item.permission == prompt.permission
                    });
                    if !duplicate {
                        self.browser_permission_queue.push_back(prompt);
                    }
                } else {
                    self.browser_permission_prompt = Some(prompt);
                }
                true
            }
            BrowserHostEvent::GuestFailed { tab_id, reason } => {
                let message = match reason.as_str() {
                    "crashed" => self.tr("browser.error.crashed").to_owned(),
                    "unresponsive" => self.tr("browser.error.unresponsive").to_owned(),
                    _ => format!("{}：{reason}", self.tr("browser.error.guest_failed")),
                };
                if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                    tab.guest_failure = Some(message);
                    tab.loading = false;
                    tab.ready = false;
                }
                true
            }
            BrowserHostEvent::NewWindowRequested { url, .. } => {
                self.new_browser_tab(window, cx);
                self.open_browser_url(&url, window, cx);
                true
            }
            BrowserHostEvent::DownloadStarted { tab_id, url, path } => {
                if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                    tab.downloading += 1;
                }
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("download")
                    .to_owned();
                let _ = url;
                self.browser_notice =
                    Some(format!("{}：{name}", self.tr("browser.download.started")));
                true
            }
            BrowserHostEvent::DownloadBlocked { tab_id, url, path } => {
                let _ = (tab_id, url);
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("download")
                    .to_owned();
                self.browser_error =
                    Some(format!("{}：{name}", self.tr("browser.download.blocked")));
                true
            }
            BrowserHostEvent::DownloadCompleted {
                tab_id,
                url,
                path,
                success,
            } => {
                let _ = url;
                if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                    tab.downloading = tab.downloading.saturating_sub(1);
                }
                if success {
                    let name = path
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .and_then(|name| name.to_str())
                        .unwrap_or("download")
                        .to_owned();
                    self.browser_notice =
                        Some(format!("{}：{name}", self.tr("browser.download.done")));
                } else {
                    self.browser_error = Some(self.tr("browser.download.failed").to_owned());
                }
                true
            }
            BrowserHostEvent::ScriptResult {
                request_id,
                tab_id,
                result,
            } => self.handle_browser_script_result(&request_id, &tab_id, &result, window, cx),
            BrowserHostEvent::ExportFinished {
                request_id,
                tab_id,
                ok,
                error,
                path,
                byte_len,
            } => {
                let matches_pending = self
                    .browser_pending_export
                    .as_ref()
                    .is_some_and(|pending| pending.request_id == request_id);
                if matches_pending {
                    self.browser_pending_export = None;
                }
                let _ = (tab_id, byte_len);
                if ok {
                    let name = path
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .and_then(|name| name.to_str())
                        .unwrap_or("export")
                        .to_owned();
                    self.browser_notice =
                        Some(format!("{}：{name}", self.tr("browser.export.done")));
                    self.browser_error = None;
                } else {
                    let message = error.unwrap_or_else(|| "export_failed".to_owned());
                    self.browser_error =
                        Some(format!("{}：{message}", self.tr("browser.export.failed")));
                }
                true
            }
            BrowserHostEvent::DataCleared { mode, ok, error } => {
                self.browser_clear_busy = false;
                if ok {
                    if mode == BrowserDataClearMode::All {
                        let mut errors: Vec<String> = Vec::new();
                        if let Err(error) = self.browser_permissions.clear() {
                            errors.push(error);
                        }
                        self.browser_recent_visits.clear();
                        self.browser_shared
                            .sync_permissions(&self.browser_permissions);
                        self.browser_notice =
                            Some(self.tr("browser.settings.cleared_all").to_owned());
                        if !errors.is_empty() {
                            self.browser_error = Some(errors.join("；"));
                        }
                    } else {
                        self.browser_notice =
                            Some(self.tr("browser.settings.cleared_cache").to_owned());
                    }
                } else {
                    self.browser_error =
                        Some(error.unwrap_or_else(|| "embedded_browser_clear_failed".to_owned()));
                }
                true
            }
        }
    }

    fn apply_browser_design_events(
        &mut self,
        tab_id: &str,
        events: Vec<DesignRuntimeEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut style_seed: Option<String> = None;
        let mut text_seed: Option<String> = None;
        {
            let Some(tab) = self.browser_tab_by_id_mut(tab_id) else {
                return false;
            };
            for event in events {
                match event {
                    DesignRuntimeEvent::SelectionChanged(selections) => {
                        tab.design.selections = selections;
                        if let Some(primary) = tab.design.selections.last() {
                            tab.design.text_writable = primary.editable_text.is_some();
                            tab.design.writable = Some(!primary.source.steps.is_empty());
                            style_seed =
                                Some(primary.style_value(&tab.design.style_property).to_owned());
                            text_seed = Some(primary.editable_text.clone().unwrap_or_default());
                            if let Some(page_url) =
                                (!primary.page_url.is_empty()).then(|| primary.page_url.clone())
                            {
                                let display = display_browser_url(&page_url);
                                tab.design.page_key = to_design_page_key(&display);
                            }
                        } else {
                            tab.design.writable = None;
                            tab.design.text_writable = false;
                        }
                    }
                    DesignRuntimeEvent::ModeChanged { mode } => {
                        tab.design.mode = mode;
                    }
                    DesignRuntimeEvent::SlideChanged { index, count } => {
                        tab.design.slide_index = index;
                        tab.design.slide_count = count;
                    }
                    DesignRuntimeEvent::StageChanged { stage_backdrop } => {
                        tab.design.stage_backdrop = stage_backdrop;
                    }
                }
            }
        }
        if let Some(style) = style_seed {
            self.set_browser_textarea(&self.browser_style_input, &style, window, cx);
        }
        if let Some(text) = text_seed {
            self.set_browser_textarea(&self.browser_text_input, &text, window, cx);
        }
        true
    }

    fn handle_browser_script_result(
        &mut self,
        request_id: &str,
        _tab_id: &str,
        result: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(request) = self.browser_script_requests.remove(request_id) else {
            return false;
        };
        let parsed = parse_script_result_json(result);
        match request {
            BrowserScriptRequest::InstallDesignRuntime { tab_id } => {
                if parsed.as_ref().is_some_and(design_runtime_reply_is_ok) {
                    self.browser_design_refresh_page_state(&tab_id);
                    let panel_open = self
                        .browser_tab_by_id(&tab_id)
                        .is_some_and(|tab| tab.design.panel_open);
                    if panel_open {
                        if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                            tab.design.mode = "select".to_owned();
                        }
                        self.browser_design_send_command(
                            &tab_id,
                            &design_set_mode_command("select"),
                            "set-mode",
                        );
                    }
                } else {
                    let message = self.tr("browser.design.runtime_unavailable").to_owned();
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.design.save_state = DesignSaveState::Error;
                        tab.design.save_error = Some(message);
                    }
                }
                true
            }
            BrowserScriptRequest::ReadDesignSignals { tab_id } => {
                let Some(value) = parsed else {
                    return false;
                };
                let Some(signals) = parse_design_page_signals(&value) else {
                    return false;
                };
                let auto_open;
                {
                    let Some(tab) = self.browser_tab_by_id_mut(&tab_id) else {
                        return false;
                    };
                    tab.design_signals = signals.clone();
                    tab.design.signals = Some(signals.clone());
                    let page_url = tab.url.clone();
                    auto_open =
                        tab.design.panel_open || should_auto_show_design_tools(&signals, &page_url);
                    if signals.slide_count > 0 {
                        tab.design.slide_count = signals.slide_count;
                    }
                    if let Some(variant) = tab.design.variant.clone()
                        && !signals.variants.iter().any(|item| item == &variant)
                    {
                        tab.design.variant = None;
                    }
                }
                if auto_open
                    && !self
                        .browser_tab_by_id(&tab_id)
                        .is_some_and(|tab| tab.design.panel_open)
                    && self.design_plugin_enabled()
                {
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.design.panel_open = true;
                        tab.design.auto_tools_visible = true;
                    }
                    let info_js = design_command_script(&serde_json::json!({"type": "read-info"}));
                    self.browser_design_request(
                        &tab_id,
                        info_js,
                        BrowserScriptRequest::ReadDesignInfo {
                            tab_id: tab_id.clone(),
                        },
                    );
                }
                true
            }
            BrowserScriptRequest::ReadDesignInfo { tab_id } => {
                let Some(value) = parsed else {
                    return false;
                };
                let Some(info) = parse_design_page_info(&value) else {
                    return false;
                };
                let signals_names: Vec<String>;
                let mut first_variable: Option<(String, String)> = None;
                {
                    let Some(tab) = self.browser_tab_by_id_mut(&tab_id) else {
                        return false;
                    };
                    signals_names = info
                        .css_variables
                        .iter()
                        .map(|var| var.name.clone())
                        .collect();
                    tab.design.variable_preview = info
                        .css_variables
                        .iter()
                        .map(|var| (var.name.clone(), var.value.clone()))
                        .collect();
                    if let Some(first) = info.css_variables.first() {
                        first_variable = Some((first.name.clone(), first.value.clone()));
                    }
                    tab.design.page_info = Some(info.clone());
                    tab.design.variant = info.active_variant.clone();
                    tab.design.slide_index = info.current_slide;
                    tab.design.slide_count = info.slide_count;
                    tab.design.stage_backdrop = info.stage_backdrop;
                    let signals = tab.design.signals.clone().unwrap_or_default();
                    tab.design.signals = Some(crate::browser_design::DesignPageSignals {
                        is_design_document: info.is_design_document || signals.is_design_document,
                        css_variable_names: if signals.css_variable_names.is_empty() {
                            signals_names
                        } else {
                            signals.css_variable_names
                        },
                        variants: if info.variants.is_empty() {
                            signals.variants
                        } else {
                            info.variants
                        },
                        slide_count: info.slide_count.max(signals.slide_count),
                    });
                    tab.design.auto_tools_visible = true;
                }
                if let Some((name, value)) = first_variable
                    && self.browser_selected_variable.is_none()
                {
                    self.browser_selected_variable = Some(name);
                    self.set_browser_textarea(&self.browser_variable_input, &value, window, cx);
                }
                true
            }
            BrowserScriptRequest::DesignCommand {
                tab_id,
                command_type,
            } => {
                let _ = command_type;
                if let Some(value) = parsed
                    && matches!(
                        parse_design_runtime_reply(&value),
                        crate::browser_design::DesignRuntimeReply::Missing
                            | crate::browser_design::DesignRuntimeReply::Invalid
                    )
                {
                    let message = self.tr("browser.design.runtime_unavailable").to_owned();
                    if let Some(tab) = self.browser_tab_by_id_mut(&tab_id) {
                        tab.design.save_state = DesignSaveState::Error;
                        tab.design.save_error = Some(message);
                    }
                }
                true
            }
        }
    }

    pub(in crate::app) fn open_browser_sites_from_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_side_open = false;
        self.browser_panel_open = true;
        if self.browser_tabs.is_empty() {
            self.new_browser_tab(window, cx);
        }
        self.browser_sites_open = true;
        self.sync_browser_host_layout(window);
        cx.notify();
    }

    pub(in crate::app) fn browser_reset_viewport_preference(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_browser_viewport_preference(BrowserViewportPreference::default(), window, cx);
    }

    // ── 设置页浏览器动作 ─────────────────────────────────────────────────────

    pub(in crate::app) fn toggle_embedded_browser_allow_insecure_certificates(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let next = !self.settings.embedded_browser_allow_insecure_certificates;
        if let Err(error) = settings::update_field(
            "embeddedBrowserAllowInsecureCertificates",
            Some(serde_json::json!(next)),
        ) {
            self.browser_error = Some(error);
            cx.notify();
            return;
        }
        self.settings.embedded_browser_allow_insecure_certificates = next;
        self.browser_host.set_allow_insecure_certificates(next);
        self.browser_notice = Some(
            self.tr(if next {
                "settings.browser.insecure_certs_on"
            } else {
                "settings.browser.insecure_certs_off"
            })
            .to_owned(),
        );
        cx.notify();
    }

    pub(in crate::app) fn toggle_file_tree_html_click_opens_browser(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let next = !self.settings.file_tree_html_click_opens_browser;
        if let Err(error) = settings::update_field(
            "fileTreeHtmlClickOpensBrowser",
            Some(serde_json::json!(next)),
        ) {
            self.browser_error = Some(error);
            cx.notify();
            return;
        }
        self.settings.file_tree_html_click_opens_browser = next;
        cx.notify();
    }
}
