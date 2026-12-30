//! 反馈中心动作（W2-10 / AC-P1-11, H22）：登录门禁轮询、草稿、截图、后台提交、
//! 我的反馈列表/详情/补充与附件上传。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::app::feedback_view::{FeedbackLoginState, FeedbackTab};
use crate::app::*;
use crate::feedback::{
    AttachmentKind, FeedbackAgentModelContext, FeedbackDraftStore, FeedbackListQuery,
    FeedbackSubmitDraft, MAX_CONTACT_CHARS, MAX_DESCRIPTION_CHARS, MAX_SCREENSHOT_ATTACHMENTS,
    MAX_SUPPLEMENT_ATTACHMENTS, NIBI_ACCESS_TOKEN_KEY, SupplementAttachmentDraft,
    build_feedback_ticket_input, build_model_context, current_device_snapshot,
};
use crate::feedback_submit::{
    FeedbackSubmissionPhase, FeedbackSubmissionRequest, FeedbackSubmissionResult,
    prepare_screenshot_file, remaining_screenshot_slots, run_feedback_submission,
    submit_supplement, upload_log_archive_for_ticket,
};
use crate::http::CurlTransport;
use crate::paths::ShellPaths;

#[derive(Debug, Clone)]
pub(super) enum FeedbackTaskEvent {
    Phase(FeedbackSubmissionPhase),
    Finished(FeedbackSubmissionResult),
}

fn feedback_login_now() -> bool {
    crate::credentials::load_credential(NIBI_ACCESS_TOKEN_KEY)
        .ok()
        .flatten()
        .is_some_and(|token| !token.trim().is_empty())
}

fn guess_content_type(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png".to_owned()
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg".to_owned()
    } else if lower.ends_with(".gif") {
        "image/gif".to_owned()
    } else if lower.ends_with(".webp") {
        "image/webp".to_owned()
    } else if lower.ends_with(".bmp") {
        "image/bmp".to_owned()
    } else if lower.ends_with(".zip") {
        "application/zip".to_owned()
    } else if lower.ends_with(".json") {
        "application/json".to_owned()
    } else if lower.ends_with(".txt") || lower.ends_with(".log") {
        "text/plain".to_owned()
    } else {
        "application/octet-stream".to_owned()
    }
}

fn set_textarea_text(
    input: &Entity<TextareaState>,
    text: impl Into<String>,
    window_handle: gpui_kit::AnyWindowHandle,
    cx: &mut gpui_kit::App,
) {
    let input = input.clone();
    let text = text.into();
    let _ = window_handle.update(cx, |_, window, cx| {
        input.update(cx, |state, cx| state.set_value(text, window, cx));
    });
}

impl NibiDesktopApp {
    pub(in crate::app) fn feedback_form_changed(&mut self, cx: &mut Context<Self>) {
        let _ = self.collect_feedback_draft(cx);
        if self.feedback_center.submitting {
            cx.notify();
            return;
        }
        self.feedback_center.draft_save_generation =
            self.feedback_center.draft_save_generation.wrapping_add(1);
        let generation = self.feedback_center.draft_save_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if !app.feedback_center.open
                    || app.feedback_center.draft_save_generation != generation
                    || app.feedback_center.submitting
                {
                    return;
                }
                let draft = app.collect_feedback_draft(cx);
                if let Some(paths) = ShellPaths::resolve() {
                    let store = FeedbackDraftStore::new(paths.config_dir());
                    if let Err(error) = store.save_text_only(&draft) {
                        crate::logging::warn("feedback", &format!("保存反馈草稿失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn collect_feedback_draft(&mut self, cx: &mut Context<Self>) -> FeedbackSubmitDraft {
        let description = self
            .feedback_center
            .description_input
            .read(cx)
            .value()
            .to_string();
        let contact = self
            .feedback_center
            .contact_input
            .read(cx)
            .value()
            .to_string();
        self.feedback_center.draft.description = description;
        self.feedback_center.draft.contact = contact;
        self.feedback_center.draft.clone()
    }

    fn persist_feedback_draft_full(&mut self, cx: &mut Context<Self>) {
        let draft = self.collect_feedback_draft(cx);
        let Some(paths) = ShellPaths::resolve() else {
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        cx.spawn(async move |_this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { FeedbackDraftStore::new(&config_dir).save(&draft) })
                .await;
            if let Err(error) = result {
                crate::logging::warn("feedback", &format!("保存反馈草稿失败：{error}"));
            }
        })
        .detach();
    }

    pub(in crate::app) fn open_feedback_center(&mut self, cx: &mut Context<Self>) {
        self.feedback_center.open = true;
        self.feedback_center.tab = FeedbackTab::Submit;
        self.feedback_center.error = None;
        self.feedback_center.notice = None;
        self.feedback_center.selected_ticket_id = None;
        self.feedback_center.detail = None;
        self.feedback_center.detail_error = None;
        self.feedback_center.detail_loading = false;
        self.feedback_center.supplement_attachments.clear();
        self.feedback_center.supplement_error = None;
        if !self.feedback_center.submitting {
            self.feedback_center.submission_progress = None;
            self.feedback_center.submission_result = None;
            self.feedback_center.submission_ticket_id = None;
        }
        let draft = ShellPaths::resolve()
            .and_then(|paths| FeedbackDraftStore::new(paths.config_dir()).load())
            .unwrap_or_default();
        self.feedback_center.draft = draft.clone();
        let handle = self.window_handle;
        set_textarea_text(
            &self.feedback_center.description_input,
            draft.description.clone(),
            handle,
            cx,
        );
        set_textarea_text(
            &self.feedback_center.contact_input,
            draft.contact.clone(),
            handle,
            cx,
        );
        set_textarea_text(&self.feedback_center.comment_input, "", handle, cx);
        if crate::feedback::has_custom_feedback_endpoint() {
            self.start_feedback_login_poll(cx);
        } else {
            self.feedback_center.login_state = FeedbackLoginState::LoggedOut;
        }
        cx.notify();
    }

    /// 开源默认本地闭环：一键打包脱敏后的本地诊断日志压缩包（不发任何网络请求）。
    pub(in crate::app) fn export_local_feedback_bundle(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.exporting_local_bundle {
            return;
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        let cli_root = paths.cli_root();
        let storage_root = paths.storage_root().to_path_buf();
        let output_root = crate::feedback::feedback_root_dir(&config_dir).join("exports");
        let now_ms = i64::try_from(now_millis()).unwrap_or(i64::MAX);
        self.feedback_center.exporting_local_bundle = true;
        self.feedback_center.error = None;
        self.feedback_center.notice = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::feedback_archive::prepare_feedback_log_archive(
                        &config_dir,
                        &cli_root,
                        &storage_root,
                        &output_root,
                        true,
                        now_ms,
                        None,
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.feedback_center.exporting_local_bundle = false;
                match result {
                    Ok(prepared) => {
                        let path_text = prepared.path.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(path_text.clone()));
                        app.feedback_center.exported_bundle_path = Some(path_text);
                        app.feedback_center.error = None;
                        app.feedback_center.notice =
                            Some("已导出本地脱敏诊断包，并复制文件路径。".to_owned());
                    }
                    Err(error) => {
                        app.feedback_center.error = Some(format!("导出诊断包失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// 打开公开 GitHub Issues 报告页（仅附带版本号与系统架构模板）。
    pub(in crate::app) fn open_github_issue_reporter(&mut self, cx: &mut Context<Self>) {
        let url = crate::feedback::build_github_issue_url(
            crate::about::product_version(),
            std::env::consts::OS,
            std::env::consts::ARCH,
        );
        match account::open_url(&url) {
            Ok(()) => {
                self.feedback_center.error = None;
                self.feedback_center.notice = Some("已在浏览器打开 GitHub Issues。".to_owned());
            }
            Err(error) => {
                self.feedback_center.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn reveal_exported_feedback_bundle(
        &mut self,
        path: String,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = crate::platform::reveal_in_file_manager(std::path::Path::new(&path)) {
            self.feedback_center.error = Some(format!("打开诊断包目录失败：{error}"));
        } else {
            self.feedback_center.error = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn close_feedback_center(&mut self, cx: &mut Context<Self>) {
        self.feedback_center.open = false;
        self.feedback_center.login_generation =
            self.feedback_center.login_generation.wrapping_add(1);
        cx.notify();
    }

    fn start_feedback_login_poll(&mut self, cx: &mut Context<Self>) {
        self.feedback_center.login_generation =
            self.feedback_center.login_generation.wrapping_add(1);
        let generation = self.feedback_center.login_generation;
        self.feedback_center.login_state = FeedbackLoginState::Checking;
        cx.spawn(async move |this, cx| {
            loop {
                let logged_in = cx
                    .background_executor()
                    .spawn(async move { feedback_login_now() })
                    .await;
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let keep_polling = entity.update(cx, |app, cx| {
                    if !app.feedback_center.open
                        || app.feedback_center.login_generation != generation
                    {
                        return false;
                    }
                    let previous = app.feedback_center.login_state;
                    let next = if logged_in {
                        FeedbackLoginState::LoggedIn
                    } else {
                        FeedbackLoginState::LoggedOut
                    };
                    app.feedback_center.login_state = next;
                    if logged_in {
                        if previous != FeedbackLoginState::LoggedIn {
                            app.on_feedback_logged_in(cx);
                        }
                        return false;
                    }
                    if previous == FeedbackLoginState::LoggedIn {
                        app.feedback_center.tickets_loaded = false;
                    }
                    cx.notify();
                    true
                });
                if !keep_polling {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    fn on_feedback_logged_in(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.tab == FeedbackTab::Tickets && !self.feedback_center.tickets_loaded
        {
            self.refresh_feedback_tickets(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn switch_feedback_tab(&mut self, tab: FeedbackTab, cx: &mut Context<Self>) {
        self.feedback_center.tab = tab;
        self.feedback_center.error = None;
        self.feedback_center.notice = None;
        if tab == FeedbackTab::Tickets
            && self.feedback_center.login_state == FeedbackLoginState::LoggedIn
            && !self.feedback_center.tickets_loaded
        {
            self.refresh_feedback_tickets(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_feedback_tickets(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.tickets_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        self.feedback_center.tickets_generation =
            self.feedback_center.tickets_generation.wrapping_add(1);
        let generation = self.feedback_center.tickets_generation;
        self.feedback_center.tickets_loading = true;
        self.feedback_center.tickets_loaded = true;
        self.feedback_center.tickets_error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let transport = CurlTransport;
                    let client = crate::feedback::FeedbackClient::new(&transport, &config_dir);
                    client.list(&FeedbackListQuery {
                        mine: Some(true),
                        status: None,
                        ticket_type: None,
                        offset: None,
                        limit: Some(50),
                    })
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.feedback_center.tickets_generation != generation {
                    return;
                }
                app.feedback_center.tickets_loading = false;
                match result {
                    Ok(result) => {
                        app.feedback_center.tickets = result.items;
                        app.feedback_center.tickets_error = None;
                    }
                    Err(error) => {
                        if error.is_login_required() {
                            app.feedback_center.login_state = FeedbackLoginState::LoggedOut;
                        }
                        app.feedback_center.tickets_error =
                            Some(format!("读取我的反馈失败：{}", error.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn fetch_feedback_detail(
        &mut self,
        ticket_id: String,
        clear_composer: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.detail_loading = false;
            self.feedback_center.detail_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        self.feedback_center.detail_generation =
            self.feedback_center.detail_generation.wrapping_add(1);
        let generation = self.feedback_center.detail_generation;
        self.feedback_center.detail_loading = true;
        self.feedback_center.detail_error = None;
        if clear_composer {
            self.feedback_center.supplement_attachments.clear();
            self.feedback_center.supplement_error = None;
            let handle = self.window_handle;
            set_textarea_text(&self.feedback_center.comment_input, "", handle, cx);
        }
        cx.spawn(async move |this, cx| {
            let ticket_for_call = ticket_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let transport = CurlTransport;
                    let client = crate::feedback::FeedbackClient::new(&transport, &config_dir);
                    client.get(&ticket_for_call)
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                if app.feedback_center.detail_generation != generation {
                    return;
                }
                app.feedback_center.detail_loading = false;
                match result {
                    Ok(detail) => {
                        app.feedback_center.detail = Some(detail);
                        app.feedback_center.detail_error = None;
                    }
                    Err(error) => {
                        if error.is_login_required() {
                            app.feedback_center.login_state = FeedbackLoginState::LoggedOut;
                        }
                        app.feedback_center.detail = None;
                        app.feedback_center.detail_error =
                            Some(format!("读取反馈详情失败：{}", error.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn open_feedback_ticket(
        &mut self,
        ticket_id: String,
        cx: &mut Context<Self>,
    ) {
        self.feedback_center.tab = FeedbackTab::Tickets;
        self.feedback_center.selected_ticket_id = Some(ticket_id.clone());
        self.feedback_center.detail = None;
        self.feedback_center.error = None;
        self.fetch_feedback_detail(ticket_id, true, cx);
    }

    pub(in crate::app) fn refresh_feedback_detail(&mut self, cx: &mut Context<Self>) {
        let Some(ticket_id) = self.feedback_center.selected_ticket_id.clone() else {
            return;
        };
        self.fetch_feedback_detail(ticket_id, false, cx);
    }

    pub(in crate::app) fn back_feedback_tickets(&mut self, cx: &mut Context<Self>) {
        self.feedback_center.selected_ticket_id = None;
        self.feedback_center.detail = None;
        self.feedback_center.detail_error = None;
        self.feedback_center.detail_loading = false;
        self.feedback_center.detail_generation =
            self.feedback_center.detail_generation.wrapping_add(1);
        self.feedback_center.supplement_attachments.clear();
        self.feedback_center.supplement_error = None;
        let handle = self.window_handle;
        set_textarea_text(&self.feedback_center.comment_input, "", handle, cx);
        cx.notify();
    }

    pub(in crate::app) fn copy_feedback_ticket_id(&mut self, id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(id));
        self.feedback_center.notice = Some("已复制 issue 编号。".to_owned());
        cx.notify();
    }

    pub(in crate::app) fn open_feedback_url(&mut self, url: String, cx: &mut Context<Self>) {
        match account::open_url(&url) {
            Ok(()) => {
                self.feedback_center.notice = Some("已打开附件链接。".to_owned());
                self.feedback_center.error = None;
            }
            Err(error) => {
                self.feedback_center.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_feedback_logs(&mut self, cx: &mut Context<Self>) {
        self.feedback_center.draft.include_logs = !self.feedback_center.draft.include_logs;
        if !self.feedback_center.submitting {
            self.persist_feedback_draft_full(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn pick_feedback_screenshots(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.screenshot_busy || self.feedback_center.submitting {
            return;
        }
        let remaining = remaining_screenshot_slots(self.feedback_center.draft.screenshots.len());
        if remaining == 0 {
            self.feedback_center.error =
                Some(format!("最多添加 {MAX_SCREENSHOT_ATTACHMENTS} 张截图。"));
            cx.notify();
            return;
        }
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif", "bmp"])
            .pick_files()
        else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let truncated = paths.len() > remaining;
        let selected: Vec<PathBuf> = paths.into_iter().take(remaining).collect();
        self.feedback_center.screenshot_busy = true;
        self.feedback_center.error = if truncated {
            Some(format!(
                "最多添加 {MAX_SCREENSHOT_ATTACHMENTS} 张截图，已忽略多余文件。"
            ))
        } else {
            None
        };
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    selected
                        .into_iter()
                        .map(|path| prepare_screenshot_file(&path))
                        .collect::<Vec<_>>()
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.feedback_center.screenshot_busy = false;
                let mut first_error = None;
                for result in results {
                    match result {
                        Ok(draft) => {
                            if app.feedback_center.draft.screenshots.len()
                                < MAX_SCREENSHOT_ATTACHMENTS
                            {
                                app.feedback_center.draft.screenshots.push(draft);
                            }
                        }
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
                if let Some(error) = first_error {
                    app.feedback_center.error = Some(error);
                }
                app.persist_feedback_draft_full(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn remove_feedback_screenshot(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if self.feedback_center.submitting {
            return;
        }
        if index < self.feedback_center.draft.screenshots.len() {
            self.feedback_center.draft.screenshots.remove(index);
            self.persist_feedback_draft_full(cx);
        }
        cx.notify();
    }

    fn feedback_model_context(&self) -> FeedbackAgentModelContext {
        let options: Vec<(String, String)> = self
            .models
            .iter()
            .map(|option| {
                (
                    format!("{}/{}", option.provider, option.model),
                    format!("{} / {}", option.provider_name, option.model),
                )
            })
            .collect();
        let current = if self.draft_mode {
            self.draft_model
                .as_ref()
                .map(|option| format!("{}/{}", option.provider, option.model))
                .unwrap_or_default()
        } else {
            let provider = self.conversation_state.provider().trim();
            let model = self.conversation_state.model().trim();
            if provider.is_empty() || model.is_empty() {
                String::new()
            } else {
                format!("{provider}/{model}")
            }
        };
        build_model_context(
            (!current.trim().is_empty()).then_some(current.as_str()),
            &options,
        )
    }

    fn clear_feedback_draft_after_success(&mut self, cx: &mut Context<Self>) {
        let contact = self
            .feedback_center
            .contact_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if let Some(paths) = ShellPaths::resolve() {
            let store = FeedbackDraftStore::new(paths.config_dir());
            let _ = store.clear();
            if !contact.is_empty() {
                let _ = store.save_contact_preference(&contact);
            }
        }
        let handle = self.window_handle;
        set_textarea_text(&self.feedback_center.description_input, "", handle, cx);
        self.feedback_center.draft = FeedbackSubmitDraft {
            contact,
            ..FeedbackSubmitDraft::default()
        };
    }

    pub(in crate::app) fn start_feedback_submission(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.submitting {
            return;
        }
        if self.feedback_center.login_state != FeedbackLoginState::LoggedIn {
            self.feedback_center.login_state = FeedbackLoginState::LoggedOut;
            self.feedback_center.error =
                Some(crate::feedback::FEEDBACK_LOGIN_REQUIRED_MESSAGE.to_owned());
            cx.notify();
            return;
        }
        let description = self
            .feedback_center
            .description_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let contact = self
            .feedback_center
            .contact_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if description.is_empty() {
            self.feedback_center.error = Some("请填写问题描述。".to_owned());
            cx.notify();
            return;
        }
        if description.chars().count() > MAX_DESCRIPTION_CHARS {
            self.feedback_center.error = Some(format!("问题描述最多 {MAX_DESCRIPTION_CHARS} 字。"));
            cx.notify();
            return;
        }
        if contact.chars().count() > MAX_CONTACT_CHARS {
            self.feedback_center.error = Some(format!("联系方式最多 {MAX_CONTACT_CHARS} 字。"));
            cx.notify();
            return;
        }
        let draft = self.collect_feedback_draft(cx);
        if let Some(paths) = ShellPaths::resolve() {
            let _ = FeedbackDraftStore::new(paths.config_dir()).save(&draft);
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let model_context = self.feedback_model_context();
        // feedback.rs::build_feedback_ticket_input 仅接受 zh-CN/en-US（其余会落到 zh-CN），
        // 因此按 locale.ts 契约先用 to_zh_or_en_locale 映射，避免非中文语种被误标为中文工单。
        let locale = crate::i18n::to_zh_or_en_locale(self.locale).key();
        let ticket_input = build_feedback_ticket_input(
            draft.title.as_deref(),
            &description,
            &contact,
            draft.ticket_type,
            draft.severity,
            draft.module,
            &model_context,
            locale,
            current_device_snapshot(),
        );
        let screenshots = draft.screenshots.clone();
        let include_logs = draft.include_logs;
        let auto_close = include_logs || !screenshots.is_empty();
        let operation_id = format!(
            "feedback-create-{}-{}",
            now_millis(),
            self.feedback_center.submission_generation.wrapping_add(1)
        );
        let request = FeedbackSubmissionRequest {
            ticket_input,
            screenshots,
            include_logs,
            operation_id,
        };
        let config_dir = paths.config_dir().to_path_buf();
        let cli_root = paths.cli_root();
        let storage_root = paths.storage_root().to_path_buf();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        self.feedback_center.submitting = true;
        self.feedback_center.submission_generation =
            self.feedback_center.submission_generation.wrapping_add(1);
        let generation = self.feedback_center.submission_generation;
        self.feedback_center.submission_cancel = Some(cancel);
        self.feedback_center.submission_progress = Some(FeedbackSubmissionPhase::Connecting);
        self.feedback_center.submission_ticket_id = None;
        self.feedback_center.submission_result = None;
        self.feedback_center.submission_auto_close = auto_close;
        self.feedback_center.error = None;
        self.feedback_center.notice = None;
        let (sender, receiver) = smol::channel::unbounded::<FeedbackTaskEvent>();
        let phase_sender = sender.clone();
        let spawn_result = std::thread::Builder::new()
            .name("nibi-feedback-submit".to_owned())
            .spawn(move || {
                let transport = CurlTransport;
                let client = crate::feedback::FeedbackClient::new(&transport, &config_dir);
                let mut on_progress = |phase: FeedbackSubmissionPhase| {
                    let _ = phase_sender.try_send(FeedbackTaskEvent::Phase(phase));
                };
                let result = run_feedback_submission(
                    &client,
                    &request,
                    &config_dir,
                    &cli_root,
                    &storage_root,
                    thread_cancel.as_ref(),
                    &mut on_progress,
                );
                let _ = sender.try_send(FeedbackTaskEvent::Finished(result));
            });
        if let Err(error) = spawn_result {
            self.feedback_center.submitting = false;
            self.feedback_center.submission_cancel = None;
            self.feedback_center.error = Some(format!("启动反馈提交失败：{error}"));
            cx.notify();
            return;
        }
        self.start_feedback_event_pump(receiver, generation, cx);
        cx.notify();
    }

    pub(in crate::app) fn retry_feedback_log_upload(
        &mut self,
        ticket_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.feedback_center.submitting {
            return;
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        let cli_root = paths.cli_root();
        let storage_root = paths.storage_root().to_path_buf();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        self.feedback_center.submitting = true;
        self.feedback_center.submission_generation =
            self.feedback_center.submission_generation.wrapping_add(1);
        let generation = self.feedback_center.submission_generation;
        self.feedback_center.submission_cancel = Some(cancel);
        self.feedback_center.submission_progress = Some(FeedbackSubmissionPhase::ExportingLogs);
        self.feedback_center.submission_result = None;
        self.feedback_center.submission_auto_close = false;
        self.feedback_center.error = None;
        self.feedback_center.notice = None;
        let (sender, receiver) = smol::channel::unbounded::<FeedbackTaskEvent>();
        let phase_sender = sender.clone();
        let ticket_for_thread = ticket_id.clone();
        let spawn_result = std::thread::Builder::new()
            .name("nibi-feedback-log-retry".to_owned())
            .spawn(move || {
                let transport = CurlTransport;
                let client = crate::feedback::FeedbackClient::new(&transport, &config_dir);
                let mut on_progress = |phase: FeedbackSubmissionPhase| {
                    let _ = phase_sender.try_send(FeedbackTaskEvent::Phase(phase));
                };
                let result = match upload_log_archive_for_ticket(
                    &client,
                    &ticket_for_thread,
                    &config_dir,
                    &cli_root,
                    &storage_root,
                    thread_cancel.as_ref(),
                    &mut on_progress,
                ) {
                    Ok(_) => FeedbackSubmissionResult::Success {
                        ticket_id: ticket_for_thread,
                    },
                    Err(error) if error.is_canceled() => FeedbackSubmissionResult::Canceled,
                    Err(error) => FeedbackSubmissionResult::Failed {
                        ticket_id: Some(ticket_for_thread),
                        message: error.message,
                    },
                };
                let _ = sender.try_send(FeedbackTaskEvent::Finished(result));
            });
        if let Err(error) = spawn_result {
            self.feedback_center.submitting = false;
            self.feedback_center.submission_cancel = None;
            self.feedback_center.error = Some(format!("启动日志上传失败：{error}"));
            cx.notify();
            return;
        }
        self.start_feedback_event_pump(receiver, generation, cx);
        cx.notify();
    }

    fn start_feedback_event_pump(
        &mut self,
        receiver: smol::channel::Receiver<FeedbackTaskEvent>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let Some(entity) = this.upgrade() else {
                    break;
                };
                let mut finished = false;
                entity.update(cx, |app, cx| {
                    if app.feedback_center.submission_generation != generation {
                        return;
                    }
                    match event {
                        FeedbackTaskEvent::Phase(phase) => {
                            if let FeedbackSubmissionPhase::TicketCreated { ticket_id } = &phase {
                                app.feedback_center.submission_ticket_id = Some(ticket_id.clone());
                                if app.feedback_center.submission_auto_close
                                    && app.feedback_center.open
                                {
                                    app.feedback_center.open = false;
                                    app.feedback_center.login_generation =
                                        app.feedback_center.login_generation.wrapping_add(1);
                                    app.status_notice =
                                        Some("反馈已创建，正在后台上传截图/日志…".to_owned());
                                }
                            }
                            app.feedback_center.submission_progress = Some(phase);
                            cx.notify();
                        }
                        FeedbackTaskEvent::Finished(result) => {
                            finished = true;
                            app.finish_feedback_submission(generation, result, cx);
                        }
                    }
                });
                if finished {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_feedback_submission(
        &mut self,
        generation: u64,
        result: FeedbackSubmissionResult,
        cx: &mut Context<Self>,
    ) {
        if self.feedback_center.submission_generation != generation {
            return;
        }
        self.feedback_center.submitting = false;
        self.feedback_center.submission_cancel = None;
        let zh = self.locale == crate::i18n::Locale::ZhCn;
        let mut refresh_and_select: Option<String> = None;
        match &result {
            FeedbackSubmissionResult::Success { ticket_id } => {
                self.feedback_center.submission_progress =
                    Some(FeedbackSubmissionPhase::Completed {
                        ticket_id: ticket_id.clone(),
                    });
                self.feedback_center.submission_result = Some(result.clone());
                let notice = if zh {
                    "反馈已提交，我们会尽快处理。".to_owned()
                } else {
                    "Feedback submitted. We will review it soon.".to_owned()
                };
                self.feedback_center.notice = Some(notice.clone());
                self.feedback_center.error = None;
                self.status_notice = Some(notice);
                self.clear_feedback_draft_after_success(cx);
                refresh_and_select = Some(ticket_id.clone());
            }
            FeedbackSubmissionResult::Partial { ticket_id, message } => {
                self.feedback_center.submission_result = Some(result.clone());
                self.feedback_center.notice = Some(message.clone());
                self.feedback_center.error = Some(message.clone());
                self.status_notice = Some(message.clone());
                refresh_and_select = Some(ticket_id.clone());
            }
            FeedbackSubmissionResult::Failed { ticket_id, message } => {
                self.feedback_center.submission_result = Some(result.clone());
                self.feedback_center.error = Some(message.clone());
                self.status_notice = Some(format!("反馈提交失败：{message}"));
                if let Some(ticket_id) = ticket_id {
                    refresh_and_select = Some(ticket_id.clone());
                }
            }
            FeedbackSubmissionResult::Canceled => {
                self.feedback_center.submission_result = Some(result.clone());
                let ticket_id = self.feedback_center.submission_ticket_id.clone();
                if ticket_id.is_some() {
                    self.feedback_center.notice = Some(if zh {
                        "工单已创建，后续上传已停止；可重试上传日志或在我的反馈中补充材料。"
                            .to_owned()
                    } else {
                        "Ticket created, upload stopped. Retry log upload or add information in My feedback.".to_owned()
                    });
                } else {
                    self.feedback_center.notice = Some(if zh {
                        "反馈提交已取消。".to_owned()
                    } else {
                        "Feedback submission canceled.".to_owned()
                    });
                }
            }
        }
        if self.feedback_center.open
            && let Some(ticket_id) = refresh_and_select
        {
            self.feedback_center.tab = FeedbackTab::Tickets;
            self.feedback_center.tickets_loaded = false;
            self.refresh_feedback_tickets(cx);
            self.open_feedback_ticket(ticket_id, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn cancel_feedback_submission(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.feedback_center.submission_cancel.as_ref() {
            cancel.store(true, Ordering::SeqCst);
            self.feedback_center.notice = Some(if self.locale == crate::i18n::Locale::ZhCn {
                "已请求取消，等待当前网络请求返回…".to_owned()
            } else {
                "Cancellation requested; waiting for the in-flight request…".to_owned()
            });
            cx.notify();
        }
    }

    pub(in crate::app) fn pick_feedback_supplement_attachments(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.supplement_busy {
            return;
        }
        let remaining = MAX_SUPPLEMENT_ATTACHMENTS
            .saturating_sub(self.feedback_center.supplement_attachments.len());
        if remaining == 0 {
            self.feedback_center.supplement_error =
                Some(format!("最多添加 {MAX_SUPPLEMENT_ATTACHMENTS} 个附件。"));
            cx.notify();
            return;
        }
        let Some(paths) = rfd::FileDialog::new().pick_files() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let truncated = paths.len() > remaining;
        let selected: Vec<PathBuf> = paths.into_iter().take(remaining).collect();
        self.feedback_center.supplement_error = if truncated {
            Some(format!(
                "最多添加 {MAX_SUPPLEMENT_ATTACHMENTS} 个附件，已忽略多余文件。"
            ))
        } else {
            None
        };
        self.feedback_center.supplement_busy = true;
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    selected
                        .into_iter()
                        .map(|path| {
                            let filename = path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("attachment")
                                .to_owned();
                            let content_type = guess_content_type(&filename);
                            let kind = if content_type.starts_with("image/") {
                                AttachmentKind::Image
                            } else {
                                AttachmentKind::Other
                            };
                            let metadata = std::fs::metadata(&path)
                                .map_err(|error| format!("读取附件失败：{error}"))?;
                            if !metadata.is_file() {
                                return Err(format!("{filename} 不是文件"));
                            }
                            let max_bytes = if kind == AttachmentKind::Image {
                                crate::feedback::MAX_IMAGE_ATTACHMENT_BYTES
                            } else {
                                crate::feedback::MAX_OTHER_ATTACHMENT_BYTES
                            };
                            if metadata.len() > max_bytes {
                                return Err(format!(
                                    "{filename} 超过 {} MB，暂时不能上传。",
                                    max_bytes / 1024 / 1024
                                ));
                            }
                            let data = std::fs::read(&path)
                                .map_err(|error| format!("读取 {filename} 失败：{error}"))?;
                            let size = data.len() as u64;
                            Ok(SupplementAttachmentDraft {
                                id: format!("att-{size}-{}", path.display()),
                                filename,
                                content_type,
                                data,
                                size,
                                kind,
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.feedback_center.supplement_busy = false;
                let mut first_error = None;
                for result in results {
                    match result {
                        Ok(attachment) => {
                            if app.feedback_center.supplement_attachments.len()
                                < MAX_SUPPLEMENT_ATTACHMENTS
                            {
                                app.feedback_center.supplement_attachments.push(attachment);
                            }
                        }
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    }
                }
                if let Some(error) = first_error {
                    app.feedback_center.supplement_error = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn remove_feedback_supplement_attachment(
        &mut self,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if self.feedback_center.supplement_busy {
            return;
        }
        if index < self.feedback_center.supplement_attachments.len() {
            self.feedback_center.supplement_attachments.remove(index);
        }
        cx.notify();
    }

    pub(in crate::app) fn submit_feedback_supplement(&mut self, cx: &mut Context<Self>) {
        if self.feedback_center.supplement_busy {
            return;
        }
        let Some(ticket_id) = self.feedback_center.selected_ticket_id.clone() else {
            return;
        };
        let comment = self
            .feedback_center
            .comment_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let attachments = self.feedback_center.supplement_attachments.clone();
        if comment.is_empty() && attachments.is_empty() {
            self.feedback_center.supplement_error = Some("请填写补充内容或添加附件。".to_owned());
            cx.notify();
            return;
        }
        let Some(paths) = ShellPaths::resolve() else {
            self.feedback_center.supplement_error =
                Some("无法解析用户目录（HOME/USERPROFILE 未设置）。".to_owned());
            cx.notify();
            return;
        };
        let config_dir = paths.config_dir().to_path_buf();
        self.feedback_center.supplement_busy = true;
        self.feedback_center.supplement_error = None;
        cx.spawn(async move |this, cx| {
            let ticket_for_call = ticket_id.clone();
            let comment_for_call = comment.clone();
            let attachments_for_call = attachments.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let transport = CurlTransport;
                    let client = crate::feedback::FeedbackClient::new(&transport, &config_dir);
                    let cancel = AtomicBool::new(false);
                    submit_supplement(
                        &client,
                        &ticket_for_call,
                        &comment_for_call,
                        &attachments_for_call,
                        &cancel,
                        &mut |_, _, _| {},
                    )
                })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.feedback_center.supplement_busy = false;
                match result {
                    Ok(_) => {
                        app.feedback_center.supplement_attachments.clear();
                        let handle = app.window_handle;
                        set_textarea_text(&app.feedback_center.comment_input, "", handle, cx);
                        app.feedback_center.supplement_error = None;
                        app.feedback_center.notice = Some("已发送补充信息。".to_owned());
                        app.refresh_feedback_detail(cx);
                    }
                    Err(error) => {
                        if error.is_login_required() {
                            app.feedback_center.login_state = FeedbackLoginState::LoggedOut;
                        }
                        app.feedback_center.supplement_error =
                            Some(format!("发送补充失败：{}", error.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
