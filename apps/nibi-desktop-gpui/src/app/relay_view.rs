//! 自建中继（BYO-Relay）/ 局域网 / Tailscale 手机远控配对弹窗与设置分区视图。
//!
//! 设计与安全边界：
//! - 严格遵循 `DESIGN.md`（宣纸书案四主题 + `palette_with_contrast`、语义色、4px 间距、圆角嵌套、
//!   状态不止靠颜色区分、无装饰渐变）；
//! - 零内置官方默认中继域名，未配置自建中继 URL 时绝不后台发任何请求，并展示 `nibi-rs serve`
//!   自托管三步引导；
//! - 配对二维码通过 `crate::qr_code::QrMatrix` 原生 `div()` 水平游程合并网格直出，画布内固定
//!   纯白底（4 模块静区）与纯黑模块以保证深浅四主题下手机相机均可稳定扫码；
//! - 严守安全门禁：二维码仅编码用户填写的自建中继地址、路由提示与一次性 CSPRNG 配对票据，
//!   绝不明文暴露长期 JWT 或静态鉴权密钥；
//! - 明确标注手机链路为 `web-remote-replayable`（复用桌面既有 Host attachment，桌面保持
//!   `desktop-continuous`，零新建内核/Agent 进程）。

use crate::app::*;
use crate::qr_code::{self, QrMatrix};
use crate::relay_v2::{
    DEFAULT_PAIRING_TTL_MS, PairedDevice, RedactedToken, RelayAttachmentRegistry, RelayAuthGate,
    RelayConnectionState, RelayLinkSemantics, RelayPairingSession, RelayPumpHandle,
    RelayReconnectPolicy, ReplayCursor, build_byo_pairing_qr_url, byo_relay_web_origin,
};
use gpui_kit::component::StyledExt as _;

/// ISO/IEC 18004 标准 4 模块静区宽度。
pub(in crate::app) const QR_QUIET_ZONE_MODULES: usize = 4;

/// 自托管 `nibi-rs serve` 快速启动命令模板（供一键复制与三步引导展示）。
pub(in crate::app) const SELF_HOST_SERVE_COMMAND: &str =
    "nibi-rs serve start --host 0.0.0.0 --port 8787 --token <your-token>";

/// 手机远控 BYO-Relay V2 独立 UI 状态容器（挂载至 `NibiDesktopApp::relay_v2`）。
pub(in crate::app) struct RelayV2Ui {
    pub dialog_open: bool,
    pub enabled: bool,
    /// 用户显式填写的自建中继 / LAN / Tailscale URL；空串表示未配置（零后台请求）。
    pub endpoint_origin: String,
    pub web_origin: String,
    /// 可选自建中继鉴权 Token（仅驻留内存，绝不写入二维码 query 或日志）。
    pub auth_token: Option<RedactedToken>,
    /// 延迟初始化的输入框实体（保持 `RelayV2Ui::new()` 零参数兼容 `app/state.rs`）。
    pub relay_url_input: Option<Entity<TextareaState>>,
    pub relay_token_input: Option<Entity<InputState>>,
    pub app_version: String,
    pub device_mid: String,
    pub device_name: String,
    pub connection_state: RelayConnectionState,
    pub auth_gate: RelayAuthGate,
    pub pairing: Option<RelayPairingSession>,
    pub qr_matrix: Option<QrMatrix>,
    pub paired_devices: Vec<PairedDevice>,
    pub attachments: RelayAttachmentRegistry,
    pub replay_cursor: ReplayCursor,
    pub reconnect_policy: RelayReconnectPolicy,
    pub pump_handle: Option<RelayPumpHandle>,
    pub last_error: Option<String>,
    pub notice: Option<String>,
    pub copy_feedback_until_ms: Option<u64>,
    pub busy: bool,
    pub countdown_ticking: bool,
    pub revoke_confirm_sid: Option<String>,
    pub request_generation: u64,
    pub pairing_ttl_ms: u64,
}

impl Default for RelayV2Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RelayV2Ui {
    fn drop(&mut self) {
        self.stop_pump();
    }
}

impl RelayV2Ui {
    pub(in crate::app) fn new() -> Self {
        Self {
            dialog_open: false,
            enabled: false,
            endpoint_origin: String::new(),
            web_origin: String::new(),
            auth_token: None,
            relay_url_input: None,
            relay_token_input: None,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            device_mid: String::new(),
            device_name: "NIBI Desktop".to_owned(),
            connection_state: RelayConnectionState::Idle,
            auth_gate: RelayAuthGate::Ready,
            pairing: None,
            qr_matrix: None,
            paired_devices: Vec::new(),
            attachments: RelayAttachmentRegistry::new(),
            replay_cursor: ReplayCursor::new(),
            reconnect_policy: RelayReconnectPolicy::new(),
            pump_handle: None,
            last_error: None,
            notice: None,
            copy_feedback_until_ms: None,
            busy: false,
            countdown_ticking: false,
            revoke_confirm_sid: None,
            request_generation: 0,
            pairing_ttl_ms: DEFAULT_PAIRING_TTL_MS,
        }
    }

    pub(in crate::app) fn stop_pump(&mut self) {
        if let Some(handle) = self.pump_handle.take() {
            handle.stop();
        }
    }

    pub(in crate::app) fn has_blocking_overlay(&self) -> bool {
        self.dialog_open
    }

    pub(in crate::app) fn is_configured(&self) -> bool {
        !self.endpoint_origin.trim().is_empty()
    }

    pub(in crate::app) fn active_device_count(&self) -> usize {
        self.paired_devices.iter().filter(|d| d.online).count()
    }

    /// 供视觉回归快照套件注入纯本地 BYO-Relay 配置与一次性 CSPRNG 配对二维码演示状态（零网络请求）。
    pub fn apply_demo_byo_relay_state(&mut self, relay_url: &str, token_hint: Option<&str>) {
        self.stop_pump();
        let trimmed = relay_url.trim();
        self.endpoint_origin = trimmed.to_owned();
        self.web_origin = byo_relay_web_origin(trimmed).unwrap_or_else(|_| trimmed.to_owned());
        self.auth_token = token_hint
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(RedactedToken::new);
        self.device_name = "Folio-Workstation".to_owned();
        self.device_mid = "mid-demo-tailscale-01".to_owned();
        self.auth_gate = RelayAuthGate::Ready;
        self.last_error = None;
        self.notice = None;
        self.enabled = true;
        self.dialog_open = true;
        self.connection_state = RelayConnectionState::WaitingTerminal;
        let now = now_millis();
        let ticket = "K7M4P9X2";
        if let Ok(qr_url) = build_byo_pairing_qr_url(
            trimmed,
            &self.app_version,
            "dev_byo_demo",
            &self.device_mid,
            &self.device_name,
            ticket,
        ) && let Ok(matrix) = qr_code::encode_default(&qr_url)
        {
            self.pairing = Some(RelayPairingSession {
                pairing_code: ticket.to_owned(),
                device_sid: "dev_byo_demo".to_owned(),
                device_mid: self.device_mid.clone(),
                device_name: self.device_name.clone(),
                ephemeral_token: self
                    .auth_token
                    .clone()
                    .unwrap_or_else(|| RedactedToken::new("ephem_demo_csprng_token")),
                qr_url,
                created_at_ms: now,
                expires_at_ms: now.saturating_add(DEFAULT_PAIRING_TTL_MS),
            });
            self.qr_matrix = Some(matrix);
        }
        self.paired_devices = vec![PairedDevice {
            terminal_sid: "term_tailscale_pixel".to_owned(),
            name: "Pixel 9 · NIBI-GO (Tailscale)".to_owned(),
            platform: "android".to_owned(),
            version: self.app_version.clone(),
            paired_at_ms: now.saturating_sub(120_000),
            last_seen_ms: now.saturating_sub(4_000),
            online: true,
            workspace_key: Some("~/workspace/nibi-client".to_owned()),
            remote_session_id: Some("rs_demo_1".to_owned()),
            link_semantics: RelayLinkSemantics::WebRemoteReplayable,
        }];
    }
}

fn is_zh(locale: crate::i18n::Locale) -> bool {
    crate::i18n::to_zh_or_en_locale(locale) == crate::i18n::Locale::ZhCn
}

fn zh_en<'a>(locale: crate::i18n::Locale, zh: &'a str, en: &'a str) -> &'a str {
    if is_zh(locale) { zh } else { en }
}

/// 选择整数像素模块边长，使含 4 模块静区的二维码在 196–256px 区间保持锐利无抗锯齿模糊。
pub(in crate::app) fn qr_cell_size_px(matrix_size: usize) -> f32 {
    let total_modules = matrix_size.saturating_add(QR_QUIET_ZONE_MODULES.saturating_mul(2));
    if total_modules == 0 {
        return 4.0;
    }
    let floored = (240.0 / (total_modules as f32)).floor();
    floored.clamp(3.0, 8.0)
}

/// 对单行二维码模块做水平游程合并（RLE），显著减少 GPUI `div()` 节点数并消除模块间细缝。
pub(in crate::app) fn qr_row_runs(matrix: &QrMatrix, y: usize) -> Vec<(bool, usize)> {
    let mut runs = Vec::new();
    if matrix.size == 0 || y >= matrix.size {
        return runs;
    }
    let mut current = matrix.get(0, y);
    let mut count = 1usize;
    for x in 1..matrix.size {
        let next = matrix.get(x, y);
        if next == current {
            count += 1;
        } else {
            runs.push((current, count));
            current = next;
            count = 1;
        }
    }
    runs.push((current, count));
    runs
}

/// 格式化剩余倒计时为 `MM:SS`。
pub(in crate::app) fn format_countdown(remaining_secs: u64) -> String {
    let mins = remaining_secs / 60;
    let secs = remaining_secs % 60;
    format!("{mins:02}:{secs:02}")
}

/// 将 Relay 连接状态映射为 `(可读文本, 语义颜色)`，严格遵循不止靠颜色传达状态。
fn status_meta(
    configured: bool,
    state: &RelayConnectionState,
    auth_gate: &RelayAuthGate,
    palette: theme::Palette,
    locale: crate::i18n::Locale,
) -> (String, u32) {
    if !configured {
        return (
            zh_en(locale, "未配置自建中继", "Not configured").to_owned(),
            palette.ink_subtle,
        );
    }
    if matches!(auth_gate, RelayAuthGate::AuthRequired { .. }) {
        return (
            zh_en(locale, "鉴权凭证无效", "Token rejected").to_owned(),
            palette.error,
        );
    }
    match state {
        RelayConnectionState::Idle => (
            zh_en(locale, "已配置 · 待启动", "Configured · idle").to_owned(),
            palette.ink_subtle,
        ),
        RelayConnectionState::Connecting => (
            zh_en(locale, "连接自建中继中…", "Connecting to relay…").to_owned(),
            palette.primary,
        ),
        RelayConnectionState::Authenticating => (
            zh_en(locale, "鉴权中…", "Authenticating…").to_owned(),
            palette.primary,
        ),
        RelayConnectionState::WaitingTerminal => (
            zh_en(locale, "等待手机扫码", "Waiting for phone").to_owned(),
            palette.primary,
        ),
        RelayConnectionState::Paired => (
            zh_en(locale, "已配对在线", "Paired & online").to_owned(),
            palette.success,
        ),
        RelayConnectionState::Reconnecting { attempt, .. } => (
            if is_zh(locale) {
                format!("重连中（第 {} 次）", attempt.saturating_add(1))
            } else {
                format!("Reconnecting (#{})", attempt.saturating_add(1))
            },
            palette.primary,
        ),
        RelayConnectionState::AuthRequired => (
            zh_en(locale, "鉴权凭证无效", "Token rejected").to_owned(),
            palette.error,
        ),
        RelayConnectionState::Kicked => (
            zh_en(locale, "会话冲突已断开", "Session conflict").to_owned(),
            palette.error,
        ),
        RelayConnectionState::Error(_) => (
            zh_en(locale, "连接异常", "Connection error").to_owned(),
            palette.error,
        ),
    }
}

fn render_status_pill(label: String, color: u32) -> AnyElement {
    h_flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded(px(999.))
        .border_1()
        .border_color(rgb(color))
        .child(
            div()
                .w(px(6.))
                .h(px(6.))
                .rounded(px(999.))
                .flex_shrink_0()
                .bg(rgb(color)),
        )
        .child(
            div()
                .text_size(ui_px(11.))
                .text_color(rgb(color))
                .child(label),
        )
        .into_any_element()
}

fn render_semantics_badge(palette: theme::Palette, locale: crate::i18n::Locale) -> AnyElement {
    let profile = RelayLinkSemantics::WebRemoteReplayable.as_str();
    div()
        .id("relay-link-semantics-badge")
        .px_2()
        .py_0p5()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .text_size(ui_px(10.))
        .font_family("monospace")
        .text_color(rgb(palette.ink_subtle))
        .aria_label(zh_en(
            locale,
            "手机远控使用 web-remote-replayable 可重放链路",
            "Mobile remote uses the web-remote-replayable profile",
        ))
        .child(profile)
        .into_any_element()
}

fn render_transport_chip(text: &'static str, palette: theme::Palette) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .text_size(ui_px(10.))
        .font_family("monospace")
        .text_color(rgb(palette.ink_subtle))
        .child(text)
        .into_any_element()
}

/// 渲染高对比度原生 GPUI 网格二维码画布。
///
/// ISO/IEC 18004 扫描要求：无论桌面处于浅色还是深曜石主题，画布内部始终保持纯白底
/// （`0xFFFFFF` + 4 模块静区）与纯黑深色模块（`0x000000`），避免反色或低对比导致手机无法扫码。
fn render_qr_canvas(matrix: &QrMatrix, palette: theme::Palette, label: String) -> AnyElement {
    let cell = qr_cell_size_px(matrix.size);
    let quiet_px = cell * (QR_QUIET_ZONE_MODULES as f32);
    let mut rows = v_flex().flex_shrink_0();
    for y in 0..matrix.size {
        let mut row = h_flex().h(px(cell)).flex_shrink_0();
        for (dark, run_len) in qr_row_runs(matrix, y) {
            let mut seg = div()
                .w(px(cell * (run_len as f32)))
                .h(px(cell))
                .flex_shrink_0();
            if dark {
                seg = seg.bg(rgb(0x00_00_00));
            }
            row = row.child(seg);
        }
        rows = rows.child(row);
    }

    div()
        .id("relay-qr-canvas")
        .role(Role::Image)
        .aria_label(label)
        .p(px(quiet_px))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(palette.border_strong))
        .bg(rgb(0xFF_FF_FF))
        .flex_shrink_0()
        .child(rows)
        .into_any_element()
}

fn render_guide_step(
    num: &'static str,
    title: &str,
    desc: &str,
    palette: theme::Palette,
) -> AnyElement {
    h_flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .w(px(20.))
                .h(px(20.))
                .rounded(px(999.))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .bg(rgb(palette.card))
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .text_size(ui_px(11.))
                .font_bold()
                .text_color(rgb(palette.ink))
                .child(num),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_size(ui_px(12.))
                        .font_bold()
                        .text_color(rgb(palette.ink))
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(desc.to_owned()),
                ),
        )
        .into_any_element()
}

impl NibiDesktopApp {
    /// 设置页「远程设备」分区中的自建中继（BYO-Relay）手机远控卡片。
    pub(in crate::app) fn render_relay_settings_section(
        &self,
        _palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self
            .theme
            .palette_with_contrast(self.appearance.high_contrast);
        let locale = self.locale;
        let relay = &self.relay_v2;
        let configured = relay.is_configured();
        let (status_label, status_color) = status_meta(
            configured,
            &relay.connection_state,
            &relay.auth_gate,
            palette,
            locale,
        );
        let online_count = relay.active_device_count();

        let mut card = v_flex()
            .id("relay-settings-section")
            .role(Role::Region)
            .aria_label(self.tr("settings.relay.title"))
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(14.))
                                    .text_color(rgb(palette.ink))
                                    .child(zh_en(
                                        locale,
                                        "自建中继 / 手机远控（BYO-Relay）",
                                        "Self-Hosted Relay / Mobile Remote (BYO-Relay)",
                                    )),
                            )
                            .child(render_semantics_badge(palette, locale)),
                    )
                    .child(render_status_pill(status_label, status_color)),
            )
            .child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(zh_en(
                        locale,
                        "开源版不内置任何中心化中继域名；填写你的自建中继（wss://）、局域网（ws://192.168.x.x:...）或 Tailscale 节点地址后即可扫码直连。未配置时零后台请求。",
                        "Zero default centralized relay servers. Point to your self-hosted wss:// relay, LAN ws://192.168.x.x:..., or Tailscale address to pair via QR. Zero background requests when unconfigured.",
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{}: {}",
                        zh_en(locale, "中继地址", "Relay"),
                        if configured {
                            relay.endpoint_origin.as_str()
                        } else {
                            zh_en(locale, "未配置", "Not configured")
                        }
                    ))
                    .child(format!(
                        "{}: {}",
                        zh_en(locale, "在线手机", "Connected phones"),
                        online_count
                    ))
                    .child(format!(
                        "{}: {}",
                        zh_en(locale, "绑定连接", "Attachments"),
                        relay.attachments.len()
                    )),
            );

        let mut actions = h_flex().items_center().gap_2().flex_wrap();
        actions = actions.child(
            Button::new("relay-settings-open-dialog")
                .primary()
                .compact()
                .label(if configured {
                    zh_en(
                        locale,
                        "配置中继与配对二维码",
                        "Configure relay & pairing QR",
                    )
                } else {
                    zh_en(
                        locale,
                        "配置自建中继（BYO-Relay）",
                        "Configure self-hosted relay",
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_relay_dialog(cx);
                })),
        );
        if relay.enabled || relay.pairing.is_some() {
            actions = actions.child(
                Button::new("relay-settings-stop")
                    .secondary()
                    .compact()
                    .label(zh_en(locale, "停止远控", "Stop remote"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_relay_pairing(cx);
                    })),
            );
        }
        card = card.child(actions);

        if !relay.paired_devices.is_empty() {
            card = card.child(self.render_relay_device_list(palette, true, cx));
        }

        card.into_any_element()
    }

    fn render_byo_config_card(
        &self,
        palette: theme::Palette,
        locale: crate::i18n::Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let relay = &self.relay_v2;
        let url_field: AnyElement = if let Some(input) = &relay.relay_url_input {
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .px_2()
                .py_1()
                .child(
                    Textarea::new(input)
                        .appearance(false)
                        .bordered(false)
                        .h(px(34.)),
                )
                .into_any_element()
        } else {
            let preview = if relay.endpoint_origin.trim().is_empty() {
                "wss://relay.example.com  |  ws://192.168.1.10:8787  |  ws://100.x.y.z:8787"
            } else {
                relay.endpoint_origin.as_str()
            };
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .px_3()
                .py_2()
                .font_family("monospace")
                .text_size(ui_px(12.))
                .text_color(rgb(if relay.endpoint_origin.trim().is_empty() {
                    palette.ink_subtle
                } else {
                    palette.ink
                }))
                .child(preview.to_owned())
                .into_any_element()
        };

        let token_field: AnyElement = if let Some(input) = &relay.relay_token_input {
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .px_2()
                .py_1()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .h(px(34.)),
                )
                .into_any_element()
        } else {
            let masked = relay
                .auth_token
                .as_ref()
                .map(RedactedToken::masked_preview)
                .unwrap_or_else(|| {
                    zh_en(
                        locale,
                        "可选（留空时仅使用一次性 CSPRNG 配对票据）",
                        "Optional (leave blank for one-time CSPRNG pairing ticket)",
                    )
                    .to_owned()
                });
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .px_3()
                .py_2()
                .font_family("monospace")
                .text_size(ui_px(12.))
                .text_color(rgb(palette.ink_subtle))
                .child(masked)
                .into_any_element()
        };

        let mut actions = h_flex().items_center().gap_2().flex_wrap().pt_1();
        actions = actions.child(
            Button::new("relay-byo-save-start")
                .primary()
                .compact()
                .disabled(relay.busy)
                .label(if relay.busy {
                    zh_en(locale, "连接中…", "Connecting…")
                } else {
                    zh_en(locale, "保存并生成配对二维码", "Save & generate pairing QR")
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.start_relay_pairing(cx);
                })),
        );
        if relay.is_configured() {
            actions = actions.child(
                Button::new("relay-byo-clear")
                    .ghost()
                    .compact()
                    .label(zh_en(locale, "清空配置", "Clear"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_byo_relay_config(cx);
                    })),
            );
        }
        if relay.enabled || relay.pairing.is_some() {
            actions = actions.child(
                Button::new("relay-byo-stop")
                    .secondary()
                    .compact()
                    .label(zh_en(locale, "停止远控", "Stop"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_relay_pairing(cx);
                    })),
            );
        }

        v_flex()
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink))
                            .child(zh_en(
                                locale,
                                "自建中继服务器配置",
                                "Self-hosted relay configuration",
                            )),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .flex_wrap()
                            .child(render_transport_chip("wss://", palette))
                            .child(render_transport_chip("LAN ws://192.168.x.x", palette))
                            .child(render_transport_chip("Tailscale *.ts.net", palette)),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .font_bold()
                            .text_color(rgb(palette.ink))
                            .child(zh_en(
                                locale,
                                "自建中继服务器 URL（支持 wss://、局域网 ws://、Tailscale）",
                                "Self-hosted relay URL (wss://, LAN ws://, or Tailscale)",
                            )),
                    )
                    .child(url_field),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .font_bold()
                            .text_color(rgb(palette.ink))
                            .child(zh_en(
                                locale,
                                "可选鉴权凭证 / Token（仅本机驻留，绝不写入二维码）",
                                "Optional auth token (local only; never embedded in QR)",
                            )),
                    )
                    .child(token_field),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_self_host_three_step_guide(
        &self,
        palette: theme::Palette,
        locale: crate::i18n::Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink))
                            .child(zh_en(
                                locale,
                                "nibi-rs serve 自托管三步引导",
                                "3-step self-hosting guide (nibi-rs serve)",
                            )),
                    )
                    .child(
                        Button::new("relay-copy-serve-cmd")
                            .secondary()
                            .compact()
                            .label(zh_en(locale, "复制启动命令", "Copy command"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_relay_serve_command(cx);
                            })),
                    ),
            )
            .child(render_guide_step(
                "1",
                zh_en(
                    locale,
                    "在开发机、局域网主机或 Tailscale 节点启动纯 Rust 服务端",
                    "Start the pure-Rust server on your host, LAN box, or Tailscale node",
                ),
                zh_en(
                    locale,
                    "零 Node.js 依赖；通过 --token 指定可选访问口令。",
                    "Zero Node.js required; pass --token to protect remote access.",
                ),
                palette,
            ))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .font_family("monospace")
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink))
                    .child(SELF_HOST_SERVE_COMMAND),
            )
            .child(render_guide_step(
                "2",
                zh_en(
                    locale,
                    "在上方填入你的中继/直连地址与可选 Token",
                    "Enter your relay or direct URL and optional token above",
                ),
                zh_en(
                    locale,
                    "公网反向代理用 wss://relay.example.com；同 Wi-Fi 局域网用 ws://192.168.x.x:8787；Tailscale 用 ws://100.x.y.z:8787 或 wss://host.tailnet.ts.net。",
                    "Use wss://your-domain behind TLS, ws://192.168.x.x:8787 on LAN, or ws://100.x.y.z:8787 / wss://host.tailnet.ts.net over Tailscale.",
                ),
                palette,
            ))
            .child(render_guide_step(
                "3",
                zh_en(
                    locale,
                    "生成一次性 CSPRNG 配对二维码并由手机端扫码",
                    "Generate a one-time CSPRNG pairing QR and scan from mobile",
                ),
                zh_en(
                    locale,
                    "二维码仅含自建中继地址、路由标识与短时一次性配对票据（默认 5 分钟失效），绝不暴露长期密钥。",
                    "QR encodes only your relay URL, routing hints, and a 5-min one-time CSPRNG ticket—never long-lived secrets.",
                ),
                palette,
            ))
            .into_any_element()
    }

    /// 居中 BYO-Relay 配置与高对比度配对二维码弹窗。
    pub(in crate::app) fn render_relay_pairing_dialog(
        &self,
        _palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self
            .theme
            .palette_with_contrast(self.appearance.high_contrast);
        let locale = self.locale;
        let relay = &self.relay_v2;
        let configured = relay.is_configured();
        let now = now_millis();
        let (status_label, status_color) = status_meta(
            configured,
            &relay.connection_state,
            &relay.auth_gate,
            palette,
            locale,
        );

        let mut body = v_flex().gap_3().min_w_0();

        if let Some(error) = &relay.last_error {
            body = body.child(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if let Some(notice) = &relay.notice {
            body = body.child(
                div()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.success))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone()),
            );
        }

        // 1. 自建中继服务器 URL + 可选鉴权凭证配置卡
        body = body.child(self.render_byo_config_card(palette, locale, cx));

        // 2. 未配置时展示清晰的 nibi-rs serve 三步引导；已生成配对会话时展示高对比度二维码卡
        if let (Some(session), Some(matrix)) = (&relay.pairing, &relay.qr_matrix) {
            let expired = session.is_expired(now);
            let remaining = format_countdown(session.remaining_secs(now));
            let qr_label = zh_en(
                locale,
                "BYO-Relay 一次性配对二维码（不含长期凭据）",
                "BYO-Relay one-time pairing QR code (no long-lived credentials)",
            )
            .to_owned();
            let copy_active = relay
                .copy_feedback_until_ms
                .is_some_and(|until| now < until);

            body = body.child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .flex_wrap()
                    .p_4()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(render_qr_canvas(matrix, palette, qr_label))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(ui_px(11.))
                                            .text_color(rgb(palette.ink_subtle))
                                            .child(zh_en(
                                                locale,
                                                "一次性 CSPRNG 配对票据",
                                                "One-time CSPRNG pairing ticket",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_bold()
                                            .font_family("monospace")
                                            .text_size(ui_px(20.))
                                            .text_color(rgb(palette.ink))
                                            .child(session.pairing_code.clone()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(if expired {
                                        palette.error
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(if expired {
                                        zh_en(
                                            locale,
                                            "配对票据已过期，请重新生成",
                                            "Pairing ticket expired. Regenerate.",
                                        )
                                        .to_owned()
                                    } else if is_zh(locale) {
                                        format!("剩余有效期：{remaining}")
                                    } else {
                                        format!("Expires in: {remaining}")
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_family("monospace")
                                    .text_color(rgb(palette.ink_subtle))
                                    .truncate()
                                    .child(format!("relay: {}", relay.endpoint_origin)),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_family("monospace")
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "session-token: {}",
                                        session.ephemeral_token.masked_preview()
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(zh_en(
                                        locale,
                                        "二维码仅编码自建中继地址、路由提示与短时一次性票据，绝不明文暴露长期 JWT 或静态密钥。",
                                        "QR encodes your relay URL, route hints, and short-lived ticket only—never long-lived JWTs or static keys.",
                                    )),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_wrap()
                                    .pt_1()
                                    .child(
                                        Button::new("relay-dialog-copy-url")
                                            .primary()
                                            .compact()
                                            .disabled(expired)
                                            .label(if copy_active {
                                                zh_en(locale, "已复制链接", "Link copied")
                                            } else {
                                                zh_en(locale, "复制配对链接", "Copy link")
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_relay_pairing_url(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("relay-dialog-regenerate")
                                            .secondary()
                                            .compact()
                                            .disabled(relay.busy)
                                            .label(zh_en(locale, "重新生成", "Regenerate"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.regenerate_relay_pairing(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("relay-dialog-stop")
                                            .ghost()
                                            .compact()
                                            .label(zh_en(locale, "停止远控", "Stop"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.stop_relay_pairing(cx);
                                            })),
                                    ),
                            ),
                    ),
            );
        } else {
            body = body.child(self.render_self_host_three_step_guide(palette, locale, cx));
        }

        // 3. 双链路语义提示卡（桌面 desktop-continuous / 手机 web-remote-replayable）
        body = body.child(
            v_flex()
                .gap_1()
                .p_3()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.surface))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .font_bold()
                                .text_color(rgb(palette.ink))
                                .child(zh_en(locale, "链路语义说明", "Link semantics")),
                        )
                        .child(render_semantics_badge(palette, locale)),
                )
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(zh_en(
                            locale,
                            "手机端使用 web-remote-replayable（logEpoch/lastSeq 恢复与 CRC32 分片），复用桌面既有 Host attachment；桌面保持 desktop-continuous 实时主链，不另起 Agent 或内核进程。",
                            "Mobile connects with web-remote-replayable (logEpoch/lastSeq replay & CRC32 fragments) over the existing Host attachment. Desktop stays desktop-continuous with zero extra Agent or kernel processes.",
                        )),
                ),
        );

        // 4. 已连接 / 已配对手机设备列表（含一键断开/吊销二次内联确认）
        body = body.child(self.render_relay_device_list(palette, false, cx));

        div()
            .id("relay-pairing-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00_00_00_66))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_relay_dialog(cx);
            }))
            .child(
                v_flex()
                    .id("relay-pairing-dialog")
                    .role(Role::Dialog)
                    .aria_label(self.tr("settings.relay.title"))
                    .occlude()
                    .w(px(660.))
                    .max_w_full()
                    .max_h_full()
                    .min_h_0()
                    .rounded(px(16.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .shadow_lg()
                    .p_4()
                    .gap_3()
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_bold()
                                            .text_size(ui_px(16.))
                                            .text_color(rgb(palette.ink))
                                            .child(zh_en(
                                                locale,
                                                "自建中继远程配对（BYO-Relay）",
                                                "BYO-Relay Remote Pairing",
                                            )),
                                    )
                                    .child(render_status_pill(status_label, status_color)),
                            )
                            .child(
                                Button::new("relay-dialog-close")
                                    .ghost()
                                    .compact()
                                    .label(zh_en(locale, "关闭", "Close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_relay_dialog(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("relay-pairing-dialog-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn render_relay_device_list(
        &self,
        palette: theme::Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let relay = &self.relay_v2;
        let mut section = v_flex().gap_2().min_w_0().child(
            div()
                .text_size(ui_px(12.))
                .font_bold()
                .text_color(rgb(palette.ink))
                .child(format!(
                    "{} ({})",
                    zh_en(locale, "已连接设备", "Connected devices"),
                    relay.paired_devices.len()
                )),
        );

        if relay.paired_devices.is_empty() {
            section = section.child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(zh_en(
                        locale,
                        "暂无已连接的手机设备。配置自建中继并扫码后设备将出现在此列表。",
                        "No phone connected yet. Configure your self-hosted relay and scan the QR code.",
                    )),
            );
            return section.into_any_element();
        }

        for device in &relay.paired_devices {
            let sid = device.terminal_sid.clone();
            let confirming = relay.revoke_confirm_sid.as_deref() == Some(sid.as_str());
            let (online_text, online_color) = if device.online {
                (zh_en(locale, "在线", "Online").to_owned(), palette.success)
            } else {
                (
                    zh_en(locale, "离线", "Offline").to_owned(),
                    palette.ink_subtle,
                )
            };
            let mut row_meta = format!("{} · {}", device.platform, device.version);
            if let Some(ws_key) = &device.workspace_key {
                row_meta.push_str(&format!(" · {ws_key}"));
            }
            let prefix = if compact { "settings" } else { "dialog" };
            let mut right = h_flex().items_center().gap_1().flex_shrink_0();
            if confirming {
                let sid_confirm = sid.clone();
                right = right
                    .child(
                        Button::new(format!("relay-{prefix}-confirm-revoke-{sid}"))
                            .danger()
                            .compact()
                            .label(zh_en(locale, "确认吊销", "Confirm revoke"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_revoke_relay_device(sid_confirm.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new(format!("relay-{prefix}-cancel-revoke-{sid}"))
                            .ghost()
                            .compact()
                            .label(zh_en(locale, "取消", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_revoke_relay_device(cx);
                            })),
                    );
            } else {
                let sid_req = sid.clone();
                right = right.child(
                    Button::new(format!("relay-{prefix}-revoke-{sid}"))
                        .secondary()
                        .compact()
                        .label(zh_en(locale, "断开并吊销", "Disconnect & revoke"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_revoke_relay_device(sid_req.clone(), cx);
                        })),
                );
            }

            section = section.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .font_bold()
                                            .text_size(ui_px(13.))
                                            .text_color(rgb(palette.ink))
                                            .truncate()
                                            .child(device.name.clone()),
                                    )
                                    .child(render_status_pill(online_text, online_color)),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_family("monospace")
                                    .text_color(rgb(palette.ink_subtle))
                                    .truncate()
                                    .child(row_meta),
                            ),
                    )
                    .child(right),
            );
        }

        section.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{RelayV2Ui, format_countdown, qr_cell_size_px, qr_row_runs};
    use crate::qr_code::encode_default;

    #[test]
    fn qr_row_runs_preserves_every_module_exactly() {
        let matrix = encode_default("https://relay.example.com/remote/v4?sid=dev_1&mid=m1")
            .expect("encode qr");
        for y in 0..matrix.size {
            let runs = qr_row_runs(&matrix, y);
            let mut reconstructed = Vec::with_capacity(matrix.size);
            for (dark, count) in runs {
                reconstructed.extend(std::iter::repeat_n(dark, count));
            }
            assert_eq!(reconstructed.len(), matrix.size);
            for (x, bit) in reconstructed.into_iter().enumerate() {
                assert_eq!(bit, matrix.get(x, y), "row={y} col={x}");
            }
        }
    }

    #[test]
    fn qr_cell_size_and_countdown_formatting_are_stable() {
        assert!((qr_cell_size_px(21) - 8.0).abs() < f32::EPSILON);
        assert!((qr_cell_size_px(57) - 3.0).abs() < f32::EPSILON);
        assert_eq!(format_countdown(0), "00:00");
        assert_eq!(format_countdown(65), "01:05");
        assert_eq!(format_countdown(300), "05:00");
    }

    #[test]
    fn relay_ui_starts_unconfigured_without_default_centralized_domain() {
        let mut ui = RelayV2Ui::new();
        assert!(!ui.is_configured());
        assert!(ui.endpoint_origin.is_empty());
        assert!(ui.web_origin.is_empty());

        ui.apply_demo_byo_relay_state("wss://devbox.tailnet.ts.net", Some("demo-token-1234"));
        assert!(ui.is_configured());
        assert!(ui.dialog_open);
        assert!(ui.qr_matrix.is_some());
        let pairing = ui.pairing.as_ref().expect("demo pairing");
        assert!(pairing.qr_url.contains("devbox.tailnet.ts.net"));
        assert!(pairing.qr_url.contains("ticket="));
        assert!(!pairing.qr_url.contains("demo-token-1234"));
    }
}
