//! Composer 提示历史（W1-07）：对齐 Node `promptHistory.ts` / `promptHistoryStorage.ts`。
//!
//! 每个工作区最多 30 条，发送前追加（trim 后比较末尾去重），↑/↓ 在“空输入或已在
//! 历史浏览态”时导航；GPUI 把 localStorage 的 per-workspace 映射落到
//! `<config_dir>/gpui-prompt-history.json`。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub const MAX_PROMPT_HISTORY: usize = 30;
const HISTORY_FILE: &str = "gpui-prompt-history.json";
const MAX_HISTORY_FILE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryNavigation {
    pub next_index: Option<usize>,
    pub next_value: String,
    pub should_handle: bool,
}

pub fn append_entry(entries: &[String], entry: &str) -> Vec<String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return entries.to_vec();
    }
    if entries.last().map(|last| last.trim()) == Some(trimmed) {
        return entries.to_vec();
    }
    let mut next = entries.to_vec();
    next.push(trimmed.to_owned());
    if next.len() > MAX_PROMPT_HISTORY {
        next = next.split_off(next.len() - MAX_PROMPT_HISTORY);
    }
    next
}

pub fn navigate(
    entries: &[String],
    current_index: Option<usize>,
    direction: HistoryDirection,
) -> HistoryNavigation {
    if entries.is_empty() {
        return HistoryNavigation {
            next_index: current_index,
            next_value: String::new(),
            should_handle: false,
        };
    }
    match direction {
        HistoryDirection::Up => {
            let next_index = match current_index {
                None => entries.len() - 1,
                Some(index) => index.saturating_sub(1),
            };
            HistoryNavigation {
                next_index: Some(next_index),
                next_value: entries[next_index].clone(),
                should_handle: true,
            }
        }
        HistoryDirection::Down => match current_index {
            None => {
                let next_index = entries.len() - 1;
                HistoryNavigation {
                    next_index: Some(next_index),
                    next_value: entries[next_index].clone(),
                    should_handle: true,
                }
            }
            Some(index) if index >= entries.len() - 1 => HistoryNavigation {
                next_index: None,
                next_value: String::new(),
                should_handle: true,
            },
            Some(index) => HistoryNavigation {
                next_index: Some(index + 1),
                next_value: entries[index + 1].clone(),
                should_handle: true,
            },
        },
    }
}

fn normalize_entries(value: &Value) -> Vec<String> {
    let items = value.as_array().cloned().unwrap_or_default();
    let mut entries = items
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if entries.len() > MAX_PROMPT_HISTORY {
        entries = entries.split_off(entries.len() - MAX_PROMPT_HISTORY);
    }
    entries
}

pub fn history_file_path() -> Option<PathBuf> {
    crate::paths::ShellPaths::resolve().map(|paths| paths.config_dir().join(HISTORY_FILE))
}

pub fn load_entries_at(path: &Path, workspace_key: &str) -> Vec<String> {
    let Ok(metadata) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if metadata.len() > MAX_HISTORY_FILE_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    root.get(workspace_key)
        .map(normalize_entries)
        .unwrap_or_default()
}

pub fn save_entries_at(path: &Path, workspace_key: &str, entries: &[String]) -> Result<(), String> {
    let mut root = if let Ok(text) = std::fs::read_to_string(path) {
        serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if !root.is_object() {
        root = Value::Object(Map::new());
    }
    let map = root.as_object_mut().expect("object");
    let normalized = entries
        .iter()
        .map(|entry| entry.trim())
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let normalized = if normalized.len() > MAX_PROMPT_HISTORY {
        normalized[normalized.len() - MAX_PROMPT_HISTORY..].to_vec()
    } else {
        normalized
    };
    map.insert(
        workspace_key.to_owned(),
        Value::Array(normalized.into_iter().map(Value::String).collect()),
    );
    let text = serde_json::to_vec(&root).map_err(|error| format!("序列化提示历史失败：{error}"))?;
    if text.len() as u64 > MAX_HISTORY_FILE_BYTES {
        return Err("提示历史文件过大".to_owned());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建提示历史目录失败：{error}"))?;
    }
    let temp = path.with_extension(format!("json.{}.tmp", crate::project_storage::new_uuid()));
    std::fs::write(&temp, &text).map_err(|error| format!("写入提示历史失败：{error}"))?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("替换提示历史失败：{error}"));
    }
    Ok(())
}

pub fn load_entries(workspace: &Path) -> Vec<String> {
    let Some(path) = history_file_path() else {
        return Vec::new();
    };
    load_entries_at(&path, &workspace.to_string_lossy())
}

pub fn save_entries(workspace: &Path, entries: &[String]) -> Result<(), String> {
    let Some(path) = history_file_path() else {
        return Err("找不到配置目录".to_owned());
    };
    save_entries_at(&path, &workspace.to_string_lossy(), entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_trims_dedupes_consecutive_and_caps() {
        let mut entries: Vec<String> = Vec::new();
        entries = append_entry(&entries, "  hello  ");
        assert_eq!(entries, vec!["hello"]);
        entries = append_entry(&entries, "hello");
        assert_eq!(entries, vec!["hello"]);
        entries = append_entry(&entries, "world");
        assert_eq!(entries, vec!["hello", "world"]);
        entries = append_entry(&entries, "hello");
        assert_eq!(entries, vec!["hello", "world", "hello"]);
        entries = append_entry(&entries, "   ");
        assert_eq!(entries, vec!["hello", "world", "hello"]);
        for index in 0..40 {
            entries = append_entry(&entries, &format!("entry-{index}"));
        }
        assert_eq!(entries.len(), MAX_PROMPT_HISTORY);
        assert_eq!(entries.last().map(String::as_str), Some("entry-39"));
    }

    #[test]
    fn navigates_up_and_down_like_node() {
        let entries = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let up = navigate(&entries, None, HistoryDirection::Up);
        assert_eq!(up.next_index, Some(2));
        assert_eq!(up.next_value, "c");
        assert!(up.should_handle);
        let up = navigate(&entries, Some(0), HistoryDirection::Up);
        assert_eq!(up.next_index, Some(0));
        let down = navigate(&entries, Some(2), HistoryDirection::Down);
        assert_eq!(down.next_index, None);
        assert_eq!(down.next_value, "");
        let down = navigate(&entries, None, HistoryDirection::Down);
        assert_eq!(down.next_index, Some(2));
        let down = navigate(&entries, Some(0), HistoryDirection::Down);
        assert_eq!(down.next_index, Some(1));
        assert_eq!(down.next_value, "b");
        let empty = navigate(&[], None, HistoryDirection::Up);
        assert!(!empty.should_handle);
        assert_eq!(empty.next_value, "");
    }

    #[test]
    fn persists_per_workspace_and_ignores_corrupt_file() {
        let root = std::env::temp_dir().join(format!(
            "nibi-gpui-history-{}",
            crate::project_storage::new_uuid()
        ));
        std::fs::create_dir_all(&root).expect("mkdir");
        let path = root.join("gpui-prompt-history.json");
        save_entries_at(&path, "/workspace/a", &["one".to_owned(), "two".to_owned()])
            .expect("save a");
        save_entries_at(&path, "/workspace/b", &["other".to_owned()]).expect("save b");
        assert_eq!(load_entries_at(&path, "/workspace/a"), vec!["one", "two"]);
        assert_eq!(load_entries_at(&path, "/workspace/b"), vec!["other"]);
        assert!(load_entries_at(&path, "/workspace/missing").is_empty());
        std::fs::write(&path, "not json").expect("corrupt");
        assert!(load_entries_at(&path, "/workspace/a").is_empty());
        save_entries_at(&path, "/workspace/c", &["recovered".to_owned()]).expect("save c");
        assert_eq!(load_entries_at(&path, "/workspace/c"), vec!["recovered"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
