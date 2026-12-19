use gpui_kit::component::StyledExt as _;
use gpui_kit::component::{
    Icon, IconName,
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

use crate::model::DEMO_TASKS;
use crate::theme;

pub struct NibiDesktopApp {
    selected_task: usize,
    sidebar_collapsed: bool,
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
        let conversation = cx.new(|cx| TextViewState::markdown(DEMO_TASKS[0].markdown, cx));
        let subscription = cx.subscribe_in(&composer, window, |this, _, event, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.send_message(window, cx);
            }
        });

        Self {
            selected_task: 0,
            sidebar_collapsed: false,
            composer,
            conversation,
            scroll_handle: ScrollHandle::new(),
            _subscriptions: vec![subscription],
        }
    }

    fn select_task(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(task) = DEMO_TASKS.get(index) else {
            return;
        };
        self.selected_task = index;
        self.conversation
            .update(cx, |state, cx| state.set_text(task.markdown, cx));
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        let addition = format!(
            "\n\n---\n\n**你**\n\n{text}\n\n**NIBI**\n\n原生壳演示已收到这条消息。下一步将接入 Rust 内核的 V4 协议。\n"
        );
        self.conversation
            .update(cx, |state, cx| state.push_str(&addition, cx));
        self.composer
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.scroll_handle.scroll_to_bottom();
        cx.notify();
    }
}

impl Render for NibiDesktopApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar_collapsed = self.sidebar_collapsed;
        let selected_task = self.selected_task;
        let current_task = DEMO_TASKS.get(selected_task).unwrap_or(&DEMO_TASKS[0]);

        let mut task_items = Vec::with_capacity(DEMO_TASKS.len());
        for (index, task) in DEMO_TASKS.iter().enumerate() {
            task_items.push(
                SidebarMenuItem::new(task.title)
                    .icon(IconName::Inbox)
                    .active(index == selected_task)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_task(index, cx);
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
                        }),
                ),
            )
            .child(SidebarGroup::new("演示任务").child(SidebarMenu::new().children(task_items)))
            .footer(
                SidebarFooter::new().child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(IconName::CircleUser))
                        .when(!sidebar_collapsed, |this| {
                            this.child(
                                v_flex()
                                    .child(div().text_size(px(12.)).child("本地工作区"))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child("Rust 内核 · GPUI 壳"),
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
                                            .child(current_task.title),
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
                                    .child(div().size_2().rounded(px(999.)).bg(rgb(theme::SUCCESS)))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme::INK_SUBTLE))
                                            .child(format!("{} · GPUI 原生壳", current_task.meta)),
                                    ),
                            ),
                    )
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
                                                        .child("Enter 发送 · Shift+Enter 换行"),
                                                )
                                                .child(
                                                    Button::new("send")
                                                        .primary()
                                                        .bg(rgb(theme::PRIMARY))
                                                        .text_color(rgb(theme::PRIMARY_FOREGROUND))
                                                        .label("发送")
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
