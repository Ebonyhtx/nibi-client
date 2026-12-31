//! 存储清理面板：测量并永久删除所选会话存储与工作区记忆文件（`v4/storage/sessionData/*`）。

use std::collections::BTreeSet;

use serde_json::Value;

use crate::model::format_attachment_bytes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageSessionEntry {
    pub session_id: String,
    pub bytes: u64,
}

impl StorageSessionEntry {
    pub fn size_label(&self) -> String {
        format_attachment_bytes(self.bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageMemoryEntry {
    pub workspace_path: String,
    pub bytes: u64,
}

impl StorageMemoryEntry {
    pub fn size_label(&self) -> String {
        format_attachment_bytes(self.bytes)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StorageMeasure {
    pub sessions: Vec<StorageSessionEntry>,
    pub memory: Vec<StorageMemoryEntry>,
}

impl StorageMeasure {
    pub fn total_bytes(&self) -> u64 {
        self.sessions
            .iter()
            .map(|entry| entry.bytes)
            .chain(self.memory.iter().map(|entry| entry.bytes))
            .sum()
    }
}

pub fn parse_storage_measure(value: &Value) -> StorageMeasure {
    let mut sessions: Vec<StorageSessionEntry> = value["sessions"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let session_id = item["sessionId"].as_str()?.trim();
                    if session_id.is_empty() {
                        return None;
                    }
                    Some(StorageSessionEntry {
                        session_id: session_id.to_owned(),
                        bytes: item["bytes"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    sessions.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.session_id.cmp(&right.session_id))
    });
    let mut memory: Vec<StorageMemoryEntry> = value["memory"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let workspace_path = item["workspacePath"].as_str()?.trim();
                    if workspace_path.is_empty() {
                        return None;
                    }
                    Some(StorageMemoryEntry {
                        workspace_path: workspace_path.to_owned(),
                        bytes: item["bytes"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    memory.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.workspace_path.cmp(&right.workspace_path))
    });
    StorageMeasure { sessions, memory }
}

/// 默认勾选安全项：非运行中且确有字节的会话，以及有字节的工作区记忆目录。
pub fn default_storage_selection(
    measure: &StorageMeasure,
    running_sessions: &BTreeSet<String>,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let sessions = measure
        .sessions
        .iter()
        .filter(|entry| entry.bytes > 0 && !running_sessions.contains(&entry.session_id))
        .map(|entry| entry.session_id.clone())
        .collect();
    let directories = measure
        .memory
        .iter()
        .filter(|entry| entry.bytes > 0)
        .map(|entry| entry.workspace_path.clone())
        .collect();
    (sessions, directories)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePurgeKept {
    pub session_id: String,
    pub reason: String,
}

impl StoragePurgeKept {
    pub fn reason_label(&self) -> &str {
        match self.reason.as_str() {
            "running" => "运行中，由内核保留",
            "referenced" => "仍被其他会话引用，已保留",
            other if !other.is_empty() => other,
            _ => "已保留",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePurgeFailure {
    pub session_id: Option<String>,
    pub workspace_path: Option<String>,
    pub code: String,
}

impl StoragePurgeFailure {
    pub fn target_label(&self) -> String {
        self.session_id
            .clone()
            .or_else(|| self.workspace_path.clone())
            .unwrap_or_else(|| "未知目标".to_owned())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoragePurgeResult {
    pub deleted: Vec<StorageSessionEntry>,
    pub kept: Vec<StoragePurgeKept>,
    pub failed: Vec<StoragePurgeFailure>,
    pub memory: Vec<StorageMemoryEntry>,
}

impl StoragePurgeResult {
    pub fn freed_bytes(&self) -> u64 {
        self.deleted
            .iter()
            .map(|entry| entry.bytes)
            .chain(self.memory.iter().map(|entry| entry.bytes))
            .sum()
    }

    pub fn freed_label(&self) -> String {
        format_attachment_bytes(self.freed_bytes())
    }
}

pub fn parse_storage_purge(value: &Value) -> StoragePurgeResult {
    let deleted = value["deleted"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let session_id = item["sessionId"].as_str()?.trim();
                    if session_id.is_empty() {
                        return None;
                    }
                    Some(StorageSessionEntry {
                        session_id: session_id.to_owned(),
                        bytes: item["bytes"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let kept = value["kept"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let session_id = item["sessionId"].as_str()?.trim();
                    if session_id.is_empty() {
                        return None;
                    }
                    Some(StoragePurgeKept {
                        session_id: session_id.to_owned(),
                        reason: item["reason"].as_str().unwrap_or_default().to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let failed = value["failed"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let code = item["code"].as_str()?.trim();
                    if code.is_empty() {
                        return None;
                    }
                    Some(StoragePurgeFailure {
                        session_id: item["sessionId"]
                            .as_str()
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned),
                        workspace_path: item["workspacePath"]
                            .as_str()
                            .map(str::trim)
                            .filter(|path| !path.is_empty())
                            .map(str::to_owned),
                        code: code.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let memory = parse_storage_measure(&serde_json::json!({"memory": value["memory"]})).memory;
    StoragePurgeResult {
        deleted,
        kept,
        failed,
        memory,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        StoragePurgeResult, default_storage_selection, parse_storage_measure, parse_storage_purge,
    };
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn parses_measure_sorted_and_defaults_skip_running_and_empty() {
        let measure = parse_storage_measure(&json!({
            "sessions": [
                {"sessionId": "s_zero", "bytes": 0},
                {"sessionId": "s_big", "bytes": 4096},
                {"sessionId": "s_running", "bytes": 8192},
                {"sessionId": "", "bytes": 1}
            ],
            "memory": [
                {"workspacePath": "D:/b", "bytes": 10},
                {"workspacePath": "D:/a", "bytes": 2048}
            ]
        }));
        assert_eq!(measure.sessions.len(), 3);
        assert_eq!(measure.sessions[0].session_id, "s_running");
        assert_eq!(measure.sessions[1].size_label(), "4 KB");
        assert_eq!(measure.memory[0].workspace_path, "D:/a");
        assert_eq!(measure.total_bytes(), 8192 + 4096 + 10 + 2048);

        let running = BTreeSet::from(["s_running".to_owned()]);
        let (sessions, directories) = default_storage_selection(&measure, &running);
        assert_eq!(sessions, BTreeSet::from(["s_big".to_owned()]));
        assert_eq!(
            directories,
            BTreeSet::from(["D:/a".to_owned(), "D:/b".to_owned()])
        );
    }

    #[test]
    fn parses_purge_result_and_freed_bytes() {
        let result = parse_storage_purge(&json!({
            "deleted": [{"sessionId": "s1", "bytes": 2048}],
            "kept": [
                {"sessionId": "s2", "reason": "running"},
                {"sessionId": "s3", "reason": "referenced"}
            ],
            "failed": [
                {"sessionId": "s4", "code": "io"},
                {"workspacePath": "D:/a", "code": "busy"},
                {"code": ""}
            ],
            "memory": [{"workspacePath": "D:/a", "bytes": 1024}]
        }));
        assert_eq!(result.deleted.len(), 1);
        assert_eq!(result.kept[0].reason_label(), "运行中，由内核保留");
        assert_eq!(result.kept[1].reason_label(), "仍被其他会话引用，已保留");
        assert_eq!(result.failed.len(), 2);
        assert_eq!(result.failed[0].target_label(), "s4");
        assert_eq!(result.failed[1].target_label(), "D:/a");
        assert_eq!(result.freed_bytes(), 3072);
        assert_eq!(result.freed_label(), "3 KB");
        let empty = StoragePurgeResult::default();
        assert_eq!(empty.freed_label(), "0 B");
    }
}
