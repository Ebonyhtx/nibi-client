//! 原生壳本地会话任务索引（W1-04）：SQLite 元数据 + 旧 `gpui-task-index.json` 迁移。
//!
//! 数据库位于 `config_dir/tasks-index.sqlite`（与 Electron/Node Host 共用同一路径与表结构）。
//! GPUI 只创建/补齐 Node `0001_adopt_task_schema` / `0006_task_group_admissions` /
//! `0008_task_permanent_deletion` 中的基础结构，不写 Node 的 `tasks_schema_migration` /
//! `schema_migration` 账本，也不提前添加 `project_id` / `unarchived_at` / `worktree_root`
//! 等后续迁移专属列：Electron 打开时其迁移账本仍会按序执行并安全补齐这些结构。
//!
//! 归档/置顶/删除态写入 `tasks` 表的 `archived` / `pinned` / `deleted` 列；旧
//! `gpui-task-index.json` 只作为一次性导入输入，导入完成后改名为 `.json.migrated`。

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

use crate::model::SessionSummary;

const BUSY_TIMEOUT_MS: u32 = 5000;
const MAX_LEGACY_JSON_BYTES: u64 = 1024 * 1024;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS tasks (
  workspace_key TEXT NOT NULL,
  workspace_path TEXT NOT NULL,
  workspace_identity TEXT,
  task_id TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  task_status TEXT,
  provider TEXT,
  mode TEXT NOT NULL DEFAULT 'build',
  model TEXT,
  migration_source TEXT,
  forked_from_task_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  unread_at INTEGER,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  deleted INTEGER NOT NULL DEFAULT 0,
  meta_json TEXT NOT NULL DEFAULT '{}',
  PRIMARY KEY (workspace_key, task_id)
);

CREATE INDEX IF NOT EXISTS idx_tasks_workspace_archived_updated
ON tasks (workspace_key, archived, updated_at DESC)
WHERE deleted = 0;

CREATE INDEX IF NOT EXISTS idx_tasks_workspace_pinned_updated
ON tasks (workspace_key, pinned, updated_at DESC)
WHERE deleted = 0;

CREATE TABLE IF NOT EXISTS task_groups (
  group_id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  color TEXT NOT NULL DEFAULT 'gray',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS task_group_members (
  group_id TEXT NOT NULL,
  workspace_key TEXT NOT NULL,
  workspace_path TEXT NOT NULL,
  workspace_identity TEXT,
  task_id TEXT NOT NULL,
  sort_order INTEGER,
  added_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (workspace_key, task_id),
  FOREIGN KEY (group_id) REFERENCES task_groups(group_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS task_group_view_node_orders (
  node_type TEXT NOT NULL,
  node_key TEXT NOT NULL,
  sort_order INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (node_type, node_key)
);

CREATE TABLE IF NOT EXISTS task_group_workspace_bootstraps (
  workspace_key TEXT PRIMARY KEY,
  group_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_task_group_members_group_order
ON task_group_members (group_id, sort_order, added_at);

CREATE INDEX IF NOT EXISTS idx_task_group_view_node_orders_order
ON task_group_view_node_orders (sort_order, created_at);

CREATE TABLE IF NOT EXISTS automations (
  automation_id TEXT PRIMARY KEY,
  title TEXT NOT NULL DEFAULT '',
  cron_expr TEXT NOT NULL,
  prompt TEXT NOT NULL,
  model TEXT,
  provider TEXT,
  workspace_key TEXT NOT NULL,
  workspace_path TEXT NOT NULL,
  workspace_identity TEXT,
  location_kind TEXT NOT NULL DEFAULT 'local',
  recurring INTEGER NOT NULL DEFAULT 1,
  max_runs INTEGER,
  run_count INTEGER NOT NULL DEFAULT 0,
  enabled INTEGER NOT NULL DEFAULT 1,
  lifecycle_status TEXT NOT NULL DEFAULT 'active',
  next_run_at INTEGER,
  last_run_at INTEGER,
  running INTEGER NOT NULL DEFAULT 0,
  claimed_at INTEGER,
  dispatch_status TEXT NOT NULL DEFAULT 'idle',
  dispatch_attempts INTEGER NOT NULL DEFAULT 0,
  retry_at INTEGER,
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_automations_due
ON automations (enabled, next_run_at);

CREATE INDEX IF NOT EXISTS idx_automations_retry
ON automations (enabled, retry_at);

CREATE INDEX IF NOT EXISTS idx_automations_workspace
ON automations (workspace_key);

CREATE TABLE IF NOT EXISTS automation_runs (
  run_id TEXT PRIMARY KEY,
  automation_id TEXT NOT NULL,
  workspace_key TEXT NOT NULL,
  scheduled_at INTEGER,
  trigger TEXT NOT NULL DEFAULT 'schedule',
  dispatch_status TEXT NOT NULL DEFAULT 'claimed',
  outcome TEXT,
  session_id TEXT,
  error TEXT,
  attempts INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_automation_runs_by_automation
ON automation_runs (automation_id, created_at DESC);

CREATE TABLE IF NOT EXISTS off_peak_tasks (
  off_peak_task_id TEXT PRIMARY KEY,
  server_ticket_id TEXT,
  title TEXT NOT NULL DEFAULT '',
  conversation_id TEXT,
  session_id TEXT,
  prompt TEXT NOT NULL,
  permission_mode TEXT NOT NULL,
  model TEXT,
  workspace_key TEXT NOT NULL,
  workspace_path TEXT NOT NULL,
  workspace_identity TEXT,
  status TEXT NOT NULL,
  queued_at INTEGER NOT NULL,
  started_at INTEGER,
  ended_at INTEGER,
  failure_reason TEXT,
  files_changed INTEGER,
  settled_at INTEGER,
  registered_at INTEGER,
  schedulable INTEGER NOT NULL DEFAULT 0,
  queue_position INTEGER,
  next_poll_at INTEGER,
  claim_running INTEGER NOT NULL DEFAULT 0,
  claimed_at INTEGER,
  attempt_count INTEGER NOT NULL DEFAULT 0,
  last_error TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_off_peak_pick
ON off_peak_tasks (status, queued_at);

CREATE INDEX IF NOT EXISTS idx_off_peak_ws
ON off_peak_tasks (workspace_key, status);

CREATE TABLE IF NOT EXISTS task_group_admissions (
  workspace_key TEXT NOT NULL,
  task_id TEXT NOT NULL,
  system_kind TEXT,
  user_organized INTEGER NOT NULL DEFAULT 0,
  creation_id TEXT,
  PRIMARY KEY (workspace_key, task_id)
);

CREATE TABLE IF NOT EXISTS task_purge (
  workspace_key TEXT NOT NULL,
  task_id TEXT NOT NULL,
  operation_id TEXT NOT NULL,
  revision TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('reserved', 'purged')),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (workspace_key, task_id)
);

CREATE INDEX IF NOT EXISTS idx_task_purge_state
ON task_purge (state);

CREATE TRIGGER IF NOT EXISTS task_purge_insert_guard
BEFORE INSERT ON tasks
WHEN EXISTS (
  SELECT 1 FROM task_purge
  WHERE workspace_key = NEW.workspace_key AND task_id = NEW.task_id AND state = 'purged'
)
BEGIN
  SELECT RAISE(ABORT, 'task-data.purged');
END;

CREATE TRIGGER IF NOT EXISTS task_purge_update_guard
BEFORE UPDATE ON tasks
WHEN EXISTS (
  SELECT 1 FROM task_purge
  WHERE workspace_key = NEW.workspace_key AND task_id = NEW.task_id AND state = 'purged'
)
AND (OLD.task_id <> NEW.task_id OR OLD.workspace_key <> NEW.workspace_key OR NEW.deleted = 0)
BEGIN
  SELECT RAISE(ABORT, 'task-data.purged');
END;
"#;

const MIGRATION_0001_COLUMNS: &[(&str, &str, &str)] = &[
    ("tasks", "title_overridden", "INTEGER NOT NULL DEFAULT 0"),
    ("tasks", "last_unread_at", "INTEGER NOT NULL DEFAULT 0"),
    ("tasks", "searchable_text", "TEXT NOT NULL DEFAULT ''"),
    ("tasks", "cron_automation_id", "TEXT"),
    ("tasks", "off_peak_task_id", "TEXT"),
    ("automations", "target_task_id", "TEXT"),
    ("automations", "bot_delivery_target", "TEXT"),
    ("automations", "mode", "TEXT"),
    ("automations", "end_at", "INTEGER"),
    ("automations", "schedule_rule", "TEXT"),
    (
        "automations",
        "schedule_edited_by_user",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    ("automations", "thought_level", "TEXT"),
    ("automations", "model_selection", "TEXT"),
    (
        "automations",
        "scheduled_run_count",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    ("automation_runs", "model_selection", "TEXT"),
    ("off_peak_tasks", "thought_level", "TEXT"),
    ("off_peak_tasks", "model_selection", "TEXT"),
    ("off_peak_tasks", "history_deleted_at", "INTEGER"),
];

const INDEX_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_tasks_cron_automation ON tasks(cron_automation_id, updated_at DESC)
  WHERE cron_automation_id IS NOT NULL AND deleted=0;
CREATE INDEX IF NOT EXISTS idx_tasks_off_peak_task ON tasks(off_peak_task_id, updated_at DESC)
  WHERE off_peak_task_id IS NOT NULL AND deleted=0;
CREATE INDEX IF NOT EXISTS idx_automations_target_task ON automations(target_task_id) WHERE target_task_id IS NOT NULL;
"#;

const BOUND_INDEX_SQL: &str = "CREATE UNIQUE INDEX IF NOT EXISTS idx_off_peak_bound_active ON off_peak_tasks(workspace_key,session_id) WHERE session_id IS NOT NULL AND status NOT IN ('completed','failed','cancelled')";

const LEGACY_IMPORT_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS gpui_task_index_legacy_import (
  task_id TEXT PRIMARY KEY,
  archived INTEGER NOT NULL DEFAULT 0,
  pinned INTEGER NOT NULL DEFAULT 0,
  imported_at INTEGER NOT NULL
);
"#;

pub struct TaskStore {
    conn: Connection,
}

impl TaskStore {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("创建任务索引目录失败：{error}"))?;
        }
        let conn =
            Connection::open(path).map_err(|error| format!("打开任务索引数据库失败：{error}"))?;
        conn.execute_batch(&format!(
            "PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}; PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA journal_size_limit = 67108864;"
        ))
        .map_err(|error| format!("配置任务索引数据库失败：{error}"))?;
        ensure_schema(&conn)?;
        Ok(Self { conn })
    }
}

fn db_error(error: rusqlite::Error) -> String {
    format!("任务索引数据库错误：{error}")
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut statement = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(db_error)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?;
    for name in rows {
        if name.map_err(db_error)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), String> {
    if column_exists(conn, table, column)? {
        return Ok(());
    }
    conn.execute_batch(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {definition};"
    ))
    .map_err(|error| format!("补齐任务索引列 {table}.{column} 失败：{error}"))
}

fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|error| format!("初始化任务索引表失败：{error}"))?;
    for (table, column, definition) in MIGRATION_0001_COLUMNS {
        ensure_column(conn, table, column, definition)?;
    }
    conn.execute_batch(INDEX_SQL)
        .map_err(|error| format!("创建任务索引失败：{error}"))?;
    let duplicate = conn
        .query_row(
            "SELECT 1 FROM off_peak_tasks WHERE session_id IS NOT NULL AND status NOT IN ('completed','failed','cancelled') GROUP BY workspace_key, session_id HAVING count(*)>1 LIMIT 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(db_error)?;
    if duplicate.is_none() {
        conn.execute_batch(BOUND_INDEX_SQL)
            .map_err(|error| format!("创建 off_peak 唯一索引失败：{error}"))?;
    }
    Ok(())
}

/// `tasks` 表中的一行任务事实（仅 GPUI / AppControl 需要的只读列）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRecord {
    pub task_id: String,
    pub title: String,
    pub workspace_path: String,
    pub archived: bool,
    pub pinned: bool,
}

/// Node `projects` 表中的一行项目（已迁移库才有该表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub project_id: String,
    pub title: String,
}

pub struct TaskIndex {
    archived: BTreeSet<String>,
    pinned: BTreeSet<String>,
    workspace_path: String,
    store: Option<TaskStore>,
    load_error: Option<String>,
}

impl Default for TaskIndex {
    fn default() -> Self {
        Self {
            archived: BTreeSet::new(),
            pinned: BTreeSet::new(),
            workspace_path: String::new(),
            store: None,
            load_error: Some("任务索引尚未初始化".to_owned()),
        }
    }
}

pub fn load_task_index(workspace: &Path) -> TaskIndex {
    let Some(paths) = crate::paths::ShellPaths::resolve() else {
        return TaskIndex {
            load_error: Some("找不到用户目录".to_owned()),
            ..TaskIndex::default()
        };
    };
    load_from_parts(
        &paths.tasks_index_sqlite(),
        &paths.task_index_file(),
        workspace,
    )
}

#[cfg(test)]
pub(crate) fn load_task_index_at(
    db_path: &Path,
    legacy_json: &Path,
    workspace: &Path,
) -> TaskIndex {
    load_from_parts(db_path, legacy_json, workspace)
}

impl TaskIndex {
    /// 查询当前工作区里未删除的任务行（AppControl 解析目标与归档事实）。
    pub fn task_record(&self, session_id: &str) -> Result<Option<TaskRecord>, String> {
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        // Node 迁移后的库才有 cli_deleted 列：CLI 侧删除的事实也要视为已删除。
        let cli_filter = if column_exists(&store.conn, "tasks", "cli_deleted")? {
            " AND COALESCE(cli_deleted, 0) = 0"
        } else {
            ""
        };
        let sql = format!(
            "SELECT task_id, title, workspace_path, archived, pinned
             FROM tasks
             WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0{cli_filter}"
        );
        let record = store
            .conn
            .query_row(&sql, params![self.workspace_path, session_id], |row| {
                Ok(TaskRecord {
                    task_id: row.get::<_, String>(0)?,
                    title: row.get::<_, String>(1)?,
                    workspace_path: row.get::<_, String>(2)?,
                    archived: row.get::<_, i64>(3)? != 0,
                    pinned: row.get::<_, i64>(4)? != 0,
                })
            })
            .optional()
            .map_err(db_error)?;
        Ok(record)
    }

    /// 读取 Node 项目表（若已迁移）；返回 `None` 表示当前库尚未建立 `projects` 表。
    pub fn read_projects(&self) -> Result<Option<Vec<ProjectRecord>>, String> {
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        if !table_exists(&store.conn, "projects")? {
            return Ok(None);
        }
        let mut statement = store
            .conn
            .prepare(
                "SELECT project_id, name FROM projects
                 WHERE deleted = 0 AND host_id = 'local'
                 ORDER BY position ASC, project_id ASC",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(ProjectRecord {
                    project_id: row.get(0)?,
                    title: row.get(1)?,
                })
            })
            .map_err(db_error)?;
        let mut projects = Vec::new();
        for row in rows {
            projects.push(row.map_err(db_error)?);
        }
        Ok(Some(projects))
    }

    pub fn is_archived(&self, session_id: &str) -> bool {
        self.archived.contains(session_id)
    }

    pub fn is_pinned(&self, session_id: &str) -> bool {
        self.pinned.contains(session_id)
    }

    pub fn set_archived(&mut self, session_id: &str, archived: bool) -> Result<(), String> {
        self.update_flag(session_id, Flag::Archived(archived))
    }

    pub fn set_pinned(&mut self, session_id: &str, pinned: bool) -> Result<(), String> {
        self.update_flag(session_id, Flag::Pinned(pinned))
    }

    pub fn forget(&mut self, session_id: &str) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        let transaction = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        transaction
            .execute(
                "UPDATE tasks SET deleted = 1 WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0",
                params![self.workspace_path, session_id],
            )
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)?;
        self.archived.remove(session_id);
        self.pinned.remove(session_id);
        Ok(())
    }

    /// 把内核会话列表同步进 `tasks` 表（只更新 GPUI 拥有的基础元数据列）。
    ///
    /// 已删除的行不会被会话列表复活；旧 JSON 迁移留下的待应用归档/置顶标记会在首次
    /// 见到对应会话时合并进行并清除待办。
    pub fn sync_sessions(&mut self, sessions: &[SessionSummary]) -> Result<(), String> {
        let workspace_path = self.workspace_path.clone();
        {
            let Some(store) = self.store.as_mut() else {
                return Err(self.unavailable_error());
            };
            let transaction = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let has_pending = table_exists(&transaction, "gpui_task_index_legacy_import")?;
            let now = now_millis();
            for session in sessions {
                let existing = transaction
                    .query_row(
                        "SELECT created_at, deleted FROM tasks WHERE workspace_key = ?1 AND task_id = ?2",
                        params![workspace_path, session.id],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                    )
                    .optional()
                    .map_err(db_error)?;
                let (archived, pinned) = if has_pending {
                    transaction
                        .query_row(
                            "SELECT archived, pinned FROM gpui_task_index_legacy_import WHERE task_id = ?1",
                            params![session.id],
                            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                        )
                        .optional()
                        .map_err(db_error)?
                        .unwrap_or((0, 0))
                } else {
                    (0, 0)
                };
                if has_pending {
                    transaction
                        .execute(
                            "DELETE FROM gpui_task_index_legacy_import WHERE task_id = ?1",
                            params![session.id],
                        )
                        .map_err(db_error)?;
                }
                if existing.is_some_and(|(_, deleted)| deleted != 0) {
                    continue;
                }
                let activity = if session.last_activity_at > 0 {
                    session.last_activity_at as i64
                } else {
                    now
                };
                let created_at = existing
                    .and_then(|(created_at, _)| (created_at > 0).then_some(created_at))
                    .unwrap_or(activity);
                let task_status = match session.phase.as_str() {
                    "running" | "prewarming" => Some("running"),
                    "error" | "failed" => Some("error"),
                    "completed" => Some("completed"),
                    "interrupted" => Some("interrupted"),
                    _ => None,
                };
                let meta_status = match task_status {
                    Some("running") => Some("running"),
                    Some("error") => Some("error"),
                    Some("completed" | "interrupted") => Some("completed"),
                    _ => None,
                };
                let mut meta = json!({
                    "taskId": session.id,
                    "traceId": format!("nibi-{}", session.id),
                    "title": session.title,
                    "workspacePath": workspace_path,
                    "createdAt": created_at,
                    "updatedAt": activity,
                    "mode": "build",
                    "provider": "nibi-agent",
                });
                if let Some(status) = meta_status {
                    meta["status"] = json!(status);
                }
                let meta_json = serde_json::to_string(&meta)
                    .map_err(|error| format!("序列化任务元数据失败：{error}"))?;
                transaction
                    .execute(
                        "INSERT INTO tasks (
                          workspace_key, workspace_path, workspace_identity, task_id, title,
                          task_status, provider, mode, model, migration_source, forked_from_task_id,
                          created_at, updated_at, unread_at, last_unread_at,
                          pinned, archived, deleted, title_overridden, searchable_text, meta_json
                        ) VALUES (
                          ?1, ?2, NULL, ?3, ?4,
                          ?5, 'nibi-agent', 'build', NULL, NULL, NULL,
                          ?6, ?7, NULL, 0,
                          ?8, ?9, 0, 0, '', ?10
                        )
                        ON CONFLICT(workspace_key, task_id) DO UPDATE SET
                          workspace_path = excluded.workspace_path,
                          title = excluded.title,
                          task_status = excluded.task_status,
                          provider = COALESCE(tasks.provider, excluded.provider),
                          updated_at = excluded.updated_at,
                          pinned = MAX(tasks.pinned, excluded.pinned),
                          archived = MAX(tasks.archived, excluded.archived),
                          meta_json = excluded.meta_json
                        WHERE tasks.deleted = 0",
                        params![
                            workspace_path,
                            workspace_path,
                            session.id,
                            session.title,
                            task_status,
                            created_at,
                            activity,
                            pinned,
                            archived,
                            meta_json,
                        ],
                    )
                    .map_err(db_error)?;
            }
            transaction.commit().map_err(db_error)?;
        }
        self.refresh_sets()
    }

    fn update_flag(&mut self, session_id: &str, flag: Flag) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        let transaction = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let changed = match flag {
            Flag::Pinned(pinned) => transaction
                .execute(
                    "UPDATE tasks SET pinned = ?1 WHERE workspace_key = ?2 AND task_id = ?3 AND deleted = 0",
                    params![pinned as i64, self.workspace_path, session_id],
                )
                .map_err(db_error)?,
            Flag::Archived(archived) => {
                if column_exists(&transaction, "tasks", "unarchived_at")? {
                    let unarchived_at = (!archived).then(now_millis);
                    transaction
                        .execute(
                            "UPDATE tasks SET archived = ?1, unarchived_at = CASE WHEN ?2 THEN NULL ELSE ?3 END WHERE workspace_key = ?4 AND task_id = ?5 AND deleted = 0",
                            params![
                                archived as i64,
                                archived as i64,
                                unarchived_at,
                                self.workspace_path,
                                session_id
                            ],
                        )
                        .map_err(db_error)?
                } else {
                    transaction
                        .execute(
                            "UPDATE tasks SET archived = ?1 WHERE workspace_key = ?2 AND task_id = ?3 AND deleted = 0",
                            params![archived as i64, self.workspace_path, session_id],
                        )
                        .map_err(db_error)?
                }
            }
        };
        if changed == 0 {
            return Err(format!("任务索引中不存在会话：{session_id}"));
        }
        transaction.commit().map_err(db_error)?;
        match flag {
            Flag::Pinned(pinned) => {
                if pinned {
                    self.pinned.insert(session_id.to_owned());
                } else {
                    self.pinned.remove(session_id);
                }
            }
            Flag::Archived(archived) => {
                if archived {
                    self.archived.insert(session_id.to_owned());
                } else {
                    self.archived.remove(session_id);
                }
            }
        }
        Ok(())
    }

    fn refresh_sets(&mut self) -> Result<(), String> {
        let Some(store) = self.store.as_ref() else {
            return Ok(());
        };
        let (archived, pinned) = {
            let mut statement = store
                .conn
                .prepare(
                    "SELECT task_id, archived, pinned FROM tasks WHERE workspace_key = ?1 AND deleted = 0 AND (archived = 1 OR pinned = 1)",
                )
                .map_err(db_error)?;
            let rows = statement
                .query_map(params![self.workspace_path], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .map_err(db_error)?;
            let mut archived = BTreeSet::new();
            let mut pinned = BTreeSet::new();
            for row in rows {
                let (task_id, is_archived, is_pinned) = row.map_err(db_error)?;
                if is_archived != 0 {
                    archived.insert(task_id.clone());
                }
                if is_pinned != 0 {
                    pinned.insert(task_id);
                }
            }
            (archived, pinned)
        };
        self.archived = archived;
        self.pinned = pinned;
        Ok(())
    }

    fn unavailable_error(&self) -> String {
        self.load_error
            .clone()
            .unwrap_or_else(|| "任务索引不可用".to_owned())
    }
}

#[derive(Clone, Copy)]
enum Flag {
    Archived(bool),
    Pinned(bool),
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        params![table],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(db_error)
}

fn load_from_parts(db_path: &Path, legacy_json: &Path, workspace: &Path) -> TaskIndex {
    let workspace = std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let workspace_path = workspace.to_string_lossy().into_owned();
    match TaskStore::open(db_path) {
        Ok(mut store) => {
            if let Err(error) = import_legacy_json(&mut store, legacy_json) {
                crate::logging::warn("task-index", &format!("导入旧任务索引失败：{error}"));
            }
            let mut index = TaskIndex {
                archived: BTreeSet::new(),
                pinned: BTreeSet::new(),
                workspace_path,
                store: Some(store),
                load_error: None,
            };
            if let Err(error) = index.refresh_sets() {
                crate::logging::warn("task-index", &format!("读取任务索引失败：{error}"));
                index.load_error = Some(error);
            }
            index
        }
        Err(error) => {
            crate::logging::warn("task-index", &error);
            TaskIndex {
                archived: BTreeSet::new(),
                pinned: BTreeSet::new(),
                workspace_path,
                store: None,
                load_error: Some(error),
            }
        }
    }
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

fn import_legacy_json(store: &mut TaskStore, path: &Path) -> Result<(), String> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("读取旧任务索引失败：{error}")),
    };
    if metadata.len() > MAX_LEGACY_JSON_BYTES {
        return Err("旧任务索引文件过大".to_owned());
    }
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("读取旧任务索引失败：{error}"))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("解析旧任务索引失败：{error}"))?;
    let archived = parse_set(&value["archived"]);
    let pinned = parse_set(&value["pinned"]);
    let transaction = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    transaction
        .execute_batch(LEGACY_IMPORT_TABLE_SQL)
        .map_err(db_error)?;
    let now = now_millis();
    let ids: BTreeSet<&String> = archived.iter().chain(pinned.iter()).collect();
    for id in ids {
        let archived_flag = if archived.contains(id) { 1 } else { 0 };
        let pinned_flag = if pinned.contains(id) { 1 } else { 0 };
        transaction
            .execute(
                "INSERT INTO gpui_task_index_legacy_import(task_id, archived, pinned, imported_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(task_id) DO UPDATE SET
                   archived = MAX(archived, excluded.archived),
                   pinned = MAX(pinned, excluded.pinned)",
                params![id, archived_flag, pinned_flag, now],
            )
            .map_err(db_error)?;
        transaction
            .execute(
                "UPDATE tasks SET archived = MAX(archived, ?1), pinned = MAX(pinned, ?2) WHERE task_id = ?3",
                params![archived_flag, pinned_flag, id],
            )
            .map_err(db_error)?;
    }
    transaction
        .execute(
            "DELETE FROM gpui_task_index_legacy_import WHERE EXISTS (SELECT 1 FROM tasks WHERE tasks.task_id = gpui_task_index_legacy_import.task_id)",
            [],
        )
        .map_err(db_error)?;
    transaction.commit().map_err(db_error)?;
    let migrated = path.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(path, &migrated) {
        crate::logging::warn(
            "task-index",
            &format!(
                "旧任务索引已导入但改名失败（{}）：{error}",
                migrated.display()
            ),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-task-index-{label}-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    fn session(id: &str, title: &str, updated_at: u64) -> SessionSummary {
        SessionSummary {
            id: id.to_owned(),
            title: title.to_owned(),
            phase: "idle".to_owned(),
            pending_kind: None,
            pending_tool: None,
            last_activity_at: updated_at,
        }
    }

    #[test]
    fn creates_node_compatible_base_schema_without_stealing_future_migrations() {
        let root = temp_root("schema");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let index = load_from_parts(&db_path, &root.join("legacy.json"), &workspace);
        assert!(!index.is_archived("x"));
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(journal_mode.to_lowercase(), "wal");
        for table in [
            "tasks",
            "task_groups",
            "task_group_members",
            "task_group_view_node_orders",
            "task_group_workspace_bootstraps",
            "automations",
            "automation_runs",
            "off_peak_tasks",
            "task_group_admissions",
            "task_purge",
        ] {
            assert!(
                table_exists(&conn, table).expect("table_exists"),
                "missing table {table}"
            );
        }
        for column in [
            "title_overridden",
            "last_unread_at",
            "searchable_text",
            "cron_automation_id",
        ] {
            assert!(
                column_exists(&conn, "tasks", column).expect("column_exists"),
                "missing tasks.{column}"
            );
        }
        // 留给 Node 迁移账本处理的列不能提前出现，否则 0005/0008/0009 会重复 ALTER。
        for column in ["project_id", "worktree_root", "unarchived_at"] {
            assert!(
                !column_exists(&conn, "tasks", column).expect("column_exists"),
                "tasks.{column} must be left for Node migrations"
            );
        }
        assert!(!table_exists(&conn, "tasks_schema_migration").expect("ledger"));
        assert!(!table_exists(&conn, "schema_migration").expect("project ledger"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn imports_legacy_json_into_sqlite_and_applies_to_synced_sessions() {
        let root = temp_root("legacy");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("gpui-task-index.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        std::fs::write(&legacy, br#"{"archived":["s1","future"],"pinned":["s2"]}"#)
            .expect("write legacy");
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        assert!(!index.is_archived("s1")); // 尚无任务行，待同步时应用
        assert!(!legacy.exists());
        assert!(root.join("gpui-task-index.json.migrated").exists());
        index
            .sync_sessions(&[session("s1", "第一", 1000), session("s2", "第二", 2000)])
            .expect("sync sessions");
        assert!(index.is_archived("s1"));
        assert!(index.is_pinned("s2"));
        assert!(!index.is_archived("s2"));
        index
            .sync_sessions(&[session("future", "未来", 3000)])
            .expect("sync future");
        assert!(index.is_archived("future"));
        // 再次同步更新标题，但保留归档/置顶状态。
        index
            .sync_sessions(&[session("s1", "新标题", 4000)])
            .expect("resync");
        assert!(index.is_archived("s1"));
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        let (title, archived, pinned): (String, i64, i64) = conn
            .query_row(
                "SELECT title, archived, pinned FROM tasks WHERE task_id = 's1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("s1 row");
        assert_eq!(title, "新标题");
        assert_eq!(archived, 1);
        assert_eq!(pinned, 0);
        let pending: i64 = conn
            .query_row(
                "SELECT count(*) FROM gpui_task_index_legacy_import",
                [],
                |row| row.get(0),
            )
            .expect("pending count");
        assert_eq!(pending, 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn state_persists_across_reopen_is_workspace_scoped_and_forget_is_tombstone() {
        let root = temp_root("persist");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace_a = root.join("a");
        let workspace_b = root.join("b");
        std::fs::create_dir_all(&workspace_a).expect("mkdir a");
        std::fs::create_dir_all(&workspace_b).expect("mkdir b");
        let mut index_a = load_from_parts(&db_path, &legacy, &workspace_a);
        index_a
            .sync_sessions(&[session("s1", "A", 100)])
            .expect("sync a");
        index_a.set_archived("s1", true).expect("archive");
        index_a.set_pinned("s1", true).expect("pin");
        assert!(index_a.set_archived("missing", true).is_err());
        drop(index_a);

        let mut index_b = load_from_parts(&db_path, &legacy, &workspace_b);
        index_b
            .sync_sessions(&[session("s1", "B", 200)])
            .expect("sync b");
        assert!(!index_b.is_archived("s1"));
        assert!(!index_b.is_pinned("s1"));
        drop(index_b);

        let mut reopened = load_from_parts(&db_path, &legacy, &workspace_a);
        assert!(reopened.is_archived("s1"));
        assert!(reopened.is_pinned("s1"));
        reopened.forget("s1").expect("forget");
        assert!(!reopened.is_archived("s1"));
        assert!(!reopened.is_pinned("s1"));
        // 已删除的行不会被会话列表复活。
        reopened
            .sync_sessions(&[session("s1", "A again", 300)])
            .expect("sync after delete");
        assert!(!reopened.is_archived("s1"));
        drop(reopened);

        let conn = Connection::open(&db_path).expect("open db");
        let (deleted, title): (i64, String) = conn
            .query_row(
                "SELECT deleted, title FROM tasks WHERE workspace_key = ?1 AND task_id = 's1'",
                params![
                    std::path::absolute(&workspace_a)
                        .expect("absolute")
                        .to_string_lossy()
                        .into_owned()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("row");
        assert_eq!(deleted, 1);
        assert_eq!(title, "A");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn opening_existing_node_migrated_database_preserves_ledgers_and_columns() {
        let root = temp_root("node-db");
        let db_path = root.join("tasks-index.sqlite");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        {
            let conn = Connection::open(&db_path).expect("open db");
            conn.execute_batch(SCHEMA_SQL).expect("base schema");
            conn.execute_batch(
                "ALTER TABLE tasks ADD COLUMN project_id TEXT;
                 ALTER TABLE tasks ADD COLUMN worktree_root TEXT;
                 ALTER TABLE tasks ADD COLUMN unarchived_at INTEGER;
                 CREATE TABLE tasks_schema_migration (id text primary key, checksum text not null, time_applied integer not null);
                 CREATE TABLE schema_migration (id text primary key, checksum text not null, app_version text, applied_at integer not null);
                 INSERT INTO tasks_schema_migration VALUES ('0001_adopt_task_schema', 'node-checksum', 1);
                 INSERT INTO schema_migration VALUES ('0005_projects', 'node-checksum', '3.12.0', 1);",
            )
            .expect("simulate node schema");
        }
        let mut index = load_from_parts(&db_path, &root.join("legacy.json"), &workspace);
        index
            .sync_sessions(&[session("s1", "兼容", 100)])
            .expect("sync");
        index.set_archived("s1", true).expect("archive");
        index.set_archived("s1", false).expect("unarchive");
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        let task_ledger: i64 = conn
            .query_row(
                "SELECT count(*) FROM tasks_schema_migration WHERE id = '0001_adopt_task_schema' AND checksum = 'node-checksum'",
                [],
                |row| row.get(0),
            )
            .expect("task ledger");
        let project_ledger: i64 = conn
            .query_row(
                "SELECT count(*) FROM schema_migration WHERE id = '0005_projects' AND checksum = 'node-checksum'",
                [],
                |row| row.get(0),
            )
            .expect("project ledger");
        assert_eq!(task_ledger, 1);
        assert_eq!(project_ledger, 1);
        for column in ["project_id", "worktree_root", "unarchived_at"] {
            assert!(column_exists(&conn, "tasks", column).expect("column_exists"));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_legacy_json_is_preserved_and_does_not_block_sqlite_index() {
        let root = temp_root("corrupt");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("gpui-task-index.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        std::fs::write(&legacy, b"not json").expect("write corrupt legacy");
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        assert!(legacy.exists());
        index
            .sync_sessions(&[session("s1", "A", 100)])
            .expect("sync works despite corrupt legacy");
        index.set_pinned("s1", true).expect("pin");
        assert!(index.is_pinned("s1"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unarchive_sets_unarchived_at_when_node_column_exists() {
        let root = temp_root("unarchived");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        index
            .sync_sessions(&[session("s1", "A", 100)])
            .expect("sync");
        index.set_archived("s1", true).expect("archive");
        drop(index);
        let conn = Connection::open(&db_path).expect("open db");
        conn.execute_batch("ALTER TABLE tasks ADD COLUMN unarchived_at INTEGER;")
            .expect("simulate node migration 0009");
        drop(conn);

        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        index.set_archived("s1", false).expect("unarchive");
        drop(index);
        let conn = Connection::open(&db_path).expect("open db");
        let unarchived_at: Option<i64> = conn
            .query_row(
                "SELECT unarchived_at FROM tasks WHERE task_id = 's1'",
                [],
                |row| row.get(0),
            )
            .expect("row");
        assert!(unarchived_at.is_some());
        let _ = std::fs::remove_dir_all(root);
    }
}
