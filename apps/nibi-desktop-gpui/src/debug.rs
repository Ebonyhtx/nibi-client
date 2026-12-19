//! 会话诊断面板：投影 `session/debug` 的轮次用量、缓存命中率与模型请求网络事件。

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cached_write_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugRound {
    pub event_key: String,
    pub request_id: String,
    pub request_index: u64,
    pub recorded_at: u64,
    pub usage: DebugUsage,
    pub hit_rate: Option<f64>,
    pub tokens_per_second: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugNetworkEntry {
    pub event_key: String,
    pub trace_id: String,
    pub recorded_at: u64,
    pub status_type: String,
    pub request_id: Option<String>,
    pub provider_id: Option<String>,
    pub provider_kind: Option<String>,
    pub model_id: Option<String>,
    pub transport: Option<String>,
    pub query_source: Option<String>,
    pub attempt: Option<u64>,
    pub max_attempts: Option<u64>,
    pub status_code: Option<u64>,
    pub duration_ms: Option<u64>,
    pub delay_ms: Option<u64>,
    pub idle_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub reason: Option<String>,
    pub retryable: Option<bool>,
    pub message: Option<String>,
    pub request_header_count: u64,
    pub response_header_count: u64,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
}

impl DebugNetworkEntry {
    pub fn status_label(&self) -> &str {
        match self.status_type.as_str() {
            "model_request_started" => "请求开始",
            "model_request_completed" => "请求完成",
            "model_request_failed" => "请求失败",
            "model_retry_scheduled" => "计划重试",
            "model_stream_stalled" => "流停滞",
            other if !other.is_empty() => other,
            _ => "未知事件",
        }
    }

    pub fn identity(&self) -> &str {
        self.request_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(self.event_key.as_str())
    }

    pub fn provider(&self) -> Option<&str> {
        self.provider_id
            .as_deref()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                self.provider_kind
                    .as_deref()
                    .filter(|value| !value.is_empty())
            })
    }

    pub fn attempt_label(&self) -> Option<String> {
        let attempt = self.attempt?;
        Some(match self.max_attempts {
            Some(0) => format!("{attempt}/∞"),
            Some(max) => format!("{attempt}/{max}"),
            None => attempt.to_string(),
        })
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms.or(self.idle_ms)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugCache {
    pub request_count: u64,
    pub total_input_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub hit_rate: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionDebug {
    pub session_id: String,
    pub rounds: Vec<DebugRound>,
    pub network_entries: Vec<DebugNetworkEntry>,
    pub cache: Option<DebugCache>,
}

fn optional_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn parse_headers(value: &Value) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = value
        .as_object()
        .map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    let value = value.as_str()?;
                    Some((key.clone(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    headers.sort_by(|left, right| left.0.cmp(&right.0));
    headers
}

fn parse_round(value: &Value) -> Option<DebugRound> {
    let request_index = value["requestIndex"].as_u64()?;
    let usage = &value["usage"];
    Some(DebugRound {
        event_key: value["eventKey"].as_str().unwrap_or_default().to_owned(),
        request_id: value["requestId"].as_str().unwrap_or_default().to_owned(),
        request_index,
        recorded_at: value["recordedAt"].as_u64().unwrap_or(0),
        usage: DebugUsage {
            input_tokens: usage["inputTokens"].as_u64(),
            output_tokens: usage["outputTokens"].as_u64(),
            total_tokens: usage["totalTokens"].as_u64(),
            reasoning_tokens: usage["reasoningTokens"].as_u64(),
            cached_input_tokens: usage["cachedInputTokens"].as_u64(),
            cached_write_input_tokens: usage["cachedWriteInputTokens"].as_u64(),
        },
        hit_rate: value["hitRate"]
            .as_f64()
            .filter(|rate| rate.is_finite() && *rate >= 0.0),
        tokens_per_second: value["tokensPerSecond"]
            .as_f64()
            .filter(|rate| rate.is_finite() && *rate >= 0.0),
    })
}

fn parse_network_entry(value: &Value) -> Option<DebugNetworkEntry> {
    let status_type = value["statusType"].as_str()?.trim();
    if status_type.is_empty() {
        return None;
    }
    Some(DebugNetworkEntry {
        event_key: value["eventKey"].as_str().unwrap_or_default().to_owned(),
        trace_id: value["traceId"].as_str().unwrap_or_default().to_owned(),
        recorded_at: value["recordedAt"].as_u64().unwrap_or(0),
        status_type: status_type.to_owned(),
        request_id: optional_string(&value["requestId"]),
        provider_id: optional_string(&value["providerId"]),
        provider_kind: optional_string(&value["providerKind"]),
        model_id: optional_string(&value["modelId"]),
        transport: optional_string(&value["transport"]),
        query_source: optional_string(&value["querySource"]),
        attempt: value["attempt"].as_u64(),
        max_attempts: value["maxAttempts"].as_u64(),
        status_code: value["statusCode"].as_u64(),
        duration_ms: value["durationMs"].as_u64(),
        delay_ms: value["delayMs"].as_u64(),
        idle_ms: value["idleMs"].as_u64(),
        timeout_ms: value["timeoutMs"].as_u64(),
        reason: optional_string(&value["reason"]),
        retryable: value["retryable"].as_bool(),
        message: optional_string(&value["message"]),
        request_header_count: value["requestHeaderCount"].as_u64().unwrap_or(0),
        response_header_count: value["responseHeaderCount"].as_u64().unwrap_or(0),
        request_headers: parse_headers(&value["requestHeaders"]),
        response_headers: parse_headers(&value["responseHeaders"]),
    })
}

pub fn parse_session_debug(value: &Value) -> SessionDebug {
    let rounds = value["rounds"]
        .as_array()
        .map(|items| items.iter().filter_map(parse_round).collect())
        .unwrap_or_default();
    let network_entries = value["networkEntries"]
        .as_array()
        .map(|items| items.iter().filter_map(parse_network_entry).collect())
        .unwrap_or_default();
    let cache = value["cache"].as_object().map(|cache| DebugCache {
        request_count: cache
            .get("hitRateRequestCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_input_tokens: cache
            .get("totalInputTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_cache_read_tokens: cache
            .get("totalCacheReadTokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        hit_rate: cache
            .get("hitRate")
            .and_then(Value::as_f64)
            .filter(|rate| rate.is_finite() && *rate >= 0.0),
    });
    SessionDebug {
        session_id: value["sessionId"].as_str().unwrap_or_default().to_owned(),
        rounds,
        network_entries,
        cache,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildProcessEntry {
    pub pid: u64,
    pub server_name: String,
    pub mcp_source: String,
    pub plugin_name: Option<String>,
}

impl ChildProcessEntry {
    pub fn label(&self) -> String {
        let mut parts = vec![self.server_name.clone(), format!("PID {}", self.pid)];
        if !self.mcp_source.is_empty() {
            parts.push(format!("来源 {}", self.mcp_source));
        }
        if let Some(plugin) = &self.plugin_name {
            parts.push(format!("插件 {plugin}"));
        }
        parts.join(" · ")
    }
}

pub fn parse_child_processes(value: &Value) -> Vec<ChildProcessEntry> {
    value["processes"]
        .as_array()
        .map(|processes| {
            processes
                .iter()
                .filter_map(|process| {
                    let pid = process["pid"].as_u64()?;
                    let server_name = process["serverName"]
                        .as_str()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .unwrap_or("MCP 服务器")
                        .to_owned();
                    Some(ChildProcessEntry {
                        pid,
                        server_name,
                        mcp_source: process["mcpSource"].as_str().unwrap_or_default().to_owned(),
                        plugin_name: process["pluginName"]
                            .as_str()
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                            .map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{parse_child_processes, parse_session_debug};
    use serde_json::json;

    #[test]
    fn parses_mcp_child_processes() {
        let processes = parse_child_processes(&json!({
            "processes": [
                {
                    "pid": 4242,
                    "serverName": "filesystem",
                    "mcpSource": "workspace-config",
                    "pluginName": "office"
                },
                {"pid": 7, "serverName": " ", "mcpSource": "session"},
                {"serverName": "missing-pid"}
            ]
        }));
        assert_eq!(processes.len(), 2);
        assert_eq!(
            processes[0].label(),
            "filesystem · PID 4242 · 来源 workspace-config · 插件 office"
        );
        assert_eq!(processes[1].server_name, "MCP 服务器");
        assert_eq!(processes[1].plugin_name, None);
        assert!(parse_child_processes(&json!(null)).is_empty());
    }

    #[test]
    fn parses_rounds_network_entries_and_cache() {
        let debug = parse_session_debug(&json!({
            "sessionId": "sess_1",
            "rounds": [
                {
                    "eventKey": "round:1",
                    "requestId": "round:1",
                    "requestIndex": 1,
                    "recordedAt": 1000,
                    "usage": {
                        "inputTokens": 1200,
                        "outputTokens": 300,
                        "totalTokens": 1500,
                        "cachedInputTokens": 800
                    },
                    "hitRate": 0.666,
                    "generationDurationMs": null,
                    "tokensPerSecond": null
                },
                {"eventKey": "missing-index"}
            ],
            "networkEntries": [
                {
                    "eventKey": "evt_1",
                    "traceId": "trace_1",
                    "recordedAt": 2000,
                    "statusType": "model_request_failed",
                    "requestId": "req_1",
                    "providerId": "p1",
                    "modelId": "m1",
                    "attempt": 2,
                    "maxAttempts": 3,
                    "statusCode": 429,
                    "durationMs": 540,
                    "reason": "rate_limited",
                    "retryable": true,
                    "message": "too many requests",
                    "requestHeaders": {"x-b": "2", "x-a": "1"},
                    "responseHeaders": {},
                    "requestHeaderCount": 2,
                    "responseHeaderCount": 0
                },
                {"eventKey": "unknown-status", "recordedAt": 1}
            ],
            "cache": {
                "hitRateRequestCount": 1,
                "totalInputTokens": 1200,
                "totalCacheReadTokens": 800,
                "hitRate": 0.666
            }
        }));
        assert_eq!(debug.session_id, "sess_1");
        assert_eq!(debug.rounds.len(), 1);
        assert_eq!(debug.rounds[0].request_index, 1);
        assert_eq!(debug.rounds[0].usage.input_tokens, Some(1200));
        assert_eq!(debug.rounds[0].usage.cached_input_tokens, Some(800));
        assert_eq!(debug.rounds[0].hit_rate, Some(0.666));
        assert_eq!(debug.network_entries.len(), 1);
        let entry = &debug.network_entries[0];
        assert_eq!(entry.status_label(), "请求失败");
        assert_eq!(entry.identity(), "req_1");
        assert_eq!(entry.provider(), Some("p1"));
        assert_eq!(entry.attempt_label().as_deref(), Some("2/3"));
        assert_eq!(entry.duration_ms(), Some(540));
        assert_eq!(entry.reason.as_deref(), Some("rate_limited"));
        assert_eq!(entry.request_headers.len(), 2);
        assert_eq!(entry.request_headers[0], ("x-a".to_owned(), "1".to_owned()));
        assert_eq!(entry.request_headers[1], ("x-b".to_owned(), "2".to_owned()));
        assert_eq!(entry.response_headers.len(), 0);
        let cache = debug.cache.expect("cache");
        assert_eq!(cache.request_count, 1);
        assert_eq!(cache.total_input_tokens, 1200);
        assert_eq!(cache.total_cache_read_tokens, 800);
        assert_eq!(cache.hit_rate, Some(0.666));
    }

    #[test]
    fn empty_snapshot_and_attempt_special_cases() {
        let debug = parse_session_debug(
            &json!({"sessionId": "s", "rounds": [], "networkEntries": [], "cache": null}),
        );
        assert!(debug.rounds.is_empty());
        assert!(debug.network_entries.is_empty());
        assert!(debug.cache.is_none());

        let entry = super::DebugNetworkEntry {
            attempt: Some(2),
            max_attempts: Some(0),
            ..Default::default()
        };
        assert_eq!(entry.attempt_label().as_deref(), Some("2/∞"));
        assert_eq!(entry.status_label(), "未知事件");
        assert_eq!(entry.identity(), "");
    }
}
