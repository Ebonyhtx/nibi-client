//! 「用量」面板：`v4/conversation/usage`（本会话）与 `v4/usage/stats`（应用级区间统计）
//! 的投影，只保留面板展示需要的指标。

use serde_json::Value;

use crate::model::compact_tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageRange {
    Session,
    Week,
    Month,
    All,
}

impl UsageRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Session => "本会话",
            Self::Week => "近 7 天",
            Self::Month => "近 30 天",
            Self::All => "全部",
        }
    }

    pub fn stats_range(self) -> Option<&'static str> {
        match self {
            Self::Session => None,
            Self::Week => Some("7d"),
            Self::Month => Some("30d"),
            Self::All => Some("all"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Session => Self::Week,
            Self::Week => Self::Month,
            Self::Month => Self::All,
            Self::All => Self::Session,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageView {
    pub heading: String,
    pub metrics: Vec<(String, String)>,
    pub models: Vec<(String, String)>,
    pub tools: Vec<(String, String)>,
}

impl UsageView {
    fn push_metric(&mut self, label: &str, value: impl Into<String>) {
        self.metrics.push((label.to_owned(), value.into()));
    }
}

pub fn format_session_usage(session_id: &str, value: &Value) -> UsageView {
    let mut view = UsageView {
        heading: format!("本会话用量 · {session_id}"),
        ..Default::default()
    };
    let input = value["inputTokens"].as_u64().unwrap_or(0);
    let cache_creation = value["cacheCreationTokens"].as_u64().unwrap_or(0);
    let cache_read = value["cacheReadTokens"].as_u64().unwrap_or(0);
    view.push_metric(
        "总 Token",
        compact_tokens(value["totalTokens"].as_u64().unwrap_or(0)),
    );
    view.push_metric("输入", compact_tokens(input));
    view.push_metric(
        "输出",
        compact_tokens(value["outputTokens"].as_u64().unwrap_or(0)),
    );
    view.push_metric(
        "推理",
        compact_tokens(value["reasoningTokens"].as_u64().unwrap_or(0)),
    );
    view.push_metric("缓存读取", compact_tokens(cache_read));
    view.push_metric("缓存写入", compact_tokens(cache_creation));
    view.push_metric(
        "缓存命中率",
        format_rate(value["cacheHitRate"].as_f64().unwrap_or_else(|| {
            let denominator = if input > 0 {
                input
            } else {
                cache_creation.saturating_add(cache_read)
            };
            if denominator > 0 {
                cache_read as f64 / denominator as f64
            } else {
                0.0
            }
        })),
    );
    view.push_metric(
        "模型请求",
        format!(
            "{} 次（失败 {}）",
            value["modelRequestCount"].as_u64().unwrap_or(0),
            value["modelErrorCount"].as_u64().unwrap_or(0)
        ),
    );
    view
}

pub fn format_app_usage(range_label: &str, value: &Value) -> UsageView {
    let summary = &value["summary"];
    let mut view = UsageView {
        heading: format!("用量 · {range_label}"),
        ..Default::default()
    };
    view.push_metric(
        "总 Token",
        compact_tokens(summary["totalTokens"].as_u64().unwrap_or(0)),
    );
    view.push_metric(
        "输入 / 输出",
        format!(
            "{} / {}",
            compact_tokens(summary["inputTokens"].as_u64().unwrap_or(0)),
            compact_tokens(summary["outputTokens"].as_u64().unwrap_or(0))
        ),
    );
    view.push_metric(
        "推理 / 缓存读",
        format!(
            "{} / {}",
            compact_tokens(summary["reasoningTokens"].as_u64().unwrap_or(0)),
            compact_tokens(summary["cacheReadTokens"].as_u64().unwrap_or(0))
        ),
    );
    view.push_metric(
        "缓存命中率",
        format_rate(summary["cacheHitRate"].as_f64().unwrap_or(0.0)),
    );
    view.push_metric(
        "会话 / 回合",
        format!(
            "{} / {}",
            summary["totalSessions"].as_u64().unwrap_or(0),
            summary["totalTurns"].as_u64().unwrap_or(0)
        ),
    );
    view.push_metric(
        "工具调用",
        format!(
            "{} 次（错误率 {}）",
            summary["toolCallCount"].as_u64().unwrap_or(0),
            format_rate(summary["toolErrorRate"].as_f64().unwrap_or(0.0))
        ),
    );
    view.push_metric(
        "模型错误率",
        format_rate(summary["modelErrorRate"].as_f64().unwrap_or(0.0)),
    );
    view.push_metric(
        "平均首 token / 回合",
        format!(
            "{} / {}",
            format_duration_ms(summary["avgTimeToFirstTokenMs"].as_u64().unwrap_or(0)),
            format_duration_ms(summary["avgTurnDurationMs"].as_u64().unwrap_or(0))
        ),
    );
    view.push_metric(
        "活跃 / 连续天数",
        format!(
            "{} 天 / 当前 {} 天（最长 {} 天）",
            summary["activeDays"].as_u64().unwrap_or(0),
            summary["currentStreakDays"].as_u64().unwrap_or(0),
            summary["longestStreakDays"].as_u64().unwrap_or(0)
        ),
    );
    if let Some(models) = value["models"].as_array() {
        for model in models.iter().take(8) {
            let Some(model_id) = model["modelId"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            view.models.push((
                model_id.to_owned(),
                format!(
                    "{} · {} · {} 次",
                    compact_tokens(model["totalTokens"].as_u64().unwrap_or(0)),
                    format_rate(model["share"].as_f64().unwrap_or(0.0)),
                    model["requestCount"].as_u64().unwrap_or(0)
                ),
            ));
        }
    }
    if let Some(tools) = value["tools"].as_array() {
        for tool in tools.iter().take(8) {
            let Some(name) = tool["toolName"].as_str().filter(|name| !name.is_empty()) else {
                continue;
            };
            view.tools.push((
                name.to_owned(),
                format!(
                    "{} 次 · 错误 {} · 平均 {}",
                    tool["callCount"].as_u64().unwrap_or(0),
                    format_rate(tool["errorRate"].as_f64().unwrap_or(0.0)),
                    format_duration_ms(tool["avgDurationMs"].as_u64().unwrap_or(0))
                ),
            ));
        }
    }
    view
}

pub fn format_rate(rate: f64) -> String {
    let percent = (rate * 100.0).clamp(0.0, 100.0);
    if (percent.fract() * 10.0).round() == 0.0 {
        format!("{percent:.0}%")
    } else {
        format!("{percent:.1}%")
    }
}

pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        let total_seconds = ms / 1_000;
        format!("{}m{:02}s", total_seconds / 60, total_seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        UsageRange, UsageView, format_app_usage, format_duration_ms, format_rate,
        format_session_usage,
    };
    use serde_json::json;

    #[test]
    fn cycles_usage_ranges_and_maps_stats_keys() {
        assert_eq!(UsageRange::Session.next(), UsageRange::Week);
        assert_eq!(UsageRange::Week.next(), UsageRange::Month);
        assert_eq!(UsageRange::Month.next(), UsageRange::All);
        assert_eq!(UsageRange::All.next(), UsageRange::Session);
        assert_eq!(UsageRange::Session.stats_range(), None);
        assert_eq!(UsageRange::Week.stats_range(), Some("7d"));
        assert_eq!(UsageRange::All.stats_range(), Some("all"));
        assert_eq!(UsageRange::Month.label(), "近 30 天");
    }

    #[test]
    fn formats_session_usage() {
        let view = format_session_usage(
            "session_1",
            &json!({
                "sessionId": "session_1",
                "totalTokens": 1_500_000,
                "inputTokens": 1_000_000,
                "outputTokens": 30_000,
                "reasoningTokens": 5_000,
                "cacheCreationTokens": 200_000,
                "cacheReadTokens": 800_000,
                "modelRequestCount": 12,
                "modelErrorCount": 1
            }),
        );
        assert_eq!(view.heading, "本会话用量 · session_1");
        assert_eq!(view.metrics[0], ("总 Token".to_owned(), "1.5M".to_owned()));
        assert_eq!(view.metrics[6], ("缓存命中率".to_owned(), "80%".to_owned()));
        assert_eq!(
            view.metrics[7],
            ("模型请求".to_owned(), "12 次（失败 1）".to_owned())
        );
        assert_eq!(UsageView::default().metrics.len(), 0);
    }

    #[test]
    fn formats_app_usage_models_and_tools() {
        let view = format_app_usage(
            "近 7 天",
            &json!({
                "summary": {
                    "totalTokens": 42_000,
                    "inputTokens": 30_000,
                    "outputTokens": 12_000,
                    "reasoningTokens": 1_000,
                    "cacheReadTokens": 15_000,
                    "cacheHitRate": 0.5,
                    "totalSessions": 3,
                    "totalTurns": 9,
                    "toolCallCount": 20,
                    "toolErrorRate": 0.1,
                    "modelErrorRate": 0.0,
                    "avgTimeToFirstTokenMs": 450,
                    "avgTurnDurationMs": 4_200,
                    "activeDays": 4,
                    "currentStreakDays": 2,
                    "longestStreakDays": 3
                },
                "models": [
                    {"modelId": "nibi/glm-5", "totalTokens": 42_000, "share": 1.0, "requestCount": 9},
                    {"modelId": ""}
                ],
                "tools": [
                    {"toolName": "Bash", "callCount": 12, "errorRate": 0.0, "avgDurationMs": 1_500}
                ]
            }),
        );
        assert_eq!(view.heading, "用量 · 近 7 天");
        assert_eq!(
            view.metrics[1],
            ("输入 / 输出".to_owned(), "30k / 12k".to_owned())
        );
        assert_eq!(view.models.len(), 1);
        assert_eq!(view.models[0].0, "nibi/glm-5");
        assert!(view.models[0].1.contains("100%") && view.models[0].1.contains("9 次"));
        assert_eq!(view.tools.len(), 1);
        assert!(view.tools[0].1.contains("平均 1.5s"));
        assert_eq!(format_rate(0.125), "12.5%");
        assert_eq!(format_duration_ms(500), "500ms");
        assert_eq!(format_duration_ms(65_000), "1m05s");
    }
}
