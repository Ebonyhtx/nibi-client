//! 模型调用轨迹（W2-10）：读取 `<dataRoot>/.nibi/cli/{debug,rollout}/model-io-<session>.jsonl`，
//! 按会话过滤、还原 delta 压缩、映射为查看器需要的结构化记录。
//!
//! 口径对齐 `packages/services/src/nibi-agent/modelTrajectory.ts` 与
//! `modelTrajectoryFileTail.ts`：尾部最多读取 32 MiB、默认返回最近 200 条、
//! delta 记录按 `messagesKind/messageOffset` 等字段基于上一条展开、`tail` 重置基线。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const DEFAULT_TRAJECTORY_LIMIT: usize = 200;
pub const MAX_TRAJECTORY_READ_BYTES: u64 = 32 * 1024 * 1024;
const SESSION_TITLE_PROMPT_PREFIX: &str = "Generate a concise title for this coding session.";
const MAX_MESSAGES_PER_REQUEST: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrajectoryUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrajectoryPart {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        tool_call_id: Option<String>,
        tool_name: String,
        input: Value,
    },
    ToolResult {
        tool_call_id: Option<String>,
        tool_name: Option<String>,
        output: Value,
    },
    Image {
        media_type: Option<String>,
    },
    Unknown {
        raw: Value,
    },
}

impl TrajectoryPart {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Text { .. } => "文本",
            Self::Reasoning { .. } => "思考",
            Self::ToolCall { .. } => "工具调用",
            Self::ToolResult { .. } => "工具结果",
            Self::Image { .. } => "图片",
            Self::Unknown { .. } => "未知",
        }
    }

    pub fn preview(&self, max_chars: usize) -> String {
        let text = match self {
            Self::Text { text } | Self::Reasoning { text } => text.clone(),
            Self::ToolCall {
                tool_name, input, ..
            } => format!("{tool_name} {}", compact_json(input)),
            Self::ToolResult {
                tool_name, output, ..
            } => format!(
                "{} → {}",
                tool_name.as_deref().unwrap_or("tool"),
                compact_json(output)
            ),
            Self::Image { media_type } => {
                format!("[image {}]", media_type.as_deref().unwrap_or("unknown"))
            }
            Self::Unknown { raw } => compact_json(raw),
        };
        truncate_chars(&text.replace('\n', " "), max_chars)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrajectoryMessage {
    pub role: String,
    pub parts: Vec<TrajectoryPart>,
}

impl TrajectoryMessage {
    pub fn text_summary(&self, max_chars: usize) -> String {
        let joined = self
            .parts
            .iter()
            .map(|part| part.preview(max_chars))
            .collect::<Vec<_>>()
            .join(" · ");
        truncate_chars(&joined, max_chars)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrajectoryModel {
    pub model_id: Option<String>,
    pub provider_id: Option<String>,
    pub role: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrajectoryResponse {
    pub finish_reason: Option<String>,
    pub text: Option<String>,
    pub reasoning_text: Option<String>,
    pub tool_calls: Vec<TrajectoryPart>,
    pub usage: Option<TrajectoryUsage>,
    pub response_id: Option<String>,
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrajectoryError {
    pub name: String,
    pub message: String,
    pub stack: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrajectoryCallSource {
    pub kind: String,
    pub query_source: Option<String>,
}

impl TrajectoryCallSource {
    pub fn label(&self) -> String {
        let base = match self.kind.as_str() {
            "main" => "主会话",
            "subagent" => "子代理",
            "compact" => "压缩",
            "sidecar" => "旁路",
            _ => "未知",
        };
        match self.query_source.as_deref() {
            Some(source) if !source.is_empty() && self.kind != "main" => {
                format!("{base} · {source}")
            }
            _ => base.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrajectoryRecord {
    pub request_id: String,
    pub attempt: u64,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<u64>,
    pub turn_id: Option<String>,
    pub trace_id: Option<String>,
    pub call_source: TrajectoryCallSource,
    pub model: TrajectoryModel,
    pub messages: Vec<TrajectoryMessage>,
    pub tool_names: Vec<String>,
    pub response: Option<TrajectoryResponse>,
    pub error: Option<TrajectoryError>,
}

impl TrajectoryRecord {
    pub fn display_model(&self) -> String {
        match (
            self.model.model_id.as_deref(),
            self.model.provider_id.as_deref(),
        ) {
            (Some(model), Some(provider)) => format!("{provider}/{model}"),
            (Some(model), None) => model.to_owned(),
            (None, Some(provider)) => provider.to_owned(),
            (None, None) => "-".to_owned(),
        }
    }

    pub fn response_text(&self) -> String {
        let Some(response) = &self.response else {
            return String::new();
        };
        let mut sections = Vec::new();
        if let Some(reasoning) = response.reasoning_text.as_deref()
            && !reasoning.trim().is_empty()
        {
            sections.push(format!("思考：{}", truncate_chars(reasoning.trim(), 1200)));
        }
        if let Some(text) = response.text.as_deref()
            && !text.trim().is_empty()
        {
            sections.push(format!("回复：{}", truncate_chars(text.trim(), 1200)));
        }
        for call in &response.tool_calls {
            sections.push(call.preview(400));
        }
        sections.join("\n")
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelTrajectory {
    pub task_id: String,
    pub available: bool,
    pub records: Vec<TrajectoryRecord>,
    pub source_files: Vec<String>,
    pub truncated: bool,
}

impl ModelTrajectory {
    pub fn total_tokens(&self) -> u64 {
        self.records
            .iter()
            .filter_map(|record| record.response.as_ref()?.usage.as_ref())
            .map(|usage| {
                usage
                    .total_tokens
                    .or(usage
                        .input_tokens
                        .map(|input| input + usage.output_tokens.unwrap_or(0)))
                    .unwrap_or(0)
            })
            .sum()
    }
}

/// 与 Rust CLI `model_io_files.rs` 一致：仅保留 `[A-Za-z0-9_-]`，连续非法字符折叠为 `-`，
/// 去首尾 `-`，最长 80 字符；空值回退 `no-session`。
pub fn sanitize_session_segment(value: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch);
        } else {
            pending_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').chars().take(80).collect::<String>();
    if trimmed.is_empty() {
        "no-session".to_owned()
    } else {
        trimmed
    }
}

pub fn resolve_model_io_dirs(data_root: &Path) -> [PathBuf; 2] {
    [
        data_root.join("cli").join("debug"),
        data_root.join("cli").join("rollout"),
    ]
}

/// 读取文件尾部最多 `max_bytes`；截断起点不在行首时丢弃第一条残行。
pub fn read_trajectory_file_tail(path: &Path, max_bytes: u64) -> Result<(String, bool), String> {
    let bytes = std::fs::read(path).map_err(|error| format!("读取轨迹文件失败：{error}"))?;
    let len = bytes.len() as u64;
    let truncated = len > max_bytes;
    let slice = if truncated {
        &bytes[(len - max_bytes) as usize..]
    } else {
        &bytes[..]
    };
    let text = String::from_utf8_lossy(slice).into_owned();
    let text = if truncated {
        match text.find('\n') {
            Some(index) => text[index + 1..].to_owned(),
            None => String::new(),
        }
    } else {
        text
    };
    Ok((text, truncated))
}

pub fn read_model_trajectory(
    data_root: &Path,
    task_id: &str,
    limit: usize,
) -> Result<ModelTrajectory, String> {
    let limit = if limit == 0 {
        DEFAULT_TRAJECTORY_LIMIT
    } else {
        limit
    };
    let sanitized = sanitize_session_segment(task_id);
    let file_name = format!("model-io-{sanitized}.jsonl");
    let mut source_files = Vec::new();
    let mut raw_records: Vec<Value> = Vec::new();
    let mut input_truncated = false;

    for dir in resolve_model_io_dirs(data_root) {
        let path = dir.join(&file_name);
        if !path.is_file() {
            continue;
        }
        let (text, truncated) = match read_trajectory_file_tail(&path, MAX_TRAJECTORY_READ_BYTES) {
            Ok(value) => value,
            Err(_) => continue,
        };
        input_truncated |= truncated;
        let mut matched_in_file = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if parsed.get("type").and_then(Value::as_str) != Some("model_io")
                || parsed.get("sessionId").and_then(Value::as_str) != Some(task_id)
            {
                continue;
            }
            raw_records.push(parsed);
            matched_in_file = true;
        }
        if matched_in_file {
            source_files.push(path.display().to_string());
        }
    }
    if source_files.is_empty() {
        return Ok(ModelTrajectory {
            task_id: task_id.to_owned(),
            available: true,
            records: Vec::new(),
            source_files,
            truncated: input_truncated,
        });
    }

    raw_records.sort_by(|left, right| {
        let left_time = parse_timestamp_ms(string_field(left, "startedAt")).unwrap_or(0);
        let right_time = parse_timestamp_ms(string_field(right, "startedAt")).unwrap_or(0);
        left_time
            .cmp(&right_time)
            .then_with(|| string_field(left, "requestId").cmp(&string_field(right, "requestId")))
    });

    let expanded = expand_delta_records(&raw_records);
    let mut records: Vec<TrajectoryRecord> = expanded.iter().map(map_record).collect();
    let truncated = input_truncated || records.len() > limit;
    if records.len() > limit {
        records = records.split_off(records.len() - limit);
    }
    Ok(ModelTrajectory {
        task_id: task_id.to_owned(),
        available: true,
        records,
        source_files,
        truncated,
    })
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn non_empty_string(value: &Value, key: &str) -> Option<String> {
    string_field(value, key)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn map_non_empty_string(map: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn compact_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "<unserializable>".to_owned())
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn parse_timestamp_ms(value: Option<String>) -> Option<i64> {
    let text = value?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<f64>()
        && number.is_finite()
    {
        // 秒/毫秒都出现过：大于 10^12 视为毫秒，否则视为秒。
        return Some(if number > 1e12 {
            number as i64
        } else {
            (number * 1000.0) as i64
        });
    }
    // YYYY-MM-DDTHH:MM:SS(.fff)?(Z|±HH:MM)
    let bytes = text.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[5..7].parse().ok()?;
    let day: i64 = text[8..10].parse().ok()?;
    let hour: i64 = text[11..13].parse().ok()?;
    let minute: i64 = text[14..16].parse().ok()?;
    let second: i64 = text[17..19].parse().ok()?;
    let mut rest = &text[19..];
    let mut millis = 0i64;
    if let Some(stripped) = rest.strip_prefix('.') {
        let digits: String = stripped.chars().take_while(char::is_ascii_digit).collect();
        rest = &stripped[digits.len()..];
        let mut padded = digits.chars().take(3).collect::<String>();
        while padded.len() < 3 {
            padded.push('0');
        }
        millis = padded.parse().unwrap_or(0);
    }
    let mut offset_minutes = 0i64;
    if let Some(stripped) = rest.strip_prefix('+') {
        offset_minutes = parse_offset_minutes(stripped)?;
    } else if let Some(stripped) = rest.strip_prefix('-') {
        offset_minutes = -parse_offset_minutes(stripped)?;
    }
    let days = days_from_civil(year, month as u32, day as u32);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60;
    Some(seconds * 1000 + millis)
}

fn parse_offset_minutes(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let hours: i64 = text[0..2].parse().ok()?;
    let minutes: i64 = if bytes.len() >= 4 && bytes[2] == b':' {
        text[3..5].parse().ok()?
    } else if bytes.len() >= 4 {
        text[2..4].parse().ok()?
    } else {
        0
    };
    Some(hours * 60 + minutes)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn expand_delta_records(records: &[Value]) -> Vec<Value> {
    let mut expanded = Vec::with_capacity(records.len());
    let mut previous: Option<Value> = None;
    for record in records {
        let mut next = record.clone();
        if let Some(request) = record.get("request").and_then(Value::as_object) {
            let previous_request = previous
                .as_ref()
                .and_then(|value| value.get("request"))
                .and_then(Value::as_object);
            let mut request_obj = request.clone();
            expand_message_collection(
                &mut request_obj,
                previous_request,
                "messages",
                "messagesKind",
                "messageOffset",
                None,
            );
            expand_message_collection(
                &mut request_obj,
                previous_request,
                "sdkMessages",
                "sdkMessagesKind",
                "sdkMessageOffset",
                None,
            );
            if let Some(body) = request_obj.get("body").and_then(Value::as_object).cloned() {
                let previous_body = previous_request
                    .and_then(|value| value.get("body"))
                    .and_then(Value::as_object);
                let mut body_obj = body;
                // body 的元数据在 request 顶层（bodyMessagesKind/bodyMessageOffset）。
                expand_message_collection(
                    &mut body_obj,
                    previous_body,
                    "messages",
                    "bodyMessagesKind",
                    "bodyMessageOffset",
                    Some(request_obj.clone()),
                );
                request_obj.insert("body".to_owned(), Value::Object(body_obj));
            }
            next["request"] = Value::Object(request_obj);
        }
        previous = Some(next.clone());
        expanded.push(next);
    }
    expanded
}

fn expand_message_collection(
    target: &mut serde_json::Map<String, Value>,
    previous: Option<&serde_json::Map<String, Value>>,
    collection_key: &str,
    kind_key: &str,
    offset_key: &str,
    metadata_source: Option<serde_json::Map<String, Value>>,
) {
    let metadata = metadata_source.as_ref().unwrap_or(target);
    if metadata.get(kind_key).and_then(Value::as_str) == Some("tail") {
        return;
    }
    if metadata.get(kind_key).and_then(Value::as_str) != Some("delta") {
        return;
    }
    let offset = metadata
        .get(offset_key)
        .and_then(Value::as_u64)
        .map(|value| value as usize);
    let Some(offset) = offset else {
        return;
    };
    let Some(delta) = target
        .get(collection_key)
        .and_then(Value::as_array)
        .cloned()
    else {
        return;
    };
    let Some(previous_messages) = previous
        .and_then(|value| value.get(collection_key))
        .and_then(Value::as_array)
    else {
        return;
    };
    if offset > previous_messages.len() {
        return;
    }
    let mut combined = previous_messages[..offset].to_vec();
    combined.extend(delta);
    if combined.len() > MAX_MESSAGES_PER_REQUEST {
        // 极端情况下仍保留尾部完整窗口，避免把整段上下文拖进 UI。
        let start = combined.len() - MAX_MESSAGES_PER_REQUEST;
        combined = combined.split_off(start);
    }
    target.insert(collection_key.to_owned(), Value::Array(combined));
}

fn map_record(record: &Value) -> TrajectoryRecord {
    let request = record.get("request").and_then(Value::as_object);
    let response = record.get("response").and_then(Value::as_object);
    let model = record.get("model").and_then(Value::as_object);
    let error = record.get("error").and_then(Value::as_object);
    let query_source = non_empty_string(record, "querySource")
        .or_else(|| infer_query_source_from_request(request));
    let model_role = model.and_then(|value| map_non_empty_string(value, "role"));
    let call_source = classify_call_source(query_source, model_role.as_deref());
    let messages = request
        .and_then(|value| value.get("messages"))
        .map(map_messages)
        .unwrap_or_default();
    let tool_names = request
        .and_then(|value| value.get("toolNames"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let response = response.map(|value| {
        let tool_calls = value
            .get("toolCalls")
            .and_then(Value::as_array)
            .map(|calls| calls.iter().map(map_response_tool_call).collect())
            .unwrap_or_default();
        TrajectoryResponse {
            finish_reason: map_non_empty_string(value, "finishReason"),
            text: map_non_empty_string(value, "text"),
            reasoning_text: map_non_empty_string(value, "reasoningText"),
            tool_calls,
            usage: value
                .get("usage")
                .and_then(Value::as_object)
                .map(|usage| TrajectoryUsage {
                    input_tokens: usage.get("inputTokens").and_then(Value::as_u64),
                    output_tokens: usage.get("outputTokens").and_then(Value::as_u64),
                    total_tokens: usage.get("totalTokens").and_then(Value::as_u64),
                    cache_read_tokens: usage.get("cacheReadTokens").and_then(Value::as_u64),
                    reasoning_tokens: usage.get("reasoningTokens").and_then(Value::as_u64),
                }),
            response_id: map_non_empty_string(value, "responseId"),
            model_id: map_non_empty_string(value, "modelId"),
        }
    });
    let error = error.and_then(|value| {
        let name = map_non_empty_string(value, "name").unwrap_or_else(|| "Error".to_owned());
        let message = map_non_empty_string(value, "message").unwrap_or_default();
        if message.is_empty() && name == "Error" {
            return None;
        }
        Some(TrajectoryError {
            name,
            message,
            stack: map_non_empty_string(value, "stack"),
        })
    });
    TrajectoryRecord {
        request_id: string_field(record, "requestId").unwrap_or_default(),
        attempt: record.get("attempt").and_then(Value::as_u64).unwrap_or(1),
        started_at: string_field(record, "startedAt").unwrap_or_default(),
        completed_at: non_empty_string(record, "completedAt"),
        duration_ms: record.get("durationMs").and_then(Value::as_u64),
        turn_id: non_empty_string(record, "turnId"),
        trace_id: non_empty_string(record, "traceId"),
        call_source,
        model: TrajectoryModel {
            model_id: model.and_then(|value| map_non_empty_string(value, "modelId")),
            provider_id: model.and_then(|value| map_non_empty_string(value, "providerId")),
            role: model_role,
            source: model.and_then(|value| map_non_empty_string(value, "source")),
        },
        messages,
        tool_names,
        response,
        error,
    }
}

fn infer_query_source_from_request(
    request: Option<&serde_json::Map<String, Value>>,
) -> Option<String> {
    let messages = request?.get("messages")?.as_array()?;
    let first = messages.first()?.as_object()?;
    if first.get("role").and_then(Value::as_str) != Some("system") {
        return None;
    }
    let content = first.get("content").and_then(Value::as_str)?;
    content
        .starts_with(SESSION_TITLE_PROMPT_PREFIX)
        .then(|| "session_title".to_owned())
}

fn classify_call_source(
    query_source: Option<String>,
    model_role: Option<&str>,
) -> TrajectoryCallSource {
    let kind = match query_source.as_deref() {
        Some("main_turn") => "main",
        Some("subagent") => "subagent",
        Some("compact") => "compact",
        Some(_) => "sidecar",
        None if model_role == Some("compact") => "compact",
        None if model_role == Some("subagent") => "subagent",
        None => match model_role {
            Some(_) => "main",
            None => "main",
        },
    };
    TrajectoryCallSource {
        kind: kind.to_owned(),
        query_source,
    }
}

fn map_messages(value: &Value) -> Vec<TrajectoryMessage> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| {
            let message = entry.as_object();
            let role = message
                .and_then(|value| value.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let tool_call_id = message
                .and_then(|value| {
                    value
                        .get("toolCallId")
                        .or_else(|| value.get("tool_call_id"))
                        .or_else(|| value.get("tool_use_id"))
                })
                .and_then(Value::as_str)
                .map(str::to_owned);
            let tool_name = message
                .and_then(|value| value.get("toolName").or_else(|| value.get("name")))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let is_error = message
                .map(|value| {
                    value.get("isError").and_then(Value::as_bool) == Some(true)
                        || value.get("is_error").and_then(Value::as_bool) == Some(true)
                })
                .unwrap_or(false);
            let content = message
                .and_then(|value| value.get("content"))
                .cloned()
                .unwrap_or(Value::Null);
            let tool_context = MessageToolContext {
                tool_call_id,
                tool_name,
                is_error,
            };
            let parts = map_content(&content, &role, &tool_context, entry);
            TrajectoryMessage { role, parts }
        })
        .collect()
}

struct MessageToolContext {
    tool_call_id: Option<String>,
    tool_name: Option<String>,
    is_error: bool,
}

fn map_content(
    content: &Value,
    role: &str,
    tool: &MessageToolContext,
    raw_message: &Value,
) -> Vec<TrajectoryPart> {
    match content {
        Value::String(text) => {
            if text.is_empty() {
                Vec::new()
            } else if role == "tool" {
                vec![TrajectoryPart::ToolResult {
                    tool_call_id: tool.tool_call_id.clone(),
                    tool_name: tool.tool_name.clone(),
                    output: try_parse_json(text, tool.is_error),
                }]
            } else {
                vec![TrajectoryPart::Text { text: text.clone() }]
            }
        }
        Value::Array(items) => items
            .iter()
            .map(|item| {
                let tool_context = if role == "tool" { Some(tool) } else { None };
                map_part(item, tool_context)
            })
            .collect(),
        Value::Null => {
            // 有些记录直接给顶层 toolCalls / tool_call_id，不存 content。
            let mut parts = Vec::new();
            if let Some(calls) = raw_message.get("toolCalls").and_then(Value::as_array) {
                for call in calls {
                    parts.push(map_response_tool_call(call));
                }
            }
            if let Some(call_id) = tool.tool_call_id.as_deref()
                && role == "tool"
                && parts.is_empty()
            {
                parts.push(TrajectoryPart::ToolResult {
                    tool_call_id: Some(call_id.to_owned()),
                    tool_name: tool.tool_name.clone(),
                    output: Value::Null,
                });
            }
            parts
        }
        other => vec![TrajectoryPart::Unknown { raw: other.clone() }],
    }
}

fn map_part(raw_part: &Value, tool: Option<&MessageToolContext>) -> TrajectoryPart {
    let Some(part) = raw_part.as_object() else {
        return TrajectoryPart::Unknown {
            raw: raw_part.clone(),
        };
    };
    let kind = part
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match kind {
        "text" => TrajectoryPart::Text {
            text: part
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        "reasoning" => TrajectoryPart::Reasoning {
            text: part
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        "tool-call" => {
            let tool_call_id = part
                .get("toolCallId")
                .or_else(|| part.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let tool_name = part
                .get("toolName")
                .or_else(|| part.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            let input = part
                .get("input")
                .or_else(|| part.get("args"))
                .cloned()
                .unwrap_or(Value::Null);
            TrajectoryPart::ToolCall {
                tool_call_id,
                tool_name,
                input,
            }
        }
        "tool-result" => {
            let tool_call_id = part
                .get("toolCallId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| tool.and_then(|ctx| ctx.tool_call_id.clone()));
            let tool_name = part
                .get("toolName")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| tool.and_then(|ctx| ctx.tool_name.clone()));
            let output = part
                .get("output")
                .or_else(|| part.get("result"))
                .cloned()
                .unwrap_or(Value::Null);
            TrajectoryPart::ToolResult {
                tool_call_id,
                tool_name,
                output,
            }
        }
        "image" | "file" => TrajectoryPart::Image {
            media_type: part
                .get("mediaType")
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
        _ => TrajectoryPart::Unknown {
            raw: raw_part.clone(),
        },
    }
}

fn map_response_tool_call(raw: &Value) -> TrajectoryPart {
    let Some(call) = raw.as_object() else {
        return TrajectoryPart::Unknown { raw: raw.clone() };
    };
    let tool_call_id = call
        .get("id")
        .or_else(|| call.get("toolCallId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let tool_name = call
        .get("name")
        .or_else(|| call.get("toolName"))
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_owned();
    let input = call
        .get("input")
        .or_else(|| call.get("args"))
        .cloned()
        .unwrap_or(Value::Null);
    TrajectoryPart::ToolCall {
        tool_call_id,
        tool_name,
        input,
    }
}

fn try_parse_json(text: &str, is_error: bool) -> Value {
    if is_error {
        return json!({"type": "error-text", "value": text});
    }
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// 轨迹查看器搜索：跨 request 文本、工具名/ID 与消息内容匹配（大小写不敏感）。
pub fn filter_trajectory<'a>(
    records: &'a [TrajectoryRecord],
    query: &str,
) -> Vec<&'a TrajectoryRecord> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return records.iter().collect();
    }
    records
        .iter()
        .filter(|record| {
            let mut haystack = Vec::new();
            haystack.push(record.request_id.to_lowercase());
            haystack.push(record.display_model().to_lowercase());
            for name in &record.tool_names {
                haystack.push(name.to_lowercase());
            }
            if let Some(response) = &record.response {
                if let Some(text) = &response.text {
                    haystack.push(text.to_lowercase());
                }
                if let Some(text) = &response.reasoning_text {
                    haystack.push(text.to_lowercase());
                }
                for call in &response.tool_calls {
                    haystack.push(call.preview(400).to_lowercase());
                }
            }
            for message in &record.messages {
                haystack.push(message.role.to_lowercase());
                for part in &message.parts {
                    haystack.push(part.preview(1000).to_lowercase());
                    match part {
                        TrajectoryPart::ToolCall {
                            tool_call_id,
                            tool_name,
                            ..
                        } => {
                            if let Some(id) = tool_call_id {
                                haystack.push(id.to_lowercase());
                            }
                            haystack.push(tool_name.to_lowercase());
                        }
                        TrajectoryPart::ToolResult {
                            tool_call_id,
                            tool_name,
                            ..
                        } => {
                            if let Some(id) = tool_call_id {
                                haystack.push(id.to_lowercase());
                            }
                            if let Some(name) = tool_name {
                                haystack.push(name.to_lowercase());
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let Some(error) = &record.error {
                haystack.push(error.name.to_lowercase());
                haystack.push(error.message.to_lowercase());
            }
            haystack.iter().any(|text| text.contains(&needle))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-trajectory-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("cli").join("debug")).expect("temp debug dir");
        std::fs::create_dir_all(root.join("cli").join("rollout")).expect("temp rollout dir");
        root
    }

    #[test]
    fn sanitize_segment_and_tail_reading() {
        assert_eq!(sanitize_session_segment("sess/a b::c"), "sess-a-b-c");
        assert_eq!(sanitize_session_segment("---"), "no-session");
        assert_eq!(sanitize_session_segment(&"x".repeat(100)).len(), 80);

        let root = temp_root("tail");
        let path = root.join("line.jsonl");
        let content = format!("FIRST\n{}\nLAST\n", "x".repeat(1024));
        std::fs::write(&path, content).unwrap();
        let (text, truncated) = read_trajectory_file_tail(&path, 200).unwrap();
        assert!(truncated);
        assert!(!text.contains("FIRST"));
        // 截断在最后 200 字节内，第一条残行被丢弃，只剩最后一条完整行。
        assert!(text.ends_with("LAST\n") || text.ends_with("LAST"));
        let (full, truncated) = read_trajectory_file_tail(&path, 100_000).unwrap();
        assert!(!truncated);
        assert!(full.contains("FIRST"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reads_filters_sorts_and_expands_delta_records() {
        let root = temp_root("read");
        let file = root.join("cli").join("debug").join("model-io-sess_1.jsonl");
        let lines = [
            json!({"type":"model_io","sessionId":"other","requestId":"ignore","startedAt":"2026-12-20T10:00:00Z","request":{"messages":[]}}),
            json!({
                "type":"model_io","sessionId":"sess_1","requestId":"req_b","startedAt":"2026-12-20T10:00:02Z",
                "model":{"modelId":"m1","providerId":"p1","role":"main"},
                "querySource":"main_turn",
                "request":{"messagesKind":"delta","messageOffset":1,"messages":[{"role":"assistant","content":[{"type":"text","text":"second"}]}],"toolNames":["bash"]},
                "response":{"text":"ok","finishReason":"stop","usage":{"inputTokens":10,"outputTokens":5,"totalTokens":15,"cacheReadTokens":4,"reasoningTokens":1},"toolCalls":[{"id":"call_1","name":"bash","input":{"cmd":"ls"}}]}
            }),
            json!({
                "type":"model_io","sessionId":"sess_1","requestId":"req_a","startedAt":"2026-12-20T10:00:01+00:00",
                "model":{"modelId":"m1","providerId":"p1","role":"compact"},
                "request":{"messages":[{"role":"system","content":"Generate a concise title for this coding session. title"},{"role":"user","content":"hi"},{"role":"tool","toolCallId":"t1","toolName":"bash","content":"{\"stdout\":\"x\"}","is_error":false},{"role":"tool","toolCallId":"t2","content":"boom","isError":true}]},
                "error":{"name":"TimeoutError","message":"timed out"}
            }),
            json!({"type":"model_io","sessionId":"sess_1","requestId":"req_c","startedAt":"2026-12-20T10:00:03Z","request":{"messagesKind":"tail","messages":[{"role":"user","content":"reset"}]}}),
        ];
        let body = lines
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&file, body).unwrap();

        let trajectory = read_model_trajectory(&root, "sess_1", 200).unwrap();
        assert!(trajectory.available);
        assert_eq!(trajectory.records.len(), 3);
        assert!(!trajectory.truncated);
        assert_eq!(trajectory.source_files.len(), 1);

        let first = &trajectory.records[0];
        assert_eq!(first.request_id, "req_a");
        assert_eq!(first.call_source.kind, "sidecar");
        assert_eq!(
            first.call_source.query_source.as_deref(),
            Some("session_title")
        );
        assert_eq!(first.messages.len(), 4);
        assert_eq!(first.messages[0].parts[0].kind_label(), "文本");
        let TrajectoryPart::ToolResult {
            output,
            tool_call_id,
            tool_name,
            ..
        } = &first.messages[2].parts[0]
        else {
            panic!("expected tool result");
        };
        assert_eq!(tool_call_id.as_deref(), Some("t1"));
        assert_eq!(tool_name.as_deref(), Some("bash"));
        assert_eq!(output["stdout"], "x");
        let TrajectoryPart::ToolResult { output, .. } = &first.messages[3].parts[0] else {
            panic!("expected error tool result");
        };
        assert_eq!(output["type"], "error-text");
        assert_eq!(output["value"], "boom");
        assert_eq!(first.error.as_ref().unwrap().name, "TimeoutError");

        let second = &trajectory.records[1];
        assert_eq!(second.request_id, "req_b");
        assert_eq!(second.messages.len(), 2);
        assert_eq!(second.messages[0].role, "system");
        assert_eq!(second.messages[1].role, "assistant");
        assert_eq!(second.call_source.kind, "main");
        let response = second.response.as_ref().unwrap();
        assert_eq!(response.usage.as_ref().unwrap().total_tokens, Some(15));
        assert_eq!(response.usage.as_ref().unwrap().cache_read_tokens, Some(4));
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(second.display_model(), "p1/m1");
        assert!(response.text.as_deref() == Some("ok"));

        let third = &trajectory.records[2];
        assert_eq!(third.request_id, "req_c");
        assert_eq!(third.messages.len(), 1);
        assert_eq!(third.messages[0].role, "user");

        // limit 取最近 N 条，truncated 为真。
        let limited = read_model_trajectory(&root, "sess_1", 1).unwrap();
        assert_eq!(limited.records.len(), 1);
        assert_eq!(limited.records[0].request_id, "req_c");
        assert!(limited.truncated);
        assert_eq!(limited.total_tokens(), 0);

        // 从 rollout 目录也能补齐，且未知会话返回空记录但仍 available。
        let missing = read_model_trajectory(&root, "sess_missing", 200).unwrap();
        assert!(missing.available);
        assert!(missing.records.is_empty());
        assert!(missing.source_files.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parses_timestamps_and_filters_search() {
        assert_eq!(
            parse_timestamp_ms(Some("1970-01-01T00:00:00Z".to_owned())),
            Some(0)
        );
        assert_eq!(
            parse_timestamp_ms(Some("2026-12-20T08:00:00+08:00".to_owned())),
            parse_timestamp_ms(Some("2026-12-20T00:00:00Z".to_owned()))
        );
        assert_eq!(
            parse_timestamp_ms(Some("2026-12-20T00:00:00.500Z".to_owned())),
            Some(1_797_724_800_500)
        );
        let record = TrajectoryRecord {
            request_id: "req_1".to_owned(),
            attempt: 1,
            started_at: "2026-12-20T00:00:00Z".to_owned(),
            completed_at: None,
            duration_ms: Some(12),
            turn_id: None,
            trace_id: None,
            call_source: TrajectoryCallSource::default(),
            model: TrajectoryModel::default(),
            messages: vec![TrajectoryMessage {
                role: "user".to_owned(),
                parts: vec![TrajectoryPart::Text {
                    text: "Hello WORLD".to_owned(),
                }],
            }],
            tool_names: vec!["bash".to_owned()],
            response: None,
            error: None,
        };
        assert_eq!(
            filter_trajectory(std::slice::from_ref(&record), "world").len(),
            1
        );
        assert_eq!(
            filter_trajectory(std::slice::from_ref(&record), "bash").len(),
            1
        );
        assert!(filter_trajectory(std::slice::from_ref(&record), "missing").is_empty());
        assert_eq!(
            filter_trajectory(std::slice::from_ref(&record), "  ").len(),
            1
        );
    }
}
