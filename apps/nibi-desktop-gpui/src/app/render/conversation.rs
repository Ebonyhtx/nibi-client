//! 宣纸书案会话画布：衬线草稿欢迎台、Zed 级独立交互卡片流（用户气泡 / 可折叠思考 /
//! 带行号红绿语法高亮内联 Diff 工具卡 / 子代理 / 产物 / 交互提问卡）与精简队列/状态条。

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::diff::{
    Diff, DiffChangeIndicator, DiffHoverHighlight, DiffHunkSeparator, DiffMode,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::tooltip::Tooltip;

use crate::app::*;
use crate::i18n;
use crate::model::{
    ArtifactCard, AssistantReplyCard, ConversationCard, HookInvocationCard, ReasoningCard,
    SubagentCard, TimelineMarkerCard, ToolCallCard, ToolCallStatus, ToolDiffPayload, ToolKind,
    TurnChangesCard, UserBubbleCard, WorkflowEventCard, format_duration_brief,
};
use crate::nibi_icons;

// ── 精简内嵌 14px 矢量 SVG 图标（currentColor 自适应全四套宣纸主题） ─────────

const SVG_PENCIL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"/><path d="m15 5 4 4"/></svg>"#;

const SVG_QUOTE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M16 3a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2 1 1 0 0 1 1 1v1a2 2 0 0 1-2 2 1 1 0 0 0-1 1v2a1 1 0 0 0 1 1 6 6 0 0 0 6-6V5a2 2 0 0 0-2-2z"/><path d="M5 3a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2 1 1 0 0 1 1 1v1a2 2 0 0 1-2 2 1 1 0 0 0-1 1v2a1 1 0 0 0 1 1 6 6 0 0 0 6-6V5a2 2 0 0 0-2-2z"/></svg>"#;

const SVG_FILE_PLUS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M9 15h6"/><path d="M12 18v-6"/></svg>"#;

const SVG_WRENCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/></svg>"#;

const SVG_UNLOCK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/></svg>"#;

const SVG_IMAGE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/></svg>"#;

const SVG_PAPERCLIP: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/></svg>"#;

const SVG_COLUMNS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/></svg>"#;

const SVG_ROWS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 12h18"/></svg>"#;

fn inline_icon(bytes: &'static [u8]) -> Icon {
    Icon::default().data(bytes).size(px(14.))
}

fn asset_icon(path: &'static str) -> Icon {
    Icon::default().path(path).size(px(14.))
}

fn tool_kind_icon(kind: ToolKind) -> Icon {
    match kind {
        ToolKind::Edit => asset_icon(nibi_icons::GIT_DIFF),
        ToolKind::Write => inline_icon(SVG_FILE_PLUS),
        ToolKind::Read => Icon::new(IconName::FileText).size(px(14.)),
        ToolKind::Bash => asset_icon(nibi_icons::TERMINAL),
        ToolKind::Search => Icon::new(IconName::Search).size(px(14.)),
        ToolKind::Web => Icon::new(IconName::Globe).size(px(14.)),
        ToolKind::Workflow => Icon::new(IconName::GalleryVerticalEnd).size(px(14.)),
        ToolKind::Mcp | ToolKind::Generic => inline_icon(SVG_WRENCH),
    }
}

fn diff_adaptive_height(
    diff: &ToolDiffPayload,
    mode: DiffMode,
    code_font_size_px: u16,
    ui_scale: f32,
) -> f32 {
    let code_lines = match mode {
        DiffMode::Split => diff
            .line_count
            .saturating_sub(diff.additions.min(diff.deletions))
            .max(1),
        _ => diff.line_count.max(1),
    } as f32;
    let hunk_count = diff
        .unified_diff
        .lines()
        .filter(|line| line.starts_with("@@ "))
        .count()
        .max(1) as f32;
    let row_height = f32::from(code_font_size_px) * ui_scale * 1.6;
    let hunk_height = 24.0 * ui_scale;
    let multi_file_headers = if diff.file_count > 1 {
        diff.file_count as f32 * 32.0 * ui_scale
    } else {
        0.0
    };
    (code_lines * row_height + hunk_count * hunk_height + multi_file_headers + 6.0)
        .clamp(68.0, 340.0)
}

fn abbreviate_workspace_path(raw: &str) -> String {
    const MAX_CHARS: usize = 44;
    if raw.chars().count() <= MAX_CHARS {
        return raw.to_owned();
    }
    let sep = if raw.contains('\\') { '\\' } else { '/' };
    let leading_slash = raw.starts_with('/');
    let segments: Vec<&str> = raw
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() >= 3 {
        let first = if leading_slash {
            format!("/{}", segments[0])
        } else {
            segments[0].to_owned()
        };
        let last = segments[segments.len() - 1];
        let second_last = segments[segments.len() - 2];
        if second_last.chars().count() <= 24 {
            let candidate = format!("{first}{sep}…{sep}{second_last}{sep}{last}");
            if candidate.chars().count() <= MAX_CHARS + 2 {
                return candidate;
            }
        }
        let compact = format!("{first}{sep}…{sep}{last}");
        if compact.chars().count() <= MAX_CHARS + 2 {
            return compact;
        }
    }
    let head: String = raw.chars().take(16).collect();
    let tail_chars: Vec<char> = raw.chars().rev().take(27).collect();
    let tail: String = tail_chars.into_iter().rev().collect();
    format!("{head}…{tail}")
}

impl NibiDesktopApp {
    fn render_welcome_desk(&self, palette: theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let full_workspace_path = self.workspace.to_string_lossy().into_owned();
        let display_workspace_path = abbreviate_workspace_path(&full_workspace_path);
        let worktree_ready =
            self.worktree_support_available && self.draft_worktree_project_id().is_some();

        let starter_card = |id: &'static str,
                            icon: Icon,
                            title_key: &'static str,
                            desc_key: &'static str,
                            badge: &'static str| {
            v_flex()
                .id(id)
                .cursor_pointer()
                .flex_1()
                .min_w(px(200.))
                .gap_2()
                .p_4()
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
                    h_flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .size_7()
                                .rounded(px(8.))
                                .bg(rgb(palette.surface))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(rgb(palette.primary))
                                .child(icon),
                        )
                        .child(
                            div()
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(badge),
                        ),
                )
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(
                            div()
                                .font_semibold()
                                .text_size(ui_px(13.))
                                .text_color(rgb(palette.ink))
                                .child(self.tr(title_key)),
                        )
                        .child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr(desc_key)),
                        ),
                )
        };

        let recent_sessions: Vec<(usize, String)> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| !self.task_index.is_archived(&session.id))
            .take(4)
            .map(|(index, session)| (index, truncate_chars(&session.title, 48)))
            .collect();

        v_flex()
            .id("welcome-desk")
            .w_full()
            .max_w(px(720.))
            .mx_auto()
            .gap_6()
            .py_8()
            .child(
                v_flex()
                    .gap_2p5()
                    .items_center()
                    .child(
                        div()
                            .size_10()
                            .rounded(px(12.))
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(palette.primary))
                            .child(Icon::default().path(nibi_icons::BIRD_MARK).size(px(22.))),
                    )
                    .child(
                        h_flex()
                            .id("welcome-workspace-pill")
                            .items_center()
                            .gap_1p5()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .max_w(px(460.))
                            .text_color(rgb(palette.ink_subtle))
                            .tooltip(move |window, cx| {
                                Tooltip::new(full_workspace_path.clone()).build(window, cx)
                            })
                            .child(Icon::new(IconName::Folder).size(px(12.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .font_family(theme::font_mono())
                                    .text_size(code_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(display_workspace_path),
                            ),
                    )
                    .child(
                        div()
                            .pt_1()
                            .font_family(theme::font_display())
                            .font_semibold()
                            .text_size(ui_px(24.))
                            .text_color(rgb(palette.ink))
                            .child(self.tr("welcome.greeting")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("welcome.subtitle")),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                starter_card(
                                    "welcome-card-code",
                                    asset_icon(nibi_icons::FILE_CODE),
                                    "welcome.card.code",
                                    "welcome.card.code.desc",
                                    "01",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if !this.draft_mode && this.selected_session.is_none() {
                                            this.start_new_session(cx);
                                        }
                                        let handle = this.composer.read(cx).focus_handle(cx);
                                        handle.focus(window, cx);
                                    },
                                )),
                            )
                            .child(
                                starter_card(
                                    "welcome-card-worktree",
                                    asset_icon(nibi_icons::GIT_BRANCH),
                                    "welcome.card.worktree",
                                    "welcome.card.worktree.desc",
                                    "02",
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if worktree_ready {
                                            if !this.draft_mode {
                                                this.start_new_session(cx);
                                            }
                                            if !this.draft_worktree_enabled {
                                                this.toggle_draft_worktree(cx);
                                            }
                                            let handle = this.composer.read(cx).focus_handle(cx);
                                            handle.focus(window, cx);
                                        } else {
                                            this.open_worktree_panel_for_current_project(cx);
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                starter_card(
                                    "welcome-card-workflow",
                                    Icon::new(IconName::GalleryVerticalEnd).size(px(14.)),
                                    "welcome.card.workflow",
                                    "welcome.card.workflow.desc",
                                    "/workflow",
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if !this.draft_mode && this.selected_session.is_none() {
                                            this.start_new_session(cx);
                                        }
                                        this.composer.update(cx, |state, cx| {
                                            state.set_value("/workflow ", window, cx);
                                            state.set_selected_range(10..10, cx);
                                        });
                                        let handle = this.composer.read(cx).focus_handle(cx);
                                        handle.focus(window, cx);
                                    },
                                )),
                            )
                            .child(
                                starter_card(
                                    "welcome-card-automation",
                                    Icon::new(IconName::Inbox).size(px(14.)),
                                    "welcome.card.automation",
                                    "welcome.card.automation.desc",
                                    "04",
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.toggle_automations_view(cx);
                                    },
                                )),
                            ),
                    ),
            )
            .when_some(
                {
                    let locale = self.locale;
                    (!self
                        .bots_cloud
                        .read(cx)
                        .recommended_scenes(locale)
                        .is_empty())
                    .then(|| {
                        self.bots_cloud.update(cx, |ui, ui_cx| {
                            ui.render_recommended_scenes_strip(palette, locale, ui_cx)
                        })
                    })
                },
                |this, strip| this.child(strip),
            )
            .when(!recent_sessions.is_empty(), |this| {
                let mut list = v_flex().gap_0p5();
                for (index, title) in recent_sessions {
                    list = list.child(
                        h_flex()
                            .id(format!("welcome-recent-{index}"))
                            .cursor_pointer()
                            .w_full()
                            .items_center()
                            .justify_start()
                            .gap_2()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(8.))
                            .hover(move |s| s.bg(rgb(palette.hover)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_session(index, cx);
                            }))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(Icon::new(IconName::FileText).size(px(13.))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(ui_px(13.))
                                    .text_color(rgb(palette.ink))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(Icon::new(IconName::ChevronRight).size(px(13.))),
                            ),
                    );
                }
                this.child(
                    v_flex()
                        .gap_1p5()
                        .p_3()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.surface))
                        .child(
                            div()
                                .px_2p5()
                                .text_size(ui_px(11.))
                                .font_semibold()
                                .text_color(rgb(palette.ink_subtle))
                                .child(self.tr("welcome.recent_sessions")),
                        )
                        .child(list),
                )
            })
            .into_any_element()
    }

    fn render_markdown_entity(
        &self,
        tv_state: &Entity<TextViewState>,
        stream_fade: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let app_entity = cx.entity().downgrade();
        TextView::new(tv_state)
            .selectable(true)
            .stream_fade(stream_fade)
            .on_link_click(move |url, _, window, cx| {
                let url = url.to_string();
                if let Some(entity) = app_entity.upgrade() {
                    entity.update(cx, |app, cx| {
                        app.open_message_link(&url, window, cx);
                    });
                }
            })
            .into_any_element()
    }

    fn render_user_bubble_card(
        &self,
        card: &UserBubbleCard,
        palette: theme::Palette,
        selected_worktree_read_only: bool,
        active_text_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_name = SharedString::from(format!("user-bubble-{}", card.row_id));
        let can_edit = card.is_real_user
            && !card.entity_id.is_empty()
            && !self.sending
            && !self.stopping
            && !self.draft_mode;
        let can_fork = !self.sending
            && !self.stopping
            && !self.forking
            && !self.draft_mode
            && !selected_worktree_read_only
            && self.conversation_state.latest_assistant_target().is_some();

        let copy_text = card.text.clone();
        let quote_text = card.text.clone();
        let edit_query = EditableQuery {
            row_id: card.row_id,
            entity_id: card.entity_id.clone(),
            text: card.text.clone(),
            attachments: card.raw_attachments.clone(),
        };

        let mut body_children: Vec<AnyElement> = Vec::new();
        if !card.text.is_empty() {
            let tv_key = format!("user:{}", card.card_id);
            active_text_keys.insert(tv_key.clone());
            let linkified = files::linkify_file_references(&card.text);
            let tv_entity = self.conversation_state.ensure_text_view(
                &tv_key,
                card.content_hash,
                &linkified,
                cx,
            );
            body_children.push(
                div()
                    .w_full()
                    .text_size(ui_px(14.))
                    .text_color(rgb(palette.ink))
                    .child(self.render_markdown_entity(&tv_entity, false, cx))
                    .into_any_element(),
            );
        }

        if !card.attachments.is_empty() {
            let mut chips: Vec<AnyElement> = Vec::new();
            for att in &card.attachments {
                let row_id = att.row_id;
                let idx = att.index;
                let local_image = att
                    .is_image
                    .then(|| PathBuf::from(&att.reference))
                    .filter(|p| p.is_file());
                let thumb: AnyElement = if let Some(path) = local_image {
                    img(path)
                        .size(px(24.))
                        .rounded(px(4.))
                        .flex_shrink_0()
                        .into_any_element()
                } else {
                    div()
                        .size_6()
                        .rounded(px(6.))
                        .bg(rgb(palette.surface))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .text_color(rgb(if att.is_image {
                            palette.primary
                        } else {
                            palette.ink_subtle
                        }))
                        .child(inline_icon(if att.is_image {
                            SVG_IMAGE
                        } else {
                            SVG_PAPERCLIP
                        }))
                        .into_any_element()
                };
                let size_text =
                    (att.size_bytes > 0).then(|| format_attachment_bytes(att.size_bytes));
                chips.push(
                    h_flex()
                        .id(format!("user-att-{row_id}-{idx}"))
                        .cursor_pointer()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.card))
                        .hover(move |s| {
                            s.bg(rgb(palette.hover))
                                .border_color(rgb(palette.border_strong))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.attachment_panel_open = true;
                            this.select_attachment((row_id, idx), cx);
                        }))
                        .child(thumb)
                        .child(
                            div()
                                .max_w(px(200.))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(ui_px(12.))
                                .font_medium()
                                .text_color(rgb(palette.ink))
                                .child(att.file_name.clone()),
                        )
                        .when_some(size_text, |this, sz| {
                            this.child(
                                div()
                                    .font_family(theme::font_mono())
                                    .text_size(code_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(sz),
                            )
                        })
                        .into_any_element(),
                );
            }
            body_children.push(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .pt_1()
                    .children(chips)
                    .into_any_element(),
            );
        }

        if let Some((source, hint)) = &card.session_source {
            let label = i18n::format(
                self.locale,
                "chat.user.from_session",
                &[("name", &hint.name)],
            );
            let link_url = crate::model::session_link_target(&source.session_id);
            let navigable = hint.navigable;
            body_children.push(
                h_flex()
                    .id(format!("user-src-{}", card.row_id))
                    .items_center()
                    .gap_1()
                    .pt_1()
                    .when(navigable, |this| {
                        this.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_message_link(&link_url, window, cx);
                            }))
                    })
                    .text_size(ui_px(11.))
                    .text_color(rgb(if navigable {
                        palette.primary
                    } else {
                        palette.ink_subtle
                    }))
                    .child(Icon::new(IconName::ExternalLink).size(px(12.)))
                    .child(label)
                    .into_any_element(),
            );
        }

        let hover_toolbar = h_flex()
            .absolute()
            .top_2()
            .right_2()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.popover))
            .shadow_md()
            .invisible()
            .group_hover(group_name.clone(), |s| s.visible())
            .child(
                Button::new(format!("user-copy-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip(self.tr("chat.user.copy"))
                    .accessibility_label(self.tr("chat.user.copy"))
                    .disabled(copy_text.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        this.status_notice = Some(this.tr("chat.user.copied").to_owned());
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("user-edit-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(inline_icon(SVG_PENCIL))
                    .tooltip(self.tr("chat.user.edit"))
                    .accessibility_label(self.tr("chat.user.edit"))
                    .disabled(!can_edit)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let query = edit_query.clone();
                        this.composer.update(cx, |state, cx| {
                            state.set_value(query.text.clone(), window, cx);
                        });
                        let handle = this.composer.read(cx).focus_handle(cx);
                        handle.focus(window, cx);
                        this.clear_attachments();
                        this.release_editing_queue_lock(cx);
                        this.clear_pending_quotes();
                        this.editing_query = Some(query);
                        this.editing_queue_item = None;
                        this.held_queue_confirm = None;
                        this.status_notice = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("user-quote-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(inline_icon(SVG_QUOTE))
                    .tooltip(self.tr("chat.user.quote"))
                    .accessibility_label(self.tr("chat.user.quote"))
                    .disabled(quote_text.is_empty() || self.sending || self.stopping)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let clipped = truncate_chars(quote_text.trim(), 8000);
                        if clipped.is_empty() {
                            return;
                        }
                        this.sync_quote_comment(cx);
                        this.pending_quotes.push(PendingQuote {
                            text: clipped,
                            comment: String::new(),
                        });
                        this.quote_comment_index = Some(this.pending_quotes.len() - 1);
                        this.quote_comment_input
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        let handle = this.composer.read(cx).focus_handle(cx);
                        handle.focus(window, cx);
                        this.status_notice = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("user-fork-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(asset_icon(nibi_icons::GIT_BRANCH))
                    .tooltip(self.tr("chat.user.fork"))
                    .accessibility_label(self.tr("chat.user.fork"))
                    .disabled(!can_fork)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fork_session(cx);
                    })),
            );

        h_flex()
            .w_full()
            .justify_end()
            .child(
                v_flex()
                    .id(format!("user-card-{}", card.row_id))
                    .group(group_name)
                    .relative()
                    .max_w(relative(0.88))
                    .min_w(px(160.))
                    .gap_1p5()
                    .px_4()
                    .py_3()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.user_bubble))
                    .children(body_children)
                    .child(hover_toolbar),
            )
            .into_any_element()
    }

    fn render_reasoning_card(
        &self,
        card: &ReasoningCard,
        palette: theme::Palette,
        render_now: u64,
        active_text_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let expanded = self.conversation_state.is_reasoning_expanded(&card.card_id);
        let elapsed_ms = card.duration_ms.or_else(|| {
            card.started_at_ms
                .map(|start| render_now.saturating_sub(start))
                .filter(|ms| *ms > 0)
        });
        let heading_label = if card.streaming {
            match elapsed_ms {
                Some(ms) => {
                    let elapsed = format_duration_brief(ms);
                    i18n::format(
                        self.locale,
                        "chat.reasoning.thinking_elapsed",
                        &[("elapsed", &elapsed)],
                    )
                }
                None => self.tr("chat.reasoning.thinking").to_owned(),
            }
        } else {
            match elapsed_ms {
                Some(ms) if ms > 0 => {
                    let elapsed = format_duration_brief(ms);
                    i18n::format(
                        self.locale,
                        "chat.reasoning.thought_elapsed",
                        &[("elapsed", &elapsed)],
                    )
                }
                _ => self.tr("chat.reasoning.thought_short").to_owned(),
            }
        };

        let card_id_for_toggle = card.card_id.clone();
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let shimmer_id = SharedString::from(format!("reasoning-shimmer-{}", card.row_id));
        let label_el: AnyElement = if card.streaming && !self.appearance.reduced_motion {
            ShimmerText::new(heading_label)
                .id(shimmer_id)
                .duration(Duration::from_millis(2200))
                .text_size(ui_px(12.))
                .font_medium()
                .text_color(rgb(palette.ink))
                .into_any_element()
        } else {
            div()
                .text_size(ui_px(12.))
                .font_medium()
                .text_color(rgb(if card.streaming {
                    palette.ink
                } else {
                    palette.ink_subtle
                }))
                .child(heading_label)
                .into_any_element()
        };

        let header = h_flex()
            .id(format!("reasoning-toggle-{}", card.row_id))
            .cursor_pointer()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded(px(8.))
            .when(!expanded, |this| {
                this.border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
            })
            .hover(move |s| s.bg(rgb(palette.hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.conversation_state
                    .toggle_reasoning_expanded(&card_id_for_toggle);
                cx.notify();
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(if card.streaming {
                        palette.brand
                    } else {
                        palette.primary
                    }))
                    .child(asset_icon(nibi_icons::SPARKLES)),
            )
            .child(div().flex_shrink_0().child(label_el))
            .when(card.streaming && !expanded, |this| {
                this.when_some(card.summary_line.clone(), |this, line| {
                    this.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(format!("· {line}")),
                    )
                })
            })
            .when(
                !(card.streaming && !expanded && card.summary_line.is_some()),
                |this| this.child(div().flex_1()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(palette.ink_subtle))
                    .child(Icon::new(chevron).size(px(14.))),
            );

        if !expanded {
            return div().w_full().child(header).into_any_element();
        }

        let tv_key = format!("reasoning:{}", card.card_id);
        active_text_keys.insert(tv_key.clone());
        let tv_entity =
            self.conversation_state
                .ensure_text_view(&tv_key, card.content_hash, &card.text, cx);

        v_flex()
            .id(format!("reasoning-card-{}", card.row_id))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id(format!("reasoning-body-{}", card.row_id))
                    .w_full()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .px_3()
                    .py_2p5()
                    .child(
                        div()
                            .w_full()
                            .pl_3()
                            .border_l_1()
                            .border_color(rgb(palette.border_strong))
                            .text_size(ui_px(13.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.render_markdown_entity(
                                &tv_entity,
                                card.streaming && !self.appearance.reduced_motion,
                                cx,
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_diff_action_buttons(
        &self,
        card_id: &str,
        diff: &ToolDiffPayload,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mode = self.conversation_state.tool_diff_mode(card_id);
        let toggle_mode_id = card_id.to_owned();
        let patch_for_copy = diff.unified_diff.clone();
        let next_mode_tooltip = if mode == DiffMode::Unified {
            self.tr("chat.tool.diff_split")
        } else {
            self.tr("chat.tool.diff_unified")
        };
        let mode_icon = if mode == DiffMode::Unified {
            inline_icon(SVG_COLUMNS)
        } else {
            inline_icon(SVG_ROWS)
        };
        h_flex()
            .items_center()
            .gap_0p5()
            .flex_shrink_0()
            .child(
                Button::new(format!("diff-mode-{card_id}"))
                    .ghost()
                    .compact()
                    .icon(mode_icon)
                    .tooltip(next_mode_tooltip)
                    .accessibility_label(next_mode_tooltip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conversation_state
                            .toggle_tool_diff_mode(&toggle_mode_id);
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("diff-copy-{card_id}"))
                    .ghost()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip(self.tr("chat.tool.copy_patch"))
                    .accessibility_label(self.tr("chat.tool.copy_patch"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(patch_for_copy.clone()));
                        this.status_notice = Some(this.tr("chat.tool.patch_copied").to_owned());
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_inline_diff_block(
        &self,
        diff_key: &str,
        card_id: &str,
        diff: &ToolDiffPayload,
        palette: theme::Palette,
        active_diff_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mode = self.conversation_state.tool_diff_mode(card_id);
        let (diff_state, file_count) = self.conversation_state.ensure_diff_view(
            diff_key,
            diff.content_hash,
            &diff.unified_diff,
            mode,
            cx,
        )?;
        active_diff_keys.insert(diff_key.to_owned());

        let height = diff_adaptive_height(
            diff,
            mode,
            self.appearance.code_font_size_px,
            self.appearance.ui_scale(),
        );

        Some(
            div()
                .w_full()
                .h(px(height))
                .border_t_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.paper))
                .child(
                    Diff::new(&diff_state)
                        .size_full()
                        .border_0()
                        .line_number(true)
                        .syntax_highlight(true)
                        .change_background(true)
                        .header_visible(file_count > 1)
                        .sticky_header(file_count > 1)
                        .hover_highlight(DiffHoverHighlight::Line)
                        .hunk_separator(DiffHunkSeparator::Metadata)
                        .change_indicator(DiffChangeIndicator::Signs),
                )
                .into_any_element(),
        )
    }

    fn render_tool_call_card(
        &self,
        card: &ToolCallCard,
        palette: theme::Palette,
        active_diff_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let default_expanded = card.diff.is_some();
        let expanded = self
            .conversation_state
            .is_tool_expanded(&card.card_id, default_expanded);
        let status_color = match card.status {
            ToolCallStatus::Success => palette.success,
            ToolCallStatus::Error => palette.error,
            ToolCallStatus::Running
            | ToolCallStatus::InputStreaming
            | ToolCallStatus::PendingApproval => palette.brand,
            ToolCallStatus::Cancelled | ToolCallStatus::Unknown => palette.ink_subtle,
        };
        let card_id_for_toggle = card.card_id.clone();
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let status_indicator: AnyElement =
            if card.status.is_active() && !self.appearance.reduced_motion {
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(div().size(px(7.)).rounded_full().bg(rgb(status_color)))
                    .child(
                        ShimmerText::new(self.tr(card.status.label_key()))
                            .id(SharedString::from(format!("tool-run-{}", card.row_id)))
                            .duration(Duration::from_millis(1800))
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle)),
                    )
                    .into_any_element()
            } else {
                h_flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(div().size(px(7.)).rounded_full().bg(rgb(status_color)))
                    .when_some(card.duration_ms.filter(|ms| *ms > 0), |this, ms| {
                        this.child(
                            div()
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format_duration_brief(ms)),
                        )
                    })
                    .into_any_element()
            };

        let header_target = card
            .target_label
            .clone()
            .or_else(|| card.diff.as_ref().map(|diff| diff.file_path.clone()));
        let diff_actions = if expanded {
            card.diff
                .as_ref()
                .map(|diff| self.render_diff_action_buttons(&card.card_id, diff, cx))
        } else {
            None
        };

        let header = h_flex()
            .id(format!("tool-header-{}", card.row_id))
            .cursor_pointer()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .hover(move |s| s.bg(rgb(palette.hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.conversation_state
                    .toggle_tool_expanded(&card_id_for_toggle, default_expanded);
                cx.notify();
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(if card.diff.is_some() {
                        palette.primary
                    } else {
                        palette.ink_subtle
                    }))
                    .child(tool_kind_icon(card.tool_kind)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_medium()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(card.tool_name.clone()),
            )
            .when_some(header_target.clone(), |this, target| {
                this.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .px_2()
                        .py_0p5()
                        .rounded(px(6.))
                        .bg(rgb(palette.surface))
                        .font_family(theme::font_mono())
                        .text_size(code_px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(target),
                )
            })
            .when(header_target.is_none(), |this| this.child(div().flex_1()))
            .when_some(card.diff.as_ref(), |this, diff| {
                this.child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .when(diff.additions > 0, |this| {
                            this.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(rgb(palette.diff_added_bg))
                                    .font_family(theme::font_mono())
                                    .font_semibold()
                                    .text_size(code_px(10.))
                                    .text_color(rgb(palette.diff_added_fg))
                                    .child(format!("+{}", diff.additions)),
                            )
                        })
                        .when(diff.deletions > 0, |this| {
                            this.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(rgb(palette.diff_removed_bg))
                                    .font_family(theme::font_mono())
                                    .font_semibold()
                                    .text_size(code_px(10.))
                                    .text_color(rgb(palette.diff_removed_fg))
                                    .child(format!("-{}", diff.deletions)),
                            )
                        }),
                )
            })
            .child(status_indicator)
            .when_some(diff_actions, |this, actions| this.child(actions))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(palette.ink_subtle))
                    .child(Icon::new(chevron).size(px(14.))),
            );

        let mut card_root = v_flex()
            .id(format!("tool-card-{}", card.row_id))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(if card.status == ToolCallStatus::Error {
                palette.error
            } else {
                palette.border
            }))
            .bg(rgb(palette.card))
            .overflow_hidden()
            .child(header);

        if !expanded {
            if let Some(error) = &card.error_text {
                card_root = card_root.child(
                    div()
                        .border_t_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.error_bg))
                        .px_3()
                        .py_1p5()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(truncate_chars(error, 160)),
                );
            }
            return card_root.into_any_element();
        }

        if let Some(diff) = &card.diff {
            let diff_key = format!("tool-diff:{}", card.card_id);
            if let Some(diff_el) = self.render_inline_diff_block(
                &diff_key,
                &card.card_id,
                diff,
                palette,
                active_diff_keys,
                cx,
            ) {
                card_root = card_root.child(diff_el);
            }
            if let Some(error) = &card.error_text {
                card_root = card_root.child(
                    div()
                        .border_t_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.error_bg))
                        .px_3()
                        .py_2()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.error))
                        .child(error.clone()),
                );
            }
            return card_root.into_any_element();
        }

        // 非 Diff 工具（Bash / Read / Search / Web / Workflow / MCP）：结构化入参 + 输出详情
        let mut details: Vec<AnyElement> = Vec::new();
        if let Some(error) = &card.error_text {
            details.push(
                div()
                    .w_full()
                    .rounded(px(6.))
                    .bg(rgb(palette.error_bg))
                    .p_2()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        if !card.workflow_summary.is_empty() {
            let lines: Vec<AnyElement> = card
                .workflow_summary
                .iter()
                .map(|line| {
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.ink))
                        .child(line.clone())
                        .into_any_element()
                })
                .collect();
            details.push(v_flex().gap_0p5().children(lines).into_any_element());
        }
        if let Some(input) = &card.input_text {
            let label = if card.tool_kind == ToolKind::Bash {
                self.tr("chat.tool.command")
            } else {
                self.tr("chat.tool.input")
            };
            details.push(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_px(10.))
                            .font_semibold()
                            .text_color(rgb(palette.ink_subtle))
                            .child(label),
                    )
                    .child(
                        div()
                            .id(format!("tool-in-{}", card.row_id))
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .font_family(theme::font_mono())
                            .text_size(code_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(input.clone()),
                    )
                    .into_any_element(),
            );
        }
        if let Some(output) = &card.output_text {
            let output_for_copy = output.clone();
            details.push(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ui_px(10.))
                                    .font_semibold()
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(self.tr("chat.tool.output")),
                            )
                            .child(
                                Button::new(format!("tool-out-copy-{}", card.row_id))
                                    .ghost()
                                    .compact()
                                    .icon(IconName::Copy)
                                    .tooltip(self.tr("chat.tool.copy_output"))
                                    .accessibility_label(self.tr("chat.tool.copy_output"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            output_for_copy.clone(),
                                        ));
                                        this.status_notice =
                                            Some(this.tr("chat.tool.output_copied").to_owned());
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("tool-out-{}", card.row_id))
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .bg(rgb(palette.paper))
                            .p_2()
                            .font_family(theme::font_mono())
                            .text_size(code_px(11.))
                            .text_color(rgb(palette.ink))
                            .child(output.clone()),
                    )
                    .into_any_element(),
            );
        }

        if !details.is_empty() {
            card_root = card_root.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .children(details),
            );
        }
        card_root.into_any_element()
    }

    fn render_assistant_reply_card(
        &self,
        card: &AssistantReplyCard,
        is_latest_assistant: bool,
        palette: theme::Palette,
        selected_worktree_read_only: bool,
        active_text_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_name = SharedString::from(format!("assistant-card-{}", card.row_id));
        let tv_key = format!("assistant:{}", card.card_id);
        active_text_keys.insert(tv_key.clone());
        let linkified = files::linkify_file_references(&card.text);
        let tv_entity =
            self.conversation_state
                .ensure_text_view(&tv_key, card.content_hash, &linkified, cx);

        let copy_text = card.text.clone();
        let quote_text = card.text.clone();
        let tv_for_quote = tv_entity.clone();
        let can_interact = !self.sending && !self.stopping && !self.draft_mode;
        let can_fork = can_interact
            && !self.forking
            && !selected_worktree_read_only
            && self.conversation_state.latest_assistant_target().is_some();
        let can_retry = can_interact && !self.retrying_turn && is_latest_assistant;
        let can_feedback = can_interact && !self.feedback_busy && is_latest_assistant;
        let liked = card.feedback.as_deref() == Some("like");
        let disliked = card.feedback.as_deref() == Some("dislike");

        let action_bar = h_flex()
            .items_center()
            .gap_0p5()
            .invisible()
            .group_hover(group_name.clone(), |s| s.visible())
            .child(
                Button::new(format!("asst-copy-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(IconName::Copy)
                    .tooltip(self.tr("chat.assistant.copy"))
                    .accessibility_label(self.tr("chat.assistant.copy"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_latest_reply(copy_text.clone(), cx);
                    })),
            )
            .child(
                Button::new(format!("asst-quote-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(inline_icon(SVG_QUOTE))
                    .tooltip(self.tr("chat.assistant.quote"))
                    .accessibility_label(self.tr("chat.assistant.quote"))
                    .disabled(!can_interact)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let selected = tv_for_quote.read(cx).selected_text().trim().to_owned();
                        let source = if selected.is_empty() {
                            quote_text.clone()
                        } else {
                            selected
                        };
                        let clipped = truncate_chars(source.trim(), 8000);
                        if clipped.is_empty() {
                            return;
                        }
                        this.sync_quote_comment(cx);
                        this.pending_quotes.push(PendingQuote {
                            text: clipped,
                            comment: String::new(),
                        });
                        this.quote_comment_index = Some(this.pending_quotes.len() - 1);
                        this.quote_comment_input
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        tv_for_quote.update(cx, |view, cx| view.clear_selection(cx));
                        let handle = this.composer.read(cx).focus_handle(cx);
                        handle.focus(window, cx);
                        this.status_notice = None;
                        cx.notify();
                    })),
            )
            .when(is_latest_assistant, |this| {
                this.child(
                    Button::new(format!("asst-like-{}", card.row_id))
                        .ghost()
                        .compact()
                        .icon(IconName::ThumbsUp)
                        .when(liked, |b| b.text_color(rgb(palette.primary)))
                        .tooltip(self.tr("chat.assistant.like"))
                        .accessibility_label(self.tr("chat.assistant.like"))
                        .disabled(!can_feedback)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_assistant_feedback("like", cx);
                        })),
                )
                .child(
                    Button::new(format!("asst-dislike-{}", card.row_id))
                        .ghost()
                        .compact()
                        .icon(IconName::ThumbsDown)
                        .when(disliked, |b| b.text_color(rgb(palette.error)))
                        .tooltip(self.tr("chat.assistant.dislike"))
                        .accessibility_label(self.tr("chat.assistant.dislike"))
                        .disabled(!can_feedback)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_assistant_feedback("dislike", cx);
                        })),
                )
                .child(
                    Button::new(format!("asst-retry-{}", card.row_id))
                        .ghost()
                        .compact()
                        .icon(IconName::RefreshCw)
                        .tooltip(self.tr("chat.assistant.retry"))
                        .accessibility_label(self.tr("chat.assistant.retry"))
                        .disabled(!can_retry)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.retry_last_turn(cx);
                        })),
                )
                .child(
                    Button::new(format!("asst-fork-{}", card.row_id))
                        .ghost()
                        .compact()
                        .icon(asset_icon(nibi_icons::GIT_BRANCH))
                        .tooltip(self.tr("chat.assistant.fork"))
                        .accessibility_label(self.tr("chat.assistant.fork"))
                        .disabled(!can_fork)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fork_session(cx);
                        })),
                )
            });

        v_flex()
            .id(format!("assistant-reply-{}", card.row_id))
            .group(group_name)
            .w_full()
            .gap_1p5()
            .py_1()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_h(px(22.))
                    .child(h_flex().items_center().gap_1p5().when_some(
                        card.model.clone(),
                        |this, model| {
                            this.child(
                                div()
                                    .font_family(theme::font_mono())
                                    .text_size(code_px(11.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(model),
                            )
                        },
                    ))
                    .child(action_bar),
            )
            .child(
                div()
                    .w_full()
                    .text_size(ui_px(14.))
                    .text_color(rgb(palette.ink))
                    .child(self.render_markdown_entity(
                        &tv_entity,
                        card.streaming && !self.appearance.reduced_motion,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn render_subagent_card(
        &self,
        card: &SubagentCard,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = card.status == "running";
        let status_color = match card.status.as_str() {
            "running" => palette.brand,
            "success" | "completed" => palette.success,
            "failed" => palette.error,
            _ => palette.ink_subtle,
        };
        let status_key = match card.status.as_str() {
            "running" => Some("chat.tool.status.running"),
            "success" | "completed" => Some("chat.tool.status.success"),
            "failed" => Some("chat.tool.status.error"),
            "cancelled" => Some("chat.tool.status.cancelled"),
            _ => None,
        };
        v_flex()
            .id(format!("subagent-card-{}", card.row_id))
            .w_full()
            .gap_1p5()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size_6()
                            .rounded(px(6.))
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(rgb(palette.border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .text_color(rgb(palette.primary))
                            .child(Icon::new(IconName::Bot).size(px(14.))),
                    )
                    .child(
                        div()
                            .font_semibold()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(card.label.clone()),
                    )
                    .when_some(card.subagent_type.clone(), |this, kind| {
                        this.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(rgb(palette.surface))
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(kind),
                        )
                    })
                    .child(div().flex_1())
                    .when_some(status_key, |this, key| {
                        let label = self.tr(key);
                        this.child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(div().size(px(7.)).rounded_full().bg(rgb(status_color)))
                                .child(if running && !self.appearance.reduced_motion {
                                    ShimmerText::new(label)
                                        .id(SharedString::from(format!(
                                            "subagent-run-{}",
                                            card.row_id
                                        )))
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .into_any_element()
                                } else {
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(status_color))
                                        .child(label)
                                        .into_any_element()
                                }),
                        )
                    })
                    .when_some(card.child_session_id.clone(), |this, child_id| {
                        this.child(
                            Button::new(format!("subagent-open-{}", card.row_id))
                                .ghost()
                                .compact()
                                .icon(IconName::ExternalLink)
                                .tooltip(self.tr("chat.subagent.open"))
                                .accessibility_label(self.tr("chat.subagent.open"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_subagent_session(child_id.clone(), cx);
                                })),
                        )
                    }),
            )
            .when_some(card.summary_text.clone(), |this, summary| {
                this.child(
                    div()
                        .pl_8()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(summary),
                )
            })
            .into_any_element()
    }

    fn render_artifact_card(
        &self,
        card: &ArtifactCard,
        palette: theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon = match card.artifact_type.as_str() {
            "chart" => IconName::ChartPie,
            "board" | "metrics" => IconName::LayoutDashboard,
            "table" => IconName::Frame,
            _ => IconName::FileText,
        };
        let mut meta = vec![card.artifact_type.clone()];
        if !card.mime_type.is_empty() {
            meta.push(card.mime_type.clone());
        }
        if card.size_bytes > 0 {
            meta.push(format_attachment_bytes(card.size_bytes));
        }

        h_flex()
            .id(format!("artifact-card-{}", card.row_id))
            .cursor_pointer()
            .w_full()
            .items_center()
            .gap_3()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .hover(move |s| {
                s.bg(rgb(palette.hover))
                    .border_color(rgb(palette.border_strong))
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.artifact_panel_open = true;
                cx.notify();
            }))
            .child(
                div()
                    .size_7()
                    .rounded(px(8.))
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .text_color(rgb(palette.primary))
                    .child(Icon::new(icon).size(px(14.))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_semibold()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(card.name.clone()),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(theme::font_mono())
                            .text_size(code_px(10.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(meta.join(" · ")),
                    ),
            )
            .child(
                Button::new(format!("artifact-open-{}", card.row_id))
                    .ghost()
                    .compact()
                    .icon(IconName::ExternalLink)
                    .tooltip(self.tr("chat.artifact.open"))
                    .accessibility_label(self.tr("chat.artifact.open"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.artifact_panel_open = true;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_turn_changes_card(
        &self,
        card: &TurnChangesCard,
        palette: theme::Palette,
        active_diff_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let files_str = card.files.to_string();
        let files_label = i18n::format(
            self.locale,
            "chat.changes.files_count",
            &[("files", &files_str)],
        );
        let row_id = card.row_id;
        let has_diff = card.inline_diff.is_some();
        let expanded = has_diff
            && self
                .conversation_state
                .is_tool_expanded(&card.card_id, true);
        let toggle_id = card.card_id.clone();
        let diff_actions = if expanded {
            card.inline_diff
                .as_ref()
                .map(|diff| self.render_diff_action_buttons(&card.card_id, diff, cx))
        } else {
            None
        };

        let header = h_flex()
            .id(format!("turn-changes-hdr-{row_id}"))
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .when(has_diff, |this| {
                this.cursor_pointer()
                    .hover(move |s| s.bg(rgb(palette.hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conversation_state
                            .toggle_tool_expanded(&toggle_id, true);
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(palette.primary))
                    .child(asset_icon(nibi_icons::GIT_DIFF)),
            )
            .child(
                div()
                    .font_medium()
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(self.tr("chat.changes.title")),
            )
            .child(
                div()
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(files_label),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.))
                            .bg(rgb(palette.diff_added_bg))
                            .font_family(theme::font_mono())
                            .font_semibold()
                            .text_size(code_px(10.))
                            .text_color(rgb(palette.diff_added_fg))
                            .child(format!("+{}", card.additions)),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(4.))
                            .bg(rgb(palette.diff_removed_bg))
                            .font_family(theme::font_mono())
                            .font_semibold()
                            .text_size(code_px(10.))
                            .text_color(rgb(palette.diff_removed_fg))
                            .child(format!("-{}", card.deletions)),
                    ),
            )
            .when(card.reverted, |this| {
                this.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(4.))
                        .bg(rgb(palette.surface))
                        .text_size(ui_px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("chat.changes.reverted")),
                )
            })
            .child(div().flex_1())
            .when_some(diff_actions, |this, actions| this.child(actions))
            .child(
                Button::new(format!("turn-changes-inspect-{row_id}"))
                    .ghost()
                    .compact()
                    .icon(IconName::ExternalLink)
                    .tooltip(self.tr("chat.changes.view_inspector"))
                    .accessibility_label(self.tr("chat.changes.view_inspector"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.changes_panel_open = true;
                        this.refresh_changes(Some(row_id), cx);
                    })),
            );

        let mut root = v_flex()
            .id(format!("turn-changes-card-{row_id}"))
            .w_full()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .overflow_hidden()
            .child(header);

        if expanded && let Some(diff) = &card.inline_diff {
            let diff_key = format!("turn-diff:{}", card.card_id);
            if let Some(diff_el) = self.render_inline_diff_block(
                &diff_key,
                &card.card_id,
                diff,
                palette,
                active_diff_keys,
                cx,
            ) {
                root = root.child(diff_el);
            }
        }
        root.into_any_element()
    }

    fn render_timeline_marker_card(
        &self,
        card: &TimelineMarkerCard,
        palette: theme::Palette,
    ) -> AnyElement {
        h_flex()
            .id(format!("timeline-marker-{}", card.row_id))
            .w_full()
            .items_center()
            .gap_3()
            .py_1()
            .child(div().flex_1().h(px(1.)).bg(rgb(palette.border)))
            .child(
                div()
                    .px_2p5()
                    .py_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface))
                    .text_size(ui_px(11.))
                    .text_color(rgb(palette.ink_subtle))
                    .child(card.text.clone()),
            )
            .child(div().flex_1().h(px(1.)).bg(rgb(palette.border)))
            .into_any_element()
    }

    fn render_hook_invocation_card(
        &self,
        card: &HookInvocationCard,
        palette: theme::Palette,
    ) -> AnyElement {
        let state_label = match card.state.as_str() {
            "running" => self.tr("chat.hook.state.running"),
            "completed" => self.tr("chat.hook.state.completed"),
            "failed" => self.tr("chat.hook.state.failed"),
            _ => self.tr("chat.tool.status.unknown"),
        };
        let state_color = match card.state.as_str() {
            "completed" => palette.success,
            "failed" => palette.error,
            "running" => palette.brand,
            _ => palette.ink_subtle,
        };
        let count_str = card.hook_count.to_string();
        let title = i18n::format(
            self.locale,
            "chat.hook.title",
            &[("event", &card.event_name)],
        );
        let count_label = i18n::format(self.locale, "chat.hook.count", &[("count", &count_str)]);

        let exec_rows: Vec<AnyElement> = card
            .executions
            .iter()
            .map(|exec| {
                let outcome_color = match exec.outcome.as_deref() {
                    Some("blocked" | "failed" | "timed_out") => palette.error,
                    Some("success") => palette.success,
                    _ => palette.ink_subtle,
                };
                let outcome_label = match exec.outcome.as_deref() {
                    Some("success") => Some(self.tr("chat.tool.status.success")),
                    Some("blocked") => Some(self.tr("chat.hook.outcome.blocked")),
                    Some("failed") => Some(self.tr("chat.tool.status.error")),
                    Some("cancelled") => Some(self.tr("chat.tool.status.cancelled")),
                    Some("timed_out") => Some(self.tr("chat.hook.outcome.timed_out")),
                    _ => None,
                };
                h_flex()
                    .items_center()
                    .gap_2()
                    .text_size(ui_px(11.))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(outcome_color)))
                    .child(
                        div()
                            .font_medium()
                            .text_color(rgb(palette.ink))
                            .child(exec.name.clone()),
                    )
                    .when_some(outcome_label, |this, label| {
                        this.child(div().text_color(rgb(outcome_color)).child(label))
                    })
                    .when_some(exec.block_reason.clone(), |this, reason| {
                        this.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_color(rgb(palette.ink_subtle))
                                .child(truncate_chars(&reason, 120)),
                        )
                    })
                    .when_some(exec.duration_ms, |this, ms| {
                        this.child(
                            div()
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(format!("{ms}ms")),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        v_flex()
            .id(format!("hook-card-{}", card.row_id))
            .w_full()
            .gap_1p5()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.surface))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(7.)).rounded_full().bg(rgb(state_color)))
                    .child(
                        div()
                            .font_medium()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(state_color))
                            .child(state_label),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(count_label),
                    ),
            )
            .when(!exec_rows.is_empty(), |this| {
                this.child(v_flex().gap_1().pl_3().children(exec_rows))
            })
            .into_any_element()
    }

    fn render_workflow_event_card(
        &self,
        card: &WorkflowEventCard,
        palette: theme::Palette,
        active_text_keys: &mut BTreeSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tv_key = format!("workflow:{}", card.card_id);
        active_text_keys.insert(tv_key.clone());
        let tv_entity = self.conversation_state.ensure_text_view(
            &tv_key,
            card.content_hash,
            &card.markdown,
            cx,
        );
        v_flex()
            .id(format!("workflow-card-{}", card.row_id))
            .w_full()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .text_size(ui_px(13.))
            .child(self.render_markdown_entity(&tv_entity, false, cx))
            .into_any_element()
    }

    pub(super) fn render_conversation_region(
        &self,
        palette: theme::Palette,
        render_now: u64,
        draft_mode: bool,
        selected_worktree_read_only: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        i18n::set_active_ui_locale(self.locale);

        let loading_older = self.loading_older;
        let has_older_rows = self.conversation_state.has_older_rows();
        let show_welcome = !loading_older
            && !has_older_rows
            && (draft_mode || self.conversation_state.rows.is_empty());

        let goal_panel: Option<AnyElement> = self.conversation_state.goal_summary().map(|goal| {
            let mut meta = i18n::format(
                self.locale,
                "chat.goal.header",
                &[("status", &goal.status_label)],
            );
            if goal.iteration > 0 {
                let round_str = goal.iteration.to_string();
                meta.push_str(" · ");
                meta.push_str(&i18n::format(
                    self.locale,
                    "chat.goal.round",
                    &[("round", &round_str)],
                ));
            }
            if goal.time_used_seconds > 0 {
                let elapsed = format_elapsed(goal.time_used_seconds);
                meta.push_str(" · ");
                meta.push_str(&i18n::format(
                    self.locale,
                    "chat.goal.elapsed",
                    &[("elapsed", &elapsed)],
                ));
            }
            v_flex()
                .gap_1()
                .p_2p5()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    div()
                        .text_size(ui_px(11.))
                        .font_medium()
                        .text_color(rgb(palette.ink_subtle))
                        .child(meta),
                )
                .child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink))
                        .child(goal.objective),
                )
                .into_any_element()
        });

        let plan_items = self.conversation_state.plan_items();
        let plan_panel: Option<AnyElement> = if plan_items.is_empty() {
            None
        } else {
            let completed = plan_items
                .iter()
                .filter(|item| item.status == "completed")
                .count();
            let completed_str = completed.to_string();
            let total_str = plan_items.len().to_string();
            let rows: Vec<AnyElement> = plan_items
                .iter()
                .map(|item| {
                    let color = match item.status.as_str() {
                        "completed" => palette.success,
                        "inProgress" => palette.brand,
                        _ => palette.ink_subtle,
                    };
                    let icon = match item.status.as_str() {
                        "completed" => IconName::CircleCheck,
                        "inProgress" => IconName::LoaderCircle,
                        _ => IconName::Square,
                    };
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(rgb(color))
                                .child(Icon::new(icon).size(px(13.))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(item.content.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(ui_px(10.))
                                .text_color(rgb(color))
                                .child(item.status_label().to_owned()),
                        )
                        .into_any_element()
                })
                .collect();
            Some(
                v_flex()
                    .gap_1p5()
                    .p_2p5()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .font_medium()
                            .text_color(rgb(palette.ink_subtle))
                            .child(i18n::format(
                                self.locale,
                                "chat.plan.header",
                                &[("completed", &completed_str), ("total", &total_str)],
                            )),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };

        let queued_items = self.conversation_state.queued_items();
        let auto_drain = self.conversation_state.auto_drain_enabled();
        let queue_panel: Option<AnyElement> = if queued_items.is_empty() {
            None
        } else {
            let app_entity = cx.entity().downgrade();
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, (queue_item_id, text)) in queued_items.iter().enumerate() {
                let send_id = queue_item_id.clone();
                let delete_id = queue_item_id.clone();
                let edit_id = queue_item_id.clone();
                let up_id = queue_item_id.clone();
                let up_before = if index > 0 {
                    Some(queued_items[index - 1].0.clone())
                } else {
                    None
                };
                let down_id = queue_item_id.clone();
                let down_before = if index + 2 < queued_items.len() {
                    Some(queued_items[index + 2].0.clone())
                } else {
                    None
                };
                let can_move_up = index > 0;
                let can_move_down = index + 1 < queued_items.len();
                let lock = self.conversation_state.queue_item_edit_lock(queue_item_id);
                let locked_by_self = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id == self.editor_id)
                    || (lock.is_none()
                        && self.editing_queue_item.as_deref() == Some(queue_item_id.as_str()));
                let locked_by_other = lock
                    .as_ref()
                    .is_some_and(|lock| lock.editor_id != self.editor_id);
                let locked = locked_by_self || locked_by_other;
                let lock_badge = if locked_by_self {
                    Some(self.tr("chat.queue.editing_self").to_owned())
                } else {
                    lock.as_ref().map(|lock| {
                        i18n::format(
                            self.locale,
                            "chat.queue.editing_other",
                            &[("origin", lock.origin_label())],
                        )
                    })
                };

                let row_group = SharedString::from(format!("queue-row-group-{index}"));
                let config_busy = self.config_busy;
                let release_id = queue_item_id.clone();
                let menu_app = app_entity.clone();
                let label_move_up = self.tr("chat.queue.move_up").to_owned();
                let label_move_down = self.tr("chat.queue.move_down").to_owned();
                let label_release = self.tr("chat.queue.release_lock").to_owned();
                let label_delete = self.tr("chat.queue.delete").to_owned();

                rows.push(
                    h_flex()
                        .id(format!("queue-row-{index}"))
                        .group(row_group.clone())
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(px(8.))
                        .items_center()
                        .hover(move |s| s.bg(rgb(palette.hover)))
                        .child(
                            div()
                                .size_5()
                                .rounded_full()
                                .bg(rgb(palette.surface))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .font_family(theme::font_mono())
                                .text_size(code_px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child((index + 1).to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(text.clone()),
                        )
                        .when_some(lock_badge, |this, badge| {
                            this.child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(rgb(palette.accent))
                                    .text_size(ui_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(badge),
                            )
                        })
                        .child(
                            h_flex()
                                .gap_0p5()
                                .items_center()
                                .flex_shrink_0()
                                .invisible()
                                .group_hover(row_group, |s| s.visible())
                                .child(
                                    Button::new(format!("queue-send-{index}"))
                                        .ghost()
                                        .compact()
                                        .icon(IconName::Play)
                                        .tooltip(self.tr("chat.queue.send_now"))
                                        .accessibility_label(self.tr("chat.queue.send_now"))
                                        .disabled(config_busy || locked)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send_queued_now(send_id.clone(), cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-edit-{index}"))
                                        .ghost()
                                        .compact()
                                        .icon(inline_icon(SVG_PENCIL))
                                        .tooltip(self.tr("chat.queue.edit"))
                                        .accessibility_label(self.tr("chat.queue.edit"))
                                        .disabled(config_busy || locked_by_other)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.begin_edit_queue_item(edit_id.clone(), window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(format!("queue-more-{index}"))
                                        .ghost()
                                        .compact()
                                        .icon(IconName::Ellipsis)
                                        .tooltip(self.tr("chat.queue.more"))
                                        .accessibility_label(self.tr("chat.queue.more"))
                                        .dropdown_menu_with_anchor(
                                            Anchor::TopRight,
                                            move |menu, _, _| {
                                                let app_up = menu_app.clone();
                                                let app_down = menu_app.clone();
                                                let app_rel = menu_app.clone();
                                                let app_del = menu_app.clone();
                                                let up_id = up_id.clone();
                                                let up_before = up_before.clone();
                                                let down_id = down_id.clone();
                                                let down_before = down_before.clone();
                                                let release_id = release_id.clone();
                                                let delete_id = delete_id.clone();
                                                let mut menu = menu
                                                    .min_w(px(164.))
                                                    .item(
                                                        PopupMenuItem::new(label_move_up.clone())
                                                            .icon(IconName::ArrowUp)
                                                            .disabled(
                                                                config_busy || !can_move_up || locked,
                                                            )
                                                            .on_click(move |_, _, cx| {
                                                                if let Some(app) = app_up.upgrade()
                                                                {
                                                                    app.update(cx, |this, cx| {
                                                                        this.reorder_queue_item(
                                                                            up_id.clone(),
                                                                            up_before.clone(),
                                                                            cx,
                                                                        );
                                                                    });
                                                                }
                                                            }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(label_move_down.clone())
                                                            .icon(IconName::ArrowDown)
                                                            .disabled(
                                                                config_busy
                                                                    || !can_move_down
                                                                    || locked,
                                                            )
                                                            .on_click(move |_, _, cx| {
                                                                if let Some(app) =
                                                                    app_down.upgrade()
                                                                {
                                                                    app.update(cx, |this, cx| {
                                                                        this.reorder_queue_item(
                                                                            down_id.clone(),
                                                                            down_before.clone(),
                                                                            cx,
                                                                        );
                                                                    });
                                                                }
                                                            }),
                                                    );
                                                if locked_by_other {
                                                    menu = menu.item(
                                                        PopupMenuItem::new(label_release.clone())
                                                            .icon(inline_icon(SVG_UNLOCK))
                                                            .disabled(config_busy)
                                                            .on_click(move |_, _, cx| {
                                                                if let Some(app) = app_rel.upgrade()
                                                                {
                                                                    app.update(cx, |this, cx| {
                                                                        this.release_queue_item_edit_lock(
                                                                            release_id.clone(),
                                                                            cx,
                                                                        );
                                                                    });
                                                                }
                                                            }),
                                                    );
                                                }
                                                menu.separator().item(
                                                    PopupMenuItem::new(label_delete.clone())
                                                        .icon(IconName::Delete)
                                                        .danger()
                                                        .disabled(config_busy || locked)
                                                        .on_click(move |_, _, cx| {
                                                            if let Some(app) = app_del.upgrade() {
                                                                app.update(cx, |this, cx| {
                                                                    this.delete_queue_item(
                                                                        delete_id.clone(),
                                                                        cx,
                                                                    );
                                                                });
                                                            }
                                                        }),
                                                )
                                            },
                                        ),
                                ),
                        )
                        .into_any_element(),
                );
            }
            let count_str = queued_items.len().to_string();
            let header = i18n::format(self.locale, "chat.queue.header", &[("count", &count_str)]);
            let drain_tooltip = if auto_drain {
                self.tr("chat.queue.pause_auto")
            } else {
                self.tr("chat.queue.resume_auto")
            };
            Some(
                v_flex()
                    .gap_1()
                    .p_2p5()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .px_1()
                            .child(
                                div()
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(Icon::new(IconName::Inbox).size(px(13.))),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(11.))
                                    .font_medium()
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(header),
                            )
                            .when(!auto_drain, |this| {
                                this.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(4.))
                                        .bg(rgb(palette.warning_bg))
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.warning))
                                        .child(self.tr("chat.queue.paused_badge")),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                Button::new("queue-toggle-drain")
                                    .ghost()
                                    .compact()
                                    .icon(if auto_drain {
                                        IconName::Pause
                                    } else {
                                        IconName::Play
                                    })
                                    .tooltip(drain_tooltip)
                                    .accessibility_label(drain_tooltip)
                                    .disabled(self.config_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_auto_drain(!auto_drain, cx);
                                    })),
                            ),
                    )
                    .children(rows)
                    .into_any_element(),
            )
        };

        let background_works = self.conversation_state.background_works();
        let background_panel: Option<AnyElement> = if background_works.is_empty() {
            None
        } else {
            let busy = self.config_busy;
            let mut rows: Vec<AnyElement> = Vec::new();
            for (index, work) in background_works.iter().enumerate() {
                let work_id = work.work_id.clone();
                let title = if work.title.is_empty() {
                    work.kind_label().to_owned()
                } else {
                    format!("{} · {}", work.kind_label(), work.title)
                };
                let status_color = match work.status.as_str() {
                    "running" => palette.brand,
                    "failed" => palette.error,
                    _ => palette.ink_subtle,
                };
                let status_text = if work.stalled {
                    i18n::format(
                        self.locale,
                        "chat.bg.stalled",
                        &[("status", work.status_label())],
                    )
                } else {
                    work.status_label().to_owned()
                };
                let showing_output = self.background_output_work_id.as_deref()
                    == Some(work.work_id.as_str())
                    && self.background_output.is_some();
                let output_work_id = work.work_id.clone();
                let kind_icon = match work.kind.as_str() {
                    "bash" => asset_icon(nibi_icons::TERMINAL),
                    "subagent" => Icon::new(IconName::Bot).size(px(13.)),
                    "workflow" => Icon::new(IconName::GalleryVerticalEnd).size(px(13.)),
                    _ => Icon::new(IconName::LoaderCircle).size(px(13.)),
                };
                let output_tooltip = if showing_output {
                    self.tr("chat.bg.hide_output")
                } else {
                    self.tr("chat.bg.show_output")
                };

                rows.push(
                    h_flex()
                        .gap_2()
                        .px_1()
                        .py_0p5()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(kind_icon),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .text_color(rgb(palette.ink))
                                        .child(title),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .flex_shrink_0()
                                .child(div().size(px(6.)).rounded_full().bg(rgb(status_color)))
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(status_color))
                                        .child(status_text),
                                )
                                .when(work.kind == "bash", |this| {
                                    this.child(
                                        Button::new(format!("background-output-{index}"))
                                            .ghost()
                                            .compact()
                                            .icon(if showing_output {
                                                IconName::EyeOff
                                            } else {
                                                IconName::Eye
                                            })
                                            .tooltip(output_tooltip)
                                            .accessibility_label(output_tooltip)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.load_background_output(
                                                    output_work_id.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .when(work.cancellable, |this| {
                                    this.child(
                                        Button::new(format!("background-cancel-{index}"))
                                            .ghost()
                                            .compact()
                                            .icon(IconName::Close)
                                            .tooltip(self.tr("common.cancel"))
                                            .accessibility_label(self.tr("common.cancel"))
                                            .disabled(busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cancel_background_work(work_id.clone(), cx);
                                            })),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
            let mut output_rows: Vec<AnyElement> = Vec::new();
            if self.background_output_work_id.is_some() {
                if self.background_output_loading {
                    output_rows.push(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(self.tr("chat.bg.loading_output"))
                            .into_any_element(),
                    );
                }
                if let Some(error) = self.background_output_error.clone() {
                    output_rows.push(
                        div()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.error))
                            .child(error)
                            .into_any_element(),
                    );
                }
                if let Some(view) = &self.background_output {
                    if let Some(message) = view.message() {
                        output_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(message)
                                .into_any_element(),
                        );
                    } else {
                        let mut heading = self.tr("chat.bg.output_heading").to_owned();
                        if let Some(status) = view.status_label() {
                            heading = format!("{heading} · {status}");
                        }
                        if view.truncated {
                            heading = format!("{heading} · {}", self.tr("chat.bg.output_tail"));
                        }
                        output_rows.push(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(heading)
                                .into_any_element(),
                        );
                        let output_text = if view.output.trim().is_empty() {
                            self.tr("chat.bg.output_empty").to_owned()
                        } else {
                            view.output.clone()
                        };
                        output_rows.push(
                            div()
                                .id("background-output-scroll")
                                .max_h(px(200.))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .font_family(theme::font_mono())
                                .child(div().text_size(code_px(11.)).child(output_text))
                                .into_any_element(),
                        );
                        if let Some(path) = &view.output_path {
                            output_rows.push(
                                div()
                                    .font_family(theme::font_mono())
                                    .text_size(code_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .child(i18n::format(
                                        self.locale,
                                        "chat.bg.output_file",
                                        &[("path", path)],
                                    ))
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            let bg_count = background_works.len().to_string();
            Some(
                v_flex()
                    .gap_1()
                    .p_2p5()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.card))
                    .child(
                        div()
                            .px_1()
                            .text_size(ui_px(11.))
                            .font_medium()
                            .text_color(rgb(palette.ink_subtle))
                            .child(i18n::format(
                                self.locale,
                                "chat.bg.header",
                                &[("count", &bg_count)],
                            )),
                    )
                    .children(rows)
                    .children(output_rows)
                    .into_any_element(),
            )
        };

        let conversation_error = self.conversation_state.last_error();
        let api_retry_label = self.conversation_state.api_retry_label();
        let mut status_banners: Vec<AnyElement> = Vec::new();
        if selected_worktree_read_only {
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(Icon::new(IconName::Info).size(px(14.)))
                    .child(self.tr("chat.banner.worktree_readonly"))
                    .into_any_element(),
            );
        }
        if let Some((message, code)) = conversation_error {
            let text = if code.is_empty() {
                i18n::format(
                    self.locale,
                    "chat.banner.session_error",
                    &[("message", &message)],
                )
            } else {
                i18n::format(
                    self.locale,
                    "chat.banner.session_error_code",
                    &[("message", &message), ("code", &code)],
                )
            };
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.error))
                    .bg(rgb(palette.error_bg))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.error))
                    .child(Icon::new(IconName::CircleAlert).size(px(14.)))
                    .child(div().flex_1().child(text))
                    .into_any_element(),
            );
        }
        if let Some(label) = api_retry_label {
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .text_size(ui_px(12.))
                    .text_color(rgb(palette.ink))
                    .child(Icon::new(IconName::RefreshCw).size(px(14.)))
                    .child(label)
                    .into_any_element(),
            );
        }
        if let Some(admission) =
            parse_workspace_hook_admission(&self.conversation_state.workspace_hook_admission)
            && let Some(session_id) = self.selected_session.as_deref()
        {
            let dismiss_key = admission.dismiss_key(session_id);
            if !self.hook_banner_dismissed.contains(&dismiss_key) {
                let count_str = admission.pending_count.to_string();
                let dismiss_key_for_click = dismiss_key.clone();
                status_banners.push(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .p_3()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.warning_bg))
                        .child(
                            div()
                                .text_color(rgb(palette.warning))
                                .child(Icon::new(IconName::TriangleAlert).size(px(14.))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink))
                                .child(i18n::format(
                                    self.locale,
                                    "chat.banner.hook_pending",
                                    &[("count", &count_str)],
                                )),
                        )
                        .child(
                            Button::new("hook-admission-review")
                                .secondary()
                                .compact()
                                .label(self.tr("chat.banner.hook_review"))
                                .disabled(self.hook_review_busy || self.draft_mode)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.request_workspace_hook_review(cx);
                                })),
                        )
                        .child(
                            Button::new("hook-admission-dismiss")
                                .ghost()
                                .compact()
                                .icon(IconName::Close)
                                .tooltip(self.tr("chat.banner.dismiss"))
                                .accessibility_label(self.tr("chat.banner.dismiss"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.hook_banner_dismissed
                                        .insert(dismiss_key_for_click.clone());
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        if let Some(expected_ids) = self.held_queue_confirm.clone() {
            let count_str = expected_ids.len().to_string();
            let keep_ids = expected_ids.clone();
            let clear_ids = expected_ids;
            let keep_delivery = self.held_queue_confirm_delivery.clone();
            let clear_delivery = self.held_queue_confirm_delivery.clone();
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_px(12.))
                            .text_color(rgb(palette.ink))
                            .child(i18n::format(
                                self.locale,
                                "chat.queue.held_confirm",
                                &[("count", &count_str)],
                            )),
                    )
                    .child(
                        Button::new("held-queue-keep")
                            .secondary()
                            .compact()
                            .label(self.tr("chat.queue.keep_and_send"))
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                this.submit_message(
                                    Some("keepQueueAndSend".to_owned()),
                                    Some(keep_ids.clone()),
                                    keep_delivery.as_deref(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-clear")
                            .secondary()
                            .compact()
                            .label(self.tr("chat.queue.clear_and_send"))
                            .disabled(self.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                this.submit_message(
                                    Some("clearQueueAndSend".to_owned()),
                                    Some(clear_ids.clone()),
                                    clear_delivery.as_deref(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("held-queue-cancel")
                            .ghost()
                            .compact()
                            .label(self.tr("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.held_queue_confirm = None;
                                this.held_queue_confirm_delivery = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(shared) = self.conversation_state.shared_context_import.clone()
            && shared.status != "discarded"
        {
            let pending = shared.is_pending();
            let mut banner_children: Vec<AnyElement> = vec![
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .font_semibold()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(i18n::format(
                                self.locale,
                                "chat.banner.shared_title",
                                &[("title", &shared.title)],
                            )),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(rgb(palette.ink_subtle))
                            .child(if pending {
                                i18n::format(
                                    self.locale,
                                    "chat.banner.shared_pending",
                                    &[("status", shared.status_label())],
                                )
                            } else {
                                i18n::format(
                                    self.locale,
                                    "chat.banner.shared_status",
                                    &[("status", shared.status_label())],
                                )
                            }),
                    )
                    .into_any_element(),
            ];
            if let Some(error) = self.shared_context_error.clone() {
                banner_children.push(
                    div()
                        .text_size(ui_px(11.))
                        .text_color(rgb(palette.error))
                        .child(error)
                        .into_any_element(),
                );
            }
            if pending {
                banner_children.push(
                    Button::new("shared-context-discard")
                        .ghost()
                        .compact()
                        .label(if self.shared_context_busy {
                            self.tr("chat.banner.dismissing")
                        } else {
                            self.tr("chat.banner.dismiss")
                        })
                        .disabled(self.shared_context_busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.discard_pending_shared_context(cx);
                        }))
                        .into_any_element(),
                );
            }
            status_banners.push(
                h_flex()
                    .gap_2()
                    .items_center()
                    .p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.accent))
                    .children(banner_children)
                    .into_any_element(),
            );
        }

        // ── 交互提问 / 权限确认 / 工作区 Hook 审批卡片（带立体 Kbd 键帽与单/多选选项卡） ──
        let pending_interactions = self.conversation_state.pending_interactions.clone();
        let interaction_busy = self.interaction_busy.clone();
        let hook_review_busy = self.hook_review_busy;
        let interaction_answers = self.interaction_answers.clone();
        let mut interaction_panels: Vec<AnyElement> = Vec::new();
        for (index, interaction) in pending_interactions.iter().enumerate() {
            let interaction_id = interaction["interactionId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if interaction_id.is_empty() {
                continue;
            }
            let kind = interaction["kind"].as_str().unwrap_or_default();
            let payload = &interaction["payload"];
            let busy = interaction_busy.as_deref() == Some(interaction_id.as_str());
            let mut panel = v_flex()
                .gap_3()
                .w_full()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(palette.border_strong))
                .bg(rgb(palette.card))
                .p_4();

            match kind {
                "permission" => {
                    let tool = payload["toolName"]
                        .as_str()
                        .unwrap_or_else(|| self.tr("chat.export.tool_label"));
                    panel = panel.child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size_6()
                                            .rounded(px(6.))
                                            .bg(rgb(palette.surface))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(rgb(palette.primary))
                                            .child(tool_kind_icon(
                                                if tool.eq_ignore_ascii_case("bash") {
                                                    ToolKind::Bash
                                                } else {
                                                    ToolKind::Edit
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_size(ui_px(13.))
                                            .text_color(rgb(palette.primary))
                                            .child(i18n::format(
                                                self.locale,
                                                "chat.interaction.permission_title",
                                                &[("tool", tool)],
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(Kbd::label("Enter").outline())
                                    .child(Kbd::label("Esc").outline()),
                            ),
                    );
                    if let Some(summary) = payload["summary"].as_str().map(str::trim)
                        && !summary.is_empty()
                    {
                        panel = panel.child(
                            div()
                                .text_size(ui_px(13.))
                                .text_color(rgb(palette.ink))
                                .child(summary.to_owned()),
                        );
                    }
                    let workflow_detail =
                        crate::workflow_transcript::format_workflow_permission_detail(
                            tool,
                            &payload["detail"],
                        );
                    if let Some(detail) =
                        workflow_detail.or_else(|| format_permission_detail(&payload["detail"]))
                    {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.surface))
                                .p_2p5()
                                .font_family(theme::font_mono())
                                .text_size(code_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(detail),
                        );
                    }
                    if payload["freeText"].as_bool() == Some(true) {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.permission_feedback)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(36.)),
                                ),
                        );
                    }
                    let mut options: Vec<&Value> = payload["options"]
                        .as_array()
                        .map(|options| options.iter().collect())
                        .unwrap_or_default();
                    if let Some(full) = payload
                        .get("fullAccessOption")
                        .filter(|value| value.is_object())
                    {
                        let full_id = full["optionId"].as_str();
                        if !options
                            .iter()
                            .any(|option| option["optionId"].as_str() == full_id)
                        {
                            options.push(full);
                        }
                    }
                    let mut buttons = Vec::new();
                    for (option_index, option) in options.into_iter().enumerate() {
                        let option_id = option["optionId"].as_str().unwrap_or_default().to_owned();
                        if option_id.is_empty() {
                            continue;
                        }
                        let label = option["label"]
                            .as_str()
                            .unwrap_or_else(|| self.tr("chat.interaction.option_fallback"))
                            .to_owned();
                        let primary = option["kind"].as_str() != Some("deny");
                        let id_for_click = interaction_id.clone();
                        let button = interaction_option_button(
                            palette,
                            label,
                            primary,
                            busy,
                            format!("perm-{index}-{option_index}"),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.respond_permission(
                                    id_for_click.clone(),
                                    option_id.clone(),
                                    window,
                                    cx,
                                );
                            },
                        ));
                        buttons.push(button.into_any_element());
                    }
                    if !buttons.is_empty() {
                        panel = panel.child(h_flex().flex_wrap().gap_2().children(buttons));
                    }
                }
                "userInput" => {
                    let tool = payload["toolName"].as_str().unwrap_or_default();
                    let prompt = payload["prompt"]
                        .as_str()
                        .unwrap_or_else(|| self.tr("chat.interaction.question_title"));
                    let title = if tool.eq_ignore_ascii_case("exitplanmode") {
                        self.tr("chat.interaction.plan_approval")
                    } else if tool.eq_ignore_ascii_case("askuserquestion") {
                        self.tr("chat.interaction.question_title")
                    } else {
                        self.tr("chat.interaction.input_title")
                    };
                    panel = panel.child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size_6()
                                            .rounded(px(6.))
                                            .bg(rgb(palette.surface))
                                            .border_1()
                                            .border_color(rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(rgb(palette.primary))
                                            .child(asset_icon(nibi_icons::SPARKLES)),
                                    )
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_size(ui_px(13.))
                                            .text_color(rgb(palette.primary))
                                            .child(title),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(Kbd::label("1–9").outline())
                                    .child(Kbd::label("Enter").outline())
                                    .child(Kbd::label("Esc").outline()),
                            ),
                    );
                    if let Some(seconds) = auto_resolution_countdown(interaction, render_now) {
                        let sec_str = seconds.to_string();
                        panel = panel.child(
                            div()
                                .text_size(ui_px(11.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(i18n::format(
                                    self.locale,
                                    "chat.interaction.countdown",
                                    &[("seconds", &sec_str)],
                                )),
                        );
                    }
                    let questions = payload["questions"].as_array().cloned().unwrap_or_default();
                    if questions.is_empty() {
                        panel = panel.child(
                            div()
                                .text_size(ui_px(13.))
                                .text_color(rgb(palette.ink))
                                .child(prompt.to_owned()),
                        );
                    } else if tool.eq_ignore_ascii_case("exitplanmode")
                        && let Some(plan) = payload["input"]["plan"].as_str()
                    {
                        let preview: String = plan.chars().take(600).collect();
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.surface))
                                .p_3()
                                .text_size(ui_px(12.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(preview),
                        );
                    }
                    for (question_index, question) in questions.iter().enumerate() {
                        let Some(question_text) = question["question"].as_str() else {
                            continue;
                        };
                        let header = question["header"]
                            .as_str()
                            .unwrap_or_else(|| self.tr("chat.interaction.question_header"));
                        let multi_select = question["multiSelect"].as_bool() == Some(true);
                        let selected_values = interaction_answers
                            .get(&interaction_answer_key(&interaction_id, question_text))
                            .cloned()
                            .unwrap_or_default();

                        let mut q_block =
                            v_flex().gap_2().child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded(px(4.))
                                                    .bg(rgb(palette.surface))
                                                    .text_size(ui_px(10.))
                                                    .font_semibold()
                                                    .text_color(rgb(palette.ink_subtle))
                                                    .child(header.to_owned()),
                                            )
                                            .when(multi_select, |this| {
                                                this.child(
                                                    div()
                                                        .text_size(ui_px(10.))
                                                        .text_color(rgb(palette.ink_subtle))
                                                        .child(self.tr(
                                                            "chat.interaction.multi_select_hint",
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(13.))
                                            .font_medium()
                                            .text_color(rgb(palette.ink))
                                            .child(question_text.to_owned()),
                                    ),
                            );

                        let mut choice_cards: Vec<AnyElement> = Vec::new();
                        if let Some(options) = question["options"].as_array() {
                            for (option_index, option) in options.iter().enumerate() {
                                let value = option["value"]
                                    .as_str()
                                    .or_else(|| option["label"].as_str())
                                    .unwrap_or_default()
                                    .to_owned();
                                if value.is_empty() {
                                    continue;
                                }
                                let label_text =
                                    option["label"].as_str().unwrap_or(&value).to_owned();
                                let description_text = option["description"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned);
                                let is_selected =
                                    selected_values.iter().any(|entry| entry == &value);
                                let id_for_click = interaction_id.clone();
                                let question_for_click = question_text.to_owned();
                                let questions_for_click = questions.clone();

                                let indicator = div()
                                    .size(px(16.))
                                    .flex_shrink_0()
                                    .rounded(px(if multi_select { 4. } else { 999. }))
                                    .border_1()
                                    .border_color(rgb(if is_selected {
                                        palette.primary
                                    } else {
                                        palette.border_strong
                                    }))
                                    .bg(rgb(if is_selected {
                                        palette.primary
                                    } else {
                                        palette.paper
                                    }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(is_selected, |this| {
                                        this.text_color(rgb(palette.primary_foreground))
                                            .child(Icon::new(IconName::Check).size(px(11.)))
                                    });

                                let choice_row = h_flex()
                                    .id(format!("input-{index}-{question_index}-{option_index}"))
                                    .cursor_pointer()
                                    .items_center()
                                    .gap_2p5()
                                    .px_3()
                                    .py_2()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(rgb(if is_selected {
                                        palette.primary
                                    } else {
                                        palette.border
                                    }))
                                    .bg(rgb(if is_selected {
                                        palette.selected
                                    } else {
                                        palette.paper
                                    }))
                                    .when(!busy, |this| {
                                        this.hover(move |s| {
                                            s.bg(rgb(if is_selected {
                                                palette.selected
                                            } else {
                                                palette.hover
                                            }))
                                            .border_color(rgb(if is_selected {
                                                palette.primary
                                            } else {
                                                palette.border_strong
                                            }))
                                        })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.answer_question_option(
                                                    id_for_click.clone(),
                                                    question_for_click.clone(),
                                                    value.clone(),
                                                    questions_for_click.clone(),
                                                    multi_select,
                                                    cx,
                                                );
                                            }),
                                        )
                                    })
                                    .child(indicator)
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_size(ui_px(13.))
                                                    .font_medium()
                                                    .text_color(rgb(palette.ink))
                                                    .child(label_text),
                                            )
                                            .when_some(description_text, |this, desc| {
                                                this.child(
                                                    div()
                                                        .text_size(ui_px(11.))
                                                        .text_color(rgb(palette.ink_subtle))
                                                        .child(desc),
                                                )
                                            }),
                                    )
                                    .child(Kbd::label((option_index + 1).to_string()).outline());

                                choice_cards.push(choice_row.into_any_element());
                            }
                        }
                        if !choice_cards.is_empty() {
                            q_block = q_block.child(v_flex().gap_1p5().children(choice_cards));
                        }
                        panel = panel.child(q_block);
                    }

                    let mut actions = Vec::new();
                    let id_for_decline = interaction_id.clone();
                    actions.push(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                interaction_option_button(
                                    palette,
                                    self.tr("chat.interaction.decline").to_owned(),
                                    false,
                                    busy,
                                    format!("input-decline-{index}"),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.respond_interaction(
                                            id_for_decline.clone(),
                                            json!({"action": "decline"}),
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .into_any_element(),
                    );
                    if !questions.is_empty() {
                        let id_for_submit = interaction_id.clone();
                        let questions_for_submit = questions.clone();
                        let has_selection = questions.iter().any(|question| {
                            question["question"]
                                .as_str()
                                .and_then(|text| {
                                    interaction_answers
                                        .get(&interaction_answer_key(&interaction_id, text))
                                })
                                .is_some_and(|selected| !selected.is_empty())
                        });
                        actions.push(
                            interaction_option_button(
                                palette,
                                self.tr("chat.interaction.submit").to_owned(),
                                has_selection,
                                busy,
                                format!("input-submit-{index}"),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.submit_question_answers(
                                    id_for_submit.clone(),
                                    questions_for_submit.clone(),
                                    cx,
                                );
                            }))
                            .into_any_element(),
                        );
                    }
                    if payload["freeText"].as_bool() == Some(true) {
                        actions.push(
                            interaction_option_button(
                                palette,
                                self.tr("chat.interaction.send_reply").to_owned(),
                                true,
                                busy,
                                format!("input-reply-{index}"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_interaction_reply(window, cx);
                            }))
                            .into_any_element(),
                        );
                    }
                    if payload["freeText"].as_bool() == Some(true) {
                        panel = panel.child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .px_2()
                                .py_1()
                                .child(
                                    Textarea::new(&self.interaction_reply)
                                        .appearance(false)
                                        .bordered(false)
                                        .h(px(40.)),
                                ),
                        );
                    }
                    panel = panel.child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(h_flex().gap_2().children(actions)),
                    );
                }
                "workspaceHookReview" => {
                    if let Some(request) = parse_hook_review_request(payload) {
                        let events_s = request.event_count.to_string();
                        let hooks_s = request.hook_count.to_string();
                        let pending_s = request.pending_count.to_string();
                        let gen_s = request.generation.to_string();
                        panel =
                            panel
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(div().text_color(rgb(palette.warning)).child(
                                            Icon::new(IconName::TriangleAlert).size(px(15.)),
                                        ))
                                        .child(
                                            div()
                                                .font_semibold()
                                                .text_size(ui_px(13.))
                                                .text_color(rgb(palette.primary))
                                                .child(i18n::format(
                                                    self.locale,
                                                    "chat.interaction.hook_review_title",
                                                    &[("workspace", &request.workspace_label)],
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .rounded(px(8.))
                                        .bg(rgb(palette.error_bg))
                                        .p_2()
                                        .text_size(ui_px(11.))
                                        .text_color(rgb(palette.error))
                                        .child(self.tr("chat.interaction.hook_review_warning")),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(i18n::format(
                                            self.locale,
                                            "chat.interaction.hook_review_stats",
                                            &[
                                                ("events", &events_s),
                                                ("hooks", &hooks_s),
                                                ("pending", &pending_s),
                                                ("gen", &gen_s),
                                            ],
                                        )),
                                );
                        if !request.source_files.is_empty() {
                            let joined = request.source_files.join(", ");
                            panel = panel.child(
                                div()
                                    .font_family(theme::font_mono())
                                    .text_size(code_px(10.))
                                    .text_color(rgb(palette.ink_subtle))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(i18n::format(
                                        self.locale,
                                        "chat.interaction.hook_review_source",
                                        &[("source", &joined)],
                                    )),
                            );
                        }
                        let mut item_cards: Vec<AnyElement> = Vec::new();
                        for (item_index, item) in request.items.iter().enumerate() {
                            let mut card = v_flex()
                                .gap_1()
                                .p_2p5()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.paper))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .font_semibold()
                                                .child(item.display_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(ui_px(10.))
                                                .text_color(rgb(if item.can_trust() {
                                                    palette.error
                                                } else {
                                                    palette.ink_subtle
                                                }))
                                                .child(item.trust_label().to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(theme::font_mono())
                                        .text_size(code_px(11.))
                                        .px_2()
                                        .py_1()
                                        .rounded(px(6.))
                                        .bg(rgb(palette.surface))
                                        .child(item.display_command.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .child(item.meta_label()),
                                )
                                .child(
                                    div()
                                        .font_family(theme::font_mono())
                                        .text_size(code_px(10.))
                                        .text_color(rgb(palette.ink_subtle))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(i18n::format(
                                            self.locale,
                                            "chat.interaction.hook_review_source",
                                            &[("source", &item.source_path)],
                                        )),
                                );
                            let mut actions: Vec<AnyElement> = Vec::new();
                            if item.can_trust() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-trust-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label(self.tr("chat.interaction.hook_trust"))
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trust_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.editable {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                let enabled = !item.configured_enabled;
                                actions.push(
                                    Button::new(format!(
                                        "hook-toggle-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(if item.configured_enabled {
                                        self.tr("chat.interaction.hook_disable")
                                    } else {
                                        self.tr("chat.interaction.hook_enable")
                                    })
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_hook_item(
                                            &request_for_click,
                                            &item_id,
                                            enabled,
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if item.can_revoke() {
                                let request_for_click = request.clone();
                                let item_id = item.review_item_id.clone();
                                actions.push(
                                    Button::new(format!(
                                        "hook-revoke-{}-{item_index}",
                                        request.interaction_id
                                    ))
                                    .ghost()
                                    .compact()
                                    .label(self.tr("chat.interaction.hook_revoke"))
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.revoke_hook_items(
                                            &request_for_click,
                                            vec![item_id.clone()],
                                            cx,
                                        );
                                    }))
                                    .into_any_element(),
                                );
                            }
                            if !actions.is_empty() {
                                card = card.child(h_flex().gap_2().children(actions));
                            }
                            item_cards.push(card.into_any_element());
                        }
                        panel = panel.child(v_flex().gap_2().children(item_cards));
                        let trustable = request.trustable_item_ids();
                        if trustable.len() > 1 {
                            let request_for_click = request.clone();
                            let trust_count = trustable.len().to_string();
                            panel = panel.child(
                                h_flex().gap_2().child(
                                    Button::new(format!(
                                        "hook-trust-all-{}",
                                        request.interaction_id
                                    ))
                                    .secondary()
                                    .compact()
                                    .label(i18n::format(
                                        self.locale,
                                        "chat.interaction.hook_trust_all",
                                        &[("count", &trust_count)],
                                    ))
                                    .disabled(hook_review_busy)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let ids = request_for_click.trustable_item_ids();
                                            this.trust_hook_items(&request_for_click, ids, cx);
                                        },
                                    )),
                                ),
                            );
                        }
                    } else {
                        panel = panel
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(rgb(palette.primary))
                                    .child(self.tr("chat.interaction.hook_review_heading")),
                            )
                            .child(
                                div()
                                    .text_size(ui_px(12.))
                                    .child(self.tr("chat.interaction.hook_invalid_payload")),
                            );
                    }
                }
                _ => {}
            }
            interaction_panels.push(panel.into_any_element());
        }

        // ── 渲染结构化交互卡片流（彻底取代单块 TextView 字符串拼接） ──
        let card_elements: Vec<AnyElement> = if show_welcome {
            Vec::new()
        } else {
            let cards = self.conversation_state.projected_cards(&self.sessions);
            let latest_assistant_row = cards.iter().rev().find_map(|card| match card {
                ConversationCard::AssistantReply(reply) => Some(reply.row_id),
                _ => None,
            });
            let mut active_text_keys = BTreeSet::new();
            let mut active_diff_keys = BTreeSet::new();
            let mut elements = Vec::with_capacity(cards.len());
            for card in &cards {
                let element = match card {
                    ConversationCard::UserBubble(u) => self.render_user_bubble_card(
                        u,
                        palette,
                        selected_worktree_read_only,
                        &mut active_text_keys,
                        cx,
                    ),
                    ConversationCard::Reasoning(r) => self.render_reasoning_card(
                        r,
                        palette,
                        render_now,
                        &mut active_text_keys,
                        cx,
                    ),
                    ConversationCard::ToolCall(t) => {
                        self.render_tool_call_card(t, palette, &mut active_diff_keys, cx)
                    }
                    ConversationCard::AssistantReply(a) => self.render_assistant_reply_card(
                        a,
                        latest_assistant_row == Some(a.row_id),
                        palette,
                        selected_worktree_read_only,
                        &mut active_text_keys,
                        cx,
                    ),
                    ConversationCard::Subagent(s) => self.render_subagent_card(s, palette, cx),
                    ConversationCard::Artifact(a) => self.render_artifact_card(a, palette, cx),
                    ConversationCard::TurnChanges(tc) => {
                        self.render_turn_changes_card(tc, palette, &mut active_diff_keys, cx)
                    }
                    ConversationCard::TimelineMarker(m) => {
                        self.render_timeline_marker_card(m, palette)
                    }
                    ConversationCard::HookInvocation(h) => {
                        self.render_hook_invocation_card(h, palette)
                    }
                    ConversationCard::WorkflowEvent(w) => {
                        self.render_workflow_event_card(w, palette, &mut active_text_keys, cx)
                    }
                    ConversationCard::Unreadable(row_id) => div()
                        .id(format!("unreadable-{row_id}"))
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette.border))
                        .bg(rgb(palette.surface))
                        .text_size(ui_px(12.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(self.tr("chat.unreadable"))
                        .into_any_element(),
                };
                elements.push(element);
            }
            self.conversation_state
                .prune_card_entities(&active_text_keys, &active_diff_keys);
            elements
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .id("conversation-scroll")
                    .role(Role::Document)
                    .aria_label(self.tr("a11y.conversation"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .child(
                        div()
                            .max_w(px(820.))
                            .w_full()
                            .mx_auto()
                            .px_6()
                            .py_6()
                            .when(show_welcome, |this| {
                                this.child(self.render_welcome_desk(palette, cx))
                            })
                            .when(!show_welcome, |this| {
                                this.when(has_older_rows || loading_older, |this| {
                                    this.child(
                                        h_flex().justify_center().pb_4().child(
                                            Button::new("load-older-messages")
                                                .secondary()
                                                .compact()
                                                .label(if loading_older {
                                                    self.tr("chat.loading")
                                                } else {
                                                    self.tr("chat.load_older")
                                                })
                                                .disabled(loading_older)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.load_older_messages(cx);
                                                })),
                                        ),
                                    )
                                })
                                .child(
                                    v_flex()
                                        .id("conversation-card-stream")
                                        .w_full()
                                        .gap_3()
                                        .children(card_elements),
                                )
                            }),
                    ),
            )
            .when(!interaction_panels.is_empty(), |this| {
                this.child(
                    div().flex_shrink_0().px_6().pt_3().child(
                        v_flex()
                            .gap_2()
                            .w_full()
                            .max_w(px(820.))
                            .mx_auto()
                            .children(interaction_panels),
                    ),
                )
            })
            .when_some(goal_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(plan_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(queue_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when_some(background_panel, |this, panel| {
                this.child(
                    div()
                        .flex_shrink_0()
                        .px_6()
                        .pt_3()
                        .child(div().w_full().max_w(px(820.)).mx_auto().child(panel)),
                )
            })
            .when(!status_banners.is_empty(), |this| {
                this.child(
                    div().flex_shrink_0().px_6().pt_3().child(
                        v_flex()
                            .gap_2()
                            .w_full()
                            .max_w(px(820.))
                            .mx_auto()
                            .children(status_banners),
                    ),
                )
            })
            .into_any_element()
    }
}
