//! 远程工作区「远程设备」设置分区视图与连接向导（W3-01）。
//!
//! 严格遵循 `DESIGN.md`（宣纸书案四主题 + `palette_with_contrast` 衍生语义色、4px 间距、
//! 嵌套圆角、等宽路径与命令、状态不只靠颜色区分）与 `AGENTS.md` 边界：
//! - 独立 `RemoteWorkspaceUi` 状态容器，Wave 3 整合时仅需在 `NibiDesktopApp` 挂载一个字段；
//! - 严禁硬编码 `rgb(0x...)` 色值、严禁调用 `window.nibi` / `unwrap` / `expect` / `unsafe`；
//! - 远程身份始终以 `workspaceIdentity?.trim() || workspacePath` 隔离展示，桌面链路固定标注 `desktop-continuous`。

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::base::Switch;
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;

use crate::app::*;
use crate::remote_workspace::{
    DEFAULT_SOURCE_SERVER_PORT, DEFAULT_SSH_PORT, DESKTOP_LINK_PROFILE, EXPECTED_REMOTE_ENGINE,
    RemoteConnectionStatus, RemoteMigrationOutcome, RemoteMigrationReport, RemoteProbeSummary,
    RemoteProfile, RemoteReconnectState, RemoteServeCommandKind, RemoteTransportKind,
    is_auth_ref_present, load_remote_profiles,
};

pub(in crate::app) fn build_auth_configured_map(
    profiles: &[RemoteProfile],
) -> BTreeMap<String, bool> {
    let mut map = BTreeMap::new();
    for profile in profiles {
        if let Some(key) = profile
            .auth_ref_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            map.entry(key.to_owned())
                .or_insert_with(|| is_auth_ref_present(Some(key)));
        }
    }
    map
}

/// 远程工作区独立 UI 状态（Wave 3 整合时仅在 `app/state.rs` 新增单个 `remote_ui` 字段）。
pub(in crate::app) struct RemoteWorkspaceUi {
    pub profiles: Vec<RemoteProfile>,
    pub auth_configured: BTreeMap<String, bool>,
    pub load_error: Option<String>,
    pub selected_profile_id: Option<String>,
    pub wizard_open: bool,
    pub editing_profile_id: Option<String>,
    pub form_kind: RemoteTransportKind,
    pub form_tls_enabled: bool,
    pub form_label_input: Entity<TextareaState>,
    pub form_id_input: Entity<TextareaState>,
    pub form_host_input: Entity<TextareaState>,
    pub form_port_input: Entity<TextareaState>,
    pub form_user_input: Entity<TextareaState>,
    pub form_path_input: Entity<TextareaState>,
    pub form_auth_ref_input: Entity<TextareaState>,
    pub form_fingerprint_input: Entity<TextareaState>,
    pub form_error: Option<String>,
    pub delete_confirm_id: Option<String>,
    pub testing_profiles: BTreeSet<String>,
    pub test_generations: BTreeMap<String, u64>,
    pub last_probe: BTreeMap<String, RemoteProbeSummary>,
    pub reconnect_states: BTreeMap<String, RemoteReconnectState>,
    pub reconnect_generations: BTreeMap<String, u64>,
    pub migration_report: Option<RemoteMigrationReport>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl RemoteWorkspaceUi {
    pub(in crate::app) fn new(window: &mut Window, cx: &mut Context<NibiDesktopApp>) -> Self {
        let (profiles, load_error) = match load_remote_profiles() {
            Ok(profiles) => (profiles, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let auth_configured = build_auth_configured_map(&profiles);
        let form_label_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("例如：开发机 / Ubuntu WSL / Build Container")
                .auto_grow(1, 1)
        });
        let form_id_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("唯一 ID，如 prod-ssh（留空自动生成）")
                .auto_grow(1, 1)
        });
        let form_host_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("SSH 主机 / WSL 发行版 / 容器名 / https://...")
                .auto_grow(1, 1)
        });
        let form_port_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("SSH 默认 22 / Source Server 默认 3030")
                .auto_grow(1, 1)
        });
        let form_user_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("用户名（选填）")
                .auto_grow(1, 1)
        });
        let form_path_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("/srv/workspace/project")
                .auto_grow(1, 1)
        });
        let form_auth_ref_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("凭据引用键（非明文），如 remote:server:dev:token")
                .auto_grow(1, 1)
        });
        let form_fingerprint_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("SHA256:...（SSH 主机指纹，选填）")
                .auto_grow(1, 1)
        });
        Self {
            profiles,
            auth_configured,
            load_error,
            selected_profile_id: None,
            wizard_open: false,
            editing_profile_id: None,
            form_kind: RemoteTransportKind::Ssh,
            form_tls_enabled: true,
            form_label_input,
            form_id_input,
            form_host_input,
            form_port_input,
            form_user_input,
            form_path_input,
            form_auth_ref_input,
            form_fingerprint_input,
            form_error: None,
            delete_confirm_id: None,
            testing_profiles: BTreeSet::new(),
            test_generations: BTreeMap::new(),
            last_probe: BTreeMap::new(),
            reconnect_states: BTreeMap::new(),
            reconnect_generations: BTreeMap::new(),
            migration_report: None,
            notice: None,
            error: None,
        }
    }
}

/// 临时双语文案辅助（待 Wave 3 整合时统一补入 `i18n.rs` / `i18n_extra_locales.rs`，避免未登记键泄漏）。
fn remote_text(zh: bool, zh_text: &'static str, en_text: &'static str) -> &'static str {
    if zh { zh_text } else { en_text }
}

fn status_accent(status: RemoteConnectionStatus, palette: &theme::Palette) -> u32 {
    match status {
        RemoteConnectionStatus::Connected => palette.success,
        RemoteConnectionStatus::Connecting | RemoteConnectionStatus::Reconnecting => {
            palette.primary
        }
        RemoteConnectionStatus::Degraded => palette.brand,
        RemoteConnectionStatus::Error | RemoteConnectionStatus::CircuitOpen => palette.error,
        RemoteConnectionStatus::Disconnected => palette.ink_subtle,
    }
}

fn host_field_label(kind: RemoteTransportKind, zh: bool) -> &'static str {
    match kind {
        RemoteTransportKind::Ssh => remote_text(zh, "SSH 主机或 IP", "SSH host or IP"),
        RemoteTransportKind::Wsl => remote_text(zh, "WSL 发行版名称", "WSL distro name"),
        RemoteTransportKind::Docker => remote_text(zh, "Docker 容器名或 ID", "Docker container"),
        RemoteTransportKind::SourceServer => {
            remote_text(zh, "Source Server 地址 (URL)", "Source Server URL")
        }
    }
}

fn migration_outcome_label(outcome: RemoteMigrationOutcome, zh: bool) -> &'static str {
    match outcome {
        RemoteMigrationOutcome::Migrated => remote_text(zh, "已迁移", "Migrated"),
        RemoteMigrationOutcome::Pending => remote_text(zh, "待处理", "Pending"),
        RemoteMigrationOutcome::Skipped => remote_text(zh, "已跳过", "Skipped"),
        RemoteMigrationOutcome::Failed => remote_text(zh, "失败", "Failed"),
    }
}

fn render_status_badge(
    status: RemoteConnectionStatus,
    palette: &theme::Palette,
    zh: bool,
) -> AnyElement {
    let color = status_accent(status, palette);
    let bg = if matches!(
        status,
        RemoteConnectionStatus::Error | RemoteConnectionStatus::CircuitOpen
    ) {
        palette.error_bg
    } else {
        palette.surface
    };
    h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(rgb(color))
        .bg(rgb(bg))
        .text_size(ui_px(10.))
        .text_color(rgb(color))
        .whitespace_nowrap()
        .child(status.glyph())
        .child(status.label(zh))
        .into_any_element()
}

fn render_form_field(
    label: &'static str,
    hint: Option<&'static str>,
    input: &Entity<TextareaState>,
    palette: &theme::Palette,
) -> AnyElement {
    let mut col = v_flex().gap_1().flex_1().min_w_0().child(
        div()
            .text_size(ui_px(11.))
            .font_medium()
            .text_color(rgb(palette.ink))
            .child(label),
    );
    if let Some(hint) = hint {
        col = col.child(
            div()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(hint),
        );
    }
    col.child(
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
                    .h(px(30.)),
            ),
    )
    .into_any_element()
}

impl NibiDesktopApp {
    /// 渲染设置页「远程设备」分区（宣纸书案卡片层级 + 完整 CRUD/探测/引导命令/重连/迁移报告）。
    pub(in crate::app) fn render_remote_devices_section(
        &self,
        _palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self
            .theme
            .palette_with_contrast(self.appearance.high_contrast);
        let zh = self.locale == crate::i18n::Locale::ZhCn;

        let mut root = v_flex()
            .id("settings-remote-devices-section")
            .role(Role::Region)
            .aria_label(self.tr("settings.remoteDevicesTitle"))
            .gap_3()
            .child(self.render_remote_header(&palette, zh, cx));

        if let Some(error) = self
            .remote_ui
            .load_error
            .as_deref()
            .or(self.remote_ui.error.as_deref())
        {
            root =
                root.child(self.render_remote_banner("remote-error-banner", error, true, &palette));
        }
        if let Some(notice) = self.remote_ui.notice.as_deref() {
            root = root.child(self.render_remote_banner(
                "remote-notice-banner",
                notice,
                false,
                &palette,
            ));
        }
        if self.remote_ui.wizard_open {
            root = root.child(self.render_remote_wizard(&palette, zh, cx));
        }

        if self.remote_ui.profiles.is_empty() {
            root = root.child(self.render_remote_empty_state(&palette, zh, cx));
        } else {
            let mut list = v_flex().gap_2();
            for profile in &self.remote_ui.profiles {
                list = list.child(self.render_remote_profile_card(profile, &palette, zh, cx));
            }
            root = root.child(list);
        }

        if let Some(report) = self.remote_ui.migration_report.as_ref() {
            root = root.child(self.render_remote_migration_report(report, &palette, zh, cx));
        }

        root.into_any_element()
    }

    fn render_remote_header(
        &self,
        palette: &theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .p_3()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(ui_px(14.))
                                    .font_bold()
                                    .text_color(rgb(palette.ink))
                                    .child(self.tr("settings.remoteDevicesTitle")),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(palette.border))
                                    .bg(rgb(palette.surface))
                                    .font_family("monospace")
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(format!(
                                        "{EXPECTED_REMOTE_ENGINE} · {DESKTOP_LINK_PROFILE}"
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(remote_text(
                                zh,
                                "管理 SSH、WSL、Docker 与 Source Server 远端工作区档案；凭据仅保存引用键，远端零 Node 依赖。",
                                "Manage SSH, WSL, Docker, and Source Server workspace profiles. Only credential reference keys are persisted; zero Node runtime required.",
                            )),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .when(self.active_remote_profile.is_some(), |row| {
                        row.child(
                            Button::new("remote-header-switch-local")
                                .secondary()
                                .compact()
                                .label(remote_text(zh, "切回本地工作区", "Switch to local"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.deactivate_remote_profile(cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("remote-reload-profiles")
                            .secondary()
                            .compact()
                            .label(remote_text(zh, "刷新", "Reload"))
                            .accessibility_label(remote_text(
                                zh,
                                "重新加载远程设备档案",
                                "Reload remote device profiles",
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload_remote_profiles(cx);
                            })),
                    )
                    .child(
                        Button::new("remote-add-device")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(remote_text(zh, "添加远程设备", "Add device"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_remote_wizard_new(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_remote_banner(
        &self,
        id: &'static str,
        message: &str,
        is_error: bool,
        palette: &theme::Palette,
    ) -> AnyElement {
        let border = if is_error {
            palette.error
        } else {
            palette.success
        };
        let bg = if is_error {
            palette.error_bg
        } else {
            palette.surface
        };
        let fg = if is_error { palette.error } else { palette.ink };
        h_flex()
            .id(id)
            .role(Role::Status)
            .aria_label(message.to_owned())
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .text_size(ui_px(11.))
            .text_color(rgb(fg))
            .child(if is_error { "✕" } else { "✓" })
            .child(div().flex_1().min_w_0().child(message.to_owned()))
            .into_any_element()
    }

    fn render_remote_empty_state(
        &self,
        palette: &theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("remote-devices-empty")
            .gap_2()
            .p_4()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                div()
                    .text_size(ui_px(12.))
                    .font_medium()
                    .text_color(rgb(palette.ink))
                    .child(remote_text(
                        zh,
                        "尚未配置远程设备",
                        "No remote devices configured yet",
                    )),
            )
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(remote_text(
                        zh,
                        "添加 SSH 主机、WSL 发行版、Docker 容器或 nibi-rs Source Server 后，即可按独立 workspaceIdentity 连接远端工作区。",
                        "Add an SSH host, WSL distro, Docker container, or nibi-rs Source Server to connect isolated remote workspaces.",
                    )),
            )
            .child(
                h_flex().child(
                    Button::new("remote-empty-add")
                        .secondary()
                        .compact()
                        .label(remote_text(zh, "打开连接向导", "Open connection wizard"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_remote_wizard_new(window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_remote_wizard(
        &self,
        palette: &theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_editing = self.remote_ui.editing_profile_id.is_some();
        let kind = self.remote_ui.form_kind;
        let tls_checked = self.remote_ui.form_tls_enabled;
        let weak = self.self_weak.clone();

        let mut kind_row = h_flex().gap_1().flex_wrap().items_center();
        for candidate in RemoteTransportKind::ALL {
            let active = candidate == kind;
            let button_id = format!("remote-kind-{}", candidate.identity_tag());
            let label = format!(
                "{}{}",
                if active { "✓ " } else { "" },
                candidate.display_label(zh)
            );
            let mut btn = Button::new(button_id)
                .compact()
                .label(label)
                .accessibility_label(candidate.display_label(zh))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_remote_form_kind(candidate, cx);
                }));
            btn = if active {
                btn.primary()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
            } else {
                btn.secondary()
            };
            kind_row = kind_row.child(btn);
        }

        let mut card = v_flex()
            .id("remote-connection-wizard")
            .role(Role::Group)
            .aria_label(remote_text(zh, "远程连接向导", "Remote connection wizard"))
            .gap_3()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border_strong))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .font_bold()
                            .text_color(rgb(palette.ink))
                            .child(if is_editing {
                                remote_text(zh, "编辑远程设备", "Edit remote device")
                            } else {
                                remote_text(zh, "新建远程连接", "New remote connection")
                            }),
                    )
                    .child(
                        Button::new("remote-wizard-close")
                            .ghost()
                            .compact()
                            .label(self.tr("common.close"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_remote_wizard(cx);
                            })),
                    ),
            )
            .child(kind_row)
            .child(
                h_flex()
                    .gap_2()
                    .child(render_form_field(
                        remote_text(zh, "显示名称", "Label"),
                        None,
                        &self.remote_ui.form_label_input,
                        palette,
                    ))
                    .child(render_form_field(
                        remote_text(zh, "档案 ID", "Profile ID"),
                        Some(if is_editing {
                            remote_text(zh, "编辑时保持不变", "Fixed when editing")
                        } else {
                            remote_text(
                                zh,
                                "参与 workspaceIdentity 隔离",
                                "Scoped in workspaceIdentity",
                            )
                        }),
                        &self.remote_ui.form_id_input,
                        palette,
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(render_form_field(
                        host_field_label(kind, zh),
                        None,
                        &self.remote_ui.form_host_input,
                        palette,
                    ))
                    .child(render_form_field(
                        remote_text(zh, "端口", "Port"),
                        Some(if kind == RemoteTransportKind::Ssh {
                            remote_text(zh, "SSH 默认 22", "SSH default 22")
                        } else {
                            remote_text(zh, "可选", "Optional")
                        }),
                        &self.remote_ui.form_port_input,
                        palette,
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(render_form_field(
                        remote_text(zh, "远端用户", "Remote user"),
                        Some(remote_text(
                            zh,
                            "选填，禁止前导 '-'",
                            "Optional, no leading '-'",
                        )),
                        &self.remote_ui.form_user_input,
                        palette,
                    ))
                    .child(render_form_field(
                        remote_text(zh, "远端工作区路径", "Remote workspace path"),
                        Some(remote_text(
                            zh,
                            "POSIX 绝对路径，禁 '..'",
                            "Absolute POSIX path, no '..'",
                        )),
                        &self.remote_ui.form_path_input,
                        palette,
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(render_form_field(
                        remote_text(zh, "凭据引用键", "Credential reference key"),
                        Some(remote_text(
                            zh,
                            "仅填 credentials.json 键名，严禁粘贴私钥或 token",
                            "Key name in credentials.json only; never paste secrets",
                        )),
                        &self.remote_ui.form_auth_ref_input,
                        palette,
                    ))
                    .when(kind == RemoteTransportKind::Ssh, |row| {
                        row.child(render_form_field(
                            remote_text(zh, "SSH 主机指纹", "SSH host fingerprint"),
                            Some(remote_text(
                                zh,
                                "SHA256:...（选填）",
                                "SHA256:... (optional)",
                            )),
                            &self.remote_ui.form_fingerprint_input,
                            palette,
                        ))
                    }),
            );

        if kind == RemoteTransportKind::SourceServer {
            let tls_label = remote_text(zh, "强制 TLS (https://)", "Require TLS (https://)");
            let state_text = if tls_checked {
                self.tr("settings.on")
            } else {
                self.tr("settings.off")
            };
            card = card.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink))
                                    .child(tls_label),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(remote_text(
                                        zh,
                                        "开启后拒绝明文 http:// 地址；端口默认 3030。",
                                        "Rejects plaintext http:// endpoints when enabled.",
                                    )),
                            ),
                    )
                    .child(
                        Switch::new("remote-wizard-tls-switch")
                            .checked(tls_checked)
                            .accessibility_label(format!("{tls_label}: {state_text}"))
                            .cursor_pointer()
                            .on_change(move |_, _, _, cx| {
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |this, cx| {
                                        this.toggle_remote_form_tls(cx);
                                    });
                                }
                            })
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(if tls_checked {
                                        palette.ink
                                    } else {
                                        palette.ink_subtle
                                    }))
                                    .child(state_text),
                            ),
                    ),
            );
        }

        if let Some(form_error) = self.remote_ui.form_error.as_deref() {
            card = card.child(self.render_remote_banner(
                "remote-wizard-error-banner",
                form_error,
                true,
                palette,
            ));
        }

        card = card.child(
            h_flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("remote-wizard-cancel")
                        .secondary()
                        .compact()
                        .label(self.tr("common.cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_remote_wizard(cx);
                        })),
                )
                .child(
                    Button::new("remote-wizard-save")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(self.tr("common.save"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_remote_profile_form(cx);
                        })),
                ),
        );
        card.into_any_element()
    }

    fn render_remote_profile_card(
        &self,
        profile: &RemoteProfile,
        palette: &theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = profile.id.clone();
        let identity_key = profile.identity_key();
        let testing = self.remote_ui.testing_profiles.contains(&id);
        let confirming_delete = self.remote_ui.delete_confirm_id.as_deref() == Some(id.as_str());
        let reconnect = self.remote_ui.reconnect_states.get(&id);
        let last_probe = self.remote_ui.last_probe.get(&id);
        let auth_configured = profile
            .auth_ref_key
            .as_deref()
            .and_then(|key| self.remote_ui.auth_configured.get(key.trim()).copied())
            .unwrap_or(false);
        let lifecycle_allowed = profile.lifecycle_control_supported;
        let port_hint = match profile.kind {
            RemoteTransportKind::Ssh => profile.port.unwrap_or(DEFAULT_SSH_PORT),
            _ => profile.port.unwrap_or(DEFAULT_SOURCE_SERVER_PORT),
        };

        let mut meta_badges = h_flex().gap_1().flex_wrap().items_center().child(
            div()
                .px_2()
                .py_0p5()
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.surface))
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink))
                .child(profile.kind.display_label(zh)),
        );
        if profile.tls_enabled {
            meta_badges = meta_badges.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child("TLS"),
            );
        }
        if let Some(version) = profile.last_server_version.as_deref() {
            meta_badges = meta_badges.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .font_family("monospace")
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("nibi-rs {version}")),
            );
        }
        if let Some(ref_key) = profile.auth_ref_key.as_deref() {
            meta_badges = meta_badges.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(if auth_configured {
                        palette.success
                    } else {
                        palette.brand
                    }))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if auth_configured {
                        format!("key: {ref_key} ✓")
                    } else {
                        format!("key: {ref_key} ({})", remote_text(zh, "未配置", "missing"))
                    }),
            );
        }

        let id_for_edit = id.clone();
        let id_for_activate = id.clone();
        let id_for_test = id.clone();
        let id_for_disconnect = id.clone();
        let id_for_reconnect = id.clone();
        let id_for_bootstrap = id.clone();
        let id_for_stop = id.clone();
        let id_for_restart = id.clone();
        let id_for_delete = id.clone();
        let id_for_confirm_del = id.clone();
        let id_for_report = id.clone();
        let is_active = self
            .active_remote_profile
            .as_ref()
            .is_some_and(|active| active.id == id);

        let mut card = v_flex()
            .id(format!("remote-profile-card-{id}"))
            .role(Role::Group)
            .aria_label(profile.label.clone())
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(if is_active {
                palette.success
            } else if self.remote_ui.selected_profile_id.as_deref() == Some(id.as_str()) {
                palette.primary
            } else {
                palette.border
            }))
            .bg(rgb(palette.paper))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(ui_px(13.))
                                    .font_bold()
                                    .text_color(rgb(palette.ink))
                                    .child(profile.label.clone()),
                            )
                            .when(is_active, |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(rgb(palette.success))
                                        .bg(rgb(palette.surface))
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.success))
                                        .child(remote_text(zh, "● 当前活动", "● Active")),
                                )
                            })
                            .child(render_status_badge(profile.status, palette, zh)),
                    )
                    .child(meta_badges),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(format!(
                                "{}  ·  {}  (port {port_hint})",
                                profile.endpoint_summary(),
                                profile.remote_path
                            )),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("identity: {identity_key}")),
                    ),
            );

        if let Some(fingerprint) = profile.host_fingerprint.as_deref() {
            card = card.child(
                div()
                    .font_family("monospace")
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!("fingerprint: {fingerprint}")),
            );
        }

        if let Some(probe) = last_probe {
            card = card.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(if probe.compatibility_warning.is_some() {
                        palette.brand
                    } else {
                        palette.ink_subtle
                    }))
                    .child(match probe.compatibility_warning.as_deref() {
                        Some(warn) => format!("{} — {warn}", probe.detail),
                        None => probe.detail.clone(),
                    }),
            );
        } else if let Some(err) = profile.last_error.as_deref() {
            card = card.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(err.to_owned()),
            );
        }

        if let Some(rc) = reconnect
            && rc.consecutive_failures > 0
        {
            let retry_text = if rc.circuit_open {
                remote_text(
                    zh,
                    "自动重连已熔断，请点击「手动重连」。",
                    "Auto-reconnect circuit breaker is open. Click Reconnect to retry.",
                )
                .to_owned()
            } else {
                let secs = rc.next_delay_ms.unwrap_or(0) / 1000;
                format!(
                    "{} #{} · {}s",
                    remote_text(zh, "连续失败", "Consecutive failures"),
                    rc.consecutive_failures,
                    secs
                )
            };
            card = card.child(
                div()
                    .text_size(ui_px(10.))
                    .text_color(rgb(if rc.circuit_open {
                        palette.error
                    } else {
                        palette.brand
                    }))
                    .child(retry_text),
            );
        }

        let mut actions = h_flex()
            .gap_1()
            .flex_wrap()
            .items_center()
            .child(if is_active {
                Button::new(format!("remote-switch-local-{id}"))
                    .secondary()
                    .compact()
                    .label(remote_text(zh, "切回本地工作区", "Switch to local"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.deactivate_remote_profile(cx);
                    }))
            } else {
                Button::new(format!("remote-activate-{id}"))
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(remote_text(zh, "连接并打开远程工作区", "Connect & open"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_remote_profile(&id_for_activate, cx);
                    }))
            })
            .child(
                Button::new(format!("remote-test-{id}"))
                    .secondary()
                    .compact()
                    .disabled(testing)
                    .label(if testing {
                        remote_text(zh, "探测中…", "Testing…")
                    } else {
                        remote_text(zh, "测试连接", "Test connection")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.test_remote_profile_connection(&id_for_test, cx);
                    })),
            )
            .child(
                Button::new(format!("remote-reconnect-{id}"))
                    .secondary()
                    .compact()
                    .disabled(testing)
                    .label(remote_text(zh, "手动重连", "Reconnect"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.manual_reconnect_remote_profile(&id_for_reconnect, cx);
                    })),
            )
            .child(
                Button::new(format!("remote-disconnect-{id}"))
                    .secondary()
                    .compact()
                    .label(remote_text(zh, "断开", "Disconnect"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.disconnect_remote_profile(&id_for_disconnect, cx);
                    })),
            )
            .child(
                Button::new(format!("remote-copy-bootstrap-{id}"))
                    .ghost()
                    .compact()
                    .label(remote_text(zh, "复制引导命令", "Copy bootstrap cmd"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_remote_bootstrap_command(
                            &id_for_bootstrap,
                            RemoteServeCommandKind::StartDaemon,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new(format!("remote-copy-stop-{id}"))
                    .ghost()
                    .compact()
                    .disabled(!lifecycle_allowed)
                    .label(RemoteServeCommandKind::StopWait.label(zh))
                    .accessibility_label(if lifecycle_allowed {
                        remote_text(zh, "复制停止命令", "Copy stop command")
                    } else {
                        remote_text(
                            zh,
                            "远端版本低于 4.0.0 或未知，已禁用生命周期命令",
                            "Lifecycle controls disabled below version 4.0.0 or unknown",
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_remote_bootstrap_command(
                            &id_for_stop,
                            RemoteServeCommandKind::StopWait,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new(format!("remote-copy-restart-{id}"))
                    .ghost()
                    .compact()
                    .disabled(!lifecycle_allowed)
                    .label(RemoteServeCommandKind::Restart.label(zh))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_remote_bootstrap_command(
                            &id_for_restart,
                            RemoteServeCommandKind::Restart,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new(format!("remote-export-report-{id}"))
                    .ghost()
                    .compact()
                    .label(remote_text(zh, "迁移报告", "Migration report"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.export_remote_migration_report(&id_for_report, cx);
                    })),
            )
            .child(
                Button::new(format!("remote-edit-{id}"))
                    .secondary()
                    .compact()
                    .label(remote_text(zh, "编辑", "Edit"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_remote_wizard_edit(&id_for_edit, window, cx);
                    })),
            );

        if confirming_delete {
            actions = actions
                .child(
                    Button::new(format!("remote-delete-confirm-{id}"))
                        .primary()
                        .compact()
                        .bg(rgb(palette.error))
                        .text_color(rgb(palette.primary_foreground))
                        .label(remote_text(zh, "确认删除", "Confirm delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete_remote_profile(&id_for_confirm_del, cx);
                        })),
                )
                .child(
                    Button::new(format!("remote-delete-cancel-{id}"))
                        .ghost()
                        .compact()
                        .label(self.tr("common.cancel"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cancel_delete_remote_profile(cx);
                        })),
                );
        } else {
            actions = actions.child(
                Button::new(format!("remote-delete-{id}"))
                    .ghost()
                    .compact()
                    .label(remote_text(zh, "删除", "Delete"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request_delete_remote_profile(&id_for_delete, cx);
                    })),
            );
        }

        card.child(actions).into_any_element()
    }

    fn render_remote_migration_report(
        &self,
        report: &RemoteMigrationReport,
        palette: &theme::Palette,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (migrated, pending, skipped, failed) = report.counts();
        let profile_id = report.profile_id.clone();
        let mut box_el = v_flex()
            .id("remote-migration-report")
            .role(Role::Group)
            .aria_label(remote_text(zh, "远端迁移报告", "Remote migration report"))
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .font_bold()
                            .text_color(rgb(palette.ink))
                            .child(format!(
                                "{} · {}",
                                remote_text(zh, "迁移报告（已脱敏）", "Migration report (redacted)"),
                                report.profile_id
                            )),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "migrated:{migrated} pending:{pending} skipped:{skipped} failed:{failed}"
                            )),
                    ),
            );

        for item in &report.items {
            box_el = box_el.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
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
                                div()
                                    .font_family("monospace")
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink))
                                    .child(item.workspace_identity.clone()),
                            )
                            .when_some(item.reason.as_deref(), |el, reason| {
                                el.child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(reason.to_owned()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(palette.border_strong))
                            .bg(rgb(palette.surface))
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink))
                            .child(migration_outcome_label(item.outcome, zh)),
                    ),
            );
        }

        box_el
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("remote-report-export")
                            .secondary()
                            .compact()
                            .label(remote_text(zh, "复制 JSON 报告", "Copy JSON report"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.export_remote_migration_report(&profile_id, cx);
                            })),
                    )
                    .child(
                        Button::new("remote-report-retry")
                            .secondary()
                            .compact()
                            .label(remote_text(zh, "重试探测", "Retry probe"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.retry_remote_migration_report(cx);
                            })),
                    )
                    .child(
                        Button::new("remote-report-discard")
                            .ghost()
                            .compact()
                            .label(remote_text(zh, "放弃报告", "Discard"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.discard_remote_migration_report(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
