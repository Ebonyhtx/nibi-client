//! 原生壳本地会话任务索引：归档与置顶状态（不影响内核会话存储）。
//!
//! 状态保存在 `~/.nibi/v2/gpui-task-index.json`。归档会话在「全部 / 运行中 / 待交互」
//! 视图中隐藏，只在「归档」筛选下显示；置顶会话在普通视图中排在前面。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskIndex {
    pub archived: BTreeSet<String>,
    pub pinned: BTreeSet<String>,
}

impl TaskIndex {
    pub fn load_from(path: &Path) -> Self {
        let Ok(metadata) = std::fs::metadata(path) else {
            return Self::default();
        };
        if metadata.len() > 1024 * 1024 {
            return Self::default();
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        Self {
            archived: parse_set(&value["archived"]),
            pinned: parse_set(&value["pinned"]),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let Some(parent) = path.parent() else {
            return Err("任务索引缺少父目录。".to_owned());
        };
        std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
        let value = serde_json::json!({
            "archived": self.archived.iter().cloned().collect::<Vec<_>>(),
            "pinned": self.pinned.iter().cloned().collect::<Vec<_>>(),
        });
        let serialized = serde_json::to_vec_pretty(&value)
            .map_err(|error| format!("序列化任务索引失败：{error}"))?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serialized).map_err(|error| format!("写入任务索引失败：{error}"))?;
        std::fs::rename(&temp, path).map_err(|error| format!("替换任务索引失败：{error}"))
    }

    pub fn is_archived(&self, session_id: &str) -> bool {
        self.archived.contains(session_id)
    }

    pub fn is_pinned(&self, session_id: &str) -> bool {
        self.pinned.contains(session_id)
    }

    pub fn set_archived(&mut self, session_id: &str, archived: bool) -> Result<(), String> {
        if archived {
            self.archived.insert(session_id.to_owned());
        } else {
            self.archived.remove(session_id);
        }
        self.persist()
    }

    pub fn set_pinned(&mut self, session_id: &str, pinned: bool) -> Result<(), String> {
        if pinned {
            self.pinned.insert(session_id.to_owned());
        } else {
            self.pinned.remove(session_id);
        }
        self.persist()
    }

    pub fn forget(&mut self, session_id: &str) -> Result<(), String> {
        let archived = self.archived.remove(session_id);
        let pinned = self.pinned.remove(session_id);
        if archived || pinned {
            self.persist()
        } else {
            Ok(())
        }
    }

    fn persist(&self) -> Result<(), String> {
        let Some(path) = config_path() else {
            return Err("找不到用户目录。".to_owned());
        };
        self.save_to(&path)
    }
}

pub fn load_task_index() -> TaskIndex {
    config_path()
        .map(|path| TaskIndex::load_from(&path))
        .unwrap_or_default()
}

fn parse_set(value: &Value) -> BTreeSet<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn config_path() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    }?;
    Some(PathBuf::from(home).join(".nibi/v2/gpui-task-index.json"))
}

#[cfg(test)]
mod tests {
    use super::TaskIndex;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|time| time.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-task-index-{label}-{}-{suffix}/index.json",
            std::process::id()
        ))
    }

    #[test]
    fn saves_and_loads_archive_and_pin_sets() {
        let path = temp_path("roundtrip");
        let mut index = TaskIndex::default();
        index.archived.insert("sess_a".to_owned());
        index.pinned.insert("sess_b".to_owned());
        index.save_to(&path).expect("save");
        let loaded = TaskIndex::load_from(&path);
        assert!(loaded.is_archived("sess_a"));
        assert!(!loaded.is_archived("sess_b"));
        assert!(loaded.is_pinned("sess_b"));
        assert!(!loaded.is_pinned("sess_a"));
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn missing_or_corrupt_file_loads_empty() {
        let path = temp_path("corrupt");
        assert_eq!(TaskIndex::load_from(&path), TaskIndex::default());
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, b"not json").expect("write");
        assert_eq!(TaskIndex::load_from(&path), TaskIndex::default());
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
