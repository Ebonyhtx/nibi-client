//! 内置浏览器设计模式引擎（W2-08）：页面运行时脚本、事件/回复解析、本地预览 URL 映射、
//! 源文件定位/写回（style / text / :root CSS 变量）、撤销重做栈与元素截图几何。
//!
//! 页面运行时来自 `packages/design-runtime`（版本 22），编译产物内嵌在
//! `assets/design_runtime.js`，不依赖 Node；所有来自页面的值都按旧 `hostScripts.ts`
//! 的上限逐字段校验并截断，写回源码前必须通过路径/内容一致性校验。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use url::Url;

pub use crate::browser_design_source::{
    DesignElementEdit, DesignWriteEntry, DesignWriteFailureReason, DesignWriteHistory,
    DesignWriteResult, ElementChange, PlannedElementCommit, SourceElementLocation, VariableChange,
    clamp_design_text, locate_source_css_variable, locate_source_element, merge_style_declarations,
    plan_element_commit, plan_variable_commit, read_design_source_file,
    rewrite_source_css_variable, rewrite_source_element, write_design_source_file,
};

pub const DESIGN_RUNTIME_VERSION: &str = "22";
pub const DESIGN_LONG_TEXT_LIMIT: usize = 6000;
pub const DESIGN_SHORT_TEXT_LIMIT: usize = 500;
pub const DESIGN_TOKEN_LIMIT: usize = 120;
pub const DESIGN_URL_LIMIT: usize = 2048;
pub const DESIGN_ATTRIBUTES_LIMIT: usize = 24;
pub const DESIGN_CSS_VARIABLES_LIMIT: usize = 24;
pub const DESIGN_VARIANTS_LIMIT: usize = 24;
pub const DESIGN_SELECTION_LIMIT: usize = 32;
pub const DESIGN_SOURCE_DEPTH_LIMIT: usize = 64;
pub const DESIGN_SLIDE_LIMIT: usize = 500;
pub const DESIGN_EVENTS_PER_MESSAGE_LIMIT: usize = 32;
pub const DESIGN_SOURCE_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const DESIGN_MESSAGE_MAX_BYTES: usize = 256 * 1024;

pub const DESIGN_RUNTIME_JS: &str = include_str!("../assets/design_runtime.js");
pub const BROWSER_BRIDGE_JS: &str = include_str!("../assets/browser_bridge.js");

pub const DESIGN_STYLE_PROPERTIES: [(&str, &str); 8] = [
    ("color", "color"),
    ("background", "background-color"),
    ("fontSize", "font-size"),
    ("fontWeight", "font-weight"),
    ("textAlign", "text-align"),
    ("borderRadius", "border-radius"),
    ("padding", "padding"),
    ("opacity", "opacity"),
];

pub fn design_style_css_name(property: &str) -> Option<&'static str> {
    DESIGN_STYLE_PROPERTIES
        .iter()
        .find(|(name, _)| *name == property)
        .map(|(_, css)| *css)
}

fn clip(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| clip_str(text, max))
}

fn clip_str(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        text.chars().take(max).collect()
    }
}

fn finite(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

fn clamped_index(value: Option<&Value>, max: usize) -> usize {
    finite(value)
        .map(|number| number.max(0.0).min(max as f64).trunc() as usize)
        .unwrap_or(0)
}

fn string_list(value: Option<&Value>, max_items: usize, max_len: usize) -> Vec<String> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for item in items {
        if result.len() >= max_items {
            break;
        }
        if let Some(text) = item.as_str() {
            let clipped = clip_str(text, max_len);
            if !clipped.is_empty() {
                result.push(clipped);
            }
        }
    }
    result
}

// ── URL 与本地预览 ─────────────────────────────────────────────────────────────

pub const DEFAULT_BROWSER_URL: &str = "about:blank";
pub const BROWSER_LOCAL_PREVIEW_SCHEME: &str = "nibi-html";

pub fn is_signed_preview_host(host: &str) -> bool {
    host.len() == 64
        && host
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = (bytes[index + 1] as char).to_digit(16)?;
            let low = (bytes[index + 2] as char).to_digit(16)?;
            output.push((high * 16 + low) as u8);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

fn percent_encode_segment(input: &str) -> String {
    let mut output = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

/// 把 `nibi-html://<sig>/<encodedRoot>/<file>`（或 wry Windows 的映射形态
/// `http://nibi-html.<sig>/...`）还原成签名前的 `file:` URL；仅用于展示/设计源定位，
/// 授权校验仍在请求处理与导航白名单里做。
pub fn browser_local_preview_source_url(url: &str) -> Option<String> {
    let mut parsed = Url::parse(url).ok()?;
    if parsed.scheme() == "http" || parsed.scheme() == "https" {
        let mapped = parsed.host_str()?.strip_prefix("nibi-html.")?.to_owned();
        if !is_signed_preview_host(&mapped) {
            return None;
        }
        let path = parsed.path().to_owned();
        let query = parsed.query().map(str::to_owned);
        let fragment = parsed.fragment().map(str::to_owned);
        parsed = Url::parse(&format!("{BROWSER_LOCAL_PREVIEW_SCHEME}://{mapped}{path}")).ok()?;
        if let Some(query) = query {
            parsed.set_query(Some(&query));
        }
        if let Some(fragment) = fragment {
            parsed.set_fragment(Some(&fragment));
        }
    }
    if parsed.scheme() != BROWSER_LOCAL_PREVIEW_SCHEME {
        return None;
    }
    if parsed.port().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?.to_owned();
    if !is_signed_preview_host(&host) {
        return None;
    }
    let parts: Vec<&str> = parsed.path().trim_start_matches('/').split('/').collect();
    if parts.is_empty() || parts[0].is_empty() || parts.len() < 2 {
        return None;
    }
    let root = Url::parse(&percent_decode(parts[0])?).ok()?;
    if root.scheme() != "file" {
        return None;
    }
    let relative = parts[1..].join("/");
    let mut source = root.join(&relative).ok()?;
    source.set_query(parsed.query());
    source.set_fragment(parsed.fragment());
    Some(source.to_string())
}

pub(crate) fn file_url_to_local_path(url: &Url) -> Option<PathBuf> {
    if url.scheme() != "file" {
        return None;
    }
    let host = url.host_str().unwrap_or_default();
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let pathname = percent_decode(url.path())?;
    if pathname.is_empty() || pathname.contains('\0') {
        return None;
    }
    let bytes = pathname.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/')
    {
        let stripped = if bytes.len() > 3 && bytes[3] == b'/' {
            format!("{}:{}", bytes[1] as char, &pathname[3..])
        } else {
            format!("{}:", bytes[1] as char)
        };
        return Some(PathBuf::from(stripped));
    }
    Some(PathBuf::from(pathname))
}

/// 浏览器地址 → 本地 HTML 源文件路径；地址必须是带 64 位签名 host 的预览页或本地 file URL。
pub fn design_source_path_for_browser_url(url: &str) -> Option<PathBuf> {
    if url.trim().is_empty() {
        return None;
    }
    let parsed = Url::parse(url).ok()?;
    let file_url = if parsed.scheme() == BROWSER_LOCAL_PREVIEW_SCHEME
        || ((parsed.scheme() == "http" || parsed.scheme() == "https")
            && parsed
                .host_str()
                .is_some_and(|host| host.starts_with("nibi-html.")))
    {
        if parsed.scheme() == BROWSER_LOCAL_PREVIEW_SCHEME
            && !is_signed_preview_host(parsed.host_str()?)
        {
            return None;
        }
        Url::parse(&browser_local_preview_source_url(url)?).ok()?
    } else {
        parsed
    };
    let path = file_url_to_local_path(&file_url)?;
    let extension = path
        .extension()
        .and_then(|value| value.to_str())?
        .to_ascii_lowercase();
    if extension != "html" && extension != "htm" {
        return None;
    }
    Some(path)
}

pub fn is_design_source_page_url(url: &str) -> bool {
    design_source_path_for_browser_url(url).is_some()
}

pub fn to_design_page_key(url: &str) -> String {
    url.split('#').next().unwrap_or(url).to_owned()
}

fn is_local_browser_page(url: &str) -> bool {
    let candidate = browser_local_preview_source_url(url).unwrap_or_else(|| url.to_owned());
    let Ok(parsed) = Url::parse(&candidate) else {
        return false;
    };
    if parsed.scheme() == "file" {
        return true;
    }
    matches!(
        parsed
            .host_str()
            .map(|host| host.to_ascii_lowercase())
            .as_deref(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]") | Some("::1")
    )
}

/// 只有本地 HTML 页面可以走设计桥：原始 file:（无 host，拒绝 UNC）或签名预览页。
pub fn is_design_bridge_source_url(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if url.scheme() == "file" {
        return url.host_str().unwrap_or_default().is_empty() && url.port().is_none();
    }
    let canonical = if url.scheme() == "http" || url.scheme() == "https" {
        crate::browser::canonical_browser_location(raw_url)
    } else {
        raw_url.to_owned()
    };
    let Some(preview) = Url::parse(&canonical).ok() else {
        return false;
    };
    if preview.scheme() != BROWSER_LOCAL_PREVIEW_SCHEME
        || preview.port().is_some()
        || !preview.username().is_empty()
        || preview.password().is_some()
        || !is_signed_preview_host(preview.host_str().unwrap_or_default())
    {
        return false;
    }
    let parts: Vec<&str> = preview.path().trim_start_matches('/').split('/').collect();
    parts.len() >= 2 && !parts[0].is_empty()
}

/// 生成签名预览 URL：`nibi-html://<hmac>/<encodedRootUrl>/<encodedBasename>?query#hash`。
pub fn signed_preview_url(
    root_url: &str,
    basename: &str,
    hmac_hex: &str,
    query: Option<&str>,
    fragment: Option<&str>,
) -> String {
    let mut url = format!(
        "{BROWSER_LOCAL_PREVIEW_SCHEME}://{hmac_hex}/{}/{}",
        percent_encode_segment(root_url),
        percent_encode_segment(basename)
    );
    if let Some(query) = query {
        url.push('?');
        url.push_str(query);
    }
    if let Some(fragment) = fragment {
        url.push('#');
        url.push_str(fragment);
    }
    url
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesignPageSignals {
    pub is_design_document: bool,
    pub css_variable_names: Vec<String>,
    pub variants: Vec<String>,
    pub slide_count: usize,
}

/// 页面带 `data-nibi-design`，或是本机页面且有 `:root` 变量 / data-variant / section.slide。
pub fn should_auto_show_design_tools(signals: &DesignPageSignals, page_url: &str) -> bool {
    if signals.is_design_document {
        return true;
    }
    is_local_browser_page(page_url)
        && (!signals.css_variable_names.is_empty()
            || !signals.variants.is_empty()
            || signals.slide_count > 0)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesignCssVariable {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesignPageInfo {
    pub page_url: String,
    pub page_title: String,
    pub is_design_document: bool,
    pub variants: Vec<String>,
    pub active_variant: Option<String>,
    pub slide_count: usize,
    pub current_slide: usize,
    pub css_variables: Vec<DesignCssVariable>,
    pub stage_backdrop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignSourceStep {
    pub tag: String,
    pub index: i64,
    pub siblings: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesignSourcePath {
    pub steps: Vec<DesignSourceStep>,
    pub id: Option<String>,
    pub class_name: Option<String>,
}

impl DesignSourcePath {
    pub fn invalid() -> Self {
        Self {
            steps: vec![DesignSourceStep {
                tag: "#invalid".to_owned(),
                index: -1,
                siblings: -1,
            }],
            id: None,
            class_name: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageElementRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DesignSelectedElement {
    pub selector: String,
    pub tag_name: String,
    pub id: Option<String>,
    pub class_name: Option<String>,
    pub role: Option<String>,
    pub accessible_name: Option<String>,
    pub text: Option<String>,
    pub html_excerpt: Option<String>,
    pub rect: Option<PageElementRect>,
    pub editable_text: Option<String>,
    pub editable: BTreeMap<String, String>,
    pub kind: String,
    pub source: DesignSourcePath,
    pub width: i64,
    pub height: i64,
    pub style_attribute: Option<String>,
    pub page_url: String,
    pub page_title: String,
}

impl DesignSelectedElement {
    pub fn describe_element(&self) -> String {
        if let Some(id) = self.id.as_deref().filter(|id| !id.is_empty()) {
            return format!("{}#{id}", self.tag_name);
        }
        let first_class = self
            .class_name
            .as_deref()
            .and_then(|class| class.split_whitespace().next())
            .filter(|class| !class.is_empty());
        match first_class {
            Some(class) => format!("{}.{class}", self.tag_name),
            None => self.tag_name.clone(),
        }
    }

    pub fn style_value(&self, property: &str) -> &str {
        self.editable
            .get(property)
            .map(String::as_str)
            .unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DesignRuntimeEvent {
    SelectionChanged(Vec<DesignSelectedElement>),
    SlideChanged { index: usize, count: usize },
    ModeChanged { mode: String },
    StageChanged { stage_backdrop: bool },
}

fn parse_snapshot(
    object: &Map<String, Value>,
) -> Option<(String, Option<PageElementRect>, Map<String, Value>)> {
    let tag_name = clip(object.get("tagName"), DESIGN_TOKEN_LIMIT)?;
    if tag_name.is_empty() {
        return None;
    }
    let mut snapshot = Map::new();
    if let Some(text) = clip(object.get("pageUrl"), DESIGN_URL_LIMIT) {
        snapshot.insert("pageUrl".to_owned(), Value::String(text));
    }
    if let Some(text) = clip(object.get("pageTitle"), DESIGN_SHORT_TEXT_LIMIT) {
        snapshot.insert("pageTitle".to_owned(), Value::String(text));
    }
    snapshot.insert("tagName".to_owned(), Value::String(tag_name.clone()));
    for (key, max) in [
        ("role", DESIGN_TOKEN_LIMIT),
        ("accessibleName", DESIGN_SHORT_TEXT_LIMIT),
        ("selector", DESIGN_SHORT_TEXT_LIMIT),
        ("xpath", DESIGN_SHORT_TEXT_LIMIT),
        ("text", DESIGN_LONG_TEXT_LIMIT),
        ("nearbyText", DESIGN_LONG_TEXT_LIMIT),
        ("htmlExcerpt", DESIGN_LONG_TEXT_LIMIT),
    ] {
        if let Some(text) = clip(object.get(key), max) {
            snapshot.insert(key.to_owned(), Value::String(text));
        }
    }
    if let Some(attributes) = object.get("attributes").and_then(Value::as_object) {
        let mut parsed = Map::new();
        for (name, raw) in attributes {
            if parsed.len() >= DESIGN_ATTRIBUTES_LIMIT {
                break;
            }
            if name.is_empty() {
                continue;
            }
            let Some(text) = clip(Some(raw), DESIGN_SHORT_TEXT_LIMIT) else {
                continue;
            };
            parsed.insert(clip_str(name, DESIGN_TOKEN_LIMIT), Value::String(text));
        }
        snapshot.insert("attributes".to_owned(), Value::Object(parsed));
    }
    let rect = match object.get("rect").and_then(Value::as_object) {
        Some(rect) => match (
            finite(rect.get("x")),
            finite(rect.get("y")),
            finite(rect.get("width")),
            finite(rect.get("height")),
        ) {
            (Some(x), Some(y), Some(width), Some(height)) => {
                snapshot.insert(
                    "rect".to_owned(),
                    json!({"x": x, "y": y, "width": width, "height": height}),
                );
                Some(PageElementRect {
                    x,
                    y,
                    width,
                    height,
                })
            }
            _ => None,
        },
        None => None,
    };
    if let Some(style) = object.get("style").and_then(Value::as_object) {
        let mut parsed = Map::new();
        for key in [
            "color",
            "backgroundColor",
            "fontFamily",
            "fontSize",
            "fontWeight",
            "display",
        ] {
            if let Some(text) = clip(style.get(key), DESIGN_SHORT_TEXT_LIMIT) {
                parsed.insert(key.to_owned(), Value::String(text));
            }
        }
        snapshot.insert("style".to_owned(), Value::Object(parsed));
    }
    let captured_at = finite(object.get("capturedAt")).unwrap_or(0.0);
    snapshot.insert("capturedAt".to_owned(), json!(captured_at));
    Some((tag_name, rect, snapshot))
}

fn parse_editable(object: &Map<String, Value>) -> BTreeMap<String, String> {
    let mut editable = BTreeMap::new();
    let text = match object.get("text") {
        Some(Value::Null) | None => String::new(),
        _ => clip(object.get("text"), DESIGN_LONG_TEXT_LIMIT).unwrap_or_default(),
    };
    editable.insert("text".to_owned(), text);
    for key in [
        "color",
        "background",
        "fontSize",
        "fontWeight",
        "textAlign",
        "borderRadius",
        "padding",
        "opacity",
    ] {
        editable.insert(
            key.to_owned(),
            clip(object.get(key), DESIGN_TOKEN_LIMIT).unwrap_or_default(),
        );
    }
    if let Some(background) = object.get("backgroundColor") {
        if background.is_null() {
            editable.insert("backgroundColor".to_owned(), String::new());
        } else if let Some(text) = clip(Some(background), DESIGN_TOKEN_LIMIT) {
            editable.insert("backgroundColor".to_owned(), text);
        }
    }
    editable
}

fn parse_source_path(value: Option<&Value>) -> DesignSourcePath {
    let Some(object) = value.and_then(Value::as_object) else {
        return DesignSourcePath::invalid();
    };
    let Some(raw_steps) = object.get("steps").and_then(Value::as_array) else {
        return DesignSourcePath::invalid();
    };
    if raw_steps.len() > DESIGN_SOURCE_DEPTH_LIMIT + 1 {
        return DesignSourcePath::invalid();
    }
    let mut steps = Vec::with_capacity(raw_steps.len());
    for step in raw_steps {
        let Some(step) = step.as_object() else {
            return DesignSourcePath::invalid();
        };
        let Some(tag) = clip(step.get("tag"), DESIGN_TOKEN_LIMIT) else {
            return DesignSourcePath::invalid();
        };
        let (Some(index), Some(siblings)) =
            (finite(step.get("index")), finite(step.get("siblings")))
        else {
            return DesignSourcePath::invalid();
        };
        steps.push(DesignSourceStep {
            tag,
            index: index.trunc() as i64,
            siblings: siblings.trunc() as i64,
        });
    }
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .map(|text| clip_str(text, DESIGN_SHORT_TEXT_LIMIT));
    let class_name = object
        .get("className")
        .and_then(Value::as_str)
        .map(|text| clip_str(text, DESIGN_SHORT_TEXT_LIMIT));
    DesignSourcePath {
        steps,
        id,
        class_name,
    }
}

fn parse_selected_element(value: &Value) -> Option<DesignSelectedElement> {
    let object = value.as_object()?;
    let (element_tag, rect, element) = parse_snapshot(object.get("element")?.as_object()?)?;
    let editable_map = object.get("editable").and_then(Value::as_object)?;
    let editable = parse_editable(editable_map);
    let kind = match object.get("kind").and_then(Value::as_str) {
        Some(kind @ ("button" | "heading" | "text" | "link" | "image" | "container")) => {
            kind.to_owned()
        }
        _ => "container".to_owned(),
    };
    let source = parse_source_path(object.get("source"));
    let size_object = object.get("size").and_then(Value::as_object);
    let width = size_object
        .and_then(|size| finite(size.get("width")))
        .map(|number| number.max(0.0).round() as i64)
        .unwrap_or(0);
    let height = size_object
        .and_then(|size| finite(size.get("height")))
        .map(|number| number.max(0.0).round() as i64)
        .unwrap_or(0);
    let style_attribute = object
        .get("styleAttribute")
        .and_then(Value::as_str)
        .map(|text| clip_str(text, DESIGN_LONG_TEXT_LIMIT));
    let selector = element
        .get("selector")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default();
    let text = element
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let role = element
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let accessible_name = element
        .get("accessibleName")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let html_excerpt = element
        .get("htmlExcerpt")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let page_url = element
        .get("pageUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let page_title = element
        .get("pageTitle")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let editable_text = match editable_map.get("text") {
        Some(Value::Null) | None => None,
        Some(value) => value
            .as_str()
            .map(|text| clip_str(text, DESIGN_LONG_TEXT_LIMIT)),
    };
    Some(DesignSelectedElement {
        selector,
        id: source.id.clone(),
        class_name: source.class_name.clone(),
        tag_name: element_tag,
        role,
        accessible_name,
        text,
        html_excerpt,
        rect,
        editable_text,
        editable,
        kind,
        source,
        width,
        height,
        style_attribute,
        page_url,
        page_title,
    })
}

pub fn parse_design_runtime_events(value: &Value) -> Vec<DesignRuntimeEvent> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for item in items {
        if events.len() >= DESIGN_EVENTS_PER_MESSAGE_LIMIT {
            break;
        }
        let Some(object) = item.as_object() else {
            continue;
        };
        match object.get("type").and_then(Value::as_str) {
            Some("selection-changed") => {
                let Some(raw) = object.get("selections").and_then(Value::as_array) else {
                    continue;
                };
                let mut selections = Vec::new();
                for value in raw {
                    if selections.len() >= DESIGN_SELECTION_LIMIT {
                        break;
                    }
                    if let Some(selection) = parse_selected_element(value) {
                        selections.push(selection);
                    }
                }
                events.push(DesignRuntimeEvent::SelectionChanged(selections));
            }
            Some("slide-changed") => {
                let count = clamped_index(object.get("count"), DESIGN_SLIDE_LIMIT);
                let index = clamped_index(object.get("index"), count.saturating_sub(1));
                events.push(DesignRuntimeEvent::SlideChanged { index, count });
            }
            Some("mode-changed") => {
                let mode = match object.get("mode").and_then(Value::as_str) {
                    Some(mode @ ("off" | "select")) => mode.to_owned(),
                    _ => continue,
                };
                events.push(DesignRuntimeEvent::ModeChanged { mode });
            }
            Some("stage-changed") => {
                let Some(stage_backdrop) = object.get("stageBackdrop").and_then(Value::as_bool)
                else {
                    continue;
                };
                events.push(DesignRuntimeEvent::StageChanged { stage_backdrop });
            }
            _ => {}
        }
    }
    events
}

pub fn parse_design_page_info(value: &Value) -> Option<DesignPageInfo> {
    let object = value.as_object()?;
    let variants_raw = object.get("variants")?.as_array()?;
    let variables_raw = object.get("cssVariables")?.as_array()?;
    let variants = string_list(
        Some(&Value::Array(variants_raw.clone())),
        DESIGN_VARIANTS_LIMIT,
        DESIGN_TOKEN_LIMIT,
    );
    let mut css_variables = Vec::new();
    for item in variables_raw {
        if css_variables.len() >= DESIGN_CSS_VARIABLES_LIMIT {
            break;
        }
        let Some(entry) = item.as_object() else {
            continue;
        };
        let Some(name) = clip(entry.get("name"), DESIGN_TOKEN_LIMIT) else {
            continue;
        };
        if !name.starts_with("--") {
            continue;
        }
        let value = clip(entry.get("value"), DESIGN_SHORT_TEXT_LIMIT).unwrap_or_default();
        css_variables.push(DesignCssVariable { name, value });
    }
    let slide_count = clamped_index(object.get("slideCount"), DESIGN_SLIDE_LIMIT);
    let current_slide = clamped_index(object.get("currentSlide"), slide_count.saturating_sub(1));
    Some(DesignPageInfo {
        page_url: clip(object.get("pageUrl"), DESIGN_URL_LIMIT).unwrap_or_default(),
        page_title: clip(object.get("pageTitle"), DESIGN_SHORT_TEXT_LIMIT).unwrap_or_default(),
        is_design_document: object
            .get("isDesignDocument")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        variants,
        active_variant: object
            .get("activeVariant")
            .and_then(Value::as_str)
            .map(|value| clip_str(value, DESIGN_TOKEN_LIMIT)),
        slide_count,
        current_slide,
        css_variables,
        stage_backdrop: object
            .get("stageBackdrop")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub fn parse_design_page_signals(value: &Value) -> Option<DesignPageSignals> {
    let object = value.as_object()?;
    Some(DesignPageSignals {
        is_design_document: object
            .get("isDesignDocument")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        css_variable_names: string_list(
            object.get("cssVariableNames"),
            DESIGN_CSS_VARIABLES_LIMIT,
            DESIGN_TOKEN_LIMIT,
        ),
        variants: string_list(
            object.get("variants"),
            DESIGN_VARIANTS_LIMIT,
            DESIGN_TOKEN_LIMIT,
        ),
        slide_count: clamped_index(object.get("slideCount"), DESIGN_SLIDE_LIMIT),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum DesignRuntimeReply {
    Ok(Value),
    Missing,
    Invalid,
}

pub fn design_runtime_reply_is_ok(value: &Value) -> bool {
    matches!(parse_design_runtime_reply(value), DesignRuntimeReply::Ok(_))
}

pub fn parse_design_runtime_reply(value: &Value) -> DesignRuntimeReply {
    let Some(object) = value.as_object() else {
        return DesignRuntimeReply::Invalid;
    };
    if object.get("ok").and_then(Value::as_bool) == Some(true) {
        return DesignRuntimeReply::Ok(object.get("result").cloned().unwrap_or(Value::Null));
    }
    match object.get("reason").and_then(Value::as_str) {
        Some("missing") => DesignRuntimeReply::Missing,
        _ => DesignRuntimeReply::Invalid,
    }
}

pub fn design_runtime_init_script() -> String {
    format!("{DESIGN_RUNTIME_JS}\n{BROWSER_BRIDGE_JS}\n")
}

pub fn design_install_script() -> String {
    "(() => { const host = window.__nibiDesignHost; return host ? host.install() : {\"ok\":false,\"reason\":\"missing\"}; })()".to_owned()
}

pub fn design_signals_script() -> String {
    "(() => { const host = window.__nibiDesignHost; return host ? host.signals() : {\"ok\":false,\"reason\":\"missing\"}; })()".to_owned()
}

pub fn design_command_script(command: &Value) -> String {
    let encoded = serde_json::to_string(command).unwrap_or_else(|_| "null".to_owned());
    format!(
        "(() => {{ const host = window.__nibiDesignHost; return host ? host.command({encoded}) : {{\"ok\":false,\"reason\":\"missing\"}}; }})()"
    )
}

pub fn design_set_mode_command(mode: &str) -> Value {
    json!({"type": "set-mode", "mode": mode})
}

pub fn design_set_selection_command(selectors: &[String]) -> Value {
    json!({"type": "set-selection", "selectors": selectors})
}

pub fn design_set_variant_command(variant: Option<&str>) -> Value {
    json!({"type": "set-variant", "variant": variant})
}

pub fn design_set_css_variables_command(values: &BTreeMap<String, String>) -> Value {
    json!({"type": "set-css-variables", "values": values})
}

pub fn design_locate_capture_command(selector: &str) -> Value {
    json!({"type": "locate-for-capture", "selector": selector})
}

pub fn design_end_capture_command() -> Value {
    json!({"type": "end-capture"})
}

pub fn design_go_to_slide_command(index: usize) -> Value {
    json!({"type": "go-to-slide", "index": index})
}

pub fn design_select_parent_command() -> Value {
    json!({"type": "select-parent"})
}

pub fn design_dispose_command() -> Value {
    json!({"type": "dispose"})
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrowserBridgeMessage {
    DesignEvents(Vec<DesignRuntimeEvent>),
    DesignUndoShortcut { redo: bool },
}

/// 解析 wry IPC 转发来的页面桥消息；来源不是本地预览页或载荷超限/格式不对时丢弃。
pub fn parse_browser_bridge_message(source_url: &str, body: &str) -> Vec<BrowserBridgeMessage> {
    if body.len() > DESIGN_MESSAGE_MAX_BYTES || !is_design_bridge_source_url(source_url) {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    if object.get("__nibiBridge").and_then(Value::as_u64) != Some(1) {
        return Vec::new();
    }
    match object.get("channel").and_then(Value::as_str) {
        Some("design-events") => {
            let Some(payload) = object.get("payload") else {
                return Vec::new();
            };
            let Ok(serialized) = serde_json::to_string(payload) else {
                return Vec::new();
            };
            if serialized.len() > DESIGN_MESSAGE_MAX_BYTES {
                return Vec::new();
            }
            let events = parse_design_runtime_events(payload);
            if events.is_empty() {
                Vec::new()
            } else {
                vec![BrowserBridgeMessage::DesignEvents(events)]
            }
        }
        Some("design-undo-shortcut") => {
            let Some(redo) = object
                .get("payload")
                .and_then(Value::as_object)
                .and_then(|payload| payload.get("redo"))
                .and_then(Value::as_bool)
            else {
                return Vec::new();
            };
            vec![BrowserBridgeMessage::DesignUndoShortcut { redo }]
        }
        _ => Vec::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignSaveState {
    Idle,
    Saving,
    Saved,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrowserDesignState {
    pub mode: String,
    pub panel_open: bool,
    pub page_key: String,
    pub page_info: Option<DesignPageInfo>,
    pub signals: Option<DesignPageSignals>,
    pub selections: Vec<DesignSelectedElement>,
    pub writable: Option<bool>,
    pub text_writable: bool,
    pub source_unreadable: bool,
    pub save_state: DesignSaveState,
    pub save_error: Option<String>,
    pub variant: Option<String>,
    pub slide_index: usize,
    pub slide_count: usize,
    pub variable_preview: BTreeMap<String, String>,
    pub stage_backdrop: bool,
    pub auto_tools_visible: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub style_property: String,
}

impl Default for BrowserDesignState {
    fn default() -> Self {
        Self {
            mode: "off".to_owned(),
            panel_open: false,
            page_key: String::new(),
            page_info: None,
            signals: None,
            selections: Vec::new(),
            writable: None,
            text_writable: false,
            source_unreadable: false,
            save_state: DesignSaveState::Idle,
            save_error: None,
            variant: None,
            slide_index: 0,
            slide_count: 0,
            variable_preview: BTreeMap::new(),
            stage_backdrop: false,
            auto_tools_visible: false,
            undo_depth: 0,
            redo_depth: 0,
            style_property: "color".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_signed_preview_url_and_design_source_path() {
        let root = "file:///C:/work/";
        let url = signed_preview_url(
            root,
            "index.html",
            &"a".repeat(64),
            Some("v=1"),
            Some("top"),
        );
        assert_eq!(
            browser_local_preview_source_url(&url).as_deref(),
            Some("file:///C:/work/index.html?v=1#top")
        );
        let path = design_source_path_for_browser_url(&url).expect("path");
        let text = path.to_string_lossy().replace('\\', "/");
        assert!(text.ends_with("C:/work/index.html"), "{text}");
        let mapped = url.replacen("nibi-html://", "http://nibi-html.", 1);
        assert!(browser_local_preview_source_url(&mapped).is_some());
        assert!(design_source_path_for_browser_url(&mapped).is_some());
        assert!(design_source_path_for_browser_url("nibi-html://abc/root/a.html").is_none());
        assert!(design_source_path_for_browser_url("file://server/share/a.html").is_none());
        assert!(design_source_path_for_browser_url("https://example.com/a.html").is_none());
    }

    #[test]
    fn parses_and_caps_runtime_events() {
        let mut selections = Vec::new();
        for index in 0..40 {
            selections.push(json!({
                "element": {
                    "tagName": "p".repeat(200),
                    "selector": format!("#p{index}"),
                    "text": "x".repeat(8000)
                },
                "editable": {"text": "x".repeat(8000), "color": "c".repeat(200)},
                "kind": "bogus",
                "source": {"steps": [{"tag": "body", "index": 1, "siblings": 2}], "id": null, "className": null},
                "size": {"width": 10.4, "height": -3}
            }));
        }
        let events = parse_design_runtime_events(&json!([
            {"type": "selection-changed", "selections": selections},
            {"type": "mode-changed", "mode": "bogus"},
            {"type": "slide-changed", "index": 99, "count": 3},
            {"type": "stage-changed", "stageBackdrop": true},
            {"type": "unknown"}
        ]));
        assert_eq!(events.len(), 3);
        match &events[0] {
            DesignRuntimeEvent::SelectionChanged(items) => {
                assert_eq!(items.len(), DESIGN_SELECTION_LIMIT);
                assert_eq!(items[0].tag_name.chars().count(), DESIGN_TOKEN_LIMIT);
                assert!(
                    items[0]
                        .editable_text
                        .as_deref()
                        .is_some_and(|text| text.chars().count() == DESIGN_LONG_TEXT_LIMIT)
                );
                assert_eq!(items[0].kind, "container");
                assert_eq!(items[0].width, 10);
                assert_eq!(items[0].height, 0);
            }
            _ => panic!("selection expected"),
        }
        assert_eq!(
            events[1],
            DesignRuntimeEvent::SlideChanged { index: 2, count: 3 }
        );
        assert_eq!(
            events[2],
            DesignRuntimeEvent::StageChanged {
                stage_backdrop: true
            }
        );

        let invalid = parse_design_runtime_events(&json!([
            {"type": "selection-changed", "selections": [{
                "element": {"tagName": "div"},
                "editable": {},
                "kind": "text",
                "source": {"steps": [{"tag": "html", "index": "x", "siblings": 1}], "id": "a", "className": null},
                "size": {"width": 1, "height": 1}
            }]}
        ]));
        match &invalid[0] {
            DesignRuntimeEvent::SelectionChanged(items) => {
                assert_eq!(items[0].source, DesignSourcePath::invalid());
            }
            _ => panic!("selection expected"),
        }
    }

    #[test]
    fn parses_page_info_and_signals() {
        let info = parse_design_page_info(&json!({
            "pageUrl": "nibi-html://x/a/b.html",
            "pageTitle": "Deck",
            "isDesignDocument": true,
            "variants": ["alpha", "beta".repeat(200)],
            "activeVariant": "alpha",
            "slideCount": 9999,
            "currentSlide": 9999,
            "cssVariables": [
                {"name": "--brand", "value": "#fff"},
                {"name": "bad", "value": "x"},
                {"name": "--font", "value": "x".repeat(700)}
            ],
            "stageBackdrop": false
        }))
        .expect("info");
        assert_eq!(info.slide_count, DESIGN_SLIDE_LIMIT);
        assert_eq!(info.current_slide, DESIGN_SLIDE_LIMIT - 1);
        assert_eq!(info.variants.len(), 2);
        assert_eq!(info.variants[1].chars().count(), DESIGN_TOKEN_LIMIT);
        assert_eq!(info.css_variables.len(), 2);
        assert_eq!(
            info.css_variables[1].value.chars().count(),
            DESIGN_SHORT_TEXT_LIMIT
        );
        assert!(parse_design_page_info(&json!({"pageUrl": "x"})).is_none());

        let signals = parse_design_page_signals(&json!({
            "isDesignDocument": false,
            "cssVariableNames": ["--a", "--b"],
            "variants": ["v"],
            "slideCount": 2
        }))
        .expect("signals");
        assert!(should_auto_show_design_tools(
            &signals,
            "http://localhost:3000/"
        ));
        assert!(!should_auto_show_design_tools(
            &signals,
            "https://example.com/"
        ));
        assert!(should_auto_show_design_tools(
            &DesignPageSignals {
                is_design_document: true,
                ..Default::default()
            },
            "https://example.com/"
        ));
    }

    #[test]
    fn parses_bridge_messages_with_source_and_size_checks() {
        let source = signed_preview_url("file:///C:/work/", "a.html", &"b".repeat(64), None, None);
        let body = json!({
            "__nibiBridge": 1,
            "channel": "design-events",
            "payload": [{"type": "mode-changed", "mode": "off"}]
        })
        .to_string();
        let parsed = parse_browser_bridge_message(&source, &body);
        assert_eq!(
            parsed,
            vec![BrowserBridgeMessage::DesignEvents(vec![
                DesignRuntimeEvent::ModeChanged {
                    mode: "off".to_owned()
                }
            ])]
        );
        let host = "b".repeat(64);
        let mapped = signed_preview_url("file:///C:/work/", "a.html", &host, None, None).replacen(
            "nibi-html://",
            "http://nibi-html.",
            1,
        );
        assert!(mapped.starts_with("http://nibi-html."));
        assert_eq!(parse_browser_bridge_message(&mapped, &body), parsed);
        assert!(parse_browser_bridge_message("https://example.com/", &body).is_empty());
        let undo = json!({"__nibiBridge": 1, "channel": "design-undo-shortcut", "payload": {"redo": true}}).to_string();
        assert_eq!(
            parse_browser_bridge_message(&source, &undo),
            vec![BrowserBridgeMessage::DesignUndoShortcut { redo: true }]
        );
        assert!(
            parse_browser_bridge_message(&source, &"x".repeat(DESIGN_MESSAGE_MAX_BYTES + 1))
                .is_empty()
        );
    }
}
