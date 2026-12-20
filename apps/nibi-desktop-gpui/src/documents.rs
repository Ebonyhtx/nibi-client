//! 文档与媒体基础预览：PDF/DOCX/XLSX 文本抽取与音频/视频格式识别。
//!
//! GPUI 原生壳没有 WebView，Office/PDF 以受限文本抽取作为基础预览（W1-10），
//! 不在渲染层执行文档内链接或脚本。所有输入都有大小与输出字符上限。

use std::io::{Cursor, Read};

pub const MAX_DOCUMENT_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_DOCUMENT_TEXT_CHARS: usize = 256 * 1024;
const MAX_DOCX_XML_BYTES: u64 = 16 * 1024 * 1024;
const MAX_XLSX_SHEETS: usize = 20;
const MAX_XLSX_ROWS: usize = 400;
const MAX_XLSX_COLUMNS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Pdf,
    Docx,
    Xlsx,
}

impl DocumentKind {
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match extension.as_str() {
            "pdf" => Some(Self::Pdf),
            "docx" => Some(Self::Docx),
            "xlsx" => Some(Self::Xlsx),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Docx => "DOCX",
            Self::Xlsx => "XLSX",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Self::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        }
    }

    pub fn from_mime(mime: &str) -> Option<Self> {
        let mime = mime
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match mime.as_str() {
            "application/pdf" => Some(Self::Pdf),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                Some(Self::Docx)
            }
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some(Self::Xlsx),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentText {
    pub text: String,
    pub page_count: Option<usize>,
    pub truncated: bool,
}

pub fn preview_document_bytes(kind: DocumentKind, bytes: &[u8]) -> Result<DocumentText, String> {
    if bytes.is_empty() {
        return Err("文档内容为空。".to_owned());
    }
    match kind {
        DocumentKind::Pdf => extract_pdf(bytes),
        DocumentKind::Docx => extract_docx(bytes).map(|text| DocumentText {
            text,
            page_count: None,
            truncated: false,
        }),
        DocumentKind::Xlsx => extract_xlsx(bytes).map(|text| DocumentText {
            text,
            page_count: None,
            truncated: false,
        }),
    }
}

fn extract_pdf(bytes: &[u8]) -> Result<DocumentText, String> {
    let pages = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(bytes))
        .map_err(|_| "PDF 解析失败：文档结构异常。".to_owned())?
        .map_err(|error| format!("PDF 解析失败：{error}"))?;
    let page_count = pages.len();
    let mut text = String::new();
    let mut truncated = false;
    for (index, page) in pages.iter().enumerate() {
        let page = sanitize_text(page);
        if page.trim().is_empty() {
            continue;
        }
        let header = format!("--- 第 {} 页 ---\n", index + 1);
        if text.chars().count() + header.chars().count() > MAX_DOCUMENT_TEXT_CHARS {
            truncated = true;
            break;
        }
        text.push_str(&header);
        let remaining = MAX_DOCUMENT_TEXT_CHARS.saturating_sub(text.chars().count());
        let page_chars = page.chars().count();
        if page_chars > remaining {
            text.extend(page.chars().take(remaining));
            truncated = true;
            break;
        }
        text.push_str(&page);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    if text.trim().is_empty() {
        text = "PDF 未包含可提取的文本（可能是扫描件或纯图片）。".to_owned();
    }
    Ok(DocumentText {
        text,
        page_count: Some(page_count),
        truncated,
    })
}

fn sanitize_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_DOCUMENT_TEXT_CHARS));
    for character in raw.chars() {
        if character == '\n' || character == '\r' || character == '\t' || !character.is_control() {
            out.push(character);
        }
    }
    out
}

fn read_zip_text(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    max_bytes: u64,
) -> Result<String, String> {
    let file = archive
        .by_name(name)
        .map_err(|_| format!("文档缺少预期条目：{name}"))?;
    let mut xml = String::new();
    file.take(max_bytes + 1)
        .read_to_string(&mut xml)
        .map_err(|error| format!("读取 {name} 失败：{error}"))?;
    if xml.len() as u64 > max_bytes {
        return Err(format!("文档条目过大：{name}"));
    }
    Ok(xml)
}

fn read_zip_text_optional(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    max_bytes: u64,
) -> Option<String> {
    read_zip_text(archive, name, max_bytes).ok()
}

fn extract_docx(bytes: &[u8]) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("DOCX 解析失败：{error}"))?;
    let xml = read_zip_text(&mut archive, "word/document.xml", MAX_DOCX_XML_BYTES)?;
    let doc =
        roxmltree::Document::parse(&xml).map_err(|error| format!("DOCX XML 解析失败：{error}"))?;
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current = String::new();
    for node in doc.descendants().filter(|node| node.is_element()) {
        match node.tag_name().name() {
            "p" => {
                if !current.trim().is_empty() {
                    paragraphs.push(current.trim_end().to_owned());
                    if paragraphs_chars(&paragraphs) > MAX_DOCUMENT_TEXT_CHARS {
                        break;
                    }
                }
                current.clear();
                // 段落结束由后续兄弟判断不方便，这里在进入 p 时结算上一段；退出时靠下文
                // 按节点顺序补一次尾段即可，正文中所有文本仍会按段落顺序拼接。
            }
            "t" => {
                if let Some(text) = node.text() {
                    current.push_str(text);
                }
            }
            "tab" => current.push('\t'),
            "br" | "cr" => current.push('\n'),
            "tc" if !current.is_empty() && !current.ends_with('\t') && !current.ends_with('\n') => {
                current.push('\t');
            }
            _ => {}
        }
    }
    if !current.trim().is_empty() {
        paragraphs.push(current.trim_end().to_owned());
    }
    let mut text = paragraphs.join("\n");
    let truncated = truncate_text(&mut text);
    if text.trim().is_empty() {
        return Ok("DOCX 未包含可提取的文本。".to_owned());
    }
    let mut result = text;
    if truncated {
        result.push_str("\n… 文档内容过长，已截断");
    }
    Ok(result)
}

fn paragraphs_chars(paragraphs: &[String]) -> usize {
    paragraphs
        .iter()
        .map(|paragraph| paragraph.chars().count() + 1)
        .sum()
}

fn truncate_text(text: &mut String) -> bool {
    if text.chars().count() <= MAX_DOCUMENT_TEXT_CHARS {
        return false;
    }
    *text = text.chars().take(MAX_DOCUMENT_TEXT_CHARS).collect();
    true
}

fn extract_xlsx(bytes: &[u8]) -> Result<String, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| format!("XLSX 解析失败：{error}"))?;
    let shared_strings = parse_shared_strings(&mut archive);
    let sheets = parse_workbook_sheets(&mut archive);
    if sheets.is_empty() {
        return Ok("XLSX 未找到工作表。".to_owned());
    }
    let mut out = String::new();
    let mut truncated = false;
    for (sheet_name, sheet_path) in sheets.into_iter().take(MAX_XLSX_SHEETS) {
        let Some(xml) = read_zip_text_optional(&mut archive, &sheet_path, MAX_DOCX_XML_BYTES)
        else {
            continue;
        };
        let Ok(doc) = roxmltree::Document::parse(&xml) else {
            continue;
        };
        let rows = parse_sheet_rows(&doc, &shared_strings);
        out.push_str(&format!("=== {sheet_name} ===\n"));
        for row in rows.into_iter().take(MAX_XLSX_ROWS) {
            let line = row.join("\t");
            if out.chars().count() + line.chars().count() + 1 > MAX_DOCUMENT_TEXT_CHARS {
                truncated = true;
                break;
            }
            out.push_str(&line);
            out.push('\n');
        }
        if truncated {
            break;
        }
        out.push('\n');
    }
    if out.trim().is_empty() {
        return Ok("XLSX 未包含可提取的单元格文本。".to_owned());
    }
    if truncated {
        out.push_str("… 表格内容过长，已截断");
    }
    Ok(out)
}

fn parse_shared_strings(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Vec<String> {
    let Some(xml) = read_zip_text_optional(archive, "xl/sharedStrings.xml", MAX_DOCX_XML_BYTES)
    else {
        return Vec::new();
    };
    let Ok(doc) = roxmltree::Document::parse(&xml) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "si")
        .map(|node| {
            node.descendants()
                .filter(|child| child.is_element() && child.tag_name().name() == "t")
                .filter_map(|child| child.text())
                .collect::<String>()
        })
        .collect()
}

fn parse_workbook_sheets(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Vec<(String, String)> {
    let mut rels: Vec<(String, String)> = Vec::new();
    if let Some(xml) =
        read_zip_text_optional(archive, "xl/_rels/workbook.xml.rels", MAX_DOCX_XML_BYTES)
        && let Ok(doc) = roxmltree::Document::parse(&xml)
    {
        for node in doc
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
        {
            let id = attr_local(node, "Id").unwrap_or_default();
            let target = attr_local(node, "Target").unwrap_or("");
            if !id.is_empty() && !target.is_empty() {
                rels.push((id.to_owned(), normalize_xlsx_target(target)));
            }
        }
    }
    let mut sheets = Vec::new();
    if let Some(xml) = read_zip_text_optional(archive, "xl/workbook.xml", MAX_DOCX_XML_BYTES)
        && let Ok(doc) = roxmltree::Document::parse(&xml)
    {
        for node in doc
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "sheet")
        {
            let name = attr_local(node, "name").unwrap_or("Sheet").to_owned();
            let rel_id = attr_local(node, "id").unwrap_or_default();
            let path = rels
                .iter()
                .find(|(id, _)| id == rel_id)
                .map(|(_, path)| path.clone());
            if let Some(path) = path {
                sheets.push((name, path));
            }
        }
    }
    if sheets.is_empty() {
        let mut sheet_paths: Vec<String> = archive
            .file_names()
            .filter_map(Result::ok)
            .filter(|name| name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
            .map(|name| name.into_owned())
            .collect();
        sheet_paths.sort();
        for (index, path) in sheet_paths.into_iter().enumerate() {
            sheets.push((format!("Sheet{}", index + 1), path));
        }
    }
    sheets
}

fn normalize_xlsx_target(target: &str) -> String {
    let trimmed = target.trim_start_matches('/');
    if trimmed.starts_with("xl/") {
        trimmed.to_owned()
    } else {
        format!("xl/{}", trimmed.trim_start_matches("./"))
    }
}

fn attr_local<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == name)
        .map(|attribute| attribute.value())
}

fn parse_sheet_rows(doc: &roxmltree::Document<'_>, shared_strings: &[String]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for row_node in doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "row")
    {
        let mut row: Vec<String> = Vec::new();
        for cell in row_node
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "c")
        {
            let column = attr_local(cell, "r")
                .and_then(column_index_from_reference)
                .unwrap_or(row.len());
            if column >= MAX_XLSX_COLUMNS {
                continue;
            }
            if row.len() <= column {
                row.resize(column + 1, String::new());
            }
            row[column] = cell_text(cell, shared_strings);
        }
        rows.push(row);
        if rows.len() >= MAX_XLSX_ROWS {
            break;
        }
    }
    rows
}

fn cell_text(cell: roxmltree::Node<'_, '_>, shared_strings: &[String]) -> String {
    let kind = attr_local(cell, "t").unwrap_or_default();
    if kind == "inlineStr" {
        return cell
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "t")
            .filter_map(|node| node.text())
            .collect::<String>();
    }
    let raw = cell
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "v")
        .and_then(|node| node.text())
        .unwrap_or_default();
    match kind {
        "s" => raw
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared_strings.get(index).cloned())
            .unwrap_or_default(),
        "b" => {
            if raw.trim() == "1" {
                "TRUE".to_owned()
            } else if raw.trim() == "0" {
                "FALSE".to_owned()
            } else {
                raw.to_owned()
            }
        }
        _ => raw.to_owned(),
    }
}

fn column_index_from_reference(reference: &str) -> Option<usize> {
    let mut column = 0usize;
    let mut saw_letter = false;
    for character in reference.chars() {
        if character.is_ascii_alphabetic() {
            saw_letter = true;
            column = column * 26 + (character.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else if character.is_ascii_digit() {
            break;
        } else {
            return None;
        }
    }
    saw_letter.then(|| column.saturating_sub(1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Video,
}

impl MediaKind {
    pub fn from_mime(mime: &str) -> Option<Self> {
        let mime = mime
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if mime.starts_with("audio/") {
            Some(Self::Audio)
        } else if mime.starts_with("video/") {
            Some(Self::Video)
        } else {
            None
        }
    }
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Audio => "音频",
            Self::Video => "视频",
        }
    }
}

/// 与 `packages/shared/src/media-preview.ts` 的扩展名表一致。
pub fn media_preview_format(path: &std::path::Path) -> Option<(MediaKind, &'static str)> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" => Some((MediaKind::Video, "video/mp4")),
        "mov" => Some((MediaKind::Video, "video/quicktime")),
        "webm" => Some((MediaKind::Video, "video/webm")),
        "m4v" => Some((MediaKind::Video, "video/x-m4v")),
        "mp3" => Some((MediaKind::Audio, "audio/mpeg")),
        "wav" => Some((MediaKind::Audio, "audio/wav")),
        "m4a" => Some((MediaKind::Audio, "audio/mp4")),
        "ogg" => Some((MediaKind::Audio, "audio/ogg")),
        "opus" => Some((MediaKind::Audio, "audio/opus")),
        "flac" => Some((MediaKind::Audio, "audio/flac")),
        "weba" => Some((MediaKind::Audio, "audio/webm")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn build_zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            writer.start_file(*name, options).expect("start file");
            writer.write_all(content.as_bytes()).expect("write file");
        }
        writer.finish().expect("finish zip").into_inner()
    }

    #[test]
    fn extracts_docx_paragraphs_and_tables_as_text() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>NIBI</w:t></w:r></w:p>
    <w:p><w:r><w:t>第二段</w:t><w:tab/><w:t>带制表</w:t></w:r></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body>
</w:document>"#;
        let bytes = build_zip(&[("word/document.xml", xml)]);
        let text = preview_document_bytes(DocumentKind::Docx, &bytes).expect("docx");
        assert!(text.text.contains("Hello NIBI"));
        assert!(text.text.contains("第二段\t带制表"));
        assert!(text.text.contains('A'));
        assert!(text.text.contains('B'));
        assert_eq!(text.page_count, None);
    }

    #[test]
    fn extracts_xlsx_shared_strings_and_inline_values() {
        let workbook = r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="汇总" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let rels = r#"<Relationships>
<Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let shared = r#"<sst><si><t>姓名</t></si><si><t>分数</t></si></sst>"#;
        let sheet = r#"<worksheet><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>张三</t></is></c><c r="B2"><v>95</v></c></row>
</sheetData></worksheet>"#;
        let bytes = build_zip(&[
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", rels),
            ("xl/sharedStrings.xml", shared),
            ("xl/worksheets/sheet1.xml", sheet),
        ]);
        let text = preview_document_bytes(DocumentKind::Xlsx, &bytes).expect("xlsx");
        assert!(text.text.contains("=== 汇总 ==="));
        assert!(text.text.contains("姓名\t分数"));
        assert!(text.text.contains("张三\t95"));
    }

    #[test]
    fn extracts_pdf_text_with_page_markers() {
        let stream = "BT /F1 12 Tf 72 720 Td (Hello PDF) Tj ET";
        let objects = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_owned(),
            "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
            format!("5 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n", stream.len(), stream),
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
        let result = preview_document_bytes(DocumentKind::Pdf, pdf.as_bytes()).expect("pdf");
        assert_eq!(result.page_count, Some(1));
        assert!(result.text.contains("第 1 页"), "{}", result.text);
        assert!(result.text.contains("Hello PDF"), "{}", result.text);
    }

    #[test]
    fn detects_media_formats_and_kinds() {
        assert_eq!(
            media_preview_format(std::path::Path::new("C:\\clip\\DEMO.MP4")),
            Some((MediaKind::Video, "video/mp4"))
        );
        assert_eq!(
            media_preview_format(std::path::Path::new("sound.flac")),
            Some((MediaKind::Audio, "audio/flac"))
        );
        assert_eq!(media_preview_format(std::path::Path::new("clip.mkv")), None);
        assert_eq!(
            DocumentKind::from_path(std::path::Path::new("report.PDF")),
            Some(DocumentKind::Pdf)
        );
        assert_eq!(
            DocumentKind::from_path(std::path::Path::new("book.docx")),
            Some(DocumentKind::Docx)
        );
        assert_eq!(
            DocumentKind::from_path(std::path::Path::new("sheet.xlsx")),
            Some(DocumentKind::Xlsx)
        );
    }
}
