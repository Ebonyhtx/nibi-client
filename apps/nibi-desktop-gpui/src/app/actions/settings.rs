//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn run_config_command<F>(
        &mut self,
        action: &'static str,
        cx: &mut Context<Self>,
        send: F,
    ) where
        F: FnOnce(Arc<KernelClient>, String, u64) -> Result<Value, String> + Send + 'static,
    {
        if self.config_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            self.status_notice = Some("请先打开一个会话，再切换模型或模式。".to_owned());
            cx.notify();
            return;
        };
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let generation = self.kernel_generation;
        let revision = self.conversation_state.revision;
        self.config_busy = true;
        self.status_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { send(client, session_id, revision) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.config_busy = false;
                    if let Err(error) = result {
                        app.status_notice = Some(format!("{action}失败：{error}"));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn set_collaboration_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        let mode = mode.to_owned();
        self.run_config_command("切换模式", cx, move |client, session_id, revision| {
            client.switch_collaboration_mode(&session_id, &mode, revision)
        });
    }

    pub(in crate::app) fn set_followup_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        let mode = mode.to_owned();
        self.run_config_command(
            "切换跟进方式",
            cx,
            move |client, session_id, revision| {
                client.set_followup_mode(&session_id, &mode, revision)
            },
        );
    }

    pub(in crate::app) fn set_thought_level(&mut self, thought: &str, cx: &mut Context<Self>) {
        let provider = self.conversation_state.provider().to_owned();
        let model = self.conversation_state.model().to_owned();
        if provider.is_empty() || model.is_empty() {
            self.status_notice = Some("当前会话还没有选择模型。".to_owned());
            cx.notify();
            return;
        }
        let thought = thought.to_owned();
        self.run_config_command(
            "切换思考强度",
            cx,
            move |client, session_id, revision| {
                client.switch_model_config(&session_id, &provider, &model, &thought, revision)
            },
        );
    }

    pub(in crate::app) fn select_model(&mut self, option: ModelOption, cx: &mut Context<Self>) {
        self.model_menu_open = false;
        if self.draft_mode || self.selected_session.is_none() {
            if self.draft_mode {
                self.draft_model = Some(option);
            }
            cx.notify();
            return;
        }
        let current_provider = self.conversation_state.provider().to_owned();
        let current_model = self.conversation_state.model().to_owned();
        if current_provider == option.provider && current_model == option.model {
            cx.notify();
            return;
        }
        let thought =
            default_thought_for(&option.thought_levels, self.conversation_state.thought());
        let provider = option.provider.clone();
        let model = option.model.clone();
        self.run_config_command("切换模型", cx, move |client, session_id, revision| {
            client.switch_model_config(&session_id, &provider, &model, &thought, revision)
        });
        cx.notify();
    }

    pub(in crate::app) fn compact_session(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("压缩上下文", cx, |client, session_id, _revision| {
            client.compact_session(&session_id)
        });
    }

    pub(in crate::app) fn pause_goal(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("暂停目标", cx, |client, session_id, revision| {
            client.pause_goal(&session_id, revision)
        });
    }

    pub(in crate::app) fn resume_goal(&mut self, cx: &mut Context<Self>) {
        self.run_config_command("恢复目标", cx, |client, session_id, revision| {
            client.resume_goal(&session_id, revision)
        });
    }

    pub(in crate::app) fn send_queued_now(
        &mut self,
        queue_item_id: String,
        cx: &mut Context<Self>,
    ) {
        let model = self.conversation_state.model_selection();
        self.run_config_command(
            "立即发送队列项",
            cx,
            move |client, session_id, revision| {
                let selection = model.as_ref().map(|(provider, model, thought)| {
                    (provider.as_str(), model.as_str(), thought.as_str())
                });
                client.send_queued_now(&session_id, &queue_item_id, selection, revision)
            },
        );
    }

    pub(in crate::app) fn delete_queue_item(
        &mut self,
        queue_item_id: String,
        cx: &mut Context<Self>,
    ) {
        self.run_config_command(
            "删除队列项",
            cx,
            move |client, session_id, revision| {
                client.delete_queue_item(&session_id, &queue_item_id, revision)
            },
        );
    }

    pub(in crate::app) fn reorder_queue_item(
        &mut self,
        queue_item_id: String,
        before_queue_item_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.run_config_command(
            "调整队列顺序",
            cx,
            move |client, session_id, revision| {
                client.reorder_queue_item(
                    &session_id,
                    &queue_item_id,
                    before_queue_item_id.as_deref(),
                    revision,
                )
            },
        );
    }

    pub(in crate::app) fn set_auto_drain(&mut self, auto_drain: bool, cx: &mut Context<Self>) {
        self.run_config_command(
            "切换自动发送",
            cx,
            move |client, session_id, revision| {
                client.set_auto_drain(&session_id, auto_drain, revision)
            },
        );
    }

    pub(in crate::app) fn cancel_background_work(
        &mut self,
        work_id: String,
        cx: &mut Context<Self>,
    ) {
        self.run_config_command(
            "取消后台任务",
            cx,
            move |client, session_id, _revision| {
                client.cancel_background_work(&session_id, &work_id)
            },
        );
    }

    pub(in crate::app) fn load_background_output(
        &mut self,
        work_id: String,
        cx: &mut Context<Self>,
    ) {
        let same_work = self.background_output_work_id.as_deref() == Some(work_id.as_str());
        if same_work && self.background_output.is_some() {
            self.background_output = None;
            self.background_output_work_id = None;
            self.background_output_error = None;
            self.background_output_loading = false;
            cx.notify();
            return;
        }
        if self.draft_mode {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.background_output_error = Some("Rust 内核未连接。".to_owned());
            self.background_output_loading = false;
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        let selected_work = work_id.clone();
        let work_for_call = work_id.clone();
        let selected_session = session_id.clone();
        self.background_output_work_id = Some(work_id);
        self.background_output = None;
        self.background_output_error = None;
        self.background_output_loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let value = client.background_bash_output(&session_id, &work_for_call)?;
                    Ok::<_, String>(parse_background_bash_output(&value))
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session != Some(selected_session)
                        || app.background_output_work_id.as_deref() != Some(selected_work.as_str())
                    {
                        return;
                    }
                    app.background_output_loading = false;
                    match result {
                        Ok(view) => {
                            app.background_output = Some(view);
                            app.background_output_error = None;
                        }
                        Err(error) => {
                            app.background_output = None;
                            app.background_output_error =
                                Some(format!("读取后台输出失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn tr(&self, key: &'static str) -> &'static str {
        crate::i18n::t(self.locale, key)
    }

    pub(in crate::app) fn trf(&self, key: &'static str, args: &[(&str, &str)]) -> String {
        crate::i18n::format(self.locale, key, args)
    }

    pub(in crate::app) fn handle_system_appearance_changed(
        &mut self,
        appearance: WindowAppearance,
        cx: &mut Context<Self>,
    ) {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if self.system_dark == dark {
            return;
        }
        self.system_dark = dark;
        if self.appearance.theme.is_system() {
            self.theme = self.appearance.theme.resolve(dark);
            cx.notify();
        }
    }

    fn save_appearance_update(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut crate::appearance::AppearanceSettings),
    ) {
        let mut updated = self.appearance.clone();
        update(&mut updated);
        if updated == self.appearance {
            return;
        }
        match theme::save_appearance(&updated) {
            Ok(()) => {
                self.appearance = updated;
                self.theme = self.appearance.theme.resolve(self.system_dark);
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_theme_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn set_theme_preference(
        &mut self,
        pref: theme::ThemePreference,
        cx: &mut Context<Self>,
    ) {
        self.save_appearance_update(cx, |appearance| {
            appearance.theme = pref;
        });
    }

    pub(in crate::app) fn cycle_theme_preference(&mut self, cx: &mut Context<Self>) {
        self.set_theme_preference(self.appearance.next_theme(), cx);
    }

    pub(in crate::app) fn step_ui_font_size(&mut self, delta: i16, cx: &mut Context<Self>) {
        self.save_appearance_update(cx, |appearance| {
            let next = (i32::from(appearance.ui_font_size_px) + i32::from(delta)).clamp(
                i32::from(crate::appearance::MIN_UI_FONT_SIZE_PX),
                i32::from(crate::appearance::MAX_UI_FONT_SIZE_PX),
            );
            appearance.ui_font_size_px = next as u16;
        });
    }

    pub(in crate::app) fn step_code_font_size(&mut self, delta: i16, cx: &mut Context<Self>) {
        self.save_appearance_update(cx, |appearance| {
            let next = (i32::from(appearance.code_font_size_px) + i32::from(delta)).clamp(
                i32::from(crate::appearance::MIN_CODE_FONT_SIZE_PX),
                i32::from(crate::appearance::MAX_CODE_FONT_SIZE_PX),
            );
            appearance.code_font_size_px = next as u16;
        });
    }

    pub(in crate::app) fn toggle_high_contrast(&mut self, cx: &mut Context<Self>) {
        self.save_appearance_update(cx, |appearance| {
            appearance.high_contrast = !appearance.high_contrast;
        });
    }

    pub(in crate::app) fn toggle_reduced_motion(&mut self, cx: &mut Context<Self>) {
        self.save_appearance_update(cx, |appearance| {
            appearance.reduced_motion = !appearance.reduced_motion;
        });
    }

    pub(in crate::app) fn sync_tray_menu(&mut self) {
        if let Some(tray) = self.tray.as_mut() {
            tray.set_locale(self.locale);
        }
    }

    pub(in crate::app) fn set_locale_preference(
        &mut self,
        pref: crate::i18n::LocalePreference,
        cx: &mut Context<Self>,
    ) {
        let resolved = pref.resolve(crate::i18n::system_locale());
        if self.settings.locale_preference == pref
            && self.settings.locale == resolved
            && self.locale == resolved
        {
            return;
        }
        match settings::update_locale(pref, resolved) {
            Ok(_) => {
                self.settings.locale_preference = pref;
                self.settings.locale = resolved;
                self.locale = resolved;
                self.status_notice = None;
                self.sync_tray_menu();
                self.sync_updater_markdown_views(cx);
                self.refresh_application_menus(cx);
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_locale_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn save_terminal_font(&mut self, cx: &mut Context<Self>) {
        let value = self.terminal_font_input.read(cx).value().trim().to_owned();
        let stored = if value.is_empty() {
            None
        } else {
            Some(value.chars().take(256).collect::<String>())
        };
        match settings::update_terminal_font_family(stored.as_deref()) {
            Ok(_) => {
                self.settings.terminal_font_family = stored;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice =
                    Some(self.trf("settings.save_terminal_font_failed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn pick_data_base_dir(&mut self, cx: &mut Context<Self>) {
        if self.data_base_dir_busy {
            return;
        }
        let current = crate::paths::ShellPaths::resolve()
            .map(|paths| paths.data_base().to_path_buf())
            .unwrap_or_else(|| self.workspace.clone());
        let mut dialog = rfd::FileDialog::new().set_title(self.tr("settings.data_base_dir"));
        if current.is_dir() {
            dialog = dialog.set_directory(&current);
        }
        if let Some(selected) = dialog.pick_folder() {
            let selected = std::path::absolute(&selected).unwrap_or(selected);
            if selected == current {
                self.data_base_dir_status = Some(
                    self.tr("settings.data_base_dir.restart_required")
                        .to_owned(),
                );
                self.data_base_dir_pending = None;
            } else {
                self.data_base_dir_pending = Some(selected);
                self.data_base_dir_status = None;
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_data_base_dir_migration(&mut self, cx: &mut Context<Self>) {
        if self.data_base_dir_busy {
            return;
        }
        self.data_base_dir_pending = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_data_base_dir_migration(&mut self, cx: &mut Context<Self>) {
        if self.data_base_dir_busy {
            return;
        }
        let Some(target) = self.data_base_dir_pending.clone() else {
            return;
        };
        if self.sending || self.stopping {
            self.data_base_dir_status =
                Some(self.tr("settings.data_base_dir.stop_tasks").to_owned());
            cx.notify();
            return;
        }
        let Some(paths) = crate::paths::ShellPaths::resolve() else {
            self.data_base_dir_status =
                Some(self.tr("settings.data_base_dir.home_missing").to_owned());
            cx.notify();
            return;
        };
        let from = paths.data_base().to_path_buf();
        let settings_file = paths.settings_file();
        let generation = self.kernel_generation;
        self.data_base_dir_busy = true;
        self.data_base_dir_status = Some(self.tr("settings.data_base_dir.copying").to_owned());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::data_root::migrate_data_base_dir(
                        &settings_file,
                        &from,
                        &target,
                        &crate::data_root::RelocateOptions::from_env(),
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.kernel_generation != generation {
                    return;
                }
                app.data_base_dir_busy = false;
                match result {
                    Ok(outcome) => {
                        crate::logging::info(
                            "settings",
                            &format!(
                                "数据根已迁移到 {}（app={} workspace={} machine={}）",
                                outcome.to_base_dir.display(),
                                outcome.copied_data,
                                outcome.copied_workspace,
                                outcome.copied_machine
                            ),
                        );
                        app.settings.data_base_dir =
                            Some(outcome.to_base_dir.to_string_lossy().into_owned());
                        app.data_base_dir_pending = None;
                        app.data_base_dir_status =
                            Some(app.tr("settings.data_base_dir.restart_required").to_owned());
                    }
                    Err(error) => {
                        crate::logging::warn(
                            "settings",
                            &format!("数据根迁移失败（{}）：{}", error.code.code(), error.message),
                        );
                        let message = app.tr(error.code.message_key()).to_owned();
                        app.data_base_dir_status = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn toggle_settings_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_menu_open = !self.settings_menu_open;
        if self.settings_menu_open {
            self.settings = settings::load_settings();
            self.appearance = theme::load_appearance();
            self.theme = self.appearance.theme.resolve(self.system_dark);
            self.locale = self
                .settings
                .locale_preference
                .resolve(crate::i18n::system_locale());
            let language = self.settings.reply_language.clone();
            self.reply_language_input
                .update(cx, |state, cx| state.set_value(language, window, cx));
            let terminal_font = self
                .settings
                .terminal_font_family
                .clone()
                .unwrap_or_default();
            self.terminal_font_input
                .update(cx, |state, cx| state.set_value(terminal_font, window, cx));
            let proxy = self.settings.http_proxy.clone().unwrap_or_default();
            self.http_proxy_input
                .update(cx, |state, cx| state.set_value(proxy, window, cx));
            let no_proxy = self
                .settings
                .http_proxy_no_proxy
                .clone()
                .unwrap_or_default();
            self.http_proxy_no_proxy_input
                .update(cx, |state, cx| state.set_value(no_proxy, window, cx));
            let ca_path = self
                .settings
                .http_proxy_ca_cert_path
                .clone()
                .unwrap_or_default();
            self.http_proxy_ca_cert_path_input
                .update(cx, |state, cx| state.set_value(ca_path, window, cx));
            self.settings_search_input
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.settings_highlight = None;
            self.terminal_shell_options = settings::list_integrated_terminal_shell_options();
            self.data_base_dir_pending = None;
            self.sync_tray_menu();
            self.refresh_application_menus(cx);
            if self.settings_section == crate::settings_nav::SettingsSection::ComputerUse {
                self.refresh_extensions(window, cx);
                self.refresh_cua_permission_status(cx);
            }
            if self.extension_kind_for_section().is_some() {
                self.reset_extension_editor(window, cx);
                self.refresh_extensions(window, cx);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_auto_resolution(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.ask_auto_resolution;
        match settings::update_field("askUserQuestionAutoResolutionEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.ask_auto_resolution = next;
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    let workspace = self.workspace.clone();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                client.update_interaction_preferences(&workspace, next)
                            })
                            .await;
                        if let Err(error) = result
                            && let Some(entity) = this.upgrade()
                        {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation == generation {
                                    app.status_notice =
                                        Some(format!("同步自动结束偏好失败：{error}"));
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_full_retention(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.full_retention_enabled;
        match settings::update_field("modelIoFullRetentionEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.full_retention_enabled = next;
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    let workspace = self.workspace.clone();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(
                                async move { client.update_model_io_preferences(&workspace, next) },
                            )
                            .await;
                        if let Err(error) = result
                            && let Some(entity) = this.upgrade()
                        {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation == generation {
                                    app.status_notice =
                                        Some(format!("同步模型 I/O 偏好失败：{error}"));
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_memory_enabled(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.memory_enabled;
        match settings::update_field("memoryEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.memory_enabled = next;
                self.onboarding_memory_enabled = next;
                self.status_notice = None;
                self.write_record_preferences(Some(next), None);
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_native_search(&mut self, cx: &mut Context<Self>) {
        let next = !self.settings.native_search;
        match settings::update_field("nativeSearchEnhancementsEnabled", Some(json!(next))) {
            Ok(()) => {
                self.settings.native_search = next;
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_tool_search_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.settings.next_tool_search_mode();
        match settings::update_field("toolSearchMode", Some(json!(next))) {
            Ok(()) => {
                self.settings.tool_search_mode = next.to_owned();
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_dynamic_workflow_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.settings.next_dynamic_workflow_mode();
        match settings::update_field("dynamicWorkflowMode", Some(json!(next))) {
            Ok(()) => {
                self.settings.dynamic_workflow_mode = next.to_owned();
                self.status_notice = None;
                if let Some(client) = self.kernel.clone() {
                    client.set_dynamic_workflow_mode(next);
                    let workspace = self.workspace.clone();
                    let mode = next.to_owned();
                    let generation = self.kernel_generation;
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                let policy =
                                    client.update_dynamic_workflow_policy(&workspace, &mode);
                                let presentation = client.read_workspace_presentation(&workspace);
                                (policy, presentation)
                            })
                            .await;
                        if let Some(entity) = this.upgrade() {
                            entity.update(cx, |app, cx| {
                                if app.kernel_generation != generation {
                                    return;
                                }
                                match result {
                                    (Ok(_), presentation) => {
                                        if let Ok(presentation) = presentation {
                                            app.slash_commands =
                                                parse_slash_commands(&presentation);
                                        }
                                    }
                                    (Err(error), _) => {
                                        app.status_notice =
                                            Some(format!("同步动态工作流策略失败：{error}"));
                                    }
                                }
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
            Err(error) => {
                self.status_notice = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn save_reply_language(&mut self, cx: &mut Context<Self>) {
        let text = self.reply_language_input.read(cx).value().trim().to_owned();
        let stored = if text.is_empty() {
            None
        } else {
            let trimmed: String = text.chars().take(256).collect();
            Some(json!(trimmed))
        };
        match settings::update_field("replyLanguage", stored) {
            Ok(()) => {
                self.settings.reply_language = text.chars().take(256).collect();
                self.status_notice = None;
            }
            Err(error) => {
                self.status_notice = Some(format!("保存回复语言失败：{error}"));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_provider_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.provider_panel_open = !self.provider_panel_open;
        if self.provider_panel_open {
            self.refresh_providers(cx);
        } else {
            self.provider_confirm_remove = None;
            self.provider_key_input
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    pub(in crate::app) fn test_provider_connectivity(
        &mut self,
        provider_id: String,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.provider_testing.is_some() {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.provider_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        let generation = self.kernel_generation;
        let provider_for_check = provider_id.clone();
        self.provider_testing = Some(provider_id.clone());
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    client.test_model_connectivity(&workspace, &provider_id, &model_id)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.provider_testing.as_deref() != Some(provider_for_check.as_str())
                    {
                        return;
                    }
                    app.provider_testing = None;
                    match result {
                        Ok(_) => {
                            app.provider_notice =
                                Some(format!("{provider_for_check} 连通性测试通过。"));
                            app.provider_error = None;
                        }
                        Err(error) => {
                            app.provider_error =
                                Some(format!("{provider_for_check} 连通性测试失败：{error}"));
                            app.provider_notice = None;
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let generation = self.kernel_generation;
        self.provider_loading = true;
        self.provider_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { providers::fetch_providers() })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_loading = false;
                    match result {
                        Ok(items) => {
                            app.providers = items;
                            app.provider_error = None;
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("读取 Provider 列表失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn select_provider_template(&mut self, id: String, cx: &mut Context<Self>) {
        self.provider_template_selected = Some(id);
        self.provider_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn add_selected_provider(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let Some(template) = self.provider_template_selected.as_deref().and_then(|id| {
            self.provider_templates
                .iter()
                .find(|template| template.id == id)
                .cloned()
        }) else {
            self.provider_error = Some("请先选择一个内置模板。".to_owned());
            cx.notify();
            return;
        };
        let key = self.provider_key_input.read(cx).value().trim().to_owned();
        let template_name = template.name.clone();
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let key_for_call = if key.is_empty() { None } else { Some(key) };
            let result = cx
                .background_executor()
                .spawn(async move {
                    providers::add_provider_from_template(
                        &template,
                        &template.name,
                        key_for_call.as_deref(),
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_key_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.provider_notice = Some(format!("已添加 Provider：{template_name}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("添加 Provider 失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn update_provider_key(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let key = self.provider_key_input.read(cx).value().trim().to_owned();
        if key.is_empty() {
            self.provider_error = Some("请先在 API Key 输入框填入密钥。".to_owned());
            cx.notify();
            return;
        }
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::set_provider_key(&id_for_call, &key) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_key_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.provider_notice = Some(format!("已更新密钥：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("更新密钥失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn set_default_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::use_provider(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_notice = Some(format!("已设为默认 Provider：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("设为默认失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn request_remove_provider(&mut self, id: String, cx: &mut Context<Self>) {
        if self.provider_loading || self.provider_mutating {
            return;
        }
        if self.provider_confirm_remove.as_deref() != Some(id.as_str()) {
            self.provider_confirm_remove = Some(id);
            self.provider_notice = None;
            cx.notify();
            return;
        }
        self.provider_confirm_remove = None;
        let generation = self.kernel_generation;
        self.provider_mutating = true;
        self.provider_error = None;
        self.provider_notice = None;
        cx.spawn(async move |this, cx| {
            let id_for_call = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { providers::remove_provider(&id_for_call) })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.provider_mutating = false;
                    match result {
                        Ok(_) => {
                            app.provider_notice = Some(format!("已删除 Provider：{id}"));
                            app.provider_error = None;
                            app.models = load_model_catalog();
                            app.refresh_providers(cx);
                        }
                        Err(error) => {
                            app.provider_error = Some(format!("删除 Provider 失败：{error}"));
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
