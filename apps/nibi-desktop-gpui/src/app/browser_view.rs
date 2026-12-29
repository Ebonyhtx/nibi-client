//! 内置浏览器侧栏视图（W2-08）：标签/工具栏/新标签页/权限提示/站点权限/设计模式面板渲染。
//!
//! 布局是确定的（右侧固定宽度覆盖层 + 固定头部高度），WebView2 子窗口的物理矩形由
//! `sync_browser_host_layout` 直接按窗口 viewport 计算，不依赖 GPUI 覆盖层命中测试。

use crate::app::*;
use crate::browser::{BrowserViewportMode, display_browser_url, resolve_browser_viewport_layout};
use crate::browser_design::{
    BrowserDesignState, DESIGN_STYLE_PROPERTIES, DesignPageSignals, DesignSaveState,
};
use crate::browser_design_source::DesignWriteHistory;
use gpui_kit::component::StyledExt as _;

pub(in crate::app) const BROWSER_PANEL_WIDTH: f32 = 560.0;
pub(in crate::app) const BROWSER_HEADER_HEIGHT: f32 = 34.0;
pub(in crate::app) const BROWSER_TABS_HEIGHT: f32 = 32.0;
pub(in crate::app) const BROWSER_TOOLBAR_HEIGHT: f32 = 40.0;
pub(in crate::app) const BROWSER_FOOTER_HEIGHT: f32 = 24.0;
pub(in crate::app) const BROWSER_DESIGN_INSPECTOR_WIDTH: f32 = 256.0;

const BROWSER_DESIGN_STYLE_PROPERTY_LABELS: [(&str, &str); 8] = [
    ("color", "browser.design.prop.color"),
    ("background", "browser.design.prop.background"),
    ("fontSize", "browser.design.prop.font_size"),
    ("fontWeight", "browser.design.prop.font_weight"),
    ("textAlign", "browser.design.prop.text_align"),
    ("borderRadius", "browser.design.prop.border_radius"),
    ("padding", "browser.design.prop.padding"),
    ("opacity", "browser.design.prop.opacity"),
];

#[derive(Debug, Clone)]
pub(crate) struct BrowserTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub ready: bool,
    pub navigated: bool,
    pub error: Option<String>,
    pub cert_error: bool,
    pub load_error_code: Option<i64>,
    pub guest_failure: Option<String>,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub design: BrowserDesignState,
    pub design_history: DesignWriteHistory,
    pub design_signals: DesignPageSignals,
    pub design_source_path: Option<PathBuf>,
    pub downloading: usize,
}

impl BrowserTab {
    pub(in crate::app) fn new(id: String) -> Self {
        Self {
            id,
            title: String::new(),
            url: String::new(),
            loading: false,
            ready: false,
            navigated: false,
            error: None,
            cert_error: false,
            load_error_code: None,
            guest_failure: None,
            can_go_back: false,
            can_go_forward: false,
            design: BrowserDesignState::default(),
            design_history: DesignWriteHistory::default(),
            design_signals: DesignPageSignals::default(),
            design_source_path: None,
            downloading: 0,
        }
    }

    pub(in crate::app) fn display_title(&self) -> String {
        if !self.title.trim().is_empty() {
            self.title.trim().to_owned()
        } else if self.navigated && !self.url.is_empty() {
            display_browser_url(&self.url)
        } else {
            String::new()
        }
    }

    pub(in crate::app) fn is_local_preview(&self) -> bool {
        crate::browser_design::is_design_source_page_url(&self.url)
            || crate::browser_preview::is_local_preview_url(&self.url)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrowserScriptRequest {
    InstallDesignRuntime {
        tab_id: String,
    },
    ReadDesignSignals {
        tab_id: String,
    },
    ReadDesignInfo {
        tab_id: String,
    },
    DesignCommand {
        tab_id: String,
        command_type: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct BrowserPermissionPrompt {
    pub tab_id: String,
    pub origin: String,
    pub permission: String,
    pub media_types: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct BrowserPendingExport {
    pub request_id: String,
    pub started_at: std::time::Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct BrowserContentGeometry {
    pub panel_x: f32,
    pub content_x: f32,
    pub content_y: f32,
    pub content_width: f32,
    pub content_height: f32,
    pub scale_factor: f32,
}

impl BrowserContentGeometry {
    pub(in crate::app) fn compute(
        viewport_width: f32,
        viewport_height: f32,
        scale_factor: f32,
        design_inspector_open: bool,
    ) -> Self {
        let panel_x = (viewport_width - BROWSER_PANEL_WIDTH).max(0.0);
        let content_y = BROWSER_HEADER_HEIGHT + BROWSER_TABS_HEIGHT + BROWSER_TOOLBAR_HEIGHT;
        let content_height = (viewport_height - content_y - BROWSER_FOOTER_HEIGHT).max(0.0);
        let content_width = (BROWSER_PANEL_WIDTH
            - if design_inspector_open {
                BROWSER_DESIGN_INSPECTOR_WIDTH
            } else {
                0.0
            })
        .max(0.0);
        Self {
            panel_x,
            content_x: panel_x,
            content_y,
            content_width,
            content_height,
            scale_factor: if scale_factor.is_finite() && scale_factor > 0.0 {
                scale_factor
            } else {
                1.0
            },
        }
    }

    pub(in crate::app) fn webview_rect(
        &self,
        layout: &crate::browser::BrowserViewportLayout,
    ) -> crate::browser_host::BrowserHostRect {
        crate::browser_host::BrowserHostRect::from_logical(
            self.content_x + layout.x,
            self.content_y + layout.y,
            layout.width,
            layout.height,
            self.scale_factor as f64,
        )
    }
}

impl NibiDesktopApp {
    pub(in crate::app) fn browser_active_tab(&self) -> Option<&BrowserTab> {
        let active = self.browser_active_tab_id.as_deref()?;
        self.browser_tabs.iter().find(|tab| tab.id == active)
    }

    pub(in crate::app) fn browser_tab_by_id(&self, tab_id: &str) -> Option<&BrowserTab> {
        self.browser_tabs.iter().find(|tab| tab.id == tab_id)
    }

    pub(in crate::app) fn browser_tab_by_id_mut(
        &mut self,
        tab_id: &str,
    ) -> Option<&mut BrowserTab> {
        self.browser_tabs.iter_mut().find(|tab| tab.id == tab_id)
    }

    pub(in crate::app) fn browser_design_inspector_open(&self) -> bool {
        self.browser_active_tab()
            .is_some_and(|tab| tab.design.panel_open && tab.design_source_path.is_some())
    }

    pub(in crate::app) fn browser_content_geometry(
        &self,
        window: &Window,
    ) -> BrowserContentGeometry {
        let viewport = window.viewport_size();
        BrowserContentGeometry::compute(
            f32::from(viewport.width),
            f32::from(viewport.height),
            window.scale_factor(),
            self.browser_design_inspector_open(),
        )
    }

    pub(in crate::app) fn browser_webview_viewport_layout(
        &self,
        window: &Window,
    ) -> (
        BrowserContentGeometry,
        crate::browser::BrowserViewportLayout,
    ) {
        let geometry = self.browser_content_geometry(window);
        let layout = resolve_browser_viewport_layout(
            geometry.content_width,
            geometry.content_height,
            1.0,
            &self.settings.embedded_browser_viewport_preference,
        );
        (geometry, layout)
    }

    pub(in crate::app) fn browser_modal_blocks_webview(&self) -> bool {
        self.workspace_onboarding
            || self.share_panel_open
            || self.external_import_open
            || self.about_open
            || self.updater_ui.has_blocking_overlay()
            || self.relay_v2.has_blocking_overlay()
            || self.preinstalled_tools_open
            || self.resource_manager.open
            || self.trajectory_viewer.open
            || self.feedback_center.open
            || self.worktree_panel_open
            || self.worktree_quit_confirm
            || self.worktree_active_creation.is_some()
            || self.delete_confirm
            || self.delete_archived_confirm
            || self.deletion_loading
            || self.deletion_preview.is_some()
            || self.deletion_error.is_some()
            || self.settings_menu_open
            || self.session_actions_menu_open
            || self.workbench_menu_open
            || self.composer_plus_menu_open
            || self.provider_panel_open
            || self.usage_panel_open
            || self.debug_panel_open
            || self.plans_panel_open
            || self.resource_panel_open
            || self.context_panel_open
            || self.account_panel_open
            || self.subagent_panel_open
            || self.attachment_panel_open
            || self.storage_panel_open
            || self.artifact_panel_open
            || self.workflow_panel_open
            || self.projects_panel_open
            || self.model_menu_open
            || self.workspace_menu_open
            || self.worktree_ref_menu_open
    }

    pub(in crate::app) fn browser_webview_should_show(&self) -> bool {
        if !self.browser_panel_open
            || self.browser_modal_blocks_webview()
            || self.browser_sites_open
            || self.browser_permission_prompt.is_some()
        {
            return false;
        }
        self.browser_active_tab().is_some_and(|tab| {
            tab.navigated && tab.error.is_none() && tab.guest_failure.is_none() && !tab.cert_error
        })
    }

    /// 按固定布局同步 WebView2 子窗口的物理 bounds / 缩放 / 显隐（每次 render 与窗口尺寸变化时调用）。
    pub(in crate::app) fn sync_browser_host_layout(&mut self, window: &Window) {
        let (geometry, layout) = self.browser_webview_viewport_layout(window);
        let rect = geometry.webview_rect(&layout);
        // 窄屏（< 960px）检查器以全屏遮罩抽屉覆盖主区，需一并隐藏子 HWND 防止 airspace 穿透。
        let narrow_inspector_open = crate::app::render::is_narrow_inspector_drawer_open(
            f32::from(window.viewport_size().width),
            self.file_panel_open,
            self.git_panel_open,
            self.changes_panel_open,
        );
        let should_show = self.browser_webview_should_show() && !narrow_inspector_open;
        let active_id = self.browser_active_tab_id.clone();
        let host = &mut self.browser_host;
        for tab in &self.browser_tabs {
            let visible = should_show && active_id.as_deref() == Some(tab.id.as_str());
            if host.has_tab(&tab.id) {
                host.set_tab_bounds(&tab.id, rect);
                host.set_tab_visible(&tab.id, visible);
                if visible {
                    host.zoom_tab(&tab.id, layout.scale as f64);
                }
            }
        }
    }

    pub(in crate::app) fn browser_permission_label(&self, permission: &str) -> String {
        let key = match permission {
            "media" => "browser.permission.media",
            "geolocation" => "browser.permission.geolocation",
            "notifications" => "browser.permission.notifications",
            "clipboard-read" => "browser.permission.clipboard_read",
            "midi" => "browser.permission.midi",
            "window-management" => "browser.permission.window_management",
            "fileSystem" => "browser.permission.file_system",
            other => return other.to_owned(),
        };
        self.tr(key).to_owned()
    }

    fn browser_tab_title(&self, tab: &BrowserTab) -> String {
        let title = tab.display_title();
        if title.trim().is_empty() {
            self.tr("browser.new_tab.title").to_owned()
        } else {
            truncate_chars(&title, 26)
        }
    }

    pub(in crate::app) fn render_browser_panel(
        &mut self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = h_flex()
            .id("browser-header")
            .h(px(BROWSER_HEADER_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px_3()
            .border_b_1()
            .border_color(rgb(palette.border))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Globe).size(px(16.)))
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(13.))
                            .child(self.tr("browser.title")),
                    ),
            )
            .child(
                Button::new("browser-panel-close")
                    .ghost()
                    .compact()
                    .label(self.tr("common.close"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_browser_panel(window, cx);
                    })),
            );

        let mut tabs_bar = h_flex()
            .id("browser-tabs")
            .h(px(BROWSER_TABS_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(rgb(palette.border))
            .overflow_hidden();
        for tab in self.browser_tabs.clone() {
            let tab_id = tab.id.clone();
            let active = self.browser_active_tab_id.as_deref() == Some(tab_id.as_str());
            let title = self.browser_tab_title(&tab);
            let tab_button = Button::new(format!("browser-tab-{}", tab.id))
                .ghost()
                .compact()
                .label(title)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_browser_tab(&tab_id, window, cx);
                }));
            let close_id = tab.id.clone();
            tabs_bar = tabs_bar.child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.))
                    .px_1()
                    .bg(if active {
                        rgb(palette.card)
                    } else {
                        rgb(palette.sidebar)
                    })
                    .child(tab_button)
                    .child(
                        Button::new(format!("browser-tab-close-{}", tab.id))
                            .ghost()
                            .compact()
                            .label("×")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_browser_tab(&close_id, window, cx);
                            })),
                    ),
            );
        }
        tabs_bar = tabs_bar.child(
            Button::new("browser-new-tab")
                .ghost()
                .compact()
                .label("+")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.new_browser_tab(window, cx);
                })),
        );

        let toolbar = self.render_browser_toolbar(palette, cx);
        let content = self.render_browser_content(palette, window, cx);
        let footer = self.render_browser_footer(palette);

        v_flex()
            .id("browser-panel")
            .role(Role::Group)
            .aria_label(self.tr("browser.title"))
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(BROWSER_PANEL_WIDTH))
            .border_l_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(header)
            .child(tabs_bar)
            .child(toolbar)
            .child(content)
            .child(footer)
            .into_any_element()
    }

    fn render_browser_toolbar(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.browser_active_tab();
        let can_back = tab.is_some_and(|tab| tab.can_go_back);
        let can_forward = tab.is_some_and(|tab| tab.can_go_forward);
        let loading = tab.is_some_and(|tab| tab.loading);
        let has_tab = tab.is_some();
        let design_active = tab.is_some_and(|tab| tab.design.panel_open);
        let local =
            tab.is_some_and(|tab| tab.is_local_preview() && tab.design_source_path.is_some());
        let pref = self.settings.embedded_browser_viewport_preference;
        let viewport_label = match pref.mode {
            BrowserViewportMode::Normal => format!(
                "{} · {}×{}",
                self.tr("browser.viewport.normal"),
                pref.viewport.width,
                pref.viewport.height
            ),
            BrowserViewportMode::Responsive => {
                let preset = match pref.viewport.preset_id() {
                    "phone" => self.tr("browser.viewport.phone"),
                    "tablet" => self.tr("browser.viewport.tablet"),
                    "desktop" => self.tr("browser.viewport.desktop"),
                    "slide" => self.tr("browser.viewport.slide"),
                    _ => self.tr("browser.viewport.custom"),
                };
                format!(
                    "{preset} · {}×{}",
                    pref.viewport.width, pref.viewport.height
                )
            }
        };
        h_flex()
            .id("browser-toolbar")
            .h(px(BROWSER_TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(rgb(palette.border))
            .child(
                Button::new("browser-back")
                    .ghost()
                    .compact()
                    .label("←")
                    .disabled(!can_back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_go_back(window, cx);
                    })),
            )
            .child(
                Button::new("browser-forward")
                    .ghost()
                    .compact()
                    .label("→")
                    .disabled(!can_forward)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_go_forward(window, cx);
                    })),
            )
            .child(
                Button::new("browser-reload")
                    .ghost()
                    .compact()
                    .label(if loading { "■" } else { "↻" })
                    .disabled(!has_tab)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_reload_or_stop(window, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .px_2()
                    .py_1()
                    .child(
                        Textarea::new(&self.browser_address_input)
                            .aria_label(self.tr("browser.address"))
                            .appearance(false)
                            .bordered(false)
                            .h(px(26.)),
                    ),
            )
            .child(
                Button::new("browser-go")
                    .secondary()
                    .compact()
                    .label(self.tr("browser.go"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_browser_address(window, cx);
                    })),
            )
            .child(
                Button::new("browser-viewport")
                    .ghost()
                    .compact()
                    .label(viewport_label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_cycle_viewport(window, cx);
                    })),
            )
            .child(
                Button::new("browser-zoom")
                    .ghost()
                    .compact()
                    .label(pref.zoom.label())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_cycle_zoom(window, cx);
                    })),
            )
            .child(
                Button::new("browser-design-toggle")
                    .ghost()
                    .compact()
                    .label(if design_active {
                        self.tr("browser.design.on")
                    } else {
                        self.tr("browser.design.off")
                    })
                    .disabled(!local)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.browser_toggle_design_mode(cx);
                    })),
            )
            .child(
                Button::new("browser-sites-toggle")
                    .ghost()
                    .compact()
                    .label(self.tr("browser.sites.title"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_toggle_sites(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_browser_footer(&self, palette: theme::Palette) -> AnyElement {
        let notice = self
            .browser_notice
            .clone()
            .or_else(|| self.browser_error.clone())
            .unwrap_or_default();
        let pref = self.settings.embedded_browser_viewport_preference;
        let mode_text = match pref.mode {
            BrowserViewportMode::Normal => self.tr("browser.viewport.normal").to_owned(),
            BrowserViewportMode::Responsive => self.tr("browser.viewport.responsive").to_owned(),
        };
        h_flex()
            .id("browser-footer")
            .h(px(BROWSER_FOOTER_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px_2()
            .border_t_1()
            .border_color(rgb(palette.border))
            .text_size(ui_px(10.))
            .text_color(rgb(if self.browser_error.is_some() {
                palette.error
            } else {
                palette.ink_subtle
            }))
            .child(div().overflow_hidden().text_ellipsis().child(notice))
            .child(div().flex_shrink_0().child(mode_text))
            .into_any_element()
    }

    fn render_browser_content(
        &mut self,
        palette: theme::Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        let geometry = self.browser_content_geometry(window);
        let body_height = f32::from(viewport.height)
            - BROWSER_HEADER_HEIGHT
            - BROWSER_TABS_HEIGHT
            - BROWSER_TOOLBAR_HEIGHT
            - BROWSER_FOOTER_HEIGHT;
        let _ = geometry;

        if self.browser_sites_open {
            let sites = self.render_browser_sites_view(palette, cx);
            return div()
                .id("browser-sites")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .overflow_y_scroll()
                .p_3()
                .child(sites)
                .into_any_element();
        }

        if self.browser_permission_prompt.is_some() {
            let prompt = self.render_browser_permission_prompt(palette, cx);
            return div()
                .id("browser-permission-prompt")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .p_4()
                .child(prompt)
                .into_any_element();
        }

        let Some(tab) = self.browser_active_tab().cloned() else {
            return self.render_browser_new_tab(palette, body_height, cx);
        };
        if tab.guest_failure.is_some() {
            let failure = tab.guest_failure.clone().unwrap_or_default();
            return div()
                .id("browser-guest-failure")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .p_4()
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_bold()
                                .text_color(rgb(palette.error))
                                .child(self.tr("browser.error.crashed")),
                        )
                        .child(div().text_color(rgb(palette.ink_subtle)).child(failure))
                        .child(
                            Button::new("browser-guest-reload")
                                .secondary()
                                .compact()
                                .label(self.tr("browser.reload"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browser_recover_guest_failure(window, cx);
                                })),
                        ),
                )
                .into_any_element();
        }
        if tab.error.is_some() || tab.cert_error {
            let message = tab
                .error
                .clone()
                .unwrap_or_else(|| self.tr("browser.error.certificate").to_owned());
            let mut card =
                v_flex()
                    .gap_2()
                    .p_4()
                    .child(div().font_bold().text_color(rgb(palette.error)).child(
                        if tab.cert_error {
                            self.tr("browser.error.certificate_title")
                        } else {
                            self.tr("browser.error.load_failed")
                        },
                    ))
                    .child(div().text_color(rgb(palette.ink_subtle)).child(message));
            if tab.cert_error {
                card = card.child(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("browser.error.certificate_hint")),
                );
            }
            card = card.child(
                Button::new("browser-error-reload")
                    .secondary()
                    .compact()
                    .label(self.tr("browser.reload"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browser_reload_active(window, cx);
                    })),
            );
            return div()
                .id("browser-error")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .child(card)
                .into_any_element();
        }
        if !tab.navigated {
            return self.render_browser_new_tab(palette, body_height, cx);
        }

        // 已导航页面：WebView2 子 HWND 覆盖在占位区之上；GPUI 只画设计检查器（相邻、不重叠）。
        let placeholder = div()
            .id("browser-webview-placeholder")
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(palette.paper));
        if self.browser_design_inspector_open() {
            let inspector = self.render_browser_design_inspector(palette, cx);
            h_flex()
                .id("browser-webview-row")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .child(placeholder)
                .child(inspector)
                .into_any_element()
        } else {
            div()
                .id("browser-webview-slot")
                .h(px(body_height.max(0.0)))
                .flex_shrink_0()
                .child(placeholder)
                .into_any_element()
        }
    }

    fn render_browser_new_tab(
        &self,
        palette: theme::Palette,
        body_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let visits = self
            .browser_recent_visits
            .for_workspace(&self.browser_workspace_key());
        let mut list = v_flex().gap_1();
        if visits.is_empty() {
            list = list.child(
                div()
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("browser.new_tab.empty")),
            );
        }
        for visit in visits.into_iter().take(10) {
            let url = visit.url.clone();
            let title = visit
                .title
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| visit.url.clone());
            list = list.child(
                Button::new(format!("browser-recent-{}", url))
                    .ghost()
                    .compact()
                    .label(format!(
                        "{}  ·  {}",
                        truncate_chars(&title, 32),
                        truncate_chars(&url, 48)
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_browser_url(&url, window, cx);
                    })),
            );
        }
        div()
            .id("browser-new-tab")
            .h(px(body_height.max(0.0)))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_4()
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(15.))
                            .child(self.tr("browser.new_tab.title")),
                    )
                    .child(
                        div()
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("browser.new_tab.hint")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("browser-new-tab-open-file")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("browser.new_tab.open_file"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browser_open_local_file_dialog(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("browser-new-tab-add")
                                    .ghost()
                                    .compact()
                                    .label(self.tr("browser.new_tab.new"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.new_browser_tab(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .font_bold()
                            .text_size(ui_px(12.))
                            .child(self.tr("browser.new_tab.recent")),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    fn render_browser_permission_prompt(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(prompt) = self.browser_permission_prompt.clone() else {
            return div().into_any_element();
        };
        let label = self.browser_permission_label(&prompt.permission);
        let media = if prompt.media_types.is_empty() {
            String::new()
        } else {
            format!("（{}）", prompt.media_types.join(" / "))
        };
        let origin = prompt.origin.clone();
        let permission = prompt.permission.clone();
        v_flex()
            .gap_3()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.paper))
            .child(
                div()
                    .font_bold()
                    .child(self.tr("browser.permission.prompt_title")),
            )
            .child(div().child(format!(
                "{} {} {}{}",
                origin,
                self.tr("browser.permission.requested"),
                label,
                media
            )))
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("browser.permission.prompt_hint")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("browser-permission-allow-once")
                            .secondary()
                            .compact()
                            .label(self.tr("browser.permission.allow_session"))
                            .on_click(cx.listener({
                                let origin = origin.clone();
                                let permission = permission.clone();
                                move |this, _, _, cx| {
                                    this.browser_apply_permission_prompt(
                                        &origin,
                                        &permission,
                                        crate::browser::PermissionPromptAction::AllowSession,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        Button::new("browser-permission-allow-always")
                            .secondary()
                            .compact()
                            .label(self.tr("browser.permission.allow_always"))
                            .on_click(cx.listener({
                                let origin = origin.clone();
                                let permission = permission.clone();
                                move |this, _, _, cx| {
                                    this.browser_apply_permission_prompt(
                                        &origin,
                                        &permission,
                                        crate::browser::PermissionPromptAction::AllowAlways,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        Button::new("browser-permission-block")
                            .ghost()
                            .compact()
                            .label(self.tr("browser.permission.block_always"))
                            .on_click(cx.listener({
                                let origin = origin.clone();
                                let permission = permission.clone();
                                move |this, _, _, cx| {
                                    this.browser_apply_permission_prompt(
                                        &origin,
                                        &permission,
                                        crate::browser::PermissionPromptAction::BlockAlways,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        Button::new("browser-permission-dismiss")
                            .ghost()
                            .compact()
                            .label(self.tr("browser.permission.dismiss"))
                            .on_click(cx.listener({
                                let origin = origin.clone();
                                let permission = permission.clone();
                                move |this, _, _, cx| {
                                    this.browser_apply_permission_prompt(
                                        &origin,
                                        &permission,
                                        crate::browser::PermissionPromptAction::Dismiss,
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_browser_sites_view(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snapshot = self.browser_permissions.snapshot();
        let mut body = v_flex().gap_2();
        body = body.child(
            h_flex()
                .items_center()
                .justify_between()
                .child(div().font_bold().child(self.tr("browser.sites.title")))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("browser-sites-close")
                                .ghost()
                                .compact()
                                .label(self.tr("common.back"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browser_toggle_sites(window, cx);
                                })),
                        )
                        .child(
                            Button::new("browser-sites-clear")
                                .ghost()
                                .compact()
                                .label(self.tr("browser.sites.clear_all"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.browser_clear_all_site_permissions(cx);
                                })),
                        ),
                ),
        );
        if snapshot.is_empty() {
            body = body.child(
                div()
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("browser.sites.empty")),
            );
        }
        for (origin, permissions) in snapshot {
            let mut row = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(div().font_bold().child(origin.clone()));
            for (permission, value) in permissions {
                let label = self.browser_permission_label(&permission);
                let origin_for_allow = origin.clone();
                let permission_for_allow = permission.clone();
                let origin_for_block = origin.clone();
                let permission_for_block = permission.clone();
                let origin_for_reset = origin.clone();
                let permission_for_reset = permission.clone();
                row = row.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(label))
                        .child(
                            Button::new(format!("browser-site-allow-{origin}-{permission}"))
                                .secondary()
                                .compact()
                                .label(self.tr("browser.permission.allow_always"))
                                .disabled(value == crate::browser::SitePermissionValue::Allow)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.browser_write_site_permission(
                                        &origin_for_allow,
                                        &permission_for_allow,
                                        Some(crate::browser::SitePermissionValue::Allow),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(format!("browser-site-block-{origin}-{permission}"))
                                .ghost()
                                .compact()
                                .label(self.tr("browser.permission.block_always"))
                                .disabled(value == crate::browser::SitePermissionValue::Deny)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.browser_write_site_permission(
                                        &origin_for_block,
                                        &permission_for_block,
                                        Some(crate::browser::SitePermissionValue::Deny),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(format!("browser-site-reset-{origin}-{permission}"))
                                .ghost()
                                .compact()
                                .label(self.tr("browser.sites.reset"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.browser_write_site_permission(
                                        &origin_for_reset,
                                        &permission_for_reset,
                                        None,
                                        cx,
                                    );
                                })),
                        ),
                );
            }
            body = body.child(row);
        }
        body.into_any_element()
    }

    fn render_browser_design_inspector(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tab) = self.browser_active_tab() else {
            return div().into_any_element();
        };
        let design = &tab.design;
        let primary = design.selections.last();
        let mut panel = v_flex()
            .id("browser-design-inspector")
            .w(px(BROWSER_DESIGN_INSPECTOR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .gap_2()
            .p_2()
            .border_l_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card));
        panel = panel.child(
            h_flex()
                .items_center()
                .justify_between()
                .child(div().font_bold().child(self.tr("browser.design.title")))
                .child(
                    Button::new("browser-design-close")
                        .ghost()
                        .compact()
                        .label(self.tr("common.close"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_toggle_design_mode(cx);
                        })),
                ),
        );
        panel = panel.child(
            h_flex()
                .gap_1()
                .child(
                    Button::new("browser-design-select")
                        .secondary()
                        .compact()
                        .label(self.tr("browser.design.select"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_design_set_mode(
                                if this
                                    .browser_active_tab()
                                    .is_some_and(|tab| tab.design.mode == "select")
                                {
                                    "off"
                                } else {
                                    "select"
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new("browser-design-parent")
                        .ghost()
                        .compact()
                        .label(self.tr("browser.design.parent"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_design_select_parent(cx);
                        })),
                )
                .child(
                    Button::new("browser-design-undo")
                        .ghost()
                        .compact()
                        .label(self.tr("browser.design.undo"))
                        .disabled(tab.design_history.undo.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_design_undo_redo(false, window, cx);
                        })),
                )
                .child(
                    Button::new("browser-design-redo")
                        .ghost()
                        .compact()
                        .label(self.tr("browser.design.redo"))
                        .disabled(tab.design_history.redo.is_empty())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_design_undo_redo(true, window, cx);
                        })),
                ),
        );
        if let Some(selection) = primary {
            panel = panel.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{} {}",
                        self.tr("browser.design.selected"),
                        selection.describe_element()
                    )),
            );
        } else {
            panel = panel.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(self.tr("browser.design.no_selection")),
            );
        }
        if let Some(error) = &design.save_error {
            panel = panel.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.error))
                    .child(error.clone()),
            );
        }
        if design.save_state == DesignSaveState::Saved {
            panel = panel.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.success))
                    .child(self.tr("browser.design.saved")),
            );
        }

        // 属性编辑：8 个设计属性 + 值输入 + 应用。
        let mut props = h_flex().flex_wrap().gap_1();
        for (property, label_key) in BROWSER_DESIGN_STYLE_PROPERTY_LABELS {
            let property_owned = (*property).to_owned();
            let active = design.style_property == *property;
            props = props.child(
                Button::new(format!("browser-design-prop-{property}"))
                    .ghost()
                    .compact()
                    .label(self.tr(label_key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.browser_design_select_property(&property_owned, window, cx);
                    })),
            );
            let _ = active;
        }
        panel = panel.child(props);
        panel = panel.child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .px_2()
                        .py_1()
                        .child(
                            Textarea::new(&self.browser_style_input)
                                .aria_label(self.tr("browser.design.style_value"))
                                .appearance(false)
                                .bordered(false)
                                .h(px(24.)),
                        ),
                )
                .child(
                    Button::new("browser-design-apply-style")
                        .secondary()
                        .compact()
                        .label(self.tr("browser.design.apply"))
                        .disabled(primary.is_none())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_design_apply_style(window, cx);
                        })),
                ),
        );
        panel = panel.child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .px_2()
                        .py_1()
                        .child(
                            Textarea::new(&self.browser_text_input)
                                .aria_label(self.tr("browser.design.text_value"))
                                .appearance(false)
                                .bordered(false)
                                .h(px(24.)),
                        ),
                )
                .child(
                    Button::new("browser-design-apply-text")
                        .secondary()
                        .compact()
                        .label(self.tr("browser.design.apply_text"))
                        .disabled(primary.is_none())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_design_apply_text(window, cx);
                        })),
                ),
        );

        // CSS 变量
        if let Some(signals) = &design.signals {
            if !signals.css_variable_names.is_empty() {
                let name = self
                    .browser_selected_variable
                    .clone()
                    .filter(|name| signals.css_variable_names.contains(name))
                    .unwrap_or_else(|| signals.css_variable_names[0].clone());
                let current_value = design
                    .variable_preview
                    .get(&name)
                    .cloned()
                    .unwrap_or_default();
                panel = panel.child(
                    div()
                        .font_bold()
                        .text_size(ui_px(11.))
                        .child(self.tr("browser.design.variables")),
                );
                let mut vars = h_flex().flex_wrap().gap_1();
                for variable in &signals.css_variable_names {
                    let variable_owned = variable.clone();
                    vars = vars.child(
                        Button::new(format!("browser-design-var-{variable}"))
                            .ghost()
                            .compact()
                            .label(variable.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.browser_design_select_variable(&variable_owned, window, cx);
                            })),
                    );
                }
                panel = panel.child(vars).child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(11.))
                                .child(format!("{name}: {current_value}")),
                        )
                        .child(
                            Button::new("browser-design-var-apply")
                                .secondary()
                                .compact()
                                .label(self.tr("browser.design.apply"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.browser_design_apply_variable(&name, window, cx);
                                })),
                        ),
                );
                panel = panel.child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .px_2()
                        .py_1()
                        .child(
                            Textarea::new(&self.browser_variable_input)
                                .aria_label(self.tr("browser.design.variable_value"))
                                .appearance(false)
                                .bordered(false)
                                .h(px(24.)),
                        ),
                );
            }
            if !signals.variants.is_empty() {
                panel = panel.child(
                    div()
                        .font_bold()
                        .text_size(ui_px(11.))
                        .child(self.tr("browser.design.variants")),
                );
                let mut variants = h_flex().flex_wrap().gap_1();
                for variant in &signals.variants {
                    let variant_owned = variant.clone();
                    variants = variants.child(
                        Button::new(format!("browser-design-variant-{variant}"))
                            .ghost()
                            .compact()
                            .label(variant.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.browser_design_set_variant(Some(&variant_owned), cx);
                            })),
                    );
                }
                variants = variants.child(
                    Button::new("browser-design-variant-off")
                        .ghost()
                        .compact()
                        .label(self.tr("browser.design.variant_default"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browser_design_set_variant(None, cx);
                        })),
                );
                panel = panel.child(variants);
            }
        }
        if design.slide_count > 1 {
            panel = panel.child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("browser-design-slide-prev")
                            .ghost()
                            .compact()
                            .label("◀")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.browser_design_step_slide(-1, cx);
                            })),
                    )
                    .child(div().text_size(ui_px(11.)).child(format!(
                        "{} {}/{}",
                        self.tr("browser.design.slides"),
                        design.slide_index + 1,
                        design.slide_count
                    )))
                    .child(
                        Button::new("browser-design-slide-next")
                            .ghost()
                            .compact()
                            .label("▶")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.browser_design_step_slide(1, cx);
                            })),
                    ),
            );
        }
        panel = panel.child(
            h_flex()
                .gap_1()
                .child(
                    Button::new("browser-design-capture")
                        .ghost()
                        .compact()
                        .label(self.tr("browser.design.capture_element"))
                        .disabled(primary.is_none())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_capture_selected_element(window, cx);
                        })),
                )
                .child(
                    Button::new("browser-export-png")
                        .ghost()
                        .compact()
                        .label("PNG")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_export_png_dialog(window, cx);
                        })),
                )
                .child(
                    Button::new("browser-export-pdf")
                        .ghost()
                        .compact()
                        .label("PDF")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browser_export_pdf_dialog(window, cx);
                        })),
                ),
        );
        let _ = DESIGN_STYLE_PROPERTIES;
        panel.into_any_element()
    }
}
