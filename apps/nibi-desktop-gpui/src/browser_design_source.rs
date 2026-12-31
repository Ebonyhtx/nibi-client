//! 设计模式源文件定位与写回（W2-08）：轻量 HTML 源码树（保留字节偏移）、
//! style 声明合并、只含文字元素改写、`:root` CSS 变量定位、原子写与栈条目。
//!
//! 只改目标元素开始标签里的 `style` 属性、只含文字元素的文字、或 `:root`/`html` 规则里
//! 一条 CSS 变量声明的值；文件其余字节原样保留。找不到或对不上就返回 None/失败，不写。

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::browser_design::{
    DESIGN_LONG_TEXT_LIMIT, DESIGN_SHORT_TEXT_LIMIT, DESIGN_SOURCE_MAX_BYTES, DesignSourcePath,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceValue {
    pub start: usize,
    pub end: usize,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceElementLocation {
    pub start_tag: Range<usize>,
    pub style: Option<SourceValue>,
    pub text: Option<SourceValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementChange {
    pub selector: String,
    pub style_before: Option<String>,
    pub style_after: Option<String>,
    pub text_before: Option<String>,
    pub text_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableChange {
    pub name: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignWriteEntry {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
    pub elements: Vec<ElementChange>,
    pub variables: Vec<VariableChange>,
}

// ── 轻量 HTML 源码树 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct SourceAttr {
    name: String,
    value: String,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone)]
enum ChildNode {
    Element,
    Text {
        start: usize,
        end: usize,
        value: String,
    },
    Comment,
}

#[derive(Debug, Clone)]
struct SourceElement {
    tag: String,
    attrs: Vec<SourceAttr>,
    child_nodes: Vec<ChildNode>,
    elements: Vec<usize>,
    start_tag: Option<Range<usize>>,
    end_tag: Option<Range<usize>>,
}

impl SourceElement {
    fn attr(&self, name: &str) -> Option<&SourceAttr> {
        self.attrs.iter().find(|attr| attr.name == name)
    }

    fn attr_value(&self, name: &str) -> Option<String> {
        self.attr(name).map(|attr| attr.value.clone())
    }
}

struct HtmlSource {
    elements: Vec<SourceElement>,
    html: usize,
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const RAW_TEXT_TAGS: &[&str] = &[
    "script", "style", "textarea", "title", "noscript", "template",
];

const TOKEN_RAW_TEXT_TAGS: &[&str] = &["script", "style", "textarea", "title", "noscript"];

const HEAD_TAGS: &[&str] = &[
    "base", "basefont", "bgsound", "link", "meta", "noframes", "script", "style", "title",
    "noscript", "template",
];

const P_CLOSING_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "search",
    "section",
    "table",
    "ul",
];

fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut output = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'&' {
            let start = index;
            while index < bytes.len() && bytes[index] != b'&' {
                index += 1;
            }
            output.push_str(&raw[start..index]);
            continue;
        }
        let Some(semicolon) = raw[index..].find(';').map(|offset| index + offset) else {
            output.push('&');
            index += 1;
            continue;
        };
        let entity = &raw[index + 1..semicolon];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(character) = decoded {
            output.push(character);
            index = semicolon + 1;
        } else {
            output.push('&');
            index += 1;
        }
    }
    output
}

fn escape_attribute(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;")
}

fn escape_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn parse_attributes(source: &str, mut index: usize, end_limit: usize) -> (Vec<SourceAttr>, bool) {
    let bytes = source.as_bytes();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    while index < end_limit {
        while index < end_limit && is_whitespace(bytes[index]) {
            index += 1;
        }
        if index >= end_limit {
            break;
        }
        if bytes[index] == b'>' {
            break;
        }
        if bytes[index] == b'/' {
            if index + 1 < end_limit && bytes[index + 1] == b'>' {
                self_closing = true;
                break;
            }
            index += 1;
            continue;
        }
        let name_start = index;
        while index < end_limit
            && !is_whitespace(bytes[index])
            && !matches!(bytes[index], b'=' | b'>' | b'/')
        {
            index += 1;
        }
        let name = source[name_start..index].to_ascii_lowercase();
        while index < end_limit && is_whitespace(bytes[index]) {
            index += 1;
        }
        let mut value = String::new();
        if index < end_limit && bytes[index] == b'=' {
            index += 1;
            while index < end_limit && is_whitespace(bytes[index]) {
                index += 1;
            }
            if index < end_limit && (bytes[index] == b'"' || bytes[index] == b'\'') {
                let quote = bytes[index];
                index += 1;
                let value_start = index;
                while index < end_limit && bytes[index] != quote {
                    index += 1;
                }
                value = decode_entities(&source[value_start..index]);
                if index < end_limit {
                    index += 1;
                }
            } else {
                let value_start = index;
                while index < end_limit && !is_whitespace(bytes[index]) && bytes[index] != b'>' {
                    index += 1;
                }
                value = decode_entities(&source[value_start..index]);
            }
        }
        let end = index;
        if !name.is_empty() {
            attrs.push(SourceAttr {
                name,
                value,
                start: name_start,
                end,
            });
        }
    }
    (attrs, self_closing)
}

struct SourceBuilder {
    doc: HtmlSource,
    stack: Vec<usize>,
    mode: ParseMode,
    head: Option<usize>,
    body: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseMode {
    BeforeHtml,
    BeforeHead,
    InHead,
    AfterHead,
    InBody,
}

impl SourceBuilder {
    fn new() -> Self {
        Self {
            doc: HtmlSource {
                elements: Vec::new(),
                html: 0,
            },
            stack: Vec::new(),
            mode: ParseMode::BeforeHtml,
            head: None,
            body: None,
        }
    }

    fn push_element(
        &mut self,
        tag: &str,
        attrs: Vec<SourceAttr>,
        start_tag: Option<Range<usize>>,
        parent: Option<usize>,
    ) -> usize {
        let id = self.doc.elements.len();
        self.doc.elements.push(SourceElement {
            tag: tag.to_owned(),
            attrs,
            child_nodes: Vec::new(),
            elements: Vec::new(),
            start_tag,
            end_tag: None,
        });
        if let Some(parent) = parent {
            self.doc.elements[parent]
                .child_nodes
                .push(ChildNode::Element);
            self.doc.elements[parent].elements.push(id);
        }
        id
    }

    fn current(&self) -> Option<usize> {
        self.stack.last().copied()
    }

    fn ensure_html(&mut self) -> usize {
        if self.doc.elements.is_empty() {
            let html = self.push_element("html", Vec::new(), None, None);
            self.doc.html = html;
            self.stack.push(html);
        }
        self.doc.html
    }

    fn ensure_head(&mut self) -> usize {
        let html = self.ensure_html();
        if let Some(head) = self.head {
            return head;
        }
        let head = self.push_element("head", Vec::new(), None, Some(html));
        self.head = Some(head);
        head
    }

    fn ensure_body(&mut self) -> usize {
        let html = self.ensure_html();
        let _ = self.ensure_head();
        if let Some(body) = self.body {
            return body;
        }
        let body = self.push_element("body", Vec::new(), None, Some(html));
        self.body = Some(body);
        self.stack = vec![html, body];
        self.mode = ParseMode::InBody;
        body
    }

    fn append_text(&mut self, start: usize, end: usize, value: String) {
        if let Some(parent) = self.current() {
            self.doc.elements[parent]
                .child_nodes
                .push(ChildNode::Text { start, end, value });
        }
    }

    fn append_comment(&mut self) {
        if let Some(parent) = self.current() {
            self.doc.elements[parent]
                .child_nodes
                .push(ChildNode::Comment);
        }
    }

    fn pop_until(&mut self, tag: &str, end_tag: Range<usize>) {
        if let Some(position) = self
            .stack
            .iter()
            .rposition(|id| self.doc.elements[*id].tag == tag)
        {
            if let Some(id) = self.stack.get(position).copied() {
                self.doc.elements[id].end_tag = Some(end_tag);
            }
            self.stack.truncate(position);
        }
    }

    fn auto_close_for(&mut self, tag: &str) {
        if P_CLOSING_TAGS.contains(&tag)
            && let Some(position) = self
                .stack
                .iter()
                .rposition(|id| self.doc.elements[*id].tag == "p")
        {
            if let Some(id) = self.stack.get(position).copied() {
                self.doc.elements[id].end_tag = None;
            }
            self.stack.truncate(position);
        }
        let close_same = |builder: &mut Self, tag: &str, boundary: &[&str]| {
            if let Some(position) = builder
                .stack
                .iter()
                .rposition(|id| builder.doc.elements[*id].tag == tag)
            {
                let blocked = builder.stack[position..].iter().any(|id| {
                    let candidate = builder.doc.elements[*id].tag.as_str();
                    boundary.contains(&candidate)
                });
                if !blocked {
                    builder.stack.truncate(position);
                }
            }
        };
        match tag {
            "li" => close_same(self, "li", &["ul", "ol"]),
            "dt" | "dd" => close_same(self, "dt", &["dl"]),
            "option" => close_same(self, "option", &["select"]),
            "tr" => close_same(self, "tr", &["table", "tbody", "thead", "tfoot"]),
            "td" | "th" => {
                close_same(self, "td", &["tr", "table"]);
                close_same(self, "th", &["tr", "table"]);
            }
            _ => {}
        }
    }

    fn ensure_table_section(&mut self, tag: &str) {
        if tag == "tr" {
            let table = self
                .stack
                .iter()
                .rposition(|id| self.doc.elements[*id].tag == "table");
            let Some(table_pos) = table else {
                return;
            };
            let has_section = self.stack[table_pos + 1..].iter().any(|id| {
                matches!(
                    self.doc.elements[*id].tag.as_str(),
                    "tbody" | "thead" | "tfoot"
                )
            });
            if !has_section {
                let table_id = self.stack[table_pos];
                let tbody = self.push_element("tbody", Vec::new(), None, Some(table_id));
                self.stack.truncate(table_pos + 1);
                self.stack.push(tbody);
            }
        } else if tag == "td" || tag == "th" {
            let has_row = self
                .stack
                .iter()
                .any(|id| self.doc.elements[*id].tag == "tr");
            if !has_row {
                self.auto_close_for("tr");
                if let Some(table_pos) = self
                    .stack
                    .iter()
                    .rposition(|id| self.doc.elements[*id].tag == "table")
                {
                    let table_id = self.stack[table_pos];
                    let tbody = self.push_element("tbody", Vec::new(), None, Some(table_id));
                    self.stack.truncate(table_pos + 1);
                    self.stack.push(tbody);
                    let tr = self.push_element("tr", Vec::new(), None, Some(tbody));
                    self.stack.push(tr);
                }
            }
        }
    }

    #[allow(clippy::needless_return, clippy::collapsible_if)]
    fn handle_start_tag(
        &mut self,
        source: &str,
        tag: &str,
        attrs: Vec<SourceAttr>,
        start_tag: Range<usize>,
        cursor: &mut usize,
    ) {
        match self.mode {
            ParseMode::BeforeHtml => {
                let html = self.ensure_html();
                if tag == "html" {
                    self.doc.elements[html].attrs = attrs;
                    self.doc.elements[html].start_tag = Some(start_tag);
                    self.mode = ParseMode::BeforeHead;
                    return;
                }
                self.mode = ParseMode::BeforeHead;
                self.handle_start_tag(source, tag, attrs, start_tag, cursor);
                return;
            }
            ParseMode::BeforeHead => {
                let html = self.ensure_html();
                if tag == "html" {
                    if self.doc.elements[html].start_tag.is_none() {
                        self.doc.elements[html].attrs = attrs;
                        self.doc.elements[html].start_tag = Some(start_tag);
                    }
                    return;
                }
                if tag == "head" {
                    let head = self.push_element("head", attrs, Some(start_tag), Some(html));
                    self.head = Some(head);
                    self.stack = vec![html, head];
                    self.mode = ParseMode::InHead;
                    return;
                }
                if tag == "body" {
                    let head = self.ensure_head();
                    let head_implicit = self.doc.elements[head].start_tag.is_none();
                    let _ = head_implicit;
                    let body = self.push_element("body", attrs, Some(start_tag), Some(html));
                    self.body = Some(body);
                    self.stack = vec![html, body];
                    self.mode = ParseMode::InBody;
                    return;
                }
                let head = self.ensure_head();
                if HEAD_TAGS.contains(&tag) {
                    self.stack = vec![html, head];
                    self.mode = ParseMode::InHead;
                    self.handle_in_head(source, tag, attrs, start_tag, cursor);
                } else {
                    self.mode = ParseMode::AfterHead;
                    self.handle_start_tag(source, tag, attrs, start_tag, cursor);
                }
                return;
            }
            ParseMode::InHead => {
                if tag == "html" {
                    return;
                }
                if tag == "head" {
                    return;
                }
                if tag == "body" {
                    self.pop_head();
                    let html = self.doc.html;
                    let body = self.push_element("body", attrs, Some(start_tag), Some(html));
                    self.body = Some(body);
                    self.stack = vec![html, body];
                    self.mode = ParseMode::InBody;
                    return;
                }
                if HEAD_TAGS.contains(&tag) {
                    self.handle_in_head(source, tag, attrs, start_tag, cursor);
                    return;
                }
                self.pop_head();
                self.mode = ParseMode::AfterHead;
                self.handle_start_tag(source, tag, attrs, start_tag, cursor);
                return;
            }
            ParseMode::AfterHead => {
                if tag == "body" {
                    let html = self.doc.html;
                    let body = self.push_element("body", attrs, Some(start_tag), Some(html));
                    self.body = Some(body);
                    self.stack = vec![html, body];
                    self.mode = ParseMode::InBody;
                    return;
                }
                if tag == "html" || tag == "head" {
                    return;
                }
                if HEAD_TAGS.contains(&tag)
                    && let Some(head) = self.head
                {
                    let html = self.doc.html;
                    self.stack = vec![html, head];
                    self.handle_in_head(source, tag, attrs, start_tag, cursor);
                    self.stack = vec![html];
                    if let Some(body) = self.body {
                        self.stack.push(body);
                    }
                    return;
                }
                self.ensure_body();
                self.handle_in_body(source, tag, attrs, start_tag, cursor);
                return;
            }
            ParseMode::InBody => {
                self.handle_in_body(source, tag, attrs, start_tag, cursor);
            }
        }
    }

    fn pop_head(&mut self) {
        if let Some(head) = self.head
            && let Some(position) = self.stack.iter().rposition(|id| *id == head)
        {
            self.stack.truncate(position);
        }
        self.stack = vec![self.doc.html];
        self.mode = ParseMode::AfterHead;
    }

    fn handle_in_head(
        &mut self,
        _source: &str,
        tag: &str,
        attrs: Vec<SourceAttr>,
        start_tag: Range<usize>,
        _cursor: &mut usize,
    ) {
        let parent = self.current().unwrap_or_else(|| self.ensure_head());
        let id = self.push_element(tag, attrs, Some(start_tag), Some(parent));
        if !VOID_TAGS.contains(&tag) {
            self.stack.push(id);
        }
    }

    fn handle_in_body(
        &mut self,
        _source: &str,
        tag: &str,
        attrs: Vec<SourceAttr>,
        start_tag: Range<usize>,
        _cursor: &mut usize,
    ) {
        if tag == "html" || tag == "head" {
            return;
        }
        if tag == "body" {
            if let Some(body) = self.body
                && self.doc.elements[body].start_tag.is_none()
            {
                self.doc.elements[body].attrs = attrs;
                self.doc.elements[body].start_tag = Some(start_tag);
            }
            return;
        }
        self.auto_close_for(tag);
        self.ensure_table_section(tag);
        if tag == "tr" || tag == "td" || tag == "th" {
            // 确保刚由 ensure_table_section 补出的 tbody/tr 位于当前父元素。
            if let Some(position) = self.stack.iter().rposition(|id| {
                matches!(
                    self.doc.elements[*id].tag.as_str(),
                    "tbody" | "thead" | "tfoot"
                )
            }) && !self
                .stack
                .iter()
                .any(|id| self.doc.elements[*id].tag == "tr")
                && tag != "tr"
                && let Some(table_pos) = self
                    .stack
                    .iter()
                    .rposition(|id| self.doc.elements[*id].tag == "table")
            {
                let table_id = self.stack[table_pos];
                let _ = position;
                let tr = self.push_element("tr", Vec::new(), None, Some(table_id));
                self.stack.truncate(table_pos + 1);
                self.stack.push(tr);
            }
        }
        let parent = self.current().unwrap_or_else(|| self.ensure_body());
        let id = self.push_element(tag, attrs, Some(start_tag), Some(parent));
        if !VOID_TAGS.contains(&tag) {
            self.stack.push(id);
        }
    }

    fn handle_end_tag(&mut self, tag: &str, start: usize, end: usize) {
        if tag == "head" && self.mode == ParseMode::InHead {
            if let Some(head) = self.head
                && let Some(position) = self.stack.iter().rposition(|id| *id == head)
            {
                self.doc.elements[head].end_tag = Some(start..end);
                self.stack.truncate(position);
            }
            self.stack = vec![self.doc.html];
            self.mode = ParseMode::AfterHead;
            return;
        }
        if self.stack.len() <= 1 && self.mode != ParseMode::InBody {
            return;
        }
        self.pop_until(tag, start..end);
    }

    fn finish(mut self) -> HtmlSource {
        if self.doc.elements.is_empty() {
            let _ = self.ensure_html();
            let _ = self.ensure_head();
            let _ = self.ensure_body();
        }
        self.doc
    }
}

fn parse_html(source: &str) -> HtmlSource {
    let bytes = source.as_bytes();
    let mut builder = SourceBuilder::new();
    let mut index = 0;
    let mut text_start = 0;

    let flush_text = |builder: &mut SourceBuilder, start: usize, end: usize| {
        if end > start {
            let raw = &source[start..end];
            builder.append_text(start, end, decode_entities(raw));
        }
    };

    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let next = bytes.get(index + 1).copied();
        // 注释 / 声明
        if source[index..].starts_with("<!--") {
            flush_text(&mut builder, text_start, index);
            let end = source[index + 4..]
                .find("-->")
                .map(|offset| index + 4 + offset + 3)
                .unwrap_or(bytes.len());
            builder.append_comment();
            index = end;
            text_start = index;
            continue;
        }
        if next == Some(b'!') || next == Some(b'?') {
            flush_text(&mut builder, text_start, index);
            let end = source[index..]
                .find('>')
                .map(|offset| index + offset + 1)
                .unwrap_or(bytes.len());
            builder.append_comment();
            index = end;
            text_start = index;
            continue;
        }
        if next == Some(b'/') {
            flush_text(&mut builder, text_start, index);
            let mut cursor = index + 2;
            let name_start = cursor;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric()
                    || matches!(bytes[cursor], b'-' | b':' | b'_'))
            {
                cursor += 1;
            }
            let tag = source[name_start..cursor].to_ascii_lowercase();
            let end = source[cursor..]
                .find('>')
                .map(|offset| cursor + offset + 1)
                .unwrap_or(bytes.len());
            if !tag.is_empty() {
                builder.handle_end_tag(&tag, index, end);
            }
            index = end;
            text_start = index;
            continue;
        }
        let Some(first) = next else {
            index += 1;
            continue;
        };
        if !first.is_ascii_alphabetic() {
            index += 1;
            continue;
        }
        flush_text(&mut builder, text_start, index);
        let mut cursor = index + 1;
        while cursor < bytes.len()
            && !is_whitespace(bytes[cursor])
            && !matches!(bytes[cursor], b'>' | b'/')
        {
            cursor += 1;
        }
        let tag = source[index + 1..cursor].to_ascii_lowercase();
        // 找到开始标签的结尾（尊重属性引号）
        let tag_end = {
            let mut scan = cursor;
            let mut quote: Option<u8> = None;
            while scan < bytes.len() {
                let byte = bytes[scan];
                if let Some(active) = quote {
                    if byte == active {
                        quote = None;
                    }
                } else if byte == b'"' || byte == b'\'' {
                    quote = Some(byte);
                } else if byte == b'>' {
                    break;
                }
                scan += 1;
            }
            (scan + 1).min(bytes.len())
        };
        let attrs_end = tag_end.saturating_sub(1);
        let (attrs, _self_closing) = parse_attributes(source, cursor, attrs_end.max(cursor));
        let start_tag_range = index..tag_end;
        let is_raw = TOKEN_RAW_TEXT_TAGS.contains(&tag.as_str());
        if is_raw {
            // 先开始元素，再直接消费原始文本直到闭合标签。
            builder.handle_start_tag(source, &tag, attrs, start_tag_range.clone(), &mut cursor);
            let parent = builder.current();
            let search_start = tag_end;
            let lower_tail = source[search_start..].to_ascii_lowercase();
            let closing_marker = format!("</{tag}");
            let closing_rel = lower_tail.find(&closing_marker).and_then(|offset| {
                let absolute = search_start + offset;
                let after = bytes.get(absolute + closing_marker.len()).copied();
                (after.is_none()
                    || after
                        .is_some_and(|byte| is_whitespace(byte) || byte == b'>' || byte == b'/'))
                .then_some(absolute)
            });
            let (closing_start, closing_end) = match closing_rel {
                Some(closing) => {
                    let end = source[closing..]
                        .find('>')
                        .map(|offset| closing + offset + 1)
                        .unwrap_or(bytes.len());
                    (closing, end)
                }
                None => (bytes.len(), bytes.len()),
            };
            if let Some(parent) = parent {
                let raw = &source[tag_end..closing_start];
                let value = if tag == "title" || tag == "textarea" {
                    decode_entities(raw)
                } else {
                    raw.to_owned()
                };
                builder.doc.elements[parent]
                    .child_nodes
                    .push(ChildNode::Text {
                        start: tag_end,
                        end: closing_start,
                        value,
                    });
                if closing_rel.is_some() {
                    builder.doc.elements[parent].end_tag = Some(closing_start..closing_end);
                }
                // 弹出刚压入的原始文本元素
                if builder.stack.last().copied() == Some(parent) {
                    builder.stack.pop();
                }
            }
            index = closing_end;
            text_start = index;
            continue;
        }
        builder.handle_start_tag(source, &tag, attrs, start_tag_range, &mut cursor);
        index = tag_end;
        text_start = index;
    }
    flush_text(&mut builder, text_start, bytes.len());
    builder.finish()
}

fn element_children(doc: &HtmlSource, id: usize) -> &[usize] {
    &doc.elements[id].elements
}

pub fn locate_source_element(
    source: &str,
    path: &DesignSourcePath,
) -> Option<SourceElementLocation> {
    let doc = parse_html(source);
    let root = doc.elements[doc.html].clone();
    if root.tag != "html" {
        return None;
    }
    let mut current = doc.html;
    for step in &path.steps {
        let children = element_children(&doc, current);
        if step.siblings < 0 || step.index < 0 {
            return None;
        }
        if children.len() as i64 != step.siblings {
            return None;
        }
        let next = *children.get(step.index as usize)?;
        if doc.elements[next].tag != step.tag.to_ascii_lowercase() {
            return None;
        }
        current = next;
    }
    if doc.elements[current].attr_value("id") != path.id
        || doc.elements[current].attr_value("class") != path.class_name
    {
        return None;
    }
    let element = &doc.elements[current];
    let start_tag = element.start_tag.clone()?;
    let style = element
        .attr("style")
        .filter(|attr| attr.end <= source.len() && attr.start <= attr.end)
        .map(|attr| SourceValue {
            start: attr.start,
            end: attr.end,
            value: attr.value.clone(),
        });
    let only_text = !RAW_TEXT_TAGS.contains(&element.tag.as_str())
        && element
            .child_nodes
            .iter()
            .all(|node| matches!(node, ChildNode::Text { .. }));
    let text = if only_text {
        element.end_tag.as_ref().map(|end_tag| {
            let value = element
                .child_nodes
                .iter()
                .map(|node| match node {
                    ChildNode::Text { value, .. } => value.as_str(),
                    _ => "",
                })
                .collect::<String>();
            SourceValue {
                start: start_tag.end,
                end: end_tag.start,
                value,
            }
        })
    } else {
        None
    };
    Some(SourceElementLocation {
        start_tag,
        style,
        text,
    })
}

// ── style 声明合并 ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
enum StyleItem {
    Decl { name: String, value: String },
    Comment(String),
}

fn has_important(value: &str) -> bool {
    let lower = value.trim_end().to_ascii_lowercase();
    let Some(prefix) = lower.strip_suffix("important") else {
        return false;
    };
    prefix.trim_end().ends_with('!')
}

const RELATED_STYLE_PROPERTIES: [(&str, &[&str]); 5] = [
    ("background-color", &["background"]),
    ("font-size", &["font"]),
    ("font-weight", &["font"]),
    (
        "padding",
        &[
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ],
    ),
    (
        "border-radius",
        &[
            "border-top-left-radius",
            "border-top-right-radius",
            "border-bottom-right-radius",
            "border-bottom-left-radius",
        ],
    ),
];

fn push_declaration_item(items: &mut Vec<StyleItem>, part: &str) {
    let Some(colon) = part.find(':') else {
        return;
    };
    if colon == 0 {
        return;
    }
    let name = part[..colon].trim();
    let value = part[colon + 1..].trim();
    if !name.is_empty() && !value.is_empty() {
        items.push(StyleItem::Decl {
            name: name.to_owned(),
            value: value.to_owned(),
        });
    }
}

fn split_declarations(style: &str) -> Vec<StyleItem> {
    let bytes = style.as_bytes();
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut unclosed_comment_at: Option<usize> = None;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active) = quote {
            if byte == active && (index == 0 || bytes[index - 1] != b'\\') {
                quote = None;
            }
        } else if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let close = style[index + 2..]
                .find("*/")
                .map(|offset| index + 2 + offset);
            let comment_end = close.map(|close| close + 2).unwrap_or(bytes.len());
            if depth == 0 && style[start..index].trim().is_empty() {
                let comment = &style[index..comment_end];
                let text = match close {
                    Some(_) => comment.to_owned(),
                    None => format!("{} */", comment.trim_end()),
                };
                items.push(StyleItem::Comment(text));
                start = comment_end;
            } else if close.is_none() {
                unclosed_comment_at = Some(index);
            }
            index = comment_end;
            continue;
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'(' {
            depth += 1;
        } else if byte == b')' {
            depth = depth.saturating_sub(1);
        } else if byte == b';' && depth == 0 {
            push_declaration_item(&mut items, &style[start..index]);
            start = index + 1;
        }
        index += 1;
    }
    let tail = if unclosed_comment_at.is_some() {
        format!("{} */", style[start..].trim_end())
    } else {
        style[start..].to_owned()
    };
    push_declaration_item(&mut items, &tail);
    items
}

pub fn merge_style_declarations(style: &str, changes: &BTreeMap<String, Option<String>>) -> String {
    let targets: BTreeMap<String, Option<String>> = changes
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
        .collect();
    let items = split_declarations(style);
    let important: BTreeMap<String, bool> = items
        .iter()
        .filter_map(|item| match item {
            StyleItem::Decl { name, value } if has_important(value) => {
                Some((name.to_ascii_lowercase(), true))
            }
            _ => None,
        })
        .collect();
    let related_important: std::collections::BTreeSet<String> = targets
        .keys()
        .filter(|key| {
            RELATED_STYLE_PROPERTIES
                .iter()
                .find(|(name, _)| name == key)
                .is_some_and(|(_, related)| {
                    related.iter().any(|item| important.contains_key(*item))
                })
        })
        .cloned()
        .collect();
    let mut applied = std::collections::BTreeSet::new();
    let mut merged: Vec<StyleItem> = Vec::new();
    for item in items {
        match item {
            StyleItem::Comment(_) => merged.push(item),
            StyleItem::Decl { name, value } => {
                let key = name.to_ascii_lowercase();
                let Some(next) = targets.get(&key) else {
                    merged.push(StyleItem::Decl { name, value });
                    continue;
                };
                if related_important.contains(&key) {
                    continue;
                }
                if !applied.insert(key.clone()) {
                    continue;
                }
                if let Some(next) = next {
                    let value = if important.contains_key(&key) && !has_important(next) {
                        format!("{next} !important")
                    } else {
                        next.clone()
                    };
                    merged.push(StyleItem::Decl { name, value });
                }
            }
        }
    }
    for (name, value) in targets {
        if applied.contains(&name) {
            continue;
        }
        let Some(value) = value else {
            continue;
        };
        let forced = related_important.contains(&name) && !has_important(&value);
        let value = if forced {
            format!("{value} !important")
        } else {
            value
        };
        merged.push(StyleItem::Decl { name, value });
    }
    let joined = merged
        .iter()
        .map(|item| match item {
            StyleItem::Comment(comment) => comment.clone(),
            StyleItem::Decl { name, value } => format!("{name}: {value};"),
        })
        .collect::<Vec<_>>()
        .join(" ");
    joined.strip_suffix(';').unwrap_or(&joined).to_owned()
}

pub fn rewrite_source_element(
    source: &str,
    location: &SourceElementLocation,
    styles: &BTreeMap<String, Option<String>>,
    text: Option<&str>,
) -> Option<String> {
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    if !styles.is_empty() {
        let style = merge_style_declarations(
            location
                .style
                .as_ref()
                .map(|value| value.value.as_str())
                .unwrap_or(""),
            styles,
        );
        let attribute_text = if style.is_empty() {
            String::new()
        } else {
            format!("style=\"{}\"", escape_attribute(&style))
        };
        if let Some(existing) = &location.style {
            let remove_space = attribute_text.is_empty()
                && existing.start > 0
                && source
                    .as_bytes()
                    .get(existing.start - 1)
                    .is_some_and(|byte| is_whitespace(*byte));
            let start = if remove_space {
                existing.start - 1
            } else {
                existing.start
            };
            replacements.push((start, existing.end, attribute_text));
        } else if !attribute_text.is_empty() {
            let end = location.start_tag.end;
            let insert_at = if end >= 2 && source.as_bytes().get(end - 2) == Some(&b'/') {
                end - 2
            } else if end >= 1 {
                end - 1
            } else {
                end
            };
            replacements.push((insert_at, insert_at, format!(" {attribute_text}")));
        }
    }
    if let Some(text) = text {
        let existing = location.text.as_ref()?;
        replacements.push((existing.start, existing.end, escape_text(text)));
    }
    replacements.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut result = source.to_owned();
    for (start, end, content) in replacements {
        if start > end || end > result.len() {
            return None;
        }
        result.replace_range(start..end, &content);
    }
    Some(result)
}

fn blank_comments(css: &str) -> String {
    let mut output = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let close = css[index + 2..].find("*/").map(|offset| index + 2 + offset);
            let end = close.map(|position| position + 2).unwrap_or(bytes.len());
            for byte in bytes[index..end].iter() {
                if *byte == b'\n' {
                    output.push('\n');
                } else if *byte < 0x80 {
                    output.push(' ');
                } else {
                    // 非 ASCII 注释字符按原字节长度用空格占位，保证 UTF-8 与字节偏移一致。
                    output.push(' ');
                }
            }
            // 上面的逐字节循环处理会把多字节 UTF-8 拆成多个空格，长度不变且 ASCII。
            index = end;
        } else {
            let Some(character) = css[index..].chars().next() else {
                break;
            };
            output.push(character);
            index += character.len_utf8();
        }
    }
    output
}

fn selectors_are_root(selector: &str) -> bool {
    selector
        .split(',')
        .map(str::trim)
        .all(|part| part == ":root" || part == "html")
}

pub fn locate_source_css_variable(source: &str, name: &str) -> Option<Range<usize>> {
    let doc = parse_html(source);
    let mut found: Vec<Option<Range<usize>>> = Vec::new();
    for element in &doc.elements {
        if element.tag != "style" {
            continue;
        }
        let Some(ChildNode::Text { start, end, .. }) = element.child_nodes.first() else {
            continue;
        };
        if *start > *end || *end > source.len() {
            continue;
        }
        let css = blank_comments(&source[*start..*end]);
        let mut cursor = 0usize;
        while cursor < css.len() {
            let Some(open_rel) = css[cursor..].find('{') else {
                break;
            };
            let open = cursor + open_rel;
            let Some(close_rel) = css[open + 1..].find('}') else {
                break;
            };
            let close = open + 1 + close_rel;
            let selectors = &css[cursor..open];
            let body = &css[open + 1..close];
            let body_start = *start + open + 1;
            let root_rule = selectors_are_root(selectors);
            let mut search = 0usize;
            while search <= body.len() {
                let Some(found_rel) = body[search..].find(name) else {
                    break;
                };
                let at = search + found_rel;
                let boundary = at == 0
                    || body[..at].chars().next_back().is_some_and(|character| {
                        character == ';' || character == '{' || character.is_whitespace()
                    });
                if !boundary {
                    search = at + name.len().max(1);
                    continue;
                }
                let mut after = at + name.len();
                while after < body.len() && body.as_bytes()[after].is_ascii_whitespace() {
                    after += 1;
                }
                if body.as_bytes().get(after) != Some(&b':') {
                    search = at + name.len().max(1);
                    continue;
                }
                let raw_start = after + 1;
                let raw_end = body[raw_start..]
                    .find([';', '}'])
                    .map(|offset| raw_start + offset)
                    .unwrap_or(body.len());
                let raw = &body[raw_start..raw_end];
                let value = strip_trailing_important(raw);
                let trimmed = value.trim();
                let leading = value.len() - value.trim_start().len();
                let value_start = body_start + raw_start + leading;
                let record = Range {
                    start: value_start,
                    end: value_start + trimmed.len(),
                };
                found.push(root_rule.then_some(record));
                search = raw_end.max(at + name.len().max(1));
                if search <= at {
                    break;
                }
            }
            cursor = close + 1;
        }
    }
    if found.len() == 1 {
        found.into_iter().next().flatten()
    } else {
        None
    }
}

fn strip_trailing_important(raw: &str) -> &str {
    let trimmed_end = raw.trim_end();
    let lower = trimmed_end.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix("important") {
        let before = prefix.trim_end();
        if let Some(bang) = before.rfind('!') {
            return trimmed_end[..bang].trim_end();
        }
    }
    trimmed_end
}

pub fn rewrite_source_css_variable(source: &str, name: &str, value: &str) -> Option<String> {
    let range = locate_source_css_variable(source, name)?;
    let mut result = source.to_owned();
    result.replace_range(range, value);
    Some(result)
}

// ── 文件读写与计划 ─────────────────────────────────────────────────────────────

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn resolve_design_source_path(workspace: &Path, path: &Path) -> Result<PathBuf, String> {
    let workspace_canonical =
        std::fs::canonicalize(workspace).map_err(|error| format!("无法解析工作区路径：{error}"))?;
    let target_canonical =
        std::fs::canonicalize(path).map_err(|error| format!("无法解析源文件路径：{error}"))?;
    let relative = target_canonical
        .strip_prefix(&workspace_canonical)
        .map_err(|_| "源文件不在当前工作区内".to_owned())?;
    if relative.as_os_str().is_empty()
        || relative.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err("源文件不在当前工作区内".to_owned());
    }
    let extension = target_canonical
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if extension != "html" && extension != "htm" {
        return Err("只能写回本地 HTML 源文件".to_owned());
    }
    Ok(target_canonical)
}

pub fn read_design_source_file(workspace: &Path, path: &Path) -> Result<String, String> {
    let resolved = resolve_design_source_path(workspace, path)?;
    let metadata =
        std::fs::metadata(&resolved).map_err(|error| format!("读取源文件失败：{error}"))?;
    if !metadata.is_file() {
        return Err("源文件不是普通文件".to_owned());
    }
    if metadata.len() > DESIGN_SOURCE_MAX_BYTES as u64 {
        return Err("源文件超过 4 MB，不能写回".to_owned());
    }
    let bytes = std::fs::read(&resolved).map_err(|error| format!("读取源文件失败：{error}"))?;
    if bytes.len() > DESIGN_SOURCE_MAX_BYTES {
        return Err("源文件超过 4 MB，不能写回".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "源文件不是有效的 UTF-8".to_owned())
}

/// 写入源文件；当前内容与 `expected` 不一致时返回 `Ok(false)`，不覆盖外部改动。
pub fn write_design_source_file(
    workspace: &Path,
    path: &Path,
    expected: &str,
    content: &str,
) -> Result<bool, String> {
    if expected.len() > DESIGN_SOURCE_MAX_BYTES || content.len() > DESIGN_SOURCE_MAX_BYTES {
        return Err("源文件超过 4 MB，不能写回".to_owned());
    }
    let resolved = resolve_design_source_path(workspace, path)?;
    let current = std::fs::read(&resolved).map_err(|error| format!("读取源文件失败：{error}"))?;
    if current != expected.as_bytes() {
        return Ok(false);
    }
    let parent = resolved
        .parent()
        .ok_or_else(|| "源文件缺少父目录".to_owned())?;
    let file_name = resolved
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("source");
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = parent.join(format!(
        ".{file_name}.{}.{counter}.{nanos}.nibi-tmp",
        std::process::id()
    ));
    let write_result = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| format!("创建临时文件失败：{error}"))?;
        file.write_all(content.as_bytes())
            .map_err(|error| format!("写入临时文件失败：{error}"))?;
        file.flush()
            .map_err(|error| format!("刷新临时文件失败：{error}"))?;
        drop(file);
        if let Ok(metadata) = std::fs::metadata(&resolved) {
            let _ = std::fs::set_permissions(&temp, metadata.permissions());
        }
        std::fs::rename(&temp, &resolved).map_err(|error| format!("替换源文件失败：{error}"))?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    write_result.map(|_| true)
}

/// 写回失败来源（与旧 `DesignWriteFailureReason` 对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignWriteFailureReason {
    NotLocal,
    Read,
    NotFound,
    Changed,
    Write,
    Stale,
    Empty,
}

impl DesignWriteFailureReason {
    pub fn message_id(self) -> &'static str {
        match self {
            Self::NotLocal => "browser.design.source.pageUnavailable",
            Self::Read => "browser.design.save.readFailed",
            Self::NotFound => "browser.design.save.notFound",
            Self::Changed => "browser.design.save.changed",
            Self::Write => "browser.design.save.writeFailed",
            Self::Stale => "browser.design.save.stale",
            Self::Empty => "browser.design.save.stale",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesignWriteResult {
    Written,
    Failed(DesignWriteFailureReason),
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignUndoPlan {
    pub entry: DesignWriteEntry,
    pub redo: bool,
    pub target: String,
}

#[derive(Debug, Clone, Default)]
pub struct DesignWriteHistory {
    pub undo: Vec<DesignWriteEntry>,
    pub redo: Vec<DesignWriteEntry>,
    own_writes: VecDeque<(PathBuf, String)>,
}

impl DesignWriteHistory {
    pub fn record_commit(&mut self, entry: DesignWriteEntry) {
        self.undo.push(entry);
        self.redo.clear();
        if let Some(entry) = self.undo.last() {
            let path = entry.path.clone();
            let after = entry.after.clone();
            self.record_own_write(&path, &after);
        }
    }

    pub fn record_own_write(&mut self, path: &Path, content: &str) {
        let normalized = path.to_string_lossy().to_ascii_lowercase();
        self.own_writes
            .push_back((PathBuf::from(normalized), content.to_owned()));
        while self.own_writes.len() > 4 {
            self.own_writes.pop_front();
        }
    }

    pub fn is_own_write(&mut self, path: &Path, current: &str) -> bool {
        let normalized = PathBuf::from(path.to_string_lossy().to_ascii_lowercase());
        if let Some(index) = self
            .own_writes
            .iter()
            .rposition(|(entry_path, content)| *entry_path == normalized && content == current)
        {
            for _ in 0..=index {
                self.own_writes.pop_front();
            }
            true
        } else {
            self.own_writes.clear();
            false
        }
    }

    pub fn prepare_step(
        &mut self,
        path: &Path,
        current: &str,
        redo: bool,
    ) -> Result<Option<DesignUndoPlan>, DesignWriteFailureReason> {
        let stack = if redo { &self.redo } else { &self.undo };
        let entry = stack
            .last()
            .filter(|entry| entry.path == path)
            .cloned()
            .ok_or(DesignWriteFailureReason::Empty)?;
        let expected = if redo {
            entry.before.as_str()
        } else {
            entry.after.as_str()
        };
        if current != expected {
            self.undo.clear();
            self.redo.clear();
            return Err(DesignWriteFailureReason::Changed);
        }
        let target = if redo {
            entry.after.clone()
        } else {
            entry.before.clone()
        };
        Ok(Some(DesignUndoPlan {
            entry,
            redo,
            target,
        }))
    }

    pub fn apply_step(&mut self, plan: DesignUndoPlan) {
        if plan.redo {
            self.redo.pop();
            let target = plan.target.clone();
            self.record_own_write(&plan.entry.path, &target);
            self.undo.push(DesignWriteEntry {
                before: plan.entry.before,
                after: plan.target,
                ..plan.entry
            });
        } else {
            self.undo.pop();
            let target = plan.target.clone();
            self.record_own_write(&plan.entry.path, &target);
            self.redo.push(DesignWriteEntry {
                before: plan.target,
                after: plan.entry.after,
                ..plan.entry
            });
        }
    }
}

/// 单条元素编解码计划（供批量 commit 逐条叠加）。
#[derive(Debug, Clone)]
pub struct DesignElementEdit {
    pub selector: String,
    pub source: DesignSourcePath,
    pub styles: BTreeMap<String, Option<String>>,
    pub text: Option<String>,
    pub fallback_style: Option<String>,
    pub fallback_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedElementCommit {
    pub after: String,
    pub changes: Vec<ElementChange>,
}

pub fn plan_element_commit(
    source: &str,
    edits: &[DesignElementEdit],
) -> Option<PlannedElementCommit> {
    let mut after = source.to_owned();
    let mut changes = Vec::new();
    for edit in edits {
        let location = locate_source_element(&after, &edit.source)?;
        let style_before = location.style.as_ref().map(|value| value.value.clone());
        let text_before = if edit.text.is_some() {
            Some(location.text.as_ref()?.value.clone())
        } else if edit.fallback_text.is_some() {
            location.text.as_ref().map(|value| value.value.clone())
        } else {
            None
        };
        let next = rewrite_source_element(&after, &location, &edit.styles, edit.text.as_deref())?;
        let verified = locate_source_element(&next, &edit.source)?;
        changes.push(ElementChange {
            selector: edit.selector.clone(),
            style_before: style_before.or_else(|| edit.fallback_style.clone()),
            style_after: verified.style.map(|value| value.value),
            text_before,
            text_after: edit.text.clone(),
        });
        after = next;
    }
    Some(PlannedElementCommit { after, changes })
}

pub fn plan_variable_commit(
    source: &str,
    name: &str,
    value: &str,
) -> Option<(String, VariableChange)> {
    let range = locate_source_css_variable(source, name)?;
    let before = source[range.clone()].to_owned();
    let mut after = source.to_owned();
    after.replace_range(range, value);
    Some((
        after,
        VariableChange {
            name: name.to_owned(),
            before,
            after: value.to_owned(),
        },
    ))
}

/// 把事件里携带的文字截到设计模式上限（供 UI/动作复用）。
pub fn clamp_design_text(text: &str) -> Option<String> {
    let trimmed_len = text.trim().len();
    if trimmed_len == 0 {
        return None;
    }
    let max = DESIGN_LONG_TEXT_LIMIT;
    let short = DESIGN_SHORT_TEXT_LIMIT;
    let _ = (max, short);
    Some(if text.chars().count() > max {
        text.chars().take(max).collect()
    } else {
        text.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser_design::DesignSourceStep;

    fn source_path(
        steps: Vec<(&str, i64, i64)>,
        id: Option<&str>,
        class_name: Option<&str>,
    ) -> DesignSourcePath {
        DesignSourcePath {
            steps: steps
                .into_iter()
                .map(|(tag, index, siblings)| DesignSourceStep {
                    tag: tag.to_owned(),
                    index,
                    siblings,
                })
                .collect(),
            id: id.map(str::to_owned),
            class_name: class_name.map(str::to_owned),
        }
    }

    #[test]
    fn locates_and_rewrites_style_and_text_preserving_other_bytes() {
        let source = "<!doctype html>\n<html>\n<head><title>T</title></head>\n<body>\n  <!-- keep -->\n  <div class=\"card\" id=\"a\" style=\"color: red\">\n    <p id=\"p\">Hello &amp; world</p>\n    <button class=\"btn\">Go</button>\n  </div>\n</body>\n</html>\n";
        let path = source_path(vec![("body", 1, 2), ("div", 0, 1)], Some("a"), Some("card"));
        let location = locate_source_element(source, &path).expect("locate");
        assert_eq!(location.style.as_ref().unwrap().value, "color: red");
        let mut changes = BTreeMap::new();
        changes.insert("color".to_owned(), Some("blue".to_owned()));
        let next = rewrite_source_element(source, &location, &changes, None).expect("rewrite");
        assert!(next.contains("<div class=\"card\" id=\"a\" style=\"color: blue\">"));
        assert!(next.contains("<p id=\"p\">Hello &amp; world</p>"));
        assert!(next.contains("<!-- keep -->"));

        let p_path = source_path(
            vec![("body", 1, 2), ("div", 0, 1), ("p", 0, 2)],
            Some("p"),
            None,
        );
        let p_location = locate_source_element(source, &p_path).expect("p");
        assert_eq!(p_location.text.as_ref().unwrap().value, "Hello & world");
        let next = rewrite_source_element(source, &p_location, &BTreeMap::new(), Some("A < B & C"))
            .expect("text rewrite");
        assert!(next.contains("<p id=\"p\">A &lt; B &amp; C</p>"));

        let button_path = source_path(
            vec![("body", 1, 2), ("div", 0, 1), ("button", 1, 2)],
            None,
            Some("btn"),
        );
        let button = locate_source_element(source, &button_path).expect("button");
        let mut styles = BTreeMap::new();
        styles.insert("color".to_owned(), Some("green".to_owned()));
        let next = rewrite_source_element(source, &button, &styles, None).expect("insert style");
        assert!(next.contains("<button class=\"btn\" style=\"color: green\">Go</button>"));
    }

    #[test]
    fn rejects_stale_source_paths_and_non_text_rewrites() {
        let source = "<html><head></head><body><div class=\"a\"><span>x</span><span>y</span></div></body></html>";
        let wrong_siblings = source_path(vec![("body", 1, 2), ("div", 0, 2)], None, Some("a"));
        assert!(locate_source_element(source, &wrong_siblings).is_none());
        let wrong_class = source_path(vec![("body", 1, 2), ("div", 0, 1)], None, Some("b"));
        assert!(locate_source_element(source, &wrong_class).is_none());
        let div_path = source_path(vec![("body", 1, 2), ("div", 0, 1)], None, Some("a"));
        let location = locate_source_element(source, &div_path).expect("div");
        assert!(location.text.is_none());
        assert!(rewrite_source_element(source, &location, &BTreeMap::new(), Some("x")).is_none());
        let script = "<html><head></head><body><script id=\"s\">var a=1;</script></body></html>";
        let script_path = source_path(vec![("body", 1, 2), ("script", 0, 1)], Some("s"), None);
        let location = locate_source_element(script, &script_path).expect("script");
        assert!(location.text.is_none());
    }

    #[test]
    fn merges_style_declarations_comments_duplicates_and_important() {
        let mut changes = BTreeMap::new();
        changes.insert("color".to_owned(), Some("blue".to_owned()));
        let merged = merge_style_declarations(
            "/* brand */ color: red; color: green; background: url(\"a;b\"); content: \";\"",
            &changes,
        );
        assert_eq!(
            merged,
            "/* brand */ color: blue; background: url(\"a;b\"); content: \";\""
        );
        let mut important = BTreeMap::new();
        important.insert("color".to_owned(), Some("blue".to_owned()));
        assert_eq!(
            merge_style_declarations("color: red !important; padding: 1px", &important),
            "color: blue !important; padding: 1px"
        );
        let mut related = BTreeMap::new();
        related.insert("background-color".to_owned(), Some("red".to_owned()));
        assert_eq!(
            merge_style_declarations("background: black !important; color: white", &related),
            "background: black !important; color: white; background-color: red !important"
        );
        let mut cleanup = BTreeMap::new();
        cleanup.insert("color".to_owned(), Some("   ".to_owned()));
        let merged = merge_style_declarations("color: red", &cleanup);
        assert_eq!(merged, "color:    ");
        let mut remove = BTreeMap::new();
        remove.insert("color".to_owned(), None);
        assert_eq!(
            merge_style_declarations("color: red; margin: 0", &remove),
            "margin: 0"
        );
        assert_eq!(
            merge_style_declarations("color: red; /* unclosed", &remove),
            "/* unclosed */"
        );
    }

    #[test]
    fn deletes_style_attribute_with_preceding_whitespace() {
        let source =
            "<html><head></head><body><div id=\"x\" style=\"color: red\">Hi</div></body></html>";
        let path = source_path(vec![("body", 1, 2), ("div", 0, 1)], Some("x"), None);
        let location = locate_source_element(source, &path).expect("div");
        let mut changes = BTreeMap::new();
        changes.insert("color".to_owned(), None);
        let next = rewrite_source_element(source, &location, &changes, None).expect("remove");
        assert!(next.contains("<div id=\"x\">Hi</div>"));
    }

    #[test]
    fn locates_css_variables_only_in_root_rules_and_unambiguously() {
        let source = "<html><head><style>\n/* --brand: x; */\n:root { --brand: red !important; --other: 1px; }\n.card { --brand-alt: blue; }\n</style></head><body></body></html>";
        let range = locate_source_css_variable(source, "--brand").expect("range");
        assert_eq!(&source[range.clone()], "red");
        let next = rewrite_source_css_variable(source, "--brand", "#0af").expect("rewrite");
        assert!(next.contains(":root { --brand: #0af !important; --other: 1px; }"));
        assert!(next.contains(".card { --brand-alt: blue; }"));
        assert!(next.contains("/* --brand: x; */"));
        assert!(locate_source_css_variable(source, "--missing").is_none());
        let ambiguous =
            "<html><head><style>:root { --a: 1 } .x { --a: 2 }</style></head><body></body></html>";
        assert!(locate_source_css_variable(ambiguous, "--a").is_none());
        let media = "<html><head><style>:root { --a: 1 } @media (min-width: 1px) { :root { --a: 2 } }</style></head><body></body></html>";
        assert!(locate_source_css_variable(media, "--a").is_none());
        let html_rule =
            "<html><head><style>html, :root { --a: 1 }</style></head><body></body></html>";
        let range = locate_source_css_variable(html_rule, "--a").expect("html rule");
        assert_eq!(&html_rule[range], "1");
    }

    #[test]
    fn plans_commit_and_writes_source_file_with_expected_content() {
        let dir = std::env::temp_dir().join(format!(
            "nibi-design-test-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("page.html");
        let source = "<html><head></head><body><p id=\"p\">Hi</p></body></html>";
        std::fs::write(&path, source).expect("seed");
        assert_eq!(read_design_source_file(&dir, &path).expect("read"), source);
        let path_info = source_path(vec![("body", 1, 2), ("p", 0, 1)], Some("p"), None);
        let mut styles = BTreeMap::new();
        styles.insert("color".to_owned(), Some("red".to_owned()));
        let plan = plan_element_commit(
            source,
            &[DesignElementEdit {
                selector: "#p".to_owned(),
                source: path_info.clone(),
                styles,
                text: Some("Hello".to_owned()),
                fallback_style: None,
                fallback_text: None,
            }],
        )
        .expect("plan");
        assert!(
            plan.after
                .contains("<p id=\"p\" style=\"color: red\">Hello</p>")
        );
        assert!(!write_design_source_file(&dir, &path, "stale", &plan.after).expect("write"));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), source);
        assert!(write_design_source_file(&dir, &path, source, &plan.after).expect("write"));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), plan.after);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_steps_undo_redo_and_tracks_own_writes() {
        let path = PathBuf::from("C:/work/page.html");
        let mut history = DesignWriteHistory::default();
        history.record_commit(DesignWriteEntry {
            path: path.clone(),
            before: "a".to_owned(),
            after: "b".to_owned(),
            elements: Vec::new(),
            variables: Vec::new(),
        });
        assert!(history.is_own_write(&path, "b"));
        assert!(!history.is_own_write(&path, "c"));
        let plan = history
            .prepare_step(&path, "b", false)
            .expect("undo allowed")
            .expect("plan");
        assert_eq!(plan.target, "a");
        history.apply_step(plan);
        assert_eq!(history.undo.len(), 0);
        assert_eq!(history.redo.len(), 1);
        let redo = history
            .prepare_step(&path, "a", true)
            .expect("redo allowed")
            .expect("plan");
        assert_eq!(redo.target, "b");
        history.apply_step(redo);
        assert_eq!(history.undo.len(), 1);
        let error = history.prepare_step(&path, "external", false).unwrap_err();
        assert_eq!(error, DesignWriteFailureReason::Changed);
        assert!(history.undo.is_empty() && history.redo.is_empty());
    }
}
