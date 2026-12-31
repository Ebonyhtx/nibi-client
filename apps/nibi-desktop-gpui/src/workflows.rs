//! 工作流面板：已保存工作流目录（`workflows/list`）与运行历史（`workflows/runs`）。

use std::collections::BTreeMap;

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
        workflow_run_status_label(&self.status)
    }

    pub fn stop_label(&self) -> Option<&str> {
        let reason = self.stop_reason.as_deref()?;
        Some(workflow_stop_reason_label(reason))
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

pub fn workflow_failure_label(reason: &str) -> &str {
    match reason {
        "invalid_name" => "工作流名称无效",
        "not_found" => "未找到该工作流",
        "parse_error" => "工作流解析失败",
        "read_error" => "读取工作流失败",
        "target_exists" => "目标位置已有同名工作流",
        "run_not_found" => "未找到该运行",
        "script_missing" => "该运行没有保存脚本",
        "compile_failed" => "工作流编译失败",
        "write_error" => "写入工作流失败",
        other if !other.is_empty() => other,
        _ => "工作流操作失败",
    }
}

pub fn workflow_failure_message(reason: &str, detail: Option<&str>) -> String {
    let label = workflow_failure_label(reason);
    match detail.map(str::trim).filter(|detail| !detail.is_empty()) {
        Some(detail) => format!("{label}：{detail}"),
        None => label.to_owned(),
    }
}

pub fn check_workflow_ok(value: &Value) -> Result<(), String> {
    if value["ok"].as_bool() == Some(true) {
        return Ok(());
    }
    let reason = value["reason"].as_str().unwrap_or_default();
    let detail = value["detail"].as_str();
    Err(workflow_failure_message(reason, detail))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedWorkflowArgType {
    String,
    Number,
    Boolean,
    Json,
}

impl SavedWorkflowArgType {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "string" => Some(Self::String),
            "number" => Some(Self::Number),
            "boolean" => Some(Self::Boolean),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedWorkflowArgDecl {
    pub arg_type: SavedWorkflowArgType,
    pub description: Option<String>,
    pub required: bool,
    pub default: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedWorkflowMeta {
    pub description: String,
    pub when_to_use: Option<String>,
    pub args: BTreeMap<String, SavedWorkflowArgDecl>,
}

impl SavedWorkflowMeta {
    pub fn to_json(&self) -> Value {
        let mut meta = serde_json::Map::new();
        meta.insert(
            "description".to_owned(),
            Value::String(self.description.trim().to_owned()),
        );
        if let Some(when_to_use) = self
            .when_to_use
            .as_deref()
            .map(str::trim)
            .filter(|when| !when.is_empty())
        {
            meta.insert(
                "whenToUse".to_owned(),
                Value::String(when_to_use.to_owned()),
            );
        }
        if !self.args.is_empty() {
            let mut args = serde_json::Map::new();
            for (name, decl) in &self.args {
                let mut entry = serde_json::Map::new();
                entry.insert(
                    "type".to_owned(),
                    Value::String(decl.arg_type.label().to_owned()),
                );
                if let Some(description) = &decl.description {
                    entry.insert("description".to_owned(), Value::String(description.clone()));
                }
                if decl.required {
                    entry.insert("required".to_owned(), Value::Bool(true));
                }
                if let Some(default) = &decl.default {
                    entry.insert("default".to_owned(), default.clone());
                }
                args.insert(name.clone(), Value::Object(entry));
            }
            meta.insert("args".to_owned(), Value::Object(args));
        }
        Value::Object(meta)
    }
}

pub fn parse_saved_workflow_meta(value: &Value) -> Result<SavedWorkflowMeta, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "工作流元数据不是对象".to_owned())?;
    let description = object
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let when_to_use = object
        .get("whenToUse")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|when| !when.is_empty())
        .map(str::to_owned);
    let mut args = BTreeMap::new();
    if let Some(entries) = object.get("args").and_then(Value::as_object) {
        for (name, decl) in entries {
            let Some(type_name) = decl.get("type").and_then(Value::as_str) else {
                continue;
            };
            let Some(arg_type) = SavedWorkflowArgType::parse(type_name) else {
                continue;
            };
            args.insert(
                name.clone(),
                SavedWorkflowArgDecl {
                    arg_type,
                    description: decl
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    required: decl.get("required").and_then(Value::as_bool) == Some(true),
                    default: decl
                        .get("default")
                        .filter(|value| !value.is_null())
                        .cloned(),
                },
            );
        }
    }
    Ok(SavedWorkflowMeta {
        description,
        when_to_use,
        args,
    })
}

pub fn saved_workflow_args_to_json(args: &BTreeMap<String, SavedWorkflowArgDecl>) -> Value {
    let meta = SavedWorkflowMeta {
        description: "args".to_owned(),
        when_to_use: None,
        args: args.clone(),
    };
    meta.to_json()
        .get("args")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()))
}

pub fn parse_saved_workflow_args_json(
    value: &Value,
) -> Result<BTreeMap<String, SavedWorkflowArgDecl>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "实参声明必须是 JSON 对象".to_owned())?;
    let mut args = BTreeMap::new();
    for (name, declaration) in object {
        if name.trim().is_empty() {
            return Err("实参名称不能为空".to_owned());
        }
        let declaration = declaration
            .as_object()
            .ok_or_else(|| format!("实参 {name} 的声明必须是对象"))?;
        for key in declaration.keys() {
            if !matches!(
                key.as_str(),
                "type" | "description" | "required" | "default"
            ) {
                return Err(format!("实参 {name} 含未知字段 {key}"));
            }
        }
        let type_name = declaration
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("实参 {name} 缺少 type"))?;
        let arg_type = SavedWorkflowArgType::parse(type_name).ok_or_else(|| {
            format!("实参 {name} 的 type 必须是 string / number / boolean / json")
        })?;
        let description = match declaration.get("description") {
            None => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(format!("实参 {name} 的 description 必须是字符串")),
        };
        let required = match declaration.get("required") {
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err(format!("实参 {name} 的 required 必须是布尔值")),
        };
        let default = declaration
            .get("default")
            .filter(|value| !value.is_null())
            .cloned();
        args.insert(
            name.clone(),
            SavedWorkflowArgDecl {
                arg_type,
                description,
                required,
                default,
            },
        );
    }
    Ok(args)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedWorkflowDetail {
    pub name: String,
    pub path: String,
    pub scope: String,
    pub meta: SavedWorkflowMeta,
    pub script: String,
}

pub fn parse_saved_workflow_detail(value: &Value) -> Result<SavedWorkflowDetail, String> {
    check_workflow_ok(value)?;
    let name = value["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "工作流详情缺少名称".to_owned())?
        .to_owned();
    let meta = parse_saved_workflow_meta(&value["meta"])?;
    Ok(SavedWorkflowDetail {
        name,
        path: value["path"].as_str().unwrap_or_default().trim().to_owned(),
        scope: value["scope"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        meta,
        script: value["script"].as_str().unwrap_or_default().to_owned(),
    })
}

pub fn format_saved_workflow_arg_value(
    arg_type: SavedWorkflowArgType,
    value: Option<&Value>,
) -> String {
    let Some(value) = value else {
        return if arg_type == SavedWorkflowArgType::Boolean {
            "false".to_owned()
        } else {
            String::new()
        };
    };
    match arg_type {
        SavedWorkflowArgType::String => match value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string(other).unwrap_or_default(),
        },
        SavedWorkflowArgType::Number => match value {
            Value::Number(number) => number.to_string(),
            Value::String(text) => text.clone(),
            other => other.to_string(),
        },
        SavedWorkflowArgType::Boolean => {
            if value.as_bool() == Some(true) {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        SavedWorkflowArgType::Json => match value {
            Value::String(text) => serde_json::to_string(text).unwrap_or_default(),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedWorkflowArgField {
    pub name: String,
    pub arg_type: SavedWorkflowArgType,
    pub description: Option<String>,
    pub required: bool,
    pub has_default: bool,
    pub value: String,
}

pub fn build_saved_workflow_arg_fields(
    meta: &SavedWorkflowMeta,
    initial_args: Option<&Value>,
) -> Vec<SavedWorkflowArgField> {
    meta.args
        .iter()
        .map(|(name, decl)| {
            let initial = initial_args
                .and_then(Value::as_object)
                .and_then(|args| args.get(name));
            let chosen = initial.or(decl.default.as_ref());
            SavedWorkflowArgField {
                name: name.clone(),
                arg_type: decl.arg_type,
                description: decl.description.clone(),
                required: decl.required,
                has_default: decl.default.is_some(),
                value: format_saved_workflow_arg_value(decl.arg_type, chosen),
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedWorkflowArgError {
    Required,
    InvalidNumber,
    InvalidJson,
}

impl SavedWorkflowArgError {
    pub fn label(self) -> &'static str {
        match self {
            Self::Required => "必填实参不能为空",
            Self::InvalidNumber => "不是有效数字",
            Self::InvalidJson => "不是有效 JSON",
        }
    }
}

pub fn collect_saved_workflow_args(
    fields: &[SavedWorkflowArgField],
) -> Result<Value, BTreeMap<String, SavedWorkflowArgError>> {
    let mut args = serde_json::Map::new();
    let mut errors = BTreeMap::new();
    for field in fields {
        if field.arg_type == SavedWorkflowArgType::Boolean {
            args.insert(field.name.clone(), Value::Bool(field.value == "true"));
            continue;
        }
        if field.value.trim().is_empty() {
            if field.required && !field.has_default {
                errors.insert(field.name.clone(), SavedWorkflowArgError::Required);
            }
            continue;
        }
        let parsed = match field.arg_type {
            SavedWorkflowArgType::String => Ok(Value::String(field.value.clone())),
            SavedWorkflowArgType::Number => field
                .value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or(SavedWorkflowArgError::InvalidNumber),
            SavedWorkflowArgType::Json => serde_json::from_str::<Value>(&field.value)
                .map_err(|_| SavedWorkflowArgError::InvalidJson),
            SavedWorkflowArgType::Boolean => unreachable!(),
        };
        match parsed {
            Ok(value) => {
                args.insert(field.name.clone(), value);
            }
            Err(error) => {
                errors.insert(field.name.clone(), error);
            }
        }
    }
    if errors.is_empty() {
        Ok(Value::Object(args))
    } else {
        Err(errors)
    }
}

pub fn workflow_stop_reason_label(reason: &str) -> &str {
    match reason {
        "user" => "用户停止",
        "model" => "模型停止",
        "provider" => "接口错误",
        "interrupted" => "被中断",
        "superseded" => "被替代",
        other => other,
    }
}

pub fn workflow_run_status_label(status: &str) -> &str {
    match status {
        "pending" => "排队中",
        "running" => "运行中",
        "completed" => "已完成",
        "errored" => "出错",
        "stopped" => "已停止",
        other if !other.is_empty() => other,
        _ => "未知",
    }
}

/// `workflowRuns` 实时投影里的调试视图（W2-05 debugger）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowLiveDebugger {
    pub run_id: String,
    pub status: String,
    pub stop_reason: Option<String>,
    pub resumable: bool,
    pub error: Option<String>,
    pub result_preview: Option<String>,
    pub resumed_from: Option<String>,
    pub superseded_by: Option<String>,
    pub spent_tokens: u64,
    pub nodes_used: u64,
    pub concurrency_limit: Option<u64>,
    pub concurrency_ceiling: Option<u64>,
    pub subagent_model: Option<String>,
    pub current_phase: Option<String>,
    pub phases: Vec<WorkflowLivePhase>,
    pub declared_phases: Vec<String>,
    pub actors: Vec<WorkflowLiveActor>,
    pub nodes: Vec<WorkflowLiveNode>,
    pub questions: Vec<WorkflowLiveQuestion>,
    pub holes: Vec<WorkflowLiveHole>,
    pub reports_count: usize,
    pub artifacts_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLivePhase {
    pub name: String,
    pub rounds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLiveActor {
    pub site_id: String,
    pub ordinal: u64,
    pub name: Option<String>,
    pub status: String,
    pub phase_name: Option<String>,
    pub model: Option<String>,
    pub session_id: Option<String>,
}

impl WorkflowLiveActor {
    pub fn label(&self) -> String {
        self.name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("{}@{}", self.site_id, self.ordinal))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLiveNode {
    pub site_id: String,
    pub ordinal: u64,
    pub kind: Option<String>,
    pub phase: String,
    pub outcome: Option<String>,
    pub cached: bool,
    pub actor_site_id: Option<String>,
    pub actor_ordinal: Option<u64>,
    pub phase_name: Option<String>,
    pub instructions_head: Option<String>,
    pub turn: Option<u64>,
    pub tool_calls: Option<u64>,
    pub last_tool: Option<String>,
}

impl WorkflowLiveNode {
    pub fn label(&self) -> String {
        format!("{}@{}", self.site_id, self.ordinal)
    }

    pub fn status_label(&self) -> &str {
        match self.phase.as_str() {
            "queued" => "排队",
            "dispatched" => "派发",
            "executing" => "执行中",
            "waiting" => "等待",
            "repairing" => "修复中",
            "nudged" => "已催促",
            "settled" => "已结算",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }

    pub fn outcome_label(&self) -> Option<&str> {
        self.outcome.as_deref().map(|outcome| match outcome {
            "ok" => "成功",
            "failed" => "失败",
            "cancelled" => "已取消",
            other => other,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLiveQuestion {
    pub qid: String,
    pub actor: Option<String>,
    pub question: String,
    pub context: Option<String>,
    pub asked_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowLiveHole {
    pub site_id: String,
    pub ordinal: u64,
    pub name: String,
    pub kind: Option<String>,
    pub prompt: Option<String>,
    pub state: String,
    pub since: Option<u64>,
    pub filled_by: Option<String>,
}

impl WorkflowLiveHole {
    pub fn state_label(&self) -> &str {
        match self.state.as_str() {
            "waiting" => "等待补全",
            "filled" => "已补全",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }
}

pub fn parse_live_workflow_debugger(run: &Value) -> WorkflowLiveDebugger {
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let concurrency = run.get("concurrency").filter(|value| value.is_object());
    WorkflowLiveDebugger {
        run_id: text(&run["runId"]).unwrap_or_default(),
        status: text(&run["status"]).unwrap_or_default(),
        stop_reason: text(&run["stopReason"]),
        resumable: run["resumable"].as_bool() == Some(true),
        error: text(&run["error"]),
        result_preview: text(&run["resultPreview"]),
        resumed_from: text(&run["resumedFrom"]),
        superseded_by: text(&run["supersededBy"]),
        spent_tokens: run["usage"]["spentTokens"].as_u64().unwrap_or(0),
        nodes_used: run["usage"]["nodesUsed"].as_u64().unwrap_or(0),
        concurrency_limit: concurrency.and_then(|value| value["limit"].as_u64()),
        concurrency_ceiling: run["concurrencyCeiling"].as_u64(),
        subagent_model: text(&run["subagentModel"]),
        current_phase: text(&run["currentPhase"]),
        phases: run["phases"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let name = text(&item["name"])?;
                        Some(WorkflowLivePhase {
                            name,
                            rounds: item["rounds"].as_u64().unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        declared_phases: run["phaseNames"]
            .as_array()
            .map(|items| items.iter().filter_map(&text).collect())
            .unwrap_or_default(),
        actors: run["actors"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let site_id = text(&item["siteId"])?;
                        let ordinal = item["ordinal"].as_u64().unwrap_or(0);
                        Some(WorkflowLiveActor {
                            site_id,
                            ordinal,
                            name: text(&item["name"]),
                            status: text(&item["status"]).unwrap_or_default(),
                            phase_name: text(&item["phaseName"]),
                            model: text(&item["model"]),
                            session_id: text(&item["sessionId"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        nodes: run["nodes"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let site_id = text(&item["siteId"])?;
                        let ordinal = item["ordinal"].as_u64().unwrap_or(0);
                        Some(WorkflowLiveNode {
                            site_id,
                            ordinal,
                            kind: text(&item["kind"]),
                            phase: text(&item["phase"]).unwrap_or_default(),
                            outcome: text(&item["outcome"]),
                            cached: item["cached"].as_bool() == Some(true),
                            actor_site_id: text(&item["actorSiteId"]),
                            actor_ordinal: item["actorOrdinal"].as_u64(),
                            phase_name: text(&item["phaseName"]),
                            instructions_head: text(&item["instructionsHead"]),
                            turn: item["turn"].as_u64(),
                            tool_calls: item["toolCalls"].as_u64(),
                            last_tool: item["lastTool"]["name"].as_str().map(|name| {
                                match item["lastTool"]["target"].as_str() {
                                    Some(target) if !target.trim().is_empty() => {
                                        format!("{name} {target}")
                                    }
                                    _ => name.to_owned(),
                                }
                            }),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        questions: run["pendingQuestions"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let qid = text(&item["qid"])?;
                        let question = text(&item["question"])?;
                        Some(WorkflowLiveQuestion {
                            qid,
                            actor: text(&item["actorName"]),
                            question,
                            context: text(&item["context"]),
                            asked_at: item["askedAt"].as_u64(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        holes: run["holes"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let site_id = text(&item["siteId"])?;
                        let name = text(&item["name"])?;
                        Some(WorkflowLiveHole {
                            site_id,
                            ordinal: item["ordinal"].as_u64().unwrap_or(0),
                            name,
                            kind: text(&item["type"]),
                            prompt: text(&item["prompt"]),
                            state: text(&item["state"]).unwrap_or_default(),
                            since: item["since"].as_u64(),
                            filled_by: text(&item["filledBy"]),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        reports_count: run["reports"].as_array().map_or(0, Vec::len),
        artifacts_count: run["artifacts"].as_array().map_or(0, Vec::len),
        truncated: run["truncated"].as_bool() == Some(true),
    }
}

impl WorkflowLiveDebugger {
    pub fn pending_question_count(&self) -> usize {
        self.questions.len()
    }

    pub fn waiting_hole_count(&self) -> usize {
        self.holes
            .iter()
            .filter(|hole| hole.state == "waiting")
            .count()
    }

    pub fn status_label(&self) -> &str {
        workflow_run_status_label(&self.status)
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
        MAX_NODE_RESULT_CHARS, SavedWorkflowArgError, SavedWorkflowArgField, SavedWorkflowArgType,
        WorkflowScope, build_saved_workflow_arg_fields, check_workflow_ok,
        collect_saved_workflow_args, format_relative_time, parse_saved_workflow_args_json,
        parse_saved_workflow_detail, parse_workflow_artifacts, parse_workflow_list,
        parse_workflow_node_result, parse_workflow_run_events, parse_workflow_run_workspace,
        parse_workflow_runs, saved_workflow_args_to_json,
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

    #[test]
    fn parses_saved_workflow_detail_and_arg_fields() {
        let detail = parse_saved_workflow_detail(&json!({
            "ok": true,
            "name": "weekly",
            "path": ".nibi/workflows/weekly.md",
            "scope": "project",
            "meta": {
                "description": "周报工作流",
                "whenToUse": "每周五",
                "args": {
                    "count": {"type": "number", "required": true, "default": 3},
                    "flag": {"type": "boolean", "description": "是否启用"},
                    "unknown": {"type": "wat"}
                }
            },
            "script": "export default async () => {}"
        }))
        .expect("detail");
        assert_eq!(detail.name, "weekly");
        assert_eq!(detail.scope, "project");
        assert_eq!(detail.meta.description, "周报工作流");
        assert_eq!(detail.meta.when_to_use.as_deref(), Some("每周五"));
        assert_eq!(detail.meta.args.len(), 2);
        let fields = build_saved_workflow_arg_fields(&detail.meta, None);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "count");
        assert_eq!(fields[0].value, "3");
        assert!(fields[0].required);
        assert!(fields[0].has_default);
        assert_eq!(fields[1].name, "flag");
        assert_eq!(fields[1].value, "false");
        assert_eq!(
            detail.meta.to_json()["args"]["count"]["required"],
            json!(true)
        );
        let initial =
            build_saved_workflow_arg_fields(&detail.meta, Some(&json!({"count": 9, "flag": true})));
        assert_eq!(initial[0].value, "9");
        assert_eq!(initial[1].value, "true");
        let _ = detail.script.len();
        assert_eq!(detail.path, ".nibi/workflows/weekly.md");

        assert!(
            parse_saved_workflow_detail(&json!({"ok": false, "reason": "not_found"}))
                .expect_err("not found")
                .contains("未找到该工作流")
        );
        assert!(
            check_workflow_ok(&json!({"ok": false, "reason": "invalid_name", "detail": "bad"}))
                .expect_err("invalid")
                .contains("工作流名称无效：bad")
        );
        assert!(check_workflow_ok(&json!({"ok": true})).is_ok());
    }

    #[test]
    fn parses_and_serializes_saved_workflow_args_json() {
        let args = parse_saved_workflow_args_json(&json!({
            "count": {"type": "number", "required": true, "default": 3},
            "flag": {"type": "boolean", "description": "是否启用"},
            "payload": {"type": "json", "default": {"a": [1, 2]}}
        }))
        .expect("args");
        assert_eq!(args.len(), 3);
        assert_eq!(args["count"].arg_type, SavedWorkflowArgType::Number);
        assert!(args["count"].required);
        assert_eq!(args["count"].default, Some(json!(3)));
        assert_eq!(args["flag"].description.as_deref(), Some("是否启用"));
        assert_eq!(args["payload"].default, Some(json!({"a": [1, 2]})));
        let round_trip = saved_workflow_args_to_json(&args);
        assert_eq!(
            parse_saved_workflow_args_json(&round_trip).expect("round trip"),
            args
        );
        assert!(saved_workflow_args_to_json(&Default::default()).is_object());
        assert!(parse_saved_workflow_args_json(&json!([])).is_err());
        assert!(parse_saved_workflow_args_json(&json!({"x": {"description": "缺类型"}})).is_err());
        assert!(parse_saved_workflow_args_json(&json!({"x": {"type": "wat"}})).is_err());
        assert!(
            parse_saved_workflow_args_json(&json!({"x": {"type": "string", "extra": 1}})).is_err()
        );
        assert!(
            parse_saved_workflow_args_json(&json!({"x": {"type": "string", "required": "yes"}}))
                .is_err()
        );
        assert!(
            parse_saved_workflow_args_json(&json!({"x": {"type": "string", "description": 1}}))
                .is_err()
        );
        assert!(parse_saved_workflow_args_json(&json!({" ": {"type": "string"}})).is_err());
    }

    #[test]
    fn validates_and_collects_saved_workflow_args() {
        let fields = vec![
            SavedWorkflowArgField {
                name: "title".to_owned(),
                arg_type: SavedWorkflowArgType::String,
                description: None,
                required: true,
                has_default: false,
                value: "  ".to_owned(),
            },
            SavedWorkflowArgField {
                name: "count".to_owned(),
                arg_type: SavedWorkflowArgType::Number,
                description: None,
                required: false,
                has_default: false,
                value: "abc".to_owned(),
            },
            SavedWorkflowArgField {
                name: "payload".to_owned(),
                arg_type: SavedWorkflowArgType::Json,
                description: None,
                required: false,
                has_default: false,
                value: "{bad".to_owned(),
            },
            SavedWorkflowArgField {
                name: "optional".to_owned(),
                arg_type: SavedWorkflowArgType::String,
                description: None,
                required: false,
                has_default: true,
                value: String::new(),
            },
        ];
        let errors = collect_saved_workflow_args(&fields).expect_err("errors");
        assert_eq!(errors.get("title"), Some(&SavedWorkflowArgError::Required));
        assert_eq!(
            errors.get("count"),
            Some(&SavedWorkflowArgError::InvalidNumber)
        );
        assert_eq!(
            errors.get("payload"),
            Some(&SavedWorkflowArgError::InvalidJson)
        );
        assert!(!errors.contains_key("optional"));
        assert_eq!(SavedWorkflowArgError::Required.label(), "必填实参不能为空");

        let valid = vec![
            SavedWorkflowArgField {
                name: "title".to_owned(),
                arg_type: SavedWorkflowArgType::String,
                description: None,
                required: true,
                has_default: false,
                value: "报告".to_owned(),
            },
            SavedWorkflowArgField {
                name: "count".to_owned(),
                arg_type: SavedWorkflowArgType::Number,
                description: None,
                required: false,
                has_default: false,
                value: "2.5".to_owned(),
            },
            SavedWorkflowArgField {
                name: "flag".to_owned(),
                arg_type: SavedWorkflowArgType::Boolean,
                description: None,
                required: false,
                has_default: false,
                value: "true".to_owned(),
            },
            SavedWorkflowArgField {
                name: "payload".to_owned(),
                arg_type: SavedWorkflowArgType::Json,
                description: None,
                required: false,
                has_default: false,
                value: "{\"a\":1}".to_owned(),
            },
            SavedWorkflowArgField {
                name: "omitted".to_owned(),
                arg_type: SavedWorkflowArgType::String,
                description: None,
                required: false,
                has_default: true,
                value: String::new(),
            },
        ];
        let args = collect_saved_workflow_args(&valid).expect("args");
        assert_eq!(args["title"], json!("报告"));
        assert_eq!(args["count"], json!(2.5));
        assert_eq!(args["flag"], json!(true));
        assert_eq!(args["payload"], json!({"a": 1}));
        assert!(args.get("omitted").is_none());
    }
    #[test]
    fn parses_live_workflow_debugger_snapshot() {
        let debug = super::parse_live_workflow_debugger(&json!({
            "runId": "run_1",
            "status": "running",
            "usage": {"spentTokens": 1200, "nodesUsed": 4},
            "resumable": true,
            "concurrency": {"limit": 3},
            "concurrencyCeiling": 8,
            "subagentModel": "provider/model$high",
            "currentPhase": "汇总",
            "phaseNames": ["收集", "汇总"],
            "phases": [{"name": "收集", "rounds": 2}, {"name": "汇总", "rounds": 1}],
            "actors": [
                {"siteId": "a", "ordinal": 0, "name": "研究员", "status": "running", "phaseName": "收集", "model": "provider/model"},
                {"siteId": "a", "ordinal": 1, "status": "waiting"}
            ],
            "nodes": [
                {
                    "siteId": "n1", "ordinal": 0, "kind": "ask", "phase": "executing",
                    "phaseName": "收集", "actorSiteId": "a", "actorOrdinal": 0,
                    "turn": 2, "toolCalls": 5, "lastTool": {"name": "Read", "target": "a.ts"},
                    "instructionsHead": "分析数据"
                },
                {
                    "siteId": "n2", "ordinal": 1, "phase": "settled", "outcome": "ok",
                    "cached": true, "phaseName": "收集"
                }
            ],
            "pendingQuestions": [
                {"qid": "q1", "actorName": "研究员", "question": "选哪个源？", "context": "两个候选", "askedAt": 10}
            ],
            "holes": [
                {"siteId": "hole#1", "ordinal": 0, "name": "结论", "type": "string", "prompt": "写结论", "state": "waiting", "since": 20},
                {"siteId": "hole#2", "ordinal": 0, "name": "摘要", "state": "filled", "filledBy": "main"}
            ],
            "reports": [{"siteId": "r", "ordinal": 0, "preview": "发现"}],
            "artifacts": [{"id": "art1"}],
            "truncated": true
        }));
        assert_eq!(debug.status_label(), "运行中");
        assert_eq!(debug.spent_tokens, 1200);
        assert_eq!(debug.nodes_used, 4);
        assert_eq!(debug.concurrency_limit, Some(3));
        assert_eq!(debug.concurrency_ceiling, Some(8));
        assert_eq!(debug.subagent_model.as_deref(), Some("provider/model$high"));
        assert_eq!(debug.current_phase.as_deref(), Some("汇总"));
        assert_eq!(debug.phases.len(), 2);
        assert_eq!(debug.actors[0].label(), "研究员");
        assert_eq!(debug.actors[1].label(), "a@1");
        assert_eq!(debug.nodes[0].status_label(), "执行中");
        assert_eq!(debug.nodes[0].label(), "n1@0");
        assert_eq!(debug.nodes[0].last_tool.as_deref(), Some("Read a.ts"));
        assert_eq!(debug.nodes[1].outcome_label(), Some("成功"));
        assert!(debug.nodes[1].cached);
        assert_eq!(debug.pending_question_count(), 1);
        assert_eq!(debug.questions[0].qid, "q1");
        assert_eq!(debug.questions[0].actor.as_deref(), Some("研究员"));
        assert_eq!(debug.waiting_hole_count(), 1);
        assert_eq!(debug.holes[0].state_label(), "等待补全");
        assert_eq!(debug.holes[1].state_label(), "已补全");
        assert_eq!(debug.reports_count, 1);
        assert_eq!(debug.artifacts_count, 1);
        assert!(debug.truncated);
        assert!(
            super::parse_live_workflow_debugger(&json!({}))
                .actors
                .is_empty()
        );
    }
}
