//! 会话用户附件预览：分块读取 `v4/conversation/attachmentRead`，图片解码为 GPUI 图像，纯文本按 UTF-8 展示。

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::{Image, ImageFormat};
use serde_json::Value;

use crate::kernel::KernelClient;
use crate::model::{AttachmentEntry, format_attachment_bytes};

/// `v4/conversation/attachmentRead` 单次请求上限（协议 512 KiB）。
pub const ATTACHMENT_CHUNK_BYTES: u64 = 512 * 1024;
/// 内嵌图片预览上限；超过时不再下载后续分块。
pub const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
/// 纯文本预览上限；超过时截断并提示。
pub const MAX_TEXT_PREVIEW_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone)]
pub enum AttachmentPreview {
    Image {
        image: Arc<Image>,
        mime: String,
        total_bytes: u64,
    },
    Text {
        text: String,
        shown_bytes: u64,
        total_bytes: u64,
        truncated: bool,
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
        let Some(format) = ImageFormat::from_mime_type(&mime) else {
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
            image: Arc::new(Image::from_bytes(format, bytes)),
            mime: format.mime_type().to_owned(),
            total_bytes,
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
        ATTACHMENT_CHUNK_BYTES, AttachmentPreview, MAX_TEXT_PREVIEW_BYTES, collect_chunks,
        load_preview_with,
    };
    use crate::model::AttachmentEntry;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use gpui_kit::ImageFormat;
    use serde_json::{Value, json};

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
                assert_eq!(image.format, ImageFormat::Png);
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
