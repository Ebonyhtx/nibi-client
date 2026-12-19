use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::StyledExt as _;
use gpui_kit::component::{
    Disableable as _, Icon, IconName,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    sidebar::{
        Sidebar, SidebarCollapsible, SidebarFooter, SidebarGroup, SidebarHeader, SidebarMenu,
        SidebarMenuItem, SidebarToggleButton,
    },
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::kernel::{KernelClient, KernelEvent, default_workspace};
use crate::model::{ConversationState, SessionSummary};
use crate::theme;

#[derive(Debug, Clone)]
enum KernelStatus {
    Starting,
    Ready,
    Error(String),
}

pub struct NibiDesktopApp {
    workspace: PathBuf,
    kernel: Option<Arc<KernelClient>>,
    kernel_status: KernelStatus,
    sessions: Vec<SessionSummary>,
    selected_session: Option<String>,
    conversation_state: ConversationState,
    sidebar_collapsed: bool,
    draft_mode: bool,
    sending: bool,
    status_notice: Option<String>,
    composer: Entity<TextareaState>,
    conversation: Entity<TextViewState>,
    scroll_handle: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl NibiDesktopApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("描述你想完成的任务…")
                .auto_grow(1, 5)
                .submit_on_enter(true)
        });
        let conversation = cx.new(|cx| TextViewState::markdown("正在连接 Rust 内核…", cx));
        let subscription = cx.subscribe_in(&composer, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.send_message(window, cx);
            }
        });

        let mut app = Self {
            workspace: default_workspace(),
            kernel: None,
            kernel_status: KernelStatus::Starting,
            sessions: Vec::new(),
            selected_session: None,
            conversation_state: ConversationState::default(),
            sidebar_collapsed: false,
            draft_mode: false,
            sending: false,
            status_notice: None,
            composer,
            conversation,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![subscription],
        };
        app.start_kernel(cx);
        app
    }

    fn start_kernel(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        match KernelClient::spawn(&workspace) {
            Ok(client) => {
                self.kernel = Some(client.clone());
                let events = client.events();
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        let Some(entity) = this.upgrade() else {
                            break;
                        };
                        let keep_running =
                            entity.update(cx, |app, cx| app.handle_kernel_event(event, cx));
                        if !keep_running {
                            break;
                        }
                    }
                })
                .detach();

                let list_workspace = workspace.clone();
                cx.spawn(async move |this, cx| {
                    let client = client;
                    let workspace = list_workspace;
                    let result = cx
                        .background_executor()
                        .spawn(async move { client.list_sessions(&workspace) })
                        .await;
                    if let Some(entity) = this.upgrade() {
                        entity.update(cx, |app, cx| app.handle_sessions_loaded(result, cx));
                    }
                })
                .detach();
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                let markdown = format!(
                    "# 无法启动 Rust 内核\n\n{error}\n\n请先构建内核二进制（`cargo build -p nibi-rs --release`），或设置 `NIBI_KERNEL_BIN` 与 `NIBI_WORKSPACE`。\n\n当前工作区：`{}`",
                    workspace.display()
                );
                self.set_markdown(&markdown, cx);
            }
        }
    }

    fn handle_sessions_loaded(
        &mut self,
        result: Result<Vec<SessionSummary>, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(sessions) => {
                self.kernel_status = KernelStatus::Ready;
                self.sessions = sessions;
                if let Some(first) = self.sessions.first() {
                    let session_id = first.id.clone();
                    self.activate_session(session_id, cx);
                } else {
                    self.start_new_session(cx);
                }
            }
            Err(error) => {
                self.kernel_status = KernelStatus::Error(error.clone());
                self.set_markdown(&format!("无法读取会话列表：{error}"), cx);
                cx.notify();
            }
        }
    }

    fn activate_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        self.draft_mode = false;
        self.selected_session = Some(session_id.clone());
        self.conversation_state.reset_for(&session_id);
        self.status_notice = None;
        self.set_markdown("正在加载会话…", cx);
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let workspace = workspace;
            let session_for_call = session_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { client.subscribe_conversation(&workspace, &session_for_call) })
                .await;
            if let Err(error) = result
                && let Some(entity) = this.upgrade()
            {
                entity.update(cx, |app, cx| {
                    if app.selected_session.as_deref() == Some(session_id.as_str()) {
                        app.status_notice = Some(format!("订阅会话失败：{error}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn handle_kernel_event(&mut self, event: KernelEvent, cx: &mut Context<Self>) -> bool {
        match event {
            KernelEvent::StorageState { phase, error_code } => {
                if phase == "failed" {
                    let detail = error_code.unwrap_or_else(|| "unknown".to_owned());
                    self.kernel_status = KernelStatus::Error(format!("存储启动失败：{detail}"));
                    self.status_notice = Some(format!("内核存储启动失败：{detail}"));
                    cx.notify();
                }
            }
            KernelEvent::Frame { topic, payload } => {
                let Some(session_id) = topic.strip_prefix("conversation/") else {
                    return true;
                };
                if self.selected_session.as_deref() != Some(session_id) {
                    return true;
                }
                match payload["kind"].as_str().unwrap_or_default() {
                    "snapshot" => {
                        if let Some(snapshot) = payload.get("snapshot") {
                            self.conversation_state.apply_snapshot(snapshot);
                            self.sync_selected_title();
                            self.refresh_markdown(cx);
                            self.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        }
                    }
                    "deltas" => {
                        if let Some(deltas) = payload.get("deltas")
                            && self.conversation_state.apply_deltas(deltas)
                        {
                            self.sync_selected_title();
                            self.refresh_markdown(cx);
                            self.scroll_handle.scroll_to_bottom();
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }
            KernelEvent::Exited(reason) => {
                self.kernel_status = KernelStatus::Error(reason.clone());
                self.status_notice = Some(reason);
                cx.notify();
            }
        }
        true
    }

    fn select_session(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        let session_id = session.id.clone();
        if self.selected_session.as_deref() == Some(session_id.as_str()) && !self.draft_mode {
            return;
        }
        self.activate_session(session_id, cx);
    }

    fn start_new_session(&mut self, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        self.draft_mode = true;
        self.selected_session = None;
        self.conversation_state = ConversationState::default();
        self.status_notice = None;
        let markdown = format!(
            "### 新任务\n\n在下方输入第一条任务，发送后会创建会话。\n\n工作区：`{}`",
            self.workspace.display()
        );
        self.set_markdown(&markdown, cx);
        cx.notify();
    }

    fn sync_selected_title(&mut self) {
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let title = self.conversation_state.title.trim();
        if title.is_empty() {
            return;
        }
        if let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
            && session.title != title
        {
            session.title = title.to_owned();
        }
    }

    fn set_markdown(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.conversation
            .update(cx, |state, cx| state.set_text(markdown, cx));
    }

    fn refresh_markdown(&mut self, cx: &mut Context<Self>) {
        let markdown = self.conversation_state.markdown();
        self.set_markdown(&markdown, cx);
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        let target_session = self.selected_session.clone();
        if target_session.is_none() && !self.draft_mode {
            self.status_notice = Some("请先选择一个会话，或新建任务。".to_owned());
            cx.notify();
            return;
        }
        let Some(client) = self.kernel.clone() else {
            self.status_notice = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        if !matches!(self.kernel_status, KernelStatus::Ready) {
            self.status_notice = Some("Rust 内核尚未就绪。".to_owned());
            cx.notify();
            return;
        }

        self.sending = true;
        self.status_notice = None;
        let text_for_clear = text.clone();
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text;
            let workspace_for_call = workspace;
            let result = cx
                .background_executor()
                .spawn(async move {
                    match target_session {
                        Some(session_id) => {
                            client.send_text(&session_id, &text_for_call).map(|_| None)
                        }
                        None => client
                            .create_session(&workspace_for_call, &text_for_call)
                            .map(Some),
                    }
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    app.sending = false;
                    match result {
                        Ok(created_session) => {
                            let current = app.composer.read(cx).value().trim().to_string();
                            if current == text_for_clear {
                                app.composer
                                    .update(cx, |state, cx| state.set_value("", window, cx));
                            }
                            app.status_notice = None;
                            if let Some(session_id) = created_session {
                                let title = session_title_from_input(&text_for_clear);
                                if !app.sessions.iter().any(|session| session.id == session_id) {
                                    app.sessions.insert(
                                        0,
                                        SessionSummary {
                                            id: session_id.clone(),
                                            title,
                                        },
                                    );
                                }
                                app.activate_session(session_id, cx);
                            }
                        }
                        Err(error) => {
                            app.status_notice = Some(format!("发送失败：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }
}

fn session_title_from_input(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.is_empty() {
        return "新任务".to_owned();
    }
    let mut chars = line.chars();
    let title: String = chars.by_ref().take(32).collect();
    if chars.next().is_some() {
        format!("{title}…")
    } else {
        title
    }
}

impl Render for NibiDesktopApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_collapsed = self.sidebar_collapsed;
        let draft_mode = self.draft_mode;
        let selected_title = if draft_mode {
            "新任务".to_owned()
        } else {
            self.selected_session
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
                .map(|session| session.title.clone())
                .unwrap_or_else(|| "未选择会话".to_owned())
        };
        let status_notice = self.status_notice.clone();
        let sending = self.sending;
        let can_send = matches!(self.kernel_status, KernelStatus::Ready)
            && (self.selected_session.is_some() || draft_mode)
            && !sending;

        let (dot_color, status_text) = match &self.kernel_status {
            KernelStatus::Starting => (theme::BRAND, "正在连接 Rust 内核…".to_owned()),
            KernelStatus::Error(reason) => (theme::ERROR, format!("内核未连接：{reason}")),
            KernelStatus::Ready => {
                if draft_mode {
                    (theme::BRAND, "新任务 · 草稿".to_owned())
                } else if self.selected_session.is_some() {
                    let color = if self.conversation_state.phase == "running" {
                        theme::BRAND
                    } else {
                        theme::SUCCESS
                    };
                    (
                        color,
                        format!("{} · GPUI 原生壳", self.conversation_state.phase_label()),
                    )
                } else {
                    (theme::SUCCESS, "GPUI 原生壳 · 无会话".to_owned())
                }
            }
        };
        let kernel_footer = match &self.kernel_status {
            KernelStatus::Starting => "Rust 内核 · 连接中",
            KernelStatus::Ready => "Rust 内核 · 已连接",
            KernelStatus::Error(_) => "Rust 内核 · 未连接",
        };
        let workspace_name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("本地工作区")
            .to_owned();

        let mut session_items = Vec::with_capacity(self.sessions.len());
        for (index, session) in self.sessions.iter().enumerate() {
            let active = self.selected_session.as_deref() == Some(session.id.as_str());
            let title = session.title.clone();
            session_items.push(
                SidebarMenuItem::new(title)
                    .icon(IconName::Inbox)
                    .active(active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_session(index, cx);
                    })),
            );
        }

        let sidebar = Sidebar::new("nibi-sidebar")
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(sidebar_collapsed)
            .w(px(256.))
            .bg(rgb(theme::SIDEBAR))
            .header(
                SidebarHeader::new().child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size_7()
                                .flex_shrink_0()
                                .rounded(px(7.))
                                .bg(rgb(theme::BRAND))
                                .text_color(rgb(theme::PRIMARY_FOREGROUND))
                                .child(Icon::new(IconName::GalleryVerticalEnd)),
                        )
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                v_flex()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(div().font_bold().child("NIBI"))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child("原生桌面壳"),
                                    ),
                            )
                            .child(
                                Button::new("new-session")
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .tooltip("新建任务")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_session(cx);
                                    })),
                            )
                        }),
                ),
            )
            .child(
                SidebarGroup::new(format!("会话 · {}", self.sessions.len()))
                    .child(SidebarMenu::new().children(session_items)),
            )
            .footer(
                SidebarFooter::new().child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(IconName::CircleUser))
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                v_flex()
                                    .child(div().text_size(px(12.)).child(workspace_name))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child(kernel_footer),
                                    ),
                            )
                        }),
                ),
            );

        h_flex()
            .size_full()
            .bg(rgb(theme::PAPER))
            .text_color(rgb(theme::INK))
            .child(sidebar)
            .child(
                v_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .h(px(56.))
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .px_5()
                            .border_b_1()
                            .border_color(rgb(theme::BORDER))
                            .child(
                                SidebarToggleButton::new()
                                    .collapsed(sidebar_collapsed)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sidebar_collapsed = !this.sidebar_collapsed;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .min_w_0()
                                    .child(div().font_bold().child("NIBI-Client"))
                                    .child(div().text_color(rgb(theme::INK_SUBTLE)).child("/"))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child(selected_title),
                                    ),
                            )
                            .child(div().flex_1())
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(999.))
                                    .bg(rgb(theme::ACCENT))
                                    .border_1()
                                    .border_color(rgb(theme::BORDER))
                                    .child(div().size_2().rounded(px(999.)).bg(rgb(dot_color)))
                                    .child(
                                        div()
                                            .max_w(px(420.))
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child(status_text),
                                    ),
                            ),
                    )
                    .when_some(status_notice, |this, notice| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .px_5()
                                .py_2()
                                .bg(rgb(theme::ERROR_BG))
                                .border_b_1()
                                .border_color(rgb(theme::BORDER))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::ERROR))
                                        .child(notice),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("conversation-scroll")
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
                                    .py_8()
                                    .child(
                                        TextView::new(&self.conversation)
                                            .selectable(true)
                                            .stream_fade(true),
                                    ),
                            ),
                    )
                    .child(
                        div().flex_shrink_0().px_6().pb_5().pt_3().child(
                            div()
                                .w_full()
                                .max_w(px(820.))
                                .mx_auto()
                                .rounded(px(14.))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .bg(rgb(theme::CARD))
                                .p_3()
                                .child(
                                    v_flex()
                                        .gap_2()
                                        .child(
                                            Textarea::new(&self.composer)
                                                .appearance(false)
                                                .bordered(false)
                                                .h(px(64.)),
                                        )
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(rgb(theme::INK_SUBTLE))
                                                        .child(if sending {
                                                            "正在发送…"
                                                        } else {
                                                            "Enter 发送 · Shift+Enter 换行"
                                                        }),
                                                )
                                                .child(
                                                    Button::new("send")
                                                        .primary()
                                                        .bg(rgb(theme::PRIMARY))
                                                        .text_color(rgb(theme::PRIMARY_FOREGROUND))
                                                        .disabled(!can_send)
                                                        .label(if sending {
                                                            "发送中…"
                                                        } else {
                                                            "发送"
                                                        })
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.send_message(window, cx);
                                                            },
                                                        )),
                                                ),
                                        ),
                                ),
                        ),
                    ),
            )
    }
}
