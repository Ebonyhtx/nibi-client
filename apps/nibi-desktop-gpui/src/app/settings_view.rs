//! Folio Desk 设置页分区视图：搜索、分组导航、五卡宣纸主题画廊与 `setting` 卡片表单。
//!
//! 分区/搜索/跳转的纯逻辑在 `settings_nav.rs`；本模块遵循 `DESIGN.md` 4px 间距与圆角嵌套阶梯
//! （`rounded-2xl` 模态宿主 -> `rounded-xl` 分组卡片 -> `rounded-lg` 设置行 -> `rounded-md` 控件），
//! 并支持 `1280px+`、`960px`、`480px` 响应式断点无截断渲染。

use crate::app::*;
use crate::i18n::{format as i18n_format, t};
use crate::settings_nav::{
    self, SettingsPlatform, SettingsSearchEntry, SettingsSection, SettingsSectionGroup,
};
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, StyledExt as _};

const THEME_GALLERY_PREFERENCES: [theme::ThemePreference; 5] = [
    theme::ThemePreference::System,
    theme::ThemePreference::Light,
    theme::ThemePreference::Mist,
    theme::ThemePreference::Dark,
    theme::ThemePreference::Obsidian,
];

fn theme_desc_key(pref: theme::ThemePreference) -> &'static str {
    match pref {
        theme::ThemePreference::System => "settings.theme.system.desc",
        theme::ThemePreference::Light => "settings.theme.light.desc",
        theme::ThemePreference::Mist => "settings.theme.mist.desc",
        theme::ThemePreference::Dark => "settings.theme.dark.desc",
        theme::ThemePreference::Obsidian => "settings.theme.obsidian.desc",
    }
}

/// 单张宣纸主题卡的真实微缩书案预览：侧栏骨架 + 纸面顶栏 + Newsreader 衬线标题微缩样例 + 卡片与强调色胶囊。
fn render_swatch_half(surface: theme::ThemeSwatchSurface, compact: bool) -> AnyElement {
    let sidebar_w = if compact { 16. } else { 28. };
    h_flex()
        .flex_1()
        .h_full()
        .min_w_0()
        .bg(rgb(surface.paper))
        .child(
            v_flex()
                .w(px(sidebar_w))
                .h_full()
                .flex_shrink_0()
                .bg(rgb(surface.sidebar))
                .p(px(4.))
                .gap(px(4.))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(3.))
                        .child(div().size(px(4.)).rounded_full().bg(rgb(surface.accent)))
                        .child(
                            div()
                                .flex_1()
                                .h(px(3.))
                                .rounded(px(2.))
                                .bg(rgb(surface.ink))
                                .opacity(0.55),
                        ),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w_full()
                        .rounded(px(2.))
                        .bg(rgb(surface.ink))
                        .opacity(0.28),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w(px(if compact { 8. } else { 14. }))
                        .rounded(px(2.))
                        .bg(rgb(surface.ink))
                        .opacity(0.20),
                ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(5.))
                .gap(px(4.))
                .justify_between()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_family(theme::font_display())
                                .font_semibold()
                                .text_size(px(if compact { 10. } else { 12. }))
                                .text_color(rgb(surface.ink))
                                .child(if compact { "Aa" } else { "Aa · NIBI" }),
                        )
                        .child(div().size(px(5.)).rounded_full().bg(rgb(surface.accent))),
                )
                .child(
                    v_flex()
                        .p(px(4.))
                        .gap(px(3.))
                        .rounded(px(5.))
                        .bg(rgb(surface.card))
                        .border_1()
                        .border_color(Hsla::from(rgb(surface.ink)).opacity(0.12))
                        .child(
                            div()
                                .h(px(3.))
                                .w_full()
                                .rounded(px(2.))
                                .bg(rgb(surface.ink))
                                .opacity(0.65),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .h(px(3.))
                                        .w(px(if compact { 14. } else { 28. }))
                                        .rounded(px(2.))
                                        .bg(rgb(surface.ink))
                                        .opacity(0.28),
                                )
                                .child(
                                    div()
                                        .h(px(5.))
                                        .w(px(if compact { 12. } else { 20. }))
                                        .rounded(px(3.))
                                        .bg(rgb(surface.accent)),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn render_theme_swatch_preview(
    pref: theme::ThemePreference,
    palette: &theme::Palette,
) -> AnyElement {
    let meta = pref.swatch_meta();
    let light = theme::ThemeSwatchSurface {
        paper: meta.paper,
        sidebar: meta.sidebar,
        card: meta.card,
        accent: meta.accent,
        ink: meta.ink,
    };
    let mut frame = h_flex()
        .w_full()
        .h(px(68.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(palette.border))
        .overflow_hidden();
    if let Some(dark) = meta.split_dark {
        frame = frame
            .child(render_swatch_half(light, true))
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .flex_shrink_0()
                    .bg(rgb(palette.border_strong)),
            )
            .child(render_swatch_half(dark, true));
    } else {
        frame = frame.child(render_swatch_half(light, false));
    }
    frame.into_any_element()
}

impl NibiDesktopApp {
    pub(in crate::app) fn render_settings_panel(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let viewport_width = f32::from(window.viewport_size().width);
        let is_narrow = viewport_width < 760.0;
        let query = self.settings_search_input.read(cx).value();
        let searching = !query.trim().is_empty();

        let search_bar = h_flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(180.))
                    .items_center()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py(px(2.))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(14.))
                            .text_color(rgb(palette.ink_subtle)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Textarea::new(&self.settings_search_input)
                                .aria_label(self.tr("settings.search.placeholder"))
                                .appearance(false)
                                .bordered(false)
                                .h(px(28.)),
                        ),
                    ),
            )
            .child(
                Button::new("settings-open-storage")
                    .secondary()
                    .compact()
                    .small()
                    .icon(Icon::new(IconName::HardDrive).size(px(13.)))
                    .label(self.tr("settings.storage_cleanup"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_storage_panel_from_settings(cx);
                    })),
            );

        let mut panel = v_flex()
            .id("settings-panel")
            .role(Role::Region)
            .aria_label(self.tr("a11y.settings"))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(search_bar);

        if searching {
            let results =
                settings_nav::search_settings(&query, locale, SettingsPlatform::current());
            panel = panel.child(self.render_settings_search_results(palette, results, cx));
        } else if is_narrow {
            panel = panel
                .child(self.render_settings_nav_compact(palette, cx))
                .child(
                    v_flex()
                        .id("settings-section-scroll")
                        .w_full()
                        .min_w_0()
                        .pb_3()
                        .gap_3()
                        .child(self.render_settings_section(palette, window, cx)),
                );
        } else {
            panel = panel.child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .w_full()
                    .min_w_0()
                    .child(self.render_settings_nav(palette, cx))
                    .child(
                        v_flex()
                            .id("settings-section-scroll")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(560.))
                            .overflow_y_scroll()
                            .pr_1()
                            .pb_3()
                            .gap_3()
                            .child(self.render_settings_section(palette, window, cx)),
                    ),
            );
        }

        panel
            .child(
                div()
                    .pt_1()
                    .text_size(ui_px(10.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("settings.saved_hint")),
            )
            .into_any_element()
    }

    fn render_settings_nav(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let locale = self.locale;
        let mut nav = v_flex()
            .id("settings-nav")
            .w(px(184.))
            .flex_shrink_0()
            .max_h(px(560.))
            .overflow_y_scroll()
            .p_2()
            .pb_3()
            .rounded(px(12.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .gap_3();
        for group in SettingsSectionGroup::ALL {
            let mut group_box = v_flex().gap(px(2.)).child(
                div()
                    .px_2p5()
                    .pb(px(2.))
                    .text_size(ui_px(10.))
                    .font_semibold()
                    .text_color(rgb(palette.ink_subtle))
                    .child(group.title(locale)),
            );
            for section in SettingsSection::sections_in_group(group) {
                let active = self.settings_section == section;
                let button_id = format!("settings-nav-{}", section.id());
                let label = section.title(locale);
                let item = h_flex()
                    .id(button_id)
                    .role(Role::Tab)
                    .aria_label(label)
                    .w_full()
                    .items_center()
                    .justify_start()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(ui_px(12.))
                    .when(active, |this| {
                        this.bg(rgb(palette.selected))
                            .border_1()
                            .border_color(rgb(palette.border_strong))
                            .text_color(rgb(palette.ink))
                            .font_semibold()
                    })
                    .when(!active, |this| {
                        this.border_1()
                            .border_color(rgba(0x00000000))
                            .text_color(rgb(palette.ink_subtle))
                            .hover(move |style| {
                                style.bg(rgb(palette.hover)).text_color(rgb(palette.ink))
                            })
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_settings_section(section, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label),
                    );
                group_box = group_box.child(item);
            }
            nav = nav.child(group_box);
        }
        nav.into_any_element()
    }

    /// 窄屏断点（`< 760px`，如 `480px`）下的横向滚动分组导航胶囊，避免双栏挤压截断。
    fn render_settings_nav_compact(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let mut strip = h_flex()
            .id("settings-nav-compact")
            .w_full()
            .overflow_x_scroll()
            .gap_1()
            .p_1()
            .rounded(px(10.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border));
        for group in SettingsSectionGroup::ALL {
            for section in SettingsSection::sections_in_group(group) {
                let active = self.settings_section == section;
                let button_id = format!("settings-nav-compact-{}", section.id());
                let label = section.title(locale);
                let button = if active {
                    Button::new(button_id)
                        .primary()
                        .compact()
                        .small()
                        .rounded(px(6.))
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(label)
                } else {
                    Button::new(button_id)
                        .ghost()
                        .compact()
                        .small()
                        .rounded(px(6.))
                        .label(label)
                };
                strip = strip.child(button.on_click(cx.listener(move |this, _, window, cx| {
                    this.set_settings_section(section, window, cx);
                })));
            }
        }
        strip.into_any_element()
    }

    fn render_settings_search_results(
        &self,
        palette: theme::Palette,
        results: Vec<SettingsSearchEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let mut list = v_flex()
            .id("settings-search-results")
            .gap_1()
            .p_2()
            .rounded(px(12.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .max_h(px(520.))
            .overflow_y_scroll()
            .child(
                div()
                    .px_1()
                    .font_semibold()
                    .text_size(ui_px(12.))
                    .child(i18n_format(
                        locale,
                        "settings.search.results_title",
                        &[("count", &results.len().to_string())],
                    )),
            );
        if results.is_empty() {
            list = list.child(
                div()
                    .px_1()
                    .py_2()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("settings.search.no_results")),
            );
            return list.into_any_element();
        }
        for (index, entry) in results.into_iter().enumerate() {
            let badge = t(
                locale,
                if entry.is_section {
                    "settings.search.section_badge"
                } else {
                    "settings.search.item_badge"
                },
            );
            let label = if entry.is_section {
                format!("{badge} · {}", entry.title)
            } else {
                format!("{badge} · {} — {}", entry.title, entry.section_title)
            };
            let entry_for_click = entry.clone();
            list = list.child(
                Button::new(format!("settings-search-result-{index}"))
                    .ghost()
                    .compact()
                    .w_full()
                    .justify_start()
                    .rounded(px(8.))
                    .bg(rgb(palette.card))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_settings_search_result(entry_for_click.clone(), window, cx);
                    })),
            );
        }
        list.into_any_element()
    }

    fn render_settings_section(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.settings_section {
            SettingsSection::General => self.render_settings_general(palette, cx),
            SettingsSection::Appearance => self.render_settings_appearance(palette, window, cx),
            SettingsSection::Shortcuts => self
                .render_shortcuts_settings(palette, cx)
                .into_any_element(),
            SettingsSection::AgentBehavior => self.render_settings_agent_behavior(palette, cx),
            SettingsSection::Memory => self.render_extension_manager(palette, cx),
            SettingsSection::Archives => self.render_settings_archives(palette, cx),
            SettingsSection::ModelProvider => self.render_settings_placeholder(
                palette,
                "settings.placeholder.modelProvider",
                Some(
                    Button::new("settings-open-provider")
                        .secondary()
                        .compact()
                        .label(self.tr("settings.placeholder.open_provider"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_provider_panel_from_settings(window, cx);
                        }))
                        .into_any_element(),
                ),
            ),
            SettingsSection::Plugin
            | SettingsSection::Mcp
            | SettingsSection::Skill
            | SettingsSection::Commands
            | SettingsSection::Hooks
            | SettingsSection::Personalization
            | SettingsSection::Subagents => self.render_extension_manager(palette, cx),
            SettingsSection::Browser => self.render_settings_browser(palette, cx),
            SettingsSection::ComputerUse => self.render_settings_computer_use(palette, cx),
            SettingsSection::RemoteDevices => {
                let locale = self.locale;
                let bots_panel = self.bots_cloud.update(cx, |ui, ui_cx| {
                    ui.render_bots_cloud_panel(palette, locale, ui_cx)
                });
                v_flex()
                    .gap_4()
                    .w_full()
                    .min_w_0()
                    .child(self.render_remote_devices_section(palette, cx))
                    .child(self.render_relay_settings_section(palette, cx))
                    .child(bots_panel)
                    .into_any_element()
            }
            SettingsSection::Usage => self.render_settings_placeholder(
                palette,
                "settings.placeholder.usage",
                Some(
                    Button::new("settings-open-usage")
                        .secondary()
                        .compact()
                        .label(self.tr("settings.placeholder.open_usage"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_usage_panel_from_settings(cx);
                        }))
                        .into_any_element(),
                ),
            ),
            SettingsSection::Projects => self.render_projects_section(palette, cx),
            SettingsSection::DataSync => self.render_data_sync_section(palette, cx),
        }
    }

    fn render_settings_placeholder(
        &self,
        palette: theme::Palette,
        message_key: &'static str,
        action: Option<AnyElement>,
    ) -> AnyElement {
        let mut card = v_flex()
            .id("settings-placeholder")
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                div()
                    .font_family(theme::font_display())
                    .font_semibold()
                    .text_size(ui_px(16.))
                    .text_color(rgb(palette.ink))
                    .child(self.settings_section.title(self.locale)),
            )
            .child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr(message_key)),
            );
        if let Some(action) = action {
            card = card.child(h_flex().child(action));
        }
        card.into_any_element()
    }

    /// `DESIGN.md` 设置行卡片（`rounded-lg`，4px 间距，支持搜索定位高亮与自适应换行）。
    pub(in crate::app) fn settings_row(
        &self,
        palette: &theme::Palette,
        target: &'static str,
        title: String,
        description: Option<String>,
        control: AnyElement,
    ) -> AnyElement {
        let highlighted = self.settings_highlight.as_deref() == Some(target);
        let mut left = v_flex().flex_1().min_w(px(160.)).gap(px(2.)).child(
            div()
                .text_size(ui_px(13.))
                .font_medium()
                .text_color(rgb(palette.ink))
                .child(title),
        );
        if let Some(description) = description {
            left = left.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(description),
            );
        }
        h_flex()
            .id(format!("settings-row-{target}"))
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if highlighted {
                palette.focus_ring
            } else {
                palette.border
            }))
            .bg(rgb(if highlighted {
                palette.selected
            } else {
                palette.card
            }))
            .child(left)
            .child(div().flex_none().max_w_full().child(control))
            .into_any_element()
    }

    /// `DESIGN.md` `setting` 卡片分组（外层 `rounded-xl` 柔和纸面容器 + 内嵌 `rounded-lg` 设置行）。
    pub(in crate::app) fn settings_group(
        &self,
        palette: &theme::Palette,
        title: &'static str,
        description: Option<&'static str>,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let mut header = v_flex().px_1().gap(px(2.)).child(
            div()
                .font_semibold()
                .text_size(ui_px(13.))
                .text_color(rgb(palette.ink))
                .child(self.tr(title)),
        );
        if let Some(description) = description {
            header = header.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr(description)),
            );
        }
        v_flex()
            .id(format!("settings-group-{title}"))
            .w_full()
            .min_w_0()
            .gap_2()
            .child(header)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.))
                    .p_2()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .children(children),
            )
            .into_any_element()
    }

    pub(in crate::app) fn toggle_button(
        &self,
        id: String,
        label: String,
        disabled: bool,
        cx: &mut Context<Self>,
        handler: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        Button::new(id)
            .secondary()
            .compact()
            .small()
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, _, cx| handler(this, cx)))
            .into_any_element()
    }

    /// 原生 `gpui_kit::component::switch::Switch` 开关控件（带弹性滑块、键盘焦点环与主题同步）。
    fn render_settings_switch(
        &self,
        palette: &theme::Palette,
        id: &'static str,
        label: &'static str,
        checked: bool,
        disabled: bool,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let state_text = self.on_off(checked);
        let weak = self.self_weak.clone();
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(if checked && !disabled {
                        palette.ink
                    } else {
                        palette.ink_subtle
                    }))
                    .child(state_text),
            )
            .child(
                Switch::new(id)
                    .checked(checked)
                    .disabled(disabled)
                    .color(Hsla::from(rgb(palette.primary)))
                    .accessibility_label(format!("{label}: {state_text}"))
                    .on_change(move |_, _, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |this, cx| {
                                on_toggle(this, cx);
                            });
                        }
                    }),
            )
            .into_any_element()
    }

    pub(in crate::app) fn on_off(&self, enabled: bool) -> &'static str {
        self.tr(if enabled {
            "settings.on"
        } else {
            "settings.off"
        })
    }

    fn render_settings_browser(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pref = self.settings.embedded_browser_viewport_preference;
        let viewport_summary = format!(
            "{} · {}×{} · {}",
            match pref.mode {
                crate::browser::BrowserViewportMode::Normal => self.tr("browser.viewport.normal"),
                crate::browser::BrowserViewportMode::Responsive => {
                    self.tr("browser.viewport.responsive")
                }
            },
            pref.viewport.width,
            pref.viewport.height,
            pref.zoom.label()
        );
        let permission_count: usize = self
            .browser_permissions
            .snapshot()
            .values()
            .map(|permissions| permissions.len())
            .sum();
        let import_status = self
            .browser_import_status
            .clone()
            .unwrap_or_else(|| self.tr("settings.browser.import_description").to_owned());
        let security_group = self.settings_group(
            &palette,
            "settings.browser.security",
            None,
            vec![
                self.settings_row(
                    &palette,
                    "embeddedBrowserAllowInsecureCertificates",
                    self.tr("settings.browser.allow_insecure_certs").to_owned(),
                    Some(
                        self.tr("settings.browser.allow_insecure_certs_description")
                            .to_owned(),
                    ),
                    self.render_settings_switch(
                        &palette,
                        "setting-embedded-browser-insecure-certs",
                        self.tr("settings.browser.allow_insecure_certs"),
                        self.settings.embedded_browser_allow_insecure_certificates,
                        false,
                        |this, cx| this.toggle_embedded_browser_allow_insecure_certificates(cx),
                    ),
                ),
                self.settings_row(
                    &palette,
                    "fileTreeHtmlClickOpensBrowser",
                    self.tr("settings.browser.html_click_opens_browser")
                        .to_owned(),
                    Some(
                        self.tr("settings.browser.html_click_opens_browser_description")
                            .to_owned(),
                    ),
                    self.render_settings_switch(
                        &palette,
                        "setting-file-tree-html-opens-browser",
                        self.tr("settings.browser.html_click_opens_browser"),
                        self.settings.file_tree_html_click_opens_browser,
                        false,
                        |this, cx| this.toggle_file_tree_html_click_opens_browser(cx),
                    ),
                ),
            ],
        );
        let data_group = self.settings_group(
            &palette,
            "settings.browser.data",
            None,
            vec![
                self.settings_row(
                    &palette,
                    "chromeBrowserDataImport",
                    self.tr("settings.browser.chrome_import").to_owned(),
                    Some(import_status),
                    Button::new("settings-browser-import-chrome")
                        .secondary()
                        .compact()
                        .small()
                        .label(if self.browser_import_busy {
                            self.tr("settings.browser.importing")
                        } else {
                            self.tr("settings.browser.import_button")
                        })
                        .disabled(self.browser_import_busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_import_chrome_data(window, cx);
                        }))
                        .into_any_element(),
                ),
                self.settings_row(
                    &palette,
                    "embeddedBrowserClearCache",
                    self.tr("settings.browser.clear_cache").to_owned(),
                    Some(
                        self.tr("settings.browser.clear_cache_description")
                            .to_owned(),
                    ),
                    Button::new("settings-browser-clear-cache")
                        .secondary()
                        .compact()
                        .small()
                        .label(self.tr("settings.browser.clear_cache"))
                        .disabled(self.browser_clear_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_clear_data_request(
                                crate::browser_data::BrowserDataClearMode::Cache,
                                false,
                                cx,
                            );
                        }))
                        .into_any_element(),
                ),
                self.settings_row(
                    &palette,
                    "embeddedBrowserClearAll",
                    self.tr("settings.browser.clear_all").to_owned(),
                    Some(self.tr("settings.browser.clear_all_description").to_owned()),
                    Button::new("settings-browser-clear-all")
                        .secondary()
                        .compact()
                        .small()
                        .label(if self.browser_clear_all_confirm {
                            self.tr("settings.browser.clear_all_confirm")
                        } else {
                            self.tr("settings.browser.clear_all")
                        })
                        .disabled(self.browser_clear_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_clear_data_request(
                                crate::browser_data::BrowserDataClearMode::All,
                                true,
                                cx,
                            );
                        }))
                        .into_any_element(),
                ),
            ],
        );
        let sites_group = self.settings_group(
            &palette,
            "settings.browser.sites",
            None,
            vec![
                self.settings_row(
                    &palette,
                    "embeddedBrowserSitePermissions",
                    self.tr("settings.browser.site_permissions").to_owned(),
                    Some(format!(
                        "{} · {}",
                        self.tr("settings.browser.site_permissions_count"),
                        permission_count
                    )),
                    Button::new("settings-browser-open-sites")
                        .secondary()
                        .compact()
                        .small()
                        .label(self.tr("settings.browser.open_sites"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_browser_sites_from_settings(window, cx);
                        }))
                        .into_any_element(),
                ),
                self.settings_row(
                    &palette,
                    "embeddedBrowserViewportPreference",
                    self.tr("settings.browser.viewport_preference").to_owned(),
                    Some(viewport_summary),
                    Button::new("settings-browser-reset-viewport")
                        .secondary()
                        .compact()
                        .small()
                        .label(self.tr("settings.browser.reset_viewport"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_reset_viewport_preference(window, cx);
                        }))
                        .into_any_element(),
                ),
            ],
        );
        v_flex()
            .gap_3()
            .child(security_group)
            .child(data_group)
            .child(sites_group)
            .into_any_element()
    }

    /// 语言下拉选择器（`Select` 风格弹出菜单，10 语种 + 跟随系统勾选态）。
    fn render_locale_selector(&self, palette: &theme::Palette) -> AnyElement {
        let locale = self.locale;
        let current_pref = self.settings.locale_preference;
        let current_native = current_pref.native_label(locale);
        let weak = self.self_weak.clone();
        let a11y = self.tr("settings.locale");

        let dropdown = Button::new("setting-locale-select")
            .secondary()
            .compact()
            .small()
            .min_w(px(164.))
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(palette.border_strong))
            .bg(rgb(palette.paper))
            .text_color(rgb(palette.ink))
            .dropdown_caret(true)
            .label(current_native)
            .accessibility_label(a11y)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.accessibility_label(a11y);
                for pref in crate::i18n::LocalePreference::ALL {
                    let selected = current_pref == pref;
                    let label = pref.native_label(locale);
                    let weak_select = weak.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(selected).on_click(
                        move |_, _, cx| {
                            if let Some(entity) = weak_select.upgrade() {
                                entity.update(cx, |this, cx| {
                                    this.set_locale_preference(pref, cx);
                                });
                            }
                        },
                    ));
                }
                menu
            })
            .into_any_element();

        self.settings_row(
            palette,
            "general.locale",
            self.tr("settings.locale").to_owned(),
            Some(self.tr("settings.localeDescription").to_owned()),
            dropdown,
        )
    }

    fn render_settings_general(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let workspace_rows = vec![self.render_locale_selector(&palette)];

        let mut runtime_rows = vec![
            self.settings_row(
                &palette,
                "general.notification",
                self.tr("settings.notification").to_owned(),
                Some(self.tr("settings.notificationDescription").to_owned()),
                self.render_settings_switch(
                    &palette,
                    "setting-task-notifications",
                    self.tr("settings.notification"),
                    self.settings.task_notification_enabled,
                    false,
                    |this, cx| this.toggle_task_notifications(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "general.notificationSound",
                self.tr("settings.notificationSound").to_owned(),
                Some(self.tr("settings.notificationSoundDescription").to_owned()),
                self.render_settings_switch(
                    &palette,
                    "setting-notification-sound",
                    self.tr("settings.notificationSound"),
                    self.settings.task_notification_sound_enabled,
                    !self.settings.task_notification_enabled,
                    |this, cx| this.toggle_notification_sound(cx),
                ),
            ),
        ];
        if cfg!(any(target_os = "windows", target_os = "linux")) {
            runtime_rows.push(
                self.settings_row(
                    &palette,
                    "general.closeToTray",
                    self.tr("settings.closeToTrayOnWindows").to_owned(),
                    Some(
                        self.tr("settings.closeToTrayOnWindowsDescription")
                            .to_owned(),
                    ),
                    self.render_settings_switch(
                        &palette,
                        "setting-close-to-tray",
                        self.tr("settings.closeToTrayOnWindows"),
                        self.settings.close_to_tray_on_windows,
                        false,
                        |this, cx| this.toggle_close_to_tray(cx),
                    ),
                ),
            );
        }
        runtime_rows.push(
            self.settings_row(
                &palette,
                "general.keepAwake",
                self.tr("settings.keepAwakeWhileRunning").to_owned(),
                Some(
                    self.tr("settings.keepAwakeWhileRunningDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-keep-awake",
                    self.tr("settings.keepAwakeWhileRunning"),
                    self.settings.keep_awake_while_running,
                    false,
                    |this, cx| this.toggle_keep_awake(cx),
                ),
            ),
        );

        let terminal_font_control = h_flex()
            .gap_2()
            .items_center()
            .w(px(280.))
            .max_w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py(px(2.))
                    .font_family(theme::font_mono())
                    .child(
                        Textarea::new(&self.terminal_font_input)
                            .aria_label(self.tr("settings.terminal_font"))
                            .appearance(false)
                            .bordered(false)
                            .h(px(28.)),
                    ),
            )
            .child(
                Button::new("setting-save-terminal-font")
                    .primary()
                    .compact()
                    .small()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(self.tr("settings.terminal_font_save"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_terminal_font(cx);
                    })),
            )
            .into_any_element();
        let mut terminal_rows = vec![self.settings_row(
            &palette,
            "general.terminalFontFamily",
            self.tr("settings.terminal_font").to_owned(),
            Some(self.tr("settings.terminalFontFamilyDescription").to_owned()),
            terminal_font_control,
        )];
        if cfg!(target_os = "windows") {
            let shell_label = match &self.settings.integrated_terminal_shell {
                Some(selection) => format!("{} · {}", selection.label, selection.path),
                None => self.tr("settings.integratedTerminalShell.auto").to_owned(),
            };
            terminal_rows.push(
                self.settings_row(
                    &palette,
                    "general.integratedTerminalShell",
                    self.tr("settings.integratedTerminalShell").to_owned(),
                    Some(
                        self.tr("settings.integratedTerminalShellDescription")
                            .to_owned(),
                    ),
                    Button::new("setting-integrated-terminal-shell")
                        .secondary()
                        .compact()
                        .small()
                        .dropdown_caret(true)
                        .label(truncate_chars(&shell_label, 34))
                        .disabled(self.terminal_shell_options.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cycle_integrated_terminal_shell(cx);
                        }))
                        .into_any_element(),
                ),
            );
        }

        let follow_system = self.settings.resolved_http_proxy_mode() == "system";
        let mut network_rows = vec![
            self.settings_row(
                &palette,
                "general.httpProxyFollowSystem",
                self.tr("settings.httpProxyFollowSystem").to_owned(),
                Some(
                    self.tr("settings.httpProxyFollowSystemDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-http-proxy-mode",
                    self.tr("settings.httpProxyFollowSystem"),
                    follow_system,
                    false,
                    |this, cx| this.cycle_http_proxy_mode(cx),
                ),
            ),
        ];
        if !follow_system {
            network_rows.push(self.settings_row(
                &palette,
                "general.httpProxy",
                self.tr("settings.httpProxy").to_owned(),
                Some(self.tr("settings.httpProxyDescription").to_owned()),
                self.settings_text_field(
                    "setting-http-proxy-input",
                    &self.http_proxy_input,
                    "setting-save-http-proxy",
                    |this, cx| this.save_http_proxy(cx),
                    palette,
                    cx,
                ),
            ));
        }
        network_rows.push(self.settings_row(
            &palette,
            "general.httpProxyNoProxy",
            self.tr("settings.httpProxyNoProxy").to_owned(),
            Some(self.tr("settings.httpProxyNoProxyDescription").to_owned()),
            self.settings_text_field(
                "setting-http-proxy-no-proxy-input",
                &self.http_proxy_no_proxy_input,
                "setting-save-http-proxy-no-proxy",
                |this, cx| this.save_http_proxy_no_proxy(cx),
                palette,
                cx,
            ),
        ));
        let ca_control = h_flex()
            .gap_2()
            .items_center()
            .flex_wrap()
            .w(px(300.))
            .max_w_full()
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py(px(2.))
                    .font_family(theme::font_mono())
                    .child(
                        Textarea::new(&self.http_proxy_ca_cert_path_input)
                            .aria_label(self.tr("settings.httpProxyCaCertPath"))
                            .appearance(false)
                            .bordered(false)
                            .h(px(28.)),
                    ),
            )
            .child(
                Button::new("setting-pick-ca-cert")
                    .secondary()
                    .compact()
                    .small()
                    .label(self.tr("settings.httpProxyCaCertChoose"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_http_proxy_ca_cert(window, cx);
                    })),
            )
            .child(
                Button::new("setting-save-ca-cert")
                    .primary()
                    .compact()
                    .small()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(self.tr("settings.proxy_save"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_http_proxy_ca_cert_path(cx);
                    })),
            )
            .into_any_element();
        network_rows.push(
            self.settings_row(
                &palette,
                "general.httpProxyCaCertPath",
                self.tr("settings.httpProxyCaCertPath").to_owned(),
                Some(
                    self.tr("settings.httpProxyCaCertPathDescription")
                        .to_owned(),
                ),
                ca_control,
            ),
        );
        network_rows.push(
            div()
                .px_2()
                .text_size(ui_px(10.))
                .text_color(rgb(palette.ink_subtle))
                .child(self.tr("settings.proxy_saved_hint"))
                .into_any_element(),
        );

        let current_data_base = crate::paths::ShellPaths::resolve()
            .map(|paths| paths.data_base().to_string_lossy().into_owned())
            .or_else(|| self.settings.data_base_dir.clone())
            .unwrap_or_else(|| "—".to_owned());
        let current_data_base_label = i18n_format(
            locale,
            "settings.data_base_dir.current",
            &[("path", current_data_base.as_str())],
        );
        let data_dir_busy = self.data_base_dir_busy;
        let mut data_dir_control = v_flex().gap_2().w(px(320.)).max_w_full().child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .font_family(theme::font_mono())
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(current_data_base_label),
                )
                .child(
                    Button::new("setting-data-base-dir-choose")
                        .secondary()
                        .compact()
                        .small()
                        .label(self.tr("settings.data_base_dir.choose"))
                        .disabled(data_dir_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pick_data_base_dir(cx);
                        })),
                ),
        );
        if let Some(pending) = self.data_base_dir_pending.clone() {
            data_dir_control = data_dir_control.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .font_semibold()
                            .text_size(ui_px(12.))
                            .child(self.tr("settings.data_base_dir.confirm_title")),
                    )
                    .child(
                        div()
                            .font_family(theme::font_mono())
                            .text_size(ui_px(11.))
                            .child(pending.to_string_lossy().into_owned()),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("settings.data_base_dir.confirm_description")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("setting-data-base-dir-confirm")
                                    .primary()
                                    .compact()
                                    .small()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("settings.data_base_dir.confirm_action"))
                                    .disabled(data_dir_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_data_base_dir_migration(cx);
                                    })),
                            )
                            .child(
                                Button::new("setting-data-base-dir-cancel")
                                    .secondary()
                                    .compact()
                                    .small()
                                    .label(self.tr("settings.data_base_dir.confirm_cancel"))
                                    .disabled(data_dir_busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_data_base_dir_migration(cx);
                                    })),
                            ),
                    ),
            );
        }
        if let Some(status) = self.data_base_dir_status.clone() {
            let color = if data_dir_busy {
                palette.brand
            } else {
                palette.ink_subtle
            };
            data_dir_control = data_dir_control.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(color))
                    .child(status),
            );
        }

        let storage_rows = vec![
            self.settings_row(
                &palette,
                "general.dataBaseDir",
                self.tr("settings.dataBaseDir").to_owned(),
                Some(self.tr("settings.data_base_dir.description").to_owned()),
                data_dir_control.into_any_element(),
            ),
            self.settings_row(
                &palette,
                "general.desktopChromiumHardwareAcceleration",
                self.tr("settings.desktopChromiumHardwareAcceleration")
                    .to_owned(),
                Some(
                    self.tr("settings.desktopChromiumHardwareAccelerationDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-hardware-acceleration",
                    self.tr("settings.desktopChromiumHardwareAcceleration"),
                    self.settings.desktop_chromium_hardware_acceleration_enabled,
                    false,
                    |this, cx| this.toggle_hardware_acceleration(cx),
                ),
            ),
            self.render_settings_updates_card(palette, cx),
            self.settings_row(
                &palette,
                "general.onboarding",
                self.tr("settings.onboarding").to_owned(),
                Some(self.tr("settings.onboardingDescription").to_owned()),
                Button::new("setting-open-onboarding")
                    .secondary()
                    .compact()
                    .small()
                    .label(self.tr("settings.onboardingOpen"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_onboarding_from_settings(cx);
                    }))
                    .into_any_element(),
            ),
        ];

        v_flex()
            .gap_4()
            .child(self.settings_group(
                &palette,
                "settings.general.group.workspace",
                Some("settings.general.group.workspaceDesc"),
                workspace_rows,
            ))
            .child(self.settings_group(
                &palette,
                "settings.general.group.notificationsAndRuntime",
                Some("settings.general.group.notificationsAndRuntimeDesc"),
                runtime_rows,
            ))
            .child(self.settings_group(
                &palette,
                "settings.general.group.terminal",
                Some("settings.general.group.terminalDesc"),
                terminal_rows,
            ))
            .child(self.settings_group(
                &palette,
                "settings.general.group.network",
                Some("settings.general.group.networkDesc"),
                network_rows,
            ))
            .child(self.settings_group(
                &palette,
                "settings.general.group.systemAndStorage",
                Some("settings.general.group.systemAndStorageDesc"),
                storage_rows,
            ))
            .into_any_element()
    }

    fn settings_text_field(
        &self,
        input_id: &'static str,
        input: &Entity<TextareaState>,
        save_id: &'static str,
        save: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .gap_2()
            .items_center()
            .w(px(280.))
            .max_w_full()
            .child(
                div()
                    .id(input_id)
                    .flex_1()
                    .min_w_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py(px(2.))
                    .font_family(theme::font_mono())
                    .child(
                        Textarea::new(input)
                            .appearance(false)
                            .bordered(false)
                            .h(px(28.)),
                    ),
            )
            .child(
                Button::new(save_id)
                    .primary()
                    .compact()
                    .small()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(self.tr("settings.proxy_save"))
                    .on_click(cx.listener(move |this, _, _, cx| save(this, cx))),
            )
            .into_any_element()
    }

    /// 五卡宣纸主题画廊（跟随系统 + 四套宣纸纸墨卡）：
    /// 采用严格等宽网格（宽屏 3 列 / 窄屏 2 列），内置衬线标题微缩预览、真实侧栏/纸面/卡片/强调色骨架与选中态 `focus_ring` 描边。
    fn render_theme_gallery(&self, palette: &theme::Palette, is_narrow: bool) -> AnyElement {
        let locale = self.locale;
        let highlighted = self.settings_highlight.as_deref() == Some("appearance.theme");
        let current_label = i18n_format(
            locale,
            "settings.theme.label",
            &[("value", t(locale, self.appearance.theme.i18n_key()))],
        );
        let mut group = RadioGroup::new("setting-theme-gallery")
            .axis(Axis::Horizontal)
            .aria_label(self.tr("settings.themeMode"))
            .w_full()
            .grid()
            .grid_cols(if is_narrow { 2 } else { 3 })
            .gap_3();
        for (index, pref) in THEME_GALLERY_PREFERENCES.into_iter().enumerate() {
            let selected = self.appearance.theme == pref;
            let name = t(locale, pref.i18n_key());
            let desc = t(locale, theme_desc_key(pref));
            let weak = self.self_weak.clone();
            let card = Radio::new(format!("setting-theme-card-{}", pref.key()))
                .checked(selected)
                .set_position(index + 1, THEME_GALLERY_PREFERENCES.len())
                .accessibility_label(format!("{name} — {desc}"))
                .aria_description(desc)
                .cursor_pointer()
                .w_full()
                .min_w_0()
                .rounded(px(12.))
                .when(selected, |el| {
                    el.border_2()
                        .p(px(9.))
                        .border_color(rgb(palette.focus_ring))
                        .bg(rgb(palette.selected))
                        .shadow_xs()
                })
                .when(!selected, |el| {
                    el.border_1()
                        .p(px(10.))
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                })
                .on_change(move |next, _, _, cx| {
                    if next && let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| {
                            this.set_theme_preference(pref, cx);
                        });
                    }
                })
                .child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(render_theme_swatch_preview(pref, palette))
                        .child(
                            v_flex()
                                .w_full()
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .font_family(theme::font_display())
                                                .font_semibold()
                                                .text_size(ui_px(13.))
                                                .text_color(rgb(palette.ink))
                                                .child(name),
                                        )
                                        .child(if selected {
                                            h_flex()
                                                .flex_none()
                                                .items_center()
                                                .justify_center()
                                                .size(px(16.))
                                                .rounded_full()
                                                .bg(rgb(palette.primary))
                                                .child(
                                                    Icon::new(IconName::Check)
                                                        .size(px(10.))
                                                        .text_color(
                                                            rgb(palette.primary_foreground),
                                                        ),
                                                )
                                                .into_any_element()
                                        } else {
                                            div()
                                                .flex_none()
                                                .size(px(16.))
                                                .rounded_full()
                                                .border_1()
                                                .border_color(rgb(palette.border_strong))
                                                .into_any_element()
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(desc),
                                ),
                        ),
                );
            group = group.child(card);
        }
        v_flex()
            .id("settings-row-appearance.theme")
            .gap_3()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(if highlighted {
                palette.focus_ring
            } else {
                palette.border
            }))
            .bg(rgb(if highlighted {
                palette.selected
            } else {
                palette.card
            }))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_px(13.))
                                    .text_color(rgb(palette.ink))
                                    .child(self.tr("settings.themeMode")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("settings.themeModeDescription")),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_2()
                            .py(px(3.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.surface))
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(current_label),
                    ),
            )
            .child(group)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_font_stepper(
        &self,
        palette: &theme::Palette,
        dec_id: &'static str,
        value_id: &'static str,
        inc_id: &'static str,
        group_label: &'static str,
        value: u16,
        min: u16,
        max: u16,
        cx: &mut Context<Self>,
        on_step: impl Fn(&mut Self, i16, &mut Context<Self>) + Copy + 'static,
    ) -> AnyElement {
        h_flex()
            .id(value_id)
            .role(Role::Group)
            .aria_label(group_label)
            .gap_1()
            .items_center()
            .p(px(2.))
            .rounded(px(8.))
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(rgb(palette.border))
            .child(
                Button::new(dec_id)
                    .ghost()
                    .compact()
                    .small()
                    .rounded(px(6.))
                    .icon(Icon::new(IconName::Minus).size(px(12.)))
                    .accessibility_label(self.tr("settings.font_decrease"))
                    .disabled(value <= min)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_step(this, -1, cx);
                    })),
            )
            .child(
                div()
                    .min_w(px(52.))
                    .px_2()
                    .py(px(2.))
                    .rounded(px(6.))
                    .bg(rgb(palette.card))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .text_center()
                    .font_family(theme::font_mono())
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink))
                    .child(format!("{value} px")),
            )
            .child(
                Button::new(inc_id)
                    .ghost()
                    .compact()
                    .small()
                    .rounded(px(6.))
                    .icon(Icon::new(IconName::Plus).size(px(12.)))
                    .accessibility_label(self.tr("settings.font_increase"))
                    .disabled(value >= max)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_step(this, 1, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_settings_appearance(
        &self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let is_narrow = f32::from(window.viewport_size().width) < 640.0;
        let zoom_label = crate::window_state::zoom_percent_label(self.zoom_level);
        let saved_size = crate::window_state::persistable_window_size(window.window_bounds());
        let size_label = format!("{} × {}", saved_size.width, saved_size.height);

        let appearance_rows = vec![
            self.render_theme_gallery(&palette, is_narrow),
            self.settings_row(
                &palette,
                "appearance.uiFontSize",
                self.tr("settings.uiFontSize").to_owned(),
                Some(self.tr("settings.uiFontSizeDescription").to_owned()),
                self.render_font_stepper(
                    &palette,
                    "setting-ui-font-dec",
                    "setting-ui-font-value",
                    "setting-ui-font-inc",
                    self.tr("settings.uiFontSize"),
                    self.appearance.ui_font_size_px,
                    crate::appearance::MIN_UI_FONT_SIZE_PX,
                    crate::appearance::MAX_UI_FONT_SIZE_PX,
                    cx,
                    |this, delta, cx| this.step_ui_font_size(delta, cx),
                ),
            ),
            self.settings_row(
                &palette,
                "appearance.codeFontSize",
                self.tr("settings.fontSize").to_owned(),
                Some(self.tr("settings.fontSizeDescription").to_owned()),
                self.render_font_stepper(
                    &palette,
                    "setting-code-font-dec",
                    "setting-code-font-value",
                    "setting-code-font-inc",
                    self.tr("settings.fontSize"),
                    self.appearance.code_font_size_px,
                    crate::appearance::MIN_CODE_FONT_SIZE_PX,
                    crate::appearance::MAX_CODE_FONT_SIZE_PX,
                    cx,
                    |this, delta, cx| this.step_code_font_size(delta, cx),
                ),
            ),
            self.settings_row(
                &palette,
                "appearance.highContrast",
                self.tr("settings.high_contrast").to_owned(),
                Some(self.tr("settings.high_contrast_desc").to_owned()),
                self.render_settings_switch(
                    &palette,
                    "setting-high-contrast",
                    self.tr("settings.high_contrast"),
                    self.appearance.high_contrast,
                    false,
                    |this, cx| this.toggle_high_contrast(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "appearance.reducedMotion",
                self.tr("settings.reduced_motion").to_owned(),
                Some(self.tr("settings.reduced_motion_desc").to_owned()),
                self.render_settings_switch(
                    &palette,
                    "setting-reduced-motion",
                    self.tr("settings.reduced_motion"),
                    self.appearance.reduced_motion,
                    false,
                    |this, cx| this.toggle_reduced_motion(cx),
                ),
            ),
        ];

        let zoom_control = h_flex()
            .id("setting-zoom-controls")
            .role(Role::Group)
            .aria_label(self.tr("settings.zoom_section"))
            .gap_1()
            .items_center()
            .flex_wrap()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .child(
                        Button::new("setting-zoom-out")
                            .ghost()
                            .compact()
                            .small()
                            .rounded(px(6.))
                            .icon(Icon::new(IconName::Minus).size(px(12.)))
                            .accessibility_label(self.tr("settings.zoom_out"))
                            .disabled(self.zoom_level <= crate::window_state::ZOOM_MIN_LEVEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom_out(cx);
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(52.))
                            .px_2()
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(rgb(palette.card))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .text_center()
                            .font_family(theme::font_mono())
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(zoom_label),
                    )
                    .child(
                        Button::new("setting-zoom-in")
                            .ghost()
                            .compact()
                            .small()
                            .rounded(px(6.))
                            .icon(Icon::new(IconName::Plus).size(px(12.)))
                            .accessibility_label(self.tr("settings.zoom_in"))
                            .disabled(self.zoom_level >= crate::window_state::ZOOM_MAX_LEVEL)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom_in(cx);
                            })),
                    ),
            )
            .child(
                Button::new("setting-zoom-reset")
                    .secondary()
                    .compact()
                    .small()
                    .label(self.tr("settings.zoom_reset"))
                    .disabled(self.zoom_level == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reset_zoom(cx);
                    })),
            )
            .into_any_element();
        let window_control = h_flex()
            .gap_2()
            .items_center()
            .flex_wrap()
            .child(
                div()
                    .font_family(theme::font_mono())
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(i18n_format(
                        locale,
                        "settings.window_size",
                        &[("size", size_label.as_str())],
                    )),
            )
            .child(
                Button::new("setting-window-reset")
                    .secondary()
                    .compact()
                    .small()
                    .label(self.tr("settings.window_size_reset"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reset_window_size(window, cx);
                    }))
                    .into_any_element(),
            )
            .into_any_element();
        let zoom_rows = vec![
            self.settings_row(
                &palette,
                "appearance.zoom",
                self.tr("settings.zoom_section").to_owned(),
                Some(self.tr("settings.zoom_section_description").to_owned()),
                zoom_control,
            ),
            self.settings_row(
                &palette,
                "appearance.windowSize",
                self.tr("settings.window_size_reset").to_owned(),
                None,
                window_control,
            ),
        ];

        v_flex()
            .gap_4()
            .child(self.settings_group(&palette, "settings.appearanceTitle", None, appearance_rows))
            .child(self.settings_group(&palette, "settings.zoom_section", None, zoom_rows))
            .into_any_element()
    }

    fn render_settings_agent_behavior(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let tool_search_key = match self.settings.tool_search_mode.as_str() {
            "auto" => "settings.tool_search.auto",
            "local" => "settings.tool_search.local",
            _ => "settings.tool_search.off",
        };
        let dynamic_workflow_key = match self.settings.dynamic_workflow_mode.as_str() {
            "alwaysOn" => "settings.dynamic_workflow.alwaysOn",
            "onDemand" => "settings.dynamic_workflow.onDemand",
            _ => "settings.dynamic_workflow.disabled",
        };

        let tools_rows = vec![
            self.settings_row(
                &palette,
                "agentBehavior.toolSearch",
                self.tr("settings.toolSearch").to_owned(),
                Some(self.tr("settings.toolSearchDescription").to_owned()),
                Button::new("setting-tool-search")
                    .secondary()
                    .compact()
                    .small()
                    .dropdown_caret(true)
                    .label(i18n_format(
                        locale,
                        "settings.tool_search",
                        &[("value", t(locale, tool_search_key))],
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_tool_search_mode(cx);
                    }))
                    .into_any_element(),
            ),
            self.settings_row(
                &palette,
                "agentBehavior.nativeSearchEnhancements",
                self.tr("settings.nativeSearchEnhancements").to_owned(),
                Some(
                    self.tr("settings.nativeSearchEnhancementsDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-native-search",
                    self.tr("settings.nativeSearchEnhancements"),
                    self.settings.native_search,
                    false,
                    |this, cx| this.toggle_native_search(cx),
                ),
            ),
        ];

        let reply_control = h_flex()
            .gap_2()
            .items_center()
            .w(px(280.))
            .max_w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py(px(2.))
                    .child(
                        Textarea::new(&self.reply_language_input)
                            .aria_label(self.tr("settings.replyLanguage"))
                            .appearance(false)
                            .bordered(false)
                            .h(px(28.)),
                    ),
            )
            .child(
                Button::new("setting-save-language")
                    .primary()
                    .compact()
                    .small()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(self.tr("common.save"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_reply_language(cx);
                    })),
            )
            .into_any_element();
        let interaction_rows = vec![
            self.settings_row(
                &palette,
                "agentBehavior.replyLanguage",
                self.tr("settings.replyLanguage").to_owned(),
                Some(self.tr("settings.replyLanguageDescription").to_owned()),
                reply_control,
            ),
            self.settings_row(
                &palette,
                "agentBehavior.askUserQuestionAutoResolution",
                self.tr("settings.askUserQuestionAutoResolution").to_owned(),
                Some(
                    self.tr("settings.askUserQuestionAutoResolutionDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-auto-resolution",
                    self.tr("settings.askUserQuestionAutoResolution"),
                    self.settings.ask_auto_resolution,
                    false,
                    |this, cx| this.toggle_auto_resolution(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "agentBehavior.dynamicWorkflows",
                self.tr("settings.dynamicWorkflow").to_owned(),
                Some(self.tr("settings.dynamicWorkflowDescription").to_owned()),
                Button::new("setting-dynamic-workflow")
                    .secondary()
                    .compact()
                    .small()
                    .dropdown_caret(true)
                    .label(i18n_format(
                        locale,
                        "settings.dynamic_workflow",
                        &[("value", t(locale, dynamic_workflow_key))],
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_dynamic_workflow_mode(cx);
                    }))
                    .into_any_element(),
            ),
            self.settings_row(
                &palette,
                "agentBehavior.modelIoFullRetention",
                self.tr("settings.modelIoFullRetention").to_owned(),
                Some(
                    self.tr("settings.modelIoFullRetentionDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-full-retention",
                    self.tr("settings.modelIoFullRetention"),
                    self.settings.full_retention_enabled,
                    false,
                    |this, cx| this.toggle_full_retention(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "agentBehavior.proactiveSuggestions",
                self.tr("settings.proactiveSuggestions").to_owned(),
                Some(
                    self.tr("settings.proactiveSuggestionsDescription")
                        .to_owned(),
                ),
                self.render_settings_switch(
                    &palette,
                    "setting-proactive-suggestions",
                    self.tr("settings.proactiveSuggestions"),
                    self.settings.proactive_suggestions_enabled,
                    false,
                    |this, cx| this.toggle_proactive_suggestions(cx),
                ),
            ),
        ];

        v_flex()
            .gap_4()
            .child(
                self.settings_group(&palette, "settings.agentBehavior.group.tools", None, {
                    let mut rows = tools_rows;
                    rows.push(
                        div()
                            .px_2()
                            .text_size(ui_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("settings.tool_search_hint"))
                            .into_any_element(),
                    );
                    rows
                }),
            )
            .child(self.settings_group(
                &palette,
                "settings.agentBehavior.title",
                None,
                interaction_rows,
            ))
            .into_any_element()
    }

    fn render_settings_archives(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let locale = self.locale;
        let rows = vec![
            self.settings_row(
                &palette,
                "archives.taskAutoArchive",
                self.tr("settings.taskAutoArchive").to_owned(),
                Some(self.tr("settings.taskAutoArchiveDescription").to_owned()),
                self.render_settings_switch(
                    &palette,
                    "setting-task-auto-archive",
                    self.tr("settings.taskAutoArchive"),
                    self.settings.task_auto_archive_enabled,
                    false,
                    |this, cx| this.toggle_task_auto_archive(cx),
                ),
            ),
            self.settings_row(
                &palette,
                "archives.taskAutoArchiveDays",
                self.tr("settings.taskAutoArchiveDays").to_owned(),
                Some(i18n_format(
                    locale,
                    "settings.taskAutoArchiveDaysDescription",
                    &[(
                        "days",
                        &self.settings.task_auto_archive_older_than_days.to_string(),
                    )],
                )),
                Button::new("setting-task-auto-archive-days")
                    .secondary()
                    .compact()
                    .small()
                    .dropdown_caret(true)
                    .label(i18n_format(
                        locale,
                        "settings.task_auto_archive_days",
                        &[(
                            "days",
                            &self.settings.task_auto_archive_older_than_days.to_string(),
                        )],
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cycle_task_auto_archive_days(cx);
                    }))
                    .into_any_element(),
            ),
            h_flex()
                .justify_end()
                .pt_1()
                .child(
                    Button::new("setting-open-storage-cleanup")
                        .secondary()
                        .compact()
                        .small()
                        .icon(Icon::new(IconName::HardDrive).size(px(13.)))
                        .label(self.tr("settings.archives.open_storage"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_storage_panel_from_settings(cx);
                        })),
                )
                .into_any_element(),
        ];
        v_flex()
            .gap_3()
            .child(self.settings_group(&palette, "archives.nav", None, rows))
            .into_any_element()
    }
}
