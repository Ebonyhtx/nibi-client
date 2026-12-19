//! Composer 附件校验与 V4 chunk 上传事务（W1-07）。
//!
//! 对齐 Node `packages/ui/src/v4/attachmentUploadTransaction.ts` 与
//! `docs/ui/chat-file-attachments.md`：
//! - 本地 desktop 真实路径走零拷贝 `ready`，不伪造上传进度；
//! - 无本地路径的内联内容（例如会话内粘贴的剪贴板图片）走
//!   `v4/attachment/begin|chunk|commit|abort`，每片 384 KiB（远低于协议 512 KiB
//!   decoded 上限），校验 sha256 与严格递增 `nextChunkIndex`，取消/失败时 abort 暂存；
//! - 单附件 20 MiB、最多 64 片、并发 2（由 UI 队列控制）；PDF 额外校验大小与 `%PDF-`
//!   文件头。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub const MAX_COMPOSER_ATTACHMENTS: usize = 8;
pub const ATTACHMENT_UPLOAD_CONCURRENCY: usize = 2;
pub const ATTACHMENT_MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const ATTACHMENT_UPLOAD_CHUNK_BYTES: usize = 384 * 1024;
pub const ATTACHMENT_UPLOAD_MAX_CHUNKS: u64 = 64;
pub const LONG_PASTE_TEXT_THRESHOLD: usize = 15 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Video,
    Pdf,
    File,
}

impl AttachmentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "图片",
            Self::Video => "视频",
            Self::Pdf => "PDF",
            Self::File => "文件",
        }
    }
}

pub fn normalize_mime_type(mime: &str, filename: &str) -> String {
    let normalized = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let lower_name = filename.trim().to_ascii_lowercase();
    if normalized == "application/pdf" {
        return "application/pdf".to_owned();
    }
    // 某些系统 MIME 表把 .ts/.mts/.cts 方言判成 MPEG-TS 视频。
    if normalized.starts_with("video/")
        && (lower_name.ends_with(".ts")
            || lower_name.ends_with(".mts")
            || lower_name.ends_with(".cts"))
    {
        return "text/typescript".to_owned();
    }
    if normalized.is_empty() {
        mime_from_extension(filename)
    } else {
        normalized
    }
}

pub fn mime_from_extension(filename: &str) -> String {
    let extension = Path::new(filename)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "m4v" => "video/x-m4v",
        "pdf" => "application/pdf",
        "txt" | "md" | "json" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "toml" | "yaml"
        | "yml" | "html" | "css" | "csv" | "log" | "sh" => "text/plain",
        _ => "application/octet-stream",
    }
    .to_owned()
}

pub fn kind_for(mime: &str, filename: &str) -> AttachmentKind {
    let normalized = normalize_mime_type(mime, filename);
    if normalized == "application/pdf" {
        AttachmentKind::Pdf
    } else if normalized.starts_with("image/") {
        AttachmentKind::Image
    } else if normalized.starts_with("video/") {
        AttachmentKind::Video
    } else {
        AttachmentKind::File
    }
}

fn parse_mime_type(mime: &str, filename: &str) -> String {
    normalize_mime_type(mime, filename)
}

/// 校验本地路径附件：PDF 强制 20 MiB 上限与 `%PDF-` 文件头；其余类型只要求可读路径。
pub fn validate_path_attachment(
    path: &Path,
    mime: &str,
    bytes: u64,
) -> Result<AttachmentKind, String> {
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let normalized = parse_mime_type(mime, filename);
    let kind = kind_for(&normalized, filename);
    if kind == AttachmentKind::Pdf {
        if bytes > ATTACHMENT_MAX_BYTES {
            return Err(format!(
                "PDF 超过 20 MiB 上限：{}（{} 字节）",
                filename, bytes
            ));
        }
        let mut header = [0u8; 5];
        let mut file =
            std::fs::File::open(path).map_err(|error| format!("无法读取 PDF 附件：{error}"))?;
        use std::io::Read as _;
        let read = file
            .read(&mut header)
            .map_err(|error| format!("无法读取 PDF 附件：{error}"))?;
        if read < header.len() || &header != b"%PDF-" {
            return Err(format!(
                "文件不是有效的 PDF（缺少 %PDF- 文件头）：{filename}"
            ));
        }
    }
    Ok(kind)
}

/// 校验上传字节的长度上限（调用方在读取文件前也应做大小预检）。
pub fn validate_upload_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > ATTACHMENT_MAX_BYTES {
        return Err("附件超过 20 MiB 上限".to_owned());
    }
    Ok(())
}

pub fn progress_percent(uploaded_bytes: u64, total_bytes: u64) -> u32 {
    if total_bytes == 0 {
        return 0;
    }
    let percent = uploaded_bytes.saturating_mul(99) / total_bytes;
    percent.min(99) as u32
}

/// 与 Node `isTransientAttachmentUploadError` 对齐：取消、结构性超限、缺文件、
/// 权限/协议错误与无效服务端进度都不应自动重试。
pub fn is_transient_upload_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    if lower.contains("取消") || lower.contains("canceled") || lower.contains("cancelled") {
        return false;
    }
    let permanent = [
        "payloadtoolarge",
        "toobig",
        "invalidbase64",
        "invalidservice",
        "invalidserverprogress",
        "invalidserver",
        "frametoolarge",
        "permission",
        "eacces",
        "enoent",
        "not found",
        "unsupported",
        "附件缺少",
        "缺少可读取内容",
        "远端附件未完成物化",
        "超过 20 mib",
    ];
    !permanent.iter().any(|needle| lower.contains(needle))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPlan {
    pub upload_id: String,
    pub total_bytes: u64,
    pub total_chunks: u64,
    pub checksum: String,
}

pub fn new_upload_id() -> String {
    format!("upload-{}", crate::project_storage::new_uuid())
}

pub fn plan_upload(bytes: &[u8], upload_id: String) -> Result<UploadPlan, String> {
    validate_upload_bytes(bytes)?;
    let total_bytes = bytes.len() as u64;
    let total_chunks = bytes.len().div_ceil(ATTACHMENT_UPLOAD_CHUNK_BYTES);
    if total_chunks as u64 > ATTACHMENT_UPLOAD_MAX_CHUNKS {
        return Err("附件分块数超过上限（64）".to_owned());
    }
    let digest = Sha256::digest(bytes);
    let mut checksum = String::with_capacity(7 + digest.len() * 2);
    checksum.push_str("sha256:");
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut checksum, "{byte:02x}");
    }
    Ok(UploadPlan {
        upload_id,
        total_bytes,
        total_chunks: total_chunks as u64,
        checksum,
    })
}

pub fn chunk_bytes(bytes: &[u8], chunk_index: u64) -> Result<&[u8], String> {
    let index = usize::try_from(chunk_index).map_err(|_| "分块序号过大".to_owned())?;
    let start = index
        .checked_mul(ATTACHMENT_UPLOAD_CHUNK_BYTES)
        .ok_or_else(|| "分块序号过大".to_owned())?;
    if start >= bytes.len() {
        return Err("分块序号超出内容".to_owned());
    }
    let end = (start + ATTACHMENT_UPLOAD_CHUNK_BYTES).min(bytes.len());
    Ok(&bytes[start..end])
}

pub fn encode_chunk_base64(bytes: &[u8], chunk_index: u64) -> Result<String, String> {
    let chunk = chunk_bytes(bytes, chunk_index)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(chunk))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadPhase {
    Uploading,
    Committing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadFailure {
    Cancelled,
    Failed(String),
}

impl UploadFailure {
    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "上传已取消".to_owned(),
            Self::Failed(error) => error.clone(),
        }
    }
}

/// 后台上传线程通过通道送回 UI 线程的事件。
#[derive(Debug, Clone)]
pub enum UploadEvent {
    Progress {
        attachment_id: String,
        attempt: u64,
        phase: UploadPhase,
        uploaded_bytes: u64,
        total_bytes: u64,
    },
    Finished {
        attachment_id: String,
        attempt: u64,
        result: Result<String, UploadFailure>,
    },
    /// 500ms 自动重试定时器到期：UI 侧核对 attempt 与仍为 queued 后重新入队。
    RetryDue { attachment_id: String, attempt: u64 },
}

pub trait AttachmentRpc {
    fn begin(&self, params: Value) -> Result<Value, String>;
    fn chunk(&self, params: Value) -> Result<Value, String>;
    fn commit(&self, params: Value) -> Result<Value, String>;
    fn abort(&self, params: Value) -> Result<Value, String>;
}

/// 同步执行一次完整上传事务；由 UI 在后台线程调用，进度通过回调上报。
#[allow(clippy::too_many_arguments)]
pub fn run_upload_transaction<R: AttachmentRpc>(
    rpc: &R,
    connection_id: &str,
    session_id: &str,
    file_name: &str,
    mime: &str,
    bytes: &[u8],
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(UploadPhase, u64, u64),
) -> Result<String, UploadFailure> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(UploadFailure::Cancelled);
    }
    let plan = plan_upload(bytes, new_upload_id()).map_err(UploadFailure::Failed)?;
    let common = json!({
        "connectionId": connection_id,
        "uploadId": plan.upload_id,
        "sessionId": session_id,
    });
    let begin_params = json!({
        "connectionId": connection_id,
        "uploadId": plan.upload_id,
        "sessionId": session_id,
        "fileName": file_name,
        "mime": mime,
        "totalBytes": plan.total_bytes,
        "totalChunks": plan.total_chunks,
        "checksum": plan.checksum,
    });
    let begin = rpc.begin(begin_params).map_err(UploadFailure::Failed)?;
    let state = begin["state"].as_str().unwrap_or_default();
    if state == "committed" {
        if cancelled.load(Ordering::Relaxed) {
            return Err(UploadFailure::Cancelled);
        }
        return begin["ref"]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| UploadFailure::Failed("begin 响应缺少 ref".to_owned()));
    }
    if state != "staging" {
        let _ = rpc.abort(common.clone());
        return Err(UploadFailure::Failed("begin 响应状态无效".to_owned()));
    }
    let mut next_chunk = begin["nextChunkIndex"].as_u64().unwrap_or(0);
    if next_chunk > plan.total_chunks {
        let _ = rpc.abort(common.clone());
        return Err(UploadFailure::Failed(
            "fault.attachment.invalidServerProgress".to_owned(),
        ));
    }
    on_progress(
        UploadPhase::Uploading,
        next_chunk
            .saturating_mul(ATTACHMENT_UPLOAD_CHUNK_BYTES as u64)
            .min(plan.total_bytes),
        plan.total_bytes,
    );
    while next_chunk < plan.total_chunks {
        if cancelled.load(Ordering::Relaxed) {
            let _ = rpc.abort(common.clone());
            return Err(UploadFailure::Cancelled);
        }
        let data = encode_chunk_base64(bytes, next_chunk).map_err(|error| {
            let _ = rpc.abort(common.clone());
            UploadFailure::Failed(error)
        })?;
        let params = json!({
            "connectionId": connection_id,
            "uploadId": plan.upload_id,
            "sessionId": session_id,
            "chunkIndex": next_chunk,
            "dataBase64": data,
        });
        let result = match rpc.chunk(params) {
            Ok(result) => result,
            Err(error) => {
                let _ = rpc.abort(common.clone());
                return Err(UploadFailure::Failed(error));
            }
        };
        if result["nextChunkIndex"].as_u64() != Some(next_chunk + 1) {
            let _ = rpc.abort(common.clone());
            return Err(UploadFailure::Failed(
                "fault.attachment.invalidServerProgress".to_owned(),
            ));
        }
        next_chunk += 1;
        on_progress(
            UploadPhase::Uploading,
            next_chunk
                .saturating_mul(ATTACHMENT_UPLOAD_CHUNK_BYTES as u64)
                .min(plan.total_bytes),
            plan.total_bytes,
        );
    }
    if cancelled.load(Ordering::Relaxed) {
        let _ = rpc.abort(common.clone());
        return Err(UploadFailure::Cancelled);
    }
    on_progress(UploadPhase::Committing, plan.total_bytes, plan.total_bytes);
    let committed = match rpc.commit(common.clone()) {
        Ok(result) => result,
        Err(error) => {
            let _ = rpc.abort(common);
            return Err(UploadFailure::Failed(error));
        }
    };
    if cancelled.load(Ordering::Relaxed) {
        let _ = rpc.abort(common);
        return Err(UploadFailure::Cancelled);
    }
    committed["ref"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| UploadFailure::Failed("commit 响应缺少 ref".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeRpc {
        begin: Value,
        fail_chunk_at: Option<u64>,
        chunks: Mutex<Vec<(u64, Vec<u8>)>>,
        aborted: Mutex<usize>,
        committed: Mutex<usize>,
    }

    impl FakeRpc {
        fn new(begin: Value) -> Self {
            Self {
                begin,
                fail_chunk_at: None,
                chunks: Mutex::new(Vec::new()),
                aborted: Mutex::new(0),
                committed: Mutex::new(0),
            }
        }
    }

    impl AttachmentRpc for FakeRpc {
        fn begin(&self, _params: Value) -> Result<Value, String> {
            Ok(self.begin.clone())
        }

        fn chunk(&self, params: Value) -> Result<Value, String> {
            let index = params["chunkIndex"].as_u64().unwrap_or(0);
            if self.fail_chunk_at == Some(index) {
                return Err("fault.attachment.chunkConflict".to_owned());
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(params["dataBase64"].as_str().unwrap_or_default())
                .map_err(|error| error.to_string())?;
            self.chunks.lock().expect("chunks").push((index, bytes));
            Ok(json!({"uploadId": params["uploadId"], "nextChunkIndex": index + 1}))
        }

        fn commit(&self, _params: Value) -> Result<Value, String> {
            *self.committed.lock().expect("committed") += 1;
            Ok(json!({"ref": "nibi-artifact://stored"}))
        }

        fn abort(&self, _params: Value) -> Result<Value, String> {
            *self.aborted.lock().expect("aborted") += 1;
            Ok(json!({}))
        }
    }

    #[test]
    fn plans_chunks_encodes_and_checksums() {
        let bytes = vec![7u8; ATTACHMENT_UPLOAD_CHUNK_BYTES + 3];
        let plan = plan_upload(&bytes, "upload-test".to_owned()).expect("plan");
        assert_eq!(plan.total_bytes, bytes.len() as u64);
        assert_eq!(plan.total_chunks, 2);
        assert!(plan.checksum.starts_with("sha256:"));
        assert_eq!(plan.checksum.len(), 7 + 64);
        let first = encode_chunk_base64(&bytes, 0).expect("chunk 0");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(first)
            .expect("decode");
        assert_eq!(decoded.len(), ATTACHMENT_UPLOAD_CHUNK_BYTES);
        let second = encode_chunk_base64(&bytes, 1).expect("chunk 1");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(second)
            .expect("decode2");
        assert_eq!(decoded.len(), 3);
        assert!(chunk_bytes(&bytes, 2).is_err());
        let empty = plan_upload(&[], "upload-empty".to_owned()).expect("empty plan");
        assert_eq!(empty.total_chunks, 0);
        assert_eq!(
            empty.checksum,
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(progress_percent(0, 100), 0);
        assert_eq!(progress_percent(100, 100), 99);
        assert_eq!(progress_percent(50, 0), 0);
    }

    #[test]
    fn runs_upload_transaction_and_resumes_from_server_progress() {
        let bytes = vec![1u8; ATTACHMENT_UPLOAD_CHUNK_BYTES * 2 + 1];
        let rpc = FakeRpc::new(json!({"state": "staging", "nextChunkIndex": 1}));
        let cancelled = AtomicBool::new(false);
        let mut phases = Vec::new();
        let reference = run_upload_transaction(
            &rpc,
            "gpui-desktop",
            "session-1",
            "a.bin",
            "application/octet-stream",
            &bytes,
            &cancelled,
            &mut |phase, uploaded, total| phases.push((phase, uploaded, total)),
        )
        .expect("upload");
        assert_eq!(reference, "nibi-artifact://stored");
        let chunks = rpc.chunks.lock().expect("chunks");
        assert_eq!(
            chunks.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(*rpc.committed.lock().expect("committed"), 1);
        assert_eq!(*rpc.aborted.lock().expect("aborted"), 0);
        assert!(
            phases
                .iter()
                .any(|(phase, _, _)| *phase == UploadPhase::Committing)
        );
    }

    #[test]
    fn aborts_when_cancelled_or_chunk_fails() {
        let bytes = vec![2u8; ATTACHMENT_UPLOAD_CHUNK_BYTES + 1];
        let rpc = FakeRpc::new(json!({"state": "staging", "nextChunkIndex": 0}));
        let cancelled = AtomicBool::new(true);
        let failure = run_upload_transaction(
            &rpc,
            "gpui-desktop",
            "session-1",
            "a.bin",
            "application/octet-stream",
            &bytes,
            &cancelled,
            &mut |_, _, _| {},
        )
        .expect_err("cancelled");
        assert_eq!(failure, UploadFailure::Cancelled);
        assert_eq!(*rpc.aborted.lock().expect("aborted"), 0);

        let cancelled = AtomicBool::new(false);
        let mut rpc = FakeRpc::new(json!({"state": "staging", "nextChunkIndex": 0}));
        rpc.fail_chunk_at = Some(0);
        let failure = run_upload_transaction(
            &rpc,
            "gpui-desktop",
            "session-1",
            "a.bin",
            "application/octet-stream",
            &bytes,
            &cancelled,
            &mut |_, _, _| {},
        )
        .expect_err("chunk fail");
        assert!(matches!(failure, UploadFailure::Failed(_)));
        assert_eq!(*rpc.aborted.lock().expect("aborted"), 1);
    }

    #[test]
    fn committed_begin_returns_ref_without_chunks() {
        let rpc = FakeRpc::new(
            json!({"state": "committed", "nextChunkIndex": 0, "ref": "nibi-artifact://done"}),
        );
        let cancelled = AtomicBool::new(false);
        let reference = run_upload_transaction(
            &rpc,
            "gpui-desktop",
            "session-1",
            "a.bin",
            "application/octet-stream",
            &[3u8],
            &cancelled,
            &mut |_, _, _| {},
        )
        .expect("committed");
        assert_eq!(reference, "nibi-artifact://done");
        assert_eq!(*rpc.committed.lock().expect("committed"), 0);
    }

    #[test]
    fn validates_pdf_size_magic_and_transient_errors() {
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-attachment-{}",
            crate::project_storage::new_uuid()
        ));
        std::fs::create_dir_all(&root).expect("mkdir");
        let good = root.join("a.pdf");
        std::fs::write(&good, b"%PDF-1.7\n").expect("write good");
        assert_eq!(
            validate_path_attachment(&good, "application/pdf", 9).expect("good pdf"),
            AttachmentKind::Pdf
        );
        let bad = root.join("bad.pdf");
        std::fs::write(&bad, b"not a pdf").expect("write bad");
        assert!(validate_path_attachment(&bad, "application/pdf", 9).is_err());
        assert!(
            validate_path_attachment(&good, "application/pdf", ATTACHMENT_MAX_BYTES + 1).is_err()
        );
        assert_eq!(
            normalize_mime_type("video/mp2t", "demo.ts"),
            "text/typescript"
        );
        assert_eq!(kind_for("image/png", "a.png"), AttachmentKind::Image);
        assert!(is_transient_upload_error("connection reset by peer"));
        assert!(!is_transient_upload_error("payloadTooLarge"));
        assert!(!is_transient_upload_error("permission denied"));
        assert!(!is_transient_upload_error("上传已取消"));
        let _ = std::fs::remove_dir_all(root);
    }
}
