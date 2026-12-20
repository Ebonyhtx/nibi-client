//! 电脑操控（CUA）视图（W2-09 / AC-P1-15）：设置页分区（插件开关、行为偏好、
//! macOS 权限状态与 onboarding、权限观测提示）与主窗口内操作横幅/光标提示浮层。

use crate::app::*;
use crate::cua::{self, CuaOsSupport, CuaPermissionKind, CuaPermissionState};
use gpui_kit::component::StyledExt as _;

fn current_os_support() -> CuaOsSupport {
    let platform = crate::preinstalled_tools::host_platform();
    if platform != "darwin" {
        return cua::resolve_cua_os_support(platform, "");
    }
    let release = std::process::Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    cua::resolve_cua_os_support(platform, &release)
}

fn permission_state_label(state: Option<CuaPermissionState>, zh: bool) -> &'static str {
    match (state, zh) {
        (Some(CuaPermissionState::Granted), true) => "已授权",
        (Some(CuaPermissionState::Granted), false) => "Granted",
        (Some(CuaPermissionState::Stale), true) => "需重新授权",
        (Some(CuaPermissionState::Stale), false) => "Stale",
        (Some(CuaPermissionState::Denied), true) => "未授权",
        (Some(CuaPermissionState::Denied), false) => "Not granted",
        (Some(CuaPermissionState::Unknown), true) => "未知",
        (Some(CuaPermissionState::Unknown), false) => "Unknown",
        (None, true) => "未查询",
        (None, false) => "Not checked",
    }
}

fn permission_state_color(palette: &theme::Palette, state: Option<CuaPermissionState>) -> u32 {
    match state {
        Some(CuaPermissionState::Granted) => palette.success,
        Some(CuaPermissionState::Stale) => 0xd97706,
        Some(CuaPermissionState::Denied) => palette.error,
        _ => palette.ink_subtle,
    }
}

fn permission_kind_label(kind: CuaPermissionKind, zh: bool) -> &'static str {
    match (kind, zh) {
        (CuaPermissionKind::Accessibility, true) => "辅助功能",
        (CuaPermissionKind::Accessibility, false) => "Accessibility",
        (CuaPermissionKind::ScreenRecording, true) => "屏幕录制",
        (CuaPermissionKind::ScreenRecording, false) => "Screen recording",
    }
}

fn cua_group(
    _palette: &theme::Palette,
    id: &'static str,
    title: String,
    children: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .gap_1()
        .child(div().font_bold().text_size(ui_px(12.)).child(title))
        .children(children)
        .into_any_element()
}

impl NibiDesktopApp {
    pub(in crate::app) fn render_settings_computer_use(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let platform = crate::preinstalled_tools::host_platform();
        let support = current_os_support();
        if !matches!(support, CuaOsSupport::Supported) {
            let message = match support {
                CuaOsSupport::MacosBelowMinimum {
                    minimum_macos,
                    current_macos,
                } => format!(
                    "{}：macOS {current_macos}（{} {minimum_macos}）",
                    if zh {
                        "当前系统版本低于电脑操控最低要求"
                    } else {
                        "macOS version is below the Computer Use minimum"
                    },
                    if zh { "最低" } else { "minimum" }
                ),
                _ => {
                    if platform == "linux" {
                        if zh {
                            "电脑操控仅支持 Windows 与 macOS 12+；当前 Linux 桌面环境不可用。"
                                .to_owned()
                        } else {
                            "Computer Use is available on Windows and macOS 12+ only; it is unavailable on Linux."
                                .to_owned()
                        }
                    } else if zh {
                        "当前平台不支持电脑操控（仅 Windows 与 macOS 12+）。".to_owned()
                    } else {
                        "Computer Use is unavailable on this platform (Windows and macOS 12+ only)."
                            .to_owned()
                    }
                }
            };
            return v_flex()
                .id("settings-cua-unsupported")
                .gap_2()
                .p_4()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(div().font_bold().text_size(ui_px(14.)).child(if zh {
                    "电脑操控"
                } else {
                    "Computer use"
                }))
                .child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(message),
                )
                .into_any_element();
        }

        let mut groups: Vec<AnyElement> = Vec::new();

        // 权限观测提示卡（`v4/cua/permission-observation`）。
        if platform == "darwin"
            && let Some(observation) = self.cua_observation.as_ref()
        {
            let missing = observation.missing_permissions();
            let key = self.workspace.to_string_lossy().into_owned();
            let dismissed = self
                .cua_observation_dismissed
                .as_deref()
                .is_some_and(|value| value == observation.dedupe_key(&key));
            if !dismissed && !missing.is_empty() {
                let names = missing
                    .iter()
                    .map(|kind| permission_kind_label(*kind, zh))
                    .collect::<Vec<_>>()
                    .join("、");
                let observation_clone = observation.clone();
                groups.push(
                    h_flex()
                        .id("settings-cua-observation")
                        .items_center()
                        .gap_2()
                        .p_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.error))
                        .bg(rgb(palette.error_bg))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.error))
                                .child(format!(
                                    "{}：{names}",
                                    if zh {
                                        "最近一次电脑操控缺少系统权限"
                                    } else {
                                        "The last Computer Use call was missing permissions"
                                    }
                                )),
                        )
                        .child(
                            Button::new("settings-cua-observation-grant")
                                .secondary()
                                .compact()
                                .label(if zh { "去授权" } else { "Grant" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.handle_cua_observation_action(&observation_clone, cx);
                                })),
                        )
                        .child(
                            Button::new("settings-cua-observation-dismiss")
                                .ghost()
                                .compact()
                                .label(if zh { "忽略" } else { "Dismiss" })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_cua_permission_observation(cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
        }

        // 运行开关与行为偏好。
        let plugin = self
            .cua_plugin()
            .map(|plugin| (plugin.enabled, plugin.version.clone()));
        let plugin_enabled = plugin
            .as_ref()
            .map(|(enabled, _)| *enabled)
            .unwrap_or(false);
        let plugin_description = match plugin.as_ref() {
            Some((enabled, version)) => format!(
                "computer-use@nibi-official · v{version} · {}",
                if *enabled {
                    if zh { "已启用" } else { "Enabled" }
                } else if zh {
                    "已停用"
                } else {
                    "Disabled"
                }
            ),
            None => format!(
                "{}（computer-use@nibi-official）",
                if zh {
                    "未检测到官方电脑操控插件"
                } else {
                    "Official Computer Use plugin not detected"
                }
            ),
        };
        let plugin_button_label = if plugin.is_none() {
            if zh { "未安装" } else { "Not installed" }
        } else if plugin_enabled {
            if zh { "已启用" } else { "Enabled" }
        } else if zh {
            "已停用"
        } else {
            "Disabled"
        };
        let hidden = self.settings.computer_use_composer_entry_hidden;
        let composer_entry_label = if hidden {
            if zh { "已隐藏" } else { "Hidden" }.to_owned()
        } else if zh {
            "已显示".to_owned()
        } else {
            "Shown".to_owned()
        };
        let hint_dismissed = self.settings.computer_use_full_access_hint_dismissed;
        let full_access_hint_label = if hint_dismissed {
            if zh { "不再提示" } else { "Muted" }.to_owned()
        } else if zh {
            "显示提示".to_owned()
        } else {
            "Show hint".to_owned()
        };
        let toggle_rows = vec![
            self.settings_row(
                &palette,
                "computerUse.toggle",
                if zh {
                    "电脑操控插件总开关".to_owned()
                } else {
                    "Computer Use plugin".to_owned()
                },
                Some(plugin_description),
                Button::new("setting-cua-plugin")
                    .secondary()
                    .compact()
                    .label(plugin_button_label)
                    .disabled(plugin.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_cua_plugin_enabled_action(!plugin_enabled, window, cx);
                    }))
                    .into_any_element(),
            ),
            self.settings_row(
                &palette,
                "computerUse.composerEntry",
                if zh {
                    "在输入框显示电脑操控入口".to_owned()
                } else {
                    "Show Computer Use entry in composer".to_owned()
                },
                Some(if zh {
                    "默认隐藏；开启后输入框工具栏出现一个跳转到本设置分区的按钮。".to_owned()
                } else {
                    "Hidden by default; when shown, a toolbar button opens this settings section."
                        .to_owned()
                }),
                self.toggle_button(
                    "setting-cua-composer-entry".to_owned(),
                    composer_entry_label,
                    false,
                    cx,
                    |this, cx| this.toggle_computer_use_composer_entry_hidden(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "computerUse.fullAccessHint",
                if zh {
                    "完全访问模式下的电脑操控提示".to_owned()
                } else {
                    "Computer Use hint in full access mode".to_owned()
                },
                Some(if zh {
                    "关闭后记住不再显示完全访问模式下的电脑操控提示。".to_owned()
                } else {
                    "When off, the Computer Use hint in full access mode stays dismissed."
                        .to_owned()
                }),
                self.toggle_button(
                    "setting-cua-full-access-hint".to_owned(),
                    full_access_hint_label,
                    false,
                    cx,
                    |this, cx| this.toggle_computer_use_full_access_hint_dismissed(cx),
                ),
            ),
        ];
        groups.push(cua_group(
            &palette,
            "settings-cua-toggle-group",
            if zh {
                "运行开关".to_owned()
            } else {
                "Runtime switches".to_owned()
            },
            toggle_rows,
        ));

        // 系统权限（macOS）。
        if platform == "darwin" {
            let acc = self
                .cua_permission_status
                .as_ref()
                .map(|status| status.accessibility);
            let screen = self
                .cua_permission_status
                .as_ref()
                .map(|status| status.screen_recording);
            let status_badge = |state: Option<CuaPermissionState>| {
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(permission_state_color(&palette, state)))
                    .child(permission_state_label(state, zh))
                    .into_any_element()
            };
            let check_description = if let Some(error) = self.cua_permission_error.as_ref() {
                error.clone()
            } else if self.cua_permission_querying {
                if zh {
                    "正在查询 Helper 权限状态…".to_owned()
                } else {
                    "Checking Helper permission status…".to_owned()
                }
            } else if let Some(status) = self.cua_permission_status.as_ref() {
                format!(
                    "{}：{}",
                    if zh { "授权归属" } else { "Grant owner" },
                    if status.grant_owner.is_empty() {
                        "—"
                    } else {
                        status.grant_owner.as_str()
                    }
                )
            } else if zh {
                "尚未查询权限状态；查询会按需启动本机 Helper。".to_owned()
            } else {
                "Permission status has not been checked; checking may start the local Helper on demand."
                    .to_owned()
            };
            let onboarding_control: AnyElement = if self.cua_onboarding_stage.is_some() {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("settings-cua-onboarding-returned")
                            .primary()
                            .compact()
                            .bg(rgb(palette.primary))
                            .text_color(rgb(palette.primary_foreground))
                            .label(if zh { "已返回" } else { "I'm back" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cua_permission_onboarding_returned(cx);
                            })),
                    )
                    .child(
                        Button::new("settings-cua-onboarding-cancel")
                            .ghost()
                            .compact()
                            .label(if zh { "取消" } else { "Cancel" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_cua_permission_onboarding(cx);
                            })),
                    )
                    .into_any_element()
            } else {
                Button::new("settings-cua-onboarding-begin")
                    .secondary()
                    .compact()
                    .label(if zh {
                        "打开系统设置授权"
                    } else {
                        "Open system settings"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.begin_cua_permission_onboarding(cx);
                    }))
                    .into_any_element()
            };
            let mut permission_children = vec![
                self.settings_row(
                    &palette,
                    "computerUse.permissions.accessibility",
                    permission_kind_label(CuaPermissionKind::Accessibility, zh).to_owned(),
                    Some(if zh {
                        "控制鼠标、键盘与界面元素需要辅助功能权限。".to_owned()
                    } else {
                        "Accessibility is required to control mouse, keyboard and UI elements."
                            .to_owned()
                    }),
                    status_badge(acc),
                ),
                self.settings_row(
                    &palette,
                    "computerUse.permissions.screenRecording",
                    permission_kind_label(CuaPermissionKind::ScreenRecording, zh).to_owned(),
                    Some(if zh {
                        "读取屏幕画面需要屏幕录制权限。".to_owned()
                    } else {
                        "Screen recording is required to observe the screen.".to_owned()
                    }),
                    status_badge(screen),
                ),
                self.settings_row(
                    &palette,
                    "computerUse.permissions.check",
                    if zh {
                        "权限状态与授权引导".to_owned()
                    } else {
                        "Permission status & onboarding".to_owned()
                    },
                    Some(check_description),
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("settings-cua-permission-refresh")
                                .secondary()
                                .compact()
                                .label(if zh { "重新检查" } else { "Recheck" })
                                .disabled(self.cua_permission_querying)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_cua_permission_status(cx);
                                })),
                        )
                        .child(onboarding_control)
                        .into_any_element(),
                ),
            ];
            if let Some(notice) = self.cua_onboarding_notice.as_ref() {
                permission_children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.success))
                        .child(notice.clone())
                        .into_any_element(),
                );
            }
            if let Some(error) = self.cua_onboarding_error.as_ref() {
                permission_children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error.clone())
                        .into_any_element(),
                );
            }
            groups.push(cua_group(
                &palette,
                "settings-cua-permissions-group",
                if zh {
                    "macOS 系统权限".to_owned()
                } else {
                    "macOS permissions".to_owned()
                },
                permission_children,
            ));
        } else {
            groups.push(cua_group(
                &palette,
                "settings-cua-windows-permissions",
                if zh {
                    "系统权限".to_owned()
                } else {
                    "System permissions".to_owned()
                },
                vec![
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(if zh {
                            "Windows 上由系统安全策略与 UAC 决定控制能力，无需额外 TCC 授权。"
                        } else {
                            "On Windows, control capability is governed by system security policy and UAC; no TCC onboarding is required."
                        })
                        .into_any_element(),
                ],
            ));
        }

        if let Some(notice) = self.cua_settings_notice.as_ref() {
            groups.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(notice.clone())
                    .into_any_element(),
            );
        }
        if let Some(error) = self.cua_settings_error.as_ref() {
            groups.push(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }

        // 安全边界。
        let safety = cua_group(
            &palette,
            "settings-cua-safety-group",
            if zh {
                "安全边界".to_owned()
            } else {
                "Safety boundary".to_owned()
            },
            vec![
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "· 默认后台输入，不抢焦点；含菜单路径（> › » ->）的动作默认前台执行。"
                    } else {
                        "· Background input by default without stealing focus; menu-path actions (> › » ->) default to foreground."
                    })
                    .into_any_element(),
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "· 子代理禁止使用电脑操控：配置准入与运行时双重拒绝官方 CUA server / 工具 / skill。"
                    } else {
                        "· Subagents cannot use Computer Use: configuration admission and runtime both reject the official CUA server, tools and skill."
                    })
                    .into_any_element(),
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(if zh {
                        "· 操作横幅与光标提示在主窗口内浮层显示；macOS 授权通过系统设置完成并需要重新启动 Helper。"
                    } else {
                        "· The operation banner and cursor hints are rendered as an in-window overlay; macOS grants happen in System Settings and take effect after the Helper restarts."
                    })
                    .into_any_element(),
            ],
        );
        groups.push(safety);

        v_flex()
            .id("settings-cua-section")
            .gap_3()
            .children(groups)
            .into_any_element()
    }

    pub(in crate::app) fn render_cua_indicator_overlay(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = cua::now_millis();
        let snapshot = self.cua_indicator.snapshot(now);
        if !snapshot.banner_visible {
            return None;
        }
        let mut layer = div().id("cua-indicator-layer").absolute().inset_0();
        layer = layer.child(
            h_flex()
                .id("cua-operation-banner")
                .absolute()
                .top(px(12.))
                .left_0()
                .right_0()
                .justify_center()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .px_3()
                        .py_1()
                        .rounded(px(999.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .child(
                            div()
                                .w(px(8.))
                                .h(px(8.))
                                .rounded(px(4.))
                                .bg(rgb(palette.brand)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .child(cua::banner_text(self.locale)),
                        ),
                ),
        );
        let bounds = window.bounds();
        let area = cua::OverlayRect {
            x: bounds.origin.x.as_f32() as f64,
            y: bounds.origin.y.as_f32() as f64,
            width: bounds.size.width.as_f32() as f64,
            height: bounds.size.height.as_f32() as f64,
        };
        if let Some(point) = snapshot.cursor {
            let rect = cua::cursor_window_bounds(point, area);
            let left = (rect.x - area.x).max(0.0) as f32;
            let top = (rect.y - area.y).max(0.0) as f32;
            layer = layer.child(
                div()
                    .id("cua-cursor-overlay")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(rect.width as f32))
                    .h(px(rect.height as f32))
                    .rounded(px((rect.width / 2.0) as f32))
                    .border_2()
                    .border_color(rgb(palette.brand)),
            );
        }
        if let Some((x, y, summary)) = snapshot.cursor_label {
            let rect = cua::cursor_label_bounds((x, y), area);
            let left = (rect.x - area.x).max(0.0) as f32;
            let top = (rect.y - area.y).max(0.0) as f32;
            layer = layer.child(
                div()
                    .id("cua-cursor-label")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(rect.width as f32))
                    .h(px(rect.height as f32))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .overflow_hidden()
                    .child(div().text_size(ui_px(11.)).child(summary)),
            );
        }
        let _ = cx;
        Some(layer.into_any_element())
    }
}
