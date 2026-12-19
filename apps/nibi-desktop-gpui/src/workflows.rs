//! 工作流面板：已保存工作流目录（`workflows/list`）与运行历史（`workflows/runs`）。

use serde_json::Value;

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
    use super::{WorkflowScope, format_relative_time, parse_workflow_list, parse_workflow_runs};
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
}
