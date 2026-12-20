//! app 动作（W0-01）：从 `app/mod.rs` 拆出的 `impl NibiDesktopApp` 方法块。

use crate::app::*;

use crate::attachment_upload::{
    ATTACHMENT_UPLOAD_CONCURRENCY, AttachmentRpc, MAX_COMPOSER_ATTACHMENTS, UploadEvent,
    UploadFailure, UploadPhase, is_transient_upload_error, progress_percent,
    run_upload_transaction,
};

/// 把 `KernelClient` 的四个 V4 上传 RPC 适配成同步事务接口（供后台线程调用）。
struct KernelAttachmentRpc(Arc<KernelClient>);

impl AttachmentRpc for KernelAttachmentRpc {
    fn begin(&self, params: Value) -> Result<Value, String> {
        self.0.attachment_begin(
            params["uploadId"].as_str().unwrap_or_default(),
            params["sessionId"].as_str().unwrap_or_default(),
            params["fileName"].as_str().unwrap_or_default(),
            params["mime"].as_str().unwrap_or_default(),
            params["totalBytes"].as_u64().unwrap_or_default(),
            params["totalChunks"].as_u64().unwrap_or_default(),
            params["checksum"].as_str().unwrap_or_default(),
        )
    }

    fn chunk(&self, params: Value) -> Result<Value, String> {
        self.0.attachment_chunk(
            params["uploadId"].as_str().unwrap_or_default(),
            params["sessionId"].as_str().unwrap_or_default(),
            params["chunkIndex"].as_u64().unwrap_or_default(),
            params["dataBase64"].as_str().unwrap_or_default(),
        )
    }

    fn commit(&self, params: Value) -> Result<Value, String> {
        self.0.attachment_commit(
            params["uploadId"].as_str().unwrap_or_default(),
            params["sessionId"].as_str().unwrap_or_default(),
        )
    }

    fn abort(&self, params: Value) -> Result<Value, String> {
        self.0.attachment_abort(
            params["uploadId"].as_str().unwrap_or_default(),
            params["sessionId"].as_str().unwrap_or_default(),
        )
    }
}

fn upload_phase_status(phase: UploadPhase) -> AttachmentStatus {
    match phase {
        UploadPhase::Uploading => AttachmentStatus::Uploading,
        UploadPhase::Committing => AttachmentStatus::Committing,
    }
}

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
        let (goal_mode, goal_plan) = if target_session.is_some() {
            self.conversation_state.submission_mode_and_plan()
        } else {
            ("build".to_owned(), false)
        };
        let goal_model = if target_session.is_some() {
            self.conversation_state.model_selection()
        } else {
            None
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
                                let selection =
                                    goal_model.as_ref().map(|(provider, model, thought)| {
                                        (provider.as_str(), model.as_str(), thought.as_str())
                                    });
                                client.send_goal_command(
                                    &session_id,
                                    &objective,
                                    &display_text,
                                    held_queue_disposition.as_deref(),
                                    expected_held_queue_ids.as_deref(),
                                    selection,
                                    Some(goal_mode.as_str()),
                                    Some(goal_plan),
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
                                    None,
                                    Some(goal_mode.as_str()),
                                    Some(goal_plan),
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

    pub(in crate::app) fn spawn_attachment_upload_listener(
        &mut self,
        receiver: Receiver<UploadEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                entity.update(cx, |app, cx| {
                    app.handle_attachment_upload_event(event, cx);
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn handle_attachment_upload_event(
        &mut self,
        event: UploadEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            UploadEvent::Progress {
                attachment_id,
                attempt,
                phase,
                uploaded_bytes,
                total_bytes,
            } => {
                if let Some(attachment) = self.attachments.iter_mut().find(|attachment| {
                    attachment.id == attachment_id && attachment.attempt == attempt
                }) && matches!(
                    attachment.status,
                    AttachmentStatus::Uploading | AttachmentStatus::Committing
                ) {
                    attachment.status = upload_phase_status(phase);
                    let percent = progress_percent(uploaded_bytes, total_bytes);
                    attachment.progress = attachment.progress.max(percent).min(99);
                    cx.notify();
                }
            }
            UploadEvent::Finished {
                attachment_id,
                attempt,
                result,
            } => {
                self.active_attachment_uploads = self.active_attachment_uploads.saturating_sub(1);
                let mut retry_due: Option<(String, u64)> = None;
                if let Some(attachment) = self
                    .attachments
                    .iter_mut()
                    .find(|attachment| attachment.id == attachment_id)
                    && attachment.attempt == attempt
                {
                    match result {
                        Ok(reference) => {
                            attachment.status = AttachmentStatus::Ready;
                            attachment.progress = 100;
                            attachment.uploaded_ref = Some(reference);
                            attachment.error = None;
                            attachment.retryable = false;
                            attachment.auto_retry_count = 0;
                        }
                        Err(failure) => {
                            let transient = match &failure {
                                UploadFailure::Cancelled => false,
                                UploadFailure::Failed(message) => {
                                    is_transient_upload_error(message)
                                }
                            };
                            let message = failure.message();
                            attachment.progress = 0;
                            attachment.error = Some(message);
                            attachment.retryable = true;
                            if transient && attachment.auto_retry_count < 1 {
                                attachment.auto_retry_count += 1;
                                attachment.status = AttachmentStatus::Queued;
                                retry_due = Some((attachment_id.clone(), attempt));
                            } else {
                                attachment.status = AttachmentStatus::Failed;
                            }
                        }
                    }
                }
                if let Some((retry_id, retry_attempt)) = retry_due {
                    let tx = self.attachment_upload_tx.clone();
                    cx.background_executor()
                        .spawn(async move {
                            smol::Timer::after(std::time::Duration::from_millis(500)).await;
                            let _ = tx.try_send(UploadEvent::RetryDue {
                                attachment_id: retry_id,
                                attempt: retry_attempt,
                            });
                        })
                        .detach();
                }
                self.pump_attachment_uploads(cx);
                cx.notify();
            }
            UploadEvent::RetryDue {
                attachment_id,
                attempt,
            } => {
                let still_queued = self.attachments.iter().any(|attachment| {
                    attachment.id == attachment_id
                        && attachment.attempt == attempt
                        && attachment.status == AttachmentStatus::Queued
                });
                if still_queued && !self.attachment_upload_queue.contains(&attachment_id) {
                    self.attachment_upload_queue.push_back(attachment_id);
                }
                self.pump_attachment_uploads(cx);
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn pump_attachment_uploads(&mut self, cx: &mut Context<Self>) {
        while self.active_attachment_uploads < ATTACHMENT_UPLOAD_CONCURRENCY {
            let Some(attachment_id) = self.attachment_upload_queue.pop_front() else {
                break;
            };
            let Some(index) = self.attachments.iter().position(|attachment| {
                attachment.id == attachment_id && attachment.status == AttachmentStatus::Queued
            }) else {
                continue;
            };
            let Some(client) = self.kernel.clone() else {
                let attachment = &mut self.attachments[index];
                attachment.status = AttachmentStatus::Failed;
                attachment.error = Some("Rust 内核未连接。".to_owned());
                attachment.retryable = true;
                continue;
            };
            let attachment = &mut self.attachments[index];
            let Some(session_id) = attachment.session_id.clone() else {
                attachment.status = AttachmentStatus::Failed;
                attachment.error = Some("缺少会话，无法上传附件。".to_owned());
                attachment.retryable = true;
                continue;
            };
            let Some(bytes) = attachment.inline_bytes.clone() else {
                attachment.status = AttachmentStatus::Ready;
                attachment.progress = 100;
                continue;
            };
            attachment.attempt += 1;
            let attempt = attachment.attempt;
            let id = attachment.id.clone();
            let name = attachment.name.clone();
            let mime = attachment.mime.clone();
            attachment.cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let cancel = attachment.cancel.clone();
            attachment.status = AttachmentStatus::Uploading;
            attachment.progress = 0;
            attachment.error = None;
            attachment.retryable = false;
            self.active_attachment_uploads += 1;
            let tx = self.attachment_upload_tx.clone();
            cx.background_executor()
                .spawn(async move {
                    let rpc = KernelAttachmentRpc(client);
                    let tx_progress = tx.clone();
                    let id_progress = id.clone();
                    let mut on_progress =
                        |phase: UploadPhase, uploaded_bytes: u64, total_bytes: u64| {
                            let _ = tx_progress.try_send(UploadEvent::Progress {
                                attachment_id: id_progress.clone(),
                                attempt,
                                phase,
                                uploaded_bytes,
                                total_bytes,
                            });
                        };
                    let result = run_upload_transaction(
                        &rpc,
                        crate::kernel::CONNECTION_ID,
                        &session_id,
                        &name,
                        &mime,
                        &bytes,
                        &cancel,
                        &mut on_progress,
                    );
                    let _ = tx.try_send(UploadEvent::Finished {
                        attachment_id: id,
                        attempt,
                        result,
                    });
                })
                .detach();
        }
    }

    fn enqueue_attachment_upload(&mut self, attachment_id: &str) {
        if !self
            .attachment_upload_queue
            .contains(&attachment_id.to_owned())
        {
            self.attachment_upload_queue
                .push_back(attachment_id.to_owned());
        }
    }

    pub(in crate::app) fn remove_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.attachments.len() {
            return;
        }
        let attachment_id = self.attachments.remove(index).id.clone();
        self.attachment_upload_queue
            .retain(|queued| queued != &attachment_id);
        cx.notify();
    }

    pub(in crate::app) fn retry_attachment(
        &mut self,
        attachment_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(attachment) = self
            .attachments
            .iter_mut()
            .find(|attachment| attachment.id == attachment_id)
        {
            if attachment.status != AttachmentStatus::Failed || attachment.inline_bytes.is_none() {
                return;
            }
            attachment.status = AttachmentStatus::Queued;
            attachment.progress = 0;
            attachment.error = None;
            attachment.retryable = false;
            attachment.auto_retry_count = 0;
            attachment.uploaded_ref = None;
            attachment.cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.enqueue_attachment_upload(&attachment_id);
            self.pump_attachment_uploads(cx);
            cx.notify();
        }
    }

    pub(in crate::app) fn clear_attachments(&mut self) {
        self.attachments.clear();
        self.attachment_upload_queue.clear();
    }

    fn attach_file_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut added = 0usize;
        let mut first_error: Option<String> = None;
        let mut limit_hit = false;
        for path in paths {
            if self.attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
                limit_hit = true;
                break;
            }
            match PendingAttachment::from_path(path) {
                Ok(attachment) => {
                    if self
                        .attachments
                        .iter()
                        .any(|existing| existing.path.is_some() && existing.path == attachment.path)
                    {
                        continue;
                    }
                    self.attachments.push(attachment);
                    added += 1;
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if let Some(error) = first_error {
            self.status_notice = Some(error);
        } else if limit_hit {
            self.status_notice = Some(format!("最多附加 {MAX_COMPOSER_ATTACHMENTS} 个附件。"));
        } else if added > 0 {
            self.status_notice = None;
        }
        cx.notify();
    }

    fn add_additional_directories(&mut self, paths: Vec<PathBuf>) {
        let mut changed = false;
        let mut skipped = false;
        let mut limit_hit = false;
        for path in paths {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            if path.starts_with(&self.workspace) {
                skipped = true;
                continue;
            }
            if self.additional_directories.contains(&path) {
                continue;
            }
            if self.additional_directories.len() >= 256 {
                limit_hit = true;
                break;
            }
            self.additional_directories.push(path);
            changed = true;
        }
        if limit_hit {
            self.status_notice = Some("附加目录最多 256 个。".to_owned());
        } else if changed {
            self.status_notice = None;
        } else if skipped {
            self.status_notice = Some("已忽略工作区内的目录（无需重复添加）。".to_owned());
        }
    }

    /// 对话 pane 根节点统一接管操作系统文件 drop：文件进入附件预传/零拷贝，
    /// 目录仅在草稿态作为附加工作目录。
    pub(in crate::app) fn attach_dropped_paths(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let mut files = Vec::new();
        let mut directories = Vec::new();
        for path in paths {
            if path.is_dir() {
                directories.push(path);
            } else {
                files.push(path);
            }
        }
        if !directories.is_empty() {
            if self.draft_mode {
                self.add_additional_directories(directories);
            } else {
                self.status_notice =
                    Some("仅支持拖入文件作为附件；附加目录请在新建任务时添加。".to_owned());
            }
        }
        if !files.is_empty() {
            self.attach_file_paths(files, cx);
        } else {
            cx.notify();
        }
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
                Ok(Ok(Some(paths))) => app.attach_file_paths(paths, cx),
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
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let inline_upload_available = session_id.is_some()
            && matches!(self.kernel_status, KernelStatus::Ready)
            && self.kernel.is_some();
        // 长粘贴（>= 15KiB，按 UTF-16 code unit 与 Node 一致）转成 clipboard-text 附件；
        // 同一剪贴板若同时带合成图片（如 Excel 单元格），优先走文本。
        let long_text = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::String(clip)
                if clip.text.encode_utf16().count()
                    >= crate::attachment_upload::LONG_PASTE_TEXT_THRESHOLD =>
            {
                Some(clip.text.clone())
            }
            _ => None,
        });
        if let Some(text) = long_text {
            self.attach_clipboard_text(text, cx);
            return;
        }
        let mut added = 0usize;
        let mut failed = 0usize;
        let mut limit_hit = false;
        let mut inline_added = false;
        for (index, entry) in item.entries().iter().enumerate() {
            match entry {
                ClipboardEntry::Image(image) => {
                    if self.attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
                        limit_hit = true;
                        break;
                    }
                    let (extension, mime) = match image.format {
                        gpui_kit::ImageFormat::Png | gpui_kit::ImageFormat::Pnm => {
                            ("png", "image/png")
                        }
                        gpui_kit::ImageFormat::Jpeg => ("jpg", "image/jpeg"),
                        gpui_kit::ImageFormat::Webp => ("webp", "image/webp"),
                        gpui_kit::ImageFormat::Gif => ("gif", "image/gif"),
                        gpui_kit::ImageFormat::Svg => ("svg", "image/svg+xml"),
                        gpui_kit::ImageFormat::Bmp => ("bmp", "image/bmp"),
                        gpui_kit::ImageFormat::Tiff => ("tiff", "image/tiff"),
                        gpui_kit::ImageFormat::Ico => ("ico", "image/x-icon"),
                    };
                    let name = format!("pasted-{}-{index}.{extension}", now_millis());
                    if inline_upload_available {
                        let Some(session_id) = session_id.clone() else {
                            failed += 1;
                            continue;
                        };
                        match PendingAttachment::from_inline(
                            name,
                            mime,
                            image.bytes.clone(),
                            Some(session_id),
                        ) {
                            Ok(attachment) => {
                                let id = attachment.id.clone();
                                self.attachments.push(attachment);
                                self.enqueue_attachment_upload(&id);
                                inline_added = true;
                                added += 1;
                            }
                            Err(_) => failed += 1,
                        }
                    } else {
                        // 草稿态没有会话可承载 V4 上传：沿用临时文件路径，随 createSession
                        // 的本地路径零拷贝附件提交。
                        let dir = std::env::temp_dir().join("nibi-gpui-clipboard");
                        if std::fs::create_dir_all(&dir).is_err() {
                            failed += 1;
                            continue;
                        }
                        let path = dir.join(name);
                        if std::fs::write(&path, &image.bytes).is_err() {
                            failed += 1;
                            continue;
                        }
                        match PendingAttachment::from_path(path) {
                            Ok(attachment) => {
                                self.attachments.push(attachment);
                                added += 1;
                            }
                            Err(_) => failed += 1,
                        }
                    }
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in &paths.0 {
                        if self.attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
                            limit_hit = true;
                            break;
                        }
                        let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
                        if path.is_file() {
                            match PendingAttachment::from_path(path) {
                                Ok(attachment) => {
                                    if self.attachments.iter().any(|existing| {
                                        existing.path.is_some() && existing.path == attachment.path
                                    }) {
                                        continue;
                                    }
                                    self.attachments.push(attachment);
                                    added += 1;
                                }
                                Err(_) => failed += 1,
                            }
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }
        if inline_added {
            self.pump_attachment_uploads(cx);
        }
        if limit_hit {
            self.status_notice = Some(format!("最多附加 {MAX_COMPOSER_ATTACHMENTS} 个附件。"));
        } else if added > 0 {
            self.status_notice = None;
        } else if failed > 0 {
            self.status_notice = Some("粘贴剪贴板图片失败。".to_owned());
        } else {
            self.status_notice = Some("剪贴板里没有可粘贴的图片或文件。".to_owned());
        }
        cx.notify();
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
                    app.add_additional_directories(paths);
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

    /// 组合键发送（Cmd/Ctrl+Enter）：按 Node 语义反转当前 followupMode：
    /// guide -> queue；其余 -> startNow（busy 时原子抢占当前 turn）。
    pub(in crate::app) fn modified_enter_delivery(&self) -> &'static str {
        if self.conversation_state.followup_mode() == "guide" {
            "queue"
        } else {
            "startNow"
        }
    }

    pub(in crate::app) fn reload_prompt_history(&mut self) {
        self.prompt_history = crate::prompt_history::load_entries(&self.workspace);
        self.prompt_history_index = None;
    }

    /// 用户手动编辑正文后退出历史浏览态（程序 `set_value` 不触发 Change）。
    pub(in crate::app) fn handle_composer_change(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.prompt_history_index else {
            return;
        };
        let text = self.composer.read(cx).value().to_string();
        let still_history = self
            .prompt_history
            .get(index)
            .is_some_and(|entry| entry == &text);
        if !still_history {
            self.prompt_history_index = None;
        }
    }

    /// ↑/↓ 提示历史导航：只在输入为空或已处于历史浏览态、且无修饰键时接管，
    /// 避免抢走多行输入/选区或其他快捷键。
    pub(in crate::app) fn handle_prompt_history_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        if key != "up" && key != "down" {
            return false;
        }
        if event.keystroke.modifiers.modified() {
            return false;
        }
        let composer_handle = self.composer.read(cx).focus_handle(cx);
        if !composer_handle.is_focused(window) {
            return false;
        }
        let text = self.composer.read(cx).value().to_string();
        if self.prompt_history_index.is_none() && !text.is_empty() {
            return false;
        }
        let direction = if key == "up" {
            crate::prompt_history::HistoryDirection::Up
        } else {
            crate::prompt_history::HistoryDirection::Down
        };
        let result = crate::prompt_history::navigate(
            &self.prompt_history,
            self.prompt_history_index,
            direction,
        );
        if !result.should_handle {
            return false;
        }
        let next_value = result.next_value;
        self.prompt_history_index = result.next_index;
        self.composer.update(cx, |state, cx| {
            state.set_value(next_value.clone(), window, cx);
            let end = next_value.len();
            state.set_selected_range(end..end, cx);
        });
        cx.notify();
        true
    }

    /// Ctrl/Cmd+V：剪贴板只有图片或文件时转成附件（避免输入框忽略二进制粘贴）；
    /// 含文本且达到长粘贴阈值时转 clipboard-text 附件；普通文本交回输入框原生粘贴。
    pub(in crate::app) fn handle_composer_paste_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if event.keystroke.key != "v" {
            return false;
        }
        let modifiers = &event.keystroke.modifiers;
        if !(modifiers.control || modifiers.platform) || modifiers.alt {
            return false;
        }
        let composer_handle = self.composer.read(cx).focus_handle(cx);
        if !composer_handle.is_focused(window) {
            return false;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let has_text = item
            .entries()
            .iter()
            .any(|entry| matches!(entry, ClipboardEntry::String(clip) if !clip.text.is_empty()));
        if has_text {
            let long_text = item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::String(clip)
                    if clip.text.encode_utf16().count()
                        >= crate::attachment_upload::LONG_PASTE_TEXT_THRESHOLD =>
                {
                    Some(clip.text.clone())
                }
                _ => None,
            });
            if let Some(text) = long_text {
                self.attach_clipboard_text(text, cx);
                return true;
            }
            // 普通文本交给输入框原生粘贴（保留 Excel 表格文本优先于合成图片的语义）。
            return false;
        }
        let has_attachable = item.entries().iter().any(|entry| {
            matches!(
                entry,
                ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_)
            )
        });
        if !has_attachable {
            return false;
        }
        self.paste_clipboard_attachments(cx);
        true
    }

    fn attach_clipboard_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
            self.status_notice = Some(format!("最多附加 {MAX_COMPOSER_ATTACHMENTS} 个附件。"));
            cx.notify();
            return;
        }
        let session_id = if self.draft_mode {
            None
        } else {
            self.selected_session.clone()
        };
        let inline_upload_available = session_id.is_some()
            && matches!(self.kernel_status, KernelStatus::Ready)
            && self.kernel.is_some();
        let name = format!("pasted-text-{}.txt", now_millis());
        let bytes = text.into_bytes();
        let created = if inline_upload_available {
            match session_id {
                Some(session_id) => {
                    PendingAttachment::from_inline(name, "text/plain", bytes, Some(session_id))
                        .map(|attachment| (attachment, true))
                }
                None => Err("缺少会话，无法上传剪贴板文本。".to_owned()),
            }
        } else {
            let dir = std::env::temp_dir().join("nibi-gpui-clipboard");
            std::fs::create_dir_all(&dir)
                .map_err(|error| format!("创建临时目录失败：{error}"))
                .and_then(|_| {
                    let path = dir.join(name);
                    std::fs::write(&path, &bytes)
                        .map_err(|error| format!("写入临时文件失败：{error}"))?;
                    PendingAttachment::from_path(path).map(|attachment| (attachment, false))
                })
        };
        match created {
            Ok((mut attachment, queued)) => {
                attachment.source_kind = Some("clipboard-text".to_owned());
                let id = attachment.id.clone();
                self.attachments.push(attachment);
                if queued {
                    self.enqueue_attachment_upload(&id);
                    self.pump_attachment_uploads(cx);
                }
                self.status_notice = None;
                cx.notify();
            }
            Err(error) => {
                self.status_notice = Some(format!("附加剪贴板文本失败：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn send_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_message_with_delivery(None, window, cx);
    }

    pub(in crate::app) fn send_message_with_delivery(
        &mut self,
        requested_delivery: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_active_creation.is_some() {
            return;
        }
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
                self.held_queue_confirm_delivery = requested_delivery.map(str::to_owned);
                cx.notify();
                return;
            }
        }
        self.submit_message(None, None, requested_delivery, window, cx);
    }

    pub(in crate::app) fn submit_message(
        &mut self,
        held_queue_disposition: Option<String>,
        expected_held_queue_ids: Option<Vec<String>>,
        requested_delivery: Option<&str>,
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
        if !self.attachments.iter().all(PendingAttachment::is_ready) {
            self.status_notice = Some("请等待附件上传完成或处理失败附件后再发送。".to_owned());
            cx.notify();
            return;
        }
        let draft_worktree_requested = self.selected_session.is_none()
            && self.draft_mode
            && self.draft_worktree_enabled
            && edit_target.is_none()
            && queue_edit_id.is_none();
        if draft_worktree_requested
            && self.attachments.is_empty()
            && self
                .conversation_state
                .pending_shared_context_id()
                .is_none()
            && parse_visible_slash_command(&text, false).is_some()
        {
            self.status_notice = Some("在 worktree 中启动任务时不支持 slash 命令。".to_owned());
            cx.notify();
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
        if target_session.is_some() && self.selected_worktree_read_only() {
            self.status_notice = Some("此任务所在的 worktree 已被删除，任务只读。".to_owned());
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
        let mut attachment_refs: Vec<Value> = edit_target
            .as_ref()
            .map(|target| target.attachments.clone())
            .unwrap_or_default();
        for pending in &self.attachments {
            let Some(value) = pending.to_ref() else {
                self.status_notice = Some("附件尚未就绪，请稍后再发送。".to_owned());
                cx.notify();
                return;
            };
            if !attachment_refs
                .iter()
                .any(|existing| existing["ref"] == value["ref"])
            {
                attachment_refs.push(value);
            }
        }
        let workspace = self.workspace.clone();
        let workspace_for_history = workspace.clone();
        let shared_context_id = self
            .conversation_state
            .pending_shared_context_id()
            .map(str::to_owned);
        let held_disposition_for_call = held_queue_disposition.clone();
        let expected_ids_for_call = expected_held_queue_ids.clone();
        let editor_id_for_call = self.editor_id.clone();
        let delivery_for_call = requested_delivery.map(str::to_owned);
        let (mode_for_call, plan_for_call) = if target_session.is_some() {
            self.conversation_state.submission_mode_and_plan()
        } else {
            ("build".to_owned(), false)
        };
        let model_for_call = if target_session.is_some() {
            self.conversation_state.model_selection()
        } else {
            self.draft_model.as_ref().map(|option| {
                (
                    option.provider.clone(),
                    option.model.clone(),
                    default_thought_for(&option.thought_levels, "medium"),
                )
            })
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
        let quotes_for_call: Vec<Value> = if target_session.is_some() {
            self.pending_quotes
                .iter()
                .map(PendingQuote::to_ref)
                .collect()
        } else {
            Vec::new()
        };
        let history_before = self.prompt_history.clone();
        let history_after = if text.is_empty() {
            history_before.clone()
        } else {
            crate::prompt_history::append_entry(&history_before, &text)
        };
        let history_changed = history_after != history_before;
        if history_changed {
            self.prompt_history = history_after.clone();
            self.prompt_history_index = None;
            if let Err(error) =
                crate::prompt_history::save_entries(&self.workspace, &self.prompt_history)
            {
                crate::logging::warn("prompt-history", &format!("保存提示历史失败：{error}"));
            }
        }
        if draft_worktree_requested {
            if !self.worktree_support_available {
                self.status_notice = Some("当前 Agent 版本不支持 worktree cwd。".to_owned());
                cx.notify();
                return;
            }
            if !self.additional_directories.is_empty() {
                self.status_notice =
                    Some("worktree 模式不支持附加目录，请移除附加目录或关闭 worktree。".to_owned());
                cx.notify();
                return;
            }
            let Some(project_id) = self.draft_worktree_project_id() else {
                self.status_notice = Some("只能从项目主目录创建 worktree。".to_owned());
                cx.notify();
                return;
            };
            let selection = model_for_call.as_ref().map(|(provider, model, thought)| {
                (provider.as_str(), model.as_str(), thought.as_str())
            });
            let payload = client.build_create_session_payload(
                &workspace,
                &text,
                selection,
                &attachment_refs,
                &[],
                &mode_for_call,
                plan_for_call,
            );
            let ref_name = self.draft_worktree_ref.clone();
            let history_before_for_call = history_before.clone();
            let history_after_for_call = history_after.clone();
            self.submit_worktree_new_task(
                project_id,
                ref_name,
                payload,
                text.clone(),
                history_before_for_call,
                history_after_for_call,
                history_changed,
                window,
                cx,
            );
            return;
        }
        let gate_service = self.worktree_service.clone();
        let gate_session_id = target_session.clone().unwrap_or_default();
        let gate_cwd = target_session.as_ref().and_then(|session_id| {
            self.task_index
                .read_task_cwd(&crate::project_storage::TaskRef {
                    workspace_path: workspace.to_string_lossy().into_owned(),
                    workspace_identity: None,
                    task_id: session_id.clone(),
                })
                .ok()
                .flatten()
        });
        self.sending = true;
        self.status_notice = None;
        let text_for_clear = text.clone();
        cx.spawn_in(window, async move |this, cx| {
            let text_for_call = text;
            let workspace_for_call = workspace;
            let result = cx
                .background_executor()
                .spawn(async move {
                    let run_command = move || -> Result<Option<String>, String> {
                        match (queue_edit_id, edit_target, target_session) {
                            (Some(queue_item_id), _, Some(session_id)) => {
                                let selection =
                                    model_for_call.as_ref().map(|(provider, model, thought)| {
                                        (provider.as_str(), model.as_str(), thought.as_str())
                                    });
                                client
                                    .edit_queue_item(
                                        &session_id,
                                        &queue_item_id,
                                        &text_for_call,
                                        &editor_id_for_call,
                                        &quotes_for_call,
                                        selection,
                                        Some(mode_for_call.as_str()),
                                        Some(plan_for_call),
                                    )
                                    .map(|_| None)
                            }
                            (Some(_), _, None) => Err("编辑队列项缺少会话".to_owned()),
                            (None, Some(target), Some(session_id)) => {
                                let selection =
                                    model_for_call.as_ref().map(|(provider, model, thought)| {
                                        (provider.as_str(), model.as_str(), thought.as_str())
                                    });
                                client
                                    .edit_user_query(
                                        &session_id,
                                        (target.row_id, target.entity_id.as_str()),
                                        &text_for_call,
                                        Some(&attachment_refs),
                                        &quotes_for_call,
                                        selection,
                                        base_revision,
                                        &base_log_epoch,
                                    )
                                    .map(|_| None)
                            }
                            (None, Some(_), None) => Err("编辑重发缺少会话".to_owned()),
                            (None, None, Some(session_id)) => {
                                let selection =
                                    model_for_call.as_ref().map(|(provider, model, thought)| {
                                        (provider.as_str(), model.as_str(), thought.as_str())
                                    });
                                client
                                    .send_text(
                                        &session_id,
                                        &text_for_call,
                                        &attachment_refs,
                                        SendTextExtras {
                                            shared_context_id: shared_context_id.as_deref(),
                                            held_queue_disposition: held_disposition_for_call
                                                .as_deref(),
                                            expected_held_queue_item_ids: expected_ids_for_call
                                                .as_deref(),
                                            conversation_quotes: &quotes_for_call,
                                            requested_delivery: delivery_for_call.as_deref(),
                                            mode: Some(mode_for_call.as_str()),
                                            plan_enabled: Some(plan_for_call),
                                            model_selection: selection,
                                            ..SendTextExtras::default()
                                        },
                                    )
                                    .map(|_| None)
                            }
                            (None, None, None) => {
                                let selection =
                                    model_for_call.as_ref().map(|(provider, model, thought)| {
                                        (provider.as_str(), model.as_str(), thought.as_str())
                                    });
                                client
                                    .create_session(
                                        &workspace_for_call,
                                        &text_for_call,
                                        selection,
                                        &attachment_refs,
                                        &additional_dirs_for_call,
                                        &mode_for_call,
                                        plan_for_call,
                                    )
                                    .map(Some)
                            }
                        }
                    };
                    if gate_session_id.is_empty() {
                        run_command()
                    } else {
                        gate_service.run_guarded_session_operation(
                            &gate_session_id,
                            gate_cwd,
                            run_command,
                        )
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
                            app.held_queue_confirm_delivery = None;
                            app.clear_attachments();
                            app.clear_pending_quotes();
                            app.quote_comment_input
                                .update(cx, |state, cx| state.set_value("", window, cx));
                            app.prompt_history_index = None;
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
                                            has_background_work: false,
                                            last_activity_at: now_millis(),
                                        },
                                    );
                                    app.sync_task_index();
                                }
                                app.activate_session(session_id, cx);
                            }
                        }
                        Err(error) => {
                            if history_changed && app.prompt_history == history_after {
                                app.prompt_history = history_before.clone();
                                if let Err(save_error) = crate::prompt_history::save_entries(
                                    &workspace_for_history,
                                    &app.prompt_history,
                                ) {
                                    crate::logging::warn(
                                        "prompt-history",
                                        &format!("回滚提示历史失败：{save_error}"),
                                    );
                                }
                            }
                            app.prompt_history_index = None;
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
