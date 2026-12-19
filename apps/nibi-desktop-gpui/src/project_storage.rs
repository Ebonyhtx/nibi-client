//! Node `projectStorage` 0005–0009 兼容迁移与项目仓库（W1-05）。
//!
//! GPUI 与 Electron/Node Host 共用 `tasks-index.sqlite`。本模块执行与 Node 等价的
//! `0005_projects` … `0009_task_unarchived_at` 迁移，并在 `schema_migration` 账本写入
//! 与 Node 完全一致的 checksum，使 Node 再次打开时跳过已应用迁移，不会重复创建项目
//! 或对已存在的 `worktree_root` / `unarchived_at` 再次 `ALTER TABLE`。

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::task_index::{column_exists, db_error, now_millis, table_exists};

const PROJECT_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS hosts (
 host_id TEXT PRIMARY KEY, kind TEXT NOT NULL, target_json TEXT, membership_id TEXT,
 position INTEGER NOT NULL DEFAULT 0, last_connection_status TEXT, last_connection_error TEXT, last_opened_at INTEGER);
CREATE TABLE IF NOT EXISTS projects (
 project_id TEXT PRIMARY KEY, host_id TEXT NOT NULL REFERENCES hosts(host_id), name TEXT NOT NULL,
 name_overridden INTEGER NOT NULL DEFAULT 0, position INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0,
 pinned_at INTEGER, deleted INTEGER NOT NULL DEFAULT 0, deleted_at INTEGER,
 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS project_roots (
 project_id TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
 root_path TEXT NOT NULL, position INTEGER NOT NULL, is_primary INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(project_id,root_path));
CREATE UNIQUE INDEX IF NOT EXISTS idx_projects_host_name ON projects(host_id,name) WHERE deleted=0;
CREATE TABLE IF NOT EXISTS remote_project_entries (
 entry_id TEXT PRIMARY KEY, host_id TEXT NOT NULL REFERENCES hosts(host_id) ON DELETE CASCADE,
 remote_project_id TEXT, cached_name TEXT NOT NULL, cached_roots_json TEXT NOT NULL DEFAULT '[]',
 legacy_workspace_json TEXT, last_synced_at INTEGER, UNIQUE(host_id,remote_project_id));
"#;

const TASK_PROJECT_COLUMNS: &[(&str, &str)] = &[
    ("host_id", "TEXT"),
    ("root_path", "TEXT"),
    ("project_id", "TEXT"),
    ("execution_directories", "TEXT"),
    ("sort_order", "INTEGER"),
    ("cli_title", "TEXT"),
    ("handoff_pending", "INTEGER NOT NULL DEFAULT 0"),
    ("cli_title_source", "TEXT"),
    ("cli_created_at", "INTEGER"),
    ("cli_updated_at", "INTEGER"),
    ("cli_last_outcome", "TEXT"),
    ("cli_deleted", "INTEGER"),
];

const MIGRATION_0005_CHECKSUM: &str =
    "ac00a61c7c45a5ceb3814b1487901372c5580eb6eb8d31bde5bcdfbd1ed0f0da";
const MIGRATION_0006_CHECKSUM: &str =
    "eaeec5d9afcfa3b9d42e05149bbfee4d3b1a25d844b5abb179f2232c51fd0e1d";
const MIGRATION_0007_CHECKSUM: &str =
    "cac45e440b4b54f588d7611bd1512232e18dda3c87144949568e45251edbcf1b";
const MIGRATION_0008_CHECKSUM: &str =
    "3aecdd4658f4672147d1e757b6a401bb986daf6590838a8072cb3409a4395d79";
const MIGRATION_0009_CHECKSUM: &str =
    "4fc5b6901492771057f4a97eec93ef64f412f554aacd550052ec921519711c28";

const OWNERSHIP_DECIDED: i64 = 8;
const HANDOFF_DELETE: i64 = 1;
const HANDOFF_TITLE: i64 = 2;

const PROJECT_MIGRATION_ROWS: &[(&str, &str, &str)] = &[
    ("0005_projects", MIGRATION_0005_CHECKSUM, "3.12.0"),
    (
        "0006_default_workspace_tasks",
        MIGRATION_0006_CHECKSUM,
        "3.12.0",
    ),
    (
        "0007_initial_workspace_order",
        MIGRATION_0007_CHECKSUM,
        "3.16.2",
    ),
    ("0008_task_worktree_root", MIGRATION_0008_CHECKSUM, "4.1.1"),
    ("0009_task_unarchived_at", MIGRATION_0009_CHECKSUM, "4.1.8"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRoot {
    pub root_path: String,
    pub position: i64,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualProject {
    pub project_id: String,
    pub host_id: String,
    pub name: String,
    pub name_overridden: bool,
    pub position: i64,
    pub pinned: bool,
    pub deleted: bool,
    pub roots: Vec<ProjectRoot>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct SaveProjectInput {
    pub id: Option<String>,
    pub restore_project_id: Option<String>,
    pub name: Option<String>,
    pub default_name: Option<String>,
    pub roots: Option<Vec<String>>,
    pub primary_root: Option<String>,
    pub pinned: Option<bool>,
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRef {
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub task_id: String,
}

impl TaskRef {
    pub fn workspace_key(&self) -> String {
        self.workspace_identity
            .as_deref()
            .map(str::trim)
            .filter(|identity| !identity.is_empty())
            .unwrap_or(&self.workspace_path)
            .to_owned()
    }
}

static FALLBACK_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// 生成 UUID v4 形式的主键；优先系统随机数，失败时退回时间 + 进程内序号。
pub(crate) fn new_uuid() -> String {
    let mut bytes = [0u8; 16];
    use ring::rand::{SecureRandom as _, SystemRandom};
    if SystemRandom::new().fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let counter = FALLBACK_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        bytes[..8].copy_from_slice(&nanos.to_be_bytes());
        bytes[8..].copy_from_slice(&counter.to_be_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), String> {
    if !table_exists(conn, table)? || column_exists(conn, table, column)? {
        return Ok(());
    }
    conn.execute_batch(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {definition};"
    ))
    .map_err(|error| format!("补齐项目兼容列 {table}.{column} 失败：{error}"))
}

fn add_project_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(PROJECT_SCHEMA_SQL)
        .map_err(|error| format!("初始化项目表失败：{error}"))?;
    ensure_column(conn, "hosts", "membership_id", "TEXT")?;
    for (column, definition) in TASK_PROJECT_COLUMNS {
        ensure_column(conn, "tasks", column, definition)?;
    }
    for table in ["automations", "off_peak_tasks"] {
        for column in ["project_id", "host_id", "additional_directories"] {
            ensure_column(conn, table, column, "TEXT")?;
        }
    }
    if table_exists(conn, "tasks")? {
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tasks_project ON tasks(project_id,archived,cli_updated_at DESC) WHERE deleted=0;",
        )
        .map_err(db_error)?;
    }
    Ok(())
}

fn host_kind_from_key(workspace_key: &str) -> (&str, String) {
    if let Some(rest) = workspace_key.strip_prefix("remote:") {
        let kind = rest.split(':').next().unwrap_or("server");
        let prefix = workspace_key
            .rfind(':')
            .map(|index| workspace_key[..index].to_owned())
            .unwrap_or_else(|| "remote:server:unknown".to_owned());
        (kind, prefix)
    } else {
        ("local", "local".to_owned())
    }
}

fn ensure_host(
    conn: &Connection,
    workspace_key: &str,
    owner_host_id: Option<&str>,
) -> Result<String, String> {
    let (kind, host_id) = match owner_host_id {
        Some(owner) => (
            if owner == "local" { "local" } else { "server" },
            owner.to_owned(),
        ),
        None => {
            let (kind, host_id) = host_kind_from_key(workspace_key);
            (kind, host_id)
        }
    };
    conn.execute(
        "INSERT OR IGNORE INTO hosts(host_id,kind,position) VALUES(?,?,(SELECT count(*) FROM hosts))",
        params![host_id, kind],
    )
    .map_err(db_error)?;
    Ok(host_id)
}

pub(crate) fn unique_root_project(
    conn: &Connection,
    host_id: &str,
    root_path: &str,
) -> Result<Option<String>, String> {
    let mut statement = conn
        .prepare(
            "SELECT p.project_id FROM projects p JOIN project_roots r USING(project_id)
             WHERE p.host_id=? AND p.deleted=0 AND r.root_path=? LIMIT 2",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map(params![host_id, root_path], |row| row.get::<_, String>(0))
        .map_err(db_error)?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(row.map_err(db_error)?);
    }
    Ok((ids.len() == 1).then(|| ids.remove(0)))
}

fn root_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    if name.is_empty() {
        path.to_owned()
    } else {
        name.to_owned()
    }
}

fn normalize_identity_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    if replaced.starts_with('/') {
        replaced
    } else {
        format!("/{replaced}")
    }
}

fn remote_identity_from_settings_entry(entry: &Value) -> Option<(String, String)> {
    if let Some(identity) = entry["workspaceIdentity"]
        .as_str()
        .map(str::trim)
        .filter(|identity| !identity.is_empty())
    {
        let kind = identity
            .strip_prefix("remote:")
            .and_then(|rest| rest.split(':').next())
            .unwrap_or("server")
            .to_owned();
        return Some((identity.to_owned(), kind));
    }
    let path = normalize_identity_path(entry["workspacePath"].as_str()?);
    let target = &entry["target"];
    let kind = target["kind"].as_str()?;
    let identity = match kind {
        "ssh" => {
            let host = target["host"].as_str()?.trim().to_lowercase();
            let port = target["port"].as_u64().unwrap_or(22);
            let username = target["username"].as_str()?.trim();
            format!("remote:ssh:{host}:{port}:{username}:{path}")
        }
        "wsl" => {
            let distro = target["distro"]
                .as_str()
                .map(str::trim)
                .filter(|distro| !distro.is_empty())
                .unwrap_or("default");
            match target["user"]
                .as_str()
                .map(str::trim)
                .filter(|user| !user.is_empty())
            {
                Some(user) => format!("remote:wsl:{distro}:{user}:{path}"),
                None => format!("remote:wsl:{distro}:{path}"),
            }
        }
        "docker" => {
            let container = target["container"].as_str()?.trim();
            format!("remote:docker:{container}:{path}")
        }
        "server" => {
            let server_id = target["serverId"]
                .as_str()
                .or_else(|| target["sourceServerId"].as_str())
                .map(str::trim)
                .filter(|id| !id.is_empty())?;
            format!("remote:server:{server_id}:{path}")
        }
        _ => return None,
    };
    Some((identity, kind.to_owned()))
}

fn host_id_from_identity(identity: &str, workspace_path: &str) -> String {
    let normalized = normalize_identity_path(workspace_path);
    let suffix = format!(":{normalized}");
    if let Some(prefix) = identity.strip_suffix(&suffix) {
        return prefix.to_owned();
    }
    identity.split(':').take(2).collect::<Vec<_>>().join(":")
}

fn initialize_legacy_task_identity(
    conn: &Connection,
    assign_project: bool,
    owner_host_id: Option<&str>,
) -> Result<(), String> {
    if !table_exists(conn, "tasks")? {
        return Ok(());
    }
    let rows: Vec<(String, String, String, Option<String>)> = {
        let mut statement = conn
            .prepare(
                "SELECT workspace_key,workspace_path,task_id,project_id FROM tasks WHERE host_id IS NULL",
            )
            .map_err(db_error)?;
        let mapped = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(db_error)?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row.map_err(db_error)?);
        }
        rows
    };
    for (workspace_key, workspace_path, task_id, project_id) in rows {
        let host_id = ensure_host(conn, &workspace_key, owner_host_id)?;
        let project_id = match project_id {
            Some(project_id) => Some(project_id),
            None if assign_project => unique_root_project(conn, &host_id, &workspace_path)?,
            None => None,
        };
        conn.execute(
            "UPDATE tasks SET host_id=?,root_path=workspace_path,project_id=?,
             cli_title=title,
             cli_title_source=CASE WHEN title_overridden=1 THEN 'custom' ELSE 'default' END,
             cli_created_at=created_at,cli_updated_at=updated_at,
             cli_last_outcome=CASE WHEN task_status='error' THEN 'error' WHEN task_status='interrupted' THEN 'interrupted' WHEN task_status='completed' THEN 'completed' ELSE NULL END,
             cli_deleted=0,
             handoff_pending=handoff_pending | ? | CASE WHEN deleted=1 THEN 1 ELSE 0 END | CASE WHEN title_overridden=1 THEN 2 ELSE 0 END
             WHERE workspace_key=? AND task_id=? AND host_id IS NULL",
            params![
                host_id,
                project_id,
                if assign_project { OWNERSHIP_DECIDED } else { 0 },
                workspace_key,
                task_id
            ],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

fn initialize_legacy_definitions(
    conn: &Connection,
    owner_host_id: Option<&str>,
) -> Result<(), String> {
    for table in ["automations", "off_peak_tasks"] {
        if !table_exists(conn, table)? {
            continue;
        }
        let rows: Vec<(String, String, Option<String>)> = {
            let mut statement = conn
                .prepare(&format!(
                    "SELECT DISTINCT workspace_key,workspace_path,project_id FROM {table} WHERE host_id IS NULL"
                ))
                .map_err(db_error)?;
            let mapped = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(db_error)?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row.map_err(db_error)?);
            }
            rows
        };
        for (workspace_key, workspace_path, project_id) in rows {
            let host_id = ensure_host(conn, &workspace_key, owner_host_id)?;
            let project_id = match project_id {
                Some(project_id) => Some(project_id),
                None => unique_root_project(conn, &host_id, &workspace_path)?,
            };
            conn.execute(
                &format!(
                    "UPDATE {table} SET host_id=?,project_id=?,additional_directories=coalesce(additional_directories,'[]')
                     WHERE workspace_key=? AND workspace_path=? AND host_id IS NULL"
                ),
                params![host_id, project_id, workspace_key, workspace_path],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

fn create_project(
    conn: &Connection,
    host_id: &str,
    name: &str,
    roots: &[String],
    overridden: bool,
    now: i64,
) -> Result<String, String> {
    let base_name = if name.is_empty() { "新项目" } else { name };
    let mut unique = base_name.to_owned();
    let mut suffix = 2;
    while conn
        .query_row(
            "SELECT 1 FROM projects WHERE host_id=? AND name=? AND deleted=0",
            params![host_id, unique],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .is_some()
    {
        unique = format!("{base_name} ({suffix})");
        suffix += 1;
    }
    let id = new_uuid();
    conn.execute(
        "INSERT INTO projects(project_id,host_id,name,name_overridden,position,created_at,updated_at)
         VALUES(?,?,?,?,(SELECT count(*) FROM projects WHERE host_id=?),?,?)",
        params![id, host_id, unique, overridden as i64, host_id, now, now],
    )
    .map_err(db_error)?;
    for (index, root) in roots.iter().enumerate() {
        conn.execute(
            "INSERT INTO project_roots(project_id,root_path,position,is_primary) VALUES(?,?,?,?)",
            params![id, root, index as i64, (index == 0) as i64],
        )
        .map_err(db_error)?;
    }
    Ok(id)
}

fn migrate_remote_hosts_and_entries(
    conn: &Connection,
    settings: Option<&Value>,
    now: i64,
) -> Result<(), String> {
    let Some(entries) = settings.and_then(|value| value["lastWorkspaceSession"].as_array()) else {
        return Ok(());
    };
    for entry in entries {
        if entry["kind"].as_str() != Some("remote") {
            continue;
        }
        let Some((identity, kind)) = remote_identity_from_settings_entry(entry) else {
            continue;
        };
        let path = entry["workspacePath"].as_str().unwrap_or("/");
        let host_id = host_id_from_identity(&identity, path);
        conn.execute(
            "INSERT OR IGNORE INTO hosts(host_id,kind,position) VALUES(?,?,(SELECT count(*) FROM hosts))",
            params![host_id, kind],
        )
        .map_err(db_error)?;
        let target_json = serde_json::to_string(&entry["target"]).ok();
        let membership_id = new_uuid();
        conn.execute(
            "UPDATE hosts SET target_json=coalesce(target_json,?),membership_id=coalesce(membership_id,?),last_connection_status=?,last_connection_error=?,last_opened_at=? WHERE host_id=?",
            params![
                target_json,
                membership_id,
                entry["lastConnectionStatus"].as_str(),
                entry["lastConnectionError"].as_str(),
                entry["lastOpenedAt"].as_i64(),
                host_id
            ],
        )
        .map_err(db_error)?;
        let cached_roots = json!([{
            "rootPath": path,
            "position": 0,
            "isPrimary": true
        }]);
        conn.execute(
            "INSERT INTO remote_project_entries(entry_id,host_id,cached_name,cached_roots_json,legacy_workspace_json)
             VALUES(?,?,?,?,?)",
            params![
                new_uuid(),
                host_id,
                root_basename(path),
                serde_json::to_string(&cached_roots).unwrap_or_else(|_| "[]".to_owned()),
                serde_json::to_string(entry).unwrap_or_default()
            ],
        )
        .map_err(db_error)?;
        let _ = now;
    }
    Ok(())
}

fn migrate_projects(conn: &Connection, settings: Option<&Value>, now: i64) -> Result<(), String> {
    add_project_schema(conn)?;
    ensure_host(conn, "local", Some("local"))?;
    initialize_legacy_task_identity(conn, false, None)?;
    migrate_remote_hosts_and_entries(conn, settings, now)?;

    let mut workspaces: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(entries) = settings.and_then(|value| value["lastWorkspaceSession"].as_array()) {
        for entry in entries {
            if entry["kind"].as_str() == Some("local")
                && entry["workspacePurpose"].as_str() != Some("conversation")
                && let Some(path) = entry["workspacePath"].as_str()
                && !path.is_empty()
                && seen.insert(path.to_owned())
            {
                workspaces.push((path.to_owned(), "local".to_owned()));
            }
        }
    }
    for (workspace_key, host_id) in &workspaces {
        let project_id = create_project(
            conn,
            host_id,
            &root_basename(workspace_key),
            std::slice::from_ref(workspace_key),
            false,
            now,
        )?;
        conn.execute(
            "UPDATE tasks SET project_id=? WHERE workspace_key=?",
            params![project_id, workspace_key],
        )
        .map_err(db_error)?;
    }

    conn.execute(
        "UPDATE hosts SET membership_id=? WHERE target_json IS NOT NULL AND membership_id IS NULL",
        params![new_uuid()],
    )
    .map_err(db_error)?;

    if table_exists(conn, "tasks")? {
        let rows: Vec<(String, String, String, String)> = {
            let mut statement = conn
                .prepare("SELECT workspace_key,task_id,host_id,root_path FROM tasks WHERE project_id IS NULL")
                .map_err(db_error)?;
            let mapped = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(db_error)?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row.map_err(db_error)?);
            }
            rows
        };
        for (workspace_key, task_id, host_id, root_path) in rows {
            let project_id = unique_root_project(conn, &host_id, &root_path)?;
            conn.execute(
                "UPDATE tasks SET project_id=? WHERE workspace_key=? AND task_id=?",
                params![project_id, workspace_key, task_id],
            )
            .map_err(db_error)?;
        }
        conn.execute("UPDATE tasks SET handoff_pending=handoff_pending | 8", [])
            .map_err(db_error)?;
        let duplicate = conn
            .query_row(
                "SELECT 1 FROM tasks GROUP BY host_id,task_id HAVING count(*)>1 LIMIT 1",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(db_error)?
            .is_some();
        conn.execute_batch(&format!(
            "CREATE {}INDEX IF NOT EXISTS idx_tasks_host_task ON tasks(host_id,task_id);",
            if duplicate { "" } else { "UNIQUE " }
        ))
        .map_err(db_error)?;
    }

    for table in ["automations", "off_peak_tasks"] {
        if !table_exists(conn, table)? {
            continue;
        }
        let rows: Vec<(String, String)> = {
            let mut statement = conn
                .prepare(&format!(
                    "SELECT DISTINCT workspace_key,workspace_path FROM {table}"
                ))
                .map_err(db_error)?;
            let mapped = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(db_error)?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row.map_err(db_error)?);
            }
            rows
        };
        for (workspace_key, workspace_path) in rows {
            let host_id = host_kind_from_key(&workspace_key).1;
            let project_id = unique_root_project(conn, &host_id, &workspace_path)?;
            conn.execute(
                &format!(
                    "UPDATE {table} SET host_id=?,project_id=?,additional_directories='[]' WHERE workspace_key=?"
                ),
                params![host_id, project_id, workspace_key],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

fn migrate_default_workspace_tasks(conn: &Connection, now: i64) -> Result<(), String> {
    let rows: Vec<String> = {
        let mut statement = conn
            .prepare(
                "SELECT p.project_id FROM projects p JOIN project_roots r USING(project_id)
                 WHERE p.host_id='local' AND p.deleted=0 AND p.name_overridden=0
                   AND p.updated_at=p.created_at
                   AND p.created_at<=(SELECT applied_at FROM schema_migration WHERE id='0005_projects')
                   AND (SELECT count(*) FROM project_roots other WHERE other.project_id=p.project_id)=1
                   AND replace(r.root_path, char(92), '/') GLOB '*/.nibi/workspace/default'",
            )
            .map_err(db_error)?;
        let mapped = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_error)?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row.map_err(db_error)?);
        }
        rows
    };
    for project_id in rows {
        conn.execute(
            "UPDATE tasks SET project_id=NULL WHERE project_id=? AND host_id='local'",
            params![project_id],
        )
        .map_err(db_error)?;
        conn.execute(
            "UPDATE projects SET deleted=1,deleted_at=?,updated_at=? WHERE project_id=?",
            params![now, now, project_id],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

fn migrate_initial_workspace_order(
    conn: &Connection,
    settings: Option<&Value>,
    first_project_migration: bool,
) -> Result<(), String> {
    if !column_exists(conn, "remote_project_entries", "initial_position")? {
        conn.execute_batch(
            "ALTER TABLE remote_project_entries ADD COLUMN initial_position INTEGER;",
        )
        .map_err(db_error)?;
    }
    if !first_project_migration {
        return Ok(());
    }
    let Some(entries) = settings.and_then(|value| value["lastWorkspaceSession"].as_array()) else {
        return Ok(());
    };
    let mut position = 0i64;
    let mut assigned: BTreeSet<String> = BTreeSet::new();
    for entry in entries {
        let legacy = serde_json::to_string(entry).unwrap_or_default();
        if entry["kind"].as_str() == Some("remote") {
            if !assigned.insert(legacy.clone()) {
                continue;
            }
            let changed = conn
                .execute(
                    "UPDATE remote_project_entries SET initial_position=? WHERE legacy_workspace_json=?",
                    params![position, legacy],
                )
                .map_err(db_error)?;
            if changed > 0 {
                position += 1;
            }
        } else if let Some(path) = entry["workspacePath"].as_str() {
            let project: Option<String> = conn
                .query_row(
                    "SELECT p.project_id FROM projects p JOIN project_roots r ON r.project_id=p.project_id
                     WHERE p.host_id='local' AND p.deleted=0 AND r.root_path=?",
                    params![path],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_error)?;
            if let Some(project_id) = project
                && assigned.insert(project_id.clone())
            {
                conn.execute(
                    "UPDATE projects SET position=? WHERE project_id=?",
                    params![position, project_id],
                )
                .map_err(db_error)?;
                position += 1;
            }
        }
    }
    Ok(())
}

fn ledger_checksum(conn: &Connection, id: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT checksum FROM schema_migration WHERE id=?",
        params![id],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
}

fn applied_or_error(conn: &Connection, id: &str, expected: &str) -> Result<bool, String> {
    match ledger_checksum(conn, id)? {
        Some(checksum) if checksum == expected => Ok(true),
        Some(_) => Err(format!("项目迁移 checksum 不匹配：{id}")),
        None => Ok(false),
    }
}

fn record_migration(
    conn: &Connection,
    id: &str,
    checksum: &str,
    app_version: &str,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO schema_migration(id,checksum,app_version,applied_at) VALUES(?,?,?,?)",
        params![id, checksum, app_version, now],
    )
    .map_err(db_error)?;
    Ok(())
}

/// 执行 Node `projectStorage` 0005–0009 迁移并写入匹配 checksum 的账本行；每次连接
/// 打开时运行 `reconcileLegacy`，与 Node `TaskIndexRepo.initialize` 语义一致。
pub(crate) fn migrate(
    conn: &mut Connection,
    settings: Option<&Value>,
    now: i64,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migration (id TEXT PRIMARY KEY, checksum TEXT NOT NULL, app_version TEXT, applied_at INTEGER NOT NULL);",
    )
    .map_err(db_error)?;

    // Node 的 0005 曾名为 0001_projects；旧账本只改号，不重新执行迁移。
    let applied_0005 = applied_or_error(&tx, "0005_projects", MIGRATION_0005_CHECKSUM)?;
    let mut first_project_migration = false;
    if !applied_0005 {
        if let Some(old_checksum) = ledger_checksum(&tx, "0001_projects")? {
            if old_checksum != MIGRATION_0005_CHECKSUM {
                return Err("项目迁移 checksum 不匹配：0001_projects".to_owned());
            }
            tx.execute(
                "INSERT INTO schema_migration(id,checksum,app_version,applied_at)
                 SELECT ?,checksum,app_version,applied_at FROM schema_migration WHERE id='0001_projects'",
                params!["0005_projects"],
            )
            .map_err(db_error)?;
        } else {
            migrate_projects(&tx, settings, now)?;
            record_migration(&tx, "0005_projects", MIGRATION_0005_CHECKSUM, "3.12.0", now)?;
            first_project_migration = true;
        }
    }

    if !applied_or_error(&tx, "0006_default_workspace_tasks", MIGRATION_0006_CHECKSUM)? {
        migrate_default_workspace_tasks(&tx, now)?;
        record_migration(
            &tx,
            "0006_default_workspace_tasks",
            MIGRATION_0006_CHECKSUM,
            "3.12.0",
            now,
        )?;
    }

    if !applied_or_error(&tx, "0007_initial_workspace_order", MIGRATION_0007_CHECKSUM)? {
        migrate_initial_workspace_order(&tx, settings, first_project_migration)?;
        record_migration(
            &tx,
            "0007_initial_workspace_order",
            MIGRATION_0007_CHECKSUM,
            "3.16.2",
            now,
        )?;
    }

    if !applied_or_error(&tx, "0008_task_worktree_root", MIGRATION_0008_CHECKSUM)? {
        if table_exists(&tx, "tasks")? {
            ensure_column(&tx, "tasks", "worktree_root", "TEXT")?;
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_tasks_host_worktree ON tasks(host_id, worktree_root) WHERE worktree_root IS NOT NULL;",
            )
            .map_err(db_error)?;
        }
        record_migration(
            &tx,
            "0008_task_worktree_root",
            MIGRATION_0008_CHECKSUM,
            "4.1.1",
            now,
        )?;
    }

    if !applied_or_error(&tx, "0009_task_unarchived_at", MIGRATION_0009_CHECKSUM)? {
        if table_exists(&tx, "tasks")? {
            ensure_column(&tx, "tasks", "unarchived_at", "INTEGER")?;
        }
        record_migration(
            &tx,
            "0009_task_unarchived_at",
            MIGRATION_0009_CHECKSUM,
            "4.1.8",
            now,
        )?;
    }

    for (id, checksum, _) in PROJECT_MIGRATION_ROWS {
        if !applied_or_error(&tx, id, checksum)? {
            return Err(format!("项目迁移未记录账本：{id}"));
        }
    }
    ensure_host(&tx, "local", Some("local"))?;
    initialize_legacy_task_identity(&tx, true, None)?;
    initialize_legacy_definitions(&tx, None)?;
    if table_exists(&tx, "tasks")? {
        tx.execute(
            &format!(
                "UPDATE tasks SET handoff_pending=handoff_pending | {HANDOFF_DELETE} WHERE deleted=1 AND coalesce(cli_deleted,0)=0"
            ),
            [],
        )
        .map_err(db_error)?;
        tx.execute(
            &format!(
                "UPDATE tasks SET handoff_pending=handoff_pending | {HANDOFF_TITLE}
                 WHERE title_overridden=1 AND (coalesce(cli_title_source,'')<>'custom' OR coalesce(cli_title,'')<>title)"
            ),
            [],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn read_roots(conn: &Connection) -> Result<Vec<(String, ProjectRoot)>, String> {
    let mut statement = conn
        .prepare(
            "SELECT project_id,root_path,position,is_primary FROM project_roots ORDER BY position,root_path",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                ProjectRoot {
                    root_path: row.get(1)?,
                    position: row.get(2)?,
                    is_primary: row.get::<_, i64>(3)? != 0,
                },
            ))
        })
        .map_err(db_error)?;
    let mut roots = Vec::new();
    for row in rows {
        roots.push(row.map_err(db_error)?);
    }
    Ok(roots)
}

pub(crate) fn read_projects(
    conn: &Connection,
    host_id: &str,
    include_deleted: bool,
) -> Result<Vec<VirtualProject>, String> {
    let roots = read_roots(conn)?;
    let sql = if include_deleted {
        "SELECT project_id,host_id,name,name_overridden,position,pinned,deleted,created_at,updated_at FROM projects ORDER BY position,project_id"
    } else {
        "SELECT project_id,host_id,name,name_overridden,position,pinned,deleted,created_at,updated_at FROM projects WHERE deleted=0 ORDER BY position,project_id"
    };
    let mut statement = conn.prepare(sql).map_err(db_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, i64>(6)? != 0,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })
        .map_err(db_error)?;
    let mut projects = Vec::new();
    for row in rows {
        let (
            project_id,
            project_host_id,
            name,
            name_overridden,
            position,
            pinned,
            deleted,
            created_at,
            updated_at,
        ) = row.map_err(db_error)?;
        if project_host_id != host_id {
            continue;
        }
        projects.push(VirtualProject {
            roots: roots
                .iter()
                .filter(|(id, _)| id == &project_id)
                .map(|(_, root)| root.clone())
                .collect(),
            project_id,
            host_id: project_host_id,
            name,
            name_overridden,
            position,
            pinned,
            deleted,
            created_at,
            updated_at,
        });
    }
    Ok(projects)
}

fn require_project(
    conn: &Connection,
    host_id: &str,
    project_id: &str,
) -> Result<VirtualProject, String> {
    read_projects(conn, host_id, true)?
        .into_iter()
        .find(|project| project.project_id == project_id)
        .ok_or_else(|| "project.not-found".to_owned())
}

pub(crate) fn save_project_tx(
    conn: &Connection,
    host_id: &str,
    input: &SaveProjectInput,
    now: i64,
) -> Result<VirtualProject, String> {
    let old = match input.id.as_deref().or(input.restore_project_id.as_deref()) {
        Some(id) => Some(require_project(conn, host_id, id)?),
        None => None,
    };
    if input.id.is_some() && old.as_ref().is_some_and(|project| project.deleted) {
        return Err("project.deleted".to_owned());
    }
    if old
        .as_ref()
        .is_some_and(|project| project.host_id != host_id)
    {
        return Err("project.cross-host-move".to_owned());
    }
    if let Some(input_host) = input.host_id.as_deref()
        && input_host != host_id
    {
        return Err("project.host-immutable".to_owned());
    }
    let roots: Vec<String> = match input.roots.as_ref() {
        Some(roots) => {
            let mut unique = Vec::new();
            for root in roots {
                if !unique.contains(root) {
                    unique.push(root.clone());
                }
            }
            unique
        }
        None => old
            .as_ref()
            .map(|project| {
                project
                    .roots
                    .iter()
                    .map(|root| root.root_path.clone())
                    .collect()
            })
            .unwrap_or_default(),
    };
    if let Some(restore_id) = input.restore_project_id.as_deref() {
        let Some(project) = old.as_ref() else {
            return Err("project.not-found".to_owned());
        };
        let _ = restore_id;
        if !project.deleted
            || roots.len() != project.roots.len()
            || roots
                .iter()
                .any(|root| !project.roots.iter().any(|entry| &entry.root_path == root))
        {
            return Err("project.restore-roots-mismatch".to_owned());
        }
    }
    let primary = input
        .primary_root
        .clone()
        .or_else(|| {
            old.as_ref().and_then(|project| {
                project
                    .roots
                    .iter()
                    .find(|root| root.is_primary && roots.contains(&root.root_path))
                    .map(|root| root.root_path.clone())
            })
        })
        .or_else(|| roots.first().cloned());
    if let Some(primary) = primary.as_ref()
        && !roots.contains(primary)
    {
        return Err("project.invalid-primary-root".to_owned());
    }
    let id = old
        .as_ref()
        .map(|project| project.project_id.clone())
        .unwrap_or_else(new_uuid);
    let overridden = match input.name.as_ref() {
        Some(name) => !name.trim().is_empty(),
        None => old.as_ref().is_some_and(|project| project.name_overridden),
    };
    let base_name = input
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            if overridden {
                old.as_ref().map(|project| project.name.clone())
            } else {
                None
            }
        })
        .or_else(|| roots.first().map(|root| root_basename(root)))
        .or_else(|| {
            input
                .default_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| old.as_ref().map(|project| project.name.clone()))
        .unwrap_or_else(|| "New project".to_owned());
    let mut name = base_name.clone();
    let mut suffix = 2;
    while conn
        .query_row(
            "SELECT 1 FROM projects WHERE host_id=? AND name=? AND deleted=0 AND project_id<>?",
            params![host_id, name, id],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .is_some()
    {
        name = format!("{base_name} ({suffix})");
        suffix += 1;
    }
    let pinned = input
        .pinned
        .unwrap_or_else(|| old.as_ref().is_some_and(|project| project.pinned));
    let pinned_at = pinned.then_some(now);
    conn.execute(
        "INSERT INTO projects(project_id,host_id,name,name_overridden,position,pinned,pinned_at,created_at,updated_at)
         VALUES(?,?,?,?,(SELECT coalesce(min(position),1)-1 FROM projects WHERE host_id=?),?,?,?,?)
         ON CONFLICT(project_id) DO UPDATE SET name=excluded.name,name_overridden=excluded.name_overridden,
           pinned=excluded.pinned,pinned_at=excluded.pinned_at,deleted=0,deleted_at=NULL,updated_at=excluded.updated_at",
        params![
            id,
            host_id,
            name,
            overridden as i64,
            host_id,
            pinned as i64,
            pinned_at,
            now,
            now
        ],
    )
    .map_err(db_error)?;
    conn.execute("DELETE FROM project_roots WHERE project_id=?", params![id])
        .map_err(db_error)?;
    let primary_ref = primary.as_deref();
    for (position, root) in roots.iter().enumerate() {
        conn.execute(
            "INSERT INTO project_roots(project_id,root_path,position,is_primary) VALUES(?,?,?,?)",
            params![
                id,
                root,
                position as i64,
                (Some(root.as_str()) == primary_ref) as i64
            ],
        )
        .map_err(db_error)?;
    }
    require_project(conn, host_id, &id)
}

pub(crate) fn save_project(
    conn: &mut Connection,
    host_id: &str,
    input: &SaveProjectInput,
) -> Result<VirtualProject, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let result = save_project_tx(&tx, host_id, input, now_millis())?;
    tx.commit().map_err(db_error)?;
    Ok(result)
}

pub(crate) fn delete_project_tx(
    conn: &Connection,
    host_id: &str,
    id: &str,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE projects SET deleted=1,deleted_at=?,updated_at=? WHERE project_id=? AND deleted=0 AND host_id=?",
        params![now, now, id, host_id],
    )
    .map_err(db_error)?;
    Ok(())
}

pub(crate) fn delete_project(conn: &mut Connection, host_id: &str, id: &str) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    delete_project_tx(&tx, host_id, id, now_millis())?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

pub(crate) fn reorder_projects(
    conn: &mut Connection,
    host_id: &str,
    ids: &[String],
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let unique: HashSet<&String> = ids.iter().collect();
    if unique.len() != ids.len() {
        return Err("project.duplicate-order".to_owned());
    }
    for (position, id) in ids.iter().enumerate() {
        let project = require_project(&tx, host_id, id)?;
        if project.host_id != host_id {
            return Err("project.cross-host-move".to_owned());
        }
        tx.execute(
            "UPDATE projects SET position=? WHERE project_id=?",
            params![position as i64, id],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)?;
    Ok(())
}

pub(crate) fn initialize_project_root(
    conn: &mut Connection,
    host_id: &str,
    id: &str,
    path: &str,
) -> Result<VirtualProject, String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let project = require_project(&tx, host_id, id)?;
    if project.host_id != host_id {
        return Err("project.cross-host-move".to_owned());
    }
    if project.deleted {
        return Err("project.deleted".to_owned());
    }
    if project.roots.is_empty() {
        tx.execute(
            "INSERT INTO project_roots(project_id,root_path,position,is_primary) VALUES(?,?,0,1)",
            params![id, path],
        )
        .map_err(db_error)?;
        tx.execute(
            "UPDATE projects SET updated_at=? WHERE project_id=?",
            params![now_millis(), id],
        )
        .map_err(db_error)?;
    }
    let project = require_project(&tx, host_id, id)?;
    tx.commit().map_err(db_error)?;
    Ok(project)
}

pub(crate) fn move_task(
    conn: &mut Connection,
    host_id: &str,
    task: &TaskRef,
    project_id: &str,
    add_missing_root: bool,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let project = require_project(&tx, host_id, project_id)?;
    if project.deleted {
        return Err("project.deleted".to_owned());
    }
    let workspace_key = task.workspace_key();
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT host_id,root_path FROM tasks WHERE workspace_key=? AND task_id=?",
            params![workspace_key, task.task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let Some((task_host_id, task_root_path)) = row else {
        return Err("project.task-not-found".to_owned());
    };
    if task_host_id != project.host_id || task_host_id != host_id {
        return Err("project.cross-host-move".to_owned());
    }
    if !project
        .roots
        .iter()
        .any(|root| root.root_path == task_root_path)
    {
        if !add_missing_root {
            return Err("project.root-confirmation-required".to_owned());
        }
        let next_position = project.roots.len() as i64;
        tx.execute(
            "INSERT INTO project_roots(project_id,root_path,position,is_primary) VALUES(?,?,?,?)",
            params![
                project.project_id,
                task_root_path,
                next_position,
                (next_position == 0) as i64
            ],
        )
        .map_err(db_error)?;
    }
    tx.execute(
        "UPDATE tasks SET project_id=?,handoff_pending=handoff_pending | 8 WHERE workspace_key=? AND task_id=?",
        params![project.project_id, workspace_key, task.task_id],
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

pub(crate) fn archive_inactive(
    conn: &mut Connection,
    host_id: &str,
    cutoff: i64,
    active_tasks: &[(String, String)],
) -> Result<Vec<TaskRef>, String> {
    let active: HashSet<(&str, &str)> = active_tasks
        .iter()
        .map(|(workspace_key, task_id)| (workspace_key.as_str(), task_id.as_str()))
        .collect();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let candidates: Vec<(String, String, Option<String>, String)> = {
        let mut statement = tx
            .prepare(
                "SELECT workspace_key,workspace_path,workspace_identity,task_id FROM tasks
                 WHERE archived=0 AND pinned=0 AND deleted=0 AND coalesce(cli_deleted,0)=0
                 AND cli_updated_at < ? AND coalesce(unarchived_at,0) < ? AND host_id=?",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map(params![cutoff, cutoff, host_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(db_error)?;
        let mut rows_out = Vec::new();
        for row in rows {
            rows_out.push(row.map_err(db_error)?);
        }
        rows_out
    };
    let mut archived = Vec::new();
    for (workspace_key, workspace_path, workspace_identity, task_id) in candidates {
        if active.contains(&(workspace_key.as_str(), task_id.as_str())) {
            continue;
        }
        tx.execute(
            "UPDATE tasks SET archived=1 WHERE workspace_key=? AND task_id=?",
            params![workspace_key, task_id],
        )
        .map_err(db_error)?;
        archived.push(TaskRef {
            workspace_path,
            workspace_identity: workspace_identity.filter(|identity| identity == &workspace_key),
            task_id,
        });
    }
    tx.commit().map_err(db_error)?;
    Ok(archived)
}

// ── 受管 worktree 任务行（W1-08，对齐 Node project-storage/project-repository.ts）──

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectDirectories {
    pub workspace_path: String,
    pub project_id: Option<String>,
    pub additional_directories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManagedWorktreeTaskRef {
    pub task_id: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub project_id: Option<String>,
    pub title: String,
    pub archived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReleaseReservedTaskOutcome {
    Released,
    Absent,
    Kept,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ManagedWorktreeReservation<'a> {
    pub repo_root: &'a str,
    pub worktree_root: &'a str,
}

pub(crate) struct ReserveCreatedTaskInput<'a> {
    pub task: &'a TaskRef,
    pub project_id: Option<&'a str>,
    pub additional_directories: Option<&'a [String]>,
    pub managed_worktree: Option<ManagedWorktreeReservation<'a>>,
    pub cwd: Option<&'a str>,
    pub worktree_root: Option<&'a str>,
    pub forked_from_task_id: Option<&'a str>,
}

fn read_project_any_host(
    conn: &Connection,
    project_id: &str,
) -> Result<Option<VirtualProject>, String> {
    let row = conn
        .query_row(
            "SELECT project_id,host_id,name,name_overridden,position,pinned,deleted,created_at,updated_at
             FROM projects WHERE project_id=?",
            params![project_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)? != 0,
                    row.get::<_, i64>(6)? != 0,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?;
    let Some((
        project_id,
        host_id,
        name,
        name_overridden,
        position,
        pinned,
        deleted,
        created_at,
        updated_at,
    )) = row
    else {
        return Ok(None);
    };
    let mut roots = Vec::new();
    let mut statement = conn
        .prepare(
            "SELECT root_path,position,is_primary FROM project_roots
             WHERE project_id=? ORDER BY position,root_path",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map(params![project_id], |row| {
            Ok(ProjectRoot {
                root_path: row.get(0)?,
                position: row.get(1)?,
                is_primary: row.get::<_, i64>(2)? != 0,
            })
        })
        .map_err(db_error)?;
    for row in rows {
        roots.push(row.map_err(db_error)?);
    }
    Ok(Some(VirtualProject {
        project_id,
        host_id,
        name,
        name_overridden,
        position,
        pinned,
        deleted,
        roots,
        created_at,
        updated_at,
    }))
}

fn parse_execution_directories(raw: &str) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|_| "project.invalid-execution-directories".to_owned())?;
    let Some(items) = value.as_array() else {
        return Err("project.invalid-execution-directories".to_owned());
    };
    if items.len() > 256 {
        return Err("project.invalid-execution-directories".to_owned());
    }
    let mut directories = Vec::with_capacity(items.len());
    for item in items {
        let directory = item
            .as_str()
            .filter(|directory| !directory.is_empty())
            .ok_or_else(|| "project.invalid-execution-directories".to_owned())?;
        directories.push(directory.to_owned());
    }
    Ok(directories)
}

fn validate_additional_directories(directories: &[String]) -> Result<(), String> {
    if directories.len() > 256 || directories.iter().any(String::is_empty) {
        return Err("project.invalid-execution-directories".to_owned());
    }
    Ok(())
}

/// 解析任务执行目录（`ProjectRepository.resolveSessionDirectories`）。
pub(crate) fn resolve_directories_conn(
    conn: &Connection,
    task: &TaskRef,
    owner_host_id: &str,
) -> Result<ProjectDirectories, String> {
    let key = task.workspace_key();
    let row = conn
        .query_row(
            "SELECT root_path, host_id, project_id, execution_directories
             FROM tasks WHERE workspace_key=? AND task_id=?",
            params![key, task.task_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?;
    let Some((root_path, row_host_id, project_id, execution_directories)) = row else {
        return Ok(ProjectDirectories {
            workspace_path: task.workspace_path.clone(),
            project_id: None,
            additional_directories: Vec::new(),
        });
    };
    if row_host_id.as_deref() != Some(owner_host_id) {
        return Err("project.host-mismatch".to_owned());
    }
    let workspace_path = root_path.unwrap_or_else(|| task.workspace_path.clone());
    let project = match project_id.as_deref() {
        Some(id) => {
            Some(read_project_any_host(conn, id)?.ok_or_else(|| "project.not-found".to_owned())?)
        }
        None => None,
    };
    if let Some(project) = project.as_ref()
        && row_host_id.as_deref() != Some(project.host_id.as_str())
    {
        return Err("project.host-mismatch".to_owned());
    }
    let is_remote = owner_host_id != "local";
    if is_remote && (project.is_some() || execution_directories.is_some()) {
        return Err("project.remote-directories-unsupported".to_owned());
    }
    let explicit_directories = match execution_directories.as_deref() {
        Some(raw) => Some(parse_execution_directories(raw)?),
        None => None,
    };
    let additional_directories = match explicit_directories {
        Some(directories) => directories,
        None => project
            .as_ref()
            .map(|project| {
                project
                    .roots
                    .iter()
                    .map(|root| root.root_path.clone())
                    .filter(|path| path != &workspace_path)
                    .collect()
            })
            .unwrap_or_default(),
    };
    Ok(ProjectDirectories {
        workspace_path,
        project_id: project.map(|project| project.project_id),
        additional_directories,
    })
}

pub(crate) fn read_task_cwd_conn(
    conn: &Connection,
    task: &TaskRef,
    owner_host_id: &str,
) -> Result<Option<String>, String> {
    let key = task.workspace_key();
    let row = conn
        .query_row(
            "SELECT root_path, host_id FROM tasks WHERE workspace_key=? AND task_id=?",
            params![key, task.task_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?;
    Ok(row.and_then(|(root_path, host_id)| {
        (host_id.as_deref() == Some(owner_host_id))
            .then_some(root_path)
            .flatten()
    }))
}

struct InheritedWorktreePlacement {
    root_path: String,
    worktree_root: String,
    execution_directories: Option<String>,
}

fn read_inherited_worktree_placement(
    conn: &Connection,
    workspace_key: &str,
    host_id: &str,
    task_id: &str,
) -> Result<Option<InheritedWorktreePlacement>, String> {
    let row = conn
        .query_row(
            "SELECT root_path,worktree_root,execution_directories FROM tasks
             WHERE workspace_key=? AND task_id=? AND host_id=?",
            params![workspace_key, task_id, host_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?;
    let Some((Some(root_path), Some(worktree_root), execution_directories)) = row else {
        return Ok(None);
    };
    Ok(Some(InheritedWorktreePlacement {
        root_path,
        worktree_root,
        execution_directories,
    }))
}

fn assert_managed_worktree_reservation(
    input: &ReserveCreatedTaskInput<'_>,
    project: &VirtualProject,
    host: &str,
    owner_host_id: &str,
) -> Result<(), String> {
    let Some(managed) = input.managed_worktree else {
        return Ok(());
    };
    if input.project_id.is_none() {
        return Err("project.managed-worktree-project-required".to_owned());
    }
    if host != "local" || owner_host_id != "local" || project.host_id != "local" {
        return Err("project.managed-worktree-local-only".to_owned());
    }
    if project.deleted {
        return Err("project.deleted".to_owned());
    }
    if let Some(directories) = input.additional_directories
        && !directories.is_empty()
    {
        return Err("project.managed-worktree-directories-unsupported".to_owned());
    }
    let managed_root = std::path::Path::new(managed.repo_root)
        .join(".nibi")
        .join("worktrees");
    if crate::worktree::is_same_path(&managed_root, std::path::Path::new(managed.worktree_root))
        || !crate::worktree::is_path_inside(
            &managed_root,
            std::path::Path::new(managed.worktree_root),
        )
    {
        return Err("project.managed-worktree-invalid".to_owned());
    }
    if !crate::worktree::is_path_inside(
        std::path::Path::new(managed.worktree_root),
        std::path::Path::new(&input.task.workspace_path),
    ) {
        return Err("project.managed-worktree-workspace-outside".to_owned());
    }
    if !project.roots.iter().any(|root| {
        crate::worktree::is_path_inside(
            std::path::Path::new(managed.repo_root),
            std::path::Path::new(&root.root_path),
        )
    }) {
        return Err("project.managed-worktree-project-mismatch".to_owned());
    }
    Ok(())
}

/// 在创建会话命令发出之前写入任务预留行（`reserveCreatedTask`）。
pub(crate) fn reserve_created_task_tx(
    tx: &rusqlite::Transaction<'_>,
    owner_host_id: &str,
    input: &ReserveCreatedTaskInput<'_>,
) -> Result<ProjectDirectories, String> {
    if input.cwd.is_some() != input.worktree_root.is_some() {
        return Err("project.worktree-placement-incomplete".to_owned());
    }
    let key = input.task.workspace_key();
    let host = ensure_host(tx, &key, Some(owner_host_id))?;
    if host != owner_host_id {
        return Err("project.cross-host-move".to_owned());
    }
    let placement = match (input.cwd, input.worktree_root) {
        (Some(cwd), Some(worktree_root)) => Some((cwd, worktree_root)),
        _ => None,
    };
    let inherited = if placement.is_none()
        && let Some(forked_from) = input.forked_from_task_id
    {
        read_inherited_worktree_placement(tx, &key, &host, forked_from)?
    } else {
        None
    };
    let exists = tx
        .query_row(
            "SELECT 1 FROM tasks WHERE workspace_key=? AND task_id=?",
            params![key, input.task.task_id],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .is_some();
    if !exists {
        let project = match input.project_id {
            Some(project_id) => Some(
                read_project_any_host(tx, project_id)?
                    .ok_or_else(|| "project.not-found".to_owned())?,
            ),
            None => None,
        };
        if let Some(project) = project.as_ref() {
            if project.deleted && input.additional_directories.is_none() {
                return Err("project.deleted".to_owned());
            }
            if project.host_id != host {
                return Err("project.cross-host-move".to_owned());
            }
            assert_managed_worktree_reservation(input, project, &host, owner_host_id)?;
            if (placement.is_some() || inherited.is_some()) && host != "local" {
                return Err("project.managed-worktree-local-only".to_owned());
            }
        } else if input.managed_worktree.is_some() || placement.is_some() {
            return Err("project.managed-worktree-project-required".to_owned());
        }
        if let Some(project) = project.as_ref()
            && input.managed_worktree.is_none()
            && placement.is_none()
            && inherited.is_none()
            && input.additional_directories.is_none()
            && !project
                .roots
                .iter()
                .any(|root| root.root_path == input.task.workspace_path)
        {
            return Err("project.cwd-not-in-roots".to_owned());
        }
        if host != "local" && input.additional_directories.is_some() {
            return Err("project.remote-directories-unsupported".to_owned());
        }
        let execution_directories = match input.additional_directories {
            Some(directories) => {
                validate_additional_directories(directories)?;
                Some(
                    serde_json::to_string(directories)
                        .map_err(|error| format!("序列化执行目录失败：{error}"))?,
                )
            }
            None => {
                if input.managed_worktree.is_some() {
                    Some("[]".to_owned())
                } else {
                    inherited
                        .as_ref()
                        .and_then(|inherited| inherited.execution_directories.clone())
                }
            }
        };
        let root_path = placement
            .map(|(cwd, _)| cwd.to_owned())
            .or_else(|| {
                inherited
                    .as_ref()
                    .map(|inherited| inherited.root_path.clone())
            })
            .unwrap_or_else(|| input.task.workspace_path.clone());
        let worktree_root = placement
            .map(|(_, worktree_root)| worktree_root.to_owned())
            .or_else(|| {
                inherited
                    .as_ref()
                    .map(|inherited| inherited.worktree_root.clone())
            });
        tx.execute(
            "INSERT INTO tasks(workspace_key,workspace_path,workspace_identity,task_id,created_at,updated_at,
                               host_id,root_path,project_id,handoff_pending,execution_directories,worktree_root)
             VALUES(?,?,?,?,0,0,?,?,?,?,?,?)",
            params![
                key,
                input.task.workspace_path,
                input.task.workspace_identity,
                input.task.task_id,
                host,
                root_path,
                input.project_id,
                OWNERSHIP_DECIDED,
                execution_directories,
                worktree_root,
            ],
        )
        .map_err(db_error)?;
    }
    resolve_directories_conn(tx, input.task, owner_host_id)
}

/// 撤销尚未成为真实任务的预留行（`releaseReservedTask`）。
pub(crate) fn release_reserved_task_tx(
    tx: &rusqlite::Transaction<'_>,
    owner_host_id: &str,
    task: &TaskRef,
) -> Result<ReleaseReservedTaskOutcome, String> {
    let key = task.workspace_key();
    let row = tx
        .query_row(
            "SELECT host_id, cli_created_at FROM tasks WHERE workspace_key=? AND task_id=?",
            params![key, task.task_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                ))
            },
        )
        .optional()
        .map_err(db_error)?;
    let Some((host_id, cli_created_at)) = row else {
        return Ok(ReleaseReservedTaskOutcome::Absent);
    };
    if host_id.as_deref() != Some(owner_host_id) || cli_created_at.is_some() {
        return Ok(ReleaseReservedTaskOutcome::Kept);
    }
    tx.execute(
        "DELETE FROM tasks WHERE workspace_key=? AND task_id=?",
        params![key, task.task_id],
    )
    .map_err(db_error)?;
    Ok(ReleaseReservedTaskOutcome::Released)
}

pub(crate) fn list_tasks_by_worktree_conn(
    conn: &Connection,
    owner_host_id: &str,
    worktree_root: &str,
) -> Result<Vec<ManagedWorktreeTaskRef>, String> {
    let mut statement = conn
        .prepare(
            "SELECT task_id,workspace_path,workspace_identity,project_id,cli_title,title,archived
             FROM tasks
             WHERE host_id=? AND worktree_root=? AND deleted=0 AND coalesce(cli_deleted,0)=0
             ORDER BY cli_updated_at DESC,task_id",
        )
        .map_err(db_error)?;
    let rows = statement
        .query_map(params![owner_host_id, worktree_root], |row| {
            let cli_title: Option<String> = row.get(4)?;
            let title: Option<String> = row.get(5)?;
            let title = cli_title
                .filter(|value| !value.is_empty())
                .or(title)
                .unwrap_or_default();
            Ok(ManagedWorktreeTaskRef {
                task_id: row.get(0)?,
                workspace_path: row.get(1)?,
                workspace_identity: row.get(2)?,
                project_id: row.get(3)?,
                title,
                archived: row.get::<_, i64>(6)? != 0,
            })
        })
        .map_err(db_error)?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row.map_err(db_error)?);
    }
    Ok(tasks)
}
