//! 子代理目录面板：`session/subagents` 的运行中与已结束子代理列表。

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentEntryView {
    pub child_session_id: String,
    pub agent_id: String,
    pub subagent_type: String,
    pub title: String,
    pub status: String,
    pub summary: Option<String>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
}

impl SubagentEntryView {
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            if !self.subagent_type.trim().is_empty() {
                self.subagent_type.as_str()
            } else if !self.agent_id.trim().is_empty() {
                self.agent_id.as_str()
            } else {
                "子代理"
            }
        } else {
            self.title.as_str()
        }
    }

    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "running" => "运行中",
            "waiting" => "等待用户",
            "success" => "成功",
            "failed" => "失败",
            "cancelled" => "已取消",
            "blocked" => "阻塞",
            other if !other.is_empty() => other,
            _ => "未知",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentDirectory {
    pub revision: u64,
    pub child_session_ids: Vec<String>,
    pub running: Vec<SubagentEntryView>,
    pub ended: Vec<SubagentEntryView>,
    pub ended_total: u64,
    pub next_cursor: Option<String>,
}

impl SubagentDirectory {
    pub fn append_page(&mut self, page: SubagentDirectory) {
        self.revision = page.revision;
        self.child_session_ids = page.child_session_ids;
        self.running = page.running;
        for item in page.ended {
            if !self
                .ended
                .iter()
                .any(|existing| existing.child_session_id == item.child_session_id)
            {
                self.ended.push(item);
            }
        }
        self.ended_total = page.ended_total;
        self.next_cursor = page.next_cursor;
    }
}

fn parse_entries(value: &Value, with_ended_at: bool) -> Vec<SubagentEntryView> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let child_session_id = item["childSessionId"].as_str()?.trim();
                    if child_session_id.is_empty() {
                        return None;
                    }
                    Some(SubagentEntryView {
                        child_session_id: child_session_id.to_owned(),
                        agent_id: item["agentId"].as_str().unwrap_or_default().to_owned(),
                        subagent_type: item["subagentType"].as_str().unwrap_or_default().to_owned(),
                        title: item["title"].as_str().unwrap_or_default().to_owned(),
                        status: item["status"].as_str().unwrap_or_default().to_owned(),
                        summary: item["summary"]
                            .as_str()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .map(str::to_owned),
                        started_at: item["startedAt"].as_u64().unwrap_or(0),
                        ended_at: if with_ended_at {
                            item["endedAt"].as_u64()
                        } else {
                            None
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_subagent_directory(value: &Value) -> SubagentDirectory {
    let child_session_ids = value["childSessionIds"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(|id| id.trim().to_owned())
                .collect()
        })
        .unwrap_or_default();
    let ended = &value["ended"];
    SubagentDirectory {
        revision: value["revision"].as_u64().unwrap_or(0),
        child_session_ids,
        running: parse_entries(&value["running"], false),
        ended: parse_entries(&ended["items"], true),
        ended_total: ended["total"].as_u64().unwrap_or(0),
        next_cursor: ended["nextCursor"]
            .as_str()
            .filter(|cursor| !cursor.is_empty())
            .map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::{SubagentDirectory, parse_subagent_directory};
    use serde_json::json;

    #[test]
    fn parses_running_ended_and_merges_pages() {
        let first = parse_subagent_directory(&json!({
            "revision": 3,
            "childSessionIds": ["c1", "c2", " "],
            "running": [
                {
                    "childSessionId": "c1",
                    "agentId": "agent-1",
                    "subagentType": "explore",
                    "title": "调研协议",
                    "status": "waiting",
                    "startedAt": 100
                },
                {"childSessionId": ""}
            ],
            "ended": {
                "total": 3,
                "items": [
                    {
                        "childSessionId": "c2",
                        "agentId": "agent-2",
                        "subagentType": "plan",
                        "title": "",
                        "status": "success",
                        "startedAt": 50,
                        "endedAt": 200,
                        "summary": "tool: Read"
                    }
                ],
                "nextCursor": "cursor-1"
            }
        }));
        assert_eq!(first.revision, 3);
        assert_eq!(first.child_session_ids, vec!["c1", "c2"]);
        assert_eq!(first.running.len(), 1);
        assert_eq!(first.running[0].display_title(), "调研协议");
        assert_eq!(first.running[0].status_label(), "等待用户");
        assert_eq!(first.ended.len(), 1);
        assert_eq!(first.ended[0].display_title(), "plan");
        assert_eq!(first.ended[0].status_label(), "成功");
        assert_eq!(first.ended[0].ended_at, Some(200));
        assert_eq!(first.ended[0].summary.as_deref(), Some("tool: Read"));
        assert_eq!(first.next_cursor.as_deref(), Some("cursor-1"));

        let mut merged = first;
        merged.append_page(parse_subagent_directory(&json!({
            "revision": 4,
            "childSessionIds": ["c1", "c2", "c3"],
            "running": [],
            "ended": {
                "total": 3,
                "items": [
                    {
                        "childSessionId": "c2",
                        "subagentType": "plan",
                        "title": "重复",
                        "status": "success",
                        "startedAt": 50,
                        "endedAt": 200
                    },
                    {
                        "childSessionId": "c3",
                        "subagentType": "coder",
                        "title": "实现",
                        "status": "failed",
                        "startedAt": 20,
                        "endedAt": 80
                    }
                ]
            }
        })));
        assert_eq!(merged.revision, 4);
        assert_eq!(merged.running.len(), 0);
        assert_eq!(merged.ended.len(), 2);
        assert_eq!(merged.ended[1].child_session_id, "c3");
        assert_eq!(merged.ended[1].status_label(), "失败");
        assert_eq!(merged.ended_total, 3);
        assert!(merged.next_cursor.is_none());
        assert!(parse_subagent_directory(&json!({})).running.is_empty());
        assert_eq!(SubagentDirectory::default().ended_total, 0);
    }
}
