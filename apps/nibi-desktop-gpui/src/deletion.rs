//! `v4/storage/sessionData/deletionPreview` / `deletionExecute` 的结果投影。

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletionTitle {
    pub session_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletionRetained {
    pub session_id: String,
    pub artifact_id: String,
    pub file_name: String,
    pub referrers: Vec<DeletionTitle>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletionPreviewView {
    pub session_id: String,
    pub revision: String,
    pub session_ids: Vec<String>,
    pub forks: Vec<DeletionTitle>,
    pub retained_artifacts: Vec<DeletionRetained>,
    pub deleted_files: u64,
    pub blocked_reason: Option<String>,
    pub incomplete: bool,
    pub completed: bool,
}

impl DeletionPreviewView {
    pub fn blocked_label(&self) -> Option<&'static str> {
        match self.blocked_reason.as_deref()? {
            "running" => Some("树中有会话正在运行，请先停止或关闭后重试"),
            "changed" => Some("会话内容在预检后发生变化，请重新预检"),
            "unavailable" => Some("会话不属于当前工作区"),
            "not_found" => Some("会话不存在或已删除"),
            _ => Some("当前不可删除"),
        }
    }

    pub fn can_execute(&self) -> bool {
        self.blocked_reason.is_none() && !self.completed && !self.session_ids.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeletionExecuteView {
    pub session_id: String,
    pub status: String,
    pub session_ids: Vec<String>,
    pub retained_artifacts: u64,
    pub reason: Option<String>,
}

pub fn parse_deletion_preview(value: &Value) -> Result<DeletionPreviewView, String> {
    if !value.is_object() {
        return Err("删除预检响应格式无效。".to_owned());
    }
    let revision = value["revision"]
        .as_str()
        .map(str::trim)
        .filter(|revision| !revision.is_empty())
        .ok_or_else(|| "删除预检响应缺少 revision。".to_owned())?;
    Ok(DeletionPreviewView {
        session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
        revision: revision.to_owned(),
        session_ids: string_list(&value["sessionIds"]),
        forks: titled_list(&value["forks"]),
        retained_artifacts: value["retainedArtifacts"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| DeletionRetained {
                        session_id: item["sessionId"].as_str().unwrap_or_default().to_owned(),
                        artifact_id: item["artifactId"].as_str().unwrap_or_default().to_owned(),
                        file_name: item["fileName"].as_str().unwrap_or_default().to_owned(),
                        referrers: titled_list(&item["referrers"]),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        deleted_files: value["deletedFiles"].as_u64().unwrap_or(0),
        blocked_reason: value["blockedReason"]
            .as_str()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(str::to_owned),
        incomplete: value["incomplete"].as_bool().unwrap_or(false),
        completed: value["completed"].as_bool().unwrap_or(false),
    })
}

pub fn parse_deletion_execute(value: &Value) -> DeletionExecuteView {
    DeletionExecuteView {
        session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
        status: value["status"].as_str().unwrap_or_default().to_owned(),
        session_ids: string_list(&value["sessionIds"]),
        retained_artifacts: value["retainedArtifacts"].as_u64().unwrap_or(0),
        reason: value["reason"]
            .as_str()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(str::to_owned),
    }
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn titled_list(value: &Value) -> Vec<DeletionTitle> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| DeletionTitle {
                    session_id: item["sessionId"].as_str().unwrap_or_default().to_owned(),
                    title: item["title"].as_str().unwrap_or_default().to_owned(),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::parse_deletion_execute;
    use super::parse_deletion_preview;
    use serde_json::json;

    #[test]
    fn parses_deletion_preview_and_execute_results() {
        let preview = parse_deletion_preview(&json!({
            "sessionId": "sess_a",
            "revision": "rev-1",
            "sessionIds": ["sess_a", "sess_child"],
            "forks": [{"sessionId": "sess_fork", "title": "分叉"}],
            "retainedArtifacts": [{
                "sessionId": "sess_a",
                "artifactId": "art1",
                "fileName": "a.png",
                "referrers": [{"sessionId": "sess_b", "title": "引用者"}]
            }],
            "deletedFiles": 12,
            "blockedReason": null,
            "incomplete": false,
            "completed": false
        }))
        .expect("preview");
        assert_eq!(preview.session_ids.len(), 2);
        assert_eq!(preview.forks[0].title, "分叉");
        assert_eq!(
            preview.retained_artifacts[0].referrers[0].session_id,
            "sess_b"
        );
        assert_eq!(preview.deleted_files, 12);
        assert!(preview.can_execute());
        assert!(preview.blocked_label().is_none());

        let blocked = parse_deletion_preview(&json!({
            "sessionId": "sess_a",
            "revision": "rev-2",
            "blockedReason": "running"
        }))
        .expect("blocked");
        assert!(!blocked.can_execute());
        assert!(blocked.blocked_label().unwrap().contains("运行"));

        assert!(parse_deletion_preview(&json!({"sessionId": "sess_a"})).is_err());

        let execute = parse_deletion_execute(&json!({
            "sessionId": "sess_a",
            "status": "deleted",
            "sessionIds": ["sess_a", "sess_child"],
            "retainedArtifacts": 1
        }));
        assert_eq!(execute.status, "deleted");
        assert_eq!(execute.session_ids.len(), 2);
        assert_eq!(execute.retained_artifacts, 1);
        assert!(execute.reason.is_none());
    }
}
