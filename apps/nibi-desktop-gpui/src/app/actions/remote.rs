//! 远程工作区 UI 动作（W3-01）：档案 CRUD、探测、指数退避重连、引导命令复制与迁移报告。
//!
//! 约束：
//! - 全部持久化走 `remote_workspace::save_remote_profiles`（原子临时文件 + Unix `0600` + 凭据脱敏）；
//! - 探测在后台线程执行，使用 per-profile 代际号防旧结果回写覆盖断开/删除状态；
//! - 严禁 `unwrap` / `expect` / `unsafe` / `window.nibi`；所有错误先经 `redact_remote_text` 脱敏。

use std::time::Duration;

use crate::app::*;
use crate::http::CurlTransport;
use crate::remote_workspace::{
    DEFAULT_SSH_PORT, DESKTOP_LINK_PROFILE, RemoteConnectionStatus, RemoteMigrationOutcome,
    RemoteMigrationReport, RemoteProfile, RemoteServeCommandKind, RemoteTransportKind,
    build_remote_command_for_action, build_ssh_upgrade_guide, load_remote_profiles, now_millis,
    probe_process_profile, probe_source_server, redact_remote_text, resolve_profile_bearer_token,
    sanitize_profile_for_persistence, save_remote_profiles,
};

fn make_auto_profile_id(kind: RemoteTransportKind, existing: &[RemoteProfile]) -> String {
    let prefix = kind.identity_tag();
    for seq in 1..10_000_u32 {
        let candidate = format!("{prefix}-{seq}");
        if !existing.iter().any(|profile| profile.id == candidate) {
            return candidate;
        }
    }
    format!("{prefix}-{}", now_millis())
}

fn parse_optional_port(raw: &str) -> Result<Option<u16>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = trimmed
        .parse::<u16>()
        .map_err(|_| "端口必须是 1 到 65535 的数字".to_owned())?;
    if parsed == 0 {
        return Err("端口必须是 1 到 65535 的数字".to_owned());
    }
    Ok(Some(parsed))
}

fn set_input(
    input: &Entity<TextareaState>,
    value: impl Into<String>,
    window: &mut Window,
    cx: &mut Context<NibiDesktopApp>,
) {
    let text = value.into();
    input.update(cx, |state, cx| state.set_value(text, window, cx));
}

impl NibiDesktopApp {
    pub(in crate::app) fn reload_remote_profiles(&mut self, cx: &mut Context<Self>) {
        match load_remote_profiles() {
            Ok(profiles) => {
                self.remote_ui.auth_configured =
                    crate::app::remote_view::build_auth_configured_map(&profiles);
                self.remote_ui.profiles = profiles;
                self.remote_ui.load_error = None;
                self.remote_ui.error = None;
                self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
                    "已重新加载远程设备档案。".to_owned()
                } else {
                    "Remote device profiles reloaded.".to_owned()
                });
            }
            Err(error) => {
                self.remote_ui.load_error = Some(redact_remote_text(&error));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn open_remote_wizard_new(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote_ui.wizard_open = true;
        self.remote_ui.editing_profile_id = None;
        self.remote_ui.form_kind = RemoteTransportKind::Ssh;
        self.remote_ui.form_tls_enabled = true;
        self.remote_ui.form_error = None;
        self.remote_ui.notice = None;
        set_input(&self.remote_ui.form_label_input, "", window, cx);
        set_input(&self.remote_ui.form_id_input, "", window, cx);
        set_input(&self.remote_ui.form_host_input, "", window, cx);
        set_input(
            &self.remote_ui.form_port_input,
            DEFAULT_SSH_PORT.to_string(),
            window,
            cx,
        );
        set_input(&self.remote_ui.form_user_input, "", window, cx);
        set_input(&self.remote_ui.form_path_input, "/", window, cx);
        set_input(&self.remote_ui.form_auth_ref_input, "", window, cx);
        set_input(&self.remote_ui.form_fingerprint_input, "", window, cx);
        cx.notify();
    }

    pub(in crate::app) fn open_remote_wizard_edit(
        &mut self,
        profile_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .remote_ui
            .profiles
            .iter()
            .find(|item| item.id == profile_id)
            .cloned()
        else {
            return;
        };
        self.remote_ui.wizard_open = true;
        self.remote_ui.editing_profile_id = Some(profile.id.clone());
        self.remote_ui.selected_profile_id = Some(profile.id.clone());
        self.remote_ui.form_kind = profile.kind;
        self.remote_ui.form_tls_enabled = profile.tls_enabled;
        self.remote_ui.form_error = None;
        self.remote_ui.notice = None;
        set_input(&self.remote_ui.form_label_input, profile.label, window, cx);
        set_input(&self.remote_ui.form_id_input, profile.id, window, cx);
        set_input(&self.remote_ui.form_host_input, profile.host, window, cx);
        set_input(
            &self.remote_ui.form_port_input,
            profile.port.map(|p| p.to_string()).unwrap_or_default(),
            window,
            cx,
        );
        set_input(
            &self.remote_ui.form_user_input,
            profile.user.unwrap_or_default(),
            window,
            cx,
        );
        set_input(
            &self.remote_ui.form_path_input,
            profile.remote_path,
            window,
            cx,
        );
        set_input(
            &self.remote_ui.form_auth_ref_input,
            profile.auth_ref_key.unwrap_or_default(),
            window,
            cx,
        );
        set_input(
            &self.remote_ui.form_fingerprint_input,
            profile.host_fingerprint.unwrap_or_default(),
            window,
            cx,
        );
        cx.notify();
    }

    pub(in crate::app) fn close_remote_wizard(&mut self, cx: &mut Context<Self>) {
        self.remote_ui.wizard_open = false;
        self.remote_ui.editing_profile_id = None;
        self.remote_ui.form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn set_remote_form_kind(
        &mut self,
        kind: RemoteTransportKind,
        cx: &mut Context<Self>,
    ) {
        self.remote_ui.form_kind = kind;
        if kind == RemoteTransportKind::SourceServer && self.remote_ui.editing_profile_id.is_none()
        {
            self.remote_ui.form_tls_enabled = true;
        }
        self.remote_ui.form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn toggle_remote_form_tls(&mut self, cx: &mut Context<Self>) {
        self.remote_ui.form_tls_enabled = !self.remote_ui.form_tls_enabled;
        self.remote_ui.form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn save_remote_profile_form(&mut self, cx: &mut Context<Self>) {
        let label = self.remote_ui.form_label_input.read(cx).value().to_string();
        let raw_id = self.remote_ui.form_id_input.read(cx).value().to_string();
        let host = self.remote_ui.form_host_input.read(cx).value().to_string();
        let raw_port = self.remote_ui.form_port_input.read(cx).value().to_string();
        let user = self.remote_ui.form_user_input.read(cx).value().to_string();
        let remote_path = self.remote_ui.form_path_input.read(cx).value().to_string();
        let auth_ref = self
            .remote_ui
            .form_auth_ref_input
            .read(cx)
            .value()
            .to_string();
        let fingerprint = self
            .remote_ui
            .form_fingerprint_input
            .read(cx)
            .value()
            .to_string();

        let port = match parse_optional_port(&raw_port) {
            Ok(port) => port,
            Err(error) => {
                self.remote_ui.form_error = Some(error);
                cx.notify();
                return;
            }
        };

        let editing_id = self.remote_ui.editing_profile_id.clone();
        let profile_id = if let Some(ref existing_id) = editing_id {
            existing_id.clone()
        } else if raw_id.trim().is_empty() {
            make_auto_profile_id(self.remote_ui.form_kind, &self.remote_ui.profiles)
        } else {
            raw_id.trim().to_owned()
        };

        let previous = editing_id.as_deref().and_then(|id| {
            self.remote_ui
                .profiles
                .iter()
                .find(|item| item.id == id)
                .cloned()
        });

        let effective_tls = if self.remote_ui.form_kind == RemoteTransportKind::SourceServer {
            self.remote_ui.form_tls_enabled
        } else {
            false
        };
        let effective_user = (!user.trim().is_empty()).then_some(user);
        let effective_auth_ref = (!auth_ref.trim().is_empty()).then_some(auth_ref);

        let candidate = RemoteProfile {
            id: profile_id,
            label,
            kind: self.remote_ui.form_kind,
            host,
            port,
            user: effective_user,
            remote_path,
            auth_ref_key: effective_auth_ref,
            tls_enabled: effective_tls,
            last_connected_at_ms: previous.as_ref().and_then(|item| item.last_connected_at_ms),
            status: previous
                .as_ref()
                .map_or(RemoteConnectionStatus::Disconnected, |item| item.status),
            last_error: previous.as_ref().and_then(|item| item.last_error.clone()),
            last_server_version: previous
                .as_ref()
                .and_then(|item| item.last_server_version.clone()),
            last_min_compatible_version: previous
                .as_ref()
                .and_then(|item| item.last_min_compatible_version.clone()),
            lifecycle_control_supported: previous
                .as_ref()
                .is_some_and(|item| item.lifecycle_control_supported),
            host_fingerprint: (self.remote_ui.form_kind == RemoteTransportKind::Ssh
                && !fingerprint.trim().is_empty())
            .then_some(fingerprint),
            link_profile: DESKTOP_LINK_PROFILE.to_owned(),
            remote_session_id: previous
                .as_ref()
                .and_then(|item| item.remote_session_id.clone()),
        };

        let mut sanitized = match sanitize_profile_for_persistence(&candidate) {
            Ok(profile) => profile,
            Err(error) => {
                self.remote_ui.form_error = Some(error);
                cx.notify();
                return;
            }
        };

        let endpoint_changed = previous.as_ref().is_some_and(|item| {
            item.kind != sanitized.kind
                || item.host != sanitized.host
                || item.port != sanitized.port
                || item.user != sanitized.user
                || item.remote_path != sanitized.remote_path
                || item.tls_enabled != sanitized.tls_enabled
                || item.auth_ref_key != sanitized.auth_ref_key
        });
        if endpoint_changed {
            sanitized.last_connected_at_ms = None;
            sanitized.status = RemoteConnectionStatus::Disconnected;
            sanitized.last_error = None;
            sanitized.last_server_version = None;
            sanitized.last_min_compatible_version = None;
            sanitized.lifecycle_control_supported = false;
            sanitized.remote_session_id = None;
        }

        let mut next = self.remote_ui.profiles.clone();
        if let Some(ref existing_id) = editing_id {
            if let Some(slot) = next.iter_mut().find(|item| item.id == *existing_id) {
                *slot = sanitized.clone();
            } else {
                next.push(sanitized.clone());
            }
        } else {
            next.push(sanitized.clone());
        }

        if let Err(error) = save_remote_profiles(&next) {
            self.remote_ui.form_error = Some(redact_remote_text(&error));
            cx.notify();
            return;
        }

        if endpoint_changed {
            self.bump_remote_generation(&sanitized.id);
            self.bump_reconnect_generation(&sanitized.id);
            self.remote_ui.testing_profiles.remove(&sanitized.id);
            self.remote_ui.last_probe.remove(&sanitized.id);
            self.remote_ui.reconnect_states.remove(&sanitized.id);
        }
        self.remote_ui.auth_configured = crate::app::remote_view::build_auth_configured_map(&next);
        self.remote_ui.profiles = next;
        self.remote_ui.selected_profile_id = Some(sanitized.id.clone());
        self.remote_ui.wizard_open = false;
        self.remote_ui.editing_profile_id = None;
        self.remote_ui.form_error = None;
        self.remote_ui.load_error = None;
        self.remote_ui.error = None;
        self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
            format!(
                "已保存远程设备「{}」（仅保存凭据引用键）。",
                sanitized.label
            )
        } else {
            format!(
                "Saved remote device \"{}\" (credential reference key only).",
                sanitized.label
            )
        });
        crate::logging::info(
            "remote",
            &format!(
                "saved profile id={} kind={} identity={}",
                sanitized.id,
                sanitized.kind.identity_tag(),
                sanitized.identity_key()
            ),
        );
        cx.notify();
    }

    pub(in crate::app) fn request_delete_remote_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.remote_ui.delete_confirm_id = Some(profile_id.to_owned());
        cx.notify();
    }

    pub(in crate::app) fn cancel_delete_remote_profile(&mut self, cx: &mut Context<Self>) {
        self.remote_ui.delete_confirm_id = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_delete_remote_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let mut next = self.remote_ui.profiles.clone();
        let before = next.len();
        next.retain(|item| item.id != profile_id);
        if next.len() == before {
            self.remote_ui.delete_confirm_id = None;
            cx.notify();
            return;
        }
        if let Err(error) = save_remote_profiles(&next) {
            self.remote_ui.error = Some(redact_remote_text(&error));
            cx.notify();
            return;
        }
        // 使进行中的探测和自动重连定时器失效，避免删除后被旧回调写回。
        self.bump_remote_generation(profile_id);
        self.bump_reconnect_generation(profile_id);
        self.remote_ui.auth_configured = crate::app::remote_view::build_auth_configured_map(&next);
        self.remote_ui.profiles = next;
        self.remote_ui.delete_confirm_id = None;
        self.remote_ui.testing_profiles.remove(profile_id);
        self.remote_ui.last_probe.remove(profile_id);
        self.remote_ui.reconnect_states.remove(profile_id);
        if self.remote_ui.selected_profile_id.as_deref() == Some(profile_id) {
            self.remote_ui.selected_profile_id = None;
        }
        if self
            .remote_ui
            .migration_report
            .as_ref()
            .is_some_and(|report| report.profile_id == profile_id)
        {
            self.remote_ui.migration_report = None;
        }
        if self
            .active_remote_profile
            .as_ref()
            .is_some_and(|profile| profile.id == profile_id)
        {
            self.deactivate_remote_profile(cx);
        }
        let removed_keys: Vec<String> = self
            .workspace_tab_profiles
            .iter()
            .filter(|(_, profile)| profile.id == profile_id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in removed_keys {
            self.workspace_tab_profiles.remove(&key);
            if self.workspace_tabs.tab_count() > 1 {
                self.workspace_tabs.remove_tab(&key);
            }
        }
        self.push_global_unread_badge(cx);
        self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
            "已删除远程设备档案。".to_owned()
        } else {
            "Remote device profile deleted.".to_owned()
        });
        cx.notify();
    }

    fn bump_remote_generation(&mut self, profile_id: &str) -> u64 {
        let entry = self
            .remote_ui
            .test_generations
            .entry(profile_id.to_owned())
            .or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    fn bump_reconnect_generation(&mut self, profile_id: &str) -> u64 {
        let entry = self
            .remote_ui
            .reconnect_generations
            .entry(profile_id.to_owned())
            .or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    pub(in crate::app) fn test_remote_profile_connection(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .remote_ui
            .profiles
            .iter()
            .find(|item| item.id == profile_id)
            .cloned()
        else {
            return;
        };
        let generation = self.bump_remote_generation(profile_id);
        self.remote_ui
            .testing_profiles
            .insert(profile_id.to_owned());
        self.remote_ui.selected_profile_id = Some(profile_id.to_owned());
        self.remote_ui.error = None;
        self.remote_ui.notice = None;
        if let Some(slot) = self
            .remote_ui
            .profiles
            .iter_mut()
            .find(|item| item.id == profile_id)
        {
            slot.status = RemoteConnectionStatus::Connecting;
        }
        let target_id = profile_id.to_owned();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match profile.kind {
                        RemoteTransportKind::SourceServer => {
                            let token = resolve_profile_bearer_token(&profile)?;
                            probe_source_server(&CurlTransport, &profile, token.as_deref())
                        }
                        RemoteTransportKind::Ssh
                        | RemoteTransportKind::Wsl
                        | RemoteTransportKind::Docker => probe_process_profile(&profile),
                    }
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.remote_ui.test_generations.get(&target_id).copied() != Some(generation) {
                    return;
                }
                app.remote_ui.testing_profiles.remove(&target_id);
                let Some(idx) = app
                    .remote_ui
                    .profiles
                    .iter()
                    .position(|item| item.id == target_id)
                else {
                    return;
                };
                match outcome {
                    Ok(summary) => {
                        let status = if summary.compatibility_warning.is_some() {
                            RemoteConnectionStatus::Degraded
                        } else {
                            RemoteConnectionStatus::Connected
                        };
                        app.remote_ui.profiles[idx].status = status;
                        app.remote_ui.profiles[idx].last_connected_at_ms =
                            Some(summary.checked_at_ms);
                        app.remote_ui.profiles[idx].last_error = None;
                        app.remote_ui.profiles[idx].last_server_version =
                            summary.server_version.clone();
                        app.remote_ui.profiles[idx].last_min_compatible_version =
                            summary.min_compatible_version.clone();
                        app.remote_ui.profiles[idx].lifecycle_control_supported =
                            summary.lifecycle_control_supported;
                        app.remote_ui
                            .reconnect_states
                            .entry(target_id.clone())
                            .or_default()
                            .reset();
                        app.bump_reconnect_generation(&target_id);
                        app.remote_ui
                            .last_probe
                            .insert(target_id.clone(), summary.clone());
                        app.remote_ui.migration_report =
                            Some(RemoteMigrationReport::from_probe_result(
                                &app.remote_ui.profiles[idx],
                                RemoteMigrationOutcome::Migrated,
                                Some(summary.detail.clone()),
                            ));
                        app.remote_ui.notice = Some(summary.detail);
                        if let Err(save_err) = save_remote_profiles(&app.remote_ui.profiles) {
                            crate::logging::warn(
                                "remote",
                                &format!(
                                    "persist probe success failed: {}",
                                    redact_remote_text(&save_err)
                                ),
                            );
                        }
                    }
                    Err(raw_error) => {
                        let safe_error = redact_remote_text(&raw_error);
                        let retry_delay = app
                            .remote_ui
                            .reconnect_states
                            .entry(target_id.clone())
                            .or_default()
                            .record_failure(safe_error.clone());
                        app.remote_ui.profiles[idx].status = if retry_delay.is_some() {
                            RemoteConnectionStatus::Reconnecting
                        } else {
                            RemoteConnectionStatus::CircuitOpen
                        };
                        app.remote_ui.profiles[idx].last_error = Some(safe_error.clone());
                        app.remote_ui.last_probe.remove(&target_id);
                        app.remote_ui.migration_report =
                            Some(RemoteMigrationReport::from_probe_result(
                                &app.remote_ui.profiles[idx],
                                RemoteMigrationOutcome::Failed,
                                Some(safe_error.clone()),
                            ));
                        app.remote_ui.error = Some(safe_error);
                        if let Err(save_err) = save_remote_profiles(&app.remote_ui.profiles) {
                            crate::logging::warn(
                                "remote",
                                &format!(
                                    "persist probe failure failed: {}",
                                    redact_remote_text(&save_err)
                                ),
                            );
                        }
                        if let Some(delay) = retry_delay {
                            app.schedule_remote_reconnect(target_id, delay, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn schedule_remote_reconnect(
        &mut self,
        profile_id: String,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        let generation = self.bump_reconnect_generation(&profile_id);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app
                    .remote_ui
                    .reconnect_generations
                    .get(&profile_id)
                    .copied()
                    != Some(generation)
                {
                    return;
                }
                let should_retry = app
                    .remote_ui
                    .profiles
                    .iter()
                    .find(|item| item.id == profile_id)
                    .is_some_and(|item| item.status == RemoteConnectionStatus::Reconnecting);
                if should_retry && !app.remote_ui.testing_profiles.contains(&profile_id) {
                    app.test_remote_profile_connection(&profile_id, cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn disconnect_remote_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.bump_remote_generation(profile_id);
        self.bump_reconnect_generation(profile_id);
        self.remote_ui.testing_profiles.remove(profile_id);
        if let Some(rc) = self.remote_ui.reconnect_states.get_mut(profile_id) {
            rc.reset();
        }
        if let Some(slot) = self
            .remote_ui
            .profiles
            .iter_mut()
            .find(|item| item.id == profile_id)
        {
            slot.status = RemoteConnectionStatus::Disconnected;
            slot.last_error = None;
        }
        if self
            .active_remote_profile
            .as_ref()
            .is_some_and(|profile| profile.id == profile_id)
        {
            // 严禁静默回退本地：断开当前活动远程传输后进入错误态，需用户显式切回本地或重连。
            self.host.shutdown_kernel();
            self.kernel = None;
            self.sync_relay_kernel_slot();
            if let Some(scheduler) = &self.automation_scheduler {
                scheduler.set_kernel(None);
            }
            self.worktree_service.kernel_slot().set(None);
            self.kernel_status =
                KernelStatus::Error("已断开远程工作区连接（未回落到本地）".to_owned());
        }
        if let Err(error) = save_remote_profiles(&self.remote_ui.profiles) {
            self.remote_ui.error = Some(redact_remote_text(&error));
        } else {
            self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
                "已断开远程设备并取消自动重连。".to_owned()
            } else {
                "Disconnected remote device and cancelled auto-reconnect.".to_owned()
            });
        }
        cx.notify();
    }

    pub(in crate::app) fn activate_remote_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .remote_ui
            .profiles
            .iter()
            .find(|item| item.id == profile_id)
            .cloned()
        else {
            return;
        };
        let workspace_identity = match profile.workspace_identity() {
            Ok(identity) => identity,
            Err(error) => {
                self.remote_ui.error = Some(redact_remote_text(&error));
                cx.notify();
                return;
            }
        };
        self.bump_reconnect_generation(profile_id);
        self.remote_ui.selected_profile_id = Some(profile.id.clone());
        self.workspace_menu_open = false;
        self.model_menu_open = false;
        self.workspace_onboarding = false;
        self.active_remote_profile = Some(profile.clone());
        self.host.set_remote_profile(Some(profile.clone()));
        self.workspace = PathBuf::from(&profile.remote_path);
        if let Ok(tab_key) = self.workspace_tabs.upsert_tab(
            Some(&workspace_identity),
            &profile.remote_path,
            Some("main"),
        ) {
            self.workspace_tab_profiles
                .insert(tab_key.clone(), profile.clone());
            let _ = self.workspace_tabs.set_active_tab("main", &tab_key);
        }
        if let Some(service) = &self.automation_service {
            service.set_active_workspace(
                profile.remote_path.clone(),
                Some(workspace_identity.clone()),
            );
        }
        self.reset_workspace_session_and_panels(None, cx);
        self.kernel_status = KernelStatus::Starting;
        self.remote_ui.error = None;
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        self.remote_ui.notice = Some(if zh {
            format!(
                "正在连接远程工作区「{}」（{workspace_identity}）。",
                profile.label
            )
        } else {
            format!(
                "Connecting to remote workspace \"{}\" ({workspace_identity}).",
                profile.label
            )
        });
        let markdown = format!(
            "# 正在连接远程工作区\n\n- 档案：`{}`（`{}`）\n- 身份：`{workspace_identity}`\n- 目标：`{}`\n- 路径：`{}`\n- 链路：`{DESKTOP_LINK_PROFILE}`",
            profile.label,
            profile.kind.display_label(zh),
            profile.endpoint_summary(),
            profile.remote_path,
        );
        self.set_markdown(&markdown, cx);
        self.start_kernel(cx);
        self.push_global_unread_badge(cx);
        cx.notify();
    }

    pub(in crate::app) fn deactivate_remote_profile(&mut self, cx: &mut Context<Self>) {
        if self.active_remote_profile.is_none() {
            return;
        }
        let local_workspace = self
            .workspaces
            .iter()
            .find(|path| crate::workspace::valid_workspace(path).is_some())
            .cloned()
            .unwrap_or_else(crate::kernel::default_workspace);
        self.active_remote_profile = None;
        self.host.set_remote_profile(None);
        self.workspace = local_workspace;
        let local_ws_path = self.workspace.to_string_lossy().into_owned();
        if let Ok(tab_key) = self
            .workspace_tabs
            .upsert_tab(None, &local_ws_path, Some("main"))
        {
            let _ = self.workspace_tabs.set_active_tab("main", &tab_key);
        }
        self.workspace_menu_open = false;
        self.model_menu_open = false;
        self.workspace_onboarding = false;
        self.reload_prompt_history();
        self.task_index = crate::task_index::load_task_index(&self.workspace);
        self.refresh_task_views();
        self.models = load_model_catalog();
        if let Some(service) = &self.automation_service {
            service.set_active_workspace(self.workspace.to_string_lossy().into_owned(), None);
        }
        self.reset_workspace_session_and_panels(None, cx);
        self.kernel_status = KernelStatus::Starting;
        self.remote_ui.error = None;
        self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
            "已切回本地工作区。".to_owned()
        } else {
            "Switched back to local workspace.".to_owned()
        });
        self.set_markdown("正在连接 Rust 内核…", cx);
        self.start_kernel(cx);
        self.push_global_unread_badge(cx);
        cx.notify();
    }

    pub(in crate::app) fn manual_reconnect_remote_profile(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.bump_reconnect_generation(profile_id);
        self.remote_ui
            .reconnect_states
            .entry(profile_id.to_owned())
            .or_default()
            .manual_reconnect();
        self.test_remote_profile_connection(profile_id, cx);
    }

    pub(in crate::app) fn copy_remote_bootstrap_command(
        &mut self,
        profile_id: &str,
        action: RemoteServeCommandKind,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self
            .remote_ui
            .profiles
            .iter()
            .find(|item| item.id == profile_id)
            .cloned()
        else {
            return;
        };
        if matches!(
            action,
            RemoteServeCommandKind::StopWait | RemoteServeCommandKind::Restart
        ) && !profile.lifecycle_control_supported
        {
            self.remote_ui.error = Some(if self.locale == crate::i18n::Locale::ZhCn {
                "远端版本低于 4.0.0 或未知，已禁用停止/重启命令。".to_owned()
            } else {
                "Stop/restart commands are disabled when remote version is below 4.0.0 or unknown."
                    .to_owned()
            });
            cx.notify();
            return;
        }
        let text = match build_remote_command_for_action(&profile, action) {
            Ok(spec) => {
                if profile.kind == RemoteTransportKind::Ssh
                    && action == RemoteServeCommandKind::StartDaemon
                {
                    match build_ssh_upgrade_guide(&profile) {
                        Ok(guide) => format!("{}\n\n{guide}", spec.format_for_display()),
                        Err(_) => spec.format_for_display(),
                    }
                } else {
                    spec.format_for_display()
                }
            }
            Err(error) => {
                self.remote_ui.error = Some(redact_remote_text(&error));
                cx.notify();
                return;
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.remote_ui.error = None;
        self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
            format!("已复制无 Node 依赖的「{}」命令。", action.label(true))
        } else {
            format!("Copied Node-free \"{}\" command.", action.label(false))
        });
        cx.notify();
    }

    pub(in crate::app) fn export_remote_migration_report(
        &mut self,
        profile_id: &str,
        cx: &mut Context<Self>,
    ) {
        let report = match self
            .remote_ui
            .migration_report
            .as_ref()
            .filter(|report| report.profile_id == profile_id)
            .cloned()
        {
            Some(existing) => existing,
            None => {
                let Some(profile) = self
                    .remote_ui
                    .profiles
                    .iter()
                    .find(|item| item.id == profile_id)
                else {
                    return;
                };
                let outcome = match profile.status {
                    RemoteConnectionStatus::Connected | RemoteConnectionStatus::Degraded => {
                        RemoteMigrationOutcome::Migrated
                    }
                    RemoteConnectionStatus::Error | RemoteConnectionStatus::CircuitOpen => {
                        RemoteMigrationOutcome::Failed
                    }
                    RemoteConnectionStatus::Disconnected
                    | RemoteConnectionStatus::Connecting
                    | RemoteConnectionStatus::Reconnecting => RemoteMigrationOutcome::Pending,
                };
                RemoteMigrationReport::from_probe_result(
                    profile,
                    outcome,
                    profile.last_error.clone(),
                )
            }
        };
        match report.to_redacted_json() {
            Ok(json) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.remote_ui.migration_report = Some(report);
                self.remote_ui.error = None;
                self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
                    "已复制脱敏后的远端迁移报告 JSON。".to_owned()
                } else {
                    "Copied redacted remote migration report JSON.".to_owned()
                });
            }
            Err(error) => {
                self.remote_ui.error = Some(redact_remote_text(&error));
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn discard_remote_migration_report(&mut self, cx: &mut Context<Self>) {
        self.remote_ui.migration_report = None;
        self.remote_ui.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
            "已放弃当前迁移报告。".to_owned()
        } else {
            "Discarded current migration report.".to_owned()
        });
        cx.notify();
    }

    pub(in crate::app) fn retry_remote_migration_report(&mut self, cx: &mut Context<Self>) {
        let Some(profile_id) = self
            .remote_ui
            .migration_report
            .as_ref()
            .map(|report| report.profile_id.clone())
        else {
            return;
        };
        self.manual_reconnect_remote_profile(&profile_id, cx);
    }
}
