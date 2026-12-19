//! 原生壳读取与写回 `setting.json`（路径由 `paths::ShellPaths` 解析）的少量偏好。
//!
//! 反向请求每次都会重新读取 setting.json，因此写回后新会话与回复语言立即生效；
//! AskUserQuestion 自动结束开关与完整保留模型 I/O 开关另外通知内核刷新偏好。

use std::path::PathBuf;

use serde_json::{Map, Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSettings {
    pub memory_enabled: bool,
    pub ask_auto_resolution: bool,
    pub full_retention_enabled: bool,
    pub native_search: bool,
    pub tool_search_mode: String,
    pub dynamic_workflow_mode: String,
    pub reply_language: String,
    pub task_auto_archive_enabled: bool,
    pub task_auto_archive_older_than_days: u32,
}

impl Default for NativeSettings {
    fn default() -> Self {
        Self {
            memory_enabled: false,
            ask_auto_resolution: true,
            full_retention_enabled: false,
            native_search: true,
            tool_search_mode: "off".to_owned(),
            dynamic_workflow_mode: "alwaysOn".to_owned(),
            reply_language: String::new(),
            task_auto_archive_enabled: false,
            task_auto_archive_older_than_days: 30,
        }
    }
}

impl NativeSettings {
    pub fn from_value(value: &Value) -> Self {
        Self {
            memory_enabled: value["memoryEnabled"].as_bool().unwrap_or(false),
            ask_auto_resolution: value["askUserQuestionAutoResolutionEnabled"]
                .as_bool()
                .unwrap_or(true),
            full_retention_enabled: value["modelIoFullRetentionEnabled"]
                .as_bool()
                .unwrap_or(false),
            native_search: value["nativeSearchEnhancementsEnabled"]
                .as_bool()
                .unwrap_or(true),
            tool_search_mode: match value["toolSearchMode"].as_str() {
                Some(mode @ ("auto" | "local" | "off")) => mode.to_owned(),
                _ => "off".to_owned(),
            },
            dynamic_workflow_mode: match value["dynamicWorkflowMode"].as_str() {
                Some(mode @ ("disabled" | "onDemand" | "alwaysOn")) => mode.to_owned(),
                _ => "alwaysOn".to_owned(),
            },
            reply_language: value["replyLanguage"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_owned(),
            task_auto_archive_enabled: value["taskAutoArchiveEnabled"].as_bool().unwrap_or(false),
            task_auto_archive_older_than_days: value["taskAutoArchiveOlderThanDays"]
                .as_u64()
                .map(|days| days.max(1) as u32)
                .unwrap_or(30),
        }
    }

    pub fn next_tool_search_mode(&self) -> &'static str {
        match self.tool_search_mode.as_str() {
            "off" => "local",
            "local" => "auto",
            _ => "off",
        }
    }

    pub fn next_dynamic_workflow_mode(&self) -> &'static str {
        match self.dynamic_workflow_mode.as_str() {
            "alwaysOn" => "onDemand",
            "onDemand" => "disabled",
            _ => "alwaysOn",
        }
    }

    pub fn next_auto_archive_days(&self) -> u32 {
        match self.task_auto_archive_older_than_days {
            0..=3 => 7,
            4..=7 => 14,
            8..=14 => 30,
            _ => 3,
        }
    }
}

pub fn load_settings() -> NativeSettings {
    raw_json()
        .map(|value| NativeSettings::from_value(&value))
        .unwrap_or_default()
}

/// 反向请求等协议路径使用的原始 `setting.json`（每次现读，≤4 MiB）。
pub(crate) fn raw_json() -> Option<Value> {
    let path = config_path()?;
    read_value(&path)
}

pub fn update_field(key: &str, value: Option<Value>) -> Result<(), String> {
    update_if_changed(|root| {
        let before = root.clone();
        apply_field(root, key, value);
        *root != before
    })
    .map(|_| ())
}

/// 读-改-写 `setting.json`；仅当 `mutate` 返回 `true` 时原子替换落盘。
pub(crate) fn update_if_changed(mutate: impl FnOnce(&mut Value) -> bool) -> Result<bool, String> {
    let path = config_path().ok_or_else(|| "找不到用户目录".to_owned())?;
    let mut root = read_value(&path)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let changed = mutate(&mut root);
    if !changed {
        return Ok(false);
    }
    write_value(&path, &root)?;
    Ok(true)
}

fn apply_field(root: &mut Value, key: &str, value: Option<Value>) {
    if let Some(map) = root.as_object_mut() {
        set_field(map, key, value);
    }
}

fn set_field(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            map.insert(key.to_owned(), value);
        }
        None => {
            map.remove(key);
        }
    }
}

fn config_path() -> Option<PathBuf> {
    crate::paths::ShellPaths::resolve().map(|paths| paths.settings_file())
}

fn read_value(path: &PathBuf) -> Option<Value> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_value(path: &PathBuf, value: &Value) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("配置文件缺少父目录".to_owned());
    };
    std::fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    let serialized =
        serde_json::to_vec_pretty(value).map_err(|error| format!("序列化配置失败：{error}"))?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serialized).map_err(|error| format!("写入配置失败：{error}"))?;
    std::fs::rename(&temp, path).map_err(|error| format!("替换配置失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_native_settings_with_defaults() {
        let settings = NativeSettings::from_value(&json!({
            "memoryEnabled": true,
            "askUserQuestionAutoResolutionEnabled": false,
            "modelIoFullRetentionEnabled": true,
            "toolSearchMode": "local",
            "dynamicWorkflowMode": "onDemand",
            "replyLanguage": " 简体中文 ",
            "taskAutoArchiveEnabled": true,
            "taskAutoArchiveOlderThanDays": 14
        }));
        assert!(settings.memory_enabled);
        assert!(!settings.ask_auto_resolution);
        assert!(settings.full_retention_enabled);
        assert!(settings.native_search);
        assert_eq!(settings.tool_search_mode, "local");
        assert_eq!(settings.reply_language, "简体中文");
        assert_eq!(settings.next_tool_search_mode(), "auto");
        assert_eq!(settings.dynamic_workflow_mode, "onDemand");
        assert_eq!(settings.next_dynamic_workflow_mode(), "disabled");
        assert!(settings.task_auto_archive_enabled);
        assert_eq!(settings.task_auto_archive_older_than_days, 14);
        assert_eq!(settings.next_auto_archive_days(), 30);
        assert!(!NativeSettings::default().task_auto_archive_enabled);
        assert_eq!(
            NativeSettings::default().task_auto_archive_older_than_days,
            30
        );
        assert_eq!(
            NativeSettings::from_value(&json!({"taskAutoArchiveOlderThanDays": 0}))
                .task_auto_archive_older_than_days,
            1
        );
        assert_eq!(NativeSettings::default().next_auto_archive_days(), 3);
        assert_eq!(NativeSettings::default().next_tool_search_mode(), "local");
        assert_eq!(NativeSettings::default().dynamic_workflow_mode, "alwaysOn");
        assert_eq!(
            NativeSettings::from_value(&json!({"dynamicWorkflowMode": "bogus"}))
                .dynamic_workflow_mode,
            "alwaysOn"
        );
        assert_eq!(
            NativeSettings::from_value(&json!({})),
            NativeSettings::default()
        );
    }

    #[test]
    fn updates_and_removes_fields_preserving_others() {
        let mut root = json!({"memoryEnabled": false, "recentProjects": ["x"]});
        apply_field(&mut root, "memoryEnabled", Some(json!(true)));
        apply_field(&mut root, "replyLanguage", Some(json!("简体中文")));
        assert_eq!(root["memoryEnabled"], true);
        assert_eq!(root["recentProjects"], json!(["x"]));
        apply_field(&mut root, "replyLanguage", None);
        assert!(root.get("replyLanguage").is_none());
    }
}
