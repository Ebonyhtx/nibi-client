//! 自动更新与强制升级交互动作、后台轮询与安装交接编排（W2-11）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::app::*;
use crate::force_update::{evaluate_force_update, resolve_force_update_download_url};
use crate::http::CurlTransport;
use crate::i18n::format as i18n_format;
use crate::update_install::{
    InstallHandoffOutcome, InstallHandoffPlan, execute_install_handoff, plan_install_handoff,
    relaunch_current_executable,
};
use crate::updater::{
    CheckTrigger, ManualCheckResult, ReleaseChannel, UpdateEffect, UpdatePhase,
    download_and_verify_update_package, fetch_update_manifest, now_unix_ms,
};

impl NibiDesktopApp {
    /// 启动期初始化自动更新器：Linux `.desktop` 共存对账、pending 说明水合、强制升级门禁与定时检查。
    pub(in crate::app) fn initialize_updater(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        self.reconcile_linux_desktop_entry_on_startup();

        let pending_notes = self.settings.pending_post_update_release_notes.clone();
        let hydrate_effects = self
            .updater_ui
            .machine
            .hydrate_pending_release_notes(pending_notes);
        self.apply_updater_effects(hydrate_effects, cx);

        self.spawn_force_update_check(cx);

        if self.updater_ui.runtime_config.can_use_updater() {
            let startup_effects = self.updater_ui.machine.request_check(CheckTrigger::Startup);
            self.apply_updater_effects(startup_effects, cx);
            self.reschedule_updater_poll(cx);
        }
        self.sync_updater_markdown_views(cx);
    }

    #[cfg(target_os = "linux")]
    fn reconcile_linux_desktop_entry_on_startup(&self) {
        let appimage = std::env::var("APPIMAGE")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let xdg_data_dirs = std::env::var("XDG_DATA_DIRS").ok();
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let user_apps = home.join(".local").join("share").join("applications");
        let argv: Vec<String> = std::env::args().skip(1).collect();
        if let Err(error) = crate::update_install::reconcile_linux_desktop_entry(
            appimage.as_deref(),
            xdg_data_dirs.as_deref(),
            &user_apps,
            &argv,
        ) {
            crate::logging::warn("linux-desktop-entry", &error);
        }
    }

    fn spawn_force_update_check(&self, cx: &mut Context<Self>) {
        let endpoint = self.updater_ui.runtime_config.endpoint_origin.clone();
        if endpoint.trim().is_empty() {
            return;
        }
        let version = self.updater_ui.runtime_config.current_version.clone();
        let platform = self.updater_ui.runtime_config.release_platform.clone();
        let config_dir = crate::paths::ShellPaths::resolve().map(|p| p.config_dir().to_path_buf());
        let weak = self.self_weak.clone();

        cx.spawn(async move |_, cx| {
            let (tx, rx) = smol::channel::bounded(1);
            std::thread::Builder::new()
                .name("nibi-force-update".to_owned())
                .spawn(move || {
                    let transport = CurlTransport;
                    let req = evaluate_force_update(
                        &transport,
                        &endpoint,
                        &version,
                        &platform,
                        config_dir.as_deref(),
                        now_unix_ms(),
                    );
                    let _ = tx.send_blocking(req);
                })
                .ok();
            let Ok(Some(requirement)) = rx.recv().await else {
                return;
            };
            cx.update(|cx| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |app, cx| {
                        app.on_force_update_required(requirement, cx);
                    });
                }
            });
        })
        .detach();
    }

    fn on_force_update_required(
        &mut self,
        requirement: crate::force_update::ForceUpdateRequirement,
        cx: &mut Context<Self>,
    ) {
        crate::logging::warn(
            "force-update",
            &format!(
                "命中强制升级：current={} minimal={} from_lkg={}",
                requirement.current_version, requirement.minimal_version, requirement.from_lkg
            ),
        );
        self.updater_ui.force_update = Some(requirement);
        self.updater_ui.dialog_open = false;
        self.updater_ui.hover_notes_open = false;
        self.updater_ui.hover_notes_pinned = false;
        self.updater_ui.pill_hovered = false;
        self.updater_ui.popover_hovered = false;
        let effects = self.updater_ui.machine.activate_force_update();
        self.apply_updater_effects(effects, cx);
        cx.notify();
    }

    fn reschedule_updater_poll(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.poll_generation = self.updater_ui.poll_generation.wrapping_add(1);
        let generation = self.updater_ui.poll_generation;
        if !self.updater_ui.runtime_config.can_use_updater()
            || matches!(
                self.updater_ui.machine.phase,
                UpdatePhase::DownloadProgress(_)
            )
            || self.updater_ui.machine.is_target_locked()
        {
            return;
        }
        let interval_secs = self.updater_ui.machine.poll_interval_secs();
        let weak = self.self_weak.clone();
        cx.spawn(async move |_, cx| {
            smol::Timer::after(Duration::from_secs(interval_secs)).await;
            cx.update(|cx| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |app, cx| {
                        if app.updater_ui.poll_generation != generation || app.window_closing {
                            return;
                        }
                        let effects = app.updater_ui.machine.request_check(CheckTrigger::Poll);
                        app.apply_updater_effects(effects, cx);
                        app.reschedule_updater_poll(cx);
                    });
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn check_for_updates_from_ui(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.action_error = None;
        if matches!(
            self.updater_ui.machine.phase,
            UpdatePhase::UpdateDownloaded(_)
        ) && self.updater_ui.machine.is_ready_current_target()
        {
            self.open_update_dialog(cx);
            return;
        }
        let effects = self.updater_ui.machine.request_check(CheckTrigger::Manual);
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn notify_updater_preview_channel_changed(
        &mut self,
        receive_preview: bool,
        cx: &mut Context<Self>,
    ) {
        let effects = self
            .updater_ui
            .machine
            .set_receive_preview_updates(receive_preview);
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn notify_updater_auto_download_changed(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let effects = self.updater_ui.machine.set_auto_download(enabled);
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn open_update_dialog(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.hover_notes_open = false;
        self.updater_ui.hover_notes_pinned = false;
        self.updater_ui.pill_hovered = false;
        self.updater_ui.popover_hovered = false;
        self.updater_ui.dialog_open = true;
        self.updater_ui.restart_confirm_running_tasks = None;
        self.sync_updater_markdown_views(cx);
        cx.notify();
    }

    pub(in crate::app) fn close_update_dialog(&mut self, cx: &mut Context<Self>) {
        // 下载中允许用户先隐藏弹窗回到工作区（顶栏胶囊保持进度入口），但不取消下载。
        self.updater_ui.dialog_open = false;
        self.updater_ui.restart_confirm_running_tasks = None;
        cx.notify();
    }

    /// 顶栏胶囊与悬浮日志卡联动悬停：离开后留 220ms 过渡窗口，让指针平稳滑入日志卡滚动阅读，
    /// 同时不会因掠过胶囊意外关闭 `▾` 钉住的面板。
    pub(in crate::app) fn on_update_pill_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.updater_ui.pill_hovered = hovered;
        if hovered {
            self.updater_ui.hover_close_generation =
                self.updater_ui.hover_close_generation.wrapping_add(1);
            if !self.updater_ui.hover_notes_open {
                self.updater_ui.hover_notes_open = true;
                self.sync_updater_markdown_views(cx);
                cx.notify();
            }
        } else {
            self.schedule_hover_notes_close(cx);
        }
    }

    pub(in crate::app) fn on_update_popover_hover(
        &mut self,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        self.updater_ui.popover_hovered = hovered;
        if hovered {
            self.updater_ui.hover_close_generation =
                self.updater_ui.hover_close_generation.wrapping_add(1);
        } else {
            self.schedule_hover_notes_close(cx);
        }
    }

    fn schedule_hover_notes_close(&mut self, cx: &mut Context<Self>) {
        if self.updater_ui.hover_notes_pinned
            || self.updater_ui.pill_hovered
            || self.updater_ui.popover_hovered
        {
            return;
        }
        self.updater_ui.hover_close_generation =
            self.updater_ui.hover_close_generation.wrapping_add(1);
        let close_gen = self.updater_ui.hover_close_generation;
        let weak = self.self_weak.clone();
        cx.spawn(async move |_, cx| {
            smol::Timer::after(Duration::from_millis(220)).await;
            cx.update(|cx| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |app, cx| {
                        if app.updater_ui.hover_close_generation == close_gen
                            && !app.updater_ui.hover_notes_pinned
                            && !app.updater_ui.pill_hovered
                            && !app.updater_ui.popover_hovered
                            && app.updater_ui.hover_notes_open
                        {
                            app.updater_ui.hover_notes_open = false;
                            cx.notify();
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn toggle_update_hover_notes(&mut self, cx: &mut Context<Self>) {
        if self.updater_ui.hover_notes_pinned || self.updater_ui.hover_notes_open {
            self.close_update_hover_notes(cx);
        } else {
            self.updater_ui.hover_notes_pinned = true;
            self.updater_ui.hover_notes_open = true;
            self.sync_updater_markdown_views(cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn close_update_hover_notes(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.hover_close_generation =
            self.updater_ui.hover_close_generation.wrapping_add(1);
        self.updater_ui.hover_notes_open = false;
        self.updater_ui.hover_notes_pinned = false;
        self.updater_ui.pill_hovered = false;
        self.updater_ui.popover_hovered = false;
        cx.notify();
    }

    pub(in crate::app) fn toggle_update_dialog_notes(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.dialog_notes_expanded = !self.updater_ui.dialog_notes_expanded;
        if self.updater_ui.dialog_notes_expanded {
            self.sync_updater_markdown_views(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn start_update_download(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.action_error = None;
        let effects = self.updater_ui.machine.request_download();
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn cancel_update_download(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.action_error = None;
        let effects = self.updater_ui.machine.cancel_download();
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn skip_current_update_version(
        &mut self,
        version: &str,
        cx: &mut Context<Self>,
    ) {
        let effects = self.updater_ui.machine.skip_version(version);
        self.updater_ui.dialog_open = false;
        self.updater_ui.hover_notes_open = false;
        self.updater_ui.hover_notes_pinned = false;
        self.updater_ui.action_error = None;
        self.status_notice = Some(i18n_format(
            self.locale,
            "update.notice.skipped",
            &[("version", version)],
        ));
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn clear_skipped_update_for_channel(
        &mut self,
        channel: ReleaseChannel,
        cx: &mut Context<Self>,
    ) {
        let effects = self.updater_ui.machine.clear_skipped_version(channel);
        self.apply_updater_effects(effects, cx);
    }

    pub(in crate::app) fn running_task_count_for_update(&self) -> usize {
        let running_sessions = self
            .sessions
            .iter()
            .filter(|s| s.phase == "running")
            .count();
        if running_sessions > 0 {
            running_sessions
        } else if self.sending {
            1
        } else {
            0
        }
    }

    pub(in crate::app) fn request_restart_to_update(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.action_error = None;
        let running = self.running_task_count_for_update();
        if running > 0 && self.updater_ui.restart_confirm_running_tasks.is_none() {
            self.updater_ui.restart_confirm_running_tasks = Some(running);
            cx.notify();
            return;
        }
        self.confirm_install_update_now(cx);
    }

    pub(in crate::app) fn cancel_restart_confirm(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.restart_confirm_running_tasks = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_install_update_now(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.restart_confirm_running_tasks = None;
        self.updater_ui.action_error = None;
        match self.updater_ui.machine.request_install() {
            Ok(effects) => self.apply_updater_effects(effects, cx),
            Err(error) => {
                self.updater_ui.action_error = Some(error);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn open_post_update_notes(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.post_update_notes_open = true;
        self.sync_updater_markdown_views(cx);
        cx.notify();
    }

    pub(in crate::app) fn dismiss_post_update_notes(&mut self, cx: &mut Context<Self>) {
        self.updater_ui.post_update_notes_open = false;
        if let Some(version) = self
            .updater_ui
            .machine
            .pending_post_update_notes
            .as_ref()
            .map(|n| n.version.clone())
        {
            let effects = self
                .updater_ui
                .machine
                .acknowledge_post_update_notes(&version);
            self.apply_updater_effects(effects, cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_force_update_manual_download(&mut self, cx: &mut Context<Self>) {
        let url = resolve_force_update_download_url(
            &self.updater_ui.runtime_config.endpoint_origin,
            self.locale,
        );
        cx.open_url(&url);
        self.quit_for_force_update(cx);
    }

    pub(in crate::app) fn quit_for_force_update(&mut self, cx: &mut Context<Self>) {
        self.explicit_quit = true;
        self.worktree_quit_allow = true;
        cx.quit();
    }

    pub(in crate::app) fn cancel_active_update_download_for_quit(&mut self) {
        if let Some((_, cancel)) = self.updater_ui.active_download_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(in crate::app) fn sync_updater_markdown_views(&mut self, cx: &mut Context<Self>) {
        let vm = self.updater_ui.machine.view_model();
        if let Some(notes) = vm.release_notes.as_ref() {
            let key = format!("{}:{}", self.locale.key(), notes.version);
            if self.updater_ui.rendered_notes_key.as_deref() != Some(key.as_str()) {
                let localized = notes.localized_for(self.locale);
                self.updater_ui
                    .release_notes_view
                    .update(cx, |state, cx| state.set_text(&localized.markdown, cx));
                self.updater_ui.rendered_notes_key = Some(key);
            }
        }
        if let Some(notes) = self.updater_ui.machine.pending_post_update_notes.as_ref() {
            let key = format!("{}:{}", self.locale.key(), notes.version);
            if self.updater_ui.rendered_post_notes_key.as_deref() != Some(key.as_str()) {
                let localized = notes.localized_for(self.locale);
                self.updater_ui
                    .post_update_notes_view
                    .update(cx, |state, cx| state.set_text(&localized.markdown, cx));
                self.updater_ui.rendered_post_notes_key = Some(key);
            }
        }
    }

    fn apply_updater_effects(&mut self, effects: Vec<UpdateEffect>, cx: &mut Context<Self>) {
        for effect in effects {
            match effect {
                UpdateEffect::FetchManifest {
                    check_id,
                    channel,
                    trigger: _,
                } => {
                    let config = self.updater_ui.runtime_config.clone();
                    let weak = self.self_weak.clone();
                    cx.spawn(async move |_, cx| {
                        let (tx, rx) = smol::channel::bounded(1);
                        std::thread::Builder::new()
                            .name("nibi-update-check".to_owned())
                            .spawn(move || {
                                let transport = CurlTransport;
                                let result = fetch_update_manifest(&transport, &config, channel);
                                let _ = tx.send_blocking(result);
                            })
                            .ok();
                        let Ok(result) = rx.recv().await else {
                            return;
                        };
                        cx.update(|cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |app, cx| {
                                    let next = app.updater_ui.machine.on_manifest_result(
                                        check_id,
                                        result,
                                        now_unix_ms(),
                                    );
                                    app.apply_updater_effects(next, cx);
                                    app.reschedule_updater_poll(cx);
                                });
                            }
                        });
                    })
                    .detach();
                }
                UpdateEffect::StartDownload {
                    download_id,
                    target,
                } => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.updater_ui.active_download_cancel = Some((download_id, cancel.clone()));
                    let config_dir = crate::paths::ShellPaths::resolve()
                        .map(|p| p.config_dir().to_path_buf())
                        .unwrap_or_else(std::env::temp_dir);
                    let weak = self.self_weak.clone();
                    let (prog_tx, prog_rx) = smol::channel::unbounded();
                    let (done_tx, done_rx) = smol::channel::bounded(1);
                    let version = target.version.clone();
                    let file = target.file.clone();

                    std::thread::Builder::new()
                        .name("nibi-update-download".to_owned())
                        .spawn(move || {
                            let res = download_and_verify_update_package(
                                &config_dir,
                                &version,
                                &file,
                                &cancel,
                                |sample| {
                                    let _ = prog_tx.send_blocking(sample);
                                },
                            );
                            drop(prog_tx);
                            let _ = done_tx.send_blocking(res);
                        })
                        .ok();

                    let weak_progress = weak.clone();
                    cx.spawn(async move |_, cx| {
                        let mut last_menu_key: Option<(u8, bool)> = None;
                        while let Ok(sample) = prog_rx.recv().await {
                            let menu_key = (sample.percent, sample.verifying);
                            let menu_changed = last_menu_key != Some(menu_key);
                            last_menu_key = Some(menu_key);
                            cx.update(|cx| {
                                if let Some(entity) = weak_progress.upgrade() {
                                    entity.update(cx, |app, cx| {
                                        app.updater_ui
                                            .machine
                                            .on_download_progress(download_id, sample);
                                        if menu_changed {
                                            app.refresh_application_menus(cx);
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        }
                    })
                    .detach();

                    cx.spawn(async move |_, cx| {
                        let Ok(result) = done_rx.recv().await else {
                            return;
                        };
                        cx.update(|cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |app, cx| {
                                    if app
                                        .updater_ui
                                        .active_download_cancel
                                        .as_ref()
                                        .is_some_and(|(id, _)| *id == download_id)
                                    {
                                        app.updater_ui.active_download_cancel = None;
                                    }
                                    let next = app
                                        .updater_ui
                                        .machine
                                        .on_download_finished(download_id, result);
                                    app.apply_updater_effects(next, cx);
                                    app.reschedule_updater_poll(cx);
                                });
                            }
                        });
                    })
                    .detach();
                }
                UpdateEffect::CancelActiveDownload { download_id } => {
                    if let Some((active_id, cancel)) = self.updater_ui.active_download_cancel.take()
                    {
                        if active_id == download_id {
                            cancel.store(true, Ordering::Relaxed);
                        } else {
                            self.updater_ui.active_download_cancel = Some((active_id, cancel));
                        }
                    }
                }
                UpdateEffect::PersistSkippedVersion { channel, version } => {
                    match settings::update_skipped_update_version(channel, version.as_deref()) {
                        Ok(()) => match version {
                            Some(ver) => {
                                self.settings
                                    .skipped_electron_update_versions
                                    .insert(channel, ver);
                            }
                            None => {
                                self.settings
                                    .skipped_electron_update_versions
                                    .remove(&channel);
                            }
                        },
                        Err(error) => {
                            crate::logging::warn(
                                "auto-update",
                                &format!("持久化跳过版本失败：{error}"),
                            );
                        }
                    }
                }
                UpdateEffect::PersistPendingReleaseNotes(notes) => {
                    match settings::update_pending_post_update_release_notes(Some(&notes)) {
                        Ok(()) => {
                            self.settings.pending_post_update_release_notes = Some(notes);
                        }
                        Err(error) => {
                            crate::logging::warn(
                                "auto-update",
                                &format!("持久化安装后更新说明失败：{error}"),
                            );
                        }
                    }
                }
                UpdateEffect::ClearPendingReleaseNotes => {
                    match settings::update_pending_post_update_release_notes(None) {
                        Ok(()) => {
                            self.settings.pending_post_update_release_notes = None;
                        }
                        Err(error) => {
                            crate::logging::warn(
                                "auto-update",
                                &format!("清除安装后更新说明失败：{error}"),
                            );
                        }
                    }
                }
                UpdateEffect::ManualCheckCompleted(result) => match result {
                    ManualCheckResult::UpToDate { current_version } => {
                        self.status_notice = Some(i18n_format(
                            self.locale,
                            "update.notice.up_to_date",
                            &[("version", current_version.as_str())],
                        ));
                    }
                    ManualCheckResult::DevSkipped => {
                        let ver = self.updater_ui.runtime_config.current_version.clone();
                        self.status_notice = Some(i18n_format(
                            self.locale,
                            "update.notice.dev_skipped",
                            &[("version", ver.as_str())],
                        ));
                    }
                    ManualCheckResult::Available { .. } | ManualCheckResult::Ready { .. } => {
                        self.status_notice = None;
                        self.open_update_dialog(cx);
                    }
                    ManualCheckResult::AlreadyChecking => {
                        self.status_notice = Some(
                            crate::i18n::t(self.locale, "update.notice.already_checking")
                                .to_owned(),
                        );
                    }
                    ManualCheckResult::AlreadyDownloading { percent, .. } => {
                        let pct = percent.to_string();
                        self.status_notice = Some(i18n_format(
                            self.locale,
                            "update.notice.already_downloading",
                            &[("progress", pct.as_str())],
                        ));
                        self.open_update_dialog(cx);
                    }
                    ManualCheckResult::Error(error) => {
                        self.status_notice = Some(i18n_format(
                            self.locale,
                            "update.notice.check_failed",
                            &[("error", error.as_str())],
                        ));
                    }
                },
                UpdateEffect::ExecuteInstallHandoff(ready) => {
                    let dev_relaunch = self.updater_ui.runtime_config.is_dev_relaunch_mode();
                    let linux_kind = self.updater_ui.runtime_config.linux_package_kind;
                    match plan_install_handoff(
                        ready.local_path.as_deref(),
                        dev_relaunch,
                        linux_kind,
                    ) {
                        Err(error) => {
                            let recover = self
                                .updater_ui
                                .machine
                                .on_install_handoff_failed(error.clone(), false);
                            self.updater_ui.action_error = Some(error);
                            self.apply_updater_effects(recover, cx);
                        }
                        Ok(InstallHandoffPlan::RevealManual(path)) => {
                            // 非自动退出安装形态：不关闭内核与会话，仅在文件管理器定位安装包。
                            let _ = crate::platform::reveal_in_file_manager(&path);
                            self.updater_ui.machine.install_state =
                                crate::updater::InstallHandoffState::Idle;
                            self.updater_ui.dialog_open = false;
                            let path_str = path.display().to_string();
                            self.status_notice = Some(i18n_format(
                                self.locale,
                                "update.notice.revealed_manual",
                                &[("path", path_str.as_str())],
                            ));
                        }
                        Ok(InstallHandoffPlan::LaunchAndExit) => {
                            // 统一退出屏障：先关闭全部后台服务与 nibi-rs 内核，再交接给安装器并退出。
                            self.shutdown_for_quit();
                            self.updater_ui.machine.mark_installing();
                            match execute_install_handoff(
                                ready.local_path.as_deref(),
                                dev_relaunch,
                                linux_kind,
                            ) {
                                Ok(InstallHandoffOutcome::ExitToComplete) => {
                                    self.explicit_quit = true;
                                    self.worktree_quit_allow = true;
                                    cx.quit();
                                }
                                Ok(InstallHandoffOutcome::ManualActionRequired(message)) => {
                                    crate::logging::warn("update-install", &message);
                                    let _ = relaunch_current_executable();
                                    self.explicit_quit = true;
                                    self.worktree_quit_allow = true;
                                    cx.quit();
                                }
                                Err(error) => {
                                    crate::logging::error(
                                        "update-install",
                                        &format!("更新安装交接失败（退出准备已执行）：{error}"),
                                    );
                                    let recover = self
                                        .updater_ui
                                        .machine
                                        .on_install_handoff_failed(error, true);
                                    self.apply_updater_effects(recover, cx);
                                }
                            }
                        }
                    }
                }
                UpdateEffect::RecoverRelaunch => {
                    let _ = relaunch_current_executable();
                    self.explicit_quit = true;
                    self.worktree_quit_allow = true;
                    cx.quit();
                }
            }
        }

        self.sync_updater_markdown_views(cx);
        self.refresh_application_menus(cx);
        cx.notify();
    }
}
