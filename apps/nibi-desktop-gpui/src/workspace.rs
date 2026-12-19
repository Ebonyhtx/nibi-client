//! 工作区选择、最近项目与 `setting.json` 持久化（W1-06）。
//!
//! 与 Electron 4.3.0 共享同一份 `setting.json`：
//! - `recentProjects`：最近项目（最多 10 个，最新在前）；
//! - `lastWorkspaceSession`：本地/远端会话兼容投影，本壳只写 `kind:"local"` 条目并保留远端条目；
//! - `lastActiveWorkspace` / `lastActiveTabIndex`：上次活动工作区指针。
//!
//! 所有变更先做纯 JSON 变换（便于单测），再经 `settings::update` 原子替换落盘。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const MAX_RECENT_PROJECTS: usize = 10;

/// 启动时解析到的工作区及是否需要展示首次启动引导。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupWorkspace {
    pub workspace: PathBuf,
    pub onboarding: bool,
}

/// 校验并规范化一个本地工作区目录（必须通过 `launch::is_valid_local_workspace_directory`）。
pub fn valid_workspace(path: &Path) -> Option<PathBuf> {
    let raw = path.to_str()?;
    if !crate::launch::is_valid_local_workspace_directory(raw) {
        return None;
    }
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute.is_dir().then_some(absolute)
}

fn normalize_picked_workspace(path: Option<PathBuf>) -> Option<PathBuf> {
    valid_workspace(path.as_deref()?)
}

/// 规范路径字符串，用于与已持久化的路径做去重比较。
fn workspace_key(raw: &str) -> String {
    let path = Path::new(raw);
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    absolute.to_string_lossy().into_owned()
}

fn same_workspace(left: &str, right: &Path) -> bool {
    workspace_key(left) == workspace_key(&right.to_string_lossy())
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn object_mut(root: &mut Value) -> &mut Map<String, Value> {
    if !root.is_object() {
        *root = json!({});
    }
    root.as_object_mut().expect("object after reset")
}

fn local_entry_path(entry: &Value) -> Option<&str> {
    if entry.get("kind").and_then(Value::as_str) != Some("local") {
        return None;
    }
    entry.get("workspacePath").and_then(Value::as_str)
}

fn existing_workspace(raw: &str) -> Option<PathBuf> {
    let path = Path::new(raw);
    if raw.trim().is_empty() {
        return None;
    }
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if !absolute.is_dir() {
        return None;
    }
    let text = absolute.to_str()?;
    if !crate::launch::is_valid_local_workspace_directory(text) {
        return None;
    }
    Some(absolute)
}

fn push_unique(workspaces: &mut Vec<PathBuf>, path: PathBuf) {
    if !workspaces.iter().any(|existing| existing == &path) {
        workspaces.push(path);
    }
}

/// 读取 `setting.json` 中保存的本地工作区标签顺序（含不存在的路径，原样保留以便展示/移除）。
fn persisted_local_workspaces(settings: &Value) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(items) = settings["recentProjects"].as_array() {
        for item in items {
            if let Some(path) = item.as_str()
                && !path.trim().is_empty()
            {
                paths.push(PathBuf::from(path));
            }
        }
    }
    if let Some(items) = settings["lastWorkspaceSession"].as_array() {
        for item in items {
            if let Some(path) = local_entry_path(item)
                && !path.trim().is_empty()
            {
                paths.push(PathBuf::from(path));
            }
        }
    }
    paths
}

/// 最近工作区列表：当前工作区始终在首位，其后依次是 `recentProjects` 与
/// `lastWorkspaceSession` 中仍存在的本地目录（去重）。
pub fn recent_workspaces(current: &Path, settings: Option<&Value>) -> Vec<PathBuf> {
    let mut workspaces = vec![current.to_path_buf()];
    let Some(settings) = settings else {
        return workspaces;
    };
    for path in persisted_local_workspaces(settings) {
        if let Some(existing) = existing_workspace(&path_string(&path)) {
            push_unique(&mut workspaces, existing);
        }
    }
    workspaces
}

fn configured_workspace(settings: &Value) -> Option<PathBuf> {
    // 新字段优先：lastActiveWorkspace（对象 / null）；缺省才回退旧列表与索引。
    if let Some(active) = settings.get("lastActiveWorkspace") {
        if let Some(path) = local_entry_path(active)
            && let Some(existing) = existing_workspace(path)
        {
            return Some(existing);
        }
        // 显式 null 或远端条目：继续尝试仍然有效的最近本地目录，避免 GPUI 无远端能力时阻塞。
    } else if let Some(items) = settings["lastWorkspaceSession"].as_array() {
        let local_entries: Vec<&str> = items.iter().filter_map(local_entry_path).collect();
        let index = settings["lastActiveTabIndex"]
            .as_u64()
            .map(|value| value as usize)
            .unwrap_or(0);
        if let Some(entry) = local_entries.get(index)
            && let Some(existing) = existing_workspace(entry)
        {
            return Some(existing);
        }
        for entry in &local_entries {
            if let Some(existing) = existing_workspace(entry) {
                return Some(existing);
            }
        }
    }
    // 旧版 GPUI 只写 recentProjects；Electron 旧设置也可能仅剩 recentProjects。
    if let Some(items) = settings["recentProjects"].as_array() {
        for item in items {
            if let Some(path) = item.as_str()
                && let Some(existing) = existing_workspace(path)
            {
                return Some(existing);
            }
        }
    }
    None
}

/// Electron 同款 app-managed conversation 工作区：`<dataBaseDir>/.nibi/workspace/default`。
/// 首次启动或没有可用本地工作区时作为内核 cwd，不写入最近项目。
pub fn default_conversation_workspace() -> Option<PathBuf> {
    let paths = crate::paths::ShellPaths::resolve()?;
    let dir = paths
        .data_base()
        .join(".nibi")
        .join("workspace")
        .join("default");
    std::fs::create_dir_all(&dir).ok()?;
    valid_workspace(&dir)
}

/// 启动工作区解析：
/// 1. 显式启动路径（深链/`--open-workspace`/`NIBI_WORKSPACE`）有效目录优先；
/// 2. 否则读 `setting.json` 的活动工作区或旧会话/最近项目中的有效目录；
/// 3. 都没有时回落到 `fallback`（仅作为内核 cwd），并标记 `onboarding = true` 展示首次启动引导。
pub fn resolve_startup_workspace(
    settings: Option<&Value>,
    requested: Option<&Path>,
    fallback: &Path,
) -> StartupWorkspace {
    if let Some(path) = requested.and_then(valid_workspace) {
        return StartupWorkspace {
            workspace: path,
            onboarding: false,
        };
    }
    if let Some(settings) = settings
        && let Some(path) = configured_workspace(settings)
    {
        return StartupWorkspace {
            workspace: path,
            onboarding: false,
        };
    }
    StartupWorkspace {
        workspace: fallback.to_path_buf(),
        onboarding: true,
    }
}

/// 把“打开工作区”写入内存中的 settings 对象；返回是否发生实际变化。
///
/// - `recentProjects`：去重前置，最多 10 条；
/// - `lastWorkspaceSession`：本地条目去重前置（本地条目最多 10 条），保留远端条目；
/// - `lastActiveWorkspace` 指向当前工作区，`lastActiveTabIndex = 0`。
pub fn record_workspace_opened_value(root: &mut Value, workspace: &Path) -> bool {
    let before = root.clone();
    let map = object_mut(root);
    let current = path_string(workspace);

    let mut recent = vec![current.clone()];
    let mut seen = vec![workspace_key(&current)];
    if let Some(items) = map.get("recentProjects").and_then(Value::as_array) {
        for item in items {
            if let Some(path) = item.as_str()
                && !path.trim().is_empty()
            {
                let key = workspace_key(path);
                if !seen.contains(&key) {
                    seen.push(key);
                    recent.push(path.to_owned());
                }
            }
        }
    }
    recent.truncate(MAX_RECENT_PROJECTS);
    map.insert(
        "recentProjects".to_owned(),
        Value::Array(recent.into_iter().map(Value::String).collect()),
    );

    let mut session: Vec<Value> = Vec::new();
    session.push(json!({
        "kind": "local",
        "workspacePath": current.clone(),
        "workspacePurpose": "project",
    }));
    let mut local_count = 1usize;
    if let Some(items) = map.get("lastWorkspaceSession").and_then(Value::as_array) {
        for item in items {
            if let Some(path) = local_entry_path(item) {
                if same_workspace(path, workspace) || local_count >= MAX_RECENT_PROJECTS {
                    continue;
                }
                local_count += 1;
            }
            session.push(item.clone());
        }
    }
    map.insert("lastWorkspaceSession".to_owned(), Value::Array(session));
    map.insert(
        "lastActiveWorkspace".to_owned(),
        json!({
            "kind": "local",
            "workspacePath": current,
            "workspacePurpose": "project",
        }),
    );
    map.insert("lastActiveTabIndex".to_owned(), json!(0));
    *root != before
}

/// 从最近项目中移除一个工作区（只改 `setting.json` 历史，不删除目录或会话数据）。
pub fn remove_recent_workspace_value(root: &mut Value, workspace: &Path) -> bool {
    let before = root.clone();
    let Some(map) = root.as_object_mut() else {
        return false;
    };
    if let Some(items) = map.get("recentProjects").and_then(Value::as_array) {
        let filtered: Vec<Value> = items
            .iter()
            .filter(|item| {
                item.as_str()
                    .map(|path| !same_workspace(path, workspace))
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        map.insert("recentProjects".to_owned(), Value::Array(filtered));
    }
    if let Some(items) = map.get("lastWorkspaceSession").and_then(Value::as_array) {
        let filtered: Vec<Value> = items
            .iter()
            .filter(|item| {
                local_entry_path(item)
                    .map(|path| !same_workspace(path, workspace))
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        map.insert("lastWorkspaceSession".to_owned(), Value::Array(filtered));
    }
    let active_matches = map
        .get("lastActiveWorkspace")
        .and_then(local_entry_path)
        .is_some_and(|path| same_workspace(path, workspace));
    if active_matches {
        map.insert("lastActiveWorkspace".to_owned(), Value::Null);
    }
    *root != before
}

/// 打开工作区后写回 `setting.json`。写入失败只返回错误，不阻断工作区切换。
pub fn record_workspace_opened(workspace: &Path) -> Result<bool, String> {
    crate::settings::update_if_changed(|root| record_workspace_opened_value(root, workspace))
}

/// 从最近项目移除并写回 `setting.json`。
pub fn remove_recent_workspace(workspace: &Path) -> Result<bool, String> {
    crate::settings::update_if_changed(|root| remove_recent_workspace_value(root, workspace))
}

/// 打开系统原生目录选择框；起始目录为当前工作区（若仍存在）。
pub fn pick_workspace_directory(current: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("选择工作区文件夹");
    if let Some(current) = current.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(current);
    }
    normalize_picked_workspace(dialog.pick_folder())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-workspace-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn path_text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn resolves_requested_workspace_before_saved_state() {
        let root = temp_dir("requested");
        let saved = root.join("saved");
        let requested = root.join("requested");
        fs::create_dir_all(&saved).expect("mkdir saved");
        fs::create_dir_all(&requested).expect("mkdir requested");
        let settings = json!({
            "lastActiveWorkspace": {
                "kind": "local",
                "workspacePath": path_text(&saved),
                "workspacePurpose": "project"
            }
        });
        let startup = resolve_startup_workspace(Some(&settings), Some(&requested), &root);
        assert_eq!(
            startup.workspace,
            std::path::absolute(&requested).expect("absolute")
        );
        assert!(!startup.onboarding);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn resolves_saved_legacy_and_first_run_states() {
        let root = temp_dir("resolve");
        let first = root.join("first");
        let second = root.join("second");
        let missing = root.join("missing");
        fs::create_dir_all(&first).expect("mkdir first");
        fs::create_dir_all(&second).expect("mkdir second");
        let first_abs = std::path::absolute(&first).expect("absolute first");
        let second_abs = std::path::absolute(&second).expect("absolute second");

        // 新版 lastActiveWorkspace 优先。
        let active = json!({
            "lastActiveWorkspace": {"kind": "local", "workspacePath": path_text(&first)}
        });
        let startup = resolve_startup_workspace(Some(&active), None, &root);
        assert_eq!(startup.workspace, first_abs);
        assert!(!startup.onboarding);

        // 旧设置按 lastActiveTabIndex 恢复；索引指向缺失目录时回退到下一个有效本地条目。
        let legacy = json!({
            "lastWorkspaceSession": [
                {"kind": "local", "workspacePath": path_text(&first)},
                {"kind": "local", "workspacePath": path_text(&second)}
            ],
            "lastActiveTabIndex": 1
        });
        let startup = resolve_startup_workspace(Some(&legacy), None, &root);
        assert_eq!(startup.workspace, second_abs);
        assert!(!startup.onboarding);

        let legacy_missing = json!({
            "lastWorkspaceSession": [{"kind": "local", "workspacePath": path_text(&missing)}],
            "recentProjects": [path_text(&first)]
        });
        let startup = resolve_startup_workspace(Some(&legacy_missing), None, &root);
        assert_eq!(startup.workspace, first_abs);
        assert!(!startup.onboarding);

        // 远端条目无法在当前壳打开，但仍有有效本地最近目录时取它。
        let remote_only = json!({
            "lastActiveWorkspace": {"kind": "remote", "workspacePath": "/remote/path"},
            "recentProjects": [path_text(&second)]
        });
        let startup = resolve_startup_workspace(Some(&remote_only), None, &root);
        assert_eq!(startup.workspace, second_abs);

        // 首次启动（无设置或没有有效历史）落到 fallback 并进入引导。
        let fallback = std::path::absolute(&root).expect("absolute root");
        for settings in [
            None,
            Some(json!({})),
            Some(json!({"recentProjects": [path_text(&missing)]})),
        ] {
            let startup = resolve_startup_workspace(settings.as_ref(), None, &root);
            assert_eq!(startup.workspace, fallback);
            assert!(startup.onboarding);
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn recent_workspaces_are_deduped_and_filter_missing_and_remote() {
        let root = temp_dir("recent");
        let a = root.join("a");
        let b = root.join("b");
        let c = root.join("c");
        let missing = root.join("missing");
        for dir in [&a, &b, &c] {
            fs::create_dir_all(dir).expect("mkdir");
        }
        let settings = json!({
            "recentProjects": [path_text(&b), path_text(&a), path_text(&missing)],
            "lastWorkspaceSession": [
                {"kind": "remote", "workspacePath": path_text(&c)},
                {"kind": "local", "workspacePath": path_text(&a)},
                {"kind": "local", "workspacePath": path_text(&c)}
            ]
        });
        let workspaces = recent_workspaces(&c, Some(&settings));
        let expected: Vec<PathBuf> = [&c, &b, &a]
            .iter()
            .map(|dir| std::path::absolute(dir).expect("absolute"))
            .collect();
        assert_eq!(workspaces, expected);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn records_opened_workspace_preserving_remote_entries_and_capping_recent() {
        let root = temp_dir("record");
        let workspace = root.join("current");
        let other = root.join("other");
        fs::create_dir_all(&workspace).expect("mkdir current");
        fs::create_dir_all(&other).expect("mkdir other");
        let mut settings = json!({
            "memoryEnabled": true,
            "recentProjects": [path_text(&other), path_text(&workspace)],
            "lastWorkspaceSession": [
                {"kind": "remote", "workspacePath": "/remote/ws", "target": {"kind": "ssh"}},
                {"kind": "local", "workspacePath": path_text(&other)},
                {"kind": "local", "workspacePath": path_text(&workspace)}
            ],
            "lastActiveTabIndex": 2
        });
        let changed = record_workspace_opened_value(&mut settings, &workspace);
        assert!(changed);
        assert_eq!(settings["memoryEnabled"], true);
        let current = path_text(&workspace);
        assert_eq!(
            settings["recentProjects"],
            json!([current, path_text(&other)])
        );
        assert_eq!(
            settings["lastActiveWorkspace"],
            json!({"kind": "local", "workspacePath": current, "workspacePurpose": "project"})
        );
        assert_eq!(settings["lastActiveTabIndex"], 0);
        let session = settings["lastWorkspaceSession"]
            .as_array()
            .expect("session");
        assert_eq!(session.len(), 3);
        assert_eq!(session[0]["workspacePath"], current);
        assert_eq!(session[1]["kind"], "remote");
        assert_eq!(session[2]["workspacePath"], path_text(&other));

        // 幂等：再次打开同一工作区不再产生变化。
        let mut same = settings.clone();
        assert!(!record_workspace_opened_value(&mut same, &workspace));

        // 最近项目最多保留 10 条，新工作区始终第一。
        let mut capped = json!({"recentProjects": (0..10).map(|index| format!("/old/{index}")).collect::<Vec<_>>()});
        let fresh = root.join("fresh");
        fs::create_dir_all(&fresh).expect("mkdir fresh");
        assert!(record_workspace_opened_value(&mut capped, &fresh));
        let recent = capped["recentProjects"].as_array().expect("recent");
        assert_eq!(recent.len(), MAX_RECENT_PROJECTS);
        assert_eq!(recent[0], path_text(&fresh));
        assert!(!recent.iter().any(|item| item == "/old/9"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn removes_recent_workspace_without_touching_other_entries() {
        let root = temp_dir("remove");
        let workspace = root.join("gone");
        let keep = root.join("keep");
        fs::create_dir_all(&workspace).expect("mkdir gone");
        fs::create_dir_all(&keep).expect("mkdir keep");
        let mut settings = json!({
            "recentProjects": [path_text(&workspace), path_text(&keep)],
            "lastWorkspaceSession": [
                {"kind": "local", "workspacePath": path_text(&workspace)},
                {"kind": "remote", "workspacePath": "/remote/ws"},
                {"kind": "local", "workspacePath": path_text(&keep)}
            ],
            "lastActiveWorkspace": {"kind": "local", "workspacePath": path_text(&workspace)}
        });
        assert!(remove_recent_workspace_value(&mut settings, &workspace));
        assert_eq!(settings["recentProjects"], json!([path_text(&keep)]));
        assert_eq!(
            settings["lastWorkspaceSession"],
            json!([
                {"kind": "remote", "workspacePath": "/remote/ws"},
                {"kind": "local", "workspacePath": path_text(&keep)}
            ])
        );
        assert!(settings["lastActiveWorkspace"].is_null());
        assert!(!remove_recent_workspace_value(&mut settings, &workspace));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn normalize_picked_workspace_rejects_invalid_paths() {
        let root = temp_dir("pick");
        let file = root.join("file.txt");
        fs::write(&file, "x").expect("write file");
        let dir = root.join("dir");
        fs::create_dir_all(&dir).expect("mkdir dir");
        assert_eq!(
            normalize_picked_workspace(Some(dir.clone())),
            Some(std::path::absolute(&dir).expect("absolute"))
        );
        assert_eq!(normalize_picked_workspace(Some(file)), None);
        assert_eq!(
            normalize_picked_workspace(Some(PathBuf::from("relative/path"))),
            None
        );
        assert_eq!(
            normalize_picked_workspace(Some(PathBuf::from(r"\\server\share"))),
            None
        );
        assert_eq!(normalize_picked_workspace(None), None);
        let _ = fs::remove_dir_all(root);
    }
}
