//! 工作流运行产物的内容预览：分块读取 `v4/conversation/workflowRunArtifactRead`，按 MIME 解码为文本或图片。

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::attachments::{AttachmentPreview, PreviewImage, PreviewImageFormat};
use crate::documents::{
    DocumentKind, MAX_DOCUMENT_PREVIEW_BYTES, MediaKind, media_preview_format,
    preview_document_bytes,
};
use crate::kernel::KernelClient;
use crate::model::format_attachment_bytes;
use crate::workflows::WorkflowArtifact;

const ARTIFACT_CHUNK_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TEXT_PREVIEW_BYTES: u64 = 128 * 1024;

pub fn load_artifact_preview(
    client: &KernelClient,
    session_id: &str,
    run_id: &str,
    artifact: &WorkflowArtifact,
) -> Result<AttachmentPreview, String> {
    let artifact_id = artifact.id.clone();
    let version = artifact.version;
    load_preview_with(artifact, |offset, limit| {
        client.workflow_run_artifact_read(session_id, run_id, &artifact_id, version, offset, limit)
    })
}

fn normalized_mime(raw: &str) -> String {
    raw.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn guess_mime_from_path(path: &str) -> Option<&'static str> {
    let extension = path.rsplit('.').next()?.to_ascii_lowercase();
    match extension.as_str() {
        "md" | "markdown" => Some("text/markdown"),
        "txt" | "log" | "csv" | "tsv" | "json" | "yaml" | "yml" | "toml" | "xml" | "html"
        | "css" | "js" | "ts" | "py" | "rs" | "sh" => Some("text/plain"),
        "pdf" => Some("application/pdf"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        _ => media_preview_format(std::path::Path::new(path)).map(|(_, mime)| mime),
    }
}

fn artifact_mime(artifact: &WorkflowArtifact) -> String {
    let version_mime = artifact
        .versions
        .iter()
        .find(|version| version.version == artifact.version)
        .and_then(|version| version.content_type.as_deref());
    let raw = artifact
        .content_type
        .as_deref()
        .or(version_mime)
        .map(str::trim)
        .filter(|mime| !mime.is_empty());
    if let Some(mime) = raw {
        return normalized_mime(mime);
    }
    artifact
        .source_path
        .as_deref()
        .and_then(guess_mime_from_path)
        .unwrap_or("")
        .to_owned()
}

fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/x-toml"
        )
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
}

fn load_preview_with<F>(
    artifact: &WorkflowArtifact,
    mut fetch: F,
) -> Result<AttachmentPreview, String>
where
    F: FnMut(u64, u64) -> Result<Value, String>,
{
    let mime = artifact_mime(artifact);
    if mime.starts_with("image/") {
        let Some(format) = PreviewImageFormat::from_mime_type(&mime) else {
            return Ok(AttachmentPreview::Unsupported {
                message: format!("暂不支持内嵌预览 {mime} 图片。"),
            });
        };
        let (bytes, total_bytes, truncated) =
            collect_artifact_chunks(MAX_IMAGE_PREVIEW_BYTES, &mut fetch)?;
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
            return Err("产物内容为空。".to_owned());
        }
        return Ok(AttachmentPreview::Image {
            image: Arc::new(PreviewImage::from_bytes(format, bytes)),
            mime: format.mime_type().to_owned(),
            total_bytes,
        });
    }
    if let Some(document_kind) = DocumentKind::from_mime(&mime) {
        let (bytes, total_bytes, truncated) =
            collect_artifact_chunks(MAX_DOCUMENT_PREVIEW_BYTES, &mut fetch)?;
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
    if let Some(media_kind) = MediaKind::from_mime(&mime) {
        return Ok(AttachmentPreview::Media {
            kind: media_kind.label().to_owned(),
            mime,
            total_bytes: artifact.latest_bytes().unwrap_or(0),
        });
    }
    if is_text_mime(&mime) {
        let (bytes, total_bytes, truncated) =
            collect_artifact_chunks(MAX_TEXT_PREVIEW_BYTES, &mut fetch)?;
        let shown_bytes = bytes.len() as u64;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(AttachmentPreview::Text {
            text,
            shown_bytes,
            total_bytes,
            truncated: truncated || shown_bytes < total_bytes,
        });
    }
    Ok(AttachmentPreview::Unsupported {
        message: format!(
            "{} 暂不支持内嵌预览（仅支持文本与图片类产物）。",
            if mime.is_empty() {
                "该产物类型".to_owned()
            } else {
                mime
            }
        ),
    })
}

fn collect_artifact_chunks<F>(max_bytes: u64, fetch: &mut F) -> Result<(Vec<u8>, u64, bool), String>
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
        let limit = remaining.min(ARTIFACT_CHUNK_BYTES);
        let response = fetch(offset, limit).map_err(|error| format!("读取产物失败：{error}"))?;
        total_bytes = response["totalBytes"].as_u64().unwrap_or(total_bytes);
        if total_bytes > max_bytes {
            truncated = true;
        }
        let encoded = response["dataBase64"]
            .as_str()
            .ok_or_else(|| "读取产物失败：响应缺少 dataBase64。".to_owned())?;
        let chunk = STANDARD
            .decode(encoded)
            .map_err(|error| format!("读取产物失败：无效的 base64（{error}）。"))?;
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
    use super::{MAX_TEXT_PREVIEW_BYTES, load_preview_with, normalized_mime};
    use crate::attachments::{AttachmentPreview, PreviewImageFormat};
    use crate::workflows::WorkflowArtifact;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::{Value, json};
    use std::io::{Cursor, Write as _};

    fn build_pdf() -> Vec<u8> {
        let stream = "BT /F1 12 Tf 72 720 Td (Artifact PDF) Tj ET";
        let objects = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_owned(),
            "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
            format!(
                "5 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
                stream.len(),
                stream
            ),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for object in &objects {
            offsets.push(pdf.len());
            pdf.push_str(object);
        }
        let xref_offset = pdf.len();
        pdf.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
        pdf.push_str("0000000000 65535 f \n");
        for offset in offsets {
            pdf.push_str(&format!("{offset:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            objects.len() + 1
        ));
        pdf.into_bytes()
    }

    fn build_docx() -> Vec<u8> {
        let xml = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>产物文档正文</w:t></w:r></w:p></w:body></w:document>"#;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer
            .start_file("word/document.xml", options)
            .expect("start file");
        writer.write_all(xml.as_bytes()).expect("write file");
        writer.finish().expect("finish zip").into_inner()
    }

    fn artifact(
        kind: &str,
        content_type: Option<&str>,
        source_path: Option<&str>,
    ) -> WorkflowArtifact {
        WorkflowArtifact {
            id: "art_1".to_owned(),
            kind: kind.to_owned(),
            title: Some("报告".to_owned()),
            description: None,
            content_type: content_type.map(str::to_owned),
            source_path: source_path.map(str::to_owned),
            version: 2,
            item_count: 0,
            primary: false,
            spec: None,
            versions: Vec::new(),
        }
    }

    fn chunk_response(bytes: &[u8], total: u64, next: Option<u64>) -> Value {
        json!({
            "dataBase64": STANDARD.encode(bytes),
            "totalBytes": total,
            "nextOffset": next,
        })
    }

    #[test]
    fn previews_text_and_image_artifacts() {
        assert_eq!(
            normalized_mime("Text/Markdown; charset=utf-8"),
            "text/markdown"
        );
        let preview = load_preview_with(
            &artifact("markdown", Some("text/markdown; charset=utf-8"), None),
            |_, _| {
                Ok(chunk_response(
                    b"# \xe7\xbb\x93\xe8\xae\xba\n\xe5\x86\x85\xe5\xae\xb9",
                    15,
                    None,
                ))
            },
        )
        .expect("text preview");
        match preview {
            AttachmentPreview::Text {
                text,
                shown_bytes,
                total_bytes,
                truncated,
            } => {
                assert_eq!(text, "# 结论\n内容");
                assert_eq!(shown_bytes, 15);
                assert_eq!(total_bytes, 15);
                assert!(!truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let png_header = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let preview = load_preview_with(&artifact("file", Some("image/png"), None), |_, _| {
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
    }

    #[test]
    fn previews_document_and_media_artifacts() {
        let pdf = build_pdf();
        let document =
            load_preview_with(&artifact("file", Some("application/pdf"), None), |_, _| {
                Ok(chunk_response(&pdf, pdf.len() as u64, None))
            })
            .expect("pdf artifact preview");
        match document {
            AttachmentPreview::Document {
                kind,
                text,
                page_count,
                truncated,
                total_bytes,
            } => {
                assert_eq!(kind, "PDF");
                assert!(text.contains("第 1 页"), "{text}");
                assert!(text.contains("Artifact PDF"), "{text}");
                assert_eq!(page_count, Some(1));
                assert!(!truncated);
                assert_eq!(total_bytes, pdf.len() as u64);
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let docx = build_docx();
        let document = load_preview_with(&artifact("file", None, Some("report.docx")), |_, _| {
            Ok(chunk_response(&docx, docx.len() as u64, None))
        })
        .expect("docx artifact preview");
        match document {
            AttachmentPreview::Document { kind, text, .. } => {
                assert_eq!(kind, "DOCX");
                assert!(text.contains("产物文档正文"), "{text}");
            }
            other => panic!("unexpected preview: {other:?}"),
        }

        let media = load_preview_with(&artifact("file", None, Some("clip.mp4")), |_, _| {
            panic!("media artifact preview must not download bytes")
        })
        .expect("media artifact preview");
        match media {
            AttachmentPreview::Media { kind, mime, .. } => {
                assert_eq!(kind, "视频");
                assert_eq!(mime, "video/mp4");
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }

    #[test]
    fn guesses_mime_from_path_and_reports_unsupported_types() {
        let preview = load_preview_with(&artifact("file", None, Some("report.md")), |_, _| {
            Ok(chunk_response(b"hello", 5, None))
        })
        .expect("guessed text preview");
        assert!(matches!(preview, AttachmentPreview::Text { .. }));

        let binary = load_preview_with(
            &artifact("file", Some("application/zip"), Some("archive.zip")),
            |_, _| panic!("binary artifact should not be read"),
        )
        .expect("unsupported");
        match binary {
            AttachmentPreview::Unsupported { message } => {
                assert!(message.contains("application/zip"));
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }

    #[test]
    fn truncates_large_text_previews() {
        let total = MAX_TEXT_PREVIEW_BYTES + 100;
        let preview = load_preview_with(&artifact("file", Some("text/plain"), None), |_, limit| {
            assert_eq!(limit, MAX_TEXT_PREVIEW_BYTES);
            Ok(chunk_response(b"0123456789", total, Some(10)))
        })
        .expect("truncated preview");
        match preview {
            AttachmentPreview::Text {
                shown_bytes,
                total_bytes,
                truncated,
                ..
            } => {
                assert_eq!(shown_bytes, 10);
                assert_eq!(total_bytes, total);
                assert!(truncated);
            }
            other => panic!("unexpected preview: {other:?}"),
        }
    }
}
