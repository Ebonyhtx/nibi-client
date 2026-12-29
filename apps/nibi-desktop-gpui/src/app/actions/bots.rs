//! Bot 渠道管理与云配置/场景刷新动作（W3-04 / W3-05）。
//!
//! 所有动作挂载在独立的 `BotsCloudUi` 实体上，零修改 `NibiDesktopApp` 即可在阶段 1 完成审查，
//! Wave 3 整合阶段只需在 `app/state.rs` 挂载单一字段即可启用。

use crate::app::bots_view::{BotsCloudUi, ScenesUiStatus, pick_text};
use crate::app::*;
use crate::bots::{
    BotChannelConfig, BotChannelKind, BotDeliveryClient, FeishuRegion, build_bot_credential_ref,
    build_bot_signing_secret_ref, load_bot_channels_or_empty, mask_secret, save_bot_channels,
};
use crate::cloud_config::{
    ClientScenesStore, RecommendedScene, extract_recommended_scenes, normalize_cloud_origin,
};
use crate::http::CurlTransport;

fn bots_now_millis() -> i64 {
    now_millis() as i64
}

fn config_dir_or_err() -> Result<PathBuf, String> {
    crate::paths::ShellPaths::resolve()
        .map(|paths| paths.config_dir().to_path_buf())
        .ok_or_else(|| "无法解析用户目录（HOME/USERPROFILE 未设置）".to_owned())
}

fn read_input_trimmed(input: &Entity<TextareaState>, cx: &App) -> String {
    input.read(cx).value().trim().to_owned()
}

fn set_input_value(
    input: &Entity<TextareaState>,
    value: &str,
    window: &mut Window,
    cx: &mut Context<BotsCloudUi>,
) {
    input.update(cx, |state, cx| {
        state.set_value(value.to_owned(), window, cx)
    });
}

pub(in crate::app) fn generate_channel_id(
    kind: BotChannelKind,
    existing: &[BotChannelConfig],
) -> String {
    let prefix = kind.key();
    let mut seq = 1usize;
    loop {
        let candidate = format!("{prefix}-{seq}");
        if !existing.iter().any(|ch| ch.id == candidate) {
            return candidate;
        }
        seq += 1;
    }
}

pub(in crate::app) fn runtime_platform_label() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl BotsCloudUi {
    /// 启动加载：从 `<config_dir>/bot-channels.json` 与 `<config_dir>/client-scenes-cache.json`
    /// 读取已有数据（SWR 先行展示缓存，不阻塞 UI 启动）。
    pub(in crate::app) fn load_initial(&mut self, cx: &mut Context<Self>) {
        if let Some(paths) = crate::paths::ShellPaths::resolve() {
            let dir = paths.config_dir();
            self.channels = load_bot_channels_or_empty(dir);
            if let Ok(store) =
                ClientScenesStore::new(&self.endpoint_origin, Some(dir.to_path_buf()))
            {
                let swr = store.read_swr(bots_now_millis());
                self.cloud_scenes = swr.scenes;
                self.scenes_fetched_at_ms = swr.fetched_at_ms;
                self.scenes_content_hash = swr.content_hash;
                self.scenes_status = if !self.cloud_scenes.is_empty() && !swr.stale {
                    ScenesUiStatus::Ready
                } else if !self.cloud_scenes.is_empty() {
                    ScenesUiStatus::Stale
                } else {
                    ScenesUiStatus::Idle
                };
            }
        }
        self.loaded = true;
        cx.notify();
    }

    pub(in crate::app) fn recommended_scenes(
        &self,
        locale: crate::i18n::Locale,
    ) -> Vec<RecommendedScene> {
        extract_recommended_scenes(&self.cloud_scenes, locale)
    }

    /// 切换云端源地址时立即清空旧源内存态，防止跨源数据串用。
    #[expect(dead_code, reason = "待后续设置页接入云端源地址切换入口后调用")]
    pub(in crate::app) fn set_endpoint_origin(
        &mut self,
        endpoint_origin: String,
        cx: &mut Context<Self>,
    ) {
        let normalized = match normalize_cloud_origin(&endpoint_origin, false) {
            Ok(origin) => origin,
            Err(err) => {
                self.config_error = Some(err.message);
                cx.notify();
                return;
            }
        };
        if normalized == self.endpoint_origin {
            return;
        }
        self.endpoint_origin = normalized;
        self.cloud_scenes.clear();
        self.scenes_fetched_at_ms = None;
        self.scenes_content_hash = None;
        self.scenes_status = ScenesUiStatus::Idle;
        self.scenes_error = None;
        self.config_ttl_remaining_secs = None;
        self.config_stale = false;
        self.config_error = None;
        self.config_client = crate::cloud_config::ClientConfigClient::new();
        if let Some(paths) = crate::paths::ShellPaths::resolve()
            && let Ok(store) = ClientScenesStore::new(
                &self.endpoint_origin,
                Some(paths.config_dir().to_path_buf()),
            )
        {
            let swr = store.read_swr(bots_now_millis());
            self.cloud_scenes = swr.scenes;
            self.scenes_fetched_at_ms = swr.fetched_at_ms;
            self.scenes_content_hash = swr.content_hash;
            if !self.cloud_scenes.is_empty() {
                self.scenes_status = if swr.stale {
                    ScenesUiStatus::Stale
                } else {
                    ScenesUiStatus::Ready
                };
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn start_create_channel(
        &mut self,
        kind: BotChannelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggested_id = generate_channel_id(kind, &self.channels);
        self.creating_new = true;
        self.editing_id = None;
        self.confirm_delete_id = None;
        self.draft_kind = kind;
        self.draft_region = FeishuRegion::Feishu;
        self.draft_enabled = false;
        self.draft_allow_group_threads = true;
        self.draft_allow_loopback_http = false;
        self.error = None;
        self.notice = None;
        set_input_value(&self.name_input, "", window, cx);
        set_input_value(&self.app_id_input, "", window, cx);
        set_input_value(&self.chat_id_input, "", window, cx);
        set_input_value(&self.webhook_url_input, "", window, cx);
        set_input_value(&self.auth_header_input, "", window, cx);
        set_input_value(
            &self.credential_ref_input,
            &build_bot_credential_ref(&suggested_id),
            window,
            cx,
        );
        set_input_value(
            &self.signing_secret_ref_input,
            &build_bot_signing_secret_ref(&suggested_id),
            window,
            cx,
        );
        set_input_value(&self.secret_preview_input, "", window, cx);
        cx.notify();
    }

    pub(in crate::app) fn start_edit_channel(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ch) = self.channels.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        self.creating_new = false;
        self.editing_id = Some(ch.id.clone());
        self.confirm_delete_id = None;
        self.draft_kind = ch.kind;
        self.draft_region = ch.region;
        self.draft_enabled = ch.enabled;
        self.draft_allow_group_threads = ch.allow_group_threads;
        self.draft_allow_loopback_http = ch.allow_loopback_http;
        self.error = None;
        self.notice = None;
        set_input_value(&self.name_input, &ch.name, window, cx);
        set_input_value(
            &self.app_id_input,
            ch.app_id.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_input_value(
            &self.chat_id_input,
            ch.default_chat_id.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_input_value(
            &self.webhook_url_input,
            ch.webhook_url.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_input_value(
            &self.auth_header_input,
            ch.auth_header_name.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_input_value(
            &self.credential_ref_input,
            ch.credential_ref.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_input_value(
            &self.signing_secret_ref_input,
            ch.signing_secret_ref.as_deref().unwrap_or(""),
            window,
            cx,
        );
        // 绝不回填明文密钥，只留空等待可选更新脱敏提示。
        set_input_value(&self.secret_preview_input, "", window, cx);
        cx.notify();
    }

    pub(in crate::app) fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.creating_new = false;
        self.editing_id = None;
        self.error = None;
        cx.notify();
    }

    pub(in crate::app) fn set_draft_kind(&mut self, kind: BotChannelKind, cx: &mut Context<Self>) {
        self.draft_kind = kind;
        cx.notify();
    }

    pub(in crate::app) fn set_draft_region(
        &mut self,
        region: FeishuRegion,
        cx: &mut Context<Self>,
    ) {
        self.draft_region = region;
        cx.notify();
    }

    pub(in crate::app) fn save_draft_channel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = match &self.editing_id {
            Some(existing) => existing.clone(),
            None => generate_channel_id(self.draft_kind, &self.channels),
        };
        let existing_hint = self
            .channels
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.secret_hint.clone());
        let raw_preview = read_input_trimmed(&self.secret_preview_input, cx);
        let secret_hint = if raw_preview.is_empty() {
            existing_hint
        } else {
            Some(mask_secret(&raw_preview))
        };
        // 安全红线：保存后立即清空临时密钥输入框，绝不驻留内存或落盘明文。
        set_input_value(&self.secret_preview_input, "", window, cx);

        let opt = |input: &Entity<TextareaState>| {
            let val = read_input_trimmed(input, cx);
            (!val.is_empty()).then_some(val)
        };
        let candidate = BotChannelConfig {
            id: id.clone(),
            name: read_input_trimmed(&self.name_input, cx),
            kind: self.draft_kind,
            enabled: self.draft_enabled,
            region: self.draft_region,
            app_id: (self.draft_kind == BotChannelKind::FeishuLark)
                .then(|| opt(&self.app_id_input))
                .flatten(),
            default_chat_id: opt(&self.chat_id_input),
            webhook_url: (self.draft_kind != BotChannelKind::Telegram)
                .then(|| opt(&self.webhook_url_input))
                .flatten(),
            auth_header_name: (self.draft_kind == BotChannelKind::Webhook)
                .then(|| opt(&self.auth_header_input))
                .flatten(),
            credential_ref: matches!(
                self.draft_kind,
                BotChannelKind::FeishuLark | BotChannelKind::Telegram
            )
            .then(|| opt(&self.credential_ref_input))
            .flatten(),
            signing_secret_ref: matches!(
                self.draft_kind,
                BotChannelKind::FeishuLark | BotChannelKind::WeCom | BotChannelKind::Webhook
            )
            .then(|| opt(&self.signing_secret_ref_input))
            .flatten(),
            secret_hint,
            allow_group_threads: self.draft_allow_group_threads,
            allow_loopback_http: self.draft_allow_loopback_http,
            updated_at_ms: bots_now_millis(),
        };

        if let Err(err) = candidate.validate() {
            self.error = Some(err.message);
            cx.notify();
            return;
        }
        let dir = match config_dir_or_err() {
            Ok(dir) => dir,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };
        let mut next = self.channels.clone();
        if let Some(pos) = next.iter().position(|ch| ch.id == id) {
            next[pos] = candidate;
        } else {
            next.push(candidate);
        }
        if let Err(err) = save_bot_channels(&dir, &next) {
            self.error = Some(err.message);
            cx.notify();
            return;
        }
        self.channels = next;
        self.creating_new = false;
        self.editing_id = None;
        self.error = None;
        self.notice = Some(format!("已保存 Bot 渠道：{id}"));
        cx.notify();
    }

    pub(in crate::app) fn toggle_channel_enabled(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(pos) = self.channels.iter().position(|ch| ch.id == id) else {
            return;
        };
        let mut next = self.channels.clone();
        next[pos].enabled = !next[pos].enabled;
        next[pos].updated_at_ms = bots_now_millis();
        if let Err(err) = next[pos].validate() {
            self.error = Some(err.message);
            cx.notify();
            return;
        }
        let dir = match config_dir_or_err() {
            Ok(dir) => dir,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };
        if let Err(err) = save_bot_channels(&dir, &next) {
            self.error = Some(err.message);
            cx.notify();
            return;
        }
        self.channels = next;
        self.error = None;
        self.notice = Some(format!(
            "渠道 {id} 已{}",
            if self.channels[pos].enabled {
                "启用"
            } else {
                "停用"
            }
        ));
        cx.notify();
    }

    pub(in crate::app) fn request_delete_channel(&mut self, id: &str, cx: &mut Context<Self>) {
        self.confirm_delete_id = Some(id.to_owned());
        self.error = None;
        cx.notify();
    }

    pub(in crate::app) fn cancel_delete_channel(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete_id = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_delete_channel(&mut self, id: &str, cx: &mut Context<Self>) {
        let dir = match config_dir_or_err() {
            Ok(dir) => dir,
            Err(err) => {
                self.error = Some(err);
                cx.notify();
                return;
            }
        };
        let next: Vec<BotChannelConfig> = self
            .channels
            .iter()
            .filter(|ch| ch.id != id)
            .cloned()
            .collect();
        if let Err(err) = save_bot_channels(&dir, &next) {
            self.error = Some(err.message);
            cx.notify();
            return;
        }
        self.channels = next;
        self.confirm_delete_id = None;
        if self.editing_id.as_deref() == Some(id) {
            self.editing_id = None;
        }
        self.error = None;
        self.notice = Some(format!("已删除 Bot 渠道：{id}"));
        cx.notify();
    }

    pub(in crate::app) fn test_deliver_channel(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.testing_id.is_some() {
            return;
        }
        let Some(channel) = self.channels.iter().find(|ch| ch.id == id).cloned() else {
            return;
        };
        self.testing_id = Some(id.to_owned());
        self.error = None;
        self.notice = None;
        let target_id = id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let ref_key = match channel.kind {
                        BotChannelKind::Webhook => channel.signing_secret_ref.as_deref(),
                        // 飞书/Lark 走 Webhook 时需要签名密钥，走 OpenAPI 时才需要 tenant token。
                        BotChannelKind::FeishuLark => {
                            if channel.webhook_url.is_some() {
                                channel.signing_secret_ref.as_deref()
                            } else {
                                channel.credential_ref.as_deref()
                            }
                        }
                        BotChannelKind::Telegram => channel.credential_ref.as_deref(),
                        BotChannelKind::WeCom => None,
                    };
                    let secret = match ref_key {
                        Some(key) => crate::credentials::load_credential(key)?,
                        None => None,
                    };
                    BotDeliveryClient::new(&CurlTransport)
                        .send_test_message(&channel, secret.as_deref(), bots_now_millis())
                        .map_err(|err| err.message)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            let _ = entity.update_in(cx, |ui, _window, cx| {
                ui.testing_id = None;
                match outcome {
                    Ok(res) => {
                        ui.error = None;
                        ui.notice =
                            Some(format!("测试投递成功（{target_id}，HTTP {}）", res.status));
                    }
                    Err(err) => {
                        ui.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn refresh_cloud_scenes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scenes_status == ScenesUiStatus::Refreshing {
            return;
        }
        let origin = self.endpoint_origin.clone();
        let app_version = env!("CARGO_PKG_VERSION").to_owned();
        let platform = runtime_platform_label();
        let cache_dir = crate::paths::ShellPaths::resolve().map(|p| p.config_dir().to_path_buf());
        let mut cfg_client = self.config_client.clone();
        self.scenes_status = ScenesUiStatus::Refreshing;
        self.scenes_error = None;
        self.config_error = None;
        let expected_origin = origin.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let now = bots_now_millis();
                    let scenes_res = ClientScenesStore::new(&origin, cache_dir)
                        .and_then(|mut store| store.refresh(&CurlTransport, now));
                    let cfg_res = cfg_client.get_snapshot(
                        &CurlTransport,
                        &origin,
                        &app_version,
                        &platform,
                        now,
                        true,
                    );
                    let ttl_key = cfg_client.build_url(&origin, &app_version, &platform).ok();
                    let ttl = ttl_key
                        .as_deref()
                        .and_then(|k| cfg_client.ttl_remaining_secs(k, now));
                    (scenes_res, cfg_res, cfg_client, ttl)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            let _ = entity.update_in(cx, |ui, _window, cx| {
                // 请求期间若用户切换了源地址，丢弃旧源结果防止串源。
                if ui.endpoint_origin != expected_origin {
                    return;
                }
                let (scenes_res, cfg_res, updated_cfg_client, ttl) = result;
                ui.config_client = updated_cfg_client;
                match scenes_res {
                    Ok(outcome) => {
                        ui.cloud_scenes = outcome.scenes;
                        ui.scenes_fetched_at_ms = Some(outcome.fetched_at_ms);
                        ui.scenes_content_hash = Some(outcome.content_hash);
                        ui.scenes_status = ScenesUiStatus::Ready;
                        ui.scenes_error = None;
                    }
                    Err(err) => {
                        ui.scenes_status = if ui.cloud_scenes.is_empty() {
                            ScenesUiStatus::Error
                        } else {
                            ScenesUiStatus::Stale
                        };
                        ui.scenes_error = Some(err.message);
                    }
                }
                match cfg_res {
                    Ok(cfg) => {
                        ui.config_stale = cfg.stale;
                        ui.config_error = cfg.error;
                        ui.config_ttl_remaining_secs = ttl;
                    }
                    Err(err) => {
                        ui.config_stale = true;
                        ui.config_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn scenes_empty_hint(locale: crate::i18n::Locale) -> &'static str {
        pick_text(locale, "暂无推荐场景", "No recommended scenes yet")
    }
}

#[cfg(test)]
mod tests {
    use super::{generate_channel_id, runtime_platform_label};
    use crate::bots::{BotChannelConfig, BotChannelKind, FeishuRegion};

    #[test]
    fn generates_unique_channel_ids_and_platform_label() {
        let mut channels = Vec::new();
        let first = generate_channel_id(BotChannelKind::Webhook, &channels);
        assert_eq!(first, "webhook-1");
        channels.push(BotChannelConfig {
            id: first,
            name: "One".to_owned(),
            kind: BotChannelKind::Webhook,
            enabled: false,
            region: FeishuRegion::Feishu,
            app_id: None,
            default_chat_id: None,
            webhook_url: None,
            auth_header_name: None,
            credential_ref: None,
            signing_secret_ref: None,
            secret_hint: None,
            allow_group_threads: true,
            allow_loopback_http: false,
            updated_at_ms: 0,
        });
        assert_eq!(
            generate_channel_id(BotChannelKind::Webhook, &channels),
            "webhook-2"
        );
        assert!(runtime_platform_label().contains('-'));
    }
}
