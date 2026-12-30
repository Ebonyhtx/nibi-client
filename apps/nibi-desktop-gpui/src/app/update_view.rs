//! 自动更新与强制升级 UI（W2-11）。
//!
//! 严格遵循 `DESIGN.md`（宣纸书案四主题、语义色、4px 间距、圆角嵌套、无装饰渐变）与渐进式披露原则：
//! 1. 顶栏紧凑更新胶囊（第一层披露）+ 悬停/快览更新日志浮层（第二层披露）；
//! 2. 中性纸墨三段式更新状态弹窗（下载前 / 下载中 / 已就绪），日志默认折叠可按需展开，
//!    下载中隐藏跳过/稍后并右侧等宽显示 `MB / MB`，重启前检测运行中任务并内联二次确认；
//! 3. 设置页常规分区「软件更新」卡片（状态、通道与自动下载开关 + 可折叠「更新详情」）；
//! 4. 不可关闭的强制升级阻断弹层（当前 vs 最低版本、自动下载进度、手动升级、退出）；
//! 5. 升级完成后非打断式「已更新至 vX.Y.Z」轻量横幅与按需展开的更新日志浮层。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::app::*;
use crate::force_update::ForceUpdateRequirement;
use crate::i18n::format as i18n_format;
use crate::updater::{
    InstallHandoffState, ReleaseChannel, UpdateDialogPhase, UpdatePhase, UpdateRuntimeConfig,
    UpdateStateMachine, format_release_date_utc, redact_url_for_log,
};

pub(in crate::app) struct UpdaterUi {
    pub runtime_config: UpdateRuntimeConfig,
    pub machine: UpdateStateMachine,
    pub dialog_open: bool,
    pub dialog_notes_expanded: bool,
    pub hover_notes_open: bool,
    pub hover_notes_pinned: bool,
    pub pill_hovered: bool,
    pub popover_hovered: bool,
    pub hover_close_generation: u64,
    pub settings_details_expanded: bool,
    pub post_update_notes_open: bool,
    pub restart_confirm_running_tasks: Option<usize>,
    pub force_update: Option<ForceUpdateRequirement>,
    pub action_error: Option<String>,
    pub active_download_cancel: Option<(u64, Arc<AtomicBool>)>,
    pub poll_generation: u64,
    pub release_notes_view: Entity<TextViewState>,
    pub post_update_notes_view: Entity<TextViewState>,
    pub rendered_notes_key: Option<String>,
    pub rendered_post_notes_key: Option<String>,
}

impl UpdaterUi {
    pub fn new(settings: &NativeSettings, cx: &mut Context<NibiDesktopApp>) -> Self {
        let device_mid = crate::paths::ShellPaths::resolve()
            .map(|paths| crate::onboarding_record::ensure_device_mid(paths.config_dir()));
        let runtime_config = UpdateRuntimeConfig::from_process(device_mid);
        let machine = UpdateStateMachine::new(
            runtime_config.current_version.clone(),
            runtime_config.can_use_updater(),
            settings.receive_preview_updates,
            settings.auto_download_and_install_updates,
            settings.skipped_electron_update_versions.clone(),
        );
        let release_notes_view = cx.new(|cx| TextViewState::markdown("", cx));
        let post_update_notes_view = cx.new(|cx| TextViewState::markdown("", cx));
        Self {
            runtime_config,
            machine,
            dialog_open: false,
            dialog_notes_expanded: false,
            hover_notes_open: false,
            hover_notes_pinned: false,
            pill_hovered: false,
            popover_hovered: false,
            hover_close_generation: 0,
            settings_details_expanded: false,
            post_update_notes_open: false,
            restart_confirm_running_tasks: None,
            force_update: None,
            action_error: None,
            active_download_cancel: None,
            poll_generation: 0,
            release_notes_view,
            post_update_notes_view,
            rendered_notes_key: None,
            rendered_post_notes_key: None,
        }
    }

    pub fn is_hover_notes_visible(&self) -> bool {
        if !(self.hover_notes_open || self.hover_notes_pinned)
            || self.dialog_open
            || self.force_update.is_some()
        {
            return false;
        }
        let vm = self.machine.view_model();
        vm.visible
            && vm.dialog_phase != UpdateDialogPhase::Downloading
            && vm.release_notes.is_some()
    }

    pub fn has_blocking_overlay(&self) -> bool {
        self.dialog_open
            || self.force_update.is_some()
            || self.post_update_notes_open
            || self.is_hover_notes_visible()
    }
}

impl NibiDesktopApp {
    /// 第一层披露：顶栏右侧紧凑更新胶囊。Idle / Checking 时不占位。
    pub(in crate::app) fn render_update_topbar_entry(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let vm = self.updater_ui.machine.view_model();
        if !vm.visible {
            return None;
        }
        let version = vm.display_version.clone().unwrap_or_else(|| "…".to_owned());
        let pct_str = vm.progress_percent.to_string();
        let (pill_label, tooltip) = match vm.dialog_phase {
            UpdateDialogPhase::BeforeDownload => (
                i18n_format(
                    self.locale,
                    "update.pill.available",
                    &[("version", version.as_str())],
                ),
                i18n_format(
                    self.locale,
                    "update.pill.tooltip_available",
                    &[("version", version.as_str())],
                ),
            ),
            UpdateDialogPhase::Downloading => (
                i18n_format(
                    self.locale,
                    "update.pill.downloading",
                    &[("progress", pct_str.as_str())],
                ),
                i18n_format(
                    self.locale,
                    "update.pill.tooltip_downloading",
                    &[("version", version.as_str())],
                ),
            ),
            UpdateDialogPhase::Downloaded if vm.restored_from_pending => (
                i18n_format(
                    self.locale,
                    "update.pill.available",
                    &[("version", version.as_str())],
                ),
                i18n_format(
                    self.locale,
                    "update.pill.tooltip_available",
                    &[("version", version.as_str())],
                ),
            ),
            UpdateDialogPhase::Downloaded => (
                self.tr("update.pill.ready").to_owned(),
                i18n_format(
                    self.locale,
                    "update.pill.tooltip_ready",
                    &[("version", version.as_str())],
                ),
            ),
        };
        let has_notes =
            vm.dialog_phase != UpdateDialogPhase::Downloading && vm.release_notes.is_some();
        let dot_color = match vm.dialog_phase {
            UpdateDialogPhase::Downloading => palette.primary,
            UpdateDialogPhase::Downloaded if vm.restored_from_pending => palette.primary,
            UpdateDialogPhase::BeforeDownload | UpdateDialogPhase::Downloaded => palette.success,
        };

        let pill = h_flex()
            .id("topbar-update-pill")
            .cursor_pointer()
            .items_center()
            .gap_1p5()
            .min_h(px(24.))
            .px_2p5()
            .py_0p5()
            .rounded_full()
            .border_1()
            .border_color(rgb(dot_color))
            .bg(rgb(palette.card))
            .hover(move |style| style.bg(rgb(palette.accent)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if has_notes {
                    this.on_update_pill_hover(*hovered, cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_update_dialog(cx);
            }))
            .child(
                div()
                    .w(px(6.))
                    .h(px(6.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(rgb(dot_color)),
            )
            .child(
                div()
                    .text_size(ui_px(11.))
                    .font_medium()
                    .text_color(rgb(palette.ink))
                    .whitespace_nowrap()
                    .child(pill_label),
            );

        let mut row = h_flex().items_center().gap_1().child(pill);
        if has_notes {
            row = row.child(
                Button::new("topbar-update-notes-peek")
                    .ghost()
                    .compact()
                    .label(if self.updater_ui.is_hover_notes_visible() {
                        "▴"
                    } else {
                        "▾"
                    })
                    .tooltip(tooltip)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_update_hover_notes(cx);
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// 第二层披露：顶栏更新按钮悬停 / 快览的轻量 Release Notes 浮层（下载中不展示）。
    pub(in crate::app) fn render_update_hover_popover(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.updater_ui.is_hover_notes_visible() {
            return None;
        }
        let vm = self.updater_ui.machine.view_model();
        let notes = vm.release_notes.as_ref()?;
        let version = vm
            .display_version
            .as_deref()
            .unwrap_or(notes.version.as_str());
        let title = i18n_format(
            self.locale,
            "update.release_notes.title",
            &[("version", version)],
        );
        let date_label = format_release_date_utc(
            notes.release_date.as_deref().or(vm.release_date.as_deref()),
            self.locale,
        );

        let mut header = v_flex().gap_0p5().flex_1().min_w_0().child(
            div()
                .text_size(ui_px(13.))
                .font_semibold()
                .text_color(rgb(palette.ink))
                .child(title),
        );
        if let Some(date) = date_label {
            header = header.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(date),
            );
        }

        Some(
            div()
                .id("update-hover-release-notes")
                .occlude()
                .absolute()
                .top(px(if cfg!(target_os = "macos") { 60. } else { 88. }))
                .right(px(20.))
                .w(px(380.))
                .max_w(px(420.))
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .shadow_md()
                .p_4()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.on_update_popover_hover(*hovered, cx);
                }))
                .child(
                    v_flex()
                        .gap_2p5()
                        .child(
                            h_flex()
                                .items_start()
                                .justify_between()
                                .gap_2()
                                .child(header)
                                .child(
                                    Button::new("update-hover-close")
                                        .ghost()
                                        .compact()
                                        .label("×")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_update_hover_notes(cx);
                                        })),
                                ),
                        )
                        .child(div().h(px(1.)).w_full().bg(rgb(palette.border)))
                        .child(
                            div()
                                .id("update-hover-markdown-scroll")
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(
                                    TextView::new(&self.updater_ui.release_notes_view)
                                        .selectable(true),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// 升级完成后非打断式轻量横幅（当 `pending_post_update_notes.version == current_version`）。
    pub(in crate::app) fn render_post_update_banner(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let notes = self.updater_ui.machine.pending_post_update_notes.as_ref()?;
        let banner_text = i18n_format(
            self.locale,
            "update.post.banner",
            &[("version", notes.version.as_str())],
        );
        Some(
            h_flex()
                .id("post-update-banner")
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap_3()
                .px_5()
                .py_2()
                .border_b_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .w(px(7.))
                                .h(px(7.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(rgb(palette.success)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .font_medium()
                                .text_color(rgb(palette.ink))
                                .child(banner_text),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Button::new("post-update-view-notes")
                                .secondary()
                                .compact()
                                .label(self.tr("update.post.view_notes"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_post_update_notes(cx);
                                })),
                        )
                        .child(
                            Button::new("post-update-dismiss")
                                .ghost()
                                .compact()
                                .label(self.tr("update.post.dismiss"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dismiss_post_update_notes(cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// 升级后按需展开的更新日志弹窗。
    pub(in crate::app) fn render_post_update_notes_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.updater_ui.post_update_notes_open {
            return None;
        }
        let notes = self.updater_ui.machine.pending_post_update_notes.as_ref()?;
        let title = i18n_format(
            self.locale,
            "update.release_notes.title",
            &[("version", notes.version.as_str())],
        );
        let date_label = format_release_date_utc(notes.release_date.as_deref(), self.locale);

        let mut heading = v_flex().gap_1().min_w_0().flex_1().child(
            div()
                .font_semibold()
                .text_size(ui_px(15.))
                .text_color(rgb(palette.ink))
                .child(title),
        );
        if let Some(date) = date_label {
            heading = heading.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(date),
            );
        }

        Some(
            h_flex()
                .id("post-update-notes-overlay")
                .occlude()
                .role(Role::Dialog)
                .aria_label(self.tr("update.post.view_notes"))
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .child(
                    v_flex()
                        .w(px(520.))
                        .max_w(px(560.))
                        .gap_4()
                        .p_5()
                        .rounded(px(16.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .shadow_lg()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_3()
                                .child(self.render_brand_emblem(palette))
                                .child(heading),
                        )
                        .child(
                            div()
                                .id("post-update-notes-body")
                                .max_h(px(360.))
                                .overflow_y_scroll()
                                .p_3()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .text_size(ui_px(13.))
                                .text_color(rgb(palette.ink))
                                .child(
                                    TextView::new(&self.updater_ui.post_update_notes_view)
                                        .selectable(true),
                                ),
                        )
                        .child(
                            h_flex().justify_end().child(
                                Button::new("post-update-notes-ack")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("update.post.dismiss"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dismiss_post_update_notes(cx);
                                    })),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// 中性纸墨三段式更新状态弹窗（严格按 `UpdateDialogPhase` 渲染，不暴露通道 badge）。
    pub(in crate::app) fn render_update_dialog_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.updater_ui.dialog_open || self.updater_ui.force_update.is_some() {
            return None;
        }
        let vm = self.updater_ui.machine.view_model();
        let version = vm.display_version.clone().unwrap_or_else(|| "…".to_owned());
        let title_key = match vm.dialog_phase {
            UpdateDialogPhase::BeforeDownload => "update.dialog.available_title",
            UpdateDialogPhase::Downloading => "update.dialog.downloading_title",
            UpdateDialogPhase::Downloaded if vm.restored_from_pending => {
                "update.dialog.available_title"
            }
            UpdateDialogPhase::Downloaded => "update.dialog.ready_title",
        };
        let title = i18n_format(self.locale, title_key, &[("version", version.as_str())]);
        let date_label = format_release_date_utc(
            vm.release_date.as_deref().or_else(|| {
                vm.release_notes
                    .as_ref()
                    .and_then(|n| n.release_date.as_deref())
            }),
            self.locale,
        );
        let installing = self.updater_ui.machine.install_state != InstallHandoffState::Idle;
        let error_text = self
            .updater_ui
            .action_error
            .clone()
            .or_else(|| self.updater_ui.machine.last_error.clone());

        let mut header_meta = v_flex().gap_1().flex_1().min_w_0().child(
            div()
                .font_semibold()
                .text_size(ui_px(15.))
                .text_color(rgb(palette.ink))
                .child(title),
        );
        if let Some(date) = date_label {
            header_meta = header_meta.child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(date),
            );
        }

        let mut card = v_flex()
            .w(px(440.))
            .gap_4()
            .p_5()
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .shadow_lg()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(self.render_brand_emblem(palette))
                    .child(header_meta),
            );

        match vm.dialog_phase {
            UpdateDialogPhase::BeforeDownload => {
                if vm.release_notes.is_some() {
                    card = card.child(self.render_collapsible_release_notes(palette, cx));
                }
                let auto_enabled = self.settings.auto_download_and_install_updates;
                card = card.child(
                    h_flex()
                        .id("update-dialog-auto-download-row")
                        .cursor_pointer()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_auto_download_updates(cx);
                        }))
                        .child(self.render_checkbox_box(auto_enabled, palette))
                        .child(
                            div()
                                .text_size(ui_px(13.))
                                .text_color(rgb(palette.ink))
                                .child(self.tr("update.dialog.auto_download")),
                        ),
                );
            }
            UpdateDialogPhase::Downloading => {
                let status_label = if vm.verifying {
                    self.tr("update.dialog.verifying")
                } else {
                    self.tr("update.dialog.download_progress")
                };
                let mut progress_header = h_flex().items_center().justify_between().gap_3().child(
                    div()
                        .text_size(ui_px(13.))
                        .font_medium()
                        .text_color(rgb(palette.ink))
                        .child(status_label),
                );
                if let Some(label) = vm.progress_label.clone() {
                    progress_header = progress_header.child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(label),
                    );
                }
                card = card.child(
                    v_flex()
                        .pl_2()
                        .gap_2()
                        .child(progress_header)
                        .child(self.render_progress_track(vm.progress_percent, palette)),
                );
            }
            UpdateDialogPhase::Downloaded => {
                let (dot_color, banner_copy) = if vm.restored_from_pending {
                    (palette.primary, self.tr("update.dialog.pending_reverify"))
                } else {
                    (palette.success, self.tr("update.dialog.verified_ready"))
                };
                card = card.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.paper))
                        .child(
                            div()
                                .w(px(7.))
                                .h(px(7.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(rgb(dot_color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(banner_copy),
                        ),
                );
                if vm.release_notes.is_some() {
                    card = card.child(self.render_collapsible_release_notes(palette, cx));
                }
                if !vm.restored_from_pending
                    && let Some(count) = self.updater_ui.restart_confirm_running_tasks
                {
                    let count_str = count.to_string();
                    card = card.child(
                        v_flex()
                            .gap_2p5()
                            .p_3()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgb(palette.error))
                            .bg(rgb(palette.error_bg))
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.error))
                                    .child(i18n_format(
                                        self.locale,
                                        "update.dialog.running_tasks_warning",
                                        &[("count", count_str.as_str())],
                                    )),
                            )
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        Button::new("update-restart-confirm-cancel")
                                            .secondary()
                                            .compact()
                                            .label(self.tr("update.dialog.cancel_confirm"))
                                            .disabled(installing)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_restart_confirm(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("update-restart-confirm-proceed")
                                            .primary()
                                            .compact()
                                            .bg(rgb(palette.primary))
                                            .text_color(rgb(palette.primary_foreground))
                                            .label(self.tr("update.dialog.confirm_restart"))
                                            .disabled(installing)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_install_update_now(cx);
                                            })),
                                    ),
                            ),
                    );
                }
            }
        }

        if let Some(err) = error_text {
            card = card.child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(err),
            );
        }

        let footer = match vm.dialog_phase {
            UpdateDialogPhase::BeforeDownload => {
                let mut left = h_flex().items_center().gap_2();
                if let Some(skip_ver) = vm.skippable_version.clone() {
                    left = left.child(
                        Button::new("update-dialog-skip")
                            .secondary()
                            .compact()
                            .label(self.tr("update.dialog.skip_version"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.skip_current_update_version(&skip_ver, cx);
                            })),
                    );
                }
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(left)
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("update-dialog-later")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("update.dialog.later"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_update_dialog(cx);
                                    })),
                            )
                            .child(
                                Button::new("update-dialog-download")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("update.dialog.download"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_update_download(cx);
                                    })),
                            ),
                    )
            }
            UpdateDialogPhase::Downloading => h_flex().justify_end().child(
                Button::new("update-dialog-cancel-download")
                    .secondary()
                    .compact()
                    .label(self.tr("update.dialog.cancel_download"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_update_download(cx);
                    })),
            ),
            UpdateDialogPhase::Downloaded if vm.restored_from_pending => h_flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("update-dialog-later-pending")
                        .secondary()
                        .compact()
                        .label(self.tr("update.dialog.later"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_update_dialog(cx);
                        })),
                )
                .child(
                    Button::new("update-dialog-reverify-pending")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(self.tr("update.settings.check_now"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.check_for_updates_from_ui(cx);
                        })),
                ),
            UpdateDialogPhase::Downloaded => h_flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("update-dialog-later-ready")
                        .secondary()
                        .compact()
                        .label(self.tr("update.dialog.later"))
                        .disabled(installing)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_update_dialog(cx);
                        })),
                )
                .child(
                    Button::new("update-dialog-restart")
                        .primary()
                        .compact()
                        .bg(rgb(palette.primary))
                        .text_color(rgb(palette.primary_foreground))
                        .label(if installing {
                            self.tr("update.dialog.installing")
                        } else {
                            self.tr("update.dialog.restart")
                        })
                        .disabled(
                            installing || self.updater_ui.restart_confirm_running_tasks.is_some(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.request_restart_to_update(cx);
                        })),
                ),
        };

        card = card.child(footer);

        Some(
            h_flex()
                .id("update-dialog-overlay")
                .occlude()
                .role(Role::Dialog)
                .aria_label(self.tr("update.settings.title"))
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000066))
                .child(card)
                .into_any_element(),
        )
    }

    /// 强制升级全屏阻断弹层（不可关闭，必须升级或退出）。
    pub(in crate::app) fn render_force_update_overlay(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let req = self.updater_ui.force_update.as_ref()?;
        let vm = self.updater_ui.machine.view_model();
        let installing = self.updater_ui.machine.install_state != InstallHandoffState::Idle;

        let mut card = v_flex()
            .w(px(460.))
            .gap_4()
            .p_6()
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .shadow_lg()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(self.render_brand_emblem(palette))
                    .child(
                        v_flex()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_bold()
                                    .text_size(ui_px(16.))
                                    .text_color(rgb(palette.ink))
                                    .child(self.tr("update.force.title")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("update.force.message")),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(i18n_format(
                                self.locale,
                                "update.force.current_version",
                                &[("version", req.current_version.as_str())],
                            )),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(12.))
                            .font_medium()
                            .text_color(rgb(palette.primary))
                            .child(i18n_format(
                                self.locale,
                                "update.force.minimal_version",
                                &[("version", req.minimal_version.as_str())],
                            )),
                    )
                    .when(req.from_lkg, |this| {
                        this.child(
                            div()
                                .pt_1()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("update.force.lkg_hint")),
                        )
                    }),
            );

        match &self.updater_ui.machine.phase {
            UpdatePhase::Checking => {
                card = card.child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("update.force.checking")),
                );
            }
            UpdatePhase::DownloadProgress(dl) => {
                let pct_str = dl.percent.to_string();
                let mut hdr = h_flex().items_center().justify_between().child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink))
                        .child(if dl.verifying {
                            self.tr("update.dialog.verifying").to_owned()
                        } else {
                            i18n_format(
                                self.locale,
                                "update.force.downloading",
                                &[("progress", pct_str.as_str())],
                            )
                        }),
                );
                if let Some(label) = vm.progress_label.clone() {
                    hdr = hdr.child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(label),
                    );
                }
                card = card.child(
                    v_flex()
                        .gap_2()
                        .child(hdr)
                        .child(self.render_progress_track(dl.percent, palette)),
                );
            }
            UpdatePhase::UpdateDownloaded(ready)
                if !ready.restored_from_pending && ready.local_path.is_some() =>
            {
                card = card.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.success))
                        .bg(rgb(palette.paper))
                        .child(
                            div()
                                .w(px(7.))
                                .h(px(7.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(rgb(palette.success)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(i18n_format(
                                    self.locale,
                                    "update.force.ready",
                                    &[("version", ready.version.as_str())],
                                )),
                        ),
                );
            }
            _ => {}
        }

        if let Some(count) = self.updater_ui.restart_confirm_running_tasks {
            let count_str = count.to_string();
            card = card.child(
                v_flex()
                    .gap_2p5()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(i18n_format(
                                self.locale,
                                "update.dialog.running_tasks_warning",
                                &[("count", count_str.as_str())],
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("force-update-restart-confirm-cancel")
                                    .secondary()
                                    .compact()
                                    .label(self.tr("update.dialog.cancel_confirm"))
                                    .disabled(installing)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_restart_confirm(cx);
                                    })),
                            )
                            .child(
                                Button::new("force-update-restart-confirm-proceed")
                                    .primary()
                                    .compact()
                                    .bg(rgb(palette.primary))
                                    .text_color(rgb(palette.primary_foreground))
                                    .label(self.tr("update.dialog.confirm_restart"))
                                    .disabled(installing)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_install_update_now(cx);
                                    })),
                            ),
                    ),
            );
        }

        if let Some(err) = self
            .updater_ui
            .action_error
            .clone()
            .or_else(|| self.updater_ui.machine.last_error.clone())
        {
            card = card.child(
                div()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(err),
            );
        }

        let is_ready = self.updater_ui.machine.is_ready_current_target();
        let mut actions = h_flex().items_center().justify_between().gap_2().child(
            Button::new("force-update-quit")
                .secondary()
                .compact()
                .label(self.tr("update.force.quit"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.quit_for_force_update(cx);
                })),
        );
        let mut right_actions = h_flex().items_center().gap_2().child(
            Button::new("force-update-manual")
                .secondary()
                .compact()
                .label(self.tr("update.force.manual_upgrade"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_force_update_manual_download(cx);
                })),
        );
        if is_ready {
            right_actions = right_actions.child(
                Button::new("force-update-restart")
                    .primary()
                    .compact()
                    .bg(rgb(palette.primary))
                    .text_color(rgb(palette.primary_foreground))
                    .label(if installing {
                        self.tr("update.dialog.installing")
                    } else {
                        self.tr("update.dialog.restart")
                    })
                    .disabled(installing || self.updater_ui.restart_confirm_running_tasks.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request_restart_to_update(cx);
                    })),
            );
        }
        actions = actions.child(right_actions);
        card = card.child(actions);

        Some(
            h_flex()
                .id("force-update-blocking-overlay")
                .occlude()
                .role(Role::Dialog)
                .aria_label(self.tr("update.force.title"))
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000088))
                .child(card)
                .into_any_element(),
        )
    }

    /// 设置页常规分区「软件更新」渐进式披露卡片。
    pub(in crate::app) fn render_settings_updates_card(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = &self.updater_ui.runtime_config;
        let machine = &self.updater_ui.machine;
        let on_off = |enabled: bool| self.on_off(enabled);
        let channel_label = match machine.channel {
            ReleaseChannel::Stable => self.tr("update.settings.channel_stable"),
            ReleaseChannel::Preview => self.tr("update.settings.channel_preview"),
        };
        let status_text = if !cfg.can_use_updater() {
            self.tr("update.settings.status_dev_disabled").to_owned()
        } else {
            match &machine.phase {
                UpdatePhase::Idle => self.tr("update.settings.status_idle").to_owned(),
                UpdatePhase::Checking => self.tr("update.settings.status_checking").to_owned(),
                UpdatePhase::UpdateAvailable(t) => i18n_format(
                    self.locale,
                    "update.settings.status_available",
                    &[("version", t.version.as_str())],
                ),
                UpdatePhase::DownloadProgress(dl) => {
                    let pct = dl.percent.to_string();
                    i18n_format(
                        self.locale,
                        "update.settings.status_downloading",
                        &[("progress", pct.as_str())],
                    )
                }
                UpdatePhase::UpdateDownloaded(r) => i18n_format(
                    self.locale,
                    if r.restored_from_pending || r.local_path.is_none() {
                        "update.settings.status_pending_reverify"
                    } else {
                        "update.settings.status_ready"
                    },
                    &[("version", r.version.as_str())],
                ),
            }
        };

        let primary_action: AnyElement = match &machine.phase {
            UpdatePhase::UpdateAvailable(_)
            | UpdatePhase::DownloadProgress(_)
            | UpdatePhase::UpdateDownloaded(_) => Button::new("settings-updates-open-dialog")
                .primary()
                .compact()
                .bg(rgb(palette.primary))
                .text_color(rgb(palette.primary_foreground))
                .label(self.tr("update.settings.view_update"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_update_dialog(cx);
                }))
                .into_any_element(),
            UpdatePhase::Checking => Button::new("settings-updates-checking")
                .secondary()
                .compact()
                .disabled(true)
                .label(self.tr("update.settings.status_checking"))
                .into_any_element(),
            UpdatePhase::Idle => Button::new("settings-updates-check-now")
                .secondary()
                .compact()
                .label(self.tr("update.settings.check_now"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.check_for_updates(cx);
                }))
                .into_any_element(),
        };

        let summary_header = h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                v_flex()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_px(13.))
                                    .text_color(rgb(palette.ink))
                                    .child(i18n_format(
                                        self.locale,
                                        "update.settings.current_version",
                                        &[("version", cfg.current_version.as_str())],
                                    )),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(rgb(palette.accent))
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(channel_label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(status_text),
                    ),
            )
            .child(primary_action);

        let mut container = v_flex()
            .id("settings-updates-section-card")
            .gap_2()
            .child(summary_header)
            .child(
                self.settings_row(
                    &palette,
                    "general.updates",
                    self.tr("settings.receivePreviewUpdates").to_owned(),
                    Some(
                        self.tr("settings.receivePreviewUpdatesDescription")
                            .to_owned(),
                    ),
                    self.toggle_button(
                        "setting-receive-preview-updates".to_owned(),
                        format!(
                            "{}: {}",
                            self.tr("settings.receivePreviewUpdates"),
                            on_off(self.settings.receive_preview_updates)
                        ),
                        false,
                        cx,
                        |this, cx| this.toggle_receive_preview_updates(cx),
                    ),
                ),
            )
            .child(
                self.settings_row(
                    &palette,
                    "general.autoDownloadUpdates",
                    self.tr("settings.autoDownloadAndInstallUpdates").to_owned(),
                    Some(
                        self.tr("settings.autoDownloadAndInstallUpdatesDescription")
                            .to_owned(),
                    ),
                    self.toggle_button(
                        "setting-auto-download-updates".to_owned(),
                        format!(
                            "{}: {}",
                            self.tr("settings.autoDownloadAndInstallUpdates"),
                            on_off(self.settings.auto_download_and_install_updates)
                        ),
                        false,
                        cx,
                        |this, cx| this.toggle_auto_download_updates(cx),
                    ),
                ),
            );

        // 渐进式披露：高阶平台/形态/跳过版本与清单来源信息默认收起。
        let details_expanded = self.updater_ui.settings_details_expanded;
        container = container.child(
            h_flex().items_center().child(
                Button::new("settings-updates-details-toggle")
                    .ghost()
                    .compact()
                    .label(if details_expanded {
                        self.tr("update.settings.details_toggle_hide")
                    } else {
                        self.tr("update.settings.details_toggle_show")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.updater_ui.settings_details_expanded =
                            !this.updater_ui.settings_details_expanded;
                        cx.notify();
                    })),
            ),
        );

        if details_expanded {
            let pkg_kind = cfg.linux_package_kind.map(|k| k.as_str()).unwrap_or(
                if cfg!(target_os = "windows") {
                    "NSIS"
                } else if cfg!(target_os = "macos") {
                    "macOS"
                } else {
                    "native"
                },
            );
            let feed_display = cfg
                .feed_url_override
                .as_deref()
                .map(redact_url_for_log)
                .unwrap_or_else(|| {
                    let origin = cfg.endpoint_origin.trim().trim_end_matches('/');
                    if origin.is_empty() {
                        crate::updater::DEFAULT_GITHUB_RELEASES_LATEST_URL.to_owned()
                    } else {
                        redact_url_for_log(&format!(
                            "{origin}{}",
                            crate::updater::ELECTRON_MANIFEST_API_PATH
                        ))
                    }
                });
            let skipped = machine.skipped_versions.get(&machine.channel).cloned();
            let current_channel = machine.channel;

            let mut skipped_row = h_flex().items_center().justify_between().gap_2().child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(format!(
                        "{}: {}",
                        self.tr("update.settings.skipped_label"),
                        skipped
                            .as_deref()
                            .unwrap_or_else(|| self.tr("update.settings.skipped_none"))
                    )),
            );
            if skipped.is_some() {
                skipped_row = skipped_row.child(
                    Button::new("settings-updates-clear-skipped")
                        .ghost()
                        .compact()
                        .label(self.tr("update.settings.clear_skipped"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_skipped_update_for_channel(current_channel, cx);
                        })),
                );
            }

            container = container.child(
                v_flex()
                    .gap_1p5()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!(
                                "{}: {}  ·  {}: {}",
                                self.tr("update.settings.platform_label"),
                                cfg.release_platform,
                                self.tr("update.settings.package_kind_label"),
                                pkg_kind
                            )),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(format!(
                                "{}: {feed_display}",
                                self.tr("update.settings.feed_label")
                            )),
                    )
                    .child(skipped_row),
            );
        }

        container.into_any_element()
    }

    // ── 私有视觉原语（严格使用语义 token）──────────────────────────────────────

    fn render_brand_emblem(&self, palette: theme::Palette) -> AnyElement {
        h_flex()
            .w(px(44.))
            .h(px(44.))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.accent))
            .child(
                div()
                    .font_bold()
                    .text_size(ui_px(18.))
                    .text_color(rgb(palette.ink))
                    .child("N"),
            )
            .into_any_element()
    }

    fn render_checkbox_box(&self, checked: bool, palette: theme::Palette) -> AnyElement {
        h_flex()
            .w(px(16.))
            .h(px(16.))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if checked {
                palette.primary
            } else {
                palette.border
            }))
            .bg(rgb(if checked {
                palette.primary
            } else {
                palette.paper
            }))
            .when(checked, |this| {
                this.child(
                    div()
                        .text_size(ui_px(10.))
                        .font_bold()
                        .text_color(rgb(palette.primary_foreground))
                        .child("✓"),
                )
            })
            .into_any_element()
    }

    fn render_progress_track(&self, percent: u8, palette: theme::Palette) -> AnyElement {
        let clamped = f32::from(percent.min(100)) / 100.0;
        div()
            .w_full()
            .h(px(7.))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(palette.accent))
            .child(
                div()
                    .h_full()
                    .w(relative(clamped))
                    .rounded_full()
                    .bg(rgb(palette.primary)),
            )
            .into_any_element()
    }

    fn render_collapsible_release_notes(
        &self,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.updater_ui.dialog_notes_expanded;
        let mut section = v_flex().gap_2().child(
            h_flex().items_center().child(
                Button::new("update-dialog-toggle-notes")
                    .ghost()
                    .compact()
                    .label(if expanded {
                        self.tr("update.release_notes.hide")
                    } else {
                        self.tr("update.release_notes.show")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_update_dialog_notes(cx);
                    })),
            ),
        );
        if expanded {
            section = section.child(
                div()
                    .id("update-dialog-notes-scroll")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.paper))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(TextView::new(&self.updater_ui.release_notes_view).selectable(true)),
            );
        }
        section.into_any_element()
    }
}
