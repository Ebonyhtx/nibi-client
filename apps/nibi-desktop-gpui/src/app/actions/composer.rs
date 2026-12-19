//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

impl NibiDesktopApp {
    pub(in crate::app) fn apply_slash_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = format!("/{name} ");
        self.composer
            .update(cx, |state, cx| state.set_value(text, window, cx));
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn dispatch_visible_slash_command(
        &mut self,
        text: String,
        action: VisibleSlashCommand,
        held_queue_disposition: Option<String>,
        expected_held_queue_ids: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_session = self.selected_session.clone();
        match &action {
            VisibleSlashCommand::EmptyGoal => {
                self.status_notice = Some("请在 /goal 后填写目标文本。".to_owned());
                cx.notify();
                return;
            }
            VisibleSlashCommand::UnsupportedGoal { action } => {
                self.status_notice = Some(format!(
                    "暂不支持 /goal {action}；可使用目标暂停/恢复按钮。"
                ));
                cx.notify();
                return;
            }
            VisibleSlashCommand::Compact | VisibleSlashCommand::ResumeGoal
                if target_session.is_none() =>
            {
                self.status_notice =
                    Some("请先打开发送过消息的会话，再执行该斜杠命令。".to_owned());
                cx.notify();
                return;
            }
            VisibleSlashCommand::SelectionSide { .. } if target_session.is_none() => {
                self.status_notice = Some("请先打开一个已有会话，再创建辅助对话。".to_owned());
                cx.notify();
                return;
            }
            _ => {}
        }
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
        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let workspace = self.workspace.clone();
        let failure_prefix = match &action {
            VisibleSlashCommand::Compact => "压缩上下文",
            VisibleSlashCommand::SelectionSide { .. } => "创建辅助对话",
            VisibleSlashCommand::ResumeGoal => "恢复目标",
            _ => "发送目标",
        };
        let additional_dirs_for_call: Vec<String> = if target_session.is_none() {
            self.additional_directories
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        let text_for_clear = text;
        self.sending = true;
        self.status_notice = None;
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text_for_clear.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match action {
                        VisibleSlashCommand::Compact => {
                            let session_id = target_session
                                .ok_or_else(|| "缺少会话，无法压缩上下文。".to_owned())?;
                            client.compact_session(&session_id)?;
                            Ok::<_, String>(None)
                        }
                        VisibleSlashCommand::SelectionSide { text } => {
                            let session_id =
                                target_session.ok_or_else(|| "缺少父会话。".to_owned())?;
                            let prompt = text.trim();
                            let child = client.create_selection_side_session(
                                &session_id,
                                (!prompt.is_empty()).then_some(prompt),
                            )?;
                            Ok(Some(child))
                        }
                        VisibleSlashCommand::ResumeGoal => {
                            let session_id =
                                target_session.ok_or_else(|| "缺少会话。".to_owned())?;
                            client.resume_goal(&session_id, base_revision)?;
                            Ok(None)
                        }
                        VisibleSlashCommand::SendGoal {
                            objective,
                            display_text,
                        } => {
                            if let Some(session_id) = target_session {
                                client.send_goal_command(
                                    &session_id,
                                    &objective,
                                    &display_text,
                                    held_queue_disposition.as_deref(),
                                    expected_held_queue_ids.as_deref(),
                                )?;
                                Ok(None)
                            } else {
                                let session_id = client
                                    .create_empty_session(&workspace, &additional_dirs_for_call)?;
                                if let Err(error) = client.send_goal_command(
                                    &session_id,
                                    &objective,
                                    &display_text,
                                    held_queue_disposition.as_deref(),
                                    expected_held_queue_ids.as_deref(),
                                ) {
                                    let _ = client.delete_session(&session_id);
                                    return Err(error);
                                }
                                Ok(Some(session_id))
                            }
                        }
                        VisibleSlashCommand::EmptyGoal
                        | VisibleSlashCommand::UnsupportedGoal { .. } => Ok(None),
                    }
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity
                    .update_in(cx, |app, window, cx| {
                        if app.kernel_generation != generation {
                            return;
                        }
                        app.sending = false;
                        match result {
                            Ok(created_session) => {
                                let current = app.composer.read(cx).value().trim().to_string();
                                if current == text_for_call {
                                    app.composer.update(cx, |state, cx| {
                                        state.set_value("", window, cx);
                                    });
                                }
                                app.status_notice = None;
                                app.held_queue_confirm = None;
                                if let Some(session_id) = created_session {
                                    app.activate_session(session_id, cx);
                                }
                            }
                            Err(error) => {
                                app.status_notice = Some(format!("{failure_prefix}失败：{error}"));
                            }
                        }
                        cx.notify();
                    })
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn attach_files(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要附加的文件".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    let mut changed = false;
                    for path in paths {
                        let attachment = PendingAttachment::from_path(path);
                        if !app
                            .attachments
                            .iter()
                            .any(|existing| existing.path == attachment.path)
                        {
                            app.attachments.push(attachment);
                            changed = true;
                        }
                    }
                    if changed {
                        app.status_notice = None;
                        cx.notify();
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    app.status_notice = Some(format!("打开文件选择器失败：{error}"));
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    pub(in crate::app) fn paste_clipboard_attachments(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            self.status_notice = Some("无法读取剪贴板。".to_owned());
            cx.notify();
            return;
        };
        let mut added = 0usize;
        let mut failed = 0usize;
        for (index, entry) in item.entries().iter().enumerate() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let extension = match image.format {
                        gpui_kit::ImageFormat::Png | gpui_kit::ImageFormat::Pnm => "png",
                        gpui_kit::ImageFormat::Jpeg => "jpg",
                        gpui_kit::ImageFormat::Webp => "webp",
                        gpui_kit::ImageFormat::Gif => "gif",
                        gpui_kit::ImageFormat::Svg => "svg",
                        gpui_kit::ImageFormat::Bmp => "bmp",
                        gpui_kit::ImageFormat::Tiff => "tiff",
                        gpui_kit::ImageFormat::Ico => "ico",
                    };
                    let dir = std::env::temp_dir().join("nibi-gpui-clipboard");
                    if std::fs::create_dir_all(&dir).is_err() {
                        failed += 1;
                        continue;
                    }
                    let path = dir.join(format!("pasted-{}-{index}.{extension}", now_millis()));
                    if std::fs::write(&path, &image.bytes).is_err() {
                        failed += 1;
                        continue;
                    }
                    self.push_pending_attachment(path);
                    added += 1;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in &paths.0 {
                        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                        if path.is_file() {
                            self.push_pending_attachment(path);
                            added += 1;
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if added > 0 {
            self.status_notice = None;
        } else if failed > 0 {
            self.status_notice = Some("粘贴剪贴板图片失败。".to_owned());
        } else {
            self.status_notice = Some("剪贴板里没有可粘贴的图片或文件。".to_owned());
        }
        cx.notify();
    }

    pub(in crate::app) fn push_pending_attachment(&mut self, path: PathBuf) {
        let attachment = PendingAttachment::from_path(path);
        if !self
            .attachments
            .iter()
            .any(|existing| existing.path == attachment.path)
        {
            self.attachments.push(attachment);
        }
    }

    pub(in crate::app) fn attach_directories(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择附加工作目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| match result {
                Ok(Ok(Some(paths))) => {
                    let mut changed = false;
                    let mut skipped = false;
                    for path in paths {
                        let path = std::fs::canonicalize(&path).unwrap_or(path);
                        if path.starts_with(&app.workspace) {
                            skipped = true;
                            continue;
                        }
                        if app.additional_directories.contains(&path) {
                            continue;
                        }
                        if app.additional_directories.len() >= 256 {
                            app.status_notice = Some("附加目录最多 256 个。".to_owned());
                            break;
                        }
                        app.additional_directories.push(path);
                        changed = true;
                    }
                    if changed {
                        app.status_notice = None;
                    } else if skipped {
                        app.status_notice =
                            Some("已忽略工作区内的目录（无需重复添加）。".to_owned());
                    }
                    cx.notify();
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    app.status_notice = Some(format!("打开目录选择器失败：{error}"));
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    pub(in crate::app) fn clear_pending_quotes(&mut self) {
        self.pending_quotes.clear();
        self.quote_comment_index = None;
    }

    pub(in crate::app) fn sync_quote_comment(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.quote_comment_index else {
            return;
        };
        let Some(quote) = self.pending_quotes.get_mut(index) else {
            return;
        };
        let comment = self.quote_comment_input.read(cx).value().trim().to_owned();
        quote.comment = truncate_chars(&comment, 2000);
    }

    pub(in crate::app) fn quote_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = truncate_chars(self.conversation.read(cx).selected_text().trim(), 8000);
        if selected.is_empty() {
            self.status_notice = Some("请先在会话中选中要引用的文字。".to_owned());
            cx.notify();
            return;
        }
        self.sync_quote_comment(cx);
        self.pending_quotes.push(PendingQuote {
            text: selected,
            comment: String::new(),
        });
        self.quote_comment_index = Some(self.pending_quotes.len() - 1);
        self.quote_comment_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.conversation
            .update(cx, |view, cx| view.clear_selection(cx));
        self.status_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn select_quote_comment(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if index >= self.pending_quotes.len() {
            return;
        }
        self.sync_quote_comment(cx);
        self.quote_comment_index = Some(index);
        let comment = self.pending_quotes[index].comment.clone();
        self.quote_comment_input
            .update(cx, |state, cx| state.set_value(comment, window, cx));
        cx.notify();
    }

    pub(in crate::app) fn remove_pending_quote(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.pending_quotes.len() {
            return;
        }
        self.sync_quote_comment(cx);
        self.pending_quotes.remove(index);
        match self.quote_comment_index {
            Some(current) if current == index => {
                self.quote_comment_index = None;
            }
            Some(current) if current > index => {
                self.quote_comment_index = Some(current - 1);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(in crate::app) fn maybe_load_mention_catalog(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if mentions::find_mention_trigger(&text).is_none() {
            return;
        }
        let key = mention_catalog_key(
            &self.workspace,
            if self.draft_mode {
                None
            } else {
                self.selected_session.as_deref()
            },
            self.kernel_generation,
        );
        if self.mention_catalog_key.as_deref() == Some(key.as_str())
            || self.mention_catalog_loading.as_deref() == Some(key.as_str())
        {
            return;
        }
        let Some(client) = self.kernel.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        self.mention_catalog_loading = Some(key.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let plugins = match session_id.as_deref() {
                        Some(id) => client
                            .plugin_reference_catalog(&workspace, Some(id))
                            .or_else(|_| client.plugin_reference_catalog(&workspace, None)),
                        None => client.plugin_reference_catalog(&workspace, None),
                    };
                    let files = crate::files::list_workspace_files(&workspace, 1500);
                    (plugins, files)
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.mention_catalog_loading.as_deref() == Some(key.as_str()) {
                        app.mention_catalog_loading = None;
                    }
                    app.mention_catalog_key = Some(key);
                    let (plugins, files) = result;
                    app.mention_files = files;
                    match plugins {
                        Ok(value) => {
                            app.mention_plugin_catalog = parse_plugins(&value);
                            app.mention_catalog_error = None;
                        }
                        Err(error) => {
                            app.mention_plugin_catalog.clear();
                            app.mention_catalog_error = Some(format!("读取引用目录失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn apply_mention(
        &mut self,
        canonical: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().to_string();
        let Some(trigger) = mentions::find_mention_trigger(&text) else {
            return;
        };
        let (next, cursor) = mentions::apply_mention(&text, &trigger, &canonical);
        self.composer.update(cx, |state, cx| {
            state.set_value(next, window, cx);
            state.set_selected_range(cursor..cursor, cx);
        });
        let handle = self.composer.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.status_notice = None;
        cx.notify();
    }

    pub(in crate::app) fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        let edit_target = self.editing_query.clone();
        let queue_edit_id = self.editing_queue_item.clone();
        let is_queue_edit = queue_edit_id.is_some();
        let has_original_edit_attachments = edit_target
            .as_ref()
            .is_some_and(|target| !target.attachments.is_empty());
        if (text.is_empty()
            && self.attachments.is_empty()
            && !has_original_edit_attachments
            && !is_queue_edit
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none())
            || self.sending
        {
            return;
        }
        if self.held_queue_confirm.is_some() {
            return;
        }
        if self.selected_session.is_some()
            && !self.draft_mode
            && edit_target.is_none()
            && queue_edit_id.is_none()
            && self.conversation_state.input_routing_mode() == "choice"
        {
            let slash_action = if self.attachments.is_empty()
                && self
                    .conversation_state
                    .pending_shared_context_id()
                    .is_none()
            {
                parse_visible_slash_command(&text, false)
            } else {
                None
            };
            let needs_confirmation = match slash_action {
                None | Some(VisibleSlashCommand::SendGoal { .. }) => true,
                Some(_) => false,
            };
            if needs_confirmation {
                self.held_queue_confirm = Some(self.conversation_state.queue_item_ids());
                cx.notify();
                return;
            }
        }
        self.submit_message(None, None, window, cx);
    }

    pub(in crate::app) fn submit_message(
        &mut self,
        held_queue_disposition: Option<String>,
        expected_held_queue_ids: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().trim().to_string();
        let edit_target = self.editing_query.clone();
        let queue_edit_id = self.editing_queue_item.clone();
        let is_queue_edit = queue_edit_id.is_some();
        let has_original_edit_attachments = edit_target
            .as_ref()
            .is_some_and(|target| !target.attachments.is_empty());
        if (text.is_empty()
            && self.attachments.is_empty()
            && !has_original_edit_attachments
            && !is_queue_edit
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none())
            || self.sending
        {
            return;
        }
        if edit_target.is_none()
            && queue_edit_id.is_none()
            && self.attachments.is_empty()
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none()
            && let Some(action) = parse_visible_slash_command(&text, false)
        {
            self.dispatch_visible_slash_command(
                text,
                action,
                held_queue_disposition,
                expected_held_queue_ids,
                window,
                cx,
            );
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
        if is_queue_edit {
            if text.is_empty() {
                self.status_notice = Some("队列项内容不能为空。".to_owned());
                cx.notify();
                return;
            }
            if !self.attachments.is_empty() {
                self.status_notice = Some("编辑队列项不支持更改附件。".to_owned());
                cx.notify();
                return;
            }
        }
        if edit_target.is_some()
            && self
                .conversation_state
                .log_epoch
                .as_deref()
                .unwrap_or_default()
                .is_empty()
        {
            self.status_notice = Some("会话日志代际未知，请刷新后再编辑。".to_owned());
            cx.notify();
            return;
        }

        let generation = self.kernel_generation;
        let base_revision = self.conversation_state.revision;
        let base_log_epoch = self
            .conversation_state
            .log_epoch
            .clone()
            .unwrap_or_default();
        let is_user_edit = edit_target.is_some();
        let is_edit = is_user_edit || is_queue_edit;
        self.sending = true;
        self.status_notice = None;
        let text_for_clear = text.clone();
        let mut attachment_refs: Vec<Value> = edit_target
            .as_ref()
            .map(|target| target.attachments.clone())
            .unwrap_or_default();
        for pending in &self.attachments {
            let value = pending.to_ref();
            if !attachment_refs
                .iter()
                .any(|existing| existing["ref"] == value["ref"])
            {
                attachment_refs.push(value);
            }
        }
        let workspace = self.workspace.clone();
        let shared_context_id = self
            .conversation_state
            .pending_shared_context_id()
            .map(str::to_owned);
        let held_disposition_for_call = held_queue_disposition.clone();
        let expected_ids_for_call = expected_held_queue_ids.clone();
        let editor_id_for_call = self.editor_id.clone();
        let draft_model = if target_session.is_none() {
            self.draft_model.as_ref().map(|option| {
                (
                    option.provider.clone(),
                    option.model.clone(),
                    default_thought_for(&option.thought_levels, "medium"),
                )
            })
        } else {
            None
        };
        let additional_dirs_for_call: Vec<String> = if target_session.is_none() {
            self.additional_directories
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        } else {
            Vec::new()
        };
        self.sync_quote_comment(cx);
        let quotes_for_call: Vec<Value> =
            if target_session.is_some() && edit_target.is_none() && queue_edit_id.is_none() {
                self.pending_quotes
                    .iter()
                    .map(PendingQuote::to_ref)
                    .collect()
            } else {
                Vec::new()
            };
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text;
            let workspace_for_call = workspace;
            let result = cx
                .background_executor()
                .spawn(async move {
                    match (queue_edit_id, edit_target, target_session) {
                        (Some(queue_item_id), _, Some(session_id)) => client
                            .edit_queue_item(
                                &session_id,
                                &queue_item_id,
                                &text_for_call,
                                &editor_id_for_call,
                            )
                            .map(|_| None),
                        (Some(_), _, None) => Err("编辑队列项缺少会话".to_owned()),
                        (None, Some(target), Some(session_id)) => client
                            .edit_user_query(
                                &session_id,
                                (target.row_id, target.entity_id.as_str()),
                                &text_for_call,
                                &attachment_refs,
                                base_revision,
                                &base_log_epoch,
                            )
                            .map(|_| None),
                        (None, Some(_), None) => Err("编辑重发缺少会话".to_owned()),
                        (None, None, Some(session_id)) => client
                            .send_text(
                                &session_id,
                                &text_for_call,
                                &attachment_refs,
                                SendTextExtras {
                                    shared_context_id: shared_context_id.as_deref(),
                                    held_queue_disposition: held_disposition_for_call.as_deref(),
                                    expected_held_queue_item_ids: expected_ids_for_call.as_deref(),
                                    conversation_quotes: &quotes_for_call,
                                },
                            )
                            .map(|_| None),
                        (None, None, None) => {
                            let selection =
                                draft_model.as_ref().map(|(provider, model, thought)| {
                                    (provider.as_str(), model.as_str(), thought.as_str())
                                });
                            client
                                .create_session(
                                    &workspace_for_call,
                                    &text_for_call,
                                    selection,
                                    &attachment_refs,
                                    &additional_dirs_for_call,
                                )
                                .map(Some)
                        }
                    }
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity
                .update_in(cx, |app, window, cx| {
                    if app.kernel_generation != generation {
                        return;
                    }
                    app.sending = false;
                    match result {
                        Ok(created_session) => {
                            let current = app.composer.read(cx).value().trim().to_string();
                            if current == text_for_clear {
                                app.composer
                                    .update(cx, |state, cx| state.set_value("", window, cx));
                            }
                            app.status_notice = None;
                            app.held_queue_confirm = None;
                            app.attachments.clear();
                            app.clear_pending_quotes();
                            app.quote_comment_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            if is_edit {
                                app.editing_query = None;
                                app.editing_queue_item = None;
                            }
                            if let Some(session_id) = created_session {
                                let title = session_title_from_input(&text_for_clear);
                                if !app.sessions.iter().any(|session| session.id == session_id) {
                                    app.sessions.insert(
                                        0,
                                        SessionSummary {
                                            id: session_id.clone(),
                                            title,
                                            phase: "running".to_owned(),
                                            pending_kind: None,
                                            pending_tool: None,
                                            last_activity_at: now_millis(),
                                        },
                                    );
                                    app.sync_task_index();
                                }
                                app.activate_session(session_id, cx);
                            }
                        }
                        Err(error) => {
                            let prefix = if is_queue_edit {
                                "保存队列修改失败"
                            } else if is_user_edit {
                                "编辑重发失败"
                            } else {
                                "发送失败"
                            };
                            app.status_notice = Some(format!("{prefix}：{error}"));
                        }
                    }
                    cx.notify();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn discard_pending_shared_context(&mut self, cx: &mut Context<Self>) {
        if self.shared_context_busy {
            return;
        }
        let Some(session_id) = self.selected_session.clone() else {
            return;
        };
        let Some(shared) = self
            .conversation_state
            .shared_context_import
            .clone()
            .filter(|state| state.is_pending())
        else {
            return;
        };
        let Some(client) = self.kernel.clone() else {
            self.shared_context_error = Some("Rust 内核未连接。".to_owned());
            cx.notify();
            return;
        };
        let generation = self.kernel_generation;
        self.shared_context_busy = true;
        self.shared_context_error = None;
        cx.spawn(async move |this, cx| {
            let session_for_call = session_id.clone();
            let context_for_call = shared.context_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    client
                        .discard_shared_context(&session_for_call, &context_for_call)
                        .map(|_| ())
                })
                .await;
            if let Some(entity) = this.upgrade() {
                entity.update(cx, |app, cx| {
                    if app.kernel_generation != generation
                        || app.selected_session.as_deref() != Some(session_id.as_str())
                    {
                        return;
                    }
                    app.shared_context_busy = false;
                    match result {
                        Ok(()) => {
                            if let Some(current) =
                                app.conversation_state.shared_context_import.as_mut()
                                && current.context_id == shared.context_id
                            {
                                current.status = "discarded".to_owned();
                            }
                            app.shared_context_error = None;
                        }
                        Err(error) => {
                            app.shared_context_error = Some(format!("忽略共享上下文失败：{error}"));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
