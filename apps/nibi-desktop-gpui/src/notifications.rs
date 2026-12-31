//! 内核通知投影（W0-08）：`session/lifecycle/changed` 与遥测通知的解析与有界缓冲。
//!
//! 内核只在已订阅会话上推送生命周期快照；遥测事实（`v4/telemetry/event`、
//! `v4/telemetry/local-ttft`、`process/*`）是密集通知，壳侧只保留最近若干条供诊断面板展示，
//! 不写入日志或持久化，避免把高频事实带进磁盘与凭据面。

use std::collections::VecDeque;

use serde_json::Value;

pub const MAX_TELEMETRY_NOTICES: usize = 64;
const SUMMARY_WIDTH: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleSnapshot {
    pub session_id: String,
    pub state: String,
    pub generation: u64,
    pub revision: u64,
    pub last_error: Option<String>,
}

impl LifecycleSnapshot {
    pub fn parse(payload: &Value) -> Option<Self> {
        let session_id = payload["sessionId"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())?;
        let state = payload["state"].as_str().unwrap_or_default().trim();
        if state.is_empty() {
            return None;
        }
        let last_error = payload
            .pointer("/lastError/message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .map(
                |message| match payload.pointer("/lastError/code").and_then(Value::as_str) {
                    Some(code) if !code.is_empty() => format!("{code}: {message}"),
                    _ => message.to_owned(),
                },
            );
        Some(Self {
            session_id: session_id.to_owned(),
            state: state.to_owned(),
            generation: payload["generation"].as_u64().unwrap_or(0),
            revision: payload["revision"].as_u64().unwrap_or(0),
            last_error,
        })
    }

    pub fn is_faulted(&self) -> bool {
        self.state == "faulted"
    }

    pub fn is_ready(&self) -> bool {
        self.state == "ready"
    }

    pub fn is_unloaded(&self) -> bool {
        self.state == "unloaded"
    }

    pub fn label(&self) -> String {
        let mut label = format!(
            "{} · gen {} · rev {}",
            self.state, self.generation, self.revision
        );
        if let Some(error) = &self.last_error {
            label.push_str(&format!(" · {error}"));
        }
        label
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryNotice {
    pub method: String,
    pub kind: Option<String>,
    pub summary: String,
    pub received_at: u64,
}

impl TelemetryNotice {
    pub fn from_payload(method: &str, payload: &Value, received_at: u64) -> Self {
        let kind = payload["kind"]
            .as_str()
            .or_else(|| payload["terminal"].as_str())
            .or_else(|| payload["phase"].as_str())
            .map(str::to_owned);
        let summary = match method {
            "v4/telemetry/local-ttft" => {
                let observation = payload["observationId"].as_str().unwrap_or("-");
                let command = payload["commandId"].as_str().unwrap_or("-");
                let revision = payload["revision"]
                    .as_u64()
                    .map(|revision| revision.to_string())
                    .unwrap_or_else(|| "-".to_owned());
                let terminal = payload["terminal"].as_str().unwrap_or("pending");
                format!("{observation} · cmd {command} · rev {revision} · {terminal}")
            }
            "v4/telemetry/event" => {
                let kind = payload["kind"].as_str().unwrap_or("-");
                let event_id = payload["eventId"].as_str().unwrap_or("-");
                let session = payload["sessionId"].as_str().unwrap_or("-");
                format!("{kind} · {event_id} · {session}")
            }
            _ => truncate(&payload.to_string(), SUMMARY_WIDTH),
        };
        Self {
            method: method.to_owned(),
            kind,
            summary: truncate(&summary, SUMMARY_WIDTH),
            received_at,
        }
    }

    pub fn badge(&self) -> String {
        match self.method.as_str() {
            "v4/telemetry/event" => format!("遥测 {}", self.kind.as_deref().unwrap_or("event")),
            "v4/telemetry/local-ttft" => "TTFT".to_owned(),
            other => other.to_owned(),
        }
    }
}

pub fn push_bounded(queue: &mut VecDeque<TelemetryNotice>, notice: TelemetryNotice) {
    if queue.len() >= MAX_TELEMETRY_NOTICES {
        queue.pop_front();
    }
    queue.push_back(notice);
}

fn truncate(text: &str, width: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(width).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_lifecycle_snapshot_with_error() {
        let snapshot = LifecycleSnapshot::parse(&json!({
            "sessionId": "sess_1",
            "state": "faulted",
            "generation": 3,
            "revision": 9,
            "lastError": {"operation": "ensureReady", "code": "proto.faulted", "message": "boom"}
        }))
        .expect("snapshot");
        assert_eq!(snapshot.session_id, "sess_1");
        assert!(snapshot.is_faulted());
        assert_eq!(snapshot.generation, 3);
        assert_eq!(snapshot.revision, 9);
        assert_eq!(snapshot.last_error.as_deref(), Some("proto.faulted: boom"));
        assert!(snapshot.label().contains("faulted"));
        assert!(snapshot.label().contains("proto.faulted: boom"));

        let ready = LifecycleSnapshot::parse(&json!({
            "sessionId": "sess_1",
            "state": "ready",
            "generation": 1,
            "revision": 2,
            "lastError": null
        }))
        .expect("ready");
        assert!(!ready.is_faulted());
        assert!(ready.is_ready());
        assert!(!ready.is_unloaded());
        assert_eq!(ready.last_error, None);

        assert!(LifecycleSnapshot::parse(&json!({"state": "ready"})).is_none());
        assert!(LifecycleSnapshot::parse(&json!({"sessionId": "s", "state": ""})).is_none());
    }

    #[test]
    fn summarizes_telemetry_notices() {
        let ttft = TelemetryNotice::from_payload(
            "v4/telemetry/local-ttft",
            &json!({
                "observationId": "obs-1",
                "commandId": "cmd-1",
                "revision": 4,
                "terminal": "completed"
            }),
            1234,
        );
        assert_eq!(ttft.badge(), "TTFT");
        assert_eq!(ttft.kind.as_deref(), Some("completed"));
        assert!(ttft.summary.contains("obs-1"));
        assert!(ttft.summary.contains("cmd-1"));
        assert_eq!(ttft.received_at, 1234);

        let fact = TelemetryNotice::from_payload(
            "v4/telemetry/event",
            &json!({"kind": "turn.started", "eventId": "e-1", "sessionId": "s-1"}),
            99,
        );
        assert_eq!(fact.badge(), "遥测 turn.started");
        assert!(fact.summary.contains("turn.started"));

        let long = "x".repeat(500);
        let process =
            TelemetryNotice::from_payload("process/resourceSample", &json!({"pad": long}), 1);
        assert!(process.summary.chars().count() <= SUMMARY_WIDTH + 1);
        assert!(process.summary.ends_with('…'));
    }

    #[test]
    fn keeps_telemetry_buffer_bounded() {
        let mut queue = VecDeque::new();
        for index in 0..(MAX_TELEMETRY_NOTICES + 5) {
            push_bounded(
                &mut queue,
                TelemetryNotice::from_payload(
                    "process/resourceSample",
                    &json!({"i": index}),
                    index as u64,
                ),
            );
        }
        assert_eq!(queue.len(), MAX_TELEMETRY_NOTICES);
        assert_eq!(queue.front().map(|notice| notice.received_at), Some(5));
        assert_eq!(
            queue.back().map(|notice| notice.received_at),
            Some((MAX_TELEMETRY_NOTICES + 4) as u64)
        );
    }
}
