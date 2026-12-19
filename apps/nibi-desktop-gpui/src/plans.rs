//! 历史计划面板：读取 `v4/conversation/plans` 的终态 `ExitPlanMode` 目录（完整投影，不只当前尾部窗口）。

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanHistoryEntry {
    pub row_id: u64,
    pub status: String,
    pub markdown: String,
}

impl PlanHistoryEntry {
    pub fn status_label(&self) -> &str {
        match self.status.as_str() {
            "success" => "已通过",
            "error" => "未通过",
            "cancelled" => "已取消",
            other if !other.is_empty() => other,
            _ => "已结束",
        }
    }

    pub fn line_count(&self) -> usize {
        self.markdown.lines().count().max(1)
    }

    pub fn title(&self) -> String {
        self.markdown
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| {
                let title = line.trim_start_matches('#').trim();
                if title.chars().count() > 64 {
                    let mut short: String = title.chars().take(64).collect();
                    short.push('…');
                    short
                } else {
                    title.to_owned()
                }
            })
            .unwrap_or_else(|| "未命名计划".to_owned())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanHistory {
    pub plans: Vec<PlanHistoryEntry>,
    pub at_seq: u64,
}

impl PlanHistory {
    pub fn entry(&self, row_id: u64) -> Option<&PlanHistoryEntry> {
        self.plans.iter().find(|entry| entry.row_id == row_id)
    }
}

fn plan_markdown(row: &Value) -> Option<String> {
    if let Some(plan) = row["input"]["plan"].as_str() {
        let plan = plan.trim();
        if !plan.is_empty() {
            return Some(plan.to_owned());
        }
    }
    let text = row["inputText"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let parsed: Value = serde_json::from_str(text).ok()?;
    let plan = parsed["plan"].as_str()?.trim();
    (!plan.is_empty()).then(|| plan.to_owned())
}

pub fn parse_plan_history(value: &Value) -> PlanHistory {
    let plans = value["plans"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let markdown = plan_markdown(row)?;
                    Some(PlanHistoryEntry {
                        row_id: row["rowId"].as_u64()?,
                        status: row["status"]
                            .as_str()
                            .filter(|status| !status.is_empty())
                            .unwrap_or("success")
                            .to_owned(),
                        markdown,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    PlanHistory {
        plans,
        at_seq: value["atSeq"].as_u64().unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_plan_history;
    use serde_json::json;

    #[test]
    fn parses_terminal_plans_from_input_and_input_text() {
        let history = parse_plan_history(&json!({
            "atSeq": 42,
            "plans": [
                {
                    "rowId": 9,
                    "kind": "toolCall",
                    "toolName": "ExitPlanMode",
                    "status": "error",
                    "inputText": "{\"plan\":\"# 第二版计划\\n\\n1. 改界面\"}"
                },
                {
                    "rowId": 5,
                    "kind": "toolCall",
                    "toolName": "ExitPlanMode",
                    "status": "success",
                    "input": {"plan": "## 第一版计划\n- 做数据"}
                },
                {
                    "rowId": 7,
                    "kind": "toolCall",
                    "toolName": "ExitPlanMode",
                    "status": "cancelled",
                    "inputText": "{\"plan\":\"   \"}"
                }
            ]
        }));
        assert_eq!(history.at_seq, 42);
        assert_eq!(history.plans.len(), 2);
        assert_eq!(history.plans[0].row_id, 9);
        assert_eq!(history.plans[0].status_label(), "未通过");
        assert_eq!(history.plans[0].title(), "第二版计划");
        assert_eq!(history.plans[0].line_count(), 3);
        assert_eq!(history.plans[1].row_id, 5);
        assert_eq!(history.plans[1].status_label(), "已通过");
        assert_eq!(history.plans[1].title(), "第一版计划");
        assert_eq!(
            history.entry(5).map(|entry| entry.markdown.as_str()),
            Some("## 第一版计划\n- 做数据")
        );
        assert!(history.entry(7).is_none());
    }
}
