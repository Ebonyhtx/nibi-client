//! 工作区 Hook 评审：`workspaceHookAdmission` 提示条与 `workspaceHookReview` 交互面板的数据投影。

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceHookAdmission {
    pub pending_count: u64,
    pub bundle_digest: String,
    pub workspace_identity: Option<String>,
}

impl WorkspaceHookAdmission {
    pub fn dismiss_key(&self, session_id: &str) -> String {
        format!("{session_id}:{}", self.bundle_digest)
    }

    pub fn request_payload(&self, session_id: &str, fallback_identity: &str) -> Value {
        let identity = self
            .workspace_identity
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback_identity);
        json!({
            "sessionId": session_id,
            "workspaceIdentity": identity,
            "bundleDigest": self.bundle_digest,
        })
    }
}

pub fn parse_workspace_hook_admission(value: &Value) -> Option<WorkspaceHookAdmission> {
    let pending_count = value["pendingCount"].as_u64()?;
    if pending_count == 0 {
        return None;
    }
    Some(WorkspaceHookAdmission {
        pending_count,
        bundle_digest: value["bundleDigest"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        workspace_identity: value["workspaceIdentity"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReviewItem {
    pub review_item_id: String,
    pub event: String,
    pub matcher: Option<String>,
    pub kind: String,
    pub display_name: String,
    pub display_command: String,
    pub source_path: String,
    pub resolved_timeout_ms: u64,
    pub resolved_max_output_bytes: u64,
    pub execution_mode: String,
    pub configured_enabled: bool,
    pub editable: bool,
    pub trust_state: String,
}

impl HookReviewItem {
    pub fn trust_label(&self) -> &str {
        match self.trust_state.as_str() {
            "not_applicable" => "无需信任",
            "pending_trust" => "待信任",
            "trusted_persistent" => "已持久信任",
            "blocked_untrusted" => "未信任（已阻止）",
            "blocked_policy" => "策略阻止",
            "revoked" => "信任已撤销",
            "stale_digest" => "声明已变更",
            other if !other.is_empty() => other,
            _ => "未知状态",
        }
    }

    pub fn can_trust(&self) -> bool {
        matches!(
            self.trust_state.as_str(),
            "pending_trust" | "revoked" | "stale_digest"
        )
    }

    pub fn can_revoke(&self) -> bool {
        self.trust_state == "trusted_persistent"
    }

    pub fn event_label(&self) -> String {
        match &self.matcher {
            Some(matcher) if !matcher.is_empty() => format!("{}（{}）", self.event, matcher),
            _ => self.event.clone(),
        }
    }

    pub fn meta_label(&self) -> String {
        let mut parts = vec![
            self.event_label(),
            if self.kind.is_empty() {
                "未知类型".to_owned()
            } else {
                self.kind.clone()
            },
            if self.execution_mode == "background" {
                "后台".to_owned()
            } else if self.execution_mode == "foreground" {
                "前台".to_owned()
            } else if self.execution_mode.is_empty() {
                "未知执行".to_owned()
            } else {
                self.execution_mode.clone()
            },
            if self.configured_enabled {
                "已启用".to_owned()
            } else {
                "未启用".to_owned()
            },
            format!("超时 {}ms", self.resolved_timeout_ms),
            format!("输出上限 {} B", self.resolved_max_output_bytes),
        ];
        if self.editable {
            parts.push("可编辑".to_owned());
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReviewRequest {
    pub review_flow_id: String,
    pub generation: u64,
    pub interaction_id: String,
    pub session_id: String,
    pub task_id: String,
    pub run_id: String,
    pub remote_session_id: Option<String>,
    pub workspace_identity: String,
    pub workspace_label: String,
    pub bundle_digest: String,
    pub created_at: u64,
    pub deadline_at: u64,
    pub event_count: u64,
    pub hook_count: u64,
    pub pending_count: u64,
    pub source_files: Vec<String>,
    pub items: Vec<HookReviewItem>,
}

impl HookReviewRequest {
    pub fn command_target(&self) -> Value {
        let mut target = json!({
            "sessionId": self.session_id,
            "taskId": self.task_id,
            "runId": self.run_id,
            "workspaceIdentity": self.workspace_identity,
            "bundleDigest": self.bundle_digest,
            "reviewFlowId": self.review_flow_id,
            "generation": self.generation,
            "interactionId": self.interaction_id,
        });
        if let Some(remote) = &self.remote_session_id {
            target["remoteSessionId"] = json!(remote);
        }
        target
    }

    pub fn trustable_item_ids(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| item.can_trust())
            .map(|item| item.review_item_id.clone())
            .collect()
    }

    pub fn trust_payload(&self, item_ids: &[String]) -> Value {
        let mut payload = self.command_target();
        payload["decision"] = json!({"action": "trust_selected", "reviewItemIds": item_ids});
        payload
    }

    pub fn toggle_payload(&self, item_id: &str, enabled: bool) -> Value {
        let mut payload = self.command_target();
        payload["reviewItemId"] = json!(item_id);
        payload["enabled"] = json!(enabled);
        payload
    }

    pub fn revoke_payload(&self, item_ids: &[String]) -> Value {
        let mut payload = self.command_target();
        payload["reviewItemIds"] = json!(item_ids);
        payload
    }
}

fn parse_item(value: &Value) -> Option<HookReviewItem> {
    let review_item_id = value["reviewItemId"].as_str()?.trim();
    if review_item_id.is_empty() {
        return None;
    }
    Some(HookReviewItem {
        review_item_id: review_item_id.to_owned(),
        event: value["event"].as_str().unwrap_or_default().to_owned(),
        matcher: value["matcher"]
            .as_str()
            .map(str::trim)
            .filter(|matcher| !matcher.is_empty())
            .map(str::to_owned),
        kind: value["type"].as_str().unwrap_or_default().to_owned(),
        display_name: value["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("未命名 Hook")
            .to_owned(),
        display_command: value["displayCommand"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        source_path: value["sourcePath"].as_str().unwrap_or_default().to_owned(),
        resolved_timeout_ms: value["resolvedTimeoutMs"].as_u64().unwrap_or(0),
        resolved_max_output_bytes: value["resolvedMaxOutputBytes"].as_u64().unwrap_or(0),
        execution_mode: value["executionMode"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        configured_enabled: value["configuredEnabled"].as_bool().unwrap_or(false),
        editable: value["editable"].as_bool().unwrap_or(false),
        trust_state: value["trustState"]
            .as_str()
            .unwrap_or("pending_trust")
            .to_owned(),
    })
}

pub fn parse_hook_review_request(payload: &Value) -> Option<HookReviewRequest> {
    if payload["kind"].as_str() != Some("workspaceHookReview") {
        return None;
    }
    let review_flow_id = payload["reviewFlowId"].as_str()?.trim();
    let interaction_id = payload["interactionId"].as_str()?.trim();
    let workspace_identity = payload["workspaceIdentity"].as_str()?.trim();
    let bundle_digest = payload["bundleDigest"].as_str()?.trim();
    let generation = payload["generation"].as_u64()?;
    if review_flow_id.is_empty()
        || interaction_id.is_empty()
        || workspace_identity.is_empty()
        || bundle_digest.is_empty()
        || generation == 0
    {
        return None;
    }
    let items: Vec<HookReviewItem> = payload["items"]
        .as_array()
        .map(|items| items.iter().filter_map(parse_item).collect())
        .unwrap_or_default();
    if items.is_empty() {
        return None;
    }
    let session_id = payload["sessionId"].as_str().unwrap_or_default().to_owned();
    let task_id = payload["taskId"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(&session_id)
        .to_owned();
    let run_id = payload["runId"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(&session_id)
        .to_owned();
    let workspace_label = payload["workspaceLabel"]
        .as_str()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or(workspace_identity)
        .to_owned();
    let source_files = payload["sourceFiles"]
        .as_array()
        .map(|files| {
            files
                .iter()
                .filter_map(|file| {
                    let path = file["displayPath"]
                        .as_str()
                        .or_else(|| file["path"].as_str())?
                        .trim();
                    (!path.is_empty()).then(|| path.to_owned())
                })
                .collect()
        })
        .unwrap_or_default();
    let summary = &payload["summary"];
    Some(HookReviewRequest {
        review_flow_id: review_flow_id.to_owned(),
        generation,
        interaction_id: interaction_id.to_owned(),
        session_id,
        task_id,
        run_id,
        remote_session_id: payload["remoteSessionId"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        workspace_identity: workspace_identity.to_owned(),
        workspace_label,
        bundle_digest: bundle_digest.to_owned(),
        created_at: payload["createdAt"].as_u64().unwrap_or(0),
        deadline_at: payload["deadlineAt"].as_u64().unwrap_or(0),
        event_count: summary["eventCount"].as_u64().unwrap_or(0),
        hook_count: summary["hookCount"].as_u64().unwrap_or(items.len() as u64),
        pending_count: summary["pendingCount"]
            .as_u64()
            .unwrap_or_else(|| items.iter().filter(|item| item.can_trust()).count() as u64),
        source_files,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_hook_review_request, parse_workspace_hook_admission};
    use serde_json::json;

    #[test]
    fn parses_admission_and_builds_request_payload() {
        let admission = parse_workspace_hook_admission(&json!({
            "pendingCount": 2,
            "bundleDigest": "digest_1",
            "workspaceIdentity": "D:/work"
        }))
        .expect("admission");
        assert_eq!(admission.pending_count, 2);
        assert_eq!(admission.dismiss_key("sess_1"), "sess_1:digest_1");
        let payload = admission.request_payload("sess_1", "fallback");
        assert_eq!(payload["workspaceIdentity"], "D:/work");
        assert_eq!(payload["bundleDigest"], "digest_1");
        assert_eq!(payload["sessionId"], "sess_1");

        let fallback = parse_workspace_hook_admission(&json!({
            "pendingCount": 1,
            "bundleDigest": "digest_2"
        }))
        .expect("admission");
        assert_eq!(
            fallback.request_payload("sess_2", "D:/fallback")["workspaceIdentity"],
            "D:/fallback"
        );
        assert!(parse_workspace_hook_admission(&json!({"pendingCount": 0})).is_none());
        assert!(parse_workspace_hook_admission(&json!(null)).is_none());
    }

    #[test]
    fn parses_review_items_and_builds_commands() {
        let request = parse_hook_review_request(&json!({
            "kind": "workspaceHookReview",
            "reviewFlowId": "flow_1",
            "generation": 2,
            "interactionId": "int_1",
            "sessionId": "sess_1",
            "taskId": "task_1",
            "runId": "run_1",
            "workspaceIdentity": "D:/work",
            "workspaceLabel": "work",
            "bundleDigest": "digest_1",
            "createdAt": 1000,
            "deadlineAt": 601000,
            "sourceFiles": [{"path": "D:/work/.nibi/config.json", "displayPath": ".nibi/config.json", "editable": true}],
            "summary": {"eventCount": 2, "hookCount": 3, "pendingCount": 2},
            "items": [
                {
                    "reviewItemId": "item_1",
                    "event": "PreToolUse",
                    "matcher": "Bash",
                    "type": "command",
                    "displayName": "lint",
                    "displayCommand": "npm run lint",
                    "sourcePath": ".nibi/config.json",
                    "resolvedTimeoutMs": 5000,
                    "resolvedMaxOutputBytes": 65536,
                    "executionMode": "foreground",
                    "configuredEnabled": true,
                    "editable": true,
                    "trustState": "pending_trust"
                },
                {
                    "reviewItemId": "item_2",
                    "event": "Stop",
                    "type": "command",
                    "displayName": "notify",
                    "displayCommand": "echo done",
                    "sourcePath": ".nibi/config.json",
                    "resolvedTimeoutMs": 3000,
                    "resolvedMaxOutputBytes": 1024,
                    "executionMode": "background",
                    "configuredEnabled": true,
                    "editable": false,
                    "trustState": "trusted_persistent"
                },
                {
                    "reviewItemId": "item_3",
                    "event": "UserPromptSubmit",
                    "type": "command",
                    "displayName": "blocked",
                    "displayCommand": "true",
                    "sourcePath": ".nibi/config.json",
                    "resolvedTimeoutMs": 1000,
                    "resolvedMaxOutputBytes": 1024,
                    "executionMode": "foreground",
                    "configuredEnabled": false,
                    "editable": true,
                    "trustState": "blocked_policy"
                }
            ]
        }))
        .expect("review request");
        assert_eq!(request.workspace_label, "work");
        assert_eq!(request.items.len(), 3);
        assert_eq!(request.items[0].trust_label(), "待信任");
        assert_eq!(request.items[0].event_label(), "PreToolUse（Bash）");
        assert!(request.items[0].meta_label().contains("前台"));
        assert!(request.items[0].can_trust());
        assert!(!request.items[0].can_revoke());
        assert_eq!(request.items[1].trust_label(), "已持久信任");
        assert!(request.items[1].can_revoke());
        assert!(!request.items[1].can_trust());
        assert_eq!(request.items[2].trust_label(), "策略阻止");
        assert_eq!(request.source_files, vec![".nibi/config.json".to_owned()]);
        assert_eq!(request.trustable_item_ids(), vec!["item_1".to_owned()]);

        let trust = request.trust_payload(&request.trustable_item_ids());
        assert_eq!(trust["decision"]["action"], "trust_selected");
        assert_eq!(trust["decision"]["reviewItemIds"][0], "item_1");
        assert_eq!(trust["generation"], 2);
        assert_eq!(trust["taskId"], "task_1");
        let toggle = request.toggle_payload("item_1", false);
        assert_eq!(toggle["reviewItemId"], "item_1");
        assert_eq!(toggle["enabled"], false);
        let revoke = request.revoke_payload(&["item_2".to_owned()]);
        assert_eq!(revoke["reviewItemIds"][0], "item_2");
    }

    #[test]
    fn rejects_malformed_review_requests() {
        assert!(parse_hook_review_request(&json!({"kind": "permission"})).is_none());
        assert!(
            parse_hook_review_request(&json!({
                "kind": "workspaceHookReview",
                "reviewFlowId": "flow",
                "generation": 1,
                "interactionId": "int",
                "workspaceIdentity": "id",
                "bundleDigest": "digest",
                "items": []
            }))
            .is_none()
        );
    }
}
