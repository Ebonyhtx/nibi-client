//! Bot 渠道管理与云场景只读状态视图（W3-04 / W3-05）。
//!
//! 定义独立的 `BotsCloudUi` 实体状态与渲染方法，遵守 `DESIGN.md` 间距/圆角/字号层级与
//! `theme::ThemeKind::palette_with_contrast` 高对比度调色板，不硬编码十六进制色值。
//! 待 Wave 3 整合阶段一次性挂入 `app/state.rs`、`app/settings_view.rs` 与
//! `app/render/conversation.rs` 宣纸书案欢迎台。

use std::rc::Rc;

use gpui_kit::base::Switch;
use gpui_kit::component::StyledExt as _;

use crate::app::*;
use crate::bots::{
    BOT_LINK_PROFILE, BotChannelConfig, BotChannelKind, FeishuRegion, redact_url_for_log,
};
use crate::cloud_config::{ClientSceneConfig, RecommendedScene};
use crate::i18n::{Locale, to_zh_or_en_locale};
use crate::share::DEFAULT_API_ORIGIN;

pub(in crate::app) type SceneSelectHandler =
    Rc<dyn Fn(String, bool, &mut Window, &mut App) + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum ScenesUiStatus {
    #[default]
    Idle,
    Refreshing,
    Ready,
    Stale,
    Error,
}

/// 独立的 Bot 与云配置 UI 状态所有者（Wave 3 挂入 `NibiDesktopApp` 作为 `Entity<BotsCloudUi>`）。
pub(in crate::app) struct BotsCloudUi {
    pub(in crate::app) self_weak: WeakEntity<Self>,
    pub(in crate::app) channels: Vec<BotChannelConfig>,
    pub(in crate::app) loaded: bool,
    pub(in crate::app) testing_id: Option<String>,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) notice: Option<String>,
    pub(in crate::app) editing_id: Option<String>,
    pub(in crate::app) creating_new: bool,
    pub(in crate::app) draft_kind: BotChannelKind,
    pub(in crate::app) draft_region: FeishuRegion,
    pub(in crate::app) draft_enabled: bool,
    pub(in crate::app) draft_allow_group_threads: bool,
    pub(in crate::app) draft_allow_loopback_http: bool,
    pub(in crate::app) confirm_delete_id: Option<String>,
    pub(in crate::app) name_input: Entity<TextareaState>,
    pub(in crate::app) app_id_input: Entity<TextareaState>,
    pub(in crate::app) chat_id_input: Entity<TextareaState>,
    pub(in crate::app) webhook_url_input: Entity<TextareaState>,
    pub(in crate::app) auth_header_input: Entity<TextareaState>,
    pub(in crate::app) credential_ref_input: Entity<TextareaState>,
    pub(in crate::app) signing_secret_ref_input: Entity<TextareaState>,
    /// 仅用于临时输入以计算 `****` 脱敏提示；保存后立即清空，绝不落盘明文。
    pub(in crate::app) secret_preview_input: Entity<TextareaState>,
    pub(in crate::app) endpoint_origin: String,
    pub(in crate::app) cloud_scenes: Vec<ClientSceneConfig>,
    pub(in crate::app) scenes_status: ScenesUiStatus,
    pub(in crate::app) scenes_fetched_at_ms: Option<i64>,
    pub(in crate::app) scenes_content_hash: Option<String>,
    pub(in crate::app) scenes_error: Option<String>,
    pub(in crate::app) config_client: crate::cloud_config::ClientConfigClient,
    pub(in crate::app) config_ttl_remaining_secs: Option<u64>,
    pub(in crate::app) config_stale: bool,
    pub(in crate::app) config_error: Option<String>,
    pub(in crate::app) on_select_scene: Option<SceneSelectHandler>,
}

pub(in crate::app) fn pick_text(
    locale: Locale,
    zh: &'static str,
    en: &'static str,
) -> &'static str {
    if to_zh_or_en_locale(locale) == Locale::ZhCn {
        zh
    } else {
        en
    }
}

fn kind_label(kind: BotChannelKind, locale: Locale) -> &'static str {
    if to_zh_or_en_locale(locale) == Locale::ZhCn {
        kind.label_zh()
    } else {
        kind.label_en()
    }
}

fn make_single_line_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<BotsCloudUi>,
) -> Entity<TextareaState> {
    cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder))
}

fn render_labeled_field(
    label: &'static str,
    input: &Entity<TextareaState>,
    palette: theme::Palette,
) -> AnyElement {
    v_flex()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(ui_px(12.))
                .text_color(rgb(palette.ink_subtle))
                .child(label),
        )
        .child(
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .px_2()
                .py_1()
                .child(
                    Textarea::new(input)
                        .aria_label(label)
                        .appearance(false)
                        .bordered(false)
                        .h(px(32.)),
                ),
        )
        .into_any_element()
}

fn render_status_pill(label: String, color: u32, palette: theme::Palette) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(rgb(color))
        .bg(rgb(palette.surface))
        .text_size(ui_px(10.))
        .text_color(rgb(color))
        .child(label)
        .into_any_element()
}

/// 渲染 `gpui_kit::base::Switch` 轨道与滑块视觉（headless 控件需显式 `.child(...)`）。
fn render_switch(
    id: impl Into<ElementId>,
    checked: bool,
    a11y_label: impl Into<SharedString>,
    palette: theme::Palette,
    on_toggle: impl Fn(&mut BotsCloudUi, &mut Context<BotsCloudUi>) + 'static,
    weak: WeakEntity<BotsCloudUi>,
) -> AnyElement {
    Switch::new(id)
        .checked(checked)
        .accessibility_label(a11y_label)
        .cursor_pointer()
        .on_change(move |_, _, _, cx| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |this, cx| {
                    on_toggle(this, cx);
                });
            }
        })
        .child(
            h_flex()
                .w(px(36.))
                .h(px(20.))
                .p(px(2.))
                .rounded_full()
                .border_1()
                .border_color(rgb(if checked {
                    palette.primary
                } else {
                    palette.border_strong
                }))
                .bg(rgb(if checked {
                    palette.primary
                } else {
                    palette.surface
                }))
                .items_center()
                .when(checked, |track| track.justify_end())
                .when(!checked, |track| track.justify_start())
                .child(div().size(px(14.)).rounded_full().bg(rgb(if checked {
                    palette.primary_foreground
                } else {
                    palette.ink_subtle
                }))),
        )
        .into_any_element()
}

impl BotsCloudUi {
    pub(in crate::app) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let self_weak = cx.weak_entity();
        Self {
            self_weak,
            channels: Vec::new(),
            loaded: false,
            testing_id: None,
            error: None,
            notice: None,
            editing_id: None,
            creating_new: false,
            draft_kind: BotChannelKind::FeishuLark,
            draft_region: FeishuRegion::Feishu,
            draft_enabled: false,
            draft_allow_group_threads: true,
            draft_allow_loopback_http: false,
            confirm_delete_id: None,
            name_input: make_single_line_input("Ops Bot / 研发通知", window, cx),
            app_id_input: make_single_line_input("cli_...", window, cx),
            chat_id_input: make_single_line_input("oc_... / chat_id", window, cx),
            webhook_url_input: make_single_line_input("https://hooks.example.com/...", window, cx),
            auth_header_input: make_single_line_input("x-nibi-bot-secret", window, cx),
            credential_ref_input: make_single_line_input("bot:ch-1:credential", window, cx),
            signing_secret_ref_input: make_single_line_input("bot:ch-1:webhook-secret", window, cx),
            secret_preview_input: make_single_line_input("****", window, cx),
            endpoint_origin: DEFAULT_API_ORIGIN.to_owned(),
            cloud_scenes: Vec::new(),
            scenes_status: ScenesUiStatus::Idle,
            scenes_fetched_at_ms: None,
            scenes_content_hash: None,
            scenes_error: None,
            config_client: crate::cloud_config::ClientConfigClient::new(),
            config_ttl_remaining_secs: None,
            config_stale: false,
            config_error: None,
            on_select_scene: None,
        }
    }

    /// 设置页主入口：Bot 四渠道管理区 + 云端配置/场景只读刷新状态卡。
    pub(in crate::app) fn render_bots_cloud_panel(
        &self,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut root = v_flex()
            .id("bots-cloud-panel")
            .role(Role::Region)
            .aria_label(pick_text(
                locale,
                "Bot 渠道与云场景配置",
                "Bot Channels & Cloud Scenes",
            ))
            .gap_4()
            .w_full()
            .min_w_0();

        if let Some(error) = &self.error {
            root = root.child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if let Some(notice) = &self.notice {
            root = root.child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(notice.clone()),
            );
        }

        root = root
            .child(self.render_channels_card(palette, locale, cx))
            .child(self.render_scenes_status_card(palette, locale, cx));

        root.into_any_element()
    }

    fn render_channels_card(
        &self,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut header_actions = h_flex().gap_2().items_center().flex_wrap();
        for kind in BotChannelKind::ALL {
            let id = format!("bots-add-{}", kind.key());
            let label = format!("+ {}", kind_label(kind, locale));
            header_actions =
                header_actions.child(Button::new(id).secondary().compact().label(label).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.start_create_channel(kind, window, cx);
                    }),
                ));
        }

        let mut list = v_flex().gap_2().w_full().min_w_0();
        if self.channels.is_empty() {
            list = list.child(
                div()
                    .p_4()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(pick_text(
                        locale,
                        "尚未配置任何 Bot 渠道。可添加飞书/Lark、Telegram、企业微信或通用 Webhook，所有凭据仅保存引用键与脱敏提示。",
                        "No bot channels configured yet. Add Feishu/Lark, Telegram, WeCom, or Webhook. Secrets are referenced by key and displayed masked.",
                    )),
            );
        } else {
            for channel in &self.channels {
                list = list.child(self.render_channel_row(channel, palette, locale, cx));
            }
        }

        let mut card = v_flex()
            .p_4()
            .gap_3()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(14.))
                                    .text_color(rgb(palette.ink))
                                    .child(pick_text(
                                        locale,
                                        "Bot 与群协作渠道",
                                        "Bot & Group Collaboration Channels",
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{} · {}",
                                        pick_text(
                                            locale,
                                            "链路语义已隔离",
                                            "Isolated link profile"
                                        ),
                                        BOT_LINK_PROFILE
                                    )),
                            ),
                    )
                    .child(header_actions),
            )
            .child(list);

        if self.creating_new || self.editing_id.is_some() {
            card = card.child(self.render_bot_channel_form(palette, locale, cx));
        }
        card.into_any_element()
    }

    fn render_channel_row(
        &self,
        channel: &BotChannelConfig,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = channel.id.clone();
        let enabled = channel.enabled;
        let confirm_delete = self.confirm_delete_id.as_deref() == Some(channel.id.as_str());
        let is_testing = self.testing_id.as_deref() == Some(channel.id.as_str());

        let masked_secret = channel
            .secret_hint
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| pick_text(locale, "未设提示", "No hint"));
        let url_line = channel
            .webhook_url
            .as_deref()
            .map(redact_url_for_log)
            .or_else(|| channel.credential_ref.clone())
            .unwrap_or_else(|| "-".to_owned());

        let toggle_id = id.clone();
        let toggle_switch = render_switch(
            format!("bot-toggle-{id}"),
            enabled,
            format!(
                "{}: {}",
                channel.name,
                if enabled {
                    pick_text(locale, "已启用", "Enabled")
                } else {
                    pick_text(locale, "已停用", "Disabled")
                }
            ),
            palette,
            move |this, cx| {
                this.toggle_channel_enabled(&toggle_id, cx);
            },
            self.self_weak.clone(),
        );

        let mut actions = h_flex().gap_2().items_center().flex_wrap();
        if confirm_delete {
            let confirm_id = id.clone();
            actions = actions
                .child(
                    Button::new(format!("bot-confirm-delete-{id}"))
                        .secondary()
                        .compact()
                        .bg(rgb(palette.error_bg))
                        .text_color(rgb(palette.error))
                        .label(pick_text(locale, "确认删除", "Confirm delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete_channel(&confirm_id, cx);
                        })),
                )
                .child(
                    Button::new(format!("bot-cancel-delete-{id}"))
                        .ghost()
                        .compact()
                        .label(pick_text(locale, "取消", "Cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_delete_channel(cx);
                        })),
                );
        } else {
            let edit_id = id.clone();
            let test_id = id.clone();
            let del_id = id.clone();
            actions = actions
                .child(
                    Button::new(format!("bot-test-{id}"))
                        .secondary()
                        .compact()
                        .disabled(!enabled || is_testing)
                        .label(if is_testing {
                            pick_text(locale, "投递中…", "Sending…")
                        } else {
                            pick_text(locale, "测试投递", "Test delivery")
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.test_deliver_channel(&test_id, window, cx);
                        })),
                )
                .child(
                    Button::new(format!("bot-edit-{id}"))
                        .secondary()
                        .compact()
                        .label(pick_text(locale, "编辑", "Edit"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_edit_channel(&edit_id, window, cx);
                        })),
                )
                .child(
                    Button::new(format!("bot-delete-{id}"))
                        .ghost()
                        .compact()
                        .text_color(rgb(palette.error))
                        .label(pick_text(locale, "删除", "Delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_delete_channel(&del_id, cx);
                        })),
                );
        }

        v_flex()
            .id(format!("bot-row-{id}"))
            .p_3()
            .gap_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(13.))
                                    .text_color(rgb(palette.ink))
                                    .child(channel.name.clone()),
                            )
                            .child(render_status_pill(
                                kind_label(channel.kind, locale).to_owned(),
                                palette.primary,
                                palette,
                            ))
                            .child(render_status_pill(
                                if enabled {
                                    pick_text(locale, "启用", "Active").to_owned()
                                } else {
                                    pick_text(locale, "停用", "Paused").to_owned()
                                },
                                if enabled {
                                    palette.success
                                } else {
                                    palette.ink_subtle
                                },
                                palette,
                            )),
                    )
                    .child(h_flex().gap_2().items_center().child(toggle_switch)),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!("ID: {} · {}", channel.id, url_line)),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{}: {}",
                                        pick_text(locale, "脱敏密钥", "Masked secret"),
                                        masked_secret
                                    )),
                            ),
                    )
                    .child(actions),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_bot_channel_form(
        &self,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = if self.creating_new {
            pick_text(locale, "新建 Bot 渠道", "New Bot Channel")
        } else {
            pick_text(locale, "编辑 Bot 渠道", "Edit Bot Channel")
        };

        let mut kind_bar = h_flex().gap_1().items_center().flex_wrap();
        for kind in BotChannelKind::ALL {
            let active = self.draft_kind == kind;
            let btn = Button::new(format!("bot-form-kind-{}", kind.key()))
                .compact()
                .label(kind_label(kind, locale));
            let styled = if active {
                btn.primary()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
            } else {
                btn.secondary()
            };
            kind_bar = kind_bar.child(styled.on_click(cx.listener(move |this, _, _, cx| {
                this.set_draft_kind(kind, cx);
            })));
        }

        let mut form = v_flex()
            .id("bot-channel-form")
            .p_4()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border_strong))
            .bg(rgb(palette.paper))
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(13.))
                    .text_color(rgb(palette.ink))
                    .child(title),
            )
            .child(kind_bar)
            .child(render_labeled_field(
                pick_text(locale, "渠道名称", "Channel name"),
                &self.name_input,
                palette,
            ));

        if self.draft_kind == BotChannelKind::FeishuLark {
            let feishu_btn = Button::new("bot-region-feishu")
                .compact()
                .label("Feishu (CN)");
            let lark_btn = Button::new("bot-region-lark")
                .compact()
                .label("Lark (Global)");
            form = form
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            if self.draft_region == FeishuRegion::Feishu {
                                feishu_btn
                                    .primary()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                            } else {
                                feishu_btn.secondary()
                            }
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_draft_region(FeishuRegion::Feishu, cx);
                            })),
                        )
                        .child(
                            if self.draft_region == FeishuRegion::Lark {
                                lark_btn
                                    .primary()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                            } else {
                                lark_btn.secondary()
                            }
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_draft_region(FeishuRegion::Lark, cx);
                            })),
                        ),
                )
                .child(render_labeled_field(
                    pick_text(locale, "App ID（可选）", "App ID (optional)"),
                    &self.app_id_input,
                    palette,
                ));
        }

        form = form
            .child(render_labeled_field(
                pick_text(locale, "默认会话 / Chat ID", "Default chat ID"),
                &self.chat_id_input,
                palette,
            ))
            .when(self.draft_kind != BotChannelKind::Telegram, |this| {
                this.child(render_labeled_field(
                    pick_text(
                        locale,
                        "Webhook URL（仅 https://）",
                        "Webhook URL (https:// only)",
                    ),
                    &self.webhook_url_input,
                    palette,
                ))
            })
            .when(self.draft_kind == BotChannelKind::Webhook, |this| {
                this.child(render_labeled_field(
                    pick_text(locale, "自定义认证头（可选）", "Auth header (optional)"),
                    &self.auth_header_input,
                    palette,
                ))
            })
            .when(
                matches!(
                    self.draft_kind,
                    BotChannelKind::FeishuLark | BotChannelKind::Telegram
                ),
                |this| {
                    this.child(render_labeled_field(
                        pick_text(
                            locale,
                            "凭据引用键（非明文）",
                            "Credential ref key (not raw token)",
                        ),
                        &self.credential_ref_input,
                        palette,
                    ))
                },
            )
            .when(
                matches!(
                    self.draft_kind,
                    BotChannelKind::FeishuLark | BotChannelKind::WeCom | BotChannelKind::Webhook
                ),
                |this| {
                    this.child(render_labeled_field(
                        pick_text(
                            locale,
                            "签名密钥引用键（非明文）",
                            "Signing secret ref key (not raw secret)",
                        ),
                        &self.signing_secret_ref_input,
                        palette,
                    ))
                },
            )
            .child(render_labeled_field(
                pick_text(
                    locale,
                    "密钥预览输入（仅生成 **** 脱敏提示，保存后清空）",
                    "Secret preview input (masked to **** hint only, cleared on save)",
                ),
                &self.secret_preview_input,
                palette,
            ));

        form = form
            .child(
                h_flex()
                    .gap_4()
                    .items_center()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(render_switch(
                                "bot-draft-enabled",
                                self.draft_enabled,
                                pick_text(locale, "保存后启用", "Enable on save"),
                                palette,
                                |this, cx| {
                                    this.draft_enabled = !this.draft_enabled;
                                    cx.notify();
                                },
                                self.self_weak.clone(),
                            ))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink))
                                    .child(pick_text(locale, "保存后启用", "Enable on save")),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(render_switch(
                                "bot-draft-group-threads",
                                self.draft_allow_group_threads,
                                pick_text(locale, "允许群话题线程", "Allow group threads"),
                                palette,
                                |this, cx| {
                                    this.draft_allow_group_threads =
                                        !this.draft_allow_group_threads;
                                    cx.notify();
                                },
                                self.self_weak.clone(),
                            ))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink))
                                    .child(pick_text(
                                        locale,
                                        "允许群话题线程",
                                        "Allow group threads",
                                    )),
                            ),
                    )
                    .when(self.draft_kind != BotChannelKind::Telegram, |this| {
                        this.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(render_switch(
                                    "bot-draft-loopback",
                                    self.draft_allow_loopback_http,
                                    pick_text(
                                        locale,
                                        "允许本机 127.0.0.1 测试 HTTP",
                                        "Allow loopback HTTP test",
                                    ),
                                    palette,
                                    |this, cx| {
                                        this.draft_allow_loopback_http =
                                            !this.draft_allow_loopback_http;
                                        cx.notify();
                                    },
                                    self.self_weak.clone(),
                                ))
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(pick_text(
                                            locale,
                                            "允许 127.0.0.1 测试 HTTP",
                                            "Allow 127.0.0.1 test HTTP",
                                        )),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("bot-form-cancel")
                            .ghost()
                            .compact()
                            .label(pick_text(locale, "取消", "Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_edit(cx);
                            })),
                    )
                    .child(
                        Button::new("bot-form-save")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(pick_text(locale, "保存渠道", "Save channel"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_draft_channel(window, cx);
                            })),
                    ),
            );

        form.into_any_element()
    }

    /// 云端公开配置与场景（W3-05）只读刷新状态卡。
    pub(in crate::app) fn render_scenes_status_card(
        &self,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (status_label, status_color) = match self.scenes_status {
            ScenesUiStatus::Idle => (pick_text(locale, "待同步", "Idle"), palette.ink_subtle),
            ScenesUiStatus::Refreshing => {
                (pick_text(locale, "刷新中…", "Refreshing…"), palette.primary)
            }
            ScenesUiStatus::Ready => (pick_text(locale, "已同步", "Fresh"), palette.success),
            ScenesUiStatus::Stale => (
                pick_text(locale, "陈旧缓存 (SWR)", "Stale cache (SWR)"),
                palette.primary,
            ),
            ScenesUiStatus::Error => (pick_text(locale, "刷新失败", "Error"), palette.error),
        };
        let recommended_count = self.recommended_scenes(locale).len();
        let ttl_label = match self.config_ttl_remaining_secs {
            Some(secs) => format!("{secs}s"),
            None => "-".to_owned(),
        };
        let hash_preview = self
            .scenes_content_hash
            .as_deref()
            .map(|h| h.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "-".to_owned());

        let mut card = v_flex()
            .id("cloud-scenes-status-card")
            .p_4()
            .gap_3()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(14.))
                                    .text_color(rgb(palette.ink))
                                    .child(pick_text(
                                        locale,
                                        "云端公开配置与场景推荐",
                                        "Cloud Config & Recommended Scenes",
                                    )),
                            )
                            .child(render_status_pill(
                                status_label.to_owned(),
                                status_color,
                                palette,
                            ))
                            .child(render_status_pill(
                                pick_text(
                                    locale,
                                    "只读 · 无用户凭据",
                                    "Read-only · No credentials",
                                )
                                .to_owned(),
                                palette.ink_subtle,
                                palette,
                            )),
                    )
                    .child(
                        Button::new("cloud-scenes-refresh")
                            .secondary()
                            .compact()
                            .disabled(self.scenes_status == ScenesUiStatus::Refreshing)
                            .label(pick_text(locale, "刷新", "Refresh"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_cloud_scenes(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{}: {} · {}: {} · {}: {} · {}: {} · {}: {}",
                        pick_text(locale, "源地址", "Origin"),
                        redact_url_for_log(&self.endpoint_origin),
                        pick_text(locale, "场景数", "Scenes"),
                        self.cloud_scenes.len(),
                        pick_text(locale, "推荐卡", "Recommended"),
                        recommended_count,
                        pick_text(locale, "摘要", "Hash"),
                        hash_preview,
                        pick_text(locale, "配置 TTL", "Config TTL"),
                        ttl_label,
                    )),
            );

        if self.cloud_scenes.is_empty()
            && self.scenes_error.is_none()
            && self.config_error.is_none()
        {
            card = card.child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(Self::scenes_empty_hint(locale)),
            );
        }
        if let Some(err) = self.scenes_error.as_ref().or(self.config_error.as_ref()) {
            card = card.child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(err.clone()),
            );
        }
        card.into_any_element()
    }

    /// 供 Wave 3 宣纸书案欢迎台（`app/render/conversation.rs`）挂接的只读推荐场景条。
    pub(in crate::app) fn render_recommended_scenes_strip(
        &self,
        palette: theme::Palette,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items: Vec<RecommendedScene> = self.recommended_scenes(locale);
        if items.is_empty() {
            return div().into_any_element();
        }
        let mut row = h_flex().gap_2().flex_wrap().w_full().min_w_0();
        for item in items.into_iter().take(6) {
            let prompt = item.prompt.clone();
            let navigate_automations = item.action_navigate_automations;
            let card_id = format!("welcome-scene-{}", item.id);
            row = row.child(
                v_flex()
                    .id(card_id)
                    .cursor_pointer()
                    .flex_1()
                    .min_w(px(180.))
                    .gap_1()
                    .p_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .hover(move |style| {
                        style
                            .bg(rgb(palette.hover))
                            .border_color(rgb(palette.border_strong))
                    })
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink))
                            .child(item.title),
                    )
                    .when_some(item.description, |this, desc| {
                        this.child(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(desc),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(handler) = &this.on_select_scene {
                            handler(prompt.clone(), navigate_automations, window, cx);
                        }
                    })),
            );
        }
        row.into_any_element()
    }
}
