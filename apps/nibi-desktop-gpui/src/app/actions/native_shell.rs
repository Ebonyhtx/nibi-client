//! 原生壳窗口级动作（W2-01）：托盘/关闭策略、应用菜单、快捷键录制与执行、
//! 窗口尺寸/缩放持久化、keep awake、任务通知、关于/检查更新入口。

use crate::about::AboutInfo;
use crate::app::*;
use crate::i18n::{format as i18n_format, t};
use crate::native_shell::{
    self, ShellPlatform, TaskbarBadge, Tray, TrayCommand, TrayEvent, WindowCloseAction,
};
use crate::settings::{self, WindowSizeSettings};
use crate::shortcuts::{
    self as shortcuts, ShortcutCommand, ShortcutConflict, ShortcutKeyInput, ShortcutRecordMode,
    ShortcutRecordResult, ShortcutScope,
};
use crate::task_notifications::{
    self, NotificationPreferences, SessionPhaseSnapshot, TaskNotification,
    collect_terminal_notifications, play_notification_sound, resolve_dispatch,
};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::{KeyBinding, KeyBindingContextPredicate, SystemNotification};

impl NibiDesktopApp {
    pub(in crate::app) fn initialize_native_shell(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.set_window_title("NIBI");
        match Tray::create(self.locale) {
            Some(tray) => {
                let receiver = tray.receiver();
                self.tray = Some(tray);
                self.spawn_tray_listener(receiver, cx);
            }
            None => {
                if crate::native_shell::current_platform() == ShellPlatform::Windows {
                    crate::logging::warn("native-shell", "系统托盘创建失败，关闭窗口将直接退出");
                }
            }
        }
        self.taskbar_badge = TaskbarBadge::new();
        self.register_notification_response_handler(cx);
        self.register_global_action_handlers(cx);
        self.rebuild_shortcut_keymap(cx);
        self.refresh_application_menus(cx);
        self.reconcile_keep_awake(cx);
    }

    pub(in crate::app) fn shutdown_native_shell(&mut self) {
        self.window_size_persist_generation = self.window_size_persist_generation.wrapping_add(1);
        self.window_closing = true;
        self.tray.take();
        self.taskbar_badge.take();
        self.keep_awake_guard = None;
        self.keep_awake_pending = false;
        self.shortcut_recording = None;
    }

    fn spawn_tray_listener(
        &mut self,
        receiver: smol::channel::Receiver<TrayEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.handle_tray_event(event, cx));
            }
        })
        .detach();
    }

    fn handle_tray_event(&mut self, event: TrayEvent, cx: &mut Context<Self>) {
        match event {
            TrayEvent::Activate => self.show_main_window(cx),
            TrayEvent::Command(command) => match command {
                TrayCommand::Open => self.show_main_window(cx),
                TrayCommand::NewTask => {
                    self.show_main_window(cx);
                    self.start_new_session(cx);
                }
                TrayCommand::OpenWorkspace => {
                    self.show_main_window(cx);
                    self.pick_workspace_directory(cx);
                }
                TrayCommand::CheckForUpdates => {
                    self.show_main_window(cx);
                    self.check_for_updates(cx);
                }
                TrayCommand::ShowAbout => {
                    self.show_main_window(cx);
                    self.open_about(cx);
                }
                TrayCommand::ExportLogs => {
                    self.show_main_window(cx);
                    self.export_logs(cx);
                }
                TrayCommand::Quit => self.quit_application(cx),
            },
        }
    }

    pub(in crate::app) fn show_main_window(&mut self, cx: &mut Context<Self>) {
        self.hidden_to_tray = false;
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, _| {
            native_shell::show_window(window);
        });
        cx.activate(true);
        self.handle_window_state_changed(true, true, cx);
        cx.notify();
    }

    /// 将多工作区/多窗口 max-dedup 未读角标推送给 OS 任务栏/Dock 角标设置器。
    pub(in crate::app) fn push_global_unread_badge(&mut self, cx: &mut Context<Self>) {
        let count = if self.settings.task_notification_enabled {
            self.workspace_tabs.projection().global_unread_badge
        } else {
            0
        };
        let handle = self.window_handle;
        if let Some(badge) = self.taskbar_badge.as_mut() {
            let _ = handle.update(cx, |_, window, _| {
                badge.set_unread(window, count);
            });
        }
    }

    pub(in crate::app) fn quit_application(&mut self, cx: &mut Context<Self>) {
        if !self.worktree_quit_allow {
            let barrier = self.workspace_tabs.projection().quit_barrier;
            if let crate::workspace_tabs::QuitBarrier::Blocked {
                worktree_creating_count,
                remote_cleanup_pending,
                blocking_workspaces,
            } = barrier
            {
                let workspaces = blocking_workspaces.join(", ");
                self.status_notice = Some(i18n_format(
                    self.locale,
                    "tabs.quit_blocked",
                    &[
                        ("worktrees", &worktree_creating_count.to_string()),
                        ("remote", &remote_cleanup_pending.to_string()),
                        ("workspaces", &workspaces),
                    ],
                ));
                if worktree_creating_count > 0 {
                    self.worktree_quit_confirm = true;
                }
                self.show_main_window(cx);
                cx.notify();
                return;
            }
        }
        self.explicit_quit = true;
        self.worktree_quit_allow = true;
        self.worktree_quit_confirm = false;
        self.window_closing = true;
        self.window_size_persist_generation = self.window_size_persist_generation.wrapping_add(1);
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, _| {
            window.remove_window();
        });
        self.shutdown_native_shell();
        cx.quit();
    }

    pub(in crate::app) fn with_main_window<F>(&self, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(&mut NibiDesktopApp, &mut Window, &mut Context<NibiDesktopApp>) + 'static,
    {
        let weak = self.self_weak.clone();
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, cx| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |app, cx| f(app, window, cx));
            }
        });
    }

    // ── 窗口尺寸持久化与缩放 ───────────────────────────────────────────────────

    pub(in crate::app) fn handle_window_bounds_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.window_closing || self.hidden_to_tray {
            return;
        }
        let snapshot = crate::window_state::persistable_window_size(window.window_bounds());
        if self.settings.desktop_window_size.as_ref() == Some(&snapshot) {
            return;
        }
        if snapshot.maximized != self.last_window_maximized {
            self.persist_window_size(snapshot, cx);
            return;
        }
        self.window_size_persist_generation = self.window_size_persist_generation.wrapping_add(1);
        let generation = self.window_size_persist_generation;
        let delayed = snapshot.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(
                    crate::window_state::WINDOW_SIZE_PERSIST_DEBOUNCE_MS,
                ))
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.window_size_persist_generation == generation
                    && !app.window_closing
                    && !app.hidden_to_tray
                {
                    app.persist_window_size(delayed, cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn persist_window_size(
        &mut self,
        size: WindowSizeSettings,
        cx: &mut Context<Self>,
    ) {
        self.window_size_persist_generation = self.window_size_persist_generation.wrapping_add(1);
        let value = json!({
            "width": size.width,
            "height": size.height,
            "maximized": size.maximized,
        });
        match settings::update_field("desktopWindowSize", Some(value)) {
            Ok(()) => {
                self.last_window_maximized = size.maximized;
                self.settings.desktop_window_size = Some(size);
            }
            Err(error) => {
                crate::logging::warn("window-state", &format!("保存窗口尺寸失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn set_zoom_level(&mut self, level: i32, cx: &mut Context<Self>) {
        let level = crate::window_state::clamp_zoom_level(level);
        if level == self.zoom_level {
            return;
        }
        self.zoom_level = level;
        match settings::update_field("desktopZoomLevel", Some(json!(level))) {
            Ok(()) => self.settings.desktop_zoom_level = Some(level),
            Err(error) => {
                crate::logging::warn("window-state", &format!("保存缩放级别失败：{error}"));
            }
        }
        self.refresh_application_menus(cx);
        cx.notify();
    }

    pub(in crate::app) fn zoom_in(&mut self, cx: &mut Context<Self>) {
        let next = crate::window_state::next_zoom_level(self.zoom_level, 1);
        self.set_zoom_level(next, cx);
    }

    pub(in crate::app) fn zoom_out(&mut self, cx: &mut Context<Self>) {
        let next = crate::window_state::next_zoom_level(self.zoom_level, -1);
        self.set_zoom_level(next, cx);
    }

    pub(in crate::app) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom_level(0, cx);
    }

    // ── 壳偏好开关 ─────────────────────────────────────────────────────────────

    pub(in crate::app) fn toggle_close_to_tray(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.close_to_tray_on_windows;
        match settings::update_field("closeToTrayOnWindows", Some(json!(next))) {
            Ok(()) => {
                self.settings.close_to_tray_on_windows = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_settings_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_keep_awake(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.keep_awake_while_running;
        match settings::update_field("keepAwakeWhileRunning", Some(json!(next))) {
            Ok(()) => {
                self.settings.keep_awake_while_running = next;
                self.status_notice = None;
                self.reconcile_keep_awake(cx);
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_settings_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_task_notifications(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.task_notification_enabled;
        match settings::update_field("taskNotificationEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.task_notification_enabled = next;
                if !next {
                    self.task_notification_deduper.clear();
                    self.pending_interaction_tracker.reset();
                }
                self.push_global_unread_badge(cx);
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_settings_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_notification_sound(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.task_notification_sound_enabled;
        match settings::update_field("taskNotificationSoundEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.task_notification_sound_enabled = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_settings_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn reconcile_keep_awake(&mut self, cx: &mut Context<Self>) {
        let desired =
            self.settings.keep_awake_while_running && !self.window_closing && !self.explicit_quit;
        if !desired {
            self.keep_awake_guard = None;
            return;
        }
        if self.keep_awake_guard.is_some() || self.keep_awake_pending {
            return;
        }
        self.keep_awake_pending = true;
        let task = cx.prevent_idle_sleep("NIBI keep awake while running");
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.keep_awake_pending = false;
                let still_desired = app.settings.keep_awake_while_running
                    && !app.window_closing
                    && !app.explicit_quit;
                if still_desired {
                    match result {
                        Ok(guard) => app.keep_awake_guard = Some(guard),
                        Err(error) => {
                            crate::logging::warn(
                                "native-shell",
                                &format!("保持唤醒不可用：{error}"),
                            );
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ── 应用菜单 ───────────────────────────────────────────────────────────────

    pub(in crate::app) fn refresh_application_menus(&mut self, cx: &mut Context<Self>) {
        let locale = self.locale;
        let zoom_level = self.zoom_level;
        let production = crate::native_shell::is_production_flavor()
            || self.updater_ui.runtime_config.dev_enabled;
        let (update_label, update_enabled) = self.updater_ui.machine.menu_item_state(locale);
        let update_item = Some((update_label.as_str(), update_enabled));
        let native_menus =
            crate::app::menus::build_application_menus(locale, zoom_level, production, update_item);
        let owned_menus: Vec<gpui_kit::OwnedMenu> =
            crate::app::menus::build_application_menus(locale, zoom_level, production, update_item)
                .into_iter()
                .map(gpui_kit::Menu::owned)
                .collect();
        gpui_kit::App::set_menus(cx, native_menus);
        gpui_kit::component::GlobalState::global_mut(cx).set_app_menus(owned_menus);
        let menu_bar = self.app_menu_bar.clone();
        menu_bar.update(cx, |bar: &mut AppMenuBar, cx| bar.reload(cx));
        cx.notify();
    }

    // ── 快捷键 keymap / 全局 action / 录制 ─────────────────────────────────────

    pub(in crate::app) fn rebuild_shortcut_keymap(&mut self, cx: &mut Context<Self>) {
        let preserved: Vec<KeyBinding> = cx
            .key_bindings()
            .borrow()
            .bindings()
            .filter(|binding| !shortcuts::is_shell_action(binding.action()))
            .cloned()
            .collect();
        let mut bindings = Vec::new();
        if self.shortcut_recording.is_none() {
            let effective = shortcuts::resolve_effective_bindings(&self.settings.shortcut_bindings);
            let platform = shortcuts::current_platform();
            for command in ShortcutCommand::ALL {
                if command.scope() == ShortcutScope::Composer {
                    continue;
                }
                let Some(entries) = effective.get(&command) else {
                    continue;
                };
                for binding in entries {
                    let Some(keystroke) = shortcuts::to_gpui_keystroke(binding, platform) else {
                        crate::logging::warn(
                            "shortcuts",
                            &format!("跳过无法转换的快捷键：{}={binding}", command.id()),
                        );
                        continue;
                    };
                    let predicate = if shortcuts::is_shift_only_printable_binding(binding) {
                        KeyBindingContextPredicate::parse("!Input")
                            .ok()
                            .map(std::rc::Rc::new)
                    } else {
                        None
                    };
                    match KeyBinding::load(
                        &keystroke,
                        shortcuts::action_for(command),
                        predicate,
                        false,
                        None,
                        cx,
                    ) {
                        Ok(binding) => bindings.push(binding),
                        Err(error) => crate::logging::warn(
                            "shortcuts",
                            &format!("注册快捷键失败：{}={keystroke} ({error:?})", command.id()),
                        ),
                    }
                }
            }
        }
        gpui_kit::App::clear_key_bindings(cx);
        gpui_kit::App::bind_keys(cx, preserved.into_iter().chain(bindings));
        self.refresh_application_menus(cx);
    }

    fn register_notification_response_handler(&mut self, cx: &mut Context<Self>) {
        let weak = self.self_weak.clone();
        gpui_kit::App::on_system_notification_response(cx, move |response, cx| {
            let tag = response.tag.to_string();
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |app, cx| {
                    app.handle_system_notification_response(&tag, cx);
                });
            }
        });
    }

    fn register_global_action_handlers(&mut self, cx: &mut Context<Self>) {
        macro_rules! reg_shortcut {
            ($action:ty, $command:expr) => {{
                let weak = self.self_weak.clone();
                gpui_kit::App::on_action(cx, move |_action: &$action, cx: &mut gpui_kit::App| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |app, cx| {
                            app.handle_shortcut_command($command, cx);
                        });
                    }
                });
            }};
        }
        macro_rules! reg_shell {
            ($action:ty, $method:ident) => {{
                let weak = self.self_weak.clone();
                gpui_kit::App::on_action(cx, move |_action: &$action, cx: &mut gpui_kit::App| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |app, cx| {
                            app.$method(cx);
                        });
                    }
                });
            }};
        }
        use crate::shortcuts::shell_actions as shell;
        use crate::shortcuts::shortcut_actions as sa;
        reg_shortcut!(sa::OpenCommandCenter, ShortcutCommand::OpenCommandCenter);
        reg_shortcut!(sa::OpenSettings, ShortcutCommand::OpenSettings);
        reg_shortcut!(sa::FindInTask, ShortcutCommand::FindInTask);
        reg_shortcut!(sa::ToggleSidebar, ShortcutCommand::ToggleSidebar);
        reg_shortcut!(sa::SwitchTheme, ShortcutCommand::SwitchTheme);
        reg_shortcut!(sa::ToggleTerminal, ShortcutCommand::ToggleTerminal);
        reg_shortcut!(sa::ToggleSidePane, ShortcutCommand::ToggleSidePane);
        reg_shortcut!(
            sa::ToggleSidePaneFullView,
            ShortcutCommand::ToggleSidePaneFullView
        );
        reg_shortcut!(
            sa::PreviousConversation,
            ShortcutCommand::PreviousConversation
        );
        reg_shortcut!(sa::NextConversation, ShortcutCommand::NextConversation);
        reg_shortcut!(sa::NavigateBack, ShortcutCommand::NavigateBack);
        reg_shortcut!(sa::NavigateForward, ShortcutCommand::NavigateForward);
        reg_shortcut!(sa::OpenModelMenu, ShortcutCommand::OpenModelMenu);
        reg_shortcut!(sa::CycleSessionMode, ShortcutCommand::CycleSessionMode);
        reg_shortcut!(sa::CycleThoughtLevel, ShortcutCommand::CycleThoughtLevel);
        reg_shortcut!(sa::NewTask, ShortcutCommand::NewTask);
        reg_shortcut!(sa::OpenWorkspace, ShortcutCommand::OpenWorkspace);
        reg_shortcut!(sa::CloseActiveContext, ShortcutCommand::CloseActiveContext);
        reg_shortcut!(sa::ZoomIn, ShortcutCommand::ZoomIn);
        reg_shortcut!(sa::ZoomOut, ShortcutCommand::ZoomOut);
        reg_shortcut!(sa::ResetZoom, ShortcutCommand::ResetZoom);
        reg_shortcut!(sa::ComposerSend, ShortcutCommand::ComposerSend);
        reg_shortcut!(
            sa::ComposerInsertNewline,
            ShortcutCommand::ComposerInsertNewline
        );
        reg_shortcut!(
            sa::ToggleInterfaceMode,
            ShortcutCommand::ToggleInterfaceMode
        );
        reg_shortcut!(sa::OpenOnboarding, ShortcutCommand::OpenOnboarding);
        reg_shell!(shell::ShowAbout, open_about);
        reg_shell!(shell::CheckForUpdates, check_for_updates);
        reg_shell!(shell::ShowPreinstalledTools, open_preinstalled_tools);
        reg_shell!(shell::ShowModelTrajectory, open_model_trajectory);
        reg_shell!(shell::ShowResourceManager, open_resource_manager);
        reg_shell!(shell::ShowFeedbackCenter, open_feedback_center);
        reg_shell!(shell::ExportLogs, export_logs);
        reg_shell!(shell::ToggleFullScreen, toggle_fullscreen_action);
        reg_shell!(shell::MinimizeWindow, minimize_window_action);
        reg_shell!(shell::QuitNibi, quit_application);
    }

    pub(in crate::app) fn handle_shortcut_command(
        &mut self,
        command: ShortcutCommand,
        cx: &mut Context<Self>,
    ) {
        // 原因：仅在 CloseActiveContext 拦截时，OpenSettings/NewTask/ToggleTerminal 等全局快捷键仍可穿透强制升级门禁。
        // 修复：强制升级激活期间仅放行缩放快捷键（无障碍可读性），屏蔽其余全部命令。
        if self.updater_ui.force_update.is_some()
            && !matches!(
                command,
                ShortcutCommand::ZoomIn | ShortcutCommand::ZoomOut | ShortcutCommand::ResetZoom
            )
        {
            return;
        }
        match command {
            ShortcutCommand::OpenCommandCenter => {
                self.native_shell_notice("shortcuts.unavailable", cx);
            }
            ShortcutCommand::OpenSettings => {
                self.with_main_window(cx, |app, window, cx| {
                    app.toggle_settings_menu(window, cx);
                });
            }
            ShortcutCommand::FindInTask => {
                self.with_main_window(cx, |app, window, cx| {
                    let focus = app.session_search.read(cx).focus_handle(cx);
                    focus.focus(window, cx);
                    cx.notify();
                });
            }
            ShortcutCommand::ToggleSidebar => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                cx.notify();
            }
            ShortcutCommand::SwitchTheme => self.cycle_theme_preference(cx),
            ShortcutCommand::ToggleTerminal => {
                self.with_main_window(cx, |app, window, cx| {
                    app.toggle_terminal_panel(window, cx);
                });
            }
            ShortcutCommand::ToggleSidePane => {
                self.with_main_window(cx, |app, window, cx| {
                    app.toggle_side_terminal(window, cx);
                });
            }
            ShortcutCommand::ToggleSidePaneFullView => {
                self.native_shell_notice("shortcuts.unavailable", cx);
            }
            ShortcutCommand::PreviousConversation => self.cycle_conversation(-1, cx),
            ShortcutCommand::NextConversation => self.cycle_conversation(1, cx),
            ShortcutCommand::NavigateBack | ShortcutCommand::NavigateForward => {
                self.native_shell_notice("shortcuts.unavailable", cx);
            }
            ShortcutCommand::OpenModelMenu => {
                self.model_menu_open = !self.model_menu_open;
                cx.notify();
            }
            ShortcutCommand::CycleSessionMode => {
                let current = self.conversation_state.collaboration_mode();
                let index = COLLABORATION_MODES
                    .iter()
                    .position(|(mode, _)| *mode == current)
                    .unwrap_or(0);
                let next = COLLABORATION_MODES[(index + 1) % COLLABORATION_MODES.len()].0;
                self.set_collaboration_mode(next, cx);
            }
            ShortcutCommand::CycleThoughtLevel => {
                let levels = self.conversation_state.thought_levels();
                if levels.is_empty() {
                    self.native_shell_notice("shortcuts.unavailable", cx);
                } else {
                    let current = self.conversation_state.thought();
                    let index = levels
                        .iter()
                        .position(|level| level == current)
                        .unwrap_or(levels.len().saturating_sub(1));
                    let next = levels[(index + 1) % levels.len()].clone();
                    self.set_thought_level(&next, cx);
                }
            }
            ShortcutCommand::NewTask => self.start_new_session(cx),
            ShortcutCommand::OpenWorkspace => self.pick_workspace_directory(cx),
            ShortcutCommand::CloseActiveContext => {
                if self.updater_ui.post_update_notes_open {
                    self.updater_ui.post_update_notes_open = false;
                    cx.notify();
                } else if self.updater_ui.dialog_open {
                    self.close_update_dialog(cx);
                } else if self.updater_ui.is_hover_notes_visible() {
                    self.close_update_hover_notes(cx);
                } else if self.about_open {
                    self.about_open = false;
                    cx.notify();
                } else if self.settings_menu_open {
                    self.settings_menu_open = false;
                    cx.notify();
                } else if self.terminal_side_open {
                    self.close_side_terminal(cx);
                } else if self.terminal_panel_open {
                    self.close_terminal_panel(cx);
                }
            }
            ShortcutCommand::ZoomIn => self.zoom_in(cx),
            ShortcutCommand::ZoomOut => self.zoom_out(cx),
            ShortcutCommand::ResetZoom => self.reset_zoom(cx),
            ShortcutCommand::ComposerSend | ShortcutCommand::ComposerInsertNewline => {}
            ShortcutCommand::ToggleInterfaceMode => {
                self.native_shell_notice("shortcuts.unavailable", cx);
            }
            ShortcutCommand::OpenOnboarding => {
                self.toggle_onboarding_from_shortcut(cx);
            }
        }
    }

    fn native_shell_notice(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.status_notice = Some(t(self.locale, key).to_owned());
        cx.notify();
    }

    fn cycle_conversation(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible: Vec<String> = self
            .sessions
            .iter()
            .filter(|session| {
                !self.task_index.is_archived(&session.id) && self.session_filter.matches(session)
            })
            .map(|session| session.id.clone())
            .collect();
        if visible.is_empty() {
            self.native_shell_notice("shortcuts.no_sessions", cx);
            return;
        }
        let current_index = self
            .selected_session
            .as_ref()
            .and_then(|selected| visible.iter().position(|id| id == selected));
        let next_index = match current_index {
            Some(index) => (index as isize + delta).rem_euclid(visible.len() as isize) as usize,
            None => {
                if delta < 0 {
                    visible.len() - 1
                } else {
                    0
                }
            }
        };
        self.activate_session(visible[next_index].clone(), cx);
    }

    pub(in crate::app) fn begin_shortcut_recording(
        &mut self,
        command: ShortcutCommand,
        mode: ShortcutRecordMode,
        cx: &mut Context<Self>,
    ) {
        self.shortcut_recording = Some(ShortcutRecording {
            command,
            mode,
            preview: None,
            error: None,
            conflict_binding: None,
            conflict_owner: None,
        });
        self.rebuild_shortcut_keymap(cx);
        cx.notify();
    }

    pub(in crate::app) fn cancel_shortcut_recording(&mut self, cx: &mut Context<Self>) {
        if self.shortcut_recording.take().is_some() {
            self.rebuild_shortcut_keymap(cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn handle_shortcut_recording_key(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(recording) = self.shortcut_recording.clone() else {
            return;
        };
        let keystroke = &event.keystroke;
        match classify_shortcut_recording_key(&keystroke.key) {
            ShortcutRecordingKeyIntent::Cancel => {
                self.shortcut_recording = None;
                self.rebuild_shortcut_keymap(cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            ShortcutRecordingKeyIntent::RestoreDefault => {
                let command = recording.command;
                self.shortcut_recording = None;
                self.restore_shortcut_default(command, cx);
                cx.stop_propagation();
                return;
            }
            ShortcutRecordingKeyIntent::WaitModifier => {
                // 原因：纯修饰键按下时不得误录绑定或显示非法键错误；保持录制等待主键，并清理残留旧提示。
                if recording.preview.is_some()
                    || recording.error.is_some()
                    || recording.conflict_binding.is_some()
                {
                    self.shortcut_recording = Some(ShortcutRecording {
                        preview: None,
                        error: None,
                        conflict_binding: None,
                        conflict_owner: None,
                        ..recording
                    });
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
            ShortcutRecordingKeyIntent::Record => {}
        }
        let platform = shortcuts::current_platform();
        let input = ShortcutKeyInput::from_gpui(keystroke, event.is_held);
        match shortcuts::record_shortcut_binding(&input, platform) {
            ShortcutRecordResult::Pending => {
                if recording.preview.is_some()
                    || recording.error.is_some()
                    || recording.conflict_binding.is_some()
                {
                    self.shortcut_recording = Some(ShortcutRecording {
                        preview: None,
                        error: None,
                        conflict_binding: None,
                        conflict_owner: None,
                        ..recording
                    });
                    cx.notify();
                }
            }
            ShortcutRecordResult::InvalidNoModifier => {
                self.shortcut_recording = Some(ShortcutRecording {
                    preview: None,
                    error: Some(
                        t(self.locale, "settings.shortcuts.invalid_no_modifier").to_owned(),
                    ),
                    conflict_binding: None,
                    conflict_owner: None,
                    ..recording
                });
                cx.notify();
            }
            ShortcutRecordResult::InvalidKey => {
                self.shortcut_recording = Some(ShortcutRecording {
                    preview: None,
                    error: Some(t(self.locale, "settings.shortcuts.invalid_key").to_owned()),
                    conflict_binding: None,
                    conflict_owner: None,
                    ..recording
                });
                cx.notify();
            }
            ShortcutRecordResult::Binding(binding) => {
                let effective =
                    shortcuts::resolve_effective_bindings(&self.settings.shortcut_bindings);
                let command_bindings = effective
                    .get(&recording.command)
                    .cloned()
                    .unwrap_or_default();
                let duplicate = command_bindings
                    .iter()
                    .enumerate()
                    .any(|(index, existing)| {
                        let is_target = matches!(
                            recording.mode,
                            ShortcutRecordMode::Replace {
                                index: Some(target)
                            } if target == index
                        );
                        !is_target
                            && shortcuts::is_same_physical_binding(existing, &binding, platform)
                    });
                let preview = Some(shortcuts::format_binding_label(&binding, platform));
                if duplicate {
                    self.shortcut_recording = Some(ShortcutRecording {
                        preview,
                        error: Some(
                            t(self.locale, "settings.shortcuts.duplicate_binding").to_owned(),
                        ),
                        conflict_binding: None,
                        conflict_owner: None,
                        ..recording
                    });
                    cx.notify();
                } else {
                    match shortcuts::check_shortcut_binding_conflict(
                        recording.command,
                        &binding,
                        &self.settings.shortcut_bindings,
                        platform,
                    ) {
                        Some(ShortcutConflict::Reserved { .. }) => {
                            self.shortcut_recording = Some(ShortcutRecording {
                                preview,
                                error: Some(
                                    t(self.locale, "settings.shortcuts.conflict_reserved")
                                        .to_owned(),
                                ),
                                conflict_binding: None,
                                conflict_owner: None,
                                ..recording
                            });
                            cx.notify();
                        }
                        Some(ShortcutConflict::Occupied { owner, .. }) => {
                            self.shortcut_recording = Some(ShortcutRecording {
                                preview,
                                error: None,
                                conflict_binding: Some(binding),
                                conflict_owner: Some(owner),
                                ..recording
                            });
                            cx.notify();
                        }
                        None => {
                            let next = match recording.mode {
                                ShortcutRecordMode::Replace { index: Some(index) } => {
                                    shortcuts::build_overrides_with_binding_at(
                                        &self.settings.shortcut_bindings,
                                        recording.command,
                                        index,
                                        &binding,
                                    )
                                }
                                ShortcutRecordMode::Replace { index: None }
                                | ShortcutRecordMode::Add => {
                                    shortcuts::build_overrides_after_append(
                                        &self.settings.shortcut_bindings,
                                        recording.command,
                                        &binding,
                                    )
                                }
                            };
                            self.shortcut_recording = None;
                            self.apply_shortcut_overrides(next, cx);
                        }
                    }
                }
            }
        }
        cx.stop_propagation();
    }

    pub(in crate::app) fn confirm_shortcut_steal(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.shortcut_recording.clone() else {
            return;
        };
        let (Some(binding), Some(_owner)) =
            (recording.conflict_binding.clone(), recording.conflict_owner)
        else {
            return;
        };
        let next = shortcuts::build_overrides_after_steal(
            &self.settings.shortcut_bindings,
            recording.command,
            &binding,
            Some(recording.mode),
            shortcuts::current_platform(),
        );
        self.shortcut_recording = None;
        self.apply_shortcut_overrides(next, cx);
    }

    fn apply_shortcut_overrides(
        &mut self,
        next: BTreeMap<String, Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        match settings::update_field("shortcutBindings", Some(json!(next))) {
            Ok(()) => {
                self.settings.shortcut_bindings = next;
                self.shortcut_recording = None;
                self.status_notice = None;
                self.rebuild_shortcut_keymap(cx);
            }
            Err(error) => {
                crate::logging::warn("shortcuts", &format!("保存快捷键失败：{error}"));
                self.status_notice = Some(format!(
                    "{} ({error})",
                    t(self.locale, "settings.shortcuts.save_failed")
                ));
                if self.shortcut_recording.is_some() {
                    self.shortcut_recording = None;
                    self.rebuild_shortcut_keymap(cx);
                }
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn remove_shortcut_binding_at(
        &mut self,
        command: ShortcutCommand,
        binding_index: usize,
        cx: &mut Context<Self>,
    ) {
        let next = shortcuts::build_overrides_without_binding_at(
            &self.settings.shortcut_bindings,
            command,
            binding_index,
        );
        self.apply_shortcut_overrides(next, cx);
    }

    pub(in crate::app) fn clear_shortcut_command_bindings(
        &mut self,
        command: ShortcutCommand,
        cx: &mut Context<Self>,
    ) {
        let next = shortcuts::build_overrides_cleared(&self.settings.shortcut_bindings, command);
        self.apply_shortcut_overrides(next, cx);
    }

    pub(in crate::app) fn restore_shortcut_default(
        &mut self,
        command: ShortcutCommand,
        cx: &mut Context<Self>,
    ) {
        let platform = shortcuts::current_platform();
        match shortcuts::build_overrides_restored_default(
            &self.settings.shortcut_bindings,
            command,
            platform,
        ) {
            Ok(next) => self.apply_shortcut_overrides(next, cx),
            Err(conflict) => {
                let message = match conflict {
                    ShortcutConflict::Occupied { owner, .. } => i18n_format(
                        self.locale,
                        "settings.shortcuts.clear_conflict",
                        &[("command", t(self.locale, owner.label_key()))],
                    ),
                    ShortcutConflict::Reserved { .. } => {
                        t(self.locale, "settings.shortcuts.conflict_reserved").to_owned()
                    }
                };
                self.status_notice = Some(message);
                self.rebuild_shortcut_keymap(cx);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.apply_shortcut_overrides(BTreeMap::new(), cx);
    }

    // ── 窗口关闭策略（托盘 / worktree 确认 / 显式退出）──────────────────────────

    pub(in crate::app) fn handle_window_close_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.window_closing {
            return true;
        }
        let barrier = self.workspace_tabs.projection().quit_barrier;
        let (barrier_worktrees, barrier_remote, blocking_workspaces) = match barrier {
            crate::workspace_tabs::QuitBarrier::Clear => (0usize, 0usize, Vec::new()),
            crate::workspace_tabs::QuitBarrier::Blocked {
                worktree_creating_count,
                remote_cleanup_pending,
                blocking_workspaces,
            } => (
                worktree_creating_count,
                remote_cleanup_pending,
                blocking_workspaces,
            ),
        };
        let total_worktrees = self
            .worktree_service
            .creating_count()
            .max(barrier_worktrees);
        if barrier_remote > 0 && !self.worktree_quit_allow {
            let workspaces = blocking_workspaces.join(", ");
            self.status_notice = Some(i18n_format(
                self.locale,
                "tabs.quit_blocked",
                &[
                    ("worktrees", &total_worktrees.to_string()),
                    ("remote", &barrier_remote.to_string()),
                    ("workspaces", &workspaces),
                ],
            ));
            cx.notify();
            return false;
        }
        let action = native_shell::resolve_window_close_action(
            native_shell::current_platform(),
            self.settings.close_to_tray_on_windows,
            self.settings.close_to_tray_linux_migration_initialized,
            self.tray.is_some(),
            false,
            total_worktrees,
            self.explicit_quit,
            self.worktree_quit_allow,
        );
        match action {
            WindowCloseAction::ShowWorktreeQuitConfirm => {
                if !blocking_workspaces.is_empty() {
                    let workspaces = blocking_workspaces.join(", ");
                    self.status_notice = Some(i18n_format(
                        self.locale,
                        "tabs.quit_blocked",
                        &[
                            ("worktrees", &total_worktrees.to_string()),
                            ("remote", &barrier_remote.to_string()),
                            ("workspaces", &workspaces),
                        ],
                    ));
                }
                if !self.worktree_quit_confirm {
                    self.worktree_quit_confirm = true;
                    cx.notify();
                }
                false
            }
            WindowCloseAction::HideToTray => {
                self.hidden_to_tray = true;
                self.worktree_quit_confirm = false;
                self.window_size_persist_generation =
                    self.window_size_persist_generation.wrapping_add(1);
                if native_shell::hide_window(window) {
                    self.handle_window_state_changed(false, false, cx);
                    cx.notify();
                    false
                } else {
                    self.hidden_to_tray = false;
                    self.window_closing = true;
                    self.worktree_quit_allow = true;
                    true
                }
            }
            WindowCloseAction::Quit => {
                self.window_closing = true;
                self.worktree_quit_allow = true;
                self.window_size_persist_generation =
                    self.window_size_persist_generation.wrapping_add(1);
                true
            }
        }
    }

    // ── 关于 / 检查更新 / 全屏 / 最小化 ────────────────────────────────────────

    pub(in crate::app) fn open_about(&mut self, cx: &mut Context<Self>) {
        self.about_info = AboutInfo::current();
        self.about_open = true;
        cx.notify();
    }

    pub(in crate::app) fn close_about(&mut self, cx: &mut Context<Self>) {
        self.about_open = false;
        cx.notify();
    }

    pub(in crate::app) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        self.check_for_updates_from_ui(cx);
    }

    fn toggle_fullscreen_action(&mut self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, _| {
            window.toggle_fullscreen();
        });
    }

    fn minimize_window_action(&mut self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        let _ = handle.update(cx, |_, window, _| {
            window.minimize_window();
        });
    }

    // ── 任务通知 ───────────────────────────────────────────────────────────────

    pub(in crate::app) fn dispatch_task_notification(
        &mut self,
        notification: TaskNotification,
        cx: &mut Context<Self>,
    ) {
        if !notification.has_localized_copy() {
            crate::logging::warn(
                "task-notification",
                &format!(
                    "缺少本地化通知文案：task={} status={}",
                    notification.task_id,
                    notification.status.as_str()
                ),
            );
            return;
        }
        if !self.settings.task_notification_enabled {
            return;
        }
        let now = std::time::Instant::now();
        if self.task_notification_deduper.should_suppress(
            &notification.task_id,
            notification.status,
            notification.request_id.as_deref(),
            now,
        ) {
            return;
        }
        let dispatch = resolve_dispatch(
            NotificationPreferences {
                enabled: self.settings.task_notification_enabled,
                sound_enabled: self.settings.task_notification_sound_enabled,
            },
            notification.status,
            self.window_active,
        );
        if let Some(sound) = dispatch.play_sound {
            play_notification_sound(sound);
        }
        if !dispatch.show_system_notification {
            return;
        }
        self.notification_sequence = self.notification_sequence.wrapping_add(1);
        let tag = format!(
            "nibi-task-{}-{}",
            std::process::id(),
            self.notification_sequence
        );
        while self.active_notification_tags.len()
            >= task_notifications::MAX_ACTIVE_TASK_NOTIFICATIONS
        {
            let Some(oldest) = self.active_notification_tags.pop_front() else {
                break;
            };
            self.notification_targets.remove(&oldest);
            cx.dismiss_system_notification(&oldest).detach();
        }
        self.notification_targets
            .insert(tag.clone(), notification.task_id.clone());
        self.active_notification_tags.push_back(tag.clone());
        cx.show_system_notification(SystemNotification {
            tag: tag.into(),
            title: notification.title.into(),
            body: notification.body.into(),
            actions: Vec::new(),
        });
    }

    pub(in crate::app) fn handle_pending_interaction_notifications(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.task_notification_enabled {
            self.pending_interaction_tracker.reset();
            return;
        }
        let Some(session_id) = self.conversation_state.session_id.clone() else {
            self.pending_interaction_tracker.reset();
            return;
        };
        let session_title = self.conversation_state.title.clone();
        let payloads = self.pending_interaction_tracker.collect_new(
            &session_id,
            &session_title,
            &self.conversation_state.pending_interactions,
            self.locale,
        );
        for notification in payloads {
            self.dispatch_task_notification(notification, cx);
        }
    }

    pub(in crate::app) fn emit_terminal_notifications(&mut self, cx: &mut Context<Self>) {
        let current: BTreeMap<String, SessionPhaseSnapshot> = self
            .sessions
            .iter()
            .map(|session| {
                (
                    session.id.clone(),
                    SessionPhaseSnapshot {
                        session_id: session.id.clone(),
                        title: session.title.clone(),
                        phase: session.phase.clone(),
                    },
                )
            })
            .collect();
        let payloads = match self.session_phase_baseline.as_ref() {
            Some(previous) => {
                let sessions: Vec<SessionPhaseSnapshot> = current.values().cloned().collect();
                collect_terminal_notifications(previous, &sessions, self.locale)
            }
            None => Vec::new(),
        };
        self.session_phase_baseline = Some(current);
        if self.settings.task_notification_enabled {
            for notification in payloads {
                self.dispatch_task_notification(notification, cx);
            }
        }
    }

    fn handle_system_notification_response(&mut self, tag: &str, cx: &mut Context<Self>) {
        let Some(task_id) = self.notification_targets.remove(tag) else {
            return;
        };
        self.active_notification_tags.retain(|entry| entry != tag);
        self.show_main_window(cx);
        if self.sessions.iter().any(|session| session.id == task_id) {
            self.activate_session(task_id, cx);
        } else {
            cx.notify();
        }
    }

    // ── 设置面板：快捷键分区（W2-01，W2-02 迁入分区视图）──────────────────────

    pub(in crate::app) fn render_shortcuts_settings(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let mut section = v_flex()
            .id("shortcuts-settings")
            .gap_2()
            .p_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper));
        let platform = shortcuts::current_platform();
        let effective = shortcuts::resolve_effective_bindings(&self.settings.shortcut_bindings);
        section = section.child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_bold()
                        .text_size(ui_px(12.))
                        .child(t(locale, "settings.shortcuts.title")),
                )
                .child(div().flex_1())
                .child(
                    Button::new("shortcuts-reset-all")
                        .secondary()
                        .compact()
                        .label(t(locale, "settings.shortcuts.reset_all"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reset_all_shortcuts(cx);
                        })),
                ),
        );
        if let Some(recording) = self.shortcut_recording.clone() {
            let command_label = t(locale, recording.command.label_key());
            let mut panel = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.brand))
                .bg(rgb(palette.card))
                .child(div().text_size(ui_px(11.)).font_bold().child(format!(
                    "{} · {}",
                    command_label,
                    t(locale, "settings.shortcuts.recording")
                )))
                .child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(t(locale, "settings.shortcuts.recording_hint")),
                );
            if let Some(preview) = recording.preview.clone() {
                panel = panel.child(div().text_size(ui_px(12.)).child(preview));
            }
            if let Some(error) = recording.error.clone() {
                panel = panel.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error),
                );
            }
            if let Some(owner) = recording.conflict_owner {
                panel = panel.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(i18n_format(
                            locale,
                            "settings.shortcuts.conflict_occupied",
                            &[("command", t(locale, owner.label_key()))],
                        )),
                );
            }
            let mut actions = h_flex().gap_2().items_center();
            if recording.conflict_owner.is_some() {
                actions = actions.child(
                    Button::new("shortcut-steal-confirm")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(t(locale, "settings.shortcuts.steal_confirm"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_shortcut_steal(cx);
                        })),
                );
            }
            actions = actions.child(
                Button::new("shortcut-recording-cancel")
                    .secondary()
                    .compact()
                    .label(t(locale, "common.cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_shortcut_recording(cx);
                    })),
            );
            panel = panel.child(actions);
            section = section.child(panel);
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        for command in ShortcutCommand::ALL {
            let command_label = t(locale, command.label_key()).to_owned();
            let bindings = effective.get(&command).cloned().unwrap_or_default();
            let scope_key = match command.scope() {
                ShortcutScope::Composer => "settings.shortcuts.scope_composer",
                ShortcutScope::Global => "settings.shortcuts.scope_global",
            };
            let mut binding_buttons = h_flex().flex_wrap().gap_1().items_center();
            if bindings.is_empty() {
                binding_buttons = binding_buttons.child(
                    div()
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(t(locale, "settings.shortcuts.not_set")),
                );
            }
            for (index, binding) in bindings.iter().enumerate() {
                let label = shortcuts::format_binding_label(binding, platform);
                let command_for_replace = command;
                binding_buttons = binding_buttons.child(
                    Button::new(format!("shortcut-bind-{}-{index}", command.id()))
                        .secondary()
                        .compact()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.begin_shortcut_recording(
                                command_for_replace,
                                ShortcutRecordMode::Replace { index: Some(index) },
                                cx,
                            );
                        })),
                );
                binding_buttons = binding_buttons.child(
                    Button::new(format!("shortcut-remove-{}-{index}", command.id()))
                        .ghost()
                        .compact()
                        .label(t(locale, "settings.shortcuts.remove"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_shortcut_binding_at(command_for_replace, index, cx);
                        })),
                );
            }
            let command_for_add = command;
            binding_buttons = binding_buttons.child(
                Button::new(format!("shortcut-add-{}", command.id()))
                    .ghost()
                    .compact()
                    .label(t(locale, "settings.shortcuts.add"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.begin_shortcut_recording(command_for_add, ShortcutRecordMode::Add, cx);
                    })),
            );
            let command_for_restore = command;
            binding_buttons = binding_buttons.child(
                Button::new(format!("shortcut-restore-{}", command.id()))
                    .ghost()
                    .compact()
                    .label(t(locale, "settings.shortcuts.restore_default"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.restore_shortcut_default(command_for_restore, cx);
                    })),
            );
            if self.settings.shortcut_bindings.contains_key(command.id()) {
                let command_for_clear = command;
                binding_buttons = binding_buttons.child(
                    Button::new(format!("shortcut-clear-{}", command.id()))
                        .ghost()
                        .compact()
                        .label(t(locale, "settings.shortcuts.clear"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_shortcut_command_bindings(command_for_clear, cx);
                        })),
                );
            }
            rows.push(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(150.))
                            .flex_shrink_0()
                            .text_size(ui_px(11.))
                            .child(command_label),
                    )
                    .child(
                        div()
                            .w(px(48.))
                            .flex_shrink_0()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(t(locale, scope_key)),
                    )
                    .child(div().flex_1().min_w_0().child(binding_buttons))
                    .into_any_element(),
            );
        }
        section = section
            .child(
                v_flex()
                    .id("shortcuts-rows")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .gap_1()
                    .children(rows),
            )
            .child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(t(locale, "settings.shortcuts_hint")),
            );
        section.into_any_element()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortcutRecordingKeyIntent {
    Cancel,
    RestoreDefault,
    WaitModifier,
    Record,
}

fn classify_shortcut_recording_key(key: &str) -> ShortcutRecordingKeyIntent {
    if shortcuts::is_cancel_recording_key(key) {
        ShortcutRecordingKeyIntent::Cancel
    } else if key.eq_ignore_ascii_case("backspace") {
        ShortcutRecordingKeyIntent::RestoreDefault
    } else if shortcuts::is_modifier_only_key(key) {
        ShortcutRecordingKeyIntent::WaitModifier
    } else {
        ShortcutRecordingKeyIntent::Record
    }
}

#[cfg(test)]
mod tests {
    use super::{ShortcutRecordingKeyIntent, classify_shortcut_recording_key};
    use crate::shortcuts::{self, ShortcutKeyInput, ShortcutPlatform, ShortcutRecordResult};

    #[test]
    fn shortcut_recording_key_classifier_handles_cancel_restore_and_modifiers() {
        for cancel in ["escape", "Escape", "esc", "ESC"] {
            assert_eq!(
                classify_shortcut_recording_key(cancel),
                ShortcutRecordingKeyIntent::Cancel
            );
        }
        assert_eq!(
            classify_shortcut_recording_key("Backspace"),
            ShortcutRecordingKeyIntent::RestoreDefault
        );
        for modifier in [
            "Shift",
            "ShiftLeft",
            "ShiftRight",
            "Ctrl",
            "Control",
            "ControlLeft",
            "Alt",
            "AltGr",
            "Meta",
            "Platform",
            "Super",
            "Function",
        ] {
            assert_eq!(
                classify_shortcut_recording_key(modifier),
                ShortcutRecordingKeyIntent::WaitModifier,
                "{modifier} must stay in WaitModifier"
            );
            let result = shortcuts::record_shortcut_binding(
                &ShortcutKeyInput {
                    key: modifier.to_owned(),
                    control: false,
                    alt: false,
                    shift: true,
                    platform: false,
                    function: false,
                    is_held: false,
                },
                ShortcutPlatform::Other,
            );
            assert_eq!(result, ShortcutRecordResult::Pending);
        }
        assert_eq!(
            classify_shortcut_recording_key("k"),
            ShortcutRecordingKeyIntent::Record
        );
        assert_eq!(
            shortcuts::record_shortcut_binding(
                &ShortcutKeyInput {
                    key: "k".to_owned(),
                    control: true,
                    alt: false,
                    shift: false,
                    platform: false,
                    function: false,
                    is_held: true,
                },
                ShortcutPlatform::Other,
            ),
            ShortcutRecordResult::Pending
        );
    }
}
