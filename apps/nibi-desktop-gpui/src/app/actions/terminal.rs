//! 终端面板动作与视图（W1-09）：
//! 底部多 tab 终端、侧栏终端、PTY 生命周期、resize、焦点键盘输入、粘贴/复制、
//! 滚轮回看、链接点击、DSR 回复、工作区切换/退出清理。

use crate::app::*;
use crate::terminal::{
    TERMINAL_CELL_WIDTH, TERMINAL_LINE_HEIGHT, TerminalCellStyle, TerminalEvent, TerminalKeyInput,
    TerminalRow, TerminalTab, TerminalTheme, encode_terminal_key, extract_http_links,
    format_tab_title, next_terminal_index,
};
use gpui_kit::{InteractiveElement as _, StatefulInteractiveElement as _};

const TERMINAL_PANEL_MIN_HEIGHT: f32 = 120.0;
const TERMINAL_HEADER_HEIGHT: f32 = 32.0;
const TERMINAL_RESIZE_HANDLE_HEIGHT: f32 = 5.0;
const TERMINAL_PADDING: f32 = 8.0;
const TERMINAL_SIDE_WIDTH: f32 = 396.0;
const TERMINAL_SIDE_FOOTER_HEIGHT: f32 = 32.0;
const SIDEBAR_WIDTH_EXPANDED: f32 = 256.0;
const SIDEBAR_WIDTH_COLLAPSED: f32 = 48.0;

fn terminal_error_message(error: &str) -> String {
    if error == "worktree.removing" {
        format!(
            "{}无法在此目录启动终端。",
            super::worktree::worktree_error_label("removing")
        )
    } else {
        format!("无法启动终端：{error}")
    }
}

fn clamp_terminal_panel_height(height: f32, viewport_height: f32) -> f32 {
    let max = (viewport_height - 180.0).max(TERMINAL_PANEL_MIN_HEIGHT);
    height.clamp(TERMINAL_PANEL_MIN_HEIGHT, max)
}

fn char_to_byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn terminal_row_highlights(
    row: &TerminalRow,
    theme: &TerminalTheme,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let links: Vec<(usize, usize)> = extract_http_links(&row.text)
        .into_iter()
        .map(|link| {
            (
                char_to_byte_index(&row.text, link.start),
                char_to_byte_index(&row.text, link.end),
            )
        })
        .collect();
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for span in &row.spans {
        let mut boundaries = vec![span.range.start, span.range.end];
        for (link_start, link_end) in &links {
            for boundary in [*link_start, *link_end] {
                if boundary > span.range.start
                    && boundary < span.range.end
                    && !boundaries.contains(&boundary)
                {
                    boundaries.push(boundary);
                }
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        for pair in boundaries.windows(2) {
            let start = pair[0];
            let end = pair[1];
            if start >= end {
                continue;
            }
            let in_link = links
                .iter()
                .any(|(link_start, link_end)| start >= *link_start && end <= *link_end);
            let mut style = span.style.clone();
            if in_link {
                style.underline = true;
            }
            let highlight = terminal_highlight_style(&style, theme);
            if let Some((last_range, last_style)) = highlights.last_mut()
                && *last_style == highlight
                && last_range.end == start
            {
                last_range.end = end;
                continue;
            }
            highlights.push((start..end, highlight));
        }
    }
    highlights
}

fn terminal_highlight_style(style: &TerminalCellStyle, theme: &TerminalTheme) -> HighlightStyle {
    HighlightStyle {
        color: Some(rgb(style.fg).into()),
        background_color: (style.bg != theme.background).then(|| rgb(style.bg).into()),
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        underline: style.underline.then(|| UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        fade_out: style.dim.then_some(0.65),
        ..Default::default()
    }
}

impl NibiDesktopApp {
    fn terminal_workspace_key(&self) -> String {
        self.workspace.to_string_lossy().into_owned()
    }

    fn terminal_tab(&self, target: TerminalFocusTarget) -> Option<&TerminalTab> {
        match target {
            TerminalFocusTarget::Bottom => {
                let active = self.terminal_active_tab.as_deref();
                active
                    .and_then(|id| self.terminal_tabs.iter().find(|tab| tab.id == id))
                    .or_else(|| self.terminal_tabs.first())
            }
            TerminalFocusTarget::Side => self.terminal_side_tab.as_ref(),
        }
    }

    fn terminal_tab_mut(&mut self, target: TerminalFocusTarget) -> Option<&mut TerminalTab> {
        match target {
            TerminalFocusTarget::Bottom => {
                let active = self.terminal_active_tab.clone();
                if let Some(id) = active
                    && let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == id)
                {
                    return self.terminal_tabs.get_mut(index);
                }
                self.terminal_tabs.first_mut()
            }
            TerminalFocusTarget::Side => self.terminal_side_tab.as_mut(),
        }
    }

    pub(in crate::app) fn spawn_terminal_listener(
        &mut self,
        receiver: Receiver<TerminalEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| app.handle_terminal_event(event, cx));
            }
        })
        .detach();
    }

    fn create_terminal_tab_inner(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let workspace_key = self.terminal_workspace_key();
        let index = next_terminal_index(self.terminal_tabs.iter().map(|tab| tab.index));
        let (cols, rows) = (80, 24);
        match self
            .terminal_service
            .create(cols, rows, Some(workspace_key.as_str()))
        {
            Ok(info) => {
                let id = info.id.clone();
                self.terminal_tabs
                    .push(TerminalTab::new(&info, index, workspace_key, cols, rows));
                self.terminal_active_tab = Some(id.clone());
                self.terminal_error = None;
                self.terminal_scroll_remainder = 0.0;
                cx.notify();
                Some(id)
            }
            Err(error) => {
                crate::logging::warn("terminal", &format!("启动终端失败：{error}"));
                self.terminal_error = Some(terminal_error_message(&error));
                cx.notify();
                None
            }
        }
    }

    pub(in crate::app) fn toggle_terminal_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_panel_open {
            self.terminal_panel_open = false;
            self.terminal_resizing = false;
            cx.notify();
            return;
        }
        self.terminal_panel_open = true;
        self.terminal_error = None;
        if self.terminal_tabs.is_empty() {
            let _ = self.create_terminal_tab_inner(cx);
        } else if self
            .terminal_active_tab
            .as_deref()
            .is_none_or(|id| !self.terminal_tabs.iter().any(|tab| tab.id == id))
        {
            self.terminal_active_tab = self.terminal_tabs.first().map(|tab| tab.id.clone());
        }
        if !self.terminal_tabs.is_empty() {
            self.terminal_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn new_terminal_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_panel_open = true;
        if self.create_terminal_tab_inner(cx).is_some() {
            self.terminal_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn activate_terminal_tab(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_tabs.iter().all(|tab| tab.id != id) {
            return;
        }
        self.terminal_active_tab = Some(id.to_owned());
        self.terminal_scroll_remainder = 0.0;
        self.terminal_focus.focus(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn close_terminal_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if self.terminal_tabs.len() == 1 {
            // 手动关闭最后一个 tab 只收起面板，PTY 保活（与 Node 旧行为一致）。
            self.terminal_panel_open = false;
            self.terminal_resizing = false;
            cx.notify();
            return;
        }
        let tab = self.terminal_tabs.remove(index);
        self.terminal_service.dispose(&tab.id);
        if self.terminal_active_tab.as_deref() == Some(id) {
            let fallback = self
                .terminal_tabs
                .get(index.saturating_sub(1))
                .or_else(|| self.terminal_tabs.first())
                .map(|tab| tab.id.clone());
            self.terminal_active_tab = fallback;
            self.terminal_scroll_remainder = 0.0;
        }
        cx.notify();
    }

    pub(in crate::app) fn close_terminal_panel(&mut self, cx: &mut Context<Self>) {
        self.terminal_panel_open = false;
        self.terminal_resizing = false;
        cx.notify();
    }

    fn create_side_terminal_inner(&mut self, cx: &mut Context<Self>) -> bool {
        if self.terminal_side_tab.is_some() {
            return true;
        }
        let workspace_key = self.terminal_workspace_key();
        let (cols, rows) = (80, 24);
        match self
            .terminal_service
            .create(cols, rows, Some(workspace_key.as_str()))
        {
            Ok(info) => {
                self.terminal_side_tab =
                    Some(TerminalTab::new(&info, 1, workspace_key, cols, rows));
                self.terminal_error = None;
                cx.notify();
                true
            }
            Err(error) => {
                crate::logging::warn("terminal", &format!("启动侧栏终端失败：{error}"));
                self.terminal_error = Some(terminal_error_message(&error));
                cx.notify();
                false
            }
        }
    }

    pub(in crate::app) fn toggle_side_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_side_open {
            self.terminal_side_open = false;
            cx.notify();
            return;
        }
        self.terminal_side_open = true;
        self.terminal_error = None;
        if self.create_side_terminal_inner(cx) {
            self.terminal_side_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn restart_side_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.terminal_side_tab.take() {
            self.terminal_service.dispose(&tab.id);
        }
        self.terminal_error = None;
        if self.create_side_terminal_inner(cx) {
            self.terminal_side_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn close_side_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.terminal_side_tab.take() {
            self.terminal_service.dispose(&tab.id);
        }
        self.terminal_side_open = false;
        self.terminal_error = None;
        self.terminal_side_bounds.set(None);
        cx.notify();
    }

    pub(in crate::app) fn dispose_workspace_terminals(&mut self) {
        for tab in self.terminal_tabs.drain(..) {
            self.terminal_service.dispose(&tab.id);
        }
        if let Some(tab) = self.terminal_side_tab.take() {
            self.terminal_service.dispose(&tab.id);
        }
        self.terminal_active_tab = None;
        self.terminal_panel_open = false;
        self.terminal_resizing = false;
        self.terminal_side_open = false;
        self.terminal_error = None;
        self.terminal_scroll_remainder = 0.0;
        self.terminal_bottom_bounds.set(None);
        self.terminal_side_bounds.set(None);
    }

    fn process_terminal_output(&mut self, id: &str, bytes: &[u8]) {
        let mut responses = Vec::new();
        let mut found = false;
        for tab in self
            .terminal_tabs
            .iter_mut()
            .chain(self.terminal_side_tab.iter_mut())
        {
            if tab.id != id {
                continue;
            }
            found = true;
            let queries = tab.process(bytes);
            if queries > 0 && tab.exited.is_none() {
                let response = tab.dsr_response();
                for _ in 0..queries {
                    responses.push(response.clone());
                }
            }
            break;
        }
        if !found {
            return;
        }
        for response in responses {
            let _ = self.terminal_service.write(id, &response);
        }
    }

    pub(in crate::app) fn handle_terminal_event(
        &mut self,
        event: TerminalEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::Data(id) => {
                let bytes = self.terminal_service.drain_output(&id);
                if bytes.is_empty() {
                    return;
                }
                self.process_terminal_output(&id, &bytes);
                cx.notify();
            }
            TerminalEvent::Exit { id, code } => {
                let bytes = self.terminal_service.drain_output(&id);
                if !bytes.is_empty() {
                    self.process_terminal_output(&id, &bytes);
                }
                if let Some(tab) = self.terminal_side_tab.as_mut()
                    && tab.id == id
                {
                    tab.set_exited(code);
                    cx.notify();
                    return;
                }
                let Some(index) = self.terminal_tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                let was_last = self.terminal_tabs.len() == 1;
                let tab = self.terminal_tabs.remove(index);
                self.terminal_service.dispose(&tab.id);
                if was_last {
                    self.terminal_active_tab = None;
                    self.terminal_panel_open = false;
                    self.terminal_resizing = false;
                } else if self.terminal_active_tab.as_deref() == Some(id.as_str()) {
                    let fallback = self
                        .terminal_tabs
                        .get(index.saturating_sub(1))
                        .or_else(|| self.terminal_tabs.first())
                        .map(|tab| tab.id.clone());
                    self.terminal_active_tab = fallback;
                    self.terminal_scroll_remainder = 0.0;
                }
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn sync_terminal_sizes(&mut self, viewport: Size<Pixels>) {
        let viewport_width = f32::from(viewport.width);
        let viewport_height = f32::from(viewport.height);
        let clamped_panel_height =
            clamp_terminal_panel_height(self.terminal_panel_height, viewport_height);
        if (clamped_panel_height - self.terminal_panel_height).abs() > 0.5 {
            self.terminal_panel_height = clamped_panel_height;
        }
        let sidebar_width = if self.sidebar_collapsed {
            SIDEBAR_WIDTH_COLLAPSED
        } else {
            SIDEBAR_WIDTH_EXPANDED
        };

        if self.terminal_panel_open {
            let content_width = (viewport_width - sidebar_width - TERMINAL_PADDING * 2.0).max(0.0);
            let content_height = (self.terminal_panel_height
                - TERMINAL_RESIZE_HANDLE_HEIGHT
                - TERMINAL_HEADER_HEIGHT
                - TERMINAL_PADDING * 2.0)
                .max(0.0);
            let cols = ((content_width / TERMINAL_CELL_WIDTH).floor() as i64).clamp(10, 400) as u16;
            let rows =
                ((content_height / TERMINAL_LINE_HEIGHT).floor() as i64).clamp(2, 200) as u16;
            let active_index = self
                .terminal_active_tab
                .as_deref()
                .and_then(|id| self.terminal_tabs.iter().position(|tab| tab.id == id))
                .or_else(|| (!self.terminal_tabs.is_empty()).then_some(0));
            let mut resize = None;
            if let Some(index) = active_index {
                let tab = &mut self.terminal_tabs[index];
                if tab.resize(cols, rows) {
                    resize = Some((tab.id.clone(), cols, rows));
                }
            }
            if let Some((id, cols, rows)) = resize {
                let _ = self.terminal_service.resize(&id, cols, rows);
            }
        }

        if self.terminal_side_open {
            let footer_height = if self
                .terminal_side_tab
                .as_ref()
                .is_some_and(|tab| tab.exited.is_some())
            {
                TERMINAL_SIDE_FOOTER_HEIGHT
            } else {
                0.0
            };
            let content_width = (TERMINAL_SIDE_WIDTH - TERMINAL_PADDING * 2.0).max(0.0);
            let content_height =
                (viewport_height - TERMINAL_HEADER_HEIGHT - footer_height - TERMINAL_PADDING * 2.0)
                    .max(0.0);
            let cols = ((content_width / TERMINAL_CELL_WIDTH).floor() as i64).clamp(10, 400) as u16;
            let rows =
                ((content_height / TERMINAL_LINE_HEIGHT).floor() as i64).clamp(2, 200) as u16;
            let mut resize = None;
            if let Some(tab) = self.terminal_side_tab.as_mut()
                && tab.resize(cols, rows)
            {
                resize = Some((tab.id.clone(), cols, rows));
            }
            if let Some((id, cols, rows)) = resize {
                let _ = self.terminal_service.resize(&id, cols, rows);
            }
        }
    }

    pub(in crate::app) fn handle_terminal_resize_drag(
        &mut self,
        event: &MouseMoveEvent,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_resizing {
            return;
        }
        let current_y = f32::from(event.position.y);
        let delta = self.terminal_drag_start_y - current_y;
        let max = (f32::from(viewport.height) - 180.0).max(TERMINAL_PANEL_MIN_HEIGHT);
        let next = (self.terminal_drag_start_height + delta).clamp(TERMINAL_PANEL_MIN_HEIGHT, max);
        if (next - self.terminal_panel_height).abs() > 0.5 {
            self.terminal_panel_height = next;
            cx.notify();
        }
    }

    pub(in crate::app) fn end_terminal_resize_drag(&mut self, cx: &mut Context<Self>) {
        if self.terminal_resizing {
            self.terminal_resizing = false;
            cx.notify();
        }
    }

    pub(in crate::app) fn begin_terminal_resize_drag(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.terminal_resizing = true;
        self.terminal_drag_start_y = f32::from(event.position.y);
        self.terminal_drag_start_height = self.terminal_panel_height;
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::app) fn handle_terminal_key(
        &mut self,
        target: TerminalFocusTarget,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let focused = match target {
            TerminalFocusTarget::Bottom => self.terminal_focus.is_focused(window),
            TerminalFocusTarget::Side => self.terminal_side_focus.is_focused(window),
        };
        if !focused {
            return false;
        }
        let Some(tab_id) = self.terminal_tab(target).map(|tab| tab.id.clone()) else {
            return false;
        };
        let key = event.keystroke.key.clone();
        let modifiers = event.keystroke.modifiers;

        if modifiers.shift
            && !modifiers.platform
            && !modifiers.control
            && key.eq_ignore_ascii_case("pageup")
        {
            let lines = self
                .terminal_tab(target)
                .map(|tab| i32::from(tab.rows))
                .unwrap_or(1);
            if let Some(tab) = self.terminal_tab_mut(target)
                && tab.scroll_by(lines)
            {
                cx.notify();
            }
            return true;
        }
        if modifiers.shift
            && !modifiers.platform
            && !modifiers.control
            && key.eq_ignore_ascii_case("pagedown")
        {
            let lines = self
                .terminal_tab(target)
                .map(|tab| i32::from(tab.rows))
                .unwrap_or(1);
            if let Some(tab) = self.terminal_tab_mut(target)
                && tab.scroll_by(-lines)
            {
                cx.notify();
            }
            return true;
        }

        let copy_shortcut = key.eq_ignore_ascii_case("c")
            && ((cfg!(target_os = "macos")
                && modifiers.platform
                && !modifiers.control
                && !modifiers.alt)
                || (modifiers.control && modifiers.shift && !modifiers.alt));
        if copy_shortcut {
            if let Some(text) = self.terminal_tab(target).map(TerminalTab::visible_contents) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            return true;
        }
        if (modifiers.control || modifiers.platform)
            && !modifiers.alt
            && key.eq_ignore_ascii_case("v")
        {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let bracketed = self
                    .terminal_tab(target)
                    .is_some_and(TerminalTab::bracketed_paste);
                let data = if bracketed {
                    format!("\x1b[200~{text}\x1b[201~")
                } else {
                    text
                };
                if let Err(error) = self.terminal_service.write(&tab_id, &data)
                    && !error.contains("Terminal has exited")
                {
                    self.terminal_error = Some(format!("终端输入失败：{error}"));
                    cx.notify();
                }
            }
            return true;
        }

        let Some((exited, application_cursor)) = self
            .terminal_tab(target)
            .map(|tab| (tab.exited.is_some(), tab.application_cursor()))
        else {
            return false;
        };
        if exited {
            return true;
        }
        let input = TerminalKeyInput {
            key: &key,
            key_char: event.keystroke.key_char.as_deref(),
            ctrl: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            platform: modifiers.platform,
            prefer_character_input: event.prefer_character_input,
            application_cursor,
        };
        let Some(encoded) = encode_terminal_key(&input) else {
            return false;
        };
        if let Err(error) = self.terminal_service.write(&tab_id, &encoded)
            && !error.contains("Terminal has exited")
        {
            self.terminal_error = Some(format!("终端输入失败：{error}"));
            cx.notify();
        }
        true
    }

    pub(in crate::app) fn handle_terminal_scroll(
        &mut self,
        target: TerminalFocusTarget,
        event: &ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        let lines = match event.delta {
            ScrollDelta::Pixels(delta) => {
                let y = f32::from(delta.y);
                if y == 0.0 {
                    return;
                }
                self.terminal_scroll_remainder += y;
                let whole = (self.terminal_scroll_remainder / TERMINAL_LINE_HEIGHT).trunc();
                if whole == 0.0 {
                    return;
                }
                self.terminal_scroll_remainder -= whole * TERMINAL_LINE_HEIGHT;
                whole as i32
            }
            ScrollDelta::Lines(delta) => {
                let y = delta.y;
                if y == 0.0 {
                    return;
                }
                let rounded = y.round() as i32;
                if rounded != 0 {
                    rounded
                } else {
                    y.signum() as i32
                }
            }
        };
        if let Some(tab) = self.terminal_tab_mut(target)
            && tab.scroll_by(lines)
        {
            cx.notify();
        }
    }

    pub(in crate::app) fn handle_terminal_click(
        &mut self,
        target: TerminalFocusTarget,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            TerminalFocusTarget::Bottom => self.terminal_focus.focus(window, cx),
            TerminalFocusTarget::Side => self.terminal_side_focus.focus(window, cx),
        }
        let bounds = match target {
            TerminalFocusTarget::Bottom => self.terminal_bottom_bounds.get(),
            TerminalFocusTarget::Side => self.terminal_side_bounds.get(),
        };
        let Some(bounds) = bounds else {
            cx.notify();
            return;
        };
        let local_x = f32::from(event.position.x - bounds.origin.x);
        let local_y = f32::from(event.position.y - bounds.origin.y);
        if local_x >= 0.0 && local_y >= 0.0 {
            let col = (local_x / TERMINAL_CELL_WIDTH).floor() as u16;
            let row = (local_y / TERMINAL_LINE_HEIGHT).floor() as u16;
            let link = self.terminal_tab(target).and_then(|tab| {
                if row < tab.rows && col < tab.cols {
                    tab.link_at(row, col)
                } else {
                    None
                }
            });
            if let Some(url) = link
                && let Err(error) = crate::account::open_url(&url)
            {
                self.terminal_error = Some(format!("无法打开链接：{error}"));
            }
        }
        cx.notify();
    }

    fn render_terminal_session_view(
        &self,
        tab: &TerminalTab,
        theme: &TerminalTheme,
        focus: &FocusHandle,
        target: TerminalFocusTarget,
        bounds_cell: Rc<Cell<Option<Bounds<Pixels>>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::with_capacity(usize::from(tab.rows));
        for row_index in 0..tab.rows {
            let terminal_row = tab.row(row_index, theme);
            let highlights = terminal_row_highlights(&terminal_row, theme);
            rows.push(
                div()
                    .h(px(TERMINAL_LINE_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(StyledText::new(terminal_row.text).with_highlights(highlights))
                    .into_any_element(),
            );
        }
        let bounds_capture = bounds_cell.clone();
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .font_family(tab.font_family.clone())
            .text_size(px(13.))
            .line_height(px(TERMINAL_LINE_HEIGHT))
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .track_focus(focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.handle_terminal_key(target, event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.handle_terminal_click(target, event, window, cx);
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _window, cx| {
                cx.stop_propagation();
                this.handle_terminal_scroll(target, event, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_capture.set(Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(rows)
            .into_any_element()
    }

    fn render_terminal_error_banner(
        &self,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let error = self.terminal_error.clone()?;
        let palette = self.theme.palette();
        Some(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .bg(rgb(palette.error_bg))
                .border_b_1()
                .border_color(rgb(palette.border))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.))
                        .text_color(rgb(palette.error))
                        .child(error),
                )
                .child(
                    Button::new(format!("{id_prefix}-error-dismiss"))
                        .ghost()
                        .compact()
                        .label("知道了")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.terminal_error = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_terminal_panel(
        &self,
        viewport_height: f32,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let terminal_theme = TerminalTheme::for_theme(self.theme);
        let height = clamp_terminal_panel_height(self.terminal_panel_height, viewport_height);
        let workspace_name = workspace_display_name(&self.workspace);
        let active_tab = self
            .terminal_active_tab
            .as_deref()
            .and_then(|id| self.terminal_tabs.iter().find(|tab| tab.id == id))
            .or_else(|| self.terminal_tabs.first());
        let shell_label = active_tab.map(TerminalTab::shell_label);
        let show_tab_close = self.terminal_tabs.len() > 1;
        let mut tabs: Vec<AnyElement> = Vec::with_capacity(self.terminal_tabs.len());
        for tab in &self.terminal_tabs {
            let active = active_tab.is_some_and(|current| current.id == tab.id);
            let activate_id = tab.id.clone();
            let close_id = tab.id.clone();
            let title = format_tab_title(&workspace_name, tab.index);
            let tab_el = h_flex()
                .id(format!("terminal-tab-{}", tab.id))
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(11.))
                .when(active, |this| {
                    this.bg(rgb(palette.accent)).text_color(rgb(palette.ink))
                })
                .when(!active, |this| this.text_color(rgb(palette.ink_subtle)))
                .hover(|style| style.bg(rgb(palette.accent)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_terminal_tab(&activate_id, window, cx);
                }))
                .child(div().child(title))
                .when(show_tab_close, |this| {
                    this.child(
                        div()
                            .id(format!("terminal-tab-close-{}", tab.id))
                            .px_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(rgb(palette.ink_subtle))
                            .hover(|style| style.text_color(rgb(palette.error)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_terminal_tab(&close_id, cx);
                            }))
                            .child("×"),
                    )
                });
            tabs.push(tab_el.into_any_element());
        }

        let header = h_flex()
            .h(px(TERMINAL_HEADER_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_bold()
                            .text_color(rgb(palette.ink_subtle))
                            .child("终端"),
                    )
                    .when_some(shell_label, |this, label| {
                        this.child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(palette.ink_subtle))
                                .child(label),
                        )
                    }),
            )
            .children(tabs)
            .child(div().flex_1())
            .child(
                Button::new("terminal-new-tab")
                    .ghost()
                    .compact()
                    .label("+")
                    .tooltip("新建终端")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_terminal_tab(window, cx);
                    })),
            )
            .child(
                Button::new("terminal-close-panel")
                    .ghost()
                    .compact()
                    .label("收起")
                    .tooltip("收起终端面板（保持终端运行）")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_terminal_panel(cx);
                    })),
            );

        let content: AnyElement = if let Some(tab) = active_tab {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(TERMINAL_PADDING))
                .bg(rgb(terminal_theme.background))
                .child(self.render_terminal_session_view(
                    tab,
                    &terminal_theme,
                    &self.terminal_focus,
                    TerminalFocusTarget::Bottom,
                    self.terminal_bottom_bounds.clone(),
                    cx,
                ))
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(rgb(terminal_theme.background))
                .text_color(rgb(terminal_theme.foreground))
                .child(div().text_size(px(12.)).child("没有正在运行的终端。"))
                .child(
                    Button::new("terminal-empty-new-tab")
                        .secondary()
                        .compact()
                        .label("新建终端")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.new_terminal_tab(window, cx);
                        })),
                )
                .into_any_element()
        };

        let error_banner = self.render_terminal_error_banner("terminal-panel", cx);

        v_flex()
            .relative()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .border_t_1()
            .border_color(if focused {
                rgb(palette.brand)
            } else {
                rgb(palette.border)
            })
            .bg(rgb(terminal_theme.background))
            .child(
                div()
                    .id("terminal-resize-handle")
                    .flex_shrink_0()
                    .h(px(TERMINAL_RESIZE_HANDLE_HEIGHT))
                    .w_full()
                    .cursor_pointer()
                    .bg(rgb(palette.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.begin_terminal_resize_drag(event, cx);
                        }),
                    ),
            )
            .child(header)
            .when_some(error_banner, |this, banner| this.child(banner))
            .child(content)
            .into_any_element()
    }

    pub(in crate::app) fn render_side_terminal(
        &self,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette();
        let terminal_theme = TerminalTheme::for_theme(self.theme);
        let exited = self.terminal_side_tab.as_ref().and_then(|tab| tab.exited);
        let shell_label = self
            .terminal_side_tab
            .as_ref()
            .map(TerminalTab::shell_label);
        let header = h_flex()
            .h(px(TERMINAL_HEADER_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .px_2()
            .border_b_1()
            .border_color(rgb(palette.border))
            .bg(rgb(palette.card))
            .child(
                div()
                    .text_size(px(11.))
                    .font_bold()
                    .text_color(rgb(palette.ink_subtle))
                    .child("终端"),
            )
            .when_some(shell_label, |this, label| {
                this.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(label),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("side-terminal-restart")
                    .ghost()
                    .compact()
                    .label("新会话")
                    .tooltip("重新启动侧栏终端")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.restart_side_terminal(window, cx);
                    })),
            )
            .child(
                Button::new("side-terminal-close")
                    .ghost()
                    .compact()
                    .label("关闭")
                    .tooltip("关闭侧栏终端")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_side_terminal(cx);
                    })),
            );

        let content: AnyElement = if let Some(tab) = self.terminal_side_tab.as_ref() {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(TERMINAL_PADDING))
                .bg(rgb(terminal_theme.background))
                .child(self.render_terminal_session_view(
                    tab,
                    &terminal_theme,
                    &self.terminal_side_focus,
                    TerminalFocusTarget::Side,
                    self.terminal_side_bounds.clone(),
                    cx,
                ))
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(rgb(terminal_theme.background))
                .text_color(rgb(terminal_theme.foreground))
                .child(div().text_size(px(12.)).child("侧栏终端尚未启动。"))
                .child(
                    Button::new("side-terminal-retry")
                        .secondary()
                        .compact()
                        .label("重试")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.restart_side_terminal(window, cx);
                        })),
                )
                .into_any_element()
        };

        let error_banner = self.render_terminal_error_banner("side-terminal", cx);

        let footer: Option<AnyElement> = exited.map(|code| {
            h_flex()
                .h(px(TERMINAL_SIDE_FOOTER_HEIGHT))
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .px_2()
                .border_t_1()
                .border_color(rgb(palette.border))
                .bg(rgb(palette.card))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.))
                        .text_color(rgb(palette.ink_subtle))
                        .child(format!("终端进程已退出（退出码 {code}）。")),
                )
                .child(
                    Button::new("side-terminal-restart-exited")
                        .secondary()
                        .compact()
                        .label("重新启动")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.restart_side_terminal(window, cx);
                        })),
                )
                .into_any_element()
        });

        v_flex()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(TERMINAL_SIDE_WIDTH))
            .border_l_1()
            .border_color(if focused {
                rgb(palette.brand)
            } else {
                rgb(palette.border)
            })
            .bg(rgb(palette.card))
            .child(header)
            .when_some(error_banner, |this, banner| this.child(banner))
            .child(content)
            .when_some(footer, |this, footer| this.child(footer))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::terminal_row_highlights;
    use crate::terminal::{TerminalCellStyle, TerminalRow, TerminalSpan, TerminalTheme};
    use crate::theme::ThemeKind;

    #[test]
    fn terminal_row_highlights_underline_http_links_only() {
        let theme = TerminalTheme::for_theme(ThemeKind::Light);
        let style = TerminalCellStyle {
            fg: theme.foreground,
            bg: theme.background,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
        };
        let text = "see https://example.com/x.".to_owned();
        let row = TerminalRow {
            text: text.clone(),
            spans: vec![TerminalSpan {
                range: 0..text.len(),
                style,
            }],
            col_to_char: Vec::new(),
        };
        let highlights = terminal_row_highlights(&row, &theme);
        let url_start = text.find("https://").expect("url");
        let url_end = url_start + "https://example.com/x".len();
        let mut cursor = 0;
        for (range, highlight) in &highlights {
            assert_eq!(range.start, cursor);
            cursor = range.end;
            let in_link = range.start >= url_start && range.end <= url_end;
            assert_eq!(highlight.underline.is_some(), in_link);
        }
        assert_eq!(cursor, text.len());
        assert!(
            highlights
                .iter()
                .any(|(range, highlight)| range.start == url_start
                    && range.end == url_end
                    && highlight.underline.is_some())
        );
    }
}
