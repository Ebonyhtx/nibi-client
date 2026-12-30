//! 会话用户附件预览：分块读取 `v4/conversation/attachmentRead`，图片保留原始字节与格式，纯文本按 UTF-8 展示。

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::documents::{
    DocumentKind, MAX_DOCUMENT_PREVIEW_BYTES, MediaKind, media_preview_format,
    preview_document_bytes,
};
use crate::kernel::KernelClient;
use crate::model::{AttachmentEntry, format_attachment_bytes};

/// 内嵌图片预览格式（不依赖任何 GUI 框架）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewImageFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Svg,
    Bmp,
    Tiff,
    Ico,
}

impl PreviewImageFormat {
    pub fn from_mime_type(mime: &str) -> Option<Self> {
        match mime.trim().to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/webp" => Some(Self::Webp),
            "image/gif" => Some(Self::Gif),
            "image/svg+xml" => Some(Self::Svg),
            "image/bmp" | "image/x-ms-bmp" => Some(Self::Bmp),
            "image/tiff" => Some(Self::Tiff),
            "image/x-icon" | "image/vnd.microsoft.icon" => Some(Self::Ico),
            _ => None,
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Svg => "image/svg+xml",
            Self::Bmp => "image/bmp",
            Self::Tiff => "image/tiff",
            Self::Ico => "image/x-icon",
        }
    }
}

/// 纯数据图片预览载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImage {
    pub format: PreviewImageFormat,
    pub bytes: Vec<u8>,
}

impl PreviewImage {
    pub fn from_bytes(format: PreviewImageFormat, bytes: Vec<u8>) -> Self {
        Self { format, bytes }
    }
}

/// `v4/conversation/attachmentRead` 单次请求上限（协议 512 KiB）。
pub const ATTACHMENT_CHUNK_BYTES: u64 = 512 * 1024;
/// 内嵌图片预览上限；超过时不再下载后续分块。
pub const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
/// 纯文本预览上限；超过时截断并提示。
pub const MAX_TEXT_PREVIEW_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone)]
pub enum AttachmentPreview {
    Image {
        image: Arc<PreviewImage>,
        mime: String,
        total_bytes: u64,
    },
    Text {
        text: String,
        shown_bytes: u64,
        total_bytes: u64,
        truncated: bool,
    },
    Document {
        kind: String,
        text: String,
        page_count: Option<usize>,
        truncated: bool,
        total_bytes: u64,
    },
    Media {
        kind: String,
        mime: String,
        total_bytes: u64,
    },
    Unsupported {
        message: String,
    },
}

impl AttachmentPreview {
    pub fn caption(&self) -> Option<String> {
        match self {
            Self::Image {
                mime, total_bytes, ..
            } => Some(format!(
                "图片预览 · {mime} · {}",
                format_attachment_bytes(*total_bytes)
            )),
            Self::Text {
                shown_bytes,
                total_bytes,
                truncated,
                ..
            } => {
                if *truncated {
                    Some(format!(
                        "文本预览 · 显示前 {} / 共 {}（已截断）",
                        format_attachment_bytes(*shown_bytes),
                        format_attachment_bytes(*total_bytes)
                    ))
                } else {
                    Some(format!(
                        "文本预览 · {}",
                        format_attachment_bytes(*total_bytes)
                    ))
                }
            }
            Self::Document {
                kind,
                page_count,
                truncated,
                total_bytes,
                ..
            } => {
                let mut label = format!("{kind} 预览");
                if let Some(pages) = page_count {
                    label.push_str(&format!(" · {pages} 页"));
                }
                label.push_str(&format!(" · {}", format_attachment_bytes(*total_bytes)));
                if *truncated {
                    label.push_str("（已截断）");
                }
                Some(label)
            }
            Self::Media {
                kind,
                mime,
                total_bytes,
            } => Some(format!(
                "{kind} · {mime} · {}（基础预览，可用系统应用打开）",
                format_attachment_bytes(*total_bytes)
            )),
            Self::Unsupported { message } => Some(message.clone()),
        }
    }
}

/// 读取附件并渲染成可展示的预览；HTTP/协议错误直接返回错误文本。
pub fn load_preview(
    client: &KernelClient,
    session_id: &str,
    entry: &AttachmentEntry,
) -> Result<AttachmentPreview, String> {
    load_preview_with(entry, |offset, limit| {
        client.conversation_attachment_read(
            session_id,
            (entry.row_id, &entry.entity_id),
            entry.index,
            &entry.reference,
            offset,
            limit,
        )
    })
}

fn load_preview_with<F>(entry: &AttachmentEntry, mut fetch: F) -> Result<AttachmentPreview, String>
where
    F: FnMut(u64, u64) -> Result<Value, String>,
{
    let mime = entry.normalized_mime();
    if mime.starts_with("image/") {
        let Some(format) = PreviewImageFormat::from_mime_type(&mime) else {
            return Ok(AttachmentPreview::Unsupported {
                message: format!("暂不支持内嵌预览 {mime} 图片。"),
            });
        };
        let (bytes, total_bytes, truncated) = collect_chunks(MAX_IMAGE_PREVIEW_BYTES, &mut fetch)?;
        if truncated {
            return Ok(AttachmentPreview::Unsupported {
                message: format!(
                    "图片过大（{}，上限 {}），未内嵌预览。",
                    format_attachment_bytes(total_bytes),
                    format_attachment_bytes(MAX_IMAGE_PREVIEW_BYTES)
                ),
            });
        }
        if bytes.is_empty() {
            return Err("附件内容为空。".to_owned());
        }
        return Ok(AttachmentPreview::Image {
            image: Arc::new(PreviewImage::from_bytes(format, bytes)),
            mime: format.mime_type().to_owned(),
            total_bytes,
        });
    }
    if let Some(document_kind) = DocumentKind::from_mime(&mime) {
        let (bytes, total_bytes, truncated) =
            collect_chunks(MAX_DOCUMENT_PREVIEW_BYTES, &mut fetch)?;
        if truncated {
            return Ok(AttachmentPreview::Unsupported {
                message: format!(
                    "文档过大（{}，上限 {}），未内嵌预览。",
                    format_attachment_bytes(total_bytes),
                    format_attachment_bytes(MAX_DOCUMENT_PREVIEW_BYTES)
                ),
            });
        }
        return match preview_document_bytes(document_kind, &bytes) {
            Ok(document) => Ok(AttachmentPreview::Document {
                kind: document_kind.label().to_owned(),
                text: document.text,
                page_count: document.page_count,
                truncated: document.truncated,
                total_bytes,
            }),
            Err(error) => Ok(AttachmentPreview::Unsupported { message: error }),
        };
    }
    if let Some((media_kind, media_type)) =
        media_preview_format(std::path::Path::new(&entry.file_name)).or_else(|| {
            MediaKind::from_mime(&mime).map(|kind| {
                (
                    kind,
                    match (kind, mime.as_str()) {
                        (MediaKind::Audio, _) => "audio/*",
                        (MediaKind::Video, _) => "video/*",
                    },
                )
            })
        })
    {
        let mime = if media_type.contains('*') {
            if mime.is_empty() {
                media_type.to_owned()
            } else {
                mime.clone()
            }
        } else {
            media_type.to_owned()
        };
        return Ok(AttachmentPreview::Media {
            kind: media_kind.label().to_owned(),
            mime,
            total_bytes: entry.size_bytes,
        });
    }
    if entry.supports_text_preview() {
        let (bytes, total_bytes, truncated) = collect_chunks(MAX_TEXT_PREVIEW_BYTES, &mut fetch)?;
        let shown_bytes = bytes.len() as u64;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(AttachmentPreview::Text {
            text,
            shown_bytes,
            total_bytes,
            truncated: truncated || shown_bytes < total_bytes,
        });
    }
    let label = if mime.is_empty() {
        "未知类型".to_owned()
    } else {
        mime
    };
    Ok(AttachmentPreview::Unsupported {
        message: format!("{label} 暂不支持内嵌预览（仅支持图片与话题/剪贴板纯文本）。"),
    })
}

fn collect_chunks<F>(max_bytes: u64, fetch: &mut F) -> Result<(Vec<u8>, u64, bool), String>
where
    F: FnMut(u64, u64) -> Result<Value, String>,
{
    let mut data = Vec::new();
    let mut offset = 0u64;
    let mut total_bytes = 0u64;
    let mut truncated = false;
    loop {
        let remaining = max_bytes.saturating_sub(data.len() as u64);
        if remaining == 0 {
            truncated = true;
            break;
        }
        let limit = remaining.min(ATTACHMENT_CHUNK_BYTES);
        let response = fetch(offset, limit).map_err(|error| format!("读取附件失败：{error}"))?;
        total_bytes = response["totalBytes"].as_u64().unwrap_or(total_bytes);
        if total_bytes > max_bytes {
            truncated = true;
        }
        let encoded = response["dataBase64"]
            .as_str()
            .ok_or_else(|| "读取附件失败：响应缺少 dataBase64。".to_owned())?;
        let chunk = STANDARD
            .decode(encoded)
            .map_err(|error| format!("读取附件失败：无效的 base64（{error}）。"))?;
        let room = max_bytes.saturating_sub(data.len() as u64) as usize;
        if chunk.len() > room {
            data.extend_from_slice(&chunk[..room]);
            truncated = true;
        } else {
            data.extend_from_slice(&chunk);
        }
        if truncated || data.len() as u64 >= max_bytes {
            break;
        }
        match response.get("nextOffset").and_then(Value::as_u64) {
            Some(next) if next > offset => offset = next,
            _ => break,
        }
    }
    total_bytes = total_bytes.max(data.len() as u64);
    Ok((data, total_bytes, truncated))
}

#[cfg(test)]
mod tests {
    use super::{
        ATTACHMENT_CHUNK_BYTES, AttachmentPreview, MAX_TEXT_PREVIEW_BYTES, PreviewImageFormat,
        collect_chunks, load_preview_with,
    };
    use crate::model::AttachmentEntry;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::{Value, json};
    use std::io::{Cursor, Write as _};

    fn build_docx() -> Vec<u8> {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>附件文档正文</w:t></w:r></w:p></w:body></w:document>"#;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .start_file("word/document.xml", options)
            .expect("start file");
        writer.write_all(xml.as_bytes()).expect("write file");
        writer.finish().expect("finish zip").into_inner()
    }

    fn entry(mime: &str, source_kind: Option<&str>) -> AttachmentEntry {
        AttachmentEntry {
            row_id: 7,
            entity_id: "entity_7".to_owned(),
            index: 1,
            file_name: "sample".to_owned(),
            mime: mime.to_owned(),
            size_bytes: 0,
            reference: "ref_7".to_owned(),
            source_kind: source_kind.map(str::to_owned),
        }
    }

    fn chunk_response(bytes: &[u8], total: u64, next: Option<u64>) -> Value {
        json!({
            "dataBase64": STANDARD.encode(bytes),
            "mediaType": "application/octet-stream",
            "totalBytes": total,
            "nextOffset": next,
        })
    }

    #[test]
    fn collects_chunks_until_next_offset_is_null() {
        let payload = b"hello world";
        let calls = std::cell::RefCell::new(Vec::new());
        let mut fetch = |offset: u64, limit: u64| {
            calls.borrow_mut().push((offset, limit));
            if offset == 0 {
                Ok(chunk_response(&payload[..5], payload.len() as u64, Some(5)))
            } else {
                Ok(chunk_response(&payload[5..], payload.len() as u64, None))
            }
        };
        let (data, total, truncated) =
            collect_chunks(ATTACHMENT_CHUNK_BYTES, &mut fetch).expect("collect");
        assert_eq!(data, payload);
        assert_eq!(total, payload.len() as u64);
        assert!(!truncated);
        let calls = calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], (0, ATTACHMENT_CHUNK_BYTES));
        assert_eq!(calls[1], (5, ATTACHMENT_CHUNK_BYTES - 5));
    }

    #[test]
    fn stops_early_when_total_exceeds_limit() {
        let calls = std::cell::RefCell::new(Vec::new());
        let mut fetch = |offset: u64, limit: u64| {
            calls.borrow_mut().push((offset, limit));
            Ok(chunk_response(b"abcdef", 100, Some(6)))
        };
        let (data, total, truncated) = collect_chunks(4, &mut fetch).expect("collect");
        assert_eq!(data, b"abcd");
        assert_eq!(total, 100);
        assert!(truncated);
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn builds_supported_image_and_text_previews() {
        let png_header = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let preview = load_preview_with(&entry("image/png", None), |_, _| {
            Ok(chunk_response(&png_header, png_header.len() as u64, None))
        })
        .expect("image preview");
        match preview {
            AttachmentPreview::Image {
                image,
                mime,
                total_bytes,
            } => {
                assert_eq!(image.format, PreviewImageFormat::Png);
                assert_eq!(image.bytes, png_header);
                assert_eq!(mime, "image/png");
                assert_eq!(total_bytes, png_header.len() as u64);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let text = load_preview_with(
            &entry("text/plain; charset=utf-8", Some("clipboard-text")),
            |_, _| Ok(chunk_response(b"hello", 5, None)),
        )
        .expect("text preview");
        match text {
            AttachmentPreview::Text {
                text,
                shown_bytes,
                total_bytes,
                truncated,
            } => {
                assert_eq!(text, "hello");
                assert_eq!(shown_bytes, 5);
                assert_eq!(total_bytes, 5);
                assert!(!truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }

    #[test]
    fn builds_supported_document_and_media_previews() {
        let bytes = build_docx();
        let mut document_entry = entry(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            None,
        );
        document_entry.file_name = "report.docx".to_owned();
        document_entry.size_bytes = bytes.len() as u64;
        let mut calls = 0;
        let preview = load_preview_with(&document_entry, |offset, limit| {
            calls += 1;
            assert_eq!(offset, 0);
            assert!(limit >= bytes.len() as u64);
            Ok(chunk_response(&bytes, bytes.len() as u64, None))
        })
        .expect("document preview");
        assert_eq!(calls, 1);
        match preview {
            AttachmentPreview::Document {
                kind,
                text,
                page_count,
                truncated,
                total_bytes,
            } => {
                assert_eq!(kind, "DOCX");
                assert!(text.contains("附件文档正文"), "{text}");
                assert_eq!(page_count, None);
                assert!(!truncated);
                assert_eq!(total_bytes, bytes.len() as u64);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let mut media_entry = entry("video/mp4", None);
        media_entry.file_name = "clip.mp4".to_owned();
        media_entry.size_bytes = 2048;
        let media = load_preview_with(&media_entry, |_, _| {
            panic!("media preview must not download bytes");
        })
        .expect("media preview");
        match media {
            AttachmentPreview::Media {
                kind,
                mime,
                total_bytes,
            } => {
                assert_eq!(kind, "视频");
                assert_eq!(mime, "video/mp4");
                assert_eq!(total_bytes, 2048);
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }

    #[test]
    fn truncates_text_preview_and_rejects_local_text_and_large_images() {
        let mut calls = 0;
        let total = MAX_TEXT_PREVIEW_BYTES + 100;
        let preview = load_preview_with(&entry("text/plain", Some("topic-history")), |_, limit| {
            calls += 1;
            assert_eq!(limit, MAX_TEXT_PREVIEW_BYTES);
            Ok(chunk_response(b"0123456789", total, Some(10)))
        })
        .expect("text preview");
        assert_eq!(calls, 1);
        match preview {
            AttachmentPreview::Text {
                text,
                shown_bytes,
                total_bytes,
                truncated,
            } => {
                assert_eq!(text.len(), 10);
                assert_eq!(shown_bytes, 10);
                assert_eq!(total_bytes, total);
                assert!(truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let local_text = load_preview_with(&entry("text/plain", None), |_, _| {
            panic!("local plain text should not be read");
        })
        .expect("unsupported");
        assert!(matches!(local_text, AttachmentPreview::Unsupported { .. }));

        let large = load_preview_with(&entry("image/png", None), |_, _| {
            Ok(chunk_response(b"1234", 64 * 1024 * 1024, Some(4)))
        })
        .expect("large image");
        match large {
            AttachmentPreview::Unsupported { message } => {
                assert!(message.contains("图片过大"));
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }
}
