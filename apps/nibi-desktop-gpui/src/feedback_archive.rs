//! 反馈诊断日志归档（W2-10）：移植 `services/src/feedback/feedbackLogArchive.ts` 与
//! `desktop/src/main/exportLogs.ts` 的反馈全量来源白名单、有界读取、当天窗口、严格编码检查、
//! 按策略脱敏与 zip 输出。压缩包只包含 `about.txt` 的计数/原因，不记录被跳过文件名或路径。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::logging::{
    self, CLI_MEMORY_DIAGNOSTIC_DIR, CLI_MEMORY_MAX_FILE_BYTES, CLI_MEMORY_MAX_FILES,
};

pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
pub const COMPACT_MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_VISITED_ENTRIES: usize = 2000;
const MAX_WALK_DEPTH: usize = 4;
const CLI_MEMORY_MAX_SAMPLES: usize = 8;
const CLI_MEMORY_MAX_ALLOCATIONS: usize = 32;
const CLI_MEMORY_MAX_STACK_DEPTH: usize = 8;
const CLI_MEMORY_MAX_COUNTER_KEYS: usize = 32;
static ARCHIVE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveContentPolicy {
    Diagnostic,
    ModelIo,
    CliConfig,
    CliMemory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackArchiveSource {
    pub directory: PathBuf,
    pub archive_prefix: String,
    pub exit_logs_only: bool,
    pub include_file_names: Option<Vec<String>>,
    pub only_current_day: bool,
    pub content_policy: ArchiveContentPolicy,
}

impl FeedbackArchiveSource {
    pub fn diagnostic(directory: PathBuf, archive_prefix: impl Into<String>) -> Self {
        Self {
            directory,
            archive_prefix: archive_prefix.into(),
            exit_logs_only: false,
            include_file_names: None,
            only_current_day: true,
            content_policy: ArchiveContentPolicy::Diagnostic,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedArchive {
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
struct SkippedStats {
    by_reason: BTreeMap<String, usize>,
}

impl SkippedStats {
    fn skip(&mut self, reason: &str) {
        *self.by_reason.entry(reason.to_owned()).or_insert(0) += 1;
    }
}

/// 反馈全量归档来源（顺序与旧桌面一致；排序优先级在归档内处理）。
pub fn default_full_sources(
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
) -> Vec<FeedbackArchiveSource> {
    vec![
        FeedbackArchiveSource {
            directory: cli_root.join(CLI_MEMORY_DIAGNOSTIC_DIR),
            archive_prefix: format!(".nibi/cli/{CLI_MEMORY_DIAGNOSTIC_DIR}"),
            exit_logs_only: false,
            include_file_names: None,
            only_current_day: false,
            content_policy: ArchiveContentPolicy::CliMemory,
        },
        FeedbackArchiveSource::diagnostic(config_dir.join("logs"), "logs"),
        FeedbackArchiveSource::diagnostic(cli_root.join("log"), ".nibi/cli/log"),
        FeedbackArchiveSource {
            directory: cli_root.to_path_buf(),
            archive_prefix: ".nibi/cli".to_owned(),
            exit_logs_only: false,
            include_file_names: Some(vec!["config.json".to_owned()]),
            only_current_day: false,
            content_policy: ArchiveContentPolicy::CliConfig,
        },
        FeedbackArchiveSource {
            directory: cli_root.join("rollout"),
            archive_prefix: ".nibi/cli/rollout".to_owned(),
            exit_logs_only: false,
            include_file_names: None,
            only_current_day: true,
            content_policy: ArchiveContentPolicy::ModelIo,
        },
        FeedbackArchiveSource {
            directory: storage_root.join("computer-use").join("run"),
            archive_prefix: ".nibi/computer-use/run".to_owned(),
            exit_logs_only: true,
            include_file_names: None,
            only_current_day: true,
            content_policy: ArchiveContentPolicy::Diagnostic,
        },
    ]
}

/// 紧凑归档（仅 app logs，2 MiB 上限）或全量归档（全部白名单来源，32 MiB 上限）。
pub fn prepare_feedback_log_archive(
    config_dir: &Path,
    cli_root: &Path,
    storage_root: &Path,
    output_root: &Path,
    full: bool,
    now_ms: i64,
    max_total_bytes: Option<u64>,
) -> Result<PreparedArchive, String> {
    let sources = if full {
        default_full_sources(config_dir, cli_root, storage_root)
    } else {
        vec![FeedbackArchiveSource::diagnostic(
            config_dir.join("logs"),
            "logs",
        )]
    };
    let budget = max_total_bytes.unwrap_or(if full {
        MAX_TOTAL_BYTES
    } else {
        COMPACT_MAX_TOTAL_BYTES
    });
    create_feedback_diagnostic_archive(&sources, output_root, now_ms, budget, |_, _| {})
}

pub fn cleanup_prepared_archive(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("archive-"))
    {
        fs::remove_dir_all(parent).map_err(|error| format!("清理临时归档目录失败：{error}"))?;
    }
    Ok(())
}

fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn generate_archive_dir(output_root: &Path) -> PathBuf {
    let counter = ARCHIVE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let stamp = unix_ms_now();
    output_root.join(format!("archive-{}-{stamp}-{counter}", std::process::id()))
}

fn is_memory_file_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("memory-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".jsonl") else {
        return false;
    };
    let Some((digits, uuid)) = rest.split_once('-') else {
        return false;
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let bytes = uuid.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn is_log_like_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") || lower.ends_with(".log") {
        return true;
    }
    if let Some(index) = lower.rfind(".log.") {
        let suffix = &lower[index + 5..];
        return !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit());
    }
    false
}

fn link_count_is_one(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink() == 1
    }
    #[cfg(windows)]
    {
        // Windows 的硬链接计数接口在稳定 Rust 中尚未开放；此平台按普通文件处理。
        let _ = metadata;
        true
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        true
    }
}

fn file_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn decode_strict(bytes: &[u8], encoding: &str) -> Option<String> {
    let text = match encoding {
        "utf-16le" | "utf-16be" => {
            if !bytes.len().is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    if encoding == "utf-16le" {
                        u16::from_le_bytes([pair[0], pair[1]])
                    } else {
                        u16::from_be_bytes([pair[0], pair[1]])
                    }
                })
                .collect();
            String::from_utf16(&units).ok()?
        }
        _ => std::str::from_utf8(bytes).ok()?.to_owned(),
    };
    if text
        .chars()
        .any(|ch| (ch as u32) < 32 && !matches!(ch, '\t' | '\n' | '\r'))
    {
        return None;
    }
    Some(text)
}

fn detect_encoding_from_prefix(prefix: &[u8]) -> (&'static str, usize) {
    if prefix.len() >= 2 && prefix[0] == 0xff && prefix[1] == 0xfe {
        ("utf-16le", 2)
    } else if prefix.len() >= 2 && prefix[0] == 0xfe && prefix[1] == 0xff {
        ("utf-16be", 2)
    } else {
        ("utf-8", 0)
    }
}

fn decode_diagnostic_tail(bytes: &[u8], encoding: &str, json_lines: bool) -> Option<String> {
    let width = if encoding == "utf-8" { 1 } else { 2 };
    if bytes.len() < width * 2 {
        return None;
    }
    let newline: &[u8] = match encoding {
        "utf-16le" => &[10, 0],
        "utf-16be" => &[0, 10],
        _ => &[10],
    };
    let mut first: Option<usize> = None;
    let mut last: Option<usize> = None;
    let mut index = 0usize;
    while index + width <= bytes.len() {
        if index.is_multiple_of(width) && &bytes[index..index + width] == newline {
            if first.is_none() {
                first = Some(index);
            }
            last = Some(index);
        }
        index += width;
    }
    let (Some(first), Some(last)) = (first, last) else {
        return None;
    };
    if last <= first {
        return None;
    }
    let slice = &bytes[first + width..last + width];
    let text = decode_strict(slice, encoding)?;
    let mut output = String::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_log_line = is_structured_log_line(trimmed);
        let is_json_line = if json_lines && trimmed.starts_with('{') {
            serde_json::from_str::<Value>(trimmed)
                .map(|value| value.is_object())
                .unwrap_or(false)
        } else {
            false
        };
        if is_log_line || is_json_line {
            output.push_str(line);
            output.push('\n');
        }
    }
    Some(output)
}

fn is_structured_log_line(line: &str) -> bool {
    // [YYYY-MM-DD HH:MM:SS] [LEVEL] ... 或 [YYYY-MM-DDTHH:MM:SS...] [LEVEL]
    let bytes = line.as_bytes();
    if bytes.len() < 22 || bytes[0] != b'[' || bytes[5] != b'-' || bytes[8] != b'-' {
        return false;
    }
    if !bytes[1..11].iter().enumerate().all(|(index, byte)| {
        if matches!(index, 4 | 7) {
            *byte == b'-'
        } else {
            byte.is_ascii_digit()
        }
    }) {
        return false;
    }
    let lower = line.to_ascii_lowercase();
    ["[debug]", "[info]", "[warn]", "[error]"]
        .iter()
        .any(|level| lower.contains(level))
}

fn read_archive_file_text(
    file: &mut File,
    size: u64,
    limit: u64,
    is_json_lines: bool,
) -> Result<(String, bool), String> {
    // 返回 (text, truncated)。截断读尾部完整行，保持两种编码的口径。
    let start = size.saturating_sub(limit);
    if start == 0 {
        let mut bytes = Vec::with_capacity(size as usize);
        file.seek(SeekFrom::Start(0))
            .map_err(|error| format!("定位诊断文件失败：{error}"))?;
        file.take(size)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("读取诊断文件失败：{error}"))?;
        let (encoding, bom) = detect_encoding_from_prefix(&bytes);
        let body = if bom > 0 && bytes.len() >= bom {
            &bytes[bom..]
        } else {
            &bytes[..]
        };
        let text = decode_strict(body, encoding).ok_or_else(|| "unsupported-text".to_owned())?;
        return Ok((text, false));
    }
    let mut prefix = [0u8; 2];
    file.seek(SeekFrom::Start(0))
        .map_err(|error| format!("定位诊断文件失败：{error}"))?;
    let _ = file.read(&mut prefix);
    let (encoding, _) = detect_encoding_from_prefix(&prefix);
    let mut offset = start;
    if encoding != "utf-8" && !offset.is_multiple_of(2) {
        offset += 1;
    }
    if offset >= size {
        return Err("no-complete-record".to_owned());
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| format!("定位诊断文件失败：{error}"))?;
    let mut bytes = Vec::with_capacity((size - offset) as usize);
    file.take(size - offset)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("读取诊断文件失败：{error}"))?;
    let text = decode_diagnostic_tail(&bytes, encoding, is_json_lines)
        .ok_or_else(|| "no-complete-record".to_owned())?;
    if text.is_empty() {
        return Err("no-complete-record".to_owned());
    }
    Ok((text, true))
}

fn pick_scalar(
    target: &mut Map<String, Value>,
    source: &Map<String, Value>,
    key: &str,
    kind: &str,
) {
    let matches = match kind {
        "string" => source.get(key).is_some_and(Value::is_string),
        "number" => source.get(key).is_some_and(Value::is_number),
        "boolean" => source.get(key).is_some_and(Value::is_boolean),
        _ => false,
    };
    if matches && let Some(value) = source.get(key) {
        target.insert(key.to_owned(), value.clone());
    }
}

fn pick_safe_section(
    source: &Map<String, Value>,
    scalar_fields: &[(&str, &str)],
    string_array_fields: &[&str],
    boolean_map_fields: &[&str],
) -> Option<Value> {
    let mut result = Map::new();
    for (key, kind) in scalar_fields {
        pick_scalar(&mut result, source, key, kind);
    }
    for key in string_array_fields {
        if source
            .get(*key)
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().all(Value::is_string))
        {
            result.insert((*key).to_owned(), source[*key].clone());
        }
    }
    for key in boolean_map_fields {
        if let Some(map) = source.get(*key).and_then(Value::as_object)
            && map.values().all(Value::is_boolean)
        {
            result.insert((*key).to_owned(), Value::Object(map.clone()));
        }
    }
    if result.is_empty() {
        None
    } else {
        Some(Value::Object(result))
    }
}

/// CLI 配置安全投影：只保留明确的非敏感配置字段，插件 options/MCP/网络/hooks 全部丢弃。
pub fn sanitize_cli_config(text: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    let root = parsed.as_object()?;
    let mut projection = Map::new();
    if let Some(model) = root.get("model").and_then(Value::as_str) {
        projection.insert("model".to_owned(), Value::String(model.to_owned()));
    }
    type SectionProjection = (
        &'static str,
        Vec<(&'static str, &'static str)>,
        Vec<&'static str>,
        Vec<&'static str>,
    );
    let sections: Vec<SectionProjection> = vec![
        (
            "modelStream",
            vec![("idleTimeoutMs", "number")],
            vec![],
            vec![],
        ),
        (
            "permission",
            vec![
                ("mode", "string"),
                ("autoApproveHighRisk", "boolean"),
                ("allowMediumRiskInAuto", "boolean"),
            ],
            vec!["allowedTools", "disallowedTools"],
            vec![],
        ),
        (
            "features",
            vec![
                ("compact", "boolean"),
                ("rewind", "boolean"),
                ("subagent", "boolean"),
                ("memory", "boolean"),
                ("skill", "boolean"),
                ("mcp", "boolean"),
            ],
            vec![],
            vec![],
        ),
        ("memory", vec![("use", "boolean")], vec![], vec![]),
        (
            "plugins",
            vec![("enabled", "boolean")],
            vec!["suppressedBuiltins"],
            vec!["enabledPlugins"],
        ),
        (
            "skills",
            vec![
                ("enabled", "boolean"),
                ("includeInstructions", "boolean"),
                ("metadataBudget", "number"),
            ],
            vec![],
            vec![],
        ),
        (
            "logging",
            vec![("level", "string"), ("format", "string")],
            vec![],
            vec![],
        ),
        (
            "ui",
            vec![("locale", "string"), ("theme", "string")],
            vec![],
            vec![],
        ),
        (
            "toolConcurrency",
            vec![("maxConcurrency", "number")],
            vec![],
            vec![],
        ),
        (
            "modelAnomalyGuard",
            vec![
                ("toolCallWarningThreshold", "number"),
                ("repeatedToolCallWarningThreshold", "number"),
                ("maxBudgetWarningsPerTurn", "number"),
            ],
            vec![],
            vec![],
        ),
    ];
    for (key, scalars, arrays, bool_maps) in sections {
        let Some(section) = root.get(key).and_then(Value::as_object) else {
            continue;
        };
        let array_refs: Vec<&str> = arrays.clone();
        let bool_refs: Vec<&str> = bool_maps.clone();
        if let Some(section_value) = pick_safe_section(section, &scalars, &array_refs, &bool_refs) {
            projection.insert(key.to_owned(), section_value);
        }
    }
    let serialized = serde_json::to_string_pretty(&Value::Object(projection)).ok()?;
    Some(logging::redact_diagnostic_log_text(&serialized))
}

fn read_non_negative_int(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite() && *number >= 0.0)
        .map(|number| number.round().min(9_007_199_254_740_991.0) as u64)
        .unwrap_or(0)
}

fn read_diagnostic_token(value: Option<&Value>, max_len: usize) -> String {
    let Some(text) = value.and_then(Value::as_str) else {
        return String::new();
    };
    if text.is_empty() || text.len() > max_len {
        return String::new();
    }
    if !text
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return String::new();
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("sk-")
        || lower.starts_with("ghp_")
        || lower.starts_with("gho_")
        || lower.starts_with("xoxb-")
        || lower.starts_with("bearer")
        || lower.contains("token")
        || lower.contains("secret")
    {
        return String::new();
    }
    text.to_owned()
}

fn read_diagnostic_counters(value: Option<&Value>) -> Map<String, Value> {
    let mut counters = Map::new();
    let Some(source) = value.and_then(Value::as_object) else {
        return counters;
    };
    for (key, raw) in source {
        if counters.len() >= CLI_MEMORY_MAX_COUNTER_KEYS {
            break;
        }
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        {
            continue;
        }
        if !raw.is_number() {
            continue;
        }
        counters.insert(key.clone(), json!(read_non_negative_int(Some(raw))));
    }
    counters
}

/// CLI 内存诊断白名单投影；格式非法返回 None（调用方按 invalid-memory-diagnostic 跳过）。
pub fn sanitize_cli_memory_diagnostic(text: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    let raw = parsed.as_object()?;
    if raw.get("format").and_then(Value::as_str) != Some("nibi-cli-memory-v1") {
        return None;
    }
    let sampler = raw.get("sampler")?.as_object()?;
    let state = sampler.get("state").and_then(Value::as_str)?;
    if !matches!(
        state,
        "active" | "unsupported" | "budget-exceeded" | "error"
    ) {
        return None;
    }
    let samples_raw = raw.get("samples")?.as_array()?;
    let start = samples_raw.len().saturating_sub(CLI_MEMORY_MAX_SAMPLES);
    let samples: Vec<Value> = samples_raw[start..]
        .iter()
        .filter_map(Value::as_object)
        .map(|row| {
            json!({
                "at": read_non_negative_int(row.get("at")),
                "rss": read_non_negative_int(row.get("rss")),
                "heapUsed": read_non_negative_int(row.get("heapUsed")),
                "heapTotal": read_non_negative_int(row.get("heapTotal")),
                "external": read_non_negative_int(row.get("external")),
                "arrayBuffers": read_non_negative_int(row.get("arrayBuffers")),
                "heapLimit": read_non_negative_int(row.get("heapLimit")),
                "counters": read_diagnostic_counters(row.get("counters")),
            })
        })
        .collect();
    let allocations: Vec<Value> = raw
        .get("allocations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(CLI_MEMORY_MAX_ALLOCATIONS)
                .filter_map(Value::as_object)
                .filter_map(|row| {
                    let stack = row.get("stack")?.as_array()?;
                    let start = stack.len().saturating_sub(CLI_MEMORY_MAX_STACK_DEPTH);
                    let frames: Vec<Value> = stack[start..]
                        .iter()
                        .filter_map(Value::as_object)
                        .map(|frame| {
                            let name = frame
                                .get("name")
                                .and_then(Value::as_str)
                                .filter(|name| {
                                    name.len() <= 64
                                        && name.bytes().all(|byte| {
                                            byte.is_ascii_alphanumeric()
                                                || matches!(
                                                    byte,
                                                    b'_' | b'$'
                                                        | b'.'
                                                        | b'['
                                                        | b']'
                                                        | b'<'
                                                        | b'>'
                                                        | b'-'
                                                )
                                        })
                                        && read_diagnostic_token(
                                            Some(&Value::String((*name).to_owned())),
                                            64,
                                        ) == *name
                                })
                                .unwrap_or("");
                            json!({
                                "name": name,
                                "line": read_non_negative_int(frame.get("line")),
                                "column": read_non_negative_int(frame.get("column")),
                            })
                        })
                        .collect();
                    Some(json!({
                        "bytes": read_non_negative_int(row.get("bytes")),
                        "stack": frames,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    let counters_raw = raw.get("counters").and_then(Value::as_object);
    let last_error = counters_raw
        .and_then(|counters| counters.get("lastError"))
        .and_then(Value::as_str)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 40
                && value.as_bytes()[0].is_ascii_lowercase()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
        .unwrap_or("");
    let record = json!({
        "format": "nibi-cli-memory-v1",
        "timestamp": read_non_negative_int(raw.get("timestamp")),
        "instanceId": raw.get("instanceId").and_then(Value::as_str)
            .filter(|value| value.len() == 36 && value.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-'))
            .unwrap_or(""),
        "pid": read_non_negative_int(raw.get("pid")),
        "version": read_diagnostic_token(raw.get("version"), 80),
        "commit": read_diagnostic_token(raw.get("commit"), 80),
        "node": read_diagnostic_token(raw.get("node"), 80),
        "v8": read_diagnostic_token(raw.get("v8"), 80),
        "bundleSha256": raw.get("bundleSha256").and_then(Value::as_str)
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
            .unwrap_or_default(),
        "sampler": {
            "state": state,
            "intervalBytes": read_non_negative_int(sampler.get("intervalBytes")),
            "windowStartedAt": read_non_negative_int(sampler.get("windowStartedAt")),
            "profileCapturedAt": read_non_negative_int(sampler.get("profileCapturedAt")),
            "durationMs": read_non_negative_int(sampler.get("durationMs")),
        },
        "samples": samples,
        "allocations": allocations,
        "counters": {
            "sampledTurns": read_non_negative_int(counters_raw.and_then(|value| value.get("sampledTurns"))),
            "droppedSamples": read_non_negative_int(counters_raw.and_then(|value| value.get("droppedSamples"))),
            "fileBytes": read_non_negative_int(counters_raw.and_then(|value| value.get("fileBytes"))),
            "lastError": last_error,
        },
    });
    Some(format!("{record}\n"))
}

fn sanitize_archive_text(policy: ArchiveContentPolicy, text: &str) -> Result<String, String> {
    match policy {
        ArchiveContentPolicy::Diagnostic => Ok(logging::redact_diagnostic_log_text(text)),
        ArchiveContentPolicy::ModelIo => Ok(logging::redact_feedback_diagnostic_text(text)),
        ArchiveContentPolicy::CliConfig => {
            sanitize_cli_config(text).ok_or_else(|| "invalid-config".to_owned())
        }
        ArchiveContentPolicy::CliMemory => sanitize_cli_memory_diagnostic(text)
            .ok_or_else(|| "invalid-memory-diagnostic".to_owned()),
    }
}

fn about_text(now_ms: i64, included: usize, truncated: usize, skipped: &SkippedStats) -> String {
    let timestamp = {
        let seconds = now_ms.div_euclid(1000);
        let millis = now_ms.rem_euclid(1000);
        let days = seconds.div_euclid(86_400);
        let secs = seconds.rem_euclid(86_400);
        let (year, month, day) = crate::storage_catalog::civil_from_days(days);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
            secs / 3600,
            (secs % 3600) / 60,
            secs % 60
        )
    };
    let skipped_total: usize = skipped.by_reason.values().sum();
    let skipped_json =
        serde_json::to_string(&skipped.by_reason).unwrap_or_else(|_| "{}".to_owned());
    format!(
        "NIBI diagnostic logs\ntimestamp: {timestamp}\nappVersion: {}\ncommit: {}\nnode: NIBI Rust kernel\nos: {} ({})\nincludedLogFiles: {included}\ntruncatedLogFiles: {truncated}\nskippedLogFiles: {skipped_total}\nskippedLogFilesByReason: {skipped_json}\nScope: diagnostic text logs modified today (oversized logs retain complete tail records), bounded CLI memory evidence and a non-sensitive CLI config projection; credentials redacted, model I/O payloads removed.\n",
        crate::about::product_version(),
        option_env!("NIBI_BUILD_COMMIT").unwrap_or("unknown"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

#[allow(clippy::too_many_arguments)]
fn walk_archive_source(
    directory: &Path,
    relative: &str,
    depth: usize,
    source: &FeedbackArchiveSource,
    now_ms: i64,
    visited: &mut usize,
    visit_limit: usize,
    memory_files: &mut usize,
    entries: &mut Vec<(String, Vec<u8>)>,
    skipped: &mut SkippedStats,
    truncated: &mut usize,
    total_bytes: &mut u64,
    budget: u64,
    source_byte_limit: u64,
    progress: &mut impl FnMut(u64, u64),
) {
    if depth > MAX_WALK_DEPTH || *visited >= visit_limit {
        return;
    }
    let Ok(read) = fs::read_dir(directory) else {
        return;
    };
    let mut items: Vec<_> = read.flatten().collect();
    items.sort_by_key(|entry| entry.file_name());
    for entry in items {
        if *visited >= visit_limit {
            return;
        }
        *visited += 1;
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let absolute = entry.path();
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy().into_owned();
        let archive_name = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        let is_explicit_file_source = source.include_file_names.is_some();
        if file_type.is_dir()
            && !source.exit_logs_only
            && !is_explicit_file_source
            && source.content_policy != ArchiveContentPolicy::CliMemory
        {
            walk_archive_source(
                &absolute,
                &archive_name,
                depth + 1,
                source,
                now_ms,
                visited,
                visit_limit,
                memory_files,
                entries,
                skipped,
                truncated,
                total_bytes,
                budget,
                source_byte_limit,
                progress,
            );
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let name_matches = if is_explicit_file_source {
            source
                .include_file_names
                .as_ref()
                .is_some_and(|names| names.contains(&name))
        } else if source.exit_logs_only {
            name.ends_with(".exit.log")
        } else {
            is_log_like_file_name(&name)
        };
        if !name_matches {
            continue;
        }
        if source.content_policy == ArchiveContentPolicy::CliMemory
            && (!is_memory_file_name(&name) || *memory_files >= CLI_MEMORY_MAX_FILES)
        {
            continue;
        }
        let Ok(metadata_before) = fs::symlink_metadata(&absolute) else {
            skipped.skip("not-regular-file");
            continue;
        };
        if !metadata_before.is_file() || metadata_before.file_type().is_symlink() {
            skipped.skip("not-regular-file");
            continue;
        }
        if !link_count_is_one(&metadata_before) {
            skipped.skip("hard-link");
            continue;
        }
        if source.only_current_day
            && !crate::storage_catalog::is_same_local_day(file_mtime_ms(&metadata_before), now_ms)
        {
            skipped.skip("not-current-day");
            continue;
        }
        let mut file = match File::open(&absolute) {
            Ok(file) => file,
            Err(_) => {
                skipped.skip("open-failed");
                continue;
            }
        };
        let Ok(opened) = file.metadata() else {
            skipped.skip("opened-file-policy");
            continue;
        };
        if !opened.is_file()
            || !link_count_is_one(&opened)
            || (source.only_current_day
                && !crate::storage_catalog::is_same_local_day(file_mtime_ms(&opened), now_ms))
        {
            skipped.skip("opened-file-policy");
            continue;
        }
        let file_limit = if source.content_policy == ArchiveContentPolicy::CliMemory {
            CLI_MEMORY_MAX_FILE_BYTES
        } else {
            MAX_FILE_BYTES
        };
        let limit = file_limit.min(source_byte_limit.saturating_sub(*total_bytes));
        if limit == 0
            || (matches!(
                source.content_policy,
                ArchiveContentPolicy::CliConfig | ArchiveContentPolicy::CliMemory
            ) && opened.len() > limit)
        {
            skipped.skip(if limit >= file_limit {
                "file-size-limit"
            } else if source_byte_limit < budget {
                "source-size-limit"
            } else {
                "total-size-limit"
            });
            continue;
        }
        let size = opened.len();
        let is_json_lines = {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".jsonl") || lower.ends_with(".ndjson")
        };
        let (text, was_truncated) =
            match read_archive_file_text(&mut file, size, limit, is_json_lines) {
                Ok(value) => value,
                Err(reason) => {
                    skipped.skip(&reason);
                    continue;
                }
            };
        if text.is_empty() {
            skipped.skip("no-complete-record");
            continue;
        }
        let sanitized = match sanitize_archive_text(source.content_policy, &text) {
            Ok(sanitized) => sanitized,
            Err(reason) => {
                skipped.skip(&reason);
                continue;
            }
        };
        let mut data = sanitized.into_bytes();
        let mut output_truncated = false;
        if data.len() as u64 > limit
            && !matches!(
                source.content_policy,
                ArchiveContentPolicy::CliConfig | ArchiveContentPolicy::CliMemory
            )
        {
            output_truncated = true;
            let boundary_start = data.len().saturating_sub(limit as usize + 1);
            if let Some(offset) = data[boundary_start..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                data = data[boundary_start + offset + 1..].to_vec()
            }
        }
        if data.is_empty() || data.len() as u64 > limit {
            skipped.skip("redacted-size-limit");
            continue;
        }
        if source.content_policy == ArchiveContentPolicy::CliMemory {
            *memory_files += 1;
        }
        entries.push((archive_name, data));
        if was_truncated || output_truncated {
            *truncated += 1;
        }
        let read_length = size.saturating_sub(size.saturating_sub(limit));
        *total_bytes += read_length.max(
            entries
                .last()
                .map(|(_, data)| data.len() as u64)
                .unwrap_or(0),
        );
        progress(*total_bytes, budget);
    }
}

/// 反馈上传唯一归档入口：来源排序/预算/白名单/严格解码/脱敏/zip；失败清理临时目录。
pub fn create_feedback_diagnostic_archive(
    sources: &[FeedbackArchiveSource],
    output_root: &Path,
    now_ms: i64,
    max_total_bytes: u64,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<PreparedArchive, String> {
    fs::create_dir_all(output_root).map_err(|error| format!("无法创建反馈归档目录：{error}"))?;
    let output_dir = generate_archive_dir(output_root);
    let output_path = output_dir.join("nibi-diagnostic-logs.zip");
    let result = (|| -> Result<PreparedArchive, String> {
        let budget = max_total_bytes.min(MAX_TOTAL_BYTES);
        on_progress(0, 0);
        // 可用来源：目录存在、不是符号链接（规范化系统目录别名后遍历）。
        let mut available: Vec<(FeedbackArchiveSource, PathBuf)> = sources
            .iter()
            .filter_map(|source| {
                let link_meta = fs::symlink_metadata(&source.directory).ok()?;
                if link_meta.file_type().is_symlink() || !link_meta.is_dir() {
                    return None;
                }
                let root = fs::canonicalize(&source.directory).ok()?;
                Some((source.clone(), root))
            })
            .collect();
        available.sort_by_key(|(source, _)| {
            let memory_rank = if source.content_policy == ArchiveContentPolicy::CliMemory {
                0
            } else {
                1
            };
            let explicit_rank = if source.include_file_names.is_some() || source.exit_logs_only {
                0
            } else {
                1
            };
            (memory_rank, explicit_rank)
        });
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut skipped = SkippedStats::default();
        let mut truncated = 0usize;
        let mut total_bytes = 0u64;
        let mut visited = 0usize;
        fs::create_dir_all(&output_dir)
            .map_err(|error| format!("无法创建反馈归档临时目录：{error}"))?;
        for (index, (source, root)) in available.iter().enumerate() {
            let remaining_sources = available.len() - index;
            let source_byte_limit =
                total_bytes + (budget.saturating_sub(total_bytes)) / remaining_sources as u64;
            let visit_limit =
                visited + (MAX_VISITED_ENTRIES.saturating_sub(visited)) / remaining_sources;
            let mut memory_files = 0usize;
            walk_archive_source(
                root,
                &source.archive_prefix,
                0,
                source,
                now_ms,
                &mut visited,
                visit_limit,
                &mut memory_files,
                &mut entries,
                &mut skipped,
                &mut truncated,
                &mut total_bytes,
                budget,
                source_byte_limit,
                &mut on_progress,
            );
            // 非当天窗口、非法扩展名等通过候选过滤跳过，不计入 skipped 统计（旧归档仅统计候选失败）。
        }
        let included = entries.len();
        entries.push((
            "about.txt".to_owned(),
            about_text(now_ms, included, truncated, &skipped).into_bytes(),
        ));
        logging::write_zip_entries(&output_path, &entries)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&output_path, fs::Permissions::from_mode(0o600));
        }
        let size = fs::metadata(&output_path)
            .map_err(|error| format!("读取归档大小失败：{error}"))?
            .len();
        on_progress(size, size);
        Ok(PreparedArchive {
            path: output_path.clone(),
            size,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&output_dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-feedback-archive-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cli_config_projection_drops_unknown_and_redacts() {
        let input = json!({
            "model": "m1",
            "permission": {
                "mode": "auto",
                "autoApproveHighRisk": true,
                "allowedTools": ["bash"],
                "token": "leak"
            },
            "plugins": {"enabled": true, "enabledPlugins": {"a": true}, "options": {"secret": 1}},
            "mcp": {"servers": {"x": {"token": "leak"}}},
            "unknown": "drop"
        })
        .to_string();
        let output = sanitize_cli_config(&input).unwrap();
        assert!(output.contains("\"model\": \"m1\""));
        assert!(output.contains("\"mode\": \"auto\""));
        assert!(output.contains("allowedTools"));
        assert!(output.contains("enabledPlugins"));
        assert!(!output.contains("unknown"));
        assert!(!output.contains("leak"));
        assert!(!output.contains("mcp"));
        assert!(sanitize_cli_config("not json").is_none());
    }

    #[test]
    fn cli_memory_projection_bounds_and_rejects_invalid() {
        let input = json!({
            "format": "nibi-cli-memory-v1",
            "timestamp": 123.9,
            "instanceId": "123e4567-e89b-12d3-a456-426614174000",
            "pid": 42,
            "version": "1.2.3",
            "commit": "abc123",
            "node": "v24.0.0",
            "v8": "13.0",
            "bundleSha256": "a".repeat(64),
            "sampler": {"state": "active", "intervalBytes": 1024, "windowStartedAt": 1, "profileCapturedAt": 2, "durationMs": 3},
            "samples": [{"at": 1, "rss": 2, "heapUsed": 3, "counters": {"turns": 1, "bad key": 2}}],
            "allocations": [{"bytes": 10, "stack": [{"name": "foo", "line": 1, "column": 2}, {"name": "/secret/path", "line": 3, "column": 4}]}],
            "counters": {"sampledTurns": 4, "lastError": "oom", "extra": "drop"},
            "raw": "drop"
        })
        .to_string();
        let output = sanitize_cli_memory_diagnostic(&input).unwrap();
        assert!(
            output.contains("\"format\":\"nibi-cli-memory-v1\"")
                || output.contains("\"format\": \"nibi-cli-memory-v1\"")
        );
        assert!(output.contains("\"rss\":2"));
        assert!(output.contains("\"name\":\"foo\""));
        assert!(!output.contains("/secret/path"));
        assert!(!output.contains("\"raw\""));
        assert!(!output.contains("extra"));
        assert!(sanitize_cli_memory_diagnostic(r#"{"format":"bad"}"#).is_none());
    }

    #[test]
    fn builds_bounded_archive_with_allowlist_and_redaction() {
        let root = temp_dir("full");
        let config_dir = root.join("v2");
        let cli_root = root.join("cli");
        let storage_root = root.join("storage");
        fs::create_dir_all(config_dir.join("logs")).unwrap();
        fs::create_dir_all(cli_root.join("log")).unwrap();
        fs::create_dir_all(cli_root.join("rollout")).unwrap();
        fs::create_dir_all(storage_root.join("computer-use").join("run")).unwrap();
        fs::create_dir_all(cli_root.join(CLI_MEMORY_DIAGNOSTIC_DIR)).unwrap();
        let now_ms = unix_ms_now();
        let secrets = "token=[REDACTED] should-not-leak";
        fs::write(
            config_dir.join("logs").join("2026-12-21.log"),
            format!("[2026-12-21 10:00:00] [INFO] [pid:1] [test] api_key=sk-secret visible /Users/alice/x\n{secrets}\n"),
        )
        .unwrap();
        fs::write(
            cli_root.join("log").join("cli.log"),
            "[2026-12-21 10:00:00] [WARN] cli token=abc visible-cli\n",
        )
        .unwrap();
        fs::write(
            cli_root.join("config.json"),
            r#"{"model":"m1","token":"config-secret","mcp":{"x":1}}"#,
        )
        .unwrap();
        fs::write(
            cli_root.join("rollout").join("model-io-a.jsonl"),
            r#"{"content":"private-prompt","messages":[{"role":"user","content":"secret body"}],"usage":{"max_tokens":5}}"#,
        )
        .unwrap();
        fs::write(
            storage_root
                .join("computer-use")
                .join("run")
                .join("helper.exit.log"),
            "[2026-12-21 10:00:00] [INFO] helper exit visible-helper\n",
        )
        .unwrap();
        fs::write(
            storage_root
                .join("computer-use")
                .join("run")
                .join(".tokens"),
            "broker-secret",
        )
        .unwrap();
        fs::write(
            cli_root.join(CLI_MEMORY_DIAGNOSTIC_DIR).join("memory-1-123e4567-e89b-12d3-a456-426614174000.jsonl"),
            r#"{"format":"nibi-cli-memory-v1","sampler":{"state":"active"},"samples":[{"at":1,"rss":2}],"counters":{"sampledTurns":1}}"#,
        )
        .unwrap();
        fs::write(cli_root.join("other.log"), "not-a-source").unwrap();

        let sources = default_full_sources(&config_dir, &cli_root, &storage_root);
        let archive = create_feedback_diagnostic_archive(
            &sources,
            &root.join("feedback").join("logs"),
            now_ms,
            MAX_TOTAL_BYTES,
            |_, _| {},
        )
        .unwrap();
        assert!(archive.path.ends_with("nibi-diagnostic-logs.zip"));
        let file = File::open(&archive.path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut names = Vec::new();
        for index in 0..zip.len() {
            names.push(zip.by_index(index).unwrap().name().unwrap().into_owned());
        }
        assert!(names.contains(&"logs/2026-12-21.log".to_owned()));
        assert!(names.contains(&".nibi/cli/log/cli.log".to_owned()));
        assert!(names.contains(&".nibi/cli/config.json".to_owned()));
        assert!(names.contains(&".nibi/cli/rollout/model-io-a.jsonl".to_owned()));
        assert!(names.contains(&".nibi/computer-use/run/helper.exit.log".to_owned()));
        assert!(
            !names
                .iter()
                .any(|name| name.ends_with(".tokens") || name.ends_with("other.log"))
        );

        let mut log_text = String::new();
        zip.by_name("logs/2026-12-21.log")
            .unwrap()
            .read_to_string(&mut log_text)
            .unwrap();
        assert!(log_text.contains("visible"));
        assert!(!log_text.contains("sk-secret"));
        assert!(log_text.contains("[USER_PATH]"));
        assert!(!log_text.contains("should-not-leak"));
        let mut rollout = String::new();
        zip.by_name(".nibi/cli/rollout/model-io-a.jsonl")
            .unwrap()
            .read_to_string(&mut rollout)
            .unwrap();
        assert!(!rollout.contains("private-prompt"));
        assert!(!rollout.contains("secret body"));
        assert!(rollout.contains("max_tokens"));
        let mut about = String::new();
        zip.by_name("about.txt")
            .unwrap()
            .read_to_string(&mut about)
            .unwrap();
        assert!(about.contains("includedLogFiles: 6"));
        assert!(about.contains("skippedLogFilesByReason"));
        cleanup_prepared_archive(&archive.path).unwrap();
        assert!(!archive.path.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn compact_archive_tail_keeps_complete_lines_and_skips_oversized_config() {
        let root = temp_dir("compact");
        let config_dir = root.join("v2");
        let cli_root = root.join("cli");
        let storage_root = root.join("storage");
        fs::create_dir_all(config_dir.join("logs")).unwrap();
        fs::write(
            config_dir.join("logs").join("big.log"),
            "[2026-12-21 10:00:00] [INFO] old-line-1\n[2026-12-21 10:00:01] [INFO] old-line-2\n[2026-12-21 10:00:02] [INFO] keep-tail-line\n",
        )
        .unwrap();
        let archive = prepare_feedback_log_archive(
            &config_dir,
            &cli_root,
            &storage_root,
            &root.join("out"),
            false,
            unix_ms_now(),
            Some(80),
        )
        .unwrap();
        let file = File::open(&archive.path).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut text = String::new();
        zip.by_name("logs/big.log")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains("keep-tail-line"));
        assert!(!text.contains("old-line-1"));
        assert!(archive.path.exists());
        cleanup_prepared_archive(&archive.path).unwrap();

        // 超过 8MiB 的配置文件按 file-size-limit 跳过，不读入内存。
        fs::create_dir_all(&cli_root).unwrap();
        fs::write(
            cli_root.join("config.json"),
            "x".repeat((MAX_FILE_BYTES + 1) as usize),
        )
        .unwrap();
        let arch = create_feedback_diagnostic_archive(
            &[FeedbackArchiveSource {
                directory: cli_root.clone(),
                archive_prefix: ".nibi/cli".to_owned(),
                exit_logs_only: false,
                include_file_names: Some(vec!["config.json".to_owned()]),
                only_current_day: false,
                content_policy: ArchiveContentPolicy::CliConfig,
            }],
            &root.join("out2"),
            unix_ms_now(),
            MAX_TOTAL_BYTES,
            |_, _| {},
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&arch.path).unwrap()).unwrap();
        let mut about = String::new();
        zip.by_name("about.txt")
            .unwrap()
            .read_to_string(&mut about)
            .unwrap();
        assert!(about.contains("includedLogFiles: 0"));
        assert!(about.contains("\"file-size-limit\":1"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn content_policy_detects_utf16_and_rejects_binary() {
        let root = temp_dir("utf16");
        let file_path = root.join("file.log");
        {
            let mut file = File::create(&file_path).unwrap();
            file.write_all(&[0xff, 0xfe]).unwrap();
            let text = "[2026-12-21 10:00:00] [INFO] 中文 visible token=abc\n";
            for unit in text.encode_utf16() {
                file.write_all(&unit.to_le_bytes()).unwrap();
            }
            file.flush().unwrap();
        }
        let bytes = fs::read(&file_path).unwrap();
        let prefix = &bytes[..2];
        let (encoding, bom) = detect_encoding_from_prefix(prefix);
        let decoded = decode_strict(&bytes[bom..], encoding).unwrap();
        assert!(decoded.contains("中文 visible"));
        assert!(!logging::redact_diagnostic_log_text(&decoded).contains("[USER_PATH]"));
        let redacted = logging::redact_diagnostic_log_text(&decoded);
        assert!(!redacted.contains("abc"));
        // 非法控制字符按二进制/不可解码拒绝。
        assert!(decode_strict(&[b'a', 0, b'b'], "utf-8").is_none());
        assert!(decode_strict(&[0x41, 0x00, 0x42], "utf-16le").is_none());
        let _ = fs::remove_dir_all(root);
    }
}
