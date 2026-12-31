//! 反馈提交工作流（W2-10 / AC-P1-11, H22）：截图本地压缩、后台提交状态机
//! （创建工单 → 逐张截图 → 完整日志归档/上传）、补充信息与附件、失败评论兜底。
//!
//! 对应旧 `packages/ui/src/feedback/{FeedbackScreenshotPicker,feedbackSubmissionJob,
//! FeedbackSupplementComposer}.ts`。所有网络与归档操作都在调用方后台线程执行，
//! 进度通过回调上报；取消标志只能在阶段边界生效（curl 进行中的单个请求不中断）。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use image::DynamicImage;
use image::codecs::jpeg::JpegEncoder;

use crate::feedback::{
    AttachmentKind, CreateFeedbackInput, CreateTicketOptions, FEEDBACK_LOGIN_REQUIRED_MESSAGE,
    FeedbackAttachment, FeedbackClient, FeedbackComment, FeedbackError, FeedbackTicketStore,
    MAX_IMAGE_ATTACHMENT_BYTES, MAX_SCREENSHOT_ATTACHMENTS, MAX_SCREENSHOT_OUTPUT_BYTES,
    MAX_SCREENSHOT_SOURCE_BYTES, MAX_SUPPLEMENT_ATTACHMENTS, ScreenshotAttachmentDraft,
    SupplementAttachmentDraft, feedback_root_dir,
};
use crate::feedback_archive::{cleanup_prepared_archive, prepare_feedback_log_archive};
use crate::logging::redact_feedback_text;

pub const SCREENSHOT_MAX_DIMENSION: u32 = 2048;
pub const SCREENSHOT_JPEG_QUALITIES: [u8; 5] = [90, 80, 70, 60, 50];
pub const SCREENSHOT_SHRINK_ATTEMPTS: usize = 5;
pub const SUBMISSION_NETWORK_ERROR_DETAIL: &str =
    "无法连接反馈服务，请检查网络、VPN 或代理设置后重试。";
pub const SUBMISSION_POST_CREATE_NETWORK_ERROR_DETAIL: &str =
    "反馈已创建，但后续材料上传失败。请打开已创建的反馈补充材料，不要重复提交。";
pub const SUBMISSION_PARTIAL_SCREENSHOT_DETAIL: &str =
    "部分截图上传失败，已创建反馈。请打开该反馈补充截图。";
pub const SUBMISSION_LOG_FAILURE_COMMENT_PREFIX: &str =
    "系统提示：完整日志自动上传失败，请必要时让用户手动导出日志。错误：";
pub const SUBMISSION_SCREENSHOT_FAILURE_COMMENT_PREFIX: &str = "系统提示：部分截图上传失败：";

// ── 截图本地压缩 ────────────────────────────────────────────────────────────

pub fn validate_screenshot_source_size(size: u64) -> Result<(), String> {
    if size > MAX_SCREENSHOT_SOURCE_BYTES {
        Err("截图原图超过 20 MB，请先裁剪或压缩后再添加。".to_owned())
    } else {
        Ok(())
    }
}

fn jpeg_filename(name: &str) -> String {
    let base = name.trim();
    let stem = match base.rfind('.') {
        Some(index) if index > 0 && index + 1 < base.len() => &base[..index],
        _ => base,
    };
    let stem = stem.trim();
    if stem.is_empty() {
        "screenshot.jpg".to_owned()
    } else {
        format!("{stem}.jpg")
    }
}

/// 对齐旧 `readScreenshotDraft`：最长边 2048，JPEG 质量 0.9→0.5，仍超 5 MiB
/// 则每次缩小 20% 重试（最多 5 轮）；源文件上限 20 MiB，输出上限 5 MiB。
pub fn prepare_screenshot_from_bytes(
    filename: &str,
    data: &[u8],
) -> Result<ScreenshotAttachmentDraft, String> {
    validate_screenshot_source_size(data.len() as u64)?;
    if data.is_empty() {
        return Err("截图文件为空".to_owned());
    }
    let decoded =
        image::load_from_memory(data).map_err(|error| format!("截图解码失败：{error}"))?;
    let mut width = decoded.width().max(1);
    let mut height = decoded.height().max(1);
    if width > height && width > SCREENSHOT_MAX_DIMENSION {
        let scale = SCREENSHOT_MAX_DIMENSION as f64 / width as f64;
        width = ((width as f64 * scale).round() as u32).max(1);
        height = ((height as f64 * scale).round() as u32).max(1);
    } else if height >= width && height > SCREENSHOT_MAX_DIMENSION {
        let scale = SCREENSHOT_MAX_DIMENSION as f64 / height as f64;
        width = ((width as f64 * scale).round() as u32).max(1);
        height = ((height as f64 * scale).round() as u32).max(1);
    }
    let mut attempt = 0usize;
    loop {
        let resized = if decoded.width() == width && decoded.height() == height {
            decoded.clone()
        } else {
            let rgba = decoded.to_rgba8();
            DynamicImage::ImageRgba8(image::imageops::resize(
                &rgba,
                width,
                height,
                image::imageops::FilterType::Triangle,
            ))
        };
        let rgb = resized.to_rgb8();
        for quality in SCREENSHOT_JPEG_QUALITIES {
            let mut output = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut output, quality);
            if encoder.encode_image(&rgb).is_err() {
                continue;
            }
            if output.is_empty() || output.len() as u64 > MAX_SCREENSHOT_OUTPUT_BYTES {
                continue;
            }
            return Ok(ScreenshotAttachmentDraft::new(
                jpeg_filename(filename),
                "image/jpeg",
                output,
            ));
        }
        attempt += 1;
        if attempt >= SCREENSHOT_SHRINK_ATTEMPTS {
            return Err("截图压缩后仍超过 5 MB，请裁剪或降低清晰度后再添加。".to_owned());
        }
        width = ((width as f64 * 0.8).round() as u32).max(1);
        height = ((height as f64 * 0.8).round() as u32).max(1);
    }
}

pub fn prepare_screenshot_file(path: &Path) -> Result<ScreenshotAttachmentDraft, String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("读取截图失败：{error}"))?;
    if !metadata.is_file() {
        return Err("截图路径不是文件".to_owned());
    }
    validate_screenshot_source_size(metadata.len())?;
    let data = std::fs::read(path).map_err(|error| format!("读取截图失败：{error}"))?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("screenshot");
    prepare_screenshot_from_bytes(filename, &data)
}

/// 校验追加截图的剩余额度（旧表单单次最多 5 张）。
pub fn remaining_screenshot_slots(current: usize) -> usize {
    MAX_SCREENSHOT_ATTACHMENTS.saturating_sub(current)
}

// ── 提交工作流 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackSubmissionPhase {
    Connecting,
    TicketCreated {
        ticket_id: String,
    },
    UploadingScreenshot {
        index: usize,
        total: usize,
        filename: String,
        size: u64,
    },
    ScreenshotFailed {
        filename: String,
        error: String,
    },
    ExportingLogs,
    UploadingLog {
        size: u64,
    },
    LogUploaded {
        size: u64,
    },
    Completed {
        ticket_id: String,
    },
    Failed {
        message: String,
    },
    Canceled,
}

impl FeedbackSubmissionPhase {
    pub fn label_zh(&self) -> String {
        match self {
            Self::Connecting => "正在连接反馈服务".to_owned(),
            Self::TicketCreated { ticket_id } => format!("工单已创建：{ticket_id}"),
            Self::UploadingScreenshot {
                index,
                total,
                filename,
                ..
            } => format!("正在上传截图 {index}/{total}：{filename}"),
            Self::ScreenshotFailed { filename, .. } => format!("截图上传失败：{filename}"),
            Self::ExportingLogs => "正在导出完整日志".to_owned(),
            Self::UploadingLog { .. } => "正在上传完整日志".to_owned(),
            Self::LogUploaded { .. } => "日志上传成功".to_owned(),
            Self::Completed { .. } => "反馈已提交".to_owned(),
            Self::Failed { message } => message.clone(),
            Self::Canceled => "反馈提交已取消".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackSubmissionResult {
    Success {
        ticket_id: String,
    },
    Partial {
        ticket_id: String,
        message: String,
    },
    Canceled,
    Failed {
        ticket_id: Option<String>,
        message: String,
    },
}

impl FeedbackSubmissionResult {
    pub fn ticket_id(&self) -> Option<&str> {
        match self {
            Self::Success { ticket_id } | Self::Partial { ticket_id, .. } => Some(ticket_id),
            Self::Failed { ticket_id, .. } => ticket_id.as_deref(),
            Self::Canceled => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FeedbackSubmissionRequest {
    pub ticket_input: CreateFeedbackInput,
    pub screenshots: Vec<ScreenshotAttachmentDraft>,
    pub include_logs: bool,
    pub operation_id: String,
}

fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn friendly_error(error: &FeedbackError, ticket_created: bool) -> String {
    if error.is_login_required() {
        return FEEDBACK_LOGIN_REQUIRED_MESSAGE.to_owned();
    }
    if error.kind == "network" || error.kind == "http" && error.status == Some(0) {
        return if ticket_created {
            SUBMISSION_POST_CREATE_NETWORK_ERROR_DETAIL.to_owned()
        } else {
            SUBMISSION_NETWORK_ERROR_DETAIL.to_owned()
        };
    }
    error.message.clone()
}

/// 上传完整日志归档到已有工单；调用方负责在成功后刷新详情。归档文件总是清理。
pub fn upload_log_archive_for_ticket(
    client: &FeedbackClient<'_>,
    ticket_id: &str,
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(FeedbackSubmissionPhase),
) -> Result<FeedbackAttachment, FeedbackError> {
    if cancel.load(Ordering::SeqCst) {
        return Err(FeedbackError::canceled());
    }
    progress(FeedbackSubmissionPhase::ExportingLogs);
    let output_root = feedback_root_dir(config_dir).join("logs");
    let archive = prepare_feedback_log_archive(
        config_dir,
        cli_root,
        storage_root,
        &output_root,
        true,
        unix_ms_now(),
        None,
    )
    .map_err(|message| FeedbackError::new("archive", message))?;
    let result = (|| {
        if cancel.load(Ordering::SeqCst) {
            return Err(FeedbackError::canceled());
        }
        let data = std::fs::read(&archive.path)
            .map_err(|error| FeedbackError::new("archive", format!("读取日志归档失败：{error}")))?;
        let filename = archive
            .path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("nibi-diagnostic-logs.zip");
        progress(FeedbackSubmissionPhase::UploadingLog { size: archive.size });
        let attachment = client.upload_file(
            ticket_id,
            AttachmentKind::Log,
            filename,
            "application/zip",
            &data,
            None,
            Some(cancel),
        )?;
        if cancel.load(Ordering::SeqCst) {
            return Err(FeedbackError::canceled());
        }
        progress(FeedbackSubmissionPhase::LogUploaded { size: archive.size });
        Ok(attachment)
    })();
    let _ = cleanup_prepared_archive(&archive.path);
    result
}

/// 完整提交状态机：创建工单 → 逐张上传截图 → 可选完整日志归档上传。
/// 与旧后台 job 一致：截图失败写系统评论并最终标 Partial；日志失败写系统评论并返回 Failed，
/// 不降级成 compact 日志；创建后任何后续失败都保留 `ticket_id`。
#[allow(clippy::too_many_arguments)]
pub fn run_feedback_submission(
    client: &FeedbackClient<'_>,
    request: &FeedbackSubmissionRequest,
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(FeedbackSubmissionPhase),
) -> FeedbackSubmissionResult {
    if cancel.load(Ordering::SeqCst) {
        progress(FeedbackSubmissionPhase::Canceled);
        return FeedbackSubmissionResult::Canceled;
    }
    progress(FeedbackSubmissionPhase::Connecting);
    let create_options = CreateTicketOptions {
        idempotency_key: Some(request.operation_id.clone()),
    };
    let detail = match client.create(&request.ticket_input, &create_options, Some(cancel)) {
        Ok(detail) => detail,
        Err(error) if error.is_canceled() => {
            progress(FeedbackSubmissionPhase::Canceled);
            return FeedbackSubmissionResult::Canceled;
        }
        Err(error) => {
            let message = friendly_error(&error, false);
            progress(FeedbackSubmissionPhase::Failed {
                message: message.clone(),
            });
            return FeedbackSubmissionResult::Failed {
                ticket_id: None,
                message,
            };
        }
    };
    if cancel.load(Ordering::SeqCst) {
        progress(FeedbackSubmissionPhase::Canceled);
        return FeedbackSubmissionResult::Canceled;
    }
    let ticket_id = detail.summary.id.clone();
    let device_mid = client.device_mid();
    let store = FeedbackTicketStore::new(config_dir);
    let _ = store.record_detail(&device_mid, &detail);
    progress(FeedbackSubmissionPhase::TicketCreated {
        ticket_id: ticket_id.clone(),
    });

    let mut failed_screenshots: Vec<String> = Vec::new();
    let total_screenshots = request.screenshots.len();
    for (index, screenshot) in request.screenshots.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            progress(FeedbackSubmissionPhase::Canceled);
            return FeedbackSubmissionResult::Canceled;
        }
        progress(FeedbackSubmissionPhase::UploadingScreenshot {
            index: index + 1,
            total: total_screenshots,
            filename: screenshot.filename.clone(),
            size: screenshot.size,
        });
        let content_type = if screenshot.content_type.trim().is_empty() {
            "image/jpeg"
        } else {
            screenshot.content_type.as_str()
        };
        match client.upload_file(
            &ticket_id,
            AttachmentKind::Image,
            &screenshot.filename,
            content_type,
            &screenshot.data,
            None,
            Some(cancel),
        ) {
            Ok(_) => {}
            Err(error) if error.is_canceled() => {
                progress(FeedbackSubmissionPhase::Canceled);
                return FeedbackSubmissionResult::Canceled;
            }
            Err(error) => {
                progress(FeedbackSubmissionPhase::ScreenshotFailed {
                    filename: screenshot.filename.clone(),
                    error: error.message.clone(),
                });
                failed_screenshots.push(format!("{}: {}", screenshot.filename, error.message));
            }
        }
    }
    if !failed_screenshots.is_empty() {
        let _ = client.comment(
            &ticket_id,
            &format!(
                "{SUBMISSION_SCREENSHOT_FAILURE_COMMENT_PREFIX}{}",
                failed_screenshots.join("；")
            ),
        );
    }

    if request.include_logs {
        match upload_log_archive_for_ticket(
            client,
            &ticket_id,
            config_dir,
            cli_root,
            storage_root,
            cancel,
            progress,
        ) {
            Ok(_) => {}
            Err(error) if error.is_canceled() => {
                progress(FeedbackSubmissionPhase::Canceled);
                return FeedbackSubmissionResult::Canceled;
            }
            Err(error) => {
                let raw_message = error.message.clone();
                let comment = format!("{SUBMISSION_LOG_FAILURE_COMMENT_PREFIX}{raw_message}");
                let _ = client.comment(&ticket_id, &comment);
                let message = friendly_error(&error, true);
                progress(FeedbackSubmissionPhase::Failed {
                    message: message.clone(),
                });
                return FeedbackSubmissionResult::Failed {
                    ticket_id: Some(ticket_id),
                    message,
                };
            }
        }
    }
    if cancel.load(Ordering::SeqCst) {
        progress(FeedbackSubmissionPhase::Canceled);
        return FeedbackSubmissionResult::Canceled;
    }
    if !failed_screenshots.is_empty() {
        let message = SUBMISSION_PARTIAL_SCREENSHOT_DETAIL.to_owned();
        progress(FeedbackSubmissionPhase::Failed {
            message: message.clone(),
        });
        return FeedbackSubmissionResult::Partial { ticket_id, message };
    }
    progress(FeedbackSubmissionPhase::Completed {
        ticket_id: ticket_id.clone(),
    });
    FeedbackSubmissionResult::Success { ticket_id }
}

// ── 补充信息 ────────────────────────────────────────────────────────────────

pub fn validate_supplement_attachments(
    attachments: &[SupplementAttachmentDraft],
) -> Result<(), String> {
    if attachments.len() > MAX_SUPPLEMENT_ATTACHMENTS {
        return Err(format!("最多添加 {MAX_SUPPLEMENT_ATTACHMENTS} 个附件"));
    }
    for attachment in attachments {
        let max_bytes = match attachment.kind {
            AttachmentKind::Image => MAX_IMAGE_ATTACHMENT_BYTES,
            AttachmentKind::Log | AttachmentKind::Other => {
                crate::feedback::MAX_OTHER_ATTACHMENT_BYTES
            }
        };
        if attachment.size > max_bytes {
            return Err(format!(
                "{} 超过 {} MB，暂时不能上传。",
                attachment.filename,
                max_bytes / 1024 / 1024
            ));
        }
    }
    Ok(())
}

/// 补充评论 + 附件：先创建评论拿到 `message_id`（新反馈接口要求补充附件绑定到
/// 对应 message），再逐个上传附件；缺少 `message_id` 时拒绝上传，避免绑到工单初始内容。
pub fn submit_supplement(
    client: &FeedbackClient<'_>,
    ticket_id: &str,
    comment: &str,
    attachments: &[SupplementAttachmentDraft],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize, &str),
) -> Result<FeedbackComment, FeedbackError> {
    validate_supplement_attachments(attachments)
        .map_err(|message| FeedbackError::new("invalid", message))?;
    let trimmed = comment.trim();
    if trimmed.is_empty() && attachments.is_empty() {
        return Err(FeedbackError::new("invalid", "请填写补充内容或添加附件"));
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(FeedbackError::canceled());
    }
    let body = if attachments.is_empty() {
        trimmed.to_owned()
    } else {
        let names: Vec<&str> = attachments
            .iter()
            .map(|attachment| attachment.filename.as_str())
            .collect();
        [trimmed.to_owned(), format!("附件：{}", names.join("、"))]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let body = redact_feedback_text(&body);
    let created = client.comment(ticket_id, &body)?;
    if !attachments.is_empty() && created.message_id.is_none() {
        return Err(FeedbackError::new("invalid", "Missing feedback message_id"));
    }
    let total = attachments.len();
    for (index, attachment) in attachments.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(FeedbackError::canceled());
        }
        progress(index + 1, total, &attachment.filename);
        client.upload_file(
            ticket_id,
            attachment.kind,
            &attachment.filename,
            &attachment.content_type,
            &attachment.data,
            created.message_id.as_deref(),
            Some(cancel),
        )?;
    }
    Ok(created)
}

/// 提交成功或部分成功后清空草稿（对齐旧 `onCompleted` 的 `clearFeedbackSubmitDraft`）。
pub fn clear_draft_after_success(
    draft_store: &crate::feedback::FeedbackDraftStore,
    result: &FeedbackSubmissionResult,
) {
    if matches!(
        result,
        FeedbackSubmissionResult::Success { .. } | FeedbackSubmissionResult::Partial { .. }
    ) {
        let _ = draft_store.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feedback::{
        CreateFeedbackInput, FeedbackClient, FeedbackDeviceInfo, FeedbackListQuery, Module,
        Severity, TicketType,
    };
    use crate::http::{HttpRequest, HttpResponse, HttpTransport};
    use image::ImageFormat;
    use serde_json::{Value, json};
    use std::collections::VecDeque;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct FakeTransport {
        requests: Mutex<Vec<HttpRequest>>,
        responses: Mutex<VecDeque<Result<HttpResponse, String>>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<HttpResponse, String>>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            }
        }

        fn requests(&self) -> Vec<HttpRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, request: &HttpRequest) -> Result<HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err("no fake response".to_owned()))
        }
    }

    fn json_response(status: u16, body: Value) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: serde_json::to_vec(&body).unwrap(),
        })
    }

    fn oss_response() -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"{\"code\":0}".to_vec(),
        })
    }

    fn credential_data(attachment_id: &str) -> Value {
        json!({
            "attachment_id": attachment_id,
            "max_size": 32 * 1024 * 1024,
            "callback": {"url": "https://cb.example/x", "body": "ok", "content_type": "application/json"},
            "oss": {
                "host": "https://bucket.oss.example/",
                "path": format!("feedback/{attachment_id}"),
                "policy": "cG9saWN5",
                "x_oss_signature": "sig",
                "x_oss_signature_version": "OSS4-HMAC-SHA256",
                "x_oss_credential": "cred",
                "x_oss_security_token": "sts",
                "x_oss_date": "2026-01-01T00:00:00Z"
            }
        })
    }

    fn temp_config(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-feedback-submit-{label}-{}-{nanos}",
            std::process::id()
        ));
        let config = root.join(".nibi").join("v2");
        fs::create_dir_all(&config).unwrap();
        config
    }

    fn test_root(config: &Path) -> PathBuf {
        config
            .parent()
            .and_then(Path::parent)
            .expect("test root")
            .to_path_buf()
    }

    fn sample_input() -> CreateFeedbackInput {
        CreateFeedbackInput {
            title: "无法登录".to_owned(),
            description: "原始反馈\n\n反馈类型: bug".to_owned(),
            ticket_type: TicketType::Bug,
            severity: Some(Severity::P2Medium),
            module: Some(Module::Other),
            framework: Some("nibi-agent".to_owned()),
            source: Some("desktop-app".to_owned()),
            reporter: None,
            device: Some(FeedbackDeviceInfo {
                app_version: Some("0.1.0".to_owned()),
                os_platform: Some("win32".to_owned()),
                os_arch: Some("x64".to_owned()),
                ..FeedbackDeviceInfo::default()
            }),
            contact: None,
            locale: Some("zh-CN".to_owned()),
        }
    }

    fn sample_request(include_logs: bool) -> FeedbackSubmissionRequest {
        FeedbackSubmissionRequest {
            ticket_input: sample_input(),
            screenshots: vec![ScreenshotAttachmentDraft::new(
                "shot.jpg",
                "image/jpeg",
                vec![1, 2, 3],
            )],
            include_logs,
            operation_id: "op-1".to_owned(),
        }
    }

    fn create_ok_response() -> Result<HttpResponse, String> {
        json_response(
            200,
            json!({"code": 0, "data": {"ticket_id": "fbk_1", "status": "submitted", "created_at": 1_700_000_000, "updated_at": 1_700_000_000}}),
        )
    }

    #[test]
    fn compresses_screenshot_to_jpeg_and_limits_dimensions() {
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let draft = prepare_screenshot_from_bytes("capture.png", &png).unwrap();
        assert_eq!(draft.filename, "capture.jpg");
        assert_eq!(draft.content_type, "image/jpeg");
        assert!(draft.data.starts_with(&[0xff, 0xd8]));
        assert!(draft.size <= MAX_SCREENSHOT_OUTPUT_BYTES);
        let decoded = image::load_from_memory(&draft.data).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (4, 4));
        assert!(validate_screenshot_source_size(MAX_SCREENSHOT_SOURCE_BYTES).is_ok());
        assert!(validate_screenshot_source_size(MAX_SCREENSHOT_SOURCE_BYTES + 1).is_err());
        assert!(prepare_screenshot_from_bytes("bad.png", b"not an image").is_err());
        assert_eq!(remaining_screenshot_slots(2), 3);
        assert_eq!(remaining_screenshot_slots(9), 0);
    }

    #[test]
    fn submits_ticket_screenshot_and_log_archive_then_records_local_ticket() {
        let config = temp_config("success");
        let root = test_root(&config);
        let cli_root = root.join(".nibi").join("cli");
        let storage_root = root.join(".nibi");
        fs::create_dir_all(config.join("logs")).unwrap();
        fs::write(
            config.join("logs").join("app.log"),
            "visible token=secret-log-value\n",
        )
        .unwrap();
        let transport = FakeTransport::new(vec![
            create_ok_response(),
            json_response(200, json!({"code": 0, "data": credential_data("att_img")})),
            oss_response(),
            json_response(
                200,
                json!({"code": 0, "data": {"attachment_id": "att_img"}}),
            ),
            json_response(200, json!({"code": 0, "data": credential_data("att_log")})),
            oss_response(),
            json_response(
                200,
                json!({"code": 0, "data": {"attachment_id": "att_log"}}),
            ),
        ]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let cancel = AtomicBool::new(false);
        let mut phases = Vec::new();
        let result = run_feedback_submission(
            &client,
            &sample_request(true),
            &config,
            &cli_root,
            &storage_root,
            &cancel,
            &mut |phase| phases.push(phase),
        );
        assert_eq!(
            result,
            FeedbackSubmissionResult::Success {
                ticket_id: "fbk_1".to_owned()
            }
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 7);
        // 创建请求带幂等键与脱敏后的标题。
        assert!(
            requests[0]
                .headers
                .iter()
                .any(|(name, value)| name == "Idempotency-Key" && value == "op-1")
        );
        // 日志附件凭证使用归档 zip 文件名，上传后临时目录已清理。
        let log_credential: Value =
            serde_json::from_slice(requests[4].body.as_ref().unwrap()).unwrap();
        assert_eq!(log_credential["file_name"], "nibi-diagnostic-logs.zip");
        assert_eq!(log_credential["content_type"], "application/zip");
        let logs_dir = feedback_root_dir(&config).join("logs");
        let remaining: Vec<_> = fs::read_dir(&logs_dir)
            .map(|entries| entries.flatten().collect())
            .unwrap_or_default();
        assert!(
            remaining.is_empty(),
            "temporary archive dirs must be cleaned"
        );
        // 本地工单缓存记录成功创建的工单。
        let store = FeedbackTicketStore::new(&config);
        let device_mid = client.device_mid();
        let tickets = store.list(&device_mid, &FeedbackListQuery::default());
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].id, "fbk_1");
        assert!(phases.contains(&FeedbackSubmissionPhase::TicketCreated {
            ticket_id: "fbk_1".to_owned()
        }));
        assert!(
            phases
                .iter()
                .any(|phase| matches!(phase, FeedbackSubmissionPhase::LogUploaded { .. }))
        );
        assert_eq!(
            phases.last(),
            Some(&FeedbackSubmissionPhase::Completed {
                ticket_id: "fbk_1".to_owned()
            })
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn log_upload_failure_posts_system_comment_and_preserves_ticket_id() {
        let config = temp_config("logfail");
        let root = test_root(&config);
        let cli_root = root.join(".nibi").join("cli");
        let storage_root = root.join(".nibi");
        fs::create_dir_all(config.join("logs")).unwrap();
        fs::write(config.join("logs").join("app.log"), "visible line\n").unwrap();
        let mut request = sample_request(true);
        request.screenshots.clear();
        let transport = FakeTransport::new(vec![
            create_ok_response(),
            json_response(200, json!({"code": 0, "data": credential_data("att_log")})),
            Ok(HttpResponse {
                status: 500,
                headers: Vec::new(),
                body: b"oss down".to_vec(),
            }),
            json_response(200, json!({"code": 0, "data": {"message_id": "m1"}})),
        ]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let cancel = AtomicBool::new(false);
        let result = run_feedback_submission(
            &client,
            &request,
            &config,
            &cli_root,
            &storage_root,
            &cancel,
            &mut |_| {},
        );
        match result {
            FeedbackSubmissionResult::Failed { ticket_id, message } => {
                assert_eq!(ticket_id.as_deref(), Some("fbk_1"));
                assert!(message.contains("OSS upload failed"));
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let requests = transport.requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(
            requests[3].url,
            "https://api.example.test/api/v1/feedback/ticket/fbk_1/message"
        );
        let comment: Value = serde_json::from_slice(requests[3].body.as_ref().unwrap()).unwrap();
        assert!(
            comment["content"]["text"]
                .as_str()
                .unwrap()
                .starts_with(SUBMISSION_LOG_FAILURE_COMMENT_PREFIX)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_after_create_stops_screenshot_and_log_uploads() {
        let config = temp_config("cancel");
        let root = test_root(&config);
        let transport = FakeTransport::new(vec![create_ok_response()]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let cancel = AtomicBool::new(false);
        let result = run_feedback_submission(
            &client,
            &sample_request(true),
            &config,
            &root.join(".nibi").join("cli"),
            &root.join(".nibi"),
            &cancel,
            &mut |phase| {
                if matches!(phase, FeedbackSubmissionPhase::TicketCreated { .. }) {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
        );
        assert_eq!(result, FeedbackSubmissionResult::Canceled);
        assert_eq!(transport.requests().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn supplement_requires_message_id_and_binds_attachments_to_it() {
        let config = temp_config("supplement");
        let transport = FakeTransport::new(vec![
            json_response(
                200,
                json!({"code": 0, "data": {"message_id": "m-9", "content": {"text": "补充"}, "sender_type": "user"}}),
            ),
            json_response(200, json!({"code": 0, "data": credential_data("att_2")})),
            oss_response(),
            json_response(200, json!({"code": 0, "data": {"attachment_id": "att_2"}})),
        ]);
        let client = FeedbackClient::new(&transport, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let cancel = AtomicBool::new(false);
        let attachments = vec![SupplementAttachmentDraft::new(
            "logs.zip",
            "application/zip",
            vec![1, 2, 3, 4],
        )];
        let created = submit_supplement(
            &client,
            "fbk_1",
            "补充说明",
            &attachments,
            &cancel,
            &mut |_, _, _| {},
        )
        .expect("supplement");
        assert_eq!(created.message_id.as_deref(), Some("m-9"));
        let requests = transport.requests();
        assert_eq!(requests.len(), 4);
        let comment_body: Value =
            serde_json::from_slice(requests[0].body.as_ref().unwrap()).unwrap();
        assert!(
            comment_body["content"]["text"]
                .as_str()
                .unwrap()
                .contains("附件：logs.zip")
        );
        let credential_body: Value =
            serde_json::from_slice(requests[1].body.as_ref().unwrap()).unwrap();
        assert_eq!(credential_body["message_id"], "m-9");

        let missing = FakeTransport::new(vec![json_response(
            200,
            json!({"code": 0, "data": {"message_id": null, "content": {"text": "无 id"}}}),
        )]);
        let client = FeedbackClient::new(&missing, &config)
            .with_api_base_url("https://api.example.test/api/v1")
            .with_token(Some("token".to_owned()));
        let error = submit_supplement(
            &client,
            "fbk_1",
            "补充",
            &attachments,
            &cancel,
            &mut |_, _, _| {},
        )
        .unwrap_err();
        assert_eq!(error.message, "Missing feedback message_id");
        assert_eq!(missing.requests().len(), 1);
        let _ = fs::remove_dir_all(test_root(&config));
    }
}
