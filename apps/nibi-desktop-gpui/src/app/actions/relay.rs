//! 手机远控 Relay V2 交互动作与生命周期编排（W3-03）。
//!
//! 约束：
//! - 严禁为手机远控另起 Agent、Local Host 或 `nibi-rs` 内核进程；
//! - 所有 JWT/一次性 token 读取仅通过既有 `crate::project_sync::load_access_token()`，
//!   HTTP 401 仅置 `auth-required` 并停机，不触发全局登出；
//! - 日志统一走 `crate::logging::*` 并使用脱敏摘要，绝不写入完整 token/JWT。

use std::time::Duration;

use crate::app::*;
use crate::http::CurlTransport;
use crate::qr_code;
use crate::relay_v2::{
    RELAY_REMOTE_URL_OVERRIDE_ENV, RedactedToken, RelayAuthGate, RelayConnectionState, RelayError,
    RelayHttpClient, RelayLinkSemantics, RelayPairingSession, RelayPumpConfig, RelayPumpEvent,
    RelayRpcHandler, RelayWsPump, cleanup_expired_pairing, redact_ws2_url,
};
use crate::share::{DEFAULT_API_ORIGIN, DEFAULT_SHARE_ORIGIN};

/// 解析本机设备名（仅用于展示与 `auth_init.meta.name` 提示）。
fn resolve_relay_hostname() -> String {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "NIBI Desktop".to_owned()
}

/// 复用既有 `onboarding_record::ensure_device_mid` 获取稳定机器 ID；失败时生成 CSPRNG 临时 ID。
fn resolve_relay_device_mid() -> Result<String, String> {
    if let Some(paths) = crate::paths::ShellPaths::resolve() {
        let mid = crate::onboarding_record::ensure_device_mid(paths.config_dir());
        if !mid.trim().is_empty() {
            return Ok(mid);
        }
    }
    crate::relay_v2::generate_device_sid().map_err(|error| error.to_string())
}

/// 解析手机端 `/remote/v4` 页面 origin（支持 `NIBI_WEB_REMOTE_CONTROL_URL` 调试覆盖）。
fn resolve_relay_web_origin() -> String {
    if let Ok(raw) = std::env::var(RELAY_REMOTE_URL_OVERRIDE_ENV) {
        let trimmed = raw.trim();
        if let Ok(parsed) = url::Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
        {
            return parsed.origin().ascii_serialization();
        }
    }
    DEFAULT_SHARE_ORIGIN.to_owned()
}

fn serialize_outbound_kernel_event(event: crate::kernel::KernelEvent) -> Option<Value> {
    let profile = RelayLinkSemantics::WebRemoteReplayable.as_str();
    match event {
        crate::kernel::KernelEvent::Frame {
            topic,
            subscription_id,
            from_seq,
            to_seq,
            payload,
        } => Some(serde_json::json!({
            "kind": "kernel.frame",
            "payload": {
                "profile": profile,
                "topic": topic,
                "subscriptionId": subscription_id,
                "fromSeq": from_seq,
                "toSeq": to_seq,
                "payload": payload,
            }
        })),
        crate::kernel::KernelEvent::Lifecycle {
            session_id,
            payload,
        } => Some(serde_json::json!({
            "kind": "kernel.lifecycle",
            "payload": {
                "profile": profile,
                "sessionId": session_id,
                "payload": payload,
            }
        })),
        crate::kernel::KernelEvent::StorageState { phase, error_code } => Some(serde_json::json!({
            "kind": "kernel.storage",
            "payload": {
                "profile": profile,
                "phase": phase,
                "errorCode": error_code,
            }
        })),
        // 过滤高频遥测、CUA 原始观测与退出噪音，避免占满手机 ws2 带宽。
        crate::kernel::KernelEvent::Telemetry { .. }
        | crate::kernel::KernelEvent::CuaOperation { .. }
        | crate::kernel::KernelEvent::CuaPermissionObservation { .. }
        | crate::kernel::KernelEvent::Exited(_) => None,
    }
}

impl NibiDesktopApp {
    /// 将当前窗口活动 `KernelClient` 同步写入 `RelayWsPump` 共享槽，防止切换工作区或重启内核后仍持旧句柄。
    pub(in crate::app) fn sync_relay_kernel_slot(&self) {
        *self
            .relay_kernel_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.kernel.clone();
    }

    /// 打开手机远控配对弹窗并刷新本机元信息/登录态门禁。
    pub(in crate::app) fn open_relay_dialog(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.dialog_open = true;
        self.relay_v2.last_error = None;
        self.relay_v2.device_name = resolve_relay_hostname();
        self.relay_v2.web_origin = resolve_relay_web_origin();
        if self.relay_v2.endpoint_origin.trim().is_empty() {
            self.relay_v2.endpoint_origin = DEFAULT_API_ORIGIN.to_owned();
        }
        self.account_credentials_present = crate::account::local_credentials_present();
        if !self.account_credentials_present {
            self.relay_v2.stop_pump();
            self.relay_v2.auth_gate = RelayAuthGate::AuthRequired {
                reason: "未检测到 NIBI 登录凭据".to_owned(),
            };
            self.relay_v2.connection_state = RelayConnectionState::AuthRequired;
            self.relay_v2.pairing = None;
            self.relay_v2.qr_matrix = None;
        } else if matches!(self.relay_v2.auth_gate, RelayAuthGate::AuthRequired { .. }) {
            self.relay_v2.auth_gate = RelayAuthGate::Ready;
            self.relay_v2.connection_state = RelayConnectionState::Idle;
        }
        let now = now_millis();
        if cleanup_expired_pairing(&mut self.relay_v2.pairing, now) {
            self.relay_v2.qr_matrix = None;
        }
        if self.relay_v2.pairing.is_some() {
            self.schedule_relay_countdown_tick(cx);
        }
        cx.notify();
    }

    /// 关闭配对弹窗（保留后台已启动的远控连接与 attachment）。
    pub(in crate::app) fn close_relay_dialog(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.dialog_open = false;
        self.relay_v2.revoke_confirm_sid = None;
        cx.notify();
    }

    /// 启动 Relay V2 配对会话：校验登录态 -> 生成 CSPRNG 配对码与纯 Rust 二维码 -> 异步申请设备 SID/token。
    pub(in crate::app) fn start_relay_pairing(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.stop_pump();
        self.relay_v2.last_error = None;
        self.relay_v2.notice = None;
        self.relay_v2.revoke_confirm_sid = None;

        // 仅只读检查当前账号 JWT；缺失时严格进入 auth-required 门禁且零网络请求。
        let jwt_raw = match crate::project_sync::load_access_token() {
            Ok(token) => token,
            Err(reason) => {
                self.account_credentials_present = false;
                self.on_relay_http_401(reason, cx);
                return;
            }
        };
        let jwt = RedactedToken::new(jwt_raw);
        self.account_credentials_present = true;
        self.relay_v2.auth_gate = RelayAuthGate::Ready;

        let mid = match resolve_relay_device_mid() {
            Ok(mid) => mid,
            Err(error) => {
                self.relay_v2.last_error = Some(error);
                self.relay_v2.connection_state =
                    RelayConnectionState::Error("无法生成设备标识".to_owned());
                cx.notify();
                return;
            }
        };
        let hostname = resolve_relay_hostname();
        let web_origin = resolve_relay_web_origin();
        let app_version = self.relay_v2.app_version.clone();
        let existing_sid = self.relay_v2.pairing.as_ref().map(|p| p.device_sid.clone());
        let now = now_millis();

        let session = match RelayPairingSession::create(
            &web_origin,
            &app_version,
            existing_sid,
            &mid,
            &hostname,
            now,
            self.relay_v2.pairing_ttl_ms,
        ) {
            Ok(session) => session,
            Err(error) => {
                self.relay_v2.last_error = Some(error.to_string());
                self.relay_v2.connection_state = RelayConnectionState::Error(error.to_string());
                cx.notify();
                return;
            }
        };

        let matrix = match qr_code::encode_default(&session.qr_url) {
            Ok(matrix) => matrix,
            Err(error) => {
                self.relay_v2.last_error = Some(error.to_string());
                self.relay_v2.connection_state = RelayConnectionState::Error(error.to_string());
                cx.notify();
                return;
            }
        };

        crate::logging::info(
            "relay-v2",
            &format!(
                "创建配对会话（profile={}，零新建内核）：{}",
                RelayLinkSemantics::WebRemoteReplayable.as_str(),
                session.redacted_summary()
            ),
        );

        self.relay_v2.device_mid = mid.clone();
        self.relay_v2.device_name = hostname;
        self.relay_v2.web_origin = web_origin;
        self.relay_v2.pairing = Some(session);
        self.relay_v2.qr_matrix = Some(matrix);
        self.relay_v2.enabled = true;
        self.relay_v2.busy = true;
        self.relay_v2.connection_state = RelayConnectionState::Connecting;
        self.relay_v2.request_generation = self.relay_v2.request_generation.wrapping_add(1);
        let generation = self.relay_v2.request_generation;
        let endpoint = self.relay_v2.endpoint_origin.clone();
        let weak = self.self_weak.clone();

        self.schedule_relay_countdown_tick(cx);

        // 后台线程完成设备懒注册与一次性 role=device token 申请（复用 Reqwest/CurlTransport）。
        cx.spawn(async move |_, cx| {
            let (tx, rx) = smol::channel::bounded(1);
            let spawn_result = std::thread::Builder::new()
                .name("nibi-relay-v2-register".to_owned())
                .spawn(move || {
                    let transport = CurlTransport;
                    let client = RelayHttpClient::new(&transport, &endpoint);
                    let result = client.register_device(&jwt, &mid).and_then(|record| {
                        let issued = client.issue_token(&jwt, "device")?;
                        Ok((record, issued, jwt))
                    });
                    let _ = tx.send_blocking(result);
                });
            if let Err(error) = spawn_result {
                let msg = format!("启动 Relay 注册线程失败：{error}");
                cx.update(|cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |app, cx| {
                            if app.relay_v2.request_generation != generation {
                                return;
                            }
                            app.relay_v2.busy = false;
                            app.relay_v2.last_error = Some(msg.clone());
                            app.relay_v2.connection_state = RelayConnectionState::Error(msg);
                            cx.notify();
                        });
                    }
                });
                return;
            }
            let Ok(outcome) = rx.recv().await else {
                return;
            };
            cx.update(|cx| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |app, cx| {
                        app.on_relay_register_finished(generation, outcome, cx);
                    });
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn on_relay_register_finished(
        &mut self,
        generation: u64,
        outcome: Result<
            (
                crate::relay_v2::RelayDeviceRecord,
                crate::relay_v2::RelayIssuedToken,
                RedactedToken,
            ),
            RelayError,
        >,
        cx: &mut Context<Self>,
    ) {
        if self.relay_v2.request_generation != generation || self.window_closing {
            return;
        }
        self.relay_v2.busy = false;
        let now = now_millis();
        match outcome {
            Ok((record, issued, jwt)) => {
                self.relay_v2.stop_pump();
                self.relay_v2.reconnect_policy.on_auth_or_pair_ack(now);
                let web_origin = self.relay_v2.web_origin.clone();
                let app_version = self.relay_v2.app_version.clone();
                let hostname = self.relay_v2.device_name.clone();
                let mid = record.device_mid.clone();
                let ws_override_url = std::env::var(crate::relay_v2::RELAY_WS_OVERRIDE_ENV).ok();
                if let Some(session) = &mut self.relay_v2.pairing {
                    session.device_sid = record.device_sid.clone();
                    session.ephemeral_token = issued.token.clone();
                    if let Ok(updated_url) = crate::relay_v2::build_pairing_qr_url(
                        &web_origin,
                        &app_version,
                        &record.device_sid,
                        &mid,
                        &hostname,
                    ) {
                        session.qr_url = updated_url;
                        if let Ok(matrix) = qr_code::encode_default(&session.qr_url) {
                            self.relay_v2.qr_matrix = Some(matrix);
                        }
                    }
                    if let Ok(ws_url) = crate::relay_v2::build_ws2_url(
                        &self.relay_v2.endpoint_origin,
                        &session.ephemeral_token,
                        &mid,
                        ws_override_url.as_deref(),
                    ) {
                        crate::logging::info(
                            "relay-v2",
                            &format!("已获取一次性 ws2 连接地址：{}", redact_ws2_url(&ws_url)),
                        );
                    }
                }

                // 严格复用当前窗口既有的 Arc<KernelClient>（经共享槽动态重绑定，避免切换工作区或重启内核后仍持旧句柄）。
                self.sync_relay_kernel_slot();
                let kernel_slot = self.relay_kernel_slot.clone();
                let rpc_handler: RelayRpcHandler = std::sync::Arc::new(move |method, params| {
                    let existing_kernel = kernel_slot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone();
                    let Some(client) = existing_kernel.as_ref() else {
                        return Err("当前桌面窗口尚未连接内核".to_owned());
                    };
                    client.call_rpc(method, params)
                });

                // 仅转发当前活动内核世代的 Frame / Lifecycle / StorageState，通过有界通道防止慢手机反压桌面主链。
                let host_events = self.host.subscribe_events();
                let (kernel_tx, kernel_rx) = smol::channel::bounded::<Value>(256);
                let weak_forward = self.self_weak.clone();
                cx.spawn(async move |_, cx| {
                    while let Ok(host_event) = host_events.recv().await {
                        if kernel_tx.is_closed() {
                            break;
                        }
                        let mut alive = false;
                        let mut current_kernel_gen = 0u64;
                        cx.update(|cx| {
                            if let Some(entity) = weak_forward.upgrade() {
                                entity.read_with(cx, |app, _| {
                                    alive = !app.window_closing
                                        && app.relay_v2.request_generation == generation
                                        && !matches!(
                                            app.relay_v2.auth_gate,
                                            RelayAuthGate::AuthRequired { .. }
                                        );
                                    current_kernel_gen = app.kernel_generation;
                                });
                            }
                        });
                        if !alive {
                            break;
                        }
                        let crate::host::HostEvent::Kernel {
                            generation: ev_gen,
                            event,
                        } = host_event;
                        if ev_gen != current_kernel_gen {
                            continue;
                        }
                        if let Some(payload) = serialize_outbound_kernel_event(event) {
                            match kernel_tx.try_send(payload) {
                                Ok(()) | Err(smol::channel::TrySendError::Full(_)) => {}
                                Err(smol::channel::TrySendError::Closed(_)) => break,
                            }
                        }
                    }
                })
                .detach();

                let log_epoch = self
                    .relay_v2
                    .replay_cursor
                    .log_epoch
                    .clone()
                    .unwrap_or_else(|| {
                        crate::relay_v2::generate_device_sid()
                            .map(|id| format!("ep_{id}"))
                            .unwrap_or_else(|_| format!("ep_{}", record.device_sid))
                    });
                self.relay_v2.replay_cursor.log_epoch = Some(log_epoch.clone());

                let mut pump_config = RelayPumpConfig::new(
                    self.relay_v2.endpoint_origin.clone(),
                    record.device_sid.clone(),
                    mid,
                );
                pump_config.ws_override_url = ws_override_url;
                pump_config.jwt = Some(jwt);
                pump_config.initial_token = Some(issued.token);
                pump_config.device_name = hostname;
                pump_config.app_version = app_version;
                pump_config.log_epoch = log_epoch;
                pump_config.link_semantics = RelayLinkSemantics::WebRemoteReplayable;

                let (pump_handle, pump_events) =
                    RelayWsPump::start(pump_config, rpc_handler, kernel_rx);
                self.relay_v2.pump_handle = Some(pump_handle);
                self.relay_v2.connection_state = RelayConnectionState::Connecting;
                self.relay_v2.last_error = None;
                self.relay_v2.notice = Some("正在建立 Relay V2 安全长连接…".to_owned());

                let weak_pump = self.self_weak.clone();
                cx.spawn(async move |_, cx| {
                    let mut reconnect_attempt: u32 = 0;
                    while let Ok(event) = pump_events.recv().await {
                        let mut stop_loop = false;
                        cx.update(|cx| {
                            if let Some(entity) = weak_pump.upgrade() {
                                entity.update(cx, |app, cx| {
                                    if app.window_closing {
                                        app.relay_v2.stop_pump();
                                        stop_loop = true;
                                        return;
                                    }
                                    if app.relay_v2.request_generation != generation {
                                        stop_loop = true;
                                        return;
                                    }
                                    let now_ts = now_millis();
                                    match event {
                                        RelayPumpEvent::Connected => {
                                            reconnect_attempt = 0;
                                            app.relay_v2.last_error = None;
                                            if app.relay_v2.connection_state
                                                != RelayConnectionState::Paired
                                            {
                                                app.relay_v2.connection_state =
                                                    RelayConnectionState::WaitingTerminal;
                                            }
                                            app.relay_v2.notice =
                                                Some("已就绪，请使用手机扫码连接。".to_owned());
                                        }
                                        RelayPumpEvent::Paired {
                                            device_sid,
                                            terminal_sid,
                                        } => {
                                            reconnect_attempt = 0;
                                            app.relay_v2
                                                .reconnect_policy
                                                .on_auth_or_pair_ack(now_ts);
                                            app.relay_v2.last_error = None;
                                            app.relay_v2.connection_state =
                                                RelayConnectionState::Paired;
                                            app.relay_v2.notice = Some(
                                                "手机已连接（web-remote-replayable）。".to_owned(),
                                            );
                                            if let Some(t_sid) = terminal_sid {
                                                if let Some(existing) = app
                                                    .relay_v2
                                                    .paired_devices
                                                    .iter_mut()
                                                    .find(|d| d.terminal_sid == t_sid)
                                                {
                                                    existing.online = true;
                                                    existing.last_seen_ms = now_ts;
                                                } else {
                                                    app.relay_v2
                                                        .paired_devices
                                                        .push(crate::relay_v2::PairedDevice {
                                                        terminal_sid: t_sid,
                                                        name: "Mobile Browser".to_owned(),
                                                        platform: "web".to_owned(),
                                                        version: "v4".to_owned(),
                                                        paired_at_ms: now_ts,
                                                        last_seen_ms: now_ts,
                                                        online: true,
                                                        workspace_key: None,
                                                        remote_session_id: None,
                                                        link_semantics:
                                                            RelayLinkSemantics::WebRemoteReplayable,
                                                    });
                                                }
                                            }
                                            crate::logging::info(
                                                "relay-v2",
                                                &format!("设备 {device_sid} 已与手机终端完成配对"),
                                            );
                                        }
                                        RelayPumpEvent::Reconnecting { delay_ms, reason } => {
                                            if matches!(
                                                app.relay_v2.auth_gate,
                                                RelayAuthGate::AuthRequired { .. }
                                            ) {
                                                app.relay_v2.stop_pump();
                                                stop_loop = true;
                                                return;
                                            }
                                            app.relay_v2.last_error = Some(reason);
                                            app.relay_v2.connection_state =
                                                RelayConnectionState::Reconnecting {
                                                    attempt: reconnect_attempt,
                                                    next_retry_at_ms: now_ts
                                                        .saturating_add(delay_ms),
                                                    delay_ms,
                                                };
                                            reconnect_attempt = reconnect_attempt.saturating_add(1);
                                        }
                                        RelayPumpEvent::AuthRequired(reason) => {
                                            app.on_relay_http_401(reason, cx);
                                            stop_loop = true;
                                            return;
                                        }
                                        RelayPumpEvent::Kicked { retry_after_ms } => {
                                            if let Some(delay_ms) = retry_after_ms {
                                                app.relay_v2.last_error = Some(
                                                    "会话被新连接替换，正在冷却重试…".to_owned(),
                                                );
                                                app.relay_v2.connection_state =
                                                    RelayConnectionState::Reconnecting {
                                                        attempt: reconnect_attempt,
                                                        next_retry_at_ms: now_ts
                                                            .saturating_add(delay_ms),
                                                        delay_ms,
                                                    };
                                            } else {
                                                app.relay_v2.stop_pump();
                                                app.relay_v2.connection_state =
                                                    RelayConnectionState::Kicked;
                                                app.relay_v2.last_error = Some(
                                                    "60 秒内多次会话冲突，已停止自动重连。"
                                                        .to_owned(),
                                                );
                                                stop_loop = true;
                                            }
                                        }
                                        RelayPumpEvent::Error(reason) => {
                                            app.relay_v2.stop_pump();
                                            app.relay_v2.last_error = Some(reason.clone());
                                            app.relay_v2.connection_state =
                                                RelayConnectionState::Error(reason);
                                            stop_loop = true;
                                        }
                                        RelayPumpEvent::Disconnected => {
                                            app.relay_v2.pump_handle = None;
                                            if !matches!(
                                                app.relay_v2.connection_state,
                                                RelayConnectionState::AuthRequired
                                                    | RelayConnectionState::Kicked
                                                    | RelayConnectionState::Error(_)
                                            ) {
                                                app.relay_v2.connection_state =
                                                    RelayConnectionState::Idle;
                                            }
                                            stop_loop = true;
                                        }
                                    }
                                    cx.notify();
                                });
                            } else {
                                stop_loop = true;
                            }
                        });
                        if stop_loop {
                            break;
                        }
                    }
                })
                .detach();
                cx.notify();
            }
            Err(RelayError::AuthRequired(reason)) => {
                self.on_relay_http_401(reason, cx);
            }
            Err(error) => {
                let message = error.to_string();
                crate::logging::warn("relay-v2", &message);
                self.relay_v2.last_error = Some(message);
                self.relay_v2.connection_state =
                    self.relay_v2.reconnect_policy.next_network_retry(now);
                cx.notify();
            }
        }
    }

    /// 重新生成配对码与二维码（吊销旧代际在途请求）。
    pub(in crate::app) fn regenerate_relay_pairing(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.stop_pump();
        self.relay_v2.request_generation = self.relay_v2.request_generation.wrapping_add(1);
        self.relay_v2.pairing = None;
        self.relay_v2.qr_matrix = None;
        self.start_relay_pairing(cx);
    }

    /// 停止手机远控并释放全部短生命周期手机 attachment（不影响桌面 `desktop-continuous` 会话）。
    pub(in crate::app) fn stop_relay_pairing(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.request_generation = self.relay_v2.request_generation.wrapping_add(1);
        self.relay_v2.stop_pump();
        self.relay_v2.enabled = false;
        self.relay_v2.busy = false;
        self.relay_v2.pairing = None;
        self.relay_v2.qr_matrix = None;
        self.relay_v2.revoke_confirm_sid = None;
        self.relay_v2.copy_feedback_until_ms = None;
        self.relay_v2.attachments.clear();
        self.relay_v2.replay_cursor = crate::relay_v2::ReplayCursor::new();
        self.relay_v2.connection_state = RelayConnectionState::Idle;
        self.relay_v2.last_error = None;
        self.relay_v2.notice = Some("已停止手机远控，桌面会话不受影响。".to_owned());
        crate::logging::info(
            "relay-v2",
            "已停止手机远控并清理 web-remote-replayable attachments",
        );
        cx.notify();
    }

    /// 复制当前无凭据配对二维码链接到剪贴板。
    pub(in crate::app) fn copy_relay_pairing_url(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.relay_v2.pairing.as_ref().map(|p| p.qr_url.clone()) else {
            return;
        };
        if self
            .relay_v2
            .pairing
            .as_ref()
            .is_some_and(|p| p.is_expired(now_millis()))
        {
            self.relay_v2.last_error = Some("配对链接已过期，请先重新生成。".to_owned());
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.relay_v2.copy_feedback_until_ms = Some(now_millis().saturating_add(2_000));
        self.relay_v2.notice = Some("已复制配对链接（不含任何登录凭据）。".to_owned());
        cx.notify();
    }

    /// 触发某台已连接设备的断开/吊销内联确认。
    pub(in crate::app) fn request_revoke_relay_device(
        &mut self,
        terminal_sid: String,
        cx: &mut Context<Self>,
    ) {
        self.relay_v2.revoke_confirm_sid = Some(terminal_sid);
        cx.notify();
    }

    /// 取消吊销确认。
    pub(in crate::app) fn cancel_revoke_relay_device(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.revoke_confirm_sid = None;
        cx.notify();
    }

    /// 确认断开并吊销指定手机设备及其全部 `web-remote-replayable` attachment。
    pub(in crate::app) fn confirm_revoke_relay_device(
        &mut self,
        terminal_sid: String,
        cx: &mut Context<Self>,
    ) {
        self.relay_v2.request_generation = self.relay_v2.request_generation.wrapping_add(1);
        self.relay_v2.stop_pump();
        let removed_attachments = self.relay_v2.attachments.revoke_device(&terminal_sid);
        self.relay_v2
            .paired_devices
            .retain(|device| device.terminal_sid != terminal_sid);
        self.relay_v2.revoke_confirm_sid = None;
        if self.relay_v2.active_device_count() == 0 {
            self.relay_v2.enabled = false;
            self.relay_v2.connection_state = RelayConnectionState::Idle;
        }
        crate::logging::info(
            "relay-v2",
            &format!("已吊销手机设备 {terminal_sid}（释放 {removed_attachments} 个 attachment）"),
        );
        self.relay_v2.notice = Some("已断开并吊销该设备权限。".to_owned());
        cx.notify();
    }

    /// HTTP 401 门禁处理：立即停机并隐藏二维码，不触发桌面全局登出。
    pub(in crate::app) fn on_relay_http_401(&mut self, reason: String, cx: &mut Context<Self>) {
        let (state, _gate) = self.relay_v2.reconnect_policy.on_http_401();
        self.relay_v2.request_generation = self.relay_v2.request_generation.wrapping_add(1);
        self.relay_v2.stop_pump();
        self.relay_v2.enabled = false;
        self.relay_v2.busy = false;
        self.relay_v2.pairing = None;
        self.relay_v2.qr_matrix = None;
        self.relay_v2.attachments.clear();
        self.relay_v2.connection_state = state;
        self.relay_v2.auth_gate = RelayAuthGate::AuthRequired {
            reason: reason.clone(),
        };
        self.relay_v2.last_error = Some(reason);
        crate::logging::warn("relay-v2", "进入 auth-required 门禁，已停止自动重连");
        cx.notify();
    }

    /// 从登录门禁跳转至现有账号登录面板。
    pub(in crate::app) fn open_relay_login_from_gate(&mut self, cx: &mut Context<Self>) {
        self.relay_v2.dialog_open = false;
        self.account_panel_open = true;
        self.account_credentials_present = crate::account::local_credentials_present();
        cx.notify();
    }

    /// 启动 1 秒粒度的配对过期倒计时与自动清理循环（弹窗关闭或过期后自动退出）。
    fn schedule_relay_countdown_tick(&mut self, cx: &mut Context<Self>) {
        if self.relay_v2.countdown_ticking {
            return;
        }
        self.relay_v2.countdown_ticking = true;
        let weak = self.self_weak.clone();
        cx.spawn(async move |_, cx| {
            loop {
                smol::Timer::after(Duration::from_secs(1)).await;
                let mut keep_ticking = false;
                cx.update(|cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |app, cx| {
                            if app.window_closing {
                                app.relay_v2.countdown_ticking = false;
                                return;
                            }
                            let now = now_millis();
                            let expired = cleanup_expired_pairing(&mut app.relay_v2.pairing, now);
                            if expired {
                                app.relay_v2.qr_matrix = None;
                                app.relay_v2.notice =
                                    Some("配对二维码已过期，请点击「重新生成」。".to_owned());
                            }
                            if app
                                .relay_v2
                                .copy_feedback_until_ms
                                .is_some_and(|until| now >= until)
                            {
                                app.relay_v2.copy_feedback_until_ms = None;
                            }
                            keep_ticking = app.relay_v2.pairing.is_some()
                                && (app.relay_v2.dialog_open
                                    || app.relay_v2.copy_feedback_until_ms.is_some());
                            if !keep_ticking {
                                app.relay_v2.countdown_ticking = false;
                            }
                            cx.notify();
                        });
                    }
                });
                if !keep_ticking {
                    break;
                }
            }
        })
        .detach();
    }
}
