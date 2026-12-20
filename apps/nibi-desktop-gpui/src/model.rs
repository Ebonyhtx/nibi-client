//! 原生壳的会话数据模型与 Markdown 渲染。
//!
//! 帧格式来自 `packages/shared/src/nibi-protocol-v4/`：会话快照整体替换，增量按
//! `row.appended` / `row.upserted` / `row.removed` / `row.delta` / `state.updated` 施加。

use std::cell::{Ref, RefCell};
use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub phase: String,
    pub pending_kind: Option<String>,
    pub pending_tool: Option<String>,
    pub has_background_work: bool,
    pub last_activity_at: u64,
}

impl SessionSummary {
    pub fn from_value(value: &Value) -> Option<Self> {
        let id = value.get("sessionId")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("未命名任务")
            .to_owned();
        let phase = value
            .get("phase")
            .or_else(|| value.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("idle")
            .to_owned();
        let pending = &value["pendingInteraction"];
        let pending_kind = pending["kind"].as_str().map(str::to_owned);
        let pending_tool = pending["toolName"].as_str().map(str::to_owned);
        let last_activity_at = value["lastActivityAt"]
            .as_u64()
            .or_else(|| value["updatedAt"].as_u64())
            .or_else(|| value["createdAt"].as_u64())
            .unwrap_or(0);
        Some(Self {
            id: id.to_owned(),
            title,
            phase,
            pending_kind,
            pending_tool,
            has_background_work: value["hasBackgroundWork"].as_bool().unwrap_or(false),
            last_activity_at,
        })
    }

    pub fn is_running(&self) -> bool {
        matches!(self.phase.as_str(), "running" | "prewarming")
    }

    /// 与 Node `nibiTaskIndexSyncer.isTerminalPhase` 对齐：终态以外都算活动任务，
    /// 自动归档扫描据此保护 `draft`/`prewarming`/`running` 会话。
    pub fn is_terminal_phase(&self) -> bool {
        matches!(
            self.phase.as_str(),
            "completedSuccess" | "completedInterrupted" | "error"
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionFilter {
    #[default]
    All,
    Running,
    Pending,
    Archived,
}

impl SessionFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Running, Self::Pending, Self::Archived];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Running => "运行中",
            Self::Pending => "待交互",
            Self::Archived => "归档",
        }
    }

    pub fn matches(self, session: &SessionSummary) -> bool {
        match self {
            Self::All => true,
            Self::Running => session.is_running(),
            Self::Pending => session.pending_kind.is_some(),
            Self::Archived => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackgroundWork {
    pub work_id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub stalled: bool,
    pub cancellable: bool,
    pub child_session_id: Option<String>,
}

impl BackgroundWork {
    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "running" => "运行中",
            "resultPending" => "等待结果投递",
            "failed" => "失败",
            "cancelled" => "已取消",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }

    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "bash" => "命令",
            "subagent" => "子代理",
            "workflow" => "工作流",
            other if !other.is_empty() => other,
            _ => "后台任务",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundOutputView {
    pub work_id: String,
    pub kind: String,
    pub status: Option<String>,
    pub output: String,
    pub truncated: bool,
    pub output_path: Option<String>,
    pub code: Option<String>,
}

impl BackgroundOutputView {
    pub fn status_label(&self) -> Option<String> {
        let status = self.status.as_deref()?;
        Some(
            match status {
                "running" => "运行中",
                "completed" => "已完成",
                "failed" => "失败",
                "cancelled" => "已取消",
                "timed_out" => "已超时",
                "spawn_error" => "启动失败",
                other => other,
            }
            .to_owned(),
        )
    }

    pub fn message(&self) -> Option<String> {
        match self.kind.as_str() {
            "unavailable" => Some("后台任务输出不可用（任务可能已结束或不存在）。".to_owned()),
            "unsupported" => Some("当前环境不支持读取后台任务输出。".to_owned()),
            "read_failed" => Some(match self.code.as_deref() {
                Some(code) if !code.is_empty() => format!("读取后台任务输出失败（{code}）。"),
                _ => "读取后台任务输出失败。".to_owned(),
            }),
            _ => None,
        }
    }
}

pub fn parse_background_bash_output(value: &Value) -> BackgroundOutputView {
    BackgroundOutputView {
        work_id: value["workId"].as_str().unwrap_or_default().to_owned(),
        kind: value["kind"]
            .as_str()
            .filter(|kind| !kind.is_empty())
            .unwrap_or("unavailable")
            .to_owned(),
        status: value["status"].as_str().map(str::to_owned),
        output: value["output"].as_str().unwrap_or_default().to_owned(),
        truncated: value["truncated"].as_bool().unwrap_or(false),
        output_path: value["outputPath"].as_str().map(str::to_owned),
        code: value["code"].as_str().map(str::to_owned),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditableQuery {
    pub row_id: u64,
    pub entity_id: String,
    pub text: String,
    pub attachments: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkTarget {
    pub row_id: u64,
    pub entity_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalSummary {
    pub objective: String,
    pub status_label: String,
    pub iteration: u64,
    pub time_used_seconds: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextBreakdownItem {
    pub source: String,
    pub chars: u64,
    pub percent: f64,
}

impl ContextBreakdownItem {
    pub fn source_label(&self) -> &str {
        match self.source.as_str() {
            "system_prompt" => "系统提示",
            "meta_user_context" => "用户上下文元信息",
            "skills" => "技能",
            "tool_prompt" => "工具提示",
            "system_tool_schemas" => "系统工具定义",
            "mcp_tool_schemas" => "MCP 工具定义",
            "messages" => "消息",
            other => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactEntry {
    pub row_id: u64,
    pub name: String,
    pub artifact_type: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub reference: String,
}

impl ArtifactEntry {
    pub fn type_label(&self) -> &str {
        match self.artifact_type.as_str() {
            "file" => "文件",
            "markdown" => "Markdown",
            "chart" => "图表",
            "table" => "表格",
            "metrics" => "指标",
            "board" => "看板",
            other if !other.is_empty() => other,
            _ => "产物",
        }
    }

    pub fn meta_label(&self) -> String {
        let mut parts = vec![self.type_label().to_owned()];
        if !self.mime_type.is_empty() {
            parts.push(self.mime_type.clone());
        }
        if self.size_bytes > 0 {
            parts.push(format_attachment_bytes(self.size_bytes));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentEntry {
    pub row_id: u64,
    pub entity_id: String,
    pub index: usize,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: u64,
    pub reference: String,
    pub source_kind: Option<String>,
}

impl AttachmentEntry {
    pub fn key(&self) -> (u64, usize) {
        (self.row_id, self.index)
    }

    pub fn normalized_mime(&self) -> String {
        self.mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    }

    pub fn supports_text_preview(&self) -> bool {
        self.normalized_mime() == "text/plain"
            && matches!(
                self.source_kind.as_deref(),
                Some("topic-history" | "clipboard-text")
            )
    }

    pub fn meta_label(&self) -> String {
        let mut parts = Vec::new();
        let mime = self.normalized_mime();
        parts.push(if mime.is_empty() {
            "未知类型".to_owned()
        } else {
            mime
        });
        if self.size_bytes > 0 {
            parts.push(format_attachment_bytes(self.size_bytes));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub content: String,
    pub status: String,
}

impl PlanItem {
    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "completed" => "已完成",
            "inProgress" => "进行中",
            "pending" => "待办",
            other if !other.is_empty() => other,
            _ => "待办",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnChangeEntry {
    pub row_id: u64,
    pub entity_id: String,
    pub files: u64,
    pub additions: u64,
    pub deletions: u64,
    pub reverted: bool,
    pub can_rewind: bool,
}

impl TurnChangeEntry {
    pub fn summary(&self) -> String {
        let base = format!(
            "{} 个文件 · +{} −{}",
            self.files, self.additions, self.deletions
        );
        if self.reverted {
            format!("{base} · 已回退")
        } else {
            base
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileChangeDetail {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    pub write_count: u32,
    pub tool_names: Vec<String>,
    pub patch_lines: Vec<String>,
}

impl FileChangeDetail {
    pub fn tools_label(&self) -> String {
        if self.tool_names.is_empty() {
            format!("写入 {} 次", self.write_count)
        } else {
            format!(
                "写入 {} 次 · {}",
                self.write_count,
                self.tool_names.join(" / ")
            )
        }
    }
}

pub fn parse_file_changes_report(value: &Value) -> Vec<FileChangeDetail> {
    value["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let path = item["path"].as_str()?.trim();
                    if path.is_empty() {
                        return None;
                    }
                    let tool_names = item["toolNames"]
                        .as_array()
                        .map(|names| {
                            names
                                .iter()
                                .filter_map(Value::as_str)
                                .filter(|name| !name.trim().is_empty())
                                .map(|name| name.trim().to_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    let patch_lines = item["patches"]
                        .as_array()
                        .map(|patches| {
                            patches
                                .iter()
                                .filter_map(|patch| patch["lines"].as_array())
                                .flat_map(|lines| lines.iter().filter_map(Value::as_str))
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(FileChangeDetail {
                        path: path.to_owned(),
                        additions: item["additions"].as_u64().unwrap_or(0),
                        deletions: item["deletions"].as_u64().unwrap_or(0),
                        write_count: item["writeCount"].as_u64().unwrap_or(0) as u32,
                        tool_names,
                        patch_lines,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindFileEntry {
    pub path: String,
    pub action: String,
    pub operation_count: u32,
    pub tool_names: Vec<String>,
    pub reason: Option<String>,
    pub message: Option<String>,
}

impl RewindFileEntry {
    pub fn action_label(&self) -> &str {
        match self.action.as_str() {
            "restore" => "恢复内容",
            "delete" => "删除文件",
            other if !other.is_empty() => other,
            _ => "回退",
        }
    }

    pub fn reason_label(&self) -> Option<&str> {
        let reason = self.reason.as_deref()?;
        Some(match reason {
            "checkpoint_missing" => "缺少检查点",
            "checkpoint_unreadable" => "检查点不可读",
            "external_modified" => "文件已被外部修改",
            "file_read_failed" => "读取文件失败",
            "unsupported_checkpoint" => "不支持的回退检查点",
            "bash_ignored" => "Shell 写入，未跟踪检查点",
            other => other,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewindPreviewView {
    pub can_apply: bool,
    pub safe_files: Vec<RewindFileEntry>,
    pub unsafe_files: Vec<RewindFileEntry>,
    pub ignored_files: Vec<RewindFileEntry>,
}

fn parse_rewind_entries(value: &Value) -> Vec<RewindFileEntry> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let path = item["path"].as_str()?.trim();
                    if path.is_empty() {
                        return None;
                    }
                    Some(RewindFileEntry {
                        path: path.to_owned(),
                        action: item["action"].as_str().unwrap_or_default().to_owned(),
                        operation_count: item["operationCount"].as_u64().unwrap_or(0) as u32,
                        tool_names: item["toolNames"]
                            .as_array()
                            .map(|names| {
                                names
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        reason: item["reason"].as_str().map(str::to_owned),
                        message: item["message"].as_str().map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_rewind_preview(value: &Value) -> RewindPreviewView {
    RewindPreviewView {
        can_apply: value["canApply"].as_bool().unwrap_or(false),
        safe_files: parse_rewind_entries(&value["safeFiles"]),
        unsafe_files: parse_rewind_entries(&value["unsafeFiles"]),
        ignored_files: parse_rewind_entries(&value["ignoredFiles"]),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEditLock {
    pub editor_id: String,
    pub client_id: String,
    pub input_origin: Option<String>,
}

impl QueueEditLock {
    pub fn origin_label(&self) -> &'static str {
        match self.input_origin.as_deref() {
            Some("mobile") => "移动端",
            Some("desktop") => "桌面端",
            _ => "其他端",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedContextImport {
    pub context_id: String,
    pub title: String,
    pub share_url: String,
    pub status: String,
}

impl SharedContextImport {
    pub fn is_pending(&self) -> bool {
        self.status == "pending"
    }

    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "pending" => "待附加",
            "reserved" => "已预留",
            "attached" => "已附加",
            "discarded" => "已忽略",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }
}

pub fn parse_shared_context_import(value: &Value) -> Option<SharedContextImport> {
    let object = value.as_object()?;
    let context_id = object.get("contextId")?.as_str()?.trim();
    if context_id.is_empty() {
        return None;
    }
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let share_url = object
        .get("shareUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(SharedContextImport {
        context_id: context_id.to_owned(),
        title: if title.is_empty() {
            "共享会话".to_owned()
        } else {
            title
        },
        share_url,
        status,
    })
}

pub const EMPTY_CONVERSATION_MARKDOWN: &str = "这个会话还没有消息。在下方输入第一条任务开始对话。";

/// 跨会话来源（U30）：新数据写 `source.kind=session`；`originMeta.senderSessionId` 是
/// mailbox/后台回复持久化的同一事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSessionSource {
    pub session_id: String,
    pub title: Option<String>,
}

pub fn read_row_session_source(row: &Value) -> Option<RowSessionSource> {
    if row["source"]["kind"].as_str() == Some("session") {
        let session_id = row["source"]["sessionId"].as_str()?.trim();
        if !session_id.is_empty() {
            let title = row["source"]["title"]
                .as_str()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_owned);
            return Some(RowSessionSource {
                session_id: session_id.to_owned(),
                title,
            });
        }
    }
    let sender = row["originMeta"]["senderSessionId"].as_str()?.trim();
    if sender.is_empty() {
        return None;
    }
    let title = row["originMeta"]["senderLabel"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned);
    Some(RowSessionSource {
        session_id: sender.to_owned(),
        title,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSourceHint {
    pub name: String,
    pub navigable: bool,
}

pub const UNKNOWN_SESSION_SOURCE_LABEL: &str = "另一个会话";

/// 来源会话 → 提示模型：标题按「当前会话列表 → 旧快照 → 兜底」回落；只有当前列表里仍存在
/// 来源会话时才可点击，避免猜路径/跳错会话。
pub fn resolve_session_source_hint(
    source: &RowSessionSource,
    sessions: &[SessionSummary],
) -> SessionSourceHint {
    let known = sessions
        .iter()
        .find(|session| session.id == source.session_id);
    let name = known
        .map(|session| session.title.trim())
        .filter(|title| !title.is_empty())
        .or_else(|| {
            source
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
        .unwrap_or(UNKNOWN_SESSION_SOURCE_LABEL)
        .to_owned();
    SessionSourceHint {
        name,
        navigable: known.is_some(),
    }
}

pub fn session_link_target(session_id: &str) -> String {
    format!("nibi-session://{}", encode_uri_component(session_id))
}

pub fn parse_session_link_target(url: &str) -> Option<String> {
    let encoded = url.strip_prefix("nibi-session://")?;
    let decoded = decode_uri_component(encoded);
    (!decoded.trim().is_empty()).then_some(decoded)
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn decode_uri_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                (bytes[index + 1] as char).to_digit(16),
                (bytes[index + 2] as char).to_digit(16),
            )
        {
            out.push((high * 16 + low) as u8);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape_markdown_link_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\r', '\n'], " ")
}

/// 会话 Markdown 的行级缓存（W0-09）。
///
/// 流式 token 通常只改最后一行：只重渲染受影响行并只拼接该行之后的后缀，避免每帧
/// 遍历全部行做 `serde_json::Value` 取值与格式化。
#[derive(Debug, Default)]
struct MarkdownCache {
    segments: BTreeMap<u64, String>,
    ends: BTreeMap<u64, usize>,
    full: String,
    valid: bool,
    dirty_from: Option<u64>,
    row_render_count: usize,
    /// 来源会话解析只依赖会话 id 与标题；仅这两者变化时全量重渲染。
    source_signature: Vec<(String, String)>,
}

impl MarkdownCache {
    fn invalidate_all(&mut self) {
        self.segments.clear();
        self.ends.clear();
        self.full.clear();
        self.valid = false;
        self.dirty_from = None;
    }

    fn invalidate_row(&mut self, row_id: u64) {
        self.segments.remove(&row_id);
        self.ends.remove(&row_id);
        self.mark_dirty_from(row_id);
    }

    fn invalidate_from(&mut self, from_row_id: u64) {
        self.segments.retain(|row_id, _| *row_id < from_row_id);
        self.ends.retain(|row_id, _| *row_id < from_row_id);
        self.mark_dirty_from(from_row_id);
    }

    fn mark_dirty_from(&mut self, row_id: u64) {
        self.dirty_from = Some(
            self.dirty_from
                .map_or(row_id, |current| current.min(row_id)),
        );
    }

    fn ensure(&mut self, rows: &BTreeMap<u64, Value>, sessions: &[SessionSummary]) {
        let mut signature: Vec<(String, String)> = sessions
            .iter()
            .map(|session| (session.id.clone(), session.title.clone()))
            .collect();
        signature.sort();
        if self.source_signature != signature {
            self.source_signature = signature;
            self.invalidate_all();
        }
        if !self.valid {
            self.segments.clear();
            self.ends.clear();
            self.full.clear();
            for (row_id, row) in rows {
                let segment = render_row_markdown(row, sessions);
                self.row_render_count += 1;
                self.full.push_str(&segment);
                self.ends.insert(*row_id, self.full.len());
                self.segments.insert(*row_id, segment);
            }
            self.valid = true;
            self.dirty_from = None;
            return;
        }
        let Some(from_row_id) = self.dirty_from.take() else {
            return;
        };
        let prefix_end = rows
            .range(..from_row_id)
            .next_back()
            .and_then(|(row_id, _)| self.ends.get(row_id).copied())
            .unwrap_or(0);
        self.full.truncate(prefix_end);
        self.ends.retain(|row_id, _| *row_id < from_row_id);
        let segments = &mut self.segments;
        let ends = &mut self.ends;
        let full = &mut self.full;
        let row_render_count = &mut self.row_render_count;
        for (row_id, row) in rows.range(from_row_id..) {
            if let std::collections::btree_map::Entry::Vacant(entry) = segments.entry(*row_id) {
                entry.insert(render_row_markdown(row, sessions));
                *row_render_count += 1;
            }
            if let Some(segment) = segments.get(row_id) {
                full.push_str(segment);
            }
            ends.insert(*row_id, full.len());
        }
        // 清理已不存在的行缓存，防止删除后复用旧片段。
        segments.retain(|row_id, _| rows.contains_key(row_id));
        ends.retain(|row_id, _| rows.contains_key(row_id));
    }

    fn display(&self) -> &str {
        if self.full.trim().is_empty() {
            EMPTY_CONVERSATION_MARKDOWN
        } else {
            self.full.trim_end()
        }
    }
}

#[derive(Debug, Default)]
pub struct ConversationState {
    pub session_id: Option<String>,
    pub seq: u64,
    pub revision: u64,
    pub log_epoch: Option<String>,
    pub phase: String,
    pub title: String,
    pub control: Value,
    pub config: Value,
    pub availability: Value,
    pub usage: Value,
    pub input_routing: Value,
    pub queue: Value,
    pub goal: Value,
    pub plan: Value,
    pub pending_interactions: Vec<Value>,
    pub background_works: Vec<Value>,
    pub workspace_hook_admission: Value,
    pub workflow_runs: Value,
    pub shared_context_import: Option<SharedContextImport>,
    pub first_row_id: Option<u64>,
    pub rows: BTreeMap<u64, Value>,
    markdown_cache: RefCell<MarkdownCache>,
}

impl ConversationState {
    pub fn reset_for(&mut self, session_id: &str) {
        *self = Self {
            session_id: Some(session_id.to_owned()),
            ..Self::default()
        };
    }

    pub fn apply_snapshot(&mut self, snapshot: &Value) {
        if let Some(session_id) = snapshot["sessionId"].as_str() {
            self.session_id = Some(session_id.to_owned());
        }
        self.seq = snapshot["seq"].as_u64().unwrap_or(self.seq);
        self.revision = snapshot["revision"].as_u64().unwrap_or(self.revision);
        self.log_epoch = snapshot["logEpoch"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.log_epoch.clone());
        self.phase = snapshot["control"]["phase"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if let Some(title) = snapshot["meta"]["title"].as_str() {
            self.title = title.to_owned();
        }
        self.control = snapshot["control"].clone();
        self.config = snapshot["config"].clone();
        self.availability = snapshot["availability"].clone();
        self.usage = snapshot["usage"].clone();
        self.input_routing = snapshot["inputRouting"].clone();
        self.queue = snapshot["queue"].clone();
        self.goal = snapshot["goal"].clone();
        self.plan = snapshot["plan"].clone();
        self.pending_interactions = snapshot["pendingInteractions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        self.background_works = snapshot["backgroundWorks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        self.workspace_hook_admission = snapshot["workspaceHookAdmission"].clone();
        self.workflow_runs = snapshot["workflowRuns"].clone();
        self.shared_context_import = snapshot
            .get("sharedContextImport")
            .and_then(parse_shared_context_import);
        self.first_row_id = snapshot["rows"]["firstRowId"].as_u64();
        self.rows.clear();
        self.markdown_cache.borrow_mut().invalidate_all();
        if let Some(window) = snapshot["rows"]["window"].as_array() {
            for row in window {
                if let Some(row_id) = row["rowId"].as_u64() {
                    self.rows.insert(row_id, row.clone());
                }
            }
        }
    }

    pub fn prepend_rows(&mut self, result: &Value) -> bool {
        let Some(items) = result["rows"].as_array() else {
            return false;
        };
        let mut changed = false;
        for row in items {
            let Some(row_id) = row["rowId"].as_u64() else {
                continue;
            };
            if self.rows.contains_key(&row_id) {
                continue;
            }
            self.rows.insert(row_id, row.clone());
            self.markdown_cache.borrow_mut().invalidate_row(row_id);
            changed = true;
        }
        changed
    }

    pub fn has_older_rows(&self) -> bool {
        let Some(first) = self.first_row_id else {
            return false;
        };
        self.rows
            .keys()
            .next()
            .is_some_and(|oldest_loaded| *oldest_loaded > first)
    }

    pub fn apply_deltas(&mut self, deltas: &Value) -> bool {
        let Some(items) = deltas.as_array() else {
            return false;
        };
        let mut changed = false;
        for delta in items {
            match delta["op"].as_str().unwrap_or_default() {
                "row.appended" | "row.upserted" => {
                    if let Some(row) = delta.get("row")
                        && let Some(row_id) = row["rowId"].as_u64()
                    {
                        self.rows.insert(row_id, row.clone());
                        self.markdown_cache.borrow_mut().invalidate_row(row_id);
                        changed = true;
                    }
                }
                "row.removed" => {
                    if let Some(from_row_id) = delta["fromRowId"].as_u64() {
                        self.rows.retain(|row_id, _| *row_id < from_row_id);
                        self.markdown_cache
                            .borrow_mut()
                            .invalidate_from(from_row_id);
                        changed = true;
                    }
                }
                "row.delta" => {
                    if let (Some(row_id), Some(path), Some(append)) = (
                        delta["rowId"].as_u64(),
                        delta["path"].as_str(),
                        delta["append"].as_str(),
                    ) && let Some(row) = self.rows.get_mut(&row_id)
                    {
                        let appended = append_row_text(row, path, append);
                        if appended {
                            self.markdown_cache.borrow_mut().invalidate_row(row_id);
                        }
                        changed |= appended;
                    }
                }
                "workflowRun.updated" | "workflowRun.removed" => {
                    changed |= self.apply_workflow_run_delta(delta);
                }
                "state.updated" => {
                    let patch = &delta["patch"];
                    if let Some(revision) = patch["revision"].as_u64() {
                        self.revision = revision;
                        changed = true;
                    }
                    if let Some(phase) = patch["control"]["phase"].as_str() {
                        self.phase = phase.to_owned();
                        changed = true;
                    }
                    if let Some(control) = patch.get("control") {
                        self.control = control.clone();
                        changed = true;
                    }
                    if let Some(config) = patch.get("config") {
                        self.config = config.clone();
                        changed = true;
                    }
                    if let Some(availability) = patch.get("availability") {
                        self.availability = availability.clone();
                        changed = true;
                    }
                    if let Some(usage) = patch.get("usage") {
                        self.usage = usage.clone();
                        changed = true;
                    }
                    if let Some(routing) = patch.get("inputRouting") {
                        self.input_routing = routing.clone();
                        changed = true;
                    }
                    if let Some(queue) = patch.get("queue") {
                        self.queue = queue.clone();
                        changed = true;
                    }
                    if let Some(goal) = patch.get("goal") {
                        self.goal = goal.clone();
                        changed = true;
                    }
                    if let Some(plan) = patch.get("plan") {
                        self.plan = plan.clone();
                        changed = true;
                    }
                    if let Some(pending) = patch.get("pendingInteractions") {
                        self.pending_interactions = pending.as_array().cloned().unwrap_or_default();
                        changed = true;
                    }
                    if let Some(works) = patch.get("backgroundWorks") {
                        self.background_works = works.as_array().cloned().unwrap_or_default();
                        changed = true;
                    }
                    if let Some(admission) = patch.get("workspaceHookAdmission") {
                        self.workspace_hook_admission = admission.clone();
                        changed = true;
                    }
                    if let Some(runs) = patch.get("workflowRuns") {
                        self.workflow_runs = runs.clone();
                        changed = true;
                    }
                    if let Some(shared) = patch.get("sharedContextImport") {
                        self.shared_context_import = parse_shared_context_import(shared);
                        changed = true;
                    }
                    if let Some(title) = patch["meta"]["title"].as_str()
                        && self.title != title
                    {
                        self.title = title.to_owned();
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        changed
    }

    /// 应用 `workflowRun.updated` / `workflowRun.removed` 增量（契约见
    /// `packages/shared/src/nibi-protocol-v4/workflow-runs-delta.ts`）：
    /// 容器 `revision` 取 max；未知 run 仅在 header 完整时出生；施加序 header → 删除 → upsert；
    /// 客户端绝不自行施加上界。Rust 内核当前整键发 `state.updated`，这里为协议双端对齐与
    /// 未来切增量保留同口径消费。
    fn apply_workflow_run_delta(&mut self, delta: &Value) -> bool {
        let Some(run_id) = delta["runId"].as_str().filter(|id| !id.is_empty()) else {
            return false;
        };
        if !self.workflow_runs.is_object() {
            self.workflow_runs = serde_json::json!({"revision": 0, "runs": []});
        }
        let previous_revision = self.workflow_runs["revision"].as_u64().unwrap_or(0);
        let revision = delta["revision"].as_u64().unwrap_or(previous_revision);
        let mut changed = revision != previous_revision;
        if let Some(object) = self.workflow_runs.as_object_mut() {
            object.insert(
                "revision".into(),
                serde_json::json!(revision.max(previous_revision)),
            );
            if !object.get("runs").is_some_and(Value::is_array) {
                object.insert("runs".into(), serde_json::json!([]));
            }
        }
        let runs = self.workflow_runs["runs"]
            .as_array_mut()
            .expect("runs array initialized above");
        match delta["op"].as_str().unwrap_or_default() {
            "workflowRun.removed" => {
                let before = runs.len();
                runs.retain(|run| run["runId"].as_str() != Some(run_id));
                changed |= runs.len() != before;
            }
            "workflowRun.updated" => {
                let patch = delta["run"].as_object();
                let existing_index = runs
                    .iter()
                    .position(|run| run["runId"].as_str() == Some(run_id));
                let Some(index) = existing_index else {
                    let complete = patch.is_some_and(|patch| {
                        ["runId", "status", "usage", "lastEventSequence"]
                            .iter()
                            .all(|key| patch.get(*key).is_some_and(|value| !value.is_null()))
                    });
                    if !complete {
                        return changed;
                    }
                    let mut born = patch.cloned().unwrap_or_default();
                    born.insert("runId".into(), serde_json::json!(run_id));
                    let actors = delta["actors"].as_array().cloned().unwrap_or_default();
                    let nodes = delta["nodes"].as_array().cloned().unwrap_or_default();
                    born.insert("actors".into(), Value::Array(actors));
                    born.insert("nodes".into(), Value::Array(nodes));
                    runs.push(Value::Object(born));
                    return true;
                };
                let Some(run) = runs.get_mut(index).and_then(Value::as_object_mut) else {
                    return changed;
                };
                if let Some(patch) = patch {
                    for (key, value) in patch {
                        run.insert(key.clone(), value.clone());
                    }
                }
                if let Some(cleared) = delta["cleared"].as_array() {
                    for key in cleared.iter().filter_map(Value::as_str) {
                        run.remove(key);
                    }
                }
                let actors = run
                    .get("actors")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let actors = remove_workflow_run_entries(actors, delta["removedActors"].as_array());
                let actors = match delta["actors"].as_array() {
                    Some(incoming) if !incoming.is_empty() => {
                        upsert_workflow_run_entries(actors, incoming)
                    }
                    _ => actors,
                };
                let nodes = run
                    .get("nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let nodes = remove_workflow_run_entries(nodes, delta["removedNodes"].as_array());
                let nodes = match delta["nodes"].as_array() {
                    Some(incoming) if !incoming.is_empty() => {
                        upsert_workflow_run_entries(nodes, incoming)
                    }
                    _ => nodes,
                };
                run.insert("actors".into(), Value::Array(actors));
                run.insert("nodes".into(), Value::Array(nodes));
                changed = true;
            }
            _ => {}
        }
        changed
    }

    pub fn pending_shared_context_id(&self) -> Option<&str> {
        self.shared_context_import
            .as_ref()
            .filter(|state| state.is_pending())
            .map(|state| state.context_id.as_str())
    }

    pub fn can_stop(&self) -> bool {
        self.control["canStop"].as_bool().unwrap_or(false)
    }

    /// 快照 `control.activeWorks` 中首个前台执行的 `foregroundExecutionId`，
    /// 传给 `stop` 防止迟到停止误杀后续无关执行。
    pub fn foreground_execution_id(&self) -> Option<String> {
        self.control["activeWorks"]
            .as_array()?
            .iter()
            .find_map(|work| {
                work["foregroundExecutionId"]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
    }

    /// 本次提交的权限模式与计划开关（与 Node `createComposerSubmissionConfig` 对齐：
    /// 旧 `plan` 模式折叠为 `mode=build, planEnabled=true`）。
    pub fn submission_mode_and_plan(&self) -> (String, bool) {
        let raw = self.config["mode"].as_str().unwrap_or("build");
        let plan = self.config["planEnabled"]
            .as_bool()
            .unwrap_or(raw == "plan");
        if raw == "plan" {
            ("build".to_owned(), true)
        } else {
            (raw.to_owned(), plan)
        }
    }

    pub fn provider(&self) -> &str {
        self.config["provider"].as_str().unwrap_or_default()
    }

    pub fn model(&self) -> &str {
        self.config["model"].as_str().unwrap_or_default()
    }

    pub fn thought(&self) -> &str {
        self.config["thought"].as_str().unwrap_or_default()
    }

    pub fn model_selection(&self) -> Option<(String, String, String)> {
        let provider = self.provider().trim();
        let model = self.model().trim();
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        let thought = self.thought().trim();
        Some((
            provider.to_owned(),
            model.to_owned(),
            if thought.is_empty() {
                "medium".to_owned()
            } else {
                thought.to_owned()
            },
        ))
    }

    pub fn thought_levels(&self) -> Vec<String> {
        self.config["thoughtLevels"]
            .as_array()
            .map(|levels| {
                levels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn collaboration_mode(&self) -> String {
        let mode = self.config["mode"].as_str().unwrap_or("build");
        if mode == "build" && self.config["planEnabled"].as_bool() == Some(true) {
            "plan".to_owned()
        } else {
            mode.to_owned()
        }
    }

    pub fn followup_mode(&self) -> &str {
        self.config["followupMode"].as_str().unwrap_or("queue")
    }

    pub fn model_label(&self) -> String {
        let provider = self.provider().trim();
        let model = self.model().trim();
        if provider.is_empty() || model.is_empty() {
            "未选择模型".to_owned()
        } else {
            format!("{provider}/{model}")
        }
    }

    fn availability_allowed(&self, key: &str) -> bool {
        self.availability[key]["allowed"].as_bool().unwrap_or(true)
    }

    pub fn can_compact(&self) -> bool {
        self.availability_allowed("compact")
    }

    pub fn can_switch_model_config(&self) -> bool {
        self.availability_allowed("switchModelConfig")
    }

    pub fn can_pause_goal(&self) -> bool {
        self.availability_allowed("pauseGoal")
    }

    pub fn can_resume_goal(&self) -> bool {
        self.availability_allowed("resumeGoal")
    }

    pub fn can_set_followup_mode(&self) -> bool {
        self.availability_allowed("setFollowupMode")
    }

    pub fn goal_status(&self) -> Option<&str> {
        if self.goal.is_null() {
            None
        } else {
            self.goal["status"].as_str()
        }
    }

    pub fn queued_items(&self) -> Vec<(String, String)> {
        self.queue["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let id = item["queueItemId"].as_str()?.to_owned();
                        let state = item["dispatch"]["state"].as_str().unwrap_or("queued");
                        if !matches!(state, "queued" | "reserved" | "promoting") {
                            return None;
                        }
                        let text = item["text"].as_str().unwrap_or_default().trim();
                        let label = if text.is_empty() {
                            item["kind"].as_str().unwrap_or("输入").to_owned()
                        } else {
                            let preview: String = text.chars().take(80).collect();
                            if preview.chars().count() < text.chars().count() {
                                format!("{preview}…")
                            } else {
                                preview
                            }
                        };
                        Some((id, label))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn workflow_run_live(&self, run_id: &str) -> Option<&Value> {
        self.workflow_runs["runs"]
            .as_array()?
            .iter()
            .find(|run| run["runId"].as_str() == Some(run_id))
    }

    pub fn workflow_run_resumable(&self, run_id: &str) -> bool {
        self.workflow_run_live(run_id)
            .and_then(|run| run["resumable"].as_bool())
            .unwrap_or(false)
    }

    pub fn queue_item_edit_lock(&self, queue_item_id: &str) -> Option<QueueEditLock> {
        let item = self.queue["items"]
            .as_array()?
            .iter()
            .find(|item| item["queueItemId"].as_str() == Some(queue_item_id))?;
        let lock = item.get("editLock")?;
        let editor_id = lock["editorId"].as_str()?.trim();
        if editor_id.is_empty() {
            return None;
        }
        Some(QueueEditLock {
            editor_id: editor_id.to_owned(),
            client_id: lock["clientId"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned(),
            input_origin: lock["inputOrigin"]
                .as_str()
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned),
        })
    }

    pub fn queue_item_text(&self, queue_item_id: &str) -> Option<String> {
        self.queue["items"]
            .as_array()?
            .iter()
            .find(|item| item["queueItemId"].as_str() == Some(queue_item_id))
            .and_then(|item| item["text"].as_str())
            .map(str::to_owned)
    }

    pub fn auto_drain_enabled(&self) -> bool {
        self.queue["autoDrain"].as_bool().unwrap_or(true)
    }

    pub fn input_routing_mode(&self) -> &str {
        self.input_routing["mode"].as_str().unwrap_or("startNow")
    }

    pub fn queue_item_ids(&self) -> Vec<String> {
        self.queue["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["queueItemId"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn background_works(&self) -> Vec<BackgroundWork> {
        self.background_works
            .iter()
            .filter_map(|work| {
                let work_id = work["workId"].as_str()?.trim();
                if work_id.is_empty() {
                    return None;
                }
                let status = work["status"].as_str().unwrap_or_default().to_owned();
                Some(BackgroundWork {
                    work_id: work_id.to_owned(),
                    kind: work["kind"].as_str().unwrap_or_default().to_owned(),
                    title: work["title"].as_str().unwrap_or_default().trim().to_owned(),
                    cancellable: work["cancellable"].as_bool().unwrap_or(status == "running")
                        && status == "running",
                    stalled: work["stalled"].as_bool().unwrap_or(false),
                    status,
                    child_session_id: work["childSessionId"]
                        .as_str()
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned),
                })
            })
            .collect()
    }

    pub fn latest_user_query(&self) -> Option<EditableQuery> {
        self.rows.values().rev().find_map(|row| {
            if row["kind"].as_str() != Some("userInput")
                || row["origin"].as_str() != Some("realUser")
            {
                return None;
            }
            let row_id = row["rowId"].as_u64()?;
            let entity_id = row["entityId"].as_str()?.trim();
            if entity_id.is_empty() {
                return None;
            }
            Some(EditableQuery {
                row_id,
                entity_id: entity_id.to_owned(),
                text: row["text"].as_str().unwrap_or_default().to_owned(),
                attachments: row["attachments"].as_array().cloned().unwrap_or_default(),
            })
        })
    }

    pub fn latest_assistant_target(&self) -> Option<ForkTarget> {
        self.rows.values().rev().find_map(|row| {
            if row["kind"].as_str() != Some("assistantText") {
                return None;
            }
            let row_id = row["rowId"].as_u64()?;
            let entity_id = row["entityId"].as_str()?.trim();
            if entity_id.is_empty() {
                return None;
            }
            let response_id = row["assistantResponseId"].as_str()?.trim();
            if response_id.is_empty() {
                return None;
            }
            Some(ForkTarget {
                row_id,
                entity_id: entity_id.to_owned(),
            })
        })
    }

    pub fn latest_assistant_text(&self) -> Option<String> {
        self.rows.values().rev().find_map(|row| {
            if row["kind"].as_str() != Some("assistantText") {
                return None;
            }
            let text = row["text"].as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
    }

    pub fn latest_assistant_feedback_target(&self) -> Option<(ForkTarget, Option<String>)> {
        self.rows.values().rev().find_map(|row| {
            if row["kind"].as_str() != Some("assistantText") {
                return None;
            }
            let row_id = row["rowId"].as_u64()?;
            let entity_id = row["entityId"].as_str()?.trim();
            if entity_id.is_empty() {
                return None;
            }
            let feedback = row["feedback"]
                .as_str()
                .filter(|feedback| matches!(*feedback, "like" | "dislike"))
                .map(str::to_owned);
            Some((
                ForkTarget {
                    row_id,
                    entity_id: entity_id.to_owned(),
                },
                feedback,
            ))
        })
    }

    pub fn last_error(&self) -> Option<(String, String)> {
        let error = &self.control["lastError"];
        if error.is_null() {
            return None;
        }
        let message = error["message"].as_str()?.trim();
        if message.is_empty() {
            return None;
        }
        let code = error["code"].as_str().unwrap_or_default().to_owned();
        Some((message.to_owned(), code))
    }

    pub fn api_retry_label(&self) -> Option<String> {
        let retry = &self.control["apiRetry"];
        if retry.is_null() {
            return None;
        }
        let attempt = retry["attempt"].as_u64()?;
        let max_attempts = retry["maxAttempts"].as_u64()?;
        Some(format!("模型接口重试中 · 第 {attempt}/{max_attempts} 次"))
    }

    pub fn phase_label(&self) -> &'static str {
        match self.phase.as_str() {
            "running" | "prewarming" => "运行中",
            "draft" => "草稿",
            "completedSuccess" => "已完成",
            "completedInterrupted" => "已中断",
            "error" => "出错",
            _ => "空闲",
        }
    }

    pub fn context_usage_label(&self) -> Option<String> {
        let context = &self.usage["contextWindow"];
        if context.is_null() {
            return None;
        }
        let used = context["usedTokens"].as_u64()?;
        let max = context["maxTokens"].as_u64()?;
        if max == 0 {
            return None;
        }
        let percent = (used as f64 / max as f64 * 100.0).clamp(0.0, 100.0);
        let percent_text = if percent.fract() < 0.05 {
            format!("{percent:.0}%")
        } else {
            format!("{percent:.1}%")
        };
        Some(format!(
            "上下文 {percent_text} · {}/{}",
            compact_tokens(used),
            compact_tokens(max)
        ))
    }

    pub fn context_breakdown(&self) -> Vec<ContextBreakdownItem> {
        let items = self.usage["contextWindow"]["breakdown"]
            .as_array()
            .map(|items| items.as_slice())
            .unwrap_or_default();
        let mut entries: Vec<(String, u64)> = items
            .iter()
            .filter_map(|item| {
                let source = item["source"].as_str()?.trim();
                let chars = item["chars"].as_u64()?;
                if source.is_empty() || chars == 0 {
                    return None;
                }
                Some((source.to_owned(), chars))
            })
            .collect();
        let total: u64 = entries.iter().map(|(_, chars)| *chars).sum();
        if total == 0 {
            return Vec::new();
        }
        entries.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        entries
            .into_iter()
            .map(|(source, chars)| ContextBreakdownItem {
                source,
                chars,
                percent: chars as f64 / total as f64,
            })
            .collect()
    }

    pub fn context_cache_hit_rate(&self) -> Option<f64> {
        self.usage["contextWindow"]["cache"]["hitRate"]
            .as_f64()
            .filter(|rate| rate.is_finite() && *rate >= 0.0)
    }

    pub fn artifacts(&self) -> Vec<ArtifactEntry> {
        let mut entries: Vec<ArtifactEntry> = self
            .rows
            .values()
            .filter(|row| row["kind"].as_str() == Some("artifact"))
            .filter_map(|row| {
                let name = row["displayName"].as_str()?.trim();
                if name.is_empty() {
                    return None;
                }
                Some(ArtifactEntry {
                    row_id: row["rowId"].as_u64().unwrap_or(0),
                    name: name.to_owned(),
                    artifact_type: row["artifactType"].as_str().unwrap_or_default().to_owned(),
                    mime_type: row["mimeType"].as_str().unwrap_or_default().to_owned(),
                    size_bytes: row["sizeBytes"].as_u64().unwrap_or(0),
                    reference: row["ref"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.row_id));
        entries
    }

    pub fn user_attachments(&self) -> Vec<AttachmentEntry> {
        let mut entries = Vec::new();
        for row in self.rows.values() {
            if row["kind"].as_str() != Some("userInput") {
                continue;
            }
            let Some(row_id) = row["rowId"].as_u64() else {
                continue;
            };
            let entity_id = row["entityId"].as_str().unwrap_or_default().trim();
            if entity_id.is_empty() {
                continue;
            }
            let Some(attachments) = row["attachments"].as_array() else {
                continue;
            };
            for (index, attachment) in attachments.iter().enumerate() {
                let raw_ref = attachment["ref"].as_str().unwrap_or_default().trim();
                let preview_ref = attachment["previewRef"].as_str().unwrap_or_default().trim();
                let reference = if preview_ref.is_empty() {
                    raw_ref
                } else {
                    preview_ref
                };
                if reference.is_empty() {
                    continue;
                }
                let file_name = attachment["fileName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("附件 {}", index + 1));
                entries.push(AttachmentEntry {
                    row_id,
                    entity_id: entity_id.to_owned(),
                    index,
                    file_name,
                    mime: attachment["mime"].as_str().unwrap_or_default().to_owned(),
                    size_bytes: attachment["bytes"].as_u64().unwrap_or(0),
                    reference: reference.to_owned(),
                    source_kind: attachment["sourceKind"]
                        .as_str()
                        .map(str::trim)
                        .filter(|kind| !kind.is_empty())
                        .map(str::to_owned),
                });
            }
        }
        entries.sort_by(|left, right| {
            right
                .row_id
                .cmp(&left.row_id)
                .then_with(|| left.index.cmp(&right.index))
        });
        entries
    }

    pub fn turn_change_entries(&self) -> Vec<TurnChangeEntry> {
        let mut entries: Vec<TurnChangeEntry> = self
            .rows
            .values()
            .filter(|row| row["kind"].as_str() == Some("turnHeader"))
            .filter_map(|row| {
                let changes = &row["fileChanges"];
                let files = changes["files"].as_u64()?;
                if files == 0 {
                    return None;
                }
                let entity_id = row["entityId"].as_str()?.trim();
                if entity_id.is_empty() {
                    return None;
                }
                Some(TurnChangeEntry {
                    row_id: row["rowId"].as_u64()?,
                    entity_id: entity_id.to_owned(),
                    files,
                    additions: changes["additions"].as_u64().unwrap_or(0),
                    deletions: changes["deletions"].as_u64().unwrap_or(0),
                    reverted: changes["state"].as_str() == Some("reverted"),
                    can_rewind: row["actions"]["canRewindFiles"].as_bool() == Some(true),
                })
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.row_id));
        entries
    }

    pub fn goal_summary(&self) -> Option<GoalSummary> {
        if self.goal.is_null() {
            return None;
        }
        let objective = self.goal["objective"].as_str()?.trim();
        if objective.is_empty() {
            return None;
        }
        Some(GoalSummary {
            objective: objective.to_owned(),
            status_label: goal_status_label(self.goal["status"].as_str().unwrap_or_default())
                .to_owned(),
            iteration: self.goal["iteration"].as_u64().unwrap_or(0),
            time_used_seconds: self.goal["timeUsedSeconds"].as_u64().unwrap_or(0),
        })
    }

    pub fn goal_label(&self) -> Option<String> {
        let goal = self.goal_summary()?;
        let objective: String = goal.objective.chars().take(18).collect();
        let suffix = if objective.chars().count() < goal.objective.chars().count() {
            "…"
        } else {
            ""
        };
        if goal.iteration > 0 {
            Some(format!(
                "目标 · {} · 第 {} 轮 · {objective}{suffix}",
                goal.status_label, goal.iteration
            ))
        } else {
            Some(format!(
                "目标 · {} · {objective}{suffix}",
                goal.status_label
            ))
        }
    }

    pub fn plan_progress_label(&self) -> Option<String> {
        let items = self.plan["items"].as_array()?;
        if items.is_empty() {
            return None;
        }
        let completed = items
            .iter()
            .filter(|item| item["status"].as_str() == Some("completed"))
            .count();
        Some(format!("计划 {completed}/{}", items.len()))
    }

    pub fn plan_items(&self) -> Vec<PlanItem> {
        self.plan["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let content = item["content"].as_str()?.trim();
                        if content.is_empty() {
                            return None;
                        }
                        Some(PlanItem {
                            content: content.to_owned(),
                            status: item["status"].as_str().unwrap_or("pending").to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl ConversationState {
    /// 返回缓存的 Markdown 显示文本（借用缓存，避免每帧克隆整段长会话）。
    #[cfg(test)]
    pub fn markdown_text(&self) -> Ref<'_, str> {
        self.markdown_text_with_sessions(&[])
    }

    pub fn markdown_text_with_sessions(&self, sessions: &[SessionSummary]) -> Ref<'_, str> {
        self.markdown_cache
            .borrow_mut()
            .ensure(&self.rows, sessions);
        Ref::map(self.markdown_cache.borrow(), |cache| cache.display())
    }

    #[cfg(test)]
    pub fn markdown(&self) -> String {
        self.markdown_text().to_owned()
    }

    pub fn markdown_with_sessions(&self, sessions: &[SessionSummary]) -> String {
        self.markdown_text_with_sessions(sessions).to_owned()
    }
}

fn workflow_run_entry_id(value: &Value) -> Option<(String, u64)> {
    let site_id = value["siteId"].as_str()?.to_owned();
    let ordinal = value["ordinal"].as_u64()?;
    Some((site_id, ordinal))
}

fn remove_workflow_run_entries(current: Vec<Value>, removed: Option<&Vec<Value>>) -> Vec<Value> {
    let Some(removed) = removed.filter(|removed| !removed.is_empty()) else {
        return current;
    };
    let dropped: std::collections::HashSet<(String, u64)> =
        removed.iter().filter_map(workflow_run_entry_id).collect();
    if dropped.is_empty() {
        return current;
    }
    current
        .into_iter()
        .filter(|entry| workflow_run_entry_id(entry).is_none_or(|key| !dropped.contains(&key)))
        .collect()
}

fn upsert_workflow_run_entries(current: Vec<Value>, incoming: &[Value]) -> Vec<Value> {
    let mut next = current;
    let mut index_by_key: std::collections::HashMap<(String, u64), usize> = next
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| workflow_run_entry_id(entry).map(|key| (key, index)))
        .collect();
    for entry in incoming {
        let Some(key) = workflow_run_entry_id(entry) else {
            continue;
        };
        if let Some(index) = index_by_key.get(&key).copied() {
            next[index] = entry.clone();
        } else {
            index_by_key.insert(key, next.len());
            next.push(entry.clone());
        }
    }
    next
}

fn render_row_markdown(row: &Value, sessions: &[SessionSummary]) -> String {
    if let Some(rendered) = crate::workflow_transcript::render_workflow_row(row) {
        return rendered;
    }
    let mut out = String::new();
    match row["kind"].as_str().unwrap_or_default() {
        "userInput" => {
            let text = row["text"].as_str().unwrap_or_default().trim();
            let attachments = row["attachments"].as_array();
            let has_attachments = attachments.is_some_and(|items| !items.is_empty());
            if text.is_empty() && !has_attachments {
                return String::new();
            }
            let _ = write!(out, "### 你\n\n");
            if !text.is_empty() {
                let _ = writeln!(out, "{text}");
            }
            if let Some(attachments) = attachments {
                for attachment in attachments {
                    let name = attachment["fileName"]
                        .as_str()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or("附件");
                    let mime = attachment["mime"].as_str().unwrap_or_default().trim();
                    let bytes = attachment["bytes"].as_u64().unwrap_or(0);
                    let mut meta: Vec<String> = Vec::new();
                    if !mime.is_empty() {
                        meta.push(mime.to_owned());
                    }
                    if bytes > 0 {
                        meta.push(format_attachment_bytes(bytes));
                    }
                    if meta.is_empty() {
                        let _ = writeln!(out, "- 附件：{name}");
                    } else {
                        let _ = writeln!(out, "- 附件：{name}（{}）", meta.join(" · "));
                    }
                }
            }
            if let Some(source) = read_row_session_source(row) {
                let hint = resolve_session_source_hint(&source, sessions);
                let label = escape_markdown_link_label(&hint.name);
                if hint.navigable {
                    let _ = writeln!(
                        out,
                        "\n[来自会话 {label}]({})",
                        session_link_target(&source.session_id)
                    );
                } else {
                    let _ = writeln!(out, "\n来自会话 {label}");
                }
            }
            let _ = writeln!(out, "\n---\n");
        }
        "assistantText" => {
            let text = row["text"].as_str().unwrap_or_default().trim();
            if text.is_empty() {
                return String::new();
            }
            if let Some(model) = row["model"].as_str().filter(|model| !model.is_empty()) {
                let _ = writeln!(out, "_{model}_\n");
            }
            let _ = writeln!(out, "{text}\n");
        }
        "reasoning" => {
            let text = row["text"].as_str().unwrap_or_default().trim();
            if text.is_empty() {
                return String::new();
            }
            let preview = truncate_chars(text, 800);
            let _ = writeln!(out, "> **思考**");
            for line in preview.lines() {
                let _ = writeln!(out, "> {line}");
            }
            out.push('\n');
        }
        "toolCall" => {
            let name = row["toolName"].as_str().unwrap_or("未知工具");
            let status = match row["status"].as_str().unwrap_or_default() {
                "inputStreaming" => "准备中",
                "pendingApproval" => "等待审批",
                "running" => "运行中",
                "success" => "成功",
                "error" => "失败",
                "cancelled" => "已取消",
                _ => "未知状态",
            };
            let _ = writeln!(out, "> **工具 · {name}** · {status}");
            if let Some(message) = row["error"]["message"].as_str() {
                let _ = writeln!(out, "> 错误：{message}");
            }
            if let Some(input) = row["inputText"]
                .as_str()
                .map(str::trim)
                .filter(|input| !input.is_empty())
            {
                let _ = writeln!(out, "> 输入：{}", truncate_chars(input, 300));
            }
            if let Some(text) = tool_output_text(row)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                let _ = writeln!(out, "> 输出：{}", truncate_chars(text, 300));
            }
            out.push('\n');
        }
        "turnHeader" => {
            let changes = &row["fileChanges"];
            let files = changes["files"].as_u64().unwrap_or(0);
            if files > 0 {
                let additions = changes["additions"].as_u64().unwrap_or(0);
                let deletions = changes["deletions"].as_u64().unwrap_or(0);
                let reverted = changes["state"].as_str() == Some("reverted");
                let suffix = if reverted { " · 已回退" } else { "" };
                let _ = writeln!(
                    out,
                    "> **改动** · {files} 个文件 · +{additions} −{deletions}{suffix}
"
                );
            }
        }
        "artifact" => {
            let name = row["displayName"].as_str().unwrap_or("未命名产物");
            let kind = row["artifactType"].as_str().unwrap_or("file");
            let mut details: Vec<String> = Vec::new();
            if let Some(mime) = row["mimeType"]
                .as_str()
                .map(str::trim)
                .filter(|mime| !mime.is_empty())
            {
                details.push(mime.to_owned());
            }
            if let Some(size) = row["sizeBytes"].as_u64().filter(|size| *size > 0) {
                details.push(format_attachment_bytes(size));
            }
            if details.is_empty() {
                let _ = writeln!(out, "> **产物** · {name}（{kind}）\n");
            } else {
                let _ = writeln!(
                    out,
                    "> **产物** · {name}（{kind} · {}）\n",
                    details.join(" · ")
                );
            }
        }
        "subagent" => {
            let label = row["title"]
                .as_str()
                .or_else(|| row["agentName"].as_str())
                .or_else(|| row["subagentType"].as_str())
                .unwrap_or("子代理");
            let status_label = match row["status"].as_str().unwrap_or_default() {
                "running" => "运行中",
                "success" => "成功",
                "failed" => "失败",
                "cancelled" => "已取消",
                _ => "",
            };
            if status_label.is_empty() {
                let _ = writeln!(out, "> **子代理** · {label}");
            } else {
                let _ = writeln!(out, "> **子代理** · {label} · {status_label}");
            }
            if let Some(summary) = row["summaryText"]
                .as_str()
                .map(str::trim)
                .filter(|summary| !summary.is_empty())
            {
                let _ = writeln!(out, "> {}", truncate_chars(summary, 300));
            }
            out.push('\n');
        }
        "timelineMarker" => {
            if let Some(line) = timeline_marker_text(row) {
                let _ = writeln!(out, "> {line}\n");
            }
        }
        "hookInvocation" => {
            let event = row["hookEventName"].as_str().unwrap_or("Hook");
            let state = match row["state"].as_str().unwrap_or_default() {
                "running" => "运行中",
                "completed" => "完成",
                "failed" => "失败",
                _ => "未知",
            };
            let count = row["hookCount"].as_u64().unwrap_or(0);
            let _ = writeln!(out, "> **钩子 · {event}** · {state} · {count} 项");
            if let Some(executions) = row["executions"].as_array() {
                for execution in executions {
                    let name = execution["displayName"]
                        .as_str()
                        .or_else(|| execution["toolName"].as_str())
                        .unwrap_or("钩子");
                    let exec_state = match execution["state"].as_str().unwrap_or_default() {
                        "running" => "运行中",
                        "completed" => "完成",
                        "failed" => "失败",
                        _ => "未知",
                    };
                    let mut line = format!("> - {name} · {exec_state}");
                    if let Some(outcome) = execution["outcome"].as_str() {
                        let label = match outcome {
                            "success" => "成功",
                            "blocked" => "已阻止",
                            "failed" => "失败",
                            "cancelled" => "已取消",
                            "timed_out" => "已超时",
                            _ => "",
                        };
                        if !label.is_empty() {
                            line.push_str(&format!(" · {label}"));
                        }
                    }
                    if let Some(reason) = execution["blockReason"]
                        .as_str()
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty())
                    {
                        line.push_str(&format!(" · {}", truncate_chars(reason, 120)));
                    }
                    if let Some(duration) = execution["durationMs"].as_u64() {
                        line.push_str(&format!(" · {duration}ms"));
                    }
                    let _ = writeln!(out, "{line}");
                }
            }
            out.push('\n');
        }
        "unreadable" => {
            let _ = writeln!(out, "> 有一条消息无法解析。\n");
        }
        _ => {}
    }
    out
}

fn timeline_marker_text(row: &Value) -> Option<String> {
    let marker = &row["marker"];
    match marker["type"].as_str()? {
        "compact" => {
            let origin = match marker["origin"].as_str() {
                Some("auto") => "自动",
                Some("manual") => "手动",
                _ => "",
            };
            let status = match marker["status"].as_str() {
                Some("running") => "进行中",
                Some("success") => "已完成",
                Some("failed") => "失败",
                Some("noop") => "无需压缩",
                Some("cancelled") => "已取消",
                _ => "未知",
            };
            let mut text = String::from("**上下文压缩**");
            if !origin.is_empty() {
                text.push_str(" · ");
                text.push_str(origin);
            }
            text.push_str(" · ");
            text.push_str(status);
            if let (Some(before), Some(after)) = (
                marker["tokensBefore"].as_u64(),
                marker["tokensAfter"].as_u64(),
            ) {
                text.push_str(&format!(
                    " · {} → {}",
                    compact_tokens(before),
                    compact_tokens(after)
                ));
            }
            Some(text)
        }
        "modelChange" => {
            let from = match (
                marker["fromProvider"].as_str(),
                marker["fromModel"].as_str(),
            ) {
                (Some(provider), Some(model)) if !provider.is_empty() && !model.is_empty() => {
                    format!("{provider}/{model}")
                }
                (_, Some(model)) if !model.is_empty() => model.to_owned(),
                _ => "∅".to_owned(),
            };
            let to_model = marker["toModel"].as_str().unwrap_or("未知模型");
            let to_provider = marker["toProvider"].as_str().unwrap_or_default();
            let to = if to_provider.is_empty() {
                to_model.to_owned()
            } else {
                format!("{to_provider}/{to_model}")
            };
            let thought = marker["toThought"]
                .as_str()
                .filter(|thought| !thought.is_empty())
                .map(|thought| format!("（思考 {thought}）"))
                .unwrap_or_default();
            Some(format!("**切换模型** · {from} → {to}{thought}"))
        }
        "goalSet" => Some(format!(
            "**目标设置** · {}",
            marker["objective"].as_str().unwrap_or("").trim()
        )),
        "goalVerify" => {
            let outcome = match marker["outcome"].as_str() {
                Some("running") => "验证中",
                Some("pass") => "通过",
                Some("notSatisfied") => "未满足",
                Some("failed") => "失败",
                _ => "未知",
            };
            let iteration = marker["iteration"].as_u64().unwrap_or(0);
            let detail = marker["detail"]
                .as_str()
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
                .map(|detail| format!(" · {}", truncate_chars(detail, 120)))
                .unwrap_or_default();
            Some(format!(
                "**目标验证 · 第 {iteration} 次** · {outcome}{detail}"
            ))
        }
        "retryNotice" => Some(format!(
            "**重试** · 第 {} 次（{}）",
            marker["attempt"].as_u64().unwrap_or(0),
            marker["reasonCode"].as_str().unwrap_or("未知原因")
        )),
        "forkNotice" => Some(format!(
            "**分叉自会话** · {}",
            marker["parentSessionId"].as_str().unwrap_or("")
        )),
        "forkCreated" => Some(format!(
            "**已分叉子会话** · {}",
            marker["childSessionId"].as_str().unwrap_or("")
        )),
        "checkpointRestored" => Some(format!(
            "**已恢复检查点** · {}",
            marker["checkpointId"].as_str().unwrap_or("")
        )),
        "worktreeCreated" => {
            let path = marker["path"].as_str().unwrap_or("");
            let reference = marker["ref"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(|value| format!("（{value}）"))
                .unwrap_or_default();
            Some(format!("**已创建工作树** · {path}{reference}"))
        }
        _ => None,
    }
}

pub(crate) fn format_attachment_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn append_row_text(row: &mut Value, path: &str, append: &str) -> bool {
    match path {
        "text" | "inputText" | "summaryText" => append_to_field(row, path, append),
        "output.text" => match row.get_mut("output") {
            Some(output) => append_to_field(output, "text", append),
            None => false,
        },
        _ => false,
    }
}

fn append_to_field(container: &mut Value, field: &str, append: &str) -> bool {
    let Some(slot) = container.get_mut(field) else {
        return false;
    };
    let mut text = slot.as_str().unwrap_or_default().to_owned();
    text.push_str(append);
    *slot = Value::String(text);
    true
}

pub(crate) fn tool_output_text(row: &Value) -> Option<&str> {
    row["output"]["text"]
        .as_str()
        .or_else(|| row["outputPreview"]["text"].as_str())
}

pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn goal_status_label(status: &str) -> &'static str {
    match status {
        "active" => "进行中",
        "paused" => "已暂停",
        "verifying" => "验证中",
        "verified" => "已验证",
        "notSatisfied" => "未满足",
        "failed" => "失败",
        _ => "进行中",
    }
}

pub(crate) fn format_elapsed(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h{:02}m", seconds / 3_600, (seconds % 3_600) / 60)
    }
}

pub(crate) fn compact_tokens(value: u64) -> String {
    if value >= 1_000_000 {
        let scaled = value as f64 / 1_000_000.0;
        if (scaled.fract() * 10.0).round() == 0.0 {
            format!("{scaled:.0}M")
        } else {
            format!("{scaled:.1}M")
        }
    } else if value >= 1_000 {
        let scaled = value as f64 / 1_000.0;
        if scaled >= 100.0 || (scaled.fract() * 10.0).round() == 0.0 {
            format!("{scaled:.0}k")
        } else {
            format!("{scaled:.1}k")
        }
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn derives_foreground_execution_mode_plan_and_model_selection() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.apply_snapshot(&json!({
            "sessionId": "session_1",
            "config": {
                "provider": "provider-a",
                "model": "model-b",
                "thought": "high",
                "mode": "build",
                "planEnabled": true
            },
            "control": {
                "phase": "running",
                "canStop": true,
                "activeWorks": [
                    {"workId": "w1", "kind": "compact"},
                    {"workId": "w2", "kind": "turn", "foregroundExecutionId": "exec-9"}
                ]
            }
        }));
        assert_eq!(state.foreground_execution_id().as_deref(), Some("exec-9"));
        assert_eq!(
            state.model_selection(),
            Some((
                "provider-a".to_owned(),
                "model-b".to_owned(),
                "high".to_owned()
            ))
        );
        assert_eq!(state.collaboration_mode(), "plan");
        assert_eq!(state.submission_mode_and_plan(), ("build".to_owned(), true));

        state.config = json!({"provider": "p", "model": "m", "mode": "plan", "planEnabled": false});
        assert_eq!(state.submission_mode_and_plan(), ("build".to_owned(), true));
        state.config =
            json!({"provider": "p", "model": "m", "mode": "guarded", "planEnabled": false});
        assert_eq!(
            state.submission_mode_and_plan(),
            ("guarded".to_owned(), false)
        );
        state.config = json!({"provider": "p", "model": "m", "mode": "edit"});
        assert_eq!(state.submission_mode_and_plan(), ("edit".to_owned(), false));
        state.config = json!({"provider": " ", "model": "m"});
        assert!(state.model_selection().is_none());
        state.control = json!({"activeWorks": [{"kind": "compact"}], "canStop": false});
        assert!(state.foreground_execution_id().is_none());
    }

    #[test]
    fn parses_session_summary_from_list_and_index_rows() {
        let listed = SessionSummary::from_value(&json!({
            "sessionId": "s1",
            "title": "旧会话",
            "status": "idle",
            "updatedAt": 500
        }))
        .expect("summary");
        assert_eq!(listed.title, "旧会话");
        assert_eq!(listed.phase, "idle");
        assert!(!listed.is_running());
        assert_eq!(listed.last_activity_at, 500);

        let indexed = SessionSummary::from_value(&json!({
            "sessionId": "s2",
            "title": "运行中",
            "phase": "running",
            "pendingInteraction": {"kind": "permission", "toolName": "Bash"},
            "lastActivityAt": 900
        }))
        .expect("summary");
        assert!(indexed.is_running());
        assert_eq!(indexed.pending_kind.as_deref(), Some("permission"));
        assert_eq!(indexed.pending_tool.as_deref(), Some("Bash"));
        assert_eq!(indexed.last_activity_at, 900);

        assert!(SessionFilter::All.matches(&listed));
        assert!(SessionFilter::All.matches(&indexed));
        assert!(!SessionFilter::Running.matches(&listed));
        assert!(SessionFilter::Running.matches(&indexed));
        assert!(!SessionFilter::Pending.matches(&listed));
        assert!(SessionFilter::Pending.matches(&indexed));
        let waiting = SessionSummary::from_value(&json!({
            "sessionId": "s3",
            "title": "等待确认",
            "phase": "completedSuccess",
            "pendingInteraction": {"kind": "userInput"}
        }))
        .expect("summary");
        assert!(SessionFilter::Pending.matches(&waiting));
        assert!(!SessionFilter::Running.matches(&waiting));
    }

    #[test]
    fn prepends_older_rows_and_tracks_more() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.apply_snapshot(&json!({
            "sessionId": "session_1",
            "rows": {
                "window": [{"rowId": 5, "kind": "userInput", "text": "最新"}],
                "totalCount": 5,
                "firstRowId": 1
            }
        }));
        assert!(state.has_older_rows());
        let changed = state.prepend_rows(&json!({
            "rows": [
                {"rowId": 1, "kind": "userInput", "text": "旧一"},
                {"rowId": 4, "kind": "userInput", "text": "旧四"}
            ],
            "hasMore": false
        }));
        assert!(changed);
        assert!(!state.has_older_rows());
        let markdown = state.markdown();
        let first = markdown.find("旧一").expect("old row one");
        let fourth = markdown.find("旧四").expect("old row four");
        let latest = markdown.find("最新").expect("latest row");
        assert!(first < fourth && fourth < latest);
        assert!(!state.prepend_rows(&json!({
            "rows": [{"rowId": 5, "kind": "userInput", "text": "重复"}]
        })));
        assert_eq!(state.rows.len(), 3);
    }

    #[test]
    fn selects_latest_real_user_query_for_edit() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.apply_snapshot(&json!({
            "sessionId": "session_1",
            "rows": {
                "window": [
                    {"rowId": 1, "kind": "userInput", "origin": "realUser", "entityId": "m1", "text": "旧问题"},
                    {"rowId": 2, "kind": "assistantText", "entityId": "m2", "text": "回答"},
                    {"rowId": 3, "kind": "userInput", "origin": "goalContinuation", "entityId": "m3", "text": "系统补条"},
                    {
                        "rowId": 4,
                        "kind": "userInput",
                        "origin": "realUser",
                        "entityId": "m4",
                        "text": "新问题",
                        "attachments": [{"ref": "nibi-artifact://s/a.png", "fileName": "a.png", "mime": "image/png", "bytes": 4}]
                    },
                    {"rowId": 5, "kind": "assistantText", "entityId": "m5", "assistantResponseId": "r5", "text": "回答", "state": "complete"}
                ],
                "totalCount": 5,
                "firstRowId": 1
            }
        }));
        let query = state.latest_user_query().expect("editable query");
        assert_eq!(query.row_id, 4);
        assert_eq!(query.entity_id, "m4");
        assert_eq!(query.text, "新问题");
        assert_eq!(query.attachments.len(), 1);
        assert_eq!(query.attachments[0]["ref"], "nibi-artifact://s/a.png");
        let fork = state.latest_assistant_target().expect("fork target");
        assert_eq!(fork.row_id, 5);
        assert_eq!(fork.entity_id, "m5");
        assert_eq!(state.latest_assistant_text().as_deref(), Some("回答"));
    }

    #[test]
    fn snapshot_and_deltas_render_markdown() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.apply_snapshot(&json!({
            "sessionId": "session_1",
            "seq": 4,
            "revision": 2,
            "logEpoch": "epoch-1",
            "control": {
                "phase": "completedSuccess",
                "canStop": false,
                "lastError": {"code": "fault.turn.failed", "message": " 请求失败 "},
                "apiRetry": {"attempt": 2, "maxAttempts": 3, "nextRetryAt": 10, "reasonCode": "rateLimit"}
            },
            "backgroundWorks": [
                {
                    "workId": "agent_1",
                    "kind": "subagent",
                    "title": "调研协议",
                    "status": "running",
                    "startedAt": 1,
                    "anchorRowId": 1,
                    "childSessionId": "child-1",
                    "stalled": true
                }
            ],
            "meta": {"title": "测试会话"},
            "config": {
                "provider": "nibi",
                "model": "glm-5",
                "thought": "high",
                "thoughtLevels": ["low", "high"],
                "mode": "build",
                "planEnabled": false
            },
            "pendingInteractions": [{"interactionId": "int_1", "kind": "permission"}],
            "queue": {
                "items": [
                    {
                        "queueItemId": "q1",
                        "kind": "sendText",
                        "text": "下一条排队输入",
                        "dispatch": {"state": "queued"}
                    }
                ],
                "autoDrain": true
            },
            "usage": {
                "contextWindow": {
                    "usedTokens": 60_000,
                    "maxTokens": 500_000,
                    "cache": {
                        "inputTokens": 100,
                        "cacheReadTokens": 50,
                        "cacheWriteTokens": 0,
                        "hitRate": 0.5
                    },
                    "breakdown": [
                        {"source": "messages", "chars": 300},
                        {"source": "system_prompt", "chars": 100},
                        {"source": "skills", "chars": 600},
                        {"source": "empty", "chars": 0}
                    ]
                }
            },
            "goal": {"objective": "完成原生壳", "status": "active", "iteration": 2},
            "plan": {
                "items": [
                    {"id": "1", "content": "读取协议", "status": "completed"},
                    {"id": "2", "content": "接入界面", "status": "inProgress"}
                ]
            },
            "rows": {
                "window": [
                    {"rowId": 1, "kind": "turnHeader", "state": "completedSuccess"},
                    {"rowId": 2, "kind": "userInput", "text": "你好"},
                    {"rowId": 3, "kind": "assistantText", "text": "你好，我是 NIBI。", "state": "complete"}
                ]
            }
        }));
        assert_eq!(state.title, "测试会话");
        assert_eq!(state.phase_label(), "已完成");
        assert!(!state.can_stop());
        assert_eq!(state.model_label(), "nibi/glm-5");
        assert_eq!(state.thought_levels(), vec!["low", "high"]);
        assert_eq!(state.collaboration_mode(), "build");
        assert_eq!(state.pending_interactions.len(), 1);
        assert_eq!(
            state.context_usage_label().as_deref(),
            Some("上下文 12% · 60k/500k")
        );
        let breakdown = state.context_breakdown();
        assert_eq!(breakdown.len(), 3);
        assert_eq!(breakdown[0].source, "skills");
        assert_eq!(breakdown[0].source_label(), "技能");
        assert!((breakdown[0].percent - 0.6).abs() < 1e-9);
        assert_eq!(breakdown[1].source, "messages");
        assert_eq!(breakdown[1].source_label(), "消息");
        assert!((breakdown[1].percent - 0.3).abs() < 1e-9);
        assert_eq!(breakdown[2].source_label(), "系统提示");
        assert_eq!(state.context_cache_hit_rate(), Some(0.5));
        assert_eq!(
            state.goal_label().as_deref(),
            Some("目标 · 进行中 · 第 2 轮 · 完成原生壳")
        );
        assert_eq!(state.plan_progress_label().as_deref(), Some("计划 1/2"));
        let plan_items = state.plan_items();
        assert_eq!(plan_items.len(), 2);
        assert_eq!(plan_items[0].status_label(), "已完成");
        assert_eq!(plan_items[1].status_label(), "进行中");
        assert_eq!(plan_items[1].content, "接入界面");
        assert_eq!(state.goal_status(), Some("active"));
        let goal = state.goal_summary().expect("goal summary");
        assert_eq!(goal.objective, "完成原生壳");
        assert_eq!(goal.status_label, "进行中");
        assert_eq!(goal.iteration, 2);
        assert_eq!(format_elapsed(42), "42s");
        assert_eq!(format_elapsed(125), "2m05s");
        assert_eq!(format_elapsed(7_320), "2h02m");
        assert_eq!(
            state.queued_items(),
            vec![("q1".to_owned(), "下一条排队输入".to_owned())]
        );
        assert_eq!(
            state.queue_item_text("q1").as_deref(),
            Some("下一条排队输入")
        );
        assert!(state.queue_item_text("missing").is_none());
        assert!(state.auto_drain_enabled());
        assert!(state.can_compact());
        assert!(state.can_switch_model_config());
        assert_eq!(
            state.last_error(),
            Some(("请求失败".to_owned(), "fault.turn.failed".to_owned()))
        );
        assert_eq!(
            state.api_retry_label().as_deref(),
            Some("模型接口重试中 · 第 2/3 次")
        );
        let works = state.background_works();
        assert_eq!(works.len(), 1);
        assert_eq!(works[0].kind_label(), "子代理");
        assert_eq!(works[0].status_label(), "运行中");
        assert!(works[0].cancellable);
        assert!(works[0].stalled);
        assert_eq!(works[0].child_session_id.as_deref(), Some("child-1"));
        let markdown = state.markdown();
        assert!(markdown.contains("### 你"));
        assert!(markdown.contains("你好，我是 NIBI。"));

        let changed = state.apply_deltas(&json!([
            {"op": "row.delta", "rowId": 3, "path": "text", "append": "\n\n继续"},
            {"op": "state.updated", "patch": {
                "revision": 3,
                "control": {"phase": "running", "canStop": true},
                "config": {
                    "provider": "nibi",
                    "model": "glm-5",
                    "thought": "max",
                    "thoughtLevels": ["low", "high"],
                    "mode": "build",
                    "planEnabled": true
                },
                "pendingInteractions": [],
                "availability": {
                    "compact": {"allowed": false, "reasonCode": "guard.running"},
                    "switchModelConfig": {"allowed": true},
                    "pauseGoal": {"allowed": true}
                },
                "queue": {"items": [], "autoDrain": false},
                "usage": {"contextWindow": {"usedTokens": 125_000, "maxTokens": 1_000_000}},
                "goal": null,
                "backgroundWorks": [],
                "plan": {"items": [
                    {"id": "1", "content": "读取协议", "status": "completed"},
                    {"id": "2", "content": "接入界面", "status": "completed"}
                ]},
                "meta": {"title": "新标题"}
            }},
            {"op": "row.appended", "row": {"rowId": 4, "kind": "userInput", "text": "第二条"}}
        ]));
        assert!(changed);
        assert_eq!(state.revision, 3);
        assert_eq!(state.title, "新标题");
        assert_eq!(state.phase_label(), "运行中");
        assert_eq!(state.thought(), "max");
        assert_eq!(state.collaboration_mode(), "plan");
        assert!(state.can_stop());
        assert!(state.pending_interactions.is_empty());
        assert_eq!(
            state.context_usage_label().as_deref(),
            Some("上下文 12.5% · 125k/1M")
        );
        assert!(state.context_breakdown().is_empty());
        assert!(state.context_cache_hit_rate().is_none());
        assert!(state.goal_label().is_none());
        assert!(state.goal_summary().is_none());
        assert_eq!(state.goal_status(), None);
        assert!(state.last_error().is_none());
        assert!(state.api_retry_label().is_none());
        assert!(state.background_works().is_empty());
        assert!(!state.can_compact());
        assert!(state.queued_items().is_empty());
        assert!(!state.auto_drain_enabled());
        assert!(state.can_resume_goal());
        assert_eq!(state.plan_progress_label().as_deref(), Some("计划 2/2"));
        let markdown = state.markdown();
        assert!(markdown.contains("你好，我是 NIBI。\n\n继续"));
        assert!(markdown.contains("第二条"));

        state.apply_deltas(&json!([{"op": "row.removed", "fromRowId": 4}]));
        assert_eq!(state.rows.len(), 3);
        assert!(!state.markdown().contains("第二条"));
    }

    #[test]
    fn collects_turn_file_changes_and_parses_report() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.rows.insert(
            2,
            json!({
                "rowId": 2,
                "kind": "turnHeader",
                "entityId": "turn-1",
                "actions": {"canRewindFiles": true},
                "fileChanges": {"files": 2, "additions": 7, "deletions": 1}
            }),
        );
        state.rows.insert(
            4,
            json!({
                "rowId": 4,
                "kind": "turnHeader",
                "entityId": "turn-2",
                "fileChanges": {"files": 1, "additions": 3, "deletions": 0, "state": "reverted"}
            }),
        );
        state.rows.insert(
            5,
            json!({
                "rowId": 5,
                "kind": "turnHeader",
                "fileChanges": {"files": 0, "additions": 0, "deletions": 0}
            }),
        );
        let entries = state.turn_change_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].row_id, 4);
        assert_eq!(entries[0].entity_id, "turn-2");
        assert!(entries[0].reverted);
        assert_eq!(entries[0].summary(), "1 个文件 · +3 −0 · 已回退");
        assert!(!entries[0].can_rewind);
        assert_eq!(entries[1].row_id, 2);
        assert_eq!(entries[1].summary(), "2 个文件 · +7 −1");
        assert!(entries[1].can_rewind);
        let markdown = state.markdown();
        assert!(markdown.contains("改动"));
        assert!(markdown.contains("2 个文件 · +7 −1"));
        assert!(markdown.contains("1 个文件 · +3 −0 · 已回退"));

        let details = parse_file_changes_report(&json!({
            "files": 2,
            "additions": 7,
            "deletions": 1,
            "items": [
                {
                    "path": "src/app.rs",
                    "additions": 6,
                    "deletions": 1,
                    "writeCount": 3,
                    "toolNames": ["Edit", "Write"],
                    "patches": [{"lines": [" ctx", "-old", "+new"]}]
                },
                {"path": "  ", "additions": 1, "deletions": 0},
                {"path": "README.md", "additions": 1, "deletions": 0, "writeCount": 1}
            ]
        }));
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].path, "src/app.rs");
        assert_eq!(details[0].write_count, 3);
        assert_eq!(details[0].tools_label(), "写入 3 次 · Edit / Write");
        assert_eq!(details[0].patch_lines, vec![" ctx", "-old", "+new"]);
        assert_eq!(details[1].path, "README.md");
        assert!(details[1].tool_names.is_empty());
        assert_eq!(details[1].tools_label(), "写入 1 次");
        assert!(parse_file_changes_report(&json!({})).is_empty());

        let preview = parse_rewind_preview(&json!({
            "canApply": false,
            "safeFiles": [
                {"action": "restore", "operationCount": 2, "path": "src/app.rs", "toolNames": ["Edit"]},
                {"action": "delete", "operationCount": 1, "path": "tmp.txt", "toolNames": ["Write"]}
            ],
            "unsafeFiles": [
                {"path": "Cargo.lock", "reason": "external_modified", "operationCount": 1, "toolNames": ["Edit"], "message": "hash mismatch"}
            ],
            "ignoredFiles": [
                {"path": "build/out", "reason": "bash_ignored", "operationCount": 1, "toolNames": ["Bash"]}
            ]
        }));
        assert!(!preview.can_apply);
        assert_eq!(preview.safe_files.len(), 2);
        assert_eq!(preview.safe_files[0].action_label(), "恢复内容");
        assert_eq!(preview.safe_files[1].action_label(), "删除文件");
        assert_eq!(preview.unsafe_files.len(), 1);
        assert_eq!(
            preview.unsafe_files[0].reason_label(),
            Some("文件已被外部修改")
        );
        assert_eq!(
            preview.unsafe_files[0].message.as_deref(),
            Some("hash mismatch")
        );
        assert_eq!(
            preview.ignored_files[0].reason_label(),
            Some("Shell 写入，未跟踪检查点")
        );
        assert!(parse_rewind_preview(&json!({})).safe_files.is_empty());
    }

    #[test]
    fn parses_background_bash_output_shapes() {
        let output = parse_background_bash_output(&json!({
            "kind": "output",
            "workId": "w1",
            "status": "timed_out",
            "output": "line 1\nline 2",
            "truncated": true,
            "outputPath": "/tmp/out.log"
        }));
        assert_eq!(output.kind, "output");
        assert_eq!(output.status_label().as_deref(), Some("已超时"));
        assert_eq!(output.output, "line 1\nline 2");
        assert!(output.truncated);
        assert_eq!(output.output_path.as_deref(), Some("/tmp/out.log"));
        assert!(output.message().is_none());

        let unavailable = parse_background_bash_output(&json!({
            "kind": "unavailable",
            "workId": "w2"
        }));
        assert!(unavailable.message().unwrap().contains("不可用"));
        let unsupported = parse_background_bash_output(&json!({
            "kind": "unsupported",
            "workId": "w3"
        }));
        assert!(unsupported.message().unwrap().contains("不支持"));
        let failed = parse_background_bash_output(&json!({
            "kind": "read_failed",
            "workId": "w4",
            "code": "io"
        }));
        assert!(failed.message().unwrap().contains("io"));
    }

    #[test]
    fn renders_user_attachments_in_markdown() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.rows.insert(
            1,
            json!({
                "rowId": 1,
                "kind": "userInput",
                "text": "看一下这个文件",
                "attachments": [
                    {
                        "ref": "att_1",
                        "fileName": "report.pdf",
                        "mime": "application/pdf",
                        "bytes": 2048
                    },
                    {"ref": "att_2", "fileName": "note.txt", "mime": "", "bytes": 12}
                ]
            }),
        );
        state.rows.insert(
            2,
            json!({
                "rowId": 2,
                "kind": "userInput",
                "text": "只发图片",
                "attachments": [{
                    "ref": "att_3",
                    "fileName": "photo.png",
                    "mime": "image/png",
                    "bytes": 3 * 1024 * 1024
                }]
            }),
        );
        state
            .rows
            .insert(3, json!({"rowId": 3, "kind": "userInput", "text": "  "}));
        let markdown = state.markdown();
        assert!(markdown.contains("看一下这个文件\n- 附件：report.pdf（application/pdf · 2 KB）"));
        assert!(markdown.contains("- 附件：note.txt（12 B）"));
        assert!(markdown.contains("- 附件：photo.png（image/png · 3.0 MB）"));
        assert_eq!(markdown.matches("### 你").count(), 2);
    }

    #[test]
    fn collects_user_attachments_with_durable_reference() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.rows.insert(
            2,
            json!({
                "rowId": 2,
                "entityId": "ent_2",
                "kind": "userInput",
                "text": "看这个",
                "attachments": [{
                    "ref": "C:/tmp/a.png",
                    "previewRef": "nibi-artifact://s/a.png",
                    "fileName": "a.png",
                    "mime": "image/png; charset=binary",
                    "bytes": 2048
                }]
            }),
        );
        state.rows.insert(
            4,
            json!({
                "rowId": 4,
                "entityId": "ent_4",
                "kind": "userInput",
                "text": "剪贴板的文本",
                "attachments": [
                    {
                        "ref": "clip.txt",
                        "fileName": "note.txt",
                        "mime": "text/plain",
                        "sourceKind": "clipboard-text",
                        "bytes": 12
                    },
                    {"ref": "", "fileName": "ignored.bin", "mime": "application/octet-stream"},
                    {"ref": "doc.pdf", "mime": "application/pdf"}
                ]
            }),
        );
        let attachments = state.user_attachments();
        assert_eq!(attachments.len(), 3);
        assert_eq!(attachments[0].key(), (4, 0));
        assert_eq!(attachments[0].file_name, "note.txt");
        assert!(attachments[0].supports_text_preview());
        assert_eq!(attachments[0].meta_label(), "text/plain · 12 B");
        assert_eq!(attachments[1].file_name, "附件 3");
        assert_eq!(attachments[1].meta_label(), "application/pdf");
        assert_eq!(attachments[2].key(), (2, 0));
        assert_eq!(attachments[2].reference, "nibi-artifact://s/a.png");
        assert_eq!(attachments[2].normalized_mime(), "image/png");
        assert!(!attachments[2].supports_text_preview());
    }

    #[test]
    fn collects_artifacts_from_rows() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.rows.insert(
            3,
            json!({
                "rowId": 3,
                "kind": "artifact",
                "displayName": "图表一",
                "artifactType": "chart",
                "mimeType": "image/png",
                "sizeBytes": 2048,
                "ref": "nibi-artifact://a1"
            }),
        );
        state.rows.insert(
            5,
            json!({
                "rowId": 5,
                "kind": "artifact",
                "displayName": "结果表",
                "artifactType": "table",
                "mimeType": "text/csv",
                "sizeBytes": 0,
                "ref": "nibi-artifact://a2"
            }),
        );
        state.rows.insert(
            6,
            json!({"rowId": 6, "kind": "artifact", "displayName": "  "}),
        );
        let artifacts = state.artifacts();
        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].row_id, 5);
        assert_eq!(artifacts[0].name, "结果表");
        assert_eq!(artifacts[0].type_label(), "表格");
        assert_eq!(artifacts[0].meta_label(), "表格 · text/csv");
        assert_eq!(artifacts[1].type_label(), "图表");
        assert_eq!(artifacts[1].meta_label(), "图表 · image/png · 2 KB");
        assert_eq!(artifacts[1].reference, "nibi-artifact://a1");

        state.rows.insert(
            7,
            json!({
                "rowId": 7,
                "kind": "subagent",
                "subagentType": "explore",
                "status": "running",
                "summaryText": "正在检查协议"
            }),
        );
        let markdown = state.markdown();
        assert!(markdown.contains("> **产物** · 图表一（chart · image/png · 2 KB）"));
        assert!(markdown.contains("> **产物** · 结果表（table · text/csv）"));
        assert!(markdown.contains("> **子代理** · explore · 运行中"));
        assert!(markdown.contains("> 正在检查协议"));
    }

    #[test]
    fn renders_timeline_markers_and_hook_invocations() {
        let mut state = ConversationState::default();
        state.reset_for("session_1");
        state.rows.insert(
            1,
            json!({
                "rowId": 1,
                "kind": "timelineMarker",
                "marker": {
                    "type": "compact",
                    "origin": "auto",
                    "status": "success",
                    "tokensBefore": 125_000,
                    "tokensAfter": 42_000
                }
            }),
        );
        state.rows.insert(
            2,
            json!({
                "rowId": 2,
                "kind": "timelineMarker",
                "marker": {
                    "type": "modelChange",
                    "fromProvider": "nibi",
                    "fromModel": "glm-5",
                    "toProvider": "deepseek",
                    "toModel": "deepseek-chat",
                    "toThought": "max"
                }
            }),
        );
        state.rows.insert(
            3,
            json!({
                "rowId": 3,
                "kind": "timelineMarker",
                "marker": {"type": "goalVerify", "iteration": 2, "outcome": "notSatisfied", "detail": "缺少测试"}
            }),
        );
        state.rows.insert(
            4,
            json!({
                "rowId": 4,
                "kind": "hookInvocation",
                "hookEventName": "PreToolUse",
                "hookCount": 2,
                "state": "completed",
                "executions": [
                    {
                        "displayName": "格式检查",
                        "state": "completed",
                        "outcome": "blocked",
                        "blockReason": "文件不符合规范",
                        "durationMs": 42
                    },
                    {"toolName": "lint", "state": "failed", "outcome": "failed"}
                ]
            }),
        );
        let markdown = state.markdown();
        assert!(markdown.contains("> **上下文压缩** · 自动 · 已完成 · 125k → 42k"));
        assert!(
            markdown.contains("> **切换模型** · nibi/glm-5 → deepseek/deepseek-chat（思考 max）")
        );
        assert!(markdown.contains("> **目标验证 · 第 2 次** · 未满足 · 缺少测试"));
        assert!(markdown.contains("> **钩子 · PreToolUse** · 完成 · 2 项"));
        assert!(markdown.contains("> - 格式检查 · 完成 · 已阻止 · 文件不符合规范 · 42ms"));
        assert!(markdown.contains("> - lint · 失败 · 失败"));
    }

    #[test]
    fn parses_shared_context_import_and_pending_attachment() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&json!({
            "sessionId": "s1",
            "sharedContextImport": {
                "contextId": "ctx_1",
                "title": "共享对话",
                "shareUrl": "https://nibistudio.cn/cn/share/abc",
                "status": "pending"
            }
        }));
        let shared = state.shared_context_import.clone().expect("shared");
        assert_eq!(shared.title, "共享对话");
        assert!(shared.is_pending());
        assert_eq!(shared.status_label(), "待附加");
        assert_eq!(state.pending_shared_context_id(), Some("ctx_1"));

        state.apply_deltas(&json!([
            {"op": "state.updated", "patch": {"sharedContextImport": {
                "contextId": "ctx_1",
                "title": "共享对话",
                "shareUrl": "https://nibistudio.cn/cn/share/abc",
                "status": "attached"
            }}}
        ]));
        assert_eq!(
            state
                .shared_context_import
                .as_ref()
                .map(|s| s.status_label()),
            Some("已附加")
        );
        assert_eq!(state.pending_shared_context_id(), None);

        assert!(parse_shared_context_import(&json!({"title": "旧格式"})).is_none());
        state.apply_snapshot(&json!({"sharedContextImport": {"title": "旧格式"}}));
        assert!(state.shared_context_import.is_none());
    }

    #[test]
    fn selects_latest_assistant_feedback_target() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&json!({
            "rows": {"window": [
                {"rowId": 1, "kind": "assistantText", "entityId": "m1", "text": "旧"},
                {"rowId": 2, "kind": "assistantText", "entityId": "m2", "text": "新", "feedback": "like"}
            ]}
        }));
        let (target, feedback) = state.latest_assistant_feedback_target().expect("target");
        assert_eq!(target.row_id, 2);
        assert_eq!(target.entity_id, "m2");
        assert_eq!(feedback.as_deref(), Some("like"));
        state.apply_deltas(&json!([
            {"op": "row.upserted", "row": {"rowId": 2, "kind": "assistantText", "entityId": "m2", "feedback": "dislike"}}
        ]));
        assert_eq!(
            state
                .latest_assistant_feedback_target()
                .and_then(|(_, feedback)| feedback)
                .as_deref(),
            Some("dislike")
        );
        let empty = ConversationState::default();
        assert!(empty.latest_assistant_feedback_target().is_none());
    }

    #[test]
    fn tracks_input_routing_mode_and_queue_ids() {
        let mut state = ConversationState::default();
        assert_eq!(state.input_routing_mode(), "startNow");
        assert!(state.queue_item_ids().is_empty());
        state.apply_snapshot(&json!({
            "inputRouting": {"mode": "choice", "reasonCode": "queued"},
            "queue": {"items": [
                {"queueItemId": "q1", "text": "one"},
                {"queueItemId": "q2", "text": "two"},
                {"text": "missing id"}
            ]}
        }));
        assert_eq!(state.input_routing_mode(), "choice");
        assert_eq!(state.queue_item_ids(), vec!["q1", "q2"]);
        state.apply_deltas(&json!([
            {"op": "state.updated", "patch": {"inputRouting": {"mode": "enqueue"}}}
        ]));
        assert_eq!(state.input_routing_mode(), "enqueue");
    }

    #[test]
    fn reads_followup_mode_and_availability() {
        let mut state = ConversationState::default();
        assert_eq!(state.followup_mode(), "queue");
        assert!(state.can_set_followup_mode());
        state.apply_snapshot(&json!({
            "config": {"followupMode": "guide"},
            "availability": {"setFollowupMode": {"allowed": false}}
        }));
        assert_eq!(state.followup_mode(), "guide");
        assert!(!state.can_set_followup_mode());
        state.apply_deltas(&json!([
            {"op": "state.updated", "patch": {
                "config": {"followupMode": "queue"},
                "availability": {"setFollowupMode": {"allowed": true}}
            }}
        ]));
        assert_eq!(state.followup_mode(), "queue");
        assert!(state.can_set_followup_mode());
    }

    #[test]
    fn parses_queue_item_edit_locks() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&json!({
            "queue": {"items": [
                {"queueItemId": "q1", "editLock": {
                    "editorId": "ed-1", "clientId": "client-a", "inputOrigin": "mobile"
                }},
                {"queueItemId": "q2", "editLock": {"editorId": "", "clientId": "client-b"}},
                {"queueItemId": "q3"}
            ]}
        }));
        let lock = state.queue_item_edit_lock("q1").expect("lock");
        assert_eq!(lock.editor_id, "ed-1");
        assert_eq!(lock.client_id, "client-a");
        assert_eq!(lock.origin_label(), "移动端");
        assert!(state.queue_item_edit_lock("q2").is_none());
        assert!(state.queue_item_edit_lock("q3").is_none());
        assert!(state.queue_item_edit_lock("missing").is_none());
        let desktop = super::QueueEditLock {
            editor_id: "ed-2".to_owned(),
            client_id: String::new(),
            input_origin: Some("desktop".to_owned()),
        };
        assert_eq!(desktop.origin_label(), "桌面端");
        let unknown = super::QueueEditLock {
            editor_id: "ed-3".to_owned(),
            client_id: String::new(),
            input_origin: None,
        };
        assert_eq!(unknown.origin_label(), "其他端");
    }

    #[test]
    fn tracks_live_workflow_runs_and_resumable_flag() {
        let mut state = ConversationState::default();
        assert!(state.workflow_run_live("run_1").is_none());
        assert!(!state.workflow_run_resumable("run_1"));
        state.apply_snapshot(&json!({
            "workflowRuns": {"revision": 1, "runs": [
                {"runId": "run_1", "status": "stopped", "resumable": true},
                {"runId": "run_2", "status": "running"}
            ]}
        }));
        assert_eq!(
            state
                .workflow_run_live("run_1")
                .map(|run| run["status"].clone()),
            Some(json!("stopped"))
        );
        assert!(state.workflow_run_resumable("run_1"));
        assert!(!state.workflow_run_resumable("run_2"));
        state.apply_deltas(&json!([
            {"op": "state.updated", "patch": {"workflowRuns": {"revision": 2, "runs": [
                {"runId": "run_1", "status": "running"}
            ]}}}
        ]));
        assert!(!state.workflow_run_resumable("run_1"));
        assert!(state.workflow_run_live("run_2").is_none());
    }

    #[test]
    fn applies_workflow_run_updated_and_removed_deltas() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&json!({
            "workflowRuns": {"revision": 1, "runs": [
                {
                    "runId": "run_1",
                    "status": "running",
                    "error": "old error",
                    "usage": {"spentTokens": 10, "nodesUsed": 1},
                    "actors": [
                        {"siteId": "a", "ordinal": 0, "status": "running"},
                        {"siteId": "b", "ordinal": 0, "status": "running"}
                    ],
                    "nodes": [
                        {"siteId": "n1", "ordinal": 0, "status": "running"},
                        {"siteId": "n2", "ordinal": 0, "status": "queued"}
                    ],
                    "lastEventSequence": 4
                }
            ]}
        }));
        // 未知 run + 残缺 header：不出生，但容器 revision 跟上。
        assert!(state.apply_deltas(&json!([{
            "op": "workflowRun.updated",
            "runId": "run_2",
            "revision": 2,
            "run": {"runId": "run_2", "status": "running"}
        }])));
        assert!(state.workflow_run_live("run_2").is_none());
        assert_eq!(state.workflow_runs["revision"], json!(2));

        // 未知 run + 完整 header：出生时带 actors/nodes（缺省空表）。
        assert!(state.apply_deltas(&json!([{
            "op": "workflowRun.updated",
            "runId": "run_2",
            "revision": 3,
            "run": {
                "runId": "run_2",
                "status": "pending",
                "usage": {"spentTokens": 0, "nodesUsed": 0},
                "lastEventSequence": 0
            },
            "actors": [{"siteId": "b", "ordinal": 0, "status": "pending"}]
        }])));
        let born = state.workflow_run_live("run_2").expect("born");
        assert_eq!(born["nodes"], json!([]));
        assert_eq!(born["actors"][0]["siteId"], json!("b"));

        // 已有 run：header 按键替换 + cleared 删键 + 先删后 upsert（同键落在表尾）。
        assert!(state.apply_deltas(&json!([{
            "op": "workflowRun.updated",
            "runId": "run_1",
            "revision": 4,
            "run": {"status": "completed", "usage": {"spentTokens": 55, "nodesUsed": 3}},
            "cleared": ["error"],
            "removedActors": [{"siteId": "a", "ordinal": 0}],
            "removedNodes": [{"siteId": "n1", "ordinal": 0}],
            "actors": [
                {"siteId": "a", "ordinal": 0, "status": "settled"},
                {"siteId": "c", "ordinal": 1, "status": "running"}
            ],
            "nodes": [
                {"siteId": "n2", "ordinal": 0, "status": "settled"},
                {"siteId": "n1", "ordinal": 0, "status": "settled"}
            ]
        }])));
        let updated = state.workflow_run_live("run_1").expect("run_1");
        assert_eq!(updated["status"], json!("completed"));
        assert_eq!(updated["usage"]["spentTokens"], json!(55));
        assert!(updated.get("error").is_none());
        let actors = updated["actors"].as_array().expect("actors");
        // 未被删除的 b 留在原位；被删后重建的 a 落在表尾，新来的 c 追加其后。
        assert_eq!(actors.len(), 3);
        assert_eq!(actors[0]["siteId"], json!("b"));
        assert_eq!(actors[1]["siteId"], json!("a"));
        assert_eq!(actors[2]["siteId"], json!("c"));
        assert_eq!(actors[1]["status"], json!("settled"));
        let nodes = updated["nodes"].as_array().expect("nodes");
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0]["siteId"], json!("n2"));
        assert_eq!(nodes[1]["siteId"], json!("n1"));

        // workflowRun.removed：摘掉 run，未知 runId 只抬 revision。
        assert!(state.apply_deltas(&json!([{
            "op": "workflowRun.removed",
            "runId": "run_2",
            "revision": 5
        }])));
        assert!(state.workflow_run_live("run_2").is_none());
        assert_eq!(state.workflow_runs["revision"], json!(5));
        assert!(!state.apply_deltas(&json!([{
            "op": "workflowRun.removed",
            "runId": "missing",
            "revision": 5
        }])));
    }

    #[test]
    fn markdown_cache_rebuilds_only_dirty_rows_and_matches_fresh_render() {
        let mut state = ConversationState::default();
        let mut window = Vec::new();
        for row_id in 1..=300u64 {
            let kind = if row_id % 2 == 0 {
                "assistantText"
            } else {
                "userInput"
            };
            window.push(json!({
                "rowId": row_id,
                "kind": kind,
                "model": "test/model",
                "text": format!("row {row_id} {}", "x".repeat(120))
            }));
        }
        state.apply_snapshot(&json!({"rows": {"firstRowId": 1, "window": window}}));
        let initial = state.markdown();
        assert!(initial.contains("row 300"));
        assert_eq!(state.markdown_cache.borrow().row_render_count, 300);

        let before = state.markdown_cache.borrow().row_render_count;
        for index in 0..50 {
            let changed = state.apply_deltas(&json!([{
                "op": "row.delta",
                "rowId": 300,
                "path": "text",
                "append": format!("-{index}")
            }]));
            assert!(changed);
            let markdown = state.markdown();
            assert!(markdown.contains("row 300 x"));
        }
        let after = state.markdown_cache.borrow().row_render_count;
        assert_eq!(
            after - before,
            50,
            "只应重渲染被 row.delta 修改的最后一行，不得重建全部 300 行"
        );
        assert!(state.markdown().ends_with("-49"));

        let before = state.markdown_cache.borrow().row_render_count;
        assert!(state.apply_deltas(&json!([{
            "op": "row.appended",
            "row": {"rowId": 301, "kind": "assistantText", "model": "test/model", "text": "tail"}
        }])));
        assert!(state.markdown().ends_with("tail"));
        assert_eq!(state.markdown_cache.borrow().row_render_count - before, 1);

        // 中间行 upsert、尾部删除与 prepend 后，增量缓存结果应与全量重建一致。
        assert!(state.apply_deltas(&json!([
            {"op": "row.upserted", "row": {"rowId": 150, "kind": "assistantText", "model": "m2", "text": "updated middle"}},
            {"op": "row.removed", "fromRowId": 260}
        ])));
        assert!(state.prepend_rows(&json!({
            "rows": [{"rowId": 0, "kind": "userInput", "text": "older"}]
        })));
        let cached = state.markdown();
        assert!(cached.contains("updated middle"));
        assert!(cached.contains("older"));
        assert!(!cached.contains("row 300 x"));
        assert!(!cached.contains("tail"));

        let fresh = ConversationState {
            rows: state.rows.clone(),
            ..Default::default()
        };
        assert_eq!(cached, fresh.markdown());
        let snapshot_rows = fresh.markdown();
        assert_eq!(cached, snapshot_rows);
    }

    #[test]
    fn parses_row_session_sources_and_resolves_hints_without_leaking_ids() {
        assert!(read_row_session_source(&json!({})).is_none());
        let from_source = read_row_session_source(&json!({
            "source": {"kind": "session", "sessionId": "sess_source", "title": "旧标题"}
        }))
        .expect("source");
        assert_eq!(from_source.session_id, "sess_source");
        assert_eq!(from_source.title.as_deref(), Some("旧标题"));

        let from_origin = read_row_session_source(&json!({
            "originMeta": {"senderSessionId": "sess_mailbox", "senderLabel": "子会话"}
        }))
        .expect("originMeta");
        assert_eq!(from_origin.session_id, "sess_mailbox");
        assert_eq!(from_origin.title.as_deref(), Some("子会话"));
        assert!(
            read_row_session_source(&json!({"originMeta": {"senderSessionId": "   "}})).is_none()
        );

        let known = SessionSummary {
            id: "sess_source".to_owned(),
            title: "当前标题".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: 10,
        };
        let hint = resolve_session_source_hint(&from_source, &[known]);
        assert_eq!(hint.name, "当前标题");
        assert!(hint.navigable);

        let hint = resolve_session_source_hint(&from_source, &[]);
        assert_eq!(hint.name, "旧标题");
        assert!(!hint.navigable);

        let unknown = RowSessionSource {
            session_id: "sess_deleted".to_owned(),
            title: None,
        };
        let hint = resolve_session_source_hint(&unknown, &[]);
        assert_eq!(hint.name, UNKNOWN_SESSION_SOURCE_LABEL);
        assert!(!hint.navigable);
        assert!(!hint.name.contains("sess_deleted"));

        let target = session_link_target("sess/a b");
        assert_eq!(
            parse_session_link_target(&target).as_deref(),
            Some("sess/a b")
        );
        assert_eq!(
            parse_session_link_target("nibi-session://sess%2Fa%20b").as_deref(),
            Some("sess/a b")
        );
        assert!(parse_session_link_target("https://example.com").is_none());
    }

    #[test]
    fn renders_session_source_hints_and_refreshes_when_sessions_change() {
        let mut state = ConversationState::default();
        state.apply_snapshot(&json!({
            "rows": {
                "window": [{
                    "rowId": 1,
                    "kind": "userInput",
                    "origin": "realUser",
                    "text": "来自别处的消息",
                    "source": {"kind": "session", "sessionId": "sess_source", "title": "旧标题"}
                }]
            }
        }));
        let unreachable = state.markdown_with_sessions(&[]);
        assert!(unreachable.contains("来自会话 旧标题"), "{unreachable}");
        assert!(!unreachable.contains("nibi-session://"), "{unreachable}");

        let session = SessionSummary {
            id: "sess_source".to_owned(),
            title: "研究助手".to_owned(),
            phase: "completedSuccess".to_owned(),
            pending_kind: None,
            pending_tool: None,
            has_background_work: false,
            last_activity_at: 10,
        };
        let reachable = state.markdown_with_sessions(std::slice::from_ref(&session));
        assert!(
            reachable.contains("[来自会话 研究助手](nibi-session://sess_source)"),
            "{reachable}"
        );
        assert!(!reachable.contains("旧标题"), "{reachable}");

        let mut renamed = session.clone();
        renamed.title = "新名字]".to_owned();
        let refreshed = state.markdown_with_sessions(&[renamed]);
        assert!(
            refreshed.contains("[来自会话 新名字\\]](nibi-session://sess_source)"),
            "{refreshed}"
        );
    }

    #[test]
    fn long_session_streaming_benchmark_stays_incremental() {
        use std::time::{Duration, Instant};

        let mut state = ConversationState::default();
        let mut window = Vec::new();
        for row_id in 1..=2000u64 {
            let kind = if row_id % 2 == 0 {
                "assistantText"
            } else {
                "userInput"
            };
            window.push(json!({
                "rowId": row_id,
                "kind": kind,
                "model": "bench/model",
                "text": format!("row {row_id} {}", "x".repeat(120))
            }));
        }
        state.apply_snapshot(&json!({"rows": {"firstRowId": 1, "window": window}}));
        let snapshot_started = Instant::now();
        let initial = state.markdown();
        let snapshot_elapsed = snapshot_started.elapsed();
        assert!(initial.contains("row 2000"));
        let before = state.markdown_cache.borrow().row_render_count;

        let stream_started = Instant::now();
        for index in 0..500 {
            assert!(state.apply_deltas(&json!([{
                "op": "row.delta",
                "rowId": 2000,
                "path": "text",
                "append": format!("-tok{index}")
            }])));
            let markdown = state.markdown_text();
            assert!(markdown.ends_with(&format!("-tok{index}")));
        }
        let stream_elapsed = stream_started.elapsed();
        let renders = state.markdown_cache.borrow().row_render_count - before;
        println!(
            "markdown benchmark: snapshot={snapshot_elapsed:?} stream_500_deltas={stream_elapsed:?} row_renders={renders}"
        );
        assert_eq!(renders, 500);
        assert!(
            stream_elapsed < Duration::from_secs(5),
            "500 streaming deltas over 2000 rows should stay under 5s, took {stream_elapsed:?}"
        );
    }
}
