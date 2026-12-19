//! 工作流面板：已保存工作流目录（`workflows/list`）与运行历史（`workflows/runs`）。

use serde_json::Value;

use crate::model::format_attachment_bytes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorkflowScope {
    #[default]
    Project,
    Global,
}

impl WorkflowScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "项目",
            Self::Global => "全局",
        }
    }

    pub fn param(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Global => "global",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Project => Self::Global,
            Self::Global => Self::Project,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedWorkflowEntry {
    pub name: String,
    pub description: String,
    pub when_to_use: Option<String>,
    pub scope: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidWorkflowEntry {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowList {
    pub workflows: Vec<SavedWorkflowEntry>,
    pub invalid: Vec<InvalidWorkflowEntry>,
    pub dir: String,
}

pub fn parse_workflow_list(value: &Value) -> WorkflowList {
    let workflows = value["workflows"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item["name"].as_str()?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    Some(SavedWorkflowEntry {
                        name: name.to_owned(),
                        description: item["description"]
                            .as_str()
                            .unwrap_or_default()
                            .trim()
                            .to_owned(),
                        when_to_use: item["whenToUse"]
                            .as_str()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .map(str::to_owned),
                        scope: item["scope"].as_str().unwrap_or_default().to_owned(),
                        path: item["path"].as_str().unwrap_or_default().to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let invalid = value["invalid"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let path = item["path"].as_str()?.trim();
                    if path.is_empty() {
                        return None;
                    }
                    Some(InvalidWorkflowEntry {
                        path: path.to_owned(),
                        reason: item["reason"].as_str().unwrap_or_default().to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    WorkflowList {
        workflows,
        invalid,
        dir: value["dir"].as_str().unwrap_or_default().trim().to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunEntry {
    pub run_id: String,
    pub name: Option<String>,
    pub status: String,
    pub stop_reason: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub spent_tokens: u64,
    pub parent_session_id: Option<String>,
    pub artifact_count: u64,
    pub cwd: Option<String>,
}

impl WorkflowRunEntry {
    pub fn title(&self) -> &str {
        self.name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(self.run_id.as_str())
    }

    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "pending" => "排队中",
            "running" => "运行中",
            "completed" => "已完成",
            "errored" => "出错",
            "stopped" => "已停止",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }

    pub fn stop_label(&self) -> Option<&str> {
        let reason = self.stop_reason.as_deref()?;
        Some(match reason {
            "user" => "用户停止",
            "model" => "模型停止",
            "provider" => "接口错误",
            "interrupted" => "被中断",
            "superseded" => "被替代",
            other => other,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowRuns {
    pub runs: Vec<WorkflowRunEntry>,
    pub truncated: bool,
}

pub fn parse_workflow_runs(value: &Value) -> WorkflowRuns {
    let runs = value["runs"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let run_id = item["runId"].as_str()?.trim();
                    if run_id.is_empty() {
                        return None;
                    }
                    Some(WorkflowRunEntry {
                        run_id: run_id.to_owned(),
                        name: item["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned),
                        status: item["status"].as_str().unwrap_or_default().to_owned(),
                        stop_reason: item["stopReason"]
                            .as_str()
                            .filter(|reason| !reason.is_empty())
                            .map(str::to_owned),
                        created_at: item["createdAt"].as_u64().unwrap_or(0),
                        updated_at: item["updatedAt"].as_u64().unwrap_or(0),
                        spent_tokens: item["spentTokens"].as_u64().unwrap_or(0),
                        parent_session_id: item["parentSessionId"]
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned),
                        artifact_count: item["artifacts"]
                            .as_array()
                            .map(|items| items.len() as u64)
                            .unwrap_or(0),
                        cwd: item["cwd"]
                            .as_str()
                            .filter(|cwd| !cwd.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    WorkflowRuns {
        runs,
        truncated: value["truncated"].as_bool() == Some(true),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunEvent {
    pub sequence: u64,
    pub event_type: String,
    pub payload_preview: String,
    pub payload_truncated: bool,
}

impl WorkflowRunEvent {
    pub fn label(&self) -> String {
        format!("#{} · {}", self.sequence, self.event_type)
    }

    pub fn payload_label(&self) -> String {
        if self.payload_truncated {
            format!("{}…（已截断）", self.payload_preview)
        } else {
            self.payload_preview.clone()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowRunEvents {
    pub events: Vec<WorkflowRunEvent>,
    pub has_more: bool,
}

fn event_payload_preview(payload: &Value, truncated: bool) -> (String, bool) {
    let raw = match payload {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    };
    if raw.chars().count() > 300 {
        let preview: String = raw.chars().take(300).collect();
        (preview, true)
    } else {
        (raw, truncated)
    }
}

pub fn parse_workflow_run_events(value: &Value) -> WorkflowRunEvents {
    let events = value["events"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let sequence = item["sequence"].as_u64()?;
                    let event_type = item["type"].as_str()?.trim();
                    if event_type.is_empty() {
                        return None;
                    }
                    let (payload_preview, payload_truncated) = event_payload_preview(
                        &item["payload"],
                        item["truncated"].as_bool() == Some(true),
                    );
                    Some(WorkflowRunEvent {
                        sequence,
                        event_type: event_type.to_owned(),
                        payload_preview,
                        payload_truncated,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    WorkflowRunEvents {
        events,
        has_more: value["hasMore"].as_bool() == Some(true),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowArtifactVersion {
    pub version: u64,
    pub title: Option<String>,
    pub content_type: Option<String>,
    pub bytes: Option<u64>,
    pub source_path: Option<String>,
    pub published_at: u64,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowArtifact {
    pub id: String,
    pub kind: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub content_type: Option<String>,
    pub source_path: Option<String>,
    pub version: u64,
    pub item_count: u64,
    pub primary: bool,
    pub spec: Option<Value>,
    pub versions: Vec<WorkflowArtifactVersion>,
}

impl WorkflowArtifact {
    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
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

    pub fn display_title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(self.id.as_str())
    }

    pub fn latest_bytes(&self) -> Option<u64> {
        self.versions
            .iter()
            .find(|version| version.version == self.version)
            .and_then(|version| version.bytes)
            .or_else(|| self.versions.last().and_then(|version| version.bytes))
    }

    pub fn meta_label(&self) -> String {
        let mut parts = vec![self.kind_label().to_owned(), format!("v{}", self.version)];
        if self.item_count > 0 {
            parts.push(format!("{} 条数据", self.item_count));
        }
        if let Some(bytes) = self.latest_bytes() {
            parts.push(format_attachment_bytes(bytes));
        }
        if self.versions.len() > 1 {
            parts.push(format!("{} 个版本", self.versions.len()));
        }
        if self.primary {
            parts.push("交付物".to_owned());
        }
        parts.join(" · ")
    }
}

fn optional_trimmed(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_artifact_version(value: &Value) -> Option<WorkflowArtifactVersion> {
    let version = value["version"].as_u64()?;
    if version == 0 {
        return None;
    }
    Some(WorkflowArtifactVersion {
        version,
        title: optional_trimmed(&value["title"]),
        content_type: optional_trimmed(&value["contentType"]),
        bytes: value["bytes"].as_u64(),
        source_path: optional_trimmed(&value["sourcePath"]),
        published_at: value["publishedAt"].as_u64().unwrap_or(0),
        primary: value["primary"].as_bool() == Some(true),
    })
}

pub fn parse_workflow_artifacts(value: &Value) -> Vec<WorkflowArtifact> {
    value["artifacts"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item["id"].as_str()?.trim();
                    let version = item["version"].as_u64()?;
                    if id.is_empty() || version == 0 {
                        return None;
                    }
                    let kind = item["kind"].as_str().unwrap_or_default().trim();
                    if kind.is_empty() {
                        return None;
                    }
                    let versions = item["versions"]
                        .as_array()
                        .map(|versions| {
                            versions.iter().filter_map(parse_artifact_version).collect()
                        })
                        .unwrap_or_default();
                    Some(WorkflowArtifact {
                        id: id.to_owned(),
                        kind: kind.to_owned(),
                        title: optional_trimmed(&item["title"]),
                        description: optional_trimmed(&item["description"]),
                        content_type: optional_trimmed(&item["contentType"]),
                        source_path: optional_trimmed(&item["sourcePath"]),
                        version,
                        item_count: item["itemCount"].as_u64().unwrap_or(0),
                        primary: item["primary"].as_bool() == Some(true),
                        spec: item.get("spec").filter(|spec| !spec.is_null()).cloned(),
                        versions,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowWorkspaceError {
    pub code: String,
    pub message: String,
}

impl WorkflowWorkspaceError {
    pub fn label(&self) -> String {
        if self.message.trim().is_empty() {
            self.code.clone()
        } else if self.code.trim().is_empty() {
            self.message.clone()
        } else {
            format!("{}：{}", self.code, self.message)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowWorkspaceSummary {
    pub result_bytes: u64,
    pub result_count: Option<u64>,
    pub exit_code: Option<i64>,
    pub stdout_bytes: Option<u64>,
    pub stderr_bytes: Option<u64>,
}

impl WorkflowWorkspaceSummary {
    pub fn label(&self) -> String {
        let mut parts = vec![format_attachment_bytes(self.result_bytes)];
        if let Some(count) = self.result_count {
            parts.push(format!("{count} 项"));
        }
        if let Some(exit_code) = self.exit_code {
            parts.push(format!("退出码 {exit_code}"));
        }
        if let Some(stdout_bytes) = self.stdout_bytes {
            parts.push(format!("stdout {}", format_attachment_bytes(stdout_bytes)));
        }
        if let Some(stderr_bytes) = self.stderr_bytes {
            parts.push(format!("stderr {}", format_attachment_bytes(stderr_bytes)));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowWorkspaceNode {
    pub site_id: String,
    pub ordinal: u64,
    pub kind: String,
    pub op: Option<String>,
    pub args: Option<Vec<Value>>,
    pub input_truncated: bool,
    pub status: String,
    pub error: Option<WorkflowWorkspaceError>,
    pub summary: Option<WorkflowWorkspaceSummary>,
    pub created_at: u64,
    pub updated_at: u64,
}

pub fn workspace_status_label(status: &str) -> &str {
    match status {
        "running" => "运行中",
        "completed" => "已完成",
        "failed" => "失败",
        other if !other.is_empty() => other,
        _ => "未知",
    }
}

impl WorkflowWorkspaceNode {
    pub fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "world-read" => "脚本读取",
            "world-run" => "脚本执行",
            other if !other.is_empty() => other,
            _ => "脚本步骤",
        }
    }

    pub fn display_title(&self) -> String {
        self.op
            .as_deref()
            .filter(|op| !op.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.kind_label().to_owned())
    }

    pub fn node_ref(&self) -> String {
        format!("{}@{}", self.site_id, self.ordinal)
    }

    pub fn status_label(&self) -> &str {
        workspace_status_label(&self.status)
    }

    pub fn args_label(&self) -> String {
        let Some(args) = &self.args else {
            return String::new();
        };
        let mut parts = Vec::new();
        for arg in args {
            let raw = match arg {
                Value::String(text) => text.clone(),
                other => serde_json::to_string(other).unwrap_or_default(),
            };
            if raw.chars().count() > 120 {
                let preview: String = raw.chars().take(120).collect();
                parts.push(format!("{preview}…"));
            } else {
                parts.push(raw);
            }
        }
        let mut label = parts.join(" ");
        if self.input_truncated {
            if !label.is_empty() {
                label.push(' ');
            }
            label.push_str("…（参数已截断）");
        }
        label
    }

    pub fn duration_label(&self) -> Option<String> {
        if self.updated_at <= self.created_at || self.created_at == 0 {
            return None;
        }
        let millis = self.updated_at.saturating_sub(self.created_at);
        if millis < 1_000 {
            Some(format!("{millis} ms"))
        } else {
            Some(format!("{:.1} 秒", millis as f64 / 1_000.0))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkflowRunWorkspace {
    pub nodes: Vec<WorkflowWorkspaceNode>,
    pub truncated: bool,
}

fn parse_workspace_error(value: &Value) -> Option<WorkflowWorkspaceError> {
    let code = optional_trimmed(&value["code"])?;
    let message = value["message"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(WorkflowWorkspaceError { code, message })
}

fn parse_workspace_summary(value: &Value) -> Option<WorkflowWorkspaceSummary> {
    let result_bytes = value["resultBytes"].as_u64()?;
    Some(WorkflowWorkspaceSummary {
        result_bytes,
        result_count: value["resultCount"].as_u64(),
        exit_code: value["exitCode"].as_i64(),
        stdout_bytes: value["stdoutBytes"].as_u64(),
        stderr_bytes: value["stderrBytes"].as_u64(),
    })
}

pub fn parse_workflow_run_workspace(value: &Value) -> WorkflowRunWorkspace {
    let nodes = value["nodes"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let site_id = item["siteId"].as_str()?.trim();
                    if site_id.is_empty() || site_id.len() > 64 {
                        return None;
                    }
                    let ordinal = item["ordinal"].as_u64()?;
                    let kind = item["kind"].as_str()?.trim();
                    let status = item["status"].as_str()?.trim();
                    if kind.is_empty() || status.is_empty() {
                        return None;
                    }
                    let args = item["args"].as_array().map(|args| args.to_vec());
                    Some(WorkflowWorkspaceNode {
                        site_id: site_id.to_owned(),
                        ordinal,
                        kind: kind.to_owned(),
                        op: optional_trimmed(&item["op"]),
                        args,
                        input_truncated: item["inputTruncated"].as_bool() == Some(true),
                        status: status.to_owned(),
                        error: parse_workspace_error(&item["error"]),
                        summary: parse_workspace_summary(&item["summary"]),
                        created_at: item["createdAt"].as_u64().unwrap_or(0),
                        updated_at: item["updatedAt"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    WorkflowRunWorkspace {
        nodes,
        truncated: value["truncated"].as_bool() == Some(true),
    }
}

pub const MAX_NODE_RESULT_CHARS: usize = 4_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkflowNodeResult {
    pub status: String,
    pub result: Option<Value>,
    pub error: Option<WorkflowWorkspaceError>,
    pub truncated: bool,
    pub total_bytes: u64,
}

impl WorkflowNodeResult {
    pub fn status_label(&self) -> &str {
        workspace_status_label(&self.status)
    }

    pub fn body_text(&self) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.label());
        }
        let result = self.result.as_ref()?;
        let raw = match result {
            Value::String(text) => text.clone(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        };
        if raw.chars().count() > MAX_NODE_RESULT_CHARS {
            let preview: String = raw.chars().take(MAX_NODE_RESULT_CHARS).collect();
            Some(format!(
                "{preview}\n…（正文较长，仅显示前 {MAX_NODE_RESULT_CHARS} 字符）"
            ))
        } else {
            Some(raw)
        }
    }

    pub fn footer_label(&self) -> String {
        let mut label = format_attachment_bytes(self.total_bytes);
        if self.truncated {
            label.push_str(" · 内核按上限截断");
        } else {
            label.push_str(" · 完整正文");
        }
        label
    }
}

pub fn parse_workflow_node_result(value: &Value) -> WorkflowNodeResult {
    let result = value
        .get("result")
        .filter(|result| !result.is_null())
        .cloned();
    WorkflowNodeResult {
        status: value["status"]
            .as_str()
            .map(str::trim)
            .filter(|status| !status.is_empty())
            .unwrap_or("unknown")
            .to_owned(),
        result,
        error: parse_workspace_error(&value["error"]),
        truncated: value["truncated"].as_bool() == Some(true),
        total_bytes: value["totalBytes"].as_u64().unwrap_or(0),
    }
}

pub fn format_relative_time(timestamp_ms: u64, now_ms: u64) -> String {
    if timestamp_ms == 0 {
        return "未知时间".to_owned();
    }
    if now_ms <= timestamp_ms {
        return "刚刚".to_owned();
    }
    let seconds = (now_ms - timestamp_ms) / 1_000;
    if seconds < 60 {
        "刚刚".to_owned()
    } else if seconds < 3_600 {
        format!("{} 分钟前", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} 小时前", seconds / 3_600)
    } else {
        format!("{} 天前", seconds / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_NODE_RESULT_CHARS, WorkflowScope, format_relative_time, parse_workflow_artifacts,
        parse_workflow_list, parse_workflow_node_result, parse_workflow_run_events,
        parse_workflow_run_workspace, parse_workflow_runs,
    };
    use serde_json::json;

    #[test]
    fn parses_saved_workflows_and_invalid_entries() {
        let list = parse_workflow_list(&json!({
            "dir": "/ws/.nibi/workflows",
            "workflows": [
                {
                    "name": "review",
                    "description": "代码审查",
                    "whenToUse": "提交前",
                    "scope": "project",
                    "path": "/ws/.nibi/workflows/review.md"
                },
                {"name": "  ", "description": "空名"},
                {"name": "minimal", "description": ""}
            ],
            "invalid": [
                {"path": "/ws/.nibi/workflows/broken.md", "reason": "bad frontmatter"},
                {"path": ""}
            ]
        }));
        assert_eq!(list.dir, "/ws/.nibi/workflows");
        assert_eq!(list.workflows.len(), 2);
        assert_eq!(list.workflows[0].name, "review");
        assert_eq!(list.workflows[0].when_to_use.as_deref(), Some("提交前"));
        assert_eq!(list.workflows[1].description, "");
        assert_eq!(list.invalid.len(), 1);
        assert_eq!(list.invalid[0].reason, "bad frontmatter");
        assert!(parse_workflow_list(&json!({})).workflows.is_empty());
        assert_eq!(WorkflowScope::Project.next(), WorkflowScope::Global);
        assert_eq!(WorkflowScope::Global.param(), "global");
    }

    #[test]
    fn parses_workflow_runs_and_relative_time() {
        let runs = parse_workflow_runs(&json!({
            "truncated": true,
            "runs": [
                {
                    "runId": "run_1",
                    "name": "数据分析",
                    "status": "completed",
                    "createdAt": 1000,
                    "updatedAt": 2000,
                    "spentTokens": 1200,
                    "parentSessionId": "sess_1",
                    "artifacts": [{"id": "a1"}, {"id": "a2"}],
                    "cwd": "/ws"
                },
                {
                    "runId": "run_2",
                    "status": "stopped",
                    "stopReason": "user",
                    "createdAt": 500,
                    "updatedAt": 900
                },
                {"runId": ""}
            ]
        }));
        assert!(runs.truncated);
        assert_eq!(runs.runs.len(), 2);
        assert_eq!(runs.runs[0].title(), "数据分析");
        assert_eq!(runs.runs[0].status_label(), "已完成");
        assert_eq!(runs.runs[0].artifact_count, 2);
        assert_eq!(runs.runs[0].parent_session_id.as_deref(), Some("sess_1"));
        assert_eq!(runs.runs[1].title(), "run_2");
        assert_eq!(runs.runs[1].status_label(), "已停止");
        assert_eq!(runs.runs[1].stop_label(), Some("用户停止"));
        assert!(parse_workflow_runs(&json!({})).runs.is_empty());

        let now = 1_000_000_000;
        assert_eq!(format_relative_time(0, now), "未知时间");
        assert_eq!(format_relative_time(now - 500, now), "刚刚");
        assert_eq!(format_relative_time(now - 5 * 60_000, now), "5 分钟前");
        assert_eq!(format_relative_time(now - 2 * 3_600_000, now), "2 小时前");
        assert_eq!(format_relative_time(now - 3 * 86_400_000, now), "3 天前");
    }

    #[test]
    fn parses_workflow_run_events_and_truncates_payload_preview() {
        let long_payload = json!({"kind": "report", "text": "x".repeat(400)});
        let page = parse_workflow_run_events(&json!({
            "hasMore": true,
            "events": [
                {"sequence": 1, "type": "run.started", "payload": {"node": "a"}},
                {"sequence": 2, "type": "node.output", "payload": long_payload, "truncated": true},
                {"sequence": 3, "type": "  ", "payload": {}},
                {"type": "missing-sequence"}
            ]
        }));
        assert!(page.has_more);
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.events[0].label(), "#1 · run.started");
        assert_eq!(page.events[0].payload_label(), "{\"node\":\"a\"}");
        assert!(page.events[1].payload_truncated);
        assert_eq!(page.events[1].payload_preview.chars().count(), 300);
        assert!(page.events[1].payload_label().ends_with("…（已截断）"));
        assert!(parse_workflow_run_events(&json!({})).events.is_empty());
    }

    #[test]
    fn parses_workflow_artifacts_with_versions_and_meta() {
        let artifacts = parse_workflow_artifacts(&json!({
            "artifacts": [
                {
                    "id": "report_1",
                    "kind": "markdown",
                    "title": "结论报告",
                    "description": "最终结论",
                    "contentType": "text/markdown",
                    "version": 2,
                    "itemCount": 0,
                    "primary": true,
                    "versions": [
                        {"version": 1, "bytes": 100, "publishedAt": 10},
                        {"version": 2, "bytes": 2048, "publishedAt": 20, "primary": true}
                    ]
                },
                {
                    "id": "chart_1",
                    "kind": "chart",
                    "version": 1,
                    "itemCount": 12,
                    "versions": [{"version": 1, "publishedAt": 5}]
                },
                {"id": "", "kind": "file", "version": 1},
                {"id": "bad_kind", "kind": " ", "version": 1}
            ]
        }));
        assert_eq!(artifacts.len(), 2);
        assert_eq!(artifacts[0].display_title(), "结论报告");
        assert_eq!(artifacts[0].kind_label(), "Markdown");
        assert_eq!(artifacts[0].latest_bytes(), Some(2048));
        assert_eq!(
            artifacts[0].meta_label(),
            "Markdown · v2 · 2 KB · 2 个版本 · 交付物"
        );
        assert_eq!(artifacts[0].versions[1].published_at, 20);
        assert!(artifacts[0].versions[1].primary);
        assert_eq!(artifacts[1].display_title(), "chart_1");
        assert_eq!(artifacts[1].kind_label(), "图表");
        assert_eq!(artifacts[1].meta_label(), "图表 · v1 · 12 条数据");
        assert!(parse_workflow_artifacts(&json!({})).is_empty());
    }

    #[test]
    fn parses_workspace_nodes_summaries_and_args() {
        let workspace = parse_workflow_run_workspace(&json!({
            "truncated": true,
            "nodes": [
                {
                    "siteId": "gather",
                    "ordinal": 0,
                    "kind": "world-read",
                    "op": "files.read",
                    "args": ["a.md", {"recursive": true}],
                    "status": "completed",
                    "summary": {"resultBytes": 2048, "resultCount": 2},
                    "createdAt": 1000,
                    "updatedAt": 2500
                },
                {
                    "siteId": "run",
                    "ordinal": 3,
                    "kind": "world-run",
                    "status": "failed",
                    "error": {"code": "exit_nonzero", "message": "命令失败"},
                    "summary": {
                        "resultBytes": 512,
                        "exitCode": 2,
                        "stdoutBytes": 128,
                        "stderrBytes": 384
                    },
                    "createdAt": 3000,
                    "updatedAt": 3450
                },
                {"siteId": "", "ordinal": 0, "kind": "world-read", "status": "failed"},
                {"siteId": "missing-status", "ordinal": 0, "kind": "world-read"}
            ]
        }));
        assert!(workspace.truncated);
        assert_eq!(workspace.nodes.len(), 2);
        let read_node = &workspace.nodes[0];
        assert_eq!(read_node.kind_label(), "脚本读取");
        assert_eq!(read_node.display_title(), "files.read");
        assert_eq!(read_node.node_ref(), "gather@0");
        assert_eq!(read_node.status_label(), "已完成");
        assert_eq!(read_node.args_label(), "a.md {\"recursive\":true}");
        assert_eq!(read_node.duration_label().as_deref(), Some("1.5 秒"));
        assert_eq!(
            read_node.summary.as_ref().map(|summary| summary.label()),
            Some("2 KB · 2 项".to_owned())
        );
        let run_node = &workspace.nodes[1];
        assert_eq!(run_node.display_title(), "脚本执行");
        assert_eq!(run_node.status_label(), "失败");
        assert_eq!(
            run_node.error.as_ref().map(|error| error.label()),
            Some("exit_nonzero：命令失败".to_owned())
        );
        assert_eq!(
            run_node.summary.as_ref().map(|summary| summary.label()),
            Some("512 B · 退出码 2 · stdout 128 B · stderr 384 B".to_owned())
        );
        assert_eq!(run_node.duration_label().as_deref(), Some("450 ms"));
        assert!(parse_workflow_run_workspace(&json!({})).nodes.is_empty());
    }

    #[test]
    fn parses_workspace_node_results_with_bounds() {
        let completed = parse_workflow_node_result(&json!({
            "status": "completed",
            "result": {"rows": [1, 2, 3]},
            "truncated": true,
            "totalBytes": 40960
        }));
        assert_eq!(completed.status_label(), "已完成");
        assert_eq!(completed.footer_label(), "40 KB · 内核按上限截断");
        let body = completed.body_text().expect("body");
        assert!(body.contains("\"rows\""));
        assert!(body.contains("1,"));

        let text = parse_workflow_node_result(&json!({
            "status": "completed",
            "result": "plain output",
            "truncated": false,
            "totalBytes": 12
        }));
        assert_eq!(text.body_text().as_deref(), Some("plain output"));
        assert_eq!(text.footer_label(), "12 B · 完整正文");

        let failed = parse_workflow_node_result(&json!({
            "status": "failed",
            "error": {"code": "missing_file", "message": "文件不存在"},
            "truncated": false,
            "totalBytes": 0
        }));
        assert_eq!(failed.status_label(), "失败");
        assert_eq!(
            failed.body_text().as_deref(),
            Some("missing_file：文件不存在")
        );

        let long = parse_workflow_node_result(&json!({
            "status": "completed",
            "result": "x".repeat(MAX_NODE_RESULT_CHARS + 50),
            "truncated": false,
            "totalBytes": 4050
        }));
        let long_body = long.body_text().expect("long body");
        assert!(long_body.contains("仅显示前"));
        assert!(long_body.chars().count() > MAX_NODE_RESULT_CHARS);
        assert!(parse_workflow_node_result(&json!({})).body_text().is_none());
    }
}
