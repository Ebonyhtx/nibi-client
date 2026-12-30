//! 原生壳本地会话任务索引（W1-04/W1-05）：SQLite 元数据、项目/分组/未读/搜索与旧
//! `gpui-task-index.json` 迁移。
//!
//! 数据库位于 `config_dir/tasks-index.sqlite`（与 Electron/Node Host 共用同一路径与表结构）。
//! GPUI 创建基础 `tasks` / 分组 / 自动化表，并执行 Node `projectStorage` 的
//! `0005_projects` … `0009_task_unarchived_at` 迁移与 `reconcileLegacy`：`schema_migration`
//! 账本写入与 Node 完全一致的 checksum，Electron 再次打开会跳过这些迁移而不会重复建项目
//! 或重复 `ALTER TABLE`。`tasks_schema_migration` 仍留给 Node 任务迁移账本。
//!
//! 归档/置顶/未读/删除态写入 `tasks` 表；旧 `gpui-task-index.json` 只作为一次性导入输入，
//! 导入完成后改名为 `.json.migrated`。

use std::collections::{BTreeMap, BTreeSet};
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

pub(crate) struct TaskStore {
    pub(crate) conn: Connection,
}

impl TaskStore {
    pub(crate) fn open(path: &Path, settings: Option<&Value>) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("创建任务索引目录失败：{error}"))?;
        }
        let mut conn =
            Connection::open(path).map_err(|error| format!("打开任务索引数据库失败：{error}"))?;
        conn.execute_batch(&format!(
            "PRAGMA busy_timeout = {BUSY_TIMEOUT_MS}; PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA journal_size_limit = 67108864;"
        ))
        .map_err(|error| format!("配置任务索引数据库失败：{error}"))?;
        ensure_schema(&mut conn, settings)?;
        Ok(Self { conn })
    }
}

pub(crate) fn db_error(error: rusqlite::Error) -> String {
    format!("任务索引数据库错误：{error}")
}

pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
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

fn ensure_schema(conn: &mut Connection, settings: Option<&Value>) -> Result<(), String> {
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
    crate::project_storage::migrate(conn, settings, now_millis())?;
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
    pub unread_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSearchHit {
    pub task_id: String,
    pub title: String,
    pub archived: bool,
    pub pinned: bool,
    pub unread_at: Option<i64>,
    pub snippets: Vec<String>,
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
    unread: BTreeMap<String, i64>,
    workspace_path: String,
    store: Option<TaskStore>,
    load_error: Option<String>,
}

impl Default for TaskIndex {
    fn default() -> Self {
        Self {
            archived: BTreeSet::new(),
            pinned: BTreeSet::new(),
            unread: BTreeMap::new(),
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
    load_from_parts_with_settings(
        &paths.tasks_index_sqlite(),
        &paths.task_index_file(),
        workspace,
        crate::settings::raw_json().as_ref(),
    )
}

/// 从指定 SQLite 与遗留 JSON 路径加载任务索引（供快照沙盒与测试使用）。
pub fn load_task_index_from_db(db_path: &Path, legacy_json: &Path, workspace: &Path) -> TaskIndex {
    load_from_parts_with_settings(db_path, legacy_json, workspace, None)
}

#[cfg(test)]
pub(crate) fn load_task_index_at(
    db_path: &Path,
    legacy_json: &Path,
    workspace: &Path,
) -> TaskIndex {
    load_task_index_from_db(db_path, legacy_json, workspace)
}

#[cfg(test)]
pub(crate) fn load_task_index_at_with_settings(
    db_path: &Path,
    legacy_json: &Path,
    workspace: &Path,
    settings: Option<&Value>,
) -> TaskIndex {
    load_from_parts_with_settings(db_path, legacy_json, workspace, settings)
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
            "SELECT task_id, title, workspace_path, archived, pinned, unread_at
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
                    unread_at: row.get::<_, Option<i64>>(5)?,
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

    pub fn workspace_path(&self) -> &str {
        &self.workspace_path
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

    pub fn unread_at(&self, session_id: &str) -> Option<i64> {
        self.unread.get(session_id).copied()
    }

    /// 当前工作区未删除任务中的未读数量（排除归档任务），与侧栏蓝点同源。
    pub fn unread_count(&self) -> usize {
        self.unread
            .keys()
            .filter(|session_id| !self.archived.contains(*session_id))
            .count()
    }

    pub fn set_unread(&mut self, session_id: &str, unread: bool) -> Result<Option<i64>, String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        let transaction = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        if unread {
            let row = transaction
                .query_row(
                    "SELECT unread_at, last_unread_at FROM tasks WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0",
                    params![self.workspace_path, session_id],
                    |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(db_error)?;
            let Some((current, last)) = row else {
                return Err(format!("任务索引中不存在会话：{session_id}"));
            };
            let marker = now_millis()
                .max(last.saturating_add(1))
                .max(current.unwrap_or(0).saturating_add(1));
            transaction
                .execute(
                    "UPDATE tasks SET unread_at = ?1, last_unread_at = MAX(last_unread_at, ?1) WHERE workspace_key = ?2 AND task_id = ?3 AND deleted = 0",
                    params![marker, self.workspace_path, session_id],
                )
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            self.unread.insert(session_id.to_owned(), marker);
            Ok(Some(marker))
        } else {
            let changed = transaction
                .execute(
                    "UPDATE tasks SET last_unread_at = MAX(last_unread_at, COALESCE(unread_at, 0)), unread_at = NULL WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0",
                    params![self.workspace_path, session_id],
                )
                .map_err(db_error)?;
            if changed == 0 {
                return Err(format!("任务索引中不存在会话：{session_id}"));
            }
            transaction.commit().map_err(db_error)?;
            self.unread.remove(session_id);
            Ok(None)
        }
    }

    pub fn clear_unread_if_matches(
        &mut self,
        session_id: &str,
        expected_unread_at: i64,
    ) -> Result<bool, String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        let transaction = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let deleted: Option<i64> = transaction
            .query_row(
                "SELECT deleted FROM tasks WHERE workspace_key = ?1 AND task_id = ?2",
                params![self.workspace_path, session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        if deleted.is_none_or(|deleted| deleted != 0) {
            return Err(format!("任务索引中不存在会话：{session_id}"));
        }
        let changed = transaction
            .execute(
                "UPDATE tasks SET last_unread_at = MAX(last_unread_at, COALESCE(unread_at, 0)), unread_at = NULL WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0 AND unread_at = ?3",
                params![self.workspace_path, session_id, expected_unread_at],
            )
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)?;
        if changed > 0 {
            self.unread.remove(session_id);
        }
        Ok(changed > 0)
    }

    pub fn set_searchable_text(&mut self, session_id: &str, text: &str) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        let transaction = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        transaction
            .execute(
                "UPDATE tasks SET searchable_text = ?1 WHERE workspace_key = ?2 AND task_id = ?3 AND deleted = 0",
                params![text, self.workspace_path, session_id],
            )
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)?;
        Ok(())
    }

    pub fn search_tasks(
        &self,
        query: &str,
        include_archived: bool,
    ) -> Result<Vec<TaskSearchHit>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        let cli_filter = if column_exists(&store.conn, "tasks", "cli_deleted")? {
            " AND COALESCE(cli_deleted, 0) = 0"
        } else {
            ""
        };
        let sql = format!(
            "SELECT task_id, title, searchable_text, archived, pinned, unread_at
             FROM tasks
             WHERE workspace_key = ?1 AND deleted = 0{cli_filter}
             ORDER BY updated_at DESC, task_id"
        );
        let mut statement = store.conn.prepare(&sql).map_err(db_error)?;
        let rows = statement
            .query_map(params![self.workspace_path], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, Option<i64>>(5)?,
                ))
            })
            .map_err(db_error)?;
        let lower_query = query.to_lowercase();
        let mut hits = Vec::new();
        for row in rows {
            let (task_id, title, searchable_text, archived, pinned, unread_at) =
                row.map_err(db_error)?;
            if archived && !include_archived {
                continue;
            }
            let title_match = title.to_lowercase().contains(&lower_query);
            let text_match = searchable_text.to_lowercase().contains(&lower_query);
            if !title_match && !text_match {
                continue;
            }
            let mut snippets = if text_match {
                build_search_snippets(&searchable_text, query)
            } else {
                Vec::new()
            };
            if snippets.is_empty() {
                let fallback = normalize_search_snippet(&searchable_text);
                if !fallback.is_empty() {
                    snippets.push(fallback);
                }
            }
            hits.push(TaskSearchHit {
                task_id,
                title,
                archived,
                pinned,
                unread_at,
                snippets,
            });
        }
        Ok(hits)
    }

    pub fn projects(&self) -> Result<Vec<crate::project_storage::VirtualProject>, String> {
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::read_projects(&store.conn, "local", false)
    }

    pub fn save_project(
        &mut self,
        input: &crate::project_storage::SaveProjectInput,
    ) -> Result<crate::project_storage::VirtualProject, String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::save_project(&mut store.conn, "local", input)
    }

    pub fn delete_project(&mut self, project_id: &str) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::delete_project(&mut store.conn, "local", project_id)
    }

    pub fn reorder_projects(&mut self, ids: &[String]) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::reorder_projects(&mut store.conn, "local", ids)
    }

    pub fn initialize_project_root(
        &mut self,
        project_id: &str,
        path: &str,
    ) -> Result<crate::project_storage::VirtualProject, String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::initialize_project_root(&mut store.conn, "local", project_id, path)
    }

    pub fn move_task_to_project(
        &mut self,
        task: &crate::project_storage::TaskRef,
        project_id: &str,
        add_missing_root: bool,
    ) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::move_task(
            &mut store.conn,
            "local",
            task,
            project_id,
            add_missing_root,
        )
    }

    pub fn read_task_cwd(
        &self,
        task: &crate::project_storage::TaskRef,
    ) -> Result<Option<String>, String> {
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        crate::project_storage::read_task_cwd_conn(&store.conn, task, "local")
    }

    pub fn group_structure(&self) -> Result<crate::task_groups::TaskGroupStructure, String> {
        let Some(store) = self.store.as_ref() else {
            return Err(self.unavailable_error());
        };
        crate::task_groups::read(&store.conn)
    }

    pub fn save_group(
        &mut self,
        id: Option<&str>,
        title: Option<&str>,
        color: Option<&str>,
    ) -> Result<crate::task_groups::TaskGroup, String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::task_groups::save(&mut store.conn, id, title, color)
    }

    pub fn ungroup_tasks(&mut self, group_id: &str) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::task_groups::ungroup(&mut store.conn, group_id)
    }

    pub fn move_group_node(
        &mut self,
        input: &crate::task_groups::MoveGroupNode,
    ) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::task_groups::move_node(&mut store.conn, input)
    }

    pub fn admit_group_tasks(
        &mut self,
        facts: &[crate::task_groups::GroupTaskFact],
        placement: Option<&crate::task_groups::Placement>,
    ) -> Result<(), String> {
        let Some(store) = self.store.as_mut() else {
            return Err(self.unavailable_error());
        };
        crate::task_groups::admit(&mut store.conn, facts, placement)
    }

    pub fn archive_inactive(
        &mut self,
        cutoff: i64,
        active_tasks: &[(String, String)],
    ) -> Result<Vec<String>, String> {
        let archived = {
            let Some(store) = self.store.as_mut() else {
                return Err(self.unavailable_error());
            };
            crate::project_storage::archive_inactive(
                &mut store.conn,
                "local",
                cutoff,
                active_tasks,
            )?
        };
        self.refresh_sets()?;
        Ok(archived.into_iter().map(|task| task.task_id).collect())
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
        self.unread.remove(session_id);
        Ok(())
    }

    /// 把内核会话列表同步进 `tasks` 表（更新基础元数据与 CLI 展示事实列）。
    ///
    /// 已删除的行不会被会话列表复活；旧 JSON 迁移留下的待应用归档/置顶标记会在首次
    /// 见到对应会话时合并进行并清除待办；新行补齐 `host_id/root_path/project_id/cli_*`
    /// 与 `handoff_pending`，使 Electron/Node 打开同一索引时能按既有契约展示。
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
            let project_id = crate::project_storage::unique_root_project(
                &transaction,
                "local",
                &workspace_path,
            )?;
            let mut group_facts = Vec::with_capacity(sessions.len());
            for session in sessions {
                let existing = transaction
                    .query_row(
                        "SELECT created_at, deleted, archived, meta_json, cron_automation_id FROM tasks WHERE workspace_key = ?1 AND task_id = ?2",
                        params![workspace_path, session.id],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, i64>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, Option<String>>(4)?,
                            ))
                        },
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
                if existing
                    .as_ref()
                    .is_some_and(|(_, deleted, _, _, _)| *deleted != 0)
                {
                    continue;
                }
                let existing_archived = existing
                    .as_ref()
                    .is_some_and(|(_, _, archived, _, _)| *archived != 0);
                let existing_cron_automation_id =
                    existing
                        .as_ref()
                        .and_then(|(_, _, _, meta_json, cron_automation_id)| {
                            serde_json::from_str::<Value>(meta_json)
                                .ok()
                                .and_then(|meta| {
                                    meta["cronAutomationId"]
                                        .as_str()
                                        .map(str::trim)
                                        .filter(|id| !id.is_empty())
                                        .map(str::to_owned)
                                })
                                .or_else(|| {
                                    cron_automation_id
                                        .clone()
                                        .filter(|id| !id.trim().is_empty())
                                })
                        });
                let activity = if session.last_activity_at > 0 {
                    session.last_activity_at as i64
                } else {
                    now
                };
                let created_at = existing
                    .as_ref()
                    .and_then(|(created_at, _, _, _, _)| (*created_at > 0).then_some(*created_at))
                    .unwrap_or(activity);
                let task_status = match session.phase.as_str() {
                    "running" | "prewarming" => Some("running"),
                    "error" | "failed" => Some("error"),
                    "completedSuccess" | "completed" => Some("completed"),
                    "completedInterrupted" | "interrupted" => Some("interrupted"),
                    _ => None,
                };
                let cli_outcome = match session.phase.as_str() {
                    "error" | "failed" => Some("error"),
                    "completedInterrupted" | "interrupted" => Some("interrupted"),
                    "completedSuccess" | "completed" => Some("completed"),
                    _ => None,
                };
                let meta_status = match task_status {
                    Some("running") => Some("running"),
                    Some("error") => Some("error"),
                    Some("completed" | "interrupted") => Some("completed"),
                    _ => None,
                };
                // 保留 Node 写入的未知元数据（例如 cronAutomationId），只更新 GPUI 掌握的事实。
                let mut meta = existing
                    .as_ref()
                    .and_then(|(_, _, _, meta_json, _)| {
                        serde_json::from_str::<Value>(meta_json).ok()
                    })
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                meta["taskId"] = json!(session.id);
                meta["traceId"] = json!(format!("nibi-{}", session.id));
                meta["title"] = json!(session.title);
                meta["workspacePath"] = json!(workspace_path);
                meta["createdAt"] = json!(created_at);
                meta["updatedAt"] = json!(activity);
                meta["mode"] = json!("build");
                meta["provider"] = json!("nibi-agent");
                if let Some(status) = meta_status {
                    meta["status"] = json!(status);
                } else if let Some(map) = meta.as_object_mut() {
                    map.remove("status");
                }
                let meta_json = serde_json::to_string(&meta)
                    .map_err(|error| format!("序列化任务元数据失败：{error}"))?;
                transaction
                    .execute(
                        "INSERT INTO tasks (
                          workspace_key, workspace_path, workspace_identity, task_id, title,
                          task_status, provider, mode, model, migration_source, forked_from_task_id,
                          created_at, updated_at, unread_at, last_unread_at,
                          pinned, archived, deleted, title_overridden, searchable_text, meta_json,
                          host_id, root_path, project_id, handoff_pending,
                          cli_title, cli_title_source, cli_created_at, cli_updated_at, cli_last_outcome, cli_deleted
                        ) VALUES (
                          ?1, ?2, NULL, ?3, ?4,
                          ?5, 'nibi-agent', 'build', NULL, NULL, NULL,
                          ?6, ?7, NULL, 0,
                          ?8, ?9, 0, 0, '', ?10,
                          'local', ?2, ?11, 8,
                          ?4, 'default', ?6, ?7, ?12, 0
                        )
                        ON CONFLICT(workspace_key, task_id) DO UPDATE SET
                          workspace_path = excluded.workspace_path,
                          title = CASE WHEN tasks.title_overridden = 1 THEN tasks.title ELSE excluded.title END,
                          task_status = excluded.task_status,
                          provider = COALESCE(tasks.provider, excluded.provider),
                          updated_at = excluded.updated_at,
                          pinned = MAX(tasks.pinned, excluded.pinned),
                          archived = MAX(tasks.archived, excluded.archived),
                          meta_json = excluded.meta_json,
                          host_id = COALESCE(tasks.host_id, excluded.host_id),
                          root_path = COALESCE(tasks.root_path, excluded.root_path),
                          project_id = COALESCE(tasks.project_id, excluded.project_id),
                          handoff_pending = tasks.handoff_pending | excluded.handoff_pending,
                          cli_title = CASE WHEN tasks.cli_title_source = 'custom' THEN tasks.cli_title ELSE excluded.cli_title END,
                          cli_title_source = COALESCE(tasks.cli_title_source, excluded.cli_title_source),
                          cli_created_at = COALESCE(tasks.cli_created_at, excluded.cli_created_at),
                          cli_updated_at = MAX(COALESCE(tasks.cli_updated_at, 0), excluded.cli_updated_at),
                          cli_last_outcome = COALESCE(excluded.cli_last_outcome, tasks.cli_last_outcome),
                          cli_deleted = COALESCE(tasks.cli_deleted, 0)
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
                            project_id,
                            cli_outcome,
                        ],
                    )
                    .map_err(db_error)?;
                let mut group_fact = crate::task_groups::GroupTaskFact::new(
                    workspace_path.clone(),
                    session.id.clone(),
                    Some(created_at),
                    existing_archived || archived != 0,
                    false,
                );
                group_fact.cron_automation_id = existing_cron_automation_id;
                group_facts.push(group_fact);
            }
            if !group_facts.is_empty() {
                crate::task_groups::admit_tx(&transaction, &group_facts, None)?;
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
        let (archived, pinned, unread) = {
            let mut statement = store
                .conn
                .prepare(
                    "SELECT task_id, archived, pinned, unread_at FROM tasks WHERE workspace_key = ?1 AND deleted = 0 AND (archived = 1 OR pinned = 1 OR unread_at IS NOT NULL)",
                )
                .map_err(db_error)?;
            let rows = statement
                .query_map(params![self.workspace_path], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                })
                .map_err(db_error)?;
            let mut archived = BTreeSet::new();
            let mut pinned = BTreeSet::new();
            let mut unread = BTreeMap::new();
            for row in rows {
                let (task_id, is_archived, is_pinned, unread_at) = row.map_err(db_error)?;
                if is_archived != 0 {
                    archived.insert(task_id.clone());
                }
                if is_pinned != 0 {
                    pinned.insert(task_id.clone());
                }
                if let Some(unread_at) = unread_at {
                    unread.insert(task_id, unread_at);
                }
            }
            (archived, pinned, unread)
        };
        self.archived = archived;
        self.pinned = pinned;
        self.unread = unread;
        Ok(())
    }

    fn unavailable_error(&self) -> String {
        self.load_error
            .clone()
            .unwrap_or_else(|| "任务索引不可用".to_owned())
    }
}

const SEARCH_SNIPPET_PREFIX_RADIUS: usize = 20;
const SEARCH_SNIPPET_SUFFIX_RADIUS: usize = 72;
const SEARCH_SNIPPET_MAX_CHARS: usize = 140;
const SEARCH_SNIPPET_LIMIT: usize = 4;

fn normalize_search_snippet(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(SEARCH_SNIPPET_MAX_CHARS)
        .collect::<String>()
}

fn build_search_snippets(searchable_text: &str, search: &str) -> Vec<String> {
    if search.trim().is_empty() || searchable_text.trim().is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = searchable_text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|character| character.to_lowercase().next().unwrap_or(*character))
        .collect();
    let query: Vec<char> = search.to_lowercase().chars().collect();
    if query.is_empty() || query.len() > lower.len() {
        return Vec::new();
    }
    let mut snippets = Vec::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut search_start = 0usize;
    while snippets.len() < SEARCH_SNIPPET_LIMIT && search_start < lower.len() {
        let Some(match_index) = (search_start..=lower.len().saturating_sub(query.len()))
            .find(|&index| lower[index..index + query.len()] == query[..])
        else {
            break;
        };
        let start = match_index.saturating_sub(SEARCH_SNIPPET_PREFIX_RADIUS);
        let end = (match_index + query.len() + SEARCH_SNIPPET_SUFFIX_RADIUS).min(chars.len());
        let overlaps = ranges
            .iter()
            .any(|&(range_start, range_end)| range_end.min(end) > range_start.max(start));
        if !overlaps {
            let prefix = if start > 0 { "..." } else { "" };
            let suffix = if end < chars.len() { "..." } else { "" };
            let slice: String = chars[start..end].iter().collect();
            let snippet = normalize_search_snippet(&format!("{prefix}{slice}{suffix}"));
            if !snippet.is_empty() {
                snippets.push(snippet);
                ranges.push((start, end));
            }
        }
        search_start = match_index + query.len();
    }
    snippets
}

#[derive(Clone, Copy)]
enum Flag {
    Archived(bool),
    Pinned(bool),
}

pub(crate) fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        params![table],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(db_error)
}

#[cfg(test)]
fn load_from_parts(db_path: &Path, legacy_json: &Path, workspace: &Path) -> TaskIndex {
    load_from_parts_with_settings(db_path, legacy_json, workspace, None)
}

fn load_from_parts_with_settings(
    db_path: &Path,
    legacy_json: &Path,
    workspace: &Path,
    settings: Option<&Value>,
) -> TaskIndex {
    let workspace = std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let workspace_path = workspace.to_string_lossy().into_owned();
    match TaskStore::open(db_path, settings) {
        Ok(mut store) => {
            if let Err(error) = import_legacy_json(&mut store, legacy_json) {
                crate::logging::warn("task-index", &format!("导入旧任务索引失败：{error}"));
            }
            let mut index = TaskIndex {
                archived: BTreeSet::new(),
                pinned: BTreeSet::new(),
                unread: BTreeMap::new(),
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
                unread: BTreeMap::new(),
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
            has_background_work: false,
            last_activity_at: updated_at,
        }
    }

    #[test]
    fn creates_node_compatible_schema_project_migrations_and_ledgers() {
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
            "hosts",
            "projects",
            "project_roots",
            "remote_project_entries",
            "schema_migration",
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
            "host_id",
            "root_path",
            "project_id",
            "execution_directories",
            "sort_order",
            "cli_title",
            "handoff_pending",
            "cli_title_source",
            "cli_created_at",
            "cli_updated_at",
            "cli_last_outcome",
            "cli_deleted",
            "worktree_root",
            "unarchived_at",
        ] {
            assert!(
                column_exists(&conn, "tasks", column).expect("column_exists"),
                "missing tasks.{column}"
            );
        }
        // tasks_schema_migration 仍留给 Node 任务迁移账本，项目账本 0005–0009 使用 Node checksum。
        assert!(!table_exists(&conn, "tasks_schema_migration").expect("ledger"));
        let ledgers: Vec<(String, String)> = {
            let mut statement = conn
                .prepare("SELECT id, checksum FROM schema_migration ORDER BY id")
                .expect("prepare ledgers");
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .expect("query ledgers")
                .map(|row| row.expect("ledger row"))
                .collect()
        };
        assert_eq!(
            ledgers,
            vec![
                (
                    "0005_projects".to_owned(),
                    "ac00a61c7c45a5ceb3814b1487901372c5580eb6eb8d31bde5bcdfbd1ed0f0da".to_owned()
                ),
                (
                    "0006_default_workspace_tasks".to_owned(),
                    "eaeec5d9afcfa3b9d42e05149bbfee4d3b1a25d844b5abb179f2232c51fd0e1d".to_owned()
                ),
                (
                    "0007_initial_workspace_order".to_owned(),
                    "cac45e440b4b54f588d7611bd1512232e18dda3c87144949568e45251edbcf1b".to_owned()
                ),
                (
                    "0008_task_worktree_root".to_owned(),
                    "3aecdd4658f4672147d1e757b6a401bb986daf6590838a8072cb3409a4395d79".to_owned()
                ),
                (
                    "0009_task_unarchived_at".to_owned(),
                    "4fc5b6901492771057f4a97eec93ef64f412f554aacd550052ec921519711c28".to_owned()
                ),
            ]
        );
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
            .sync_sessions(&[session("s2", "B", 200)])
            .expect("sync b");
        assert!(!index_b.is_archived("s2"));
        assert!(!index_b.is_pinned("s2"));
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
        // 先按完整迁移建立项目/任务列与 0005–0009 账本，再写入 Node tasks 账本模拟已有库。
        let first = load_from_parts(&db_path, &root.join("legacy.json"), &workspace);
        drop(first);
        {
            let conn = Connection::open(&db_path).expect("open db");
            conn.execute_batch(
                "CREATE TABLE tasks_schema_migration (id text primary key, checksum text not null, time_applied integer not null);
                 INSERT INTO tasks_schema_migration VALUES ('0001_adopt_task_schema', 'node-checksum', 1);
                 UPDATE schema_migration SET app_version = 'node-app';",
            )
            .expect("simulate node ledger");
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
        let project_rows: i64 = conn
            .query_row(
                "SELECT count(*) FROM schema_migration WHERE app_version = 'node-app'",
                [],
                |row| row.get(0),
            )
            .expect("project ledger");
        assert_eq!(task_ledger, 1);
        assert_eq!(project_rows, 5);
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
    fn unarchive_sets_unarchived_at() {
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
    #[test]
    fn migrates_settings_projects_legacy_tasks_and_default_workspace_like_node() {
        let root = temp_root("project-migration");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace_a = root.join("a");
        let workspace_b = root.join("b");
        let conversation = root.join("conversation");
        let default_ws = root.join(".nibi").join("workspace").join("default");
        for dir in [&workspace_a, &workspace_b, &conversation, &default_ws] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        let a_abs = std::path::absolute(&workspace_a).expect("abs a");
        let b_abs = std::path::absolute(&workspace_b).expect("abs b");
        let conv_abs = std::path::absolute(&conversation).expect("abs conv");
        let default_abs = std::path::absolute(&default_ws).expect("abs default");
        let a_text = a_abs.to_string_lossy().into_owned();
        let b_text = b_abs.to_string_lossy().into_owned();
        let conv_text = conv_abs.to_string_lossy().into_owned();
        let default_text = default_abs.to_string_lossy().into_owned();

        // 旧库先有任务行与基础 tasks 表，项目迁移应补齐 CLI 展示列与归属。
        {
            let conn = Connection::open(&db_path).expect("open old db");
            conn.execute_batch(SCHEMA_SQL).expect("base schema");
            conn.execute_batch(
                "ALTER TABLE tasks ADD COLUMN title_overridden INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE tasks ADD COLUMN last_unread_at INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE tasks ADD COLUMN searchable_text TEXT NOT NULL DEFAULT '';",
            )
            .expect("old columns");
            conn.execute(
                "INSERT INTO tasks(workspace_key,workspace_path,task_id,title,created_at,updated_at,provider)
                 VALUES(?1, ?1, 'legacy-task', '旧任务', 10, 20, 'nibi-agent')",
                params![a_text],
            )
            .expect("old row");
        }
        let settings = json!({
            "lastWorkspaceSession": [
                {"kind": "local", "workspacePath": default_text, "workspacePurpose": "project"},
                {"kind": "local", "workspacePath": a_text, "workspacePurpose": "project"},
                {"kind": "local", "workspacePath": conv_text, "workspacePurpose": "conversation"},
                {"kind": "local", "workspacePath": b_text},
                {
                    "kind": "remote",
                    "workspacePath": "/repo",
                    "workspacePurpose": "project",
                    "target": {"kind": "ssh", "host": "Example.Test", "username": "dev", "port": 22},
                    "lastOpenedAt": 1,
                    "lastConnectionStatus": "connected"
                }
            ]
        });
        let index =
            load_task_index_at_with_settings(&db_path, &legacy, &workspace_a, Some(&settings));
        assert_eq!(index.load_error, None);
        let projects = index.projects().expect("projects");
        let names: Vec<&str> = projects
            .iter()
            .map(|project| project.name.as_str())
            .collect();
        assert_eq!(names, vec!["a", "b"]);
        let project_a = projects[0].clone();
        let project_b = projects[1].clone();
        assert_eq!(project_a.host_id, "local");
        assert_eq!(project_a.roots.len(), 1);
        assert_eq!(project_a.roots[0].root_path, a_text);
        assert!(!project_a.name_overridden);
        assert_eq!(project_b.roots[0].root_path, b_text);
        assert_eq!(project_a.position, 0);
        assert_eq!(project_b.position, 1);
        let record = index
            .task_record("legacy-task")
            .expect("task record")
            .expect("legacy task");
        assert_eq!(record.title, "旧任务");
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        let default_deleted: i64 = conn
            .query_row(
                "SELECT deleted FROM projects WHERE name = 'default'",
                [],
                |row| row.get(0),
            )
            .expect("default project row");
        assert_eq!(default_deleted, 1);
        let (host_id, root_path, project_id, cli_title, cli_created_at, cli_updated_at, handoff_pending): (
            String,
            String,
            String,
            String,
            i64,
            i64,
            i64,
        ) = conn
            .query_row(
                "SELECT host_id, root_path, project_id, cli_title, cli_created_at, cli_updated_at, handoff_pending
                 FROM tasks WHERE task_id = 'legacy-task'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .expect("legacy task row");
        assert_eq!(host_id, "local");
        assert_eq!(root_path, a_text);
        assert_eq!(project_id, project_a.project_id);
        assert_eq!(cli_title, "旧任务");
        assert_eq!(cli_created_at, 10);
        assert_eq!(cli_updated_at, 20);
        assert_ne!(handoff_pending & 8, 0);
        let remote_entries: i64 = conn
            .query_row(
                "SELECT count(*) FROM remote_project_entries WHERE host_id = 'remote:ssh:example.test:22:dev'",
                [],
                |row| row.get(0),
            )
            .expect("remote entry count");
        assert_eq!(remote_entries, 1);
        let ledger_ids: Vec<String> = {
            let mut statement = conn
                .prepare("SELECT id FROM schema_migration ORDER BY id")
                .expect("ledger stmt");
            statement
                .query_map([], |row| row.get(0))
                .expect("ledger rows")
                .map(|row| row.expect("id"))
                .collect()
        };
        assert_eq!(ledger_ids.len(), 5);
        drop(conn);

        // 再次打开幂等：项目、任务归属与账本不重复。
        let reopened =
            load_task_index_at_with_settings(&db_path, &legacy, &workspace_a, Some(&settings));
        let reopened_projects = reopened.projects().expect("reopen projects");
        assert_eq!(reopened_projects.len(), 2);
        assert_eq!(reopened_projects[0].project_id, project_a.project_id);
        assert_eq!(reopened_projects[1].project_id, project_b.project_id);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_crud_multi_root_order_restore_and_move_task() {
        let root = temp_root("project-crud");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let workspace_path = std::path::absolute(&workspace)
            .expect("abs")
            .to_string_lossy()
            .into_owned();
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        index
            .sync_sessions(&[session("s1", "任务", 100)])
            .expect("sync");

        let first = index
            .save_project(&crate::project_storage::SaveProjectInput {
                name: Some("Alpha".to_owned()),
                roots: Some(vec!["/repo/a".to_owned(), "/repo/b".to_owned()]),
                primary_root: Some("/repo/b".to_owned()),
                pinned: Some(true),
                ..Default::default()
            })
            .expect("save first");
        assert_eq!(first.name, "Alpha");
        assert!(first.name_overridden);
        assert!(first.pinned);
        assert_eq!(first.position, 0);
        assert_eq!(first.roots.len(), 2);
        assert!(
            first
                .roots
                .iter()
                .any(|root| root.root_path == "/repo/b" && root.is_primary)
        );
        assert!(
            !first
                .roots
                .iter()
                .any(|root| root.root_path == "/repo/a" && root.is_primary)
        );

        let second = index
            .save_project(&crate::project_storage::SaveProjectInput {
                roots: Some(vec!["/repo/c".to_owned()]),
                ..Default::default()
            })
            .expect("save second");
        assert_eq!(second.name, "c");
        assert_eq!(second.position, -1);
        let duplicate = index
            .save_project(&crate::project_storage::SaveProjectInput {
                name: Some("Alpha".to_owned()),
                roots: Some(vec!["/repo/d".to_owned()]),
                ..Default::default()
            })
            .expect("duplicate name");
        assert_eq!(duplicate.name, "Alpha (2)");

        let edited = index
            .save_project(&crate::project_storage::SaveProjectInput {
                id: Some(first.project_id.clone()),
                name: Some("Alpha Renamed".to_owned()),
                roots: Some(vec!["/repo/a".to_owned(), "/repo/b".to_owned()]),
                primary_root: Some("/repo/b".to_owned()),
                pinned: Some(true),
                ..Default::default()
            })
            .expect("edit");
        assert_eq!(edited.position, first.position);
        assert_eq!(edited.created_at, first.created_at);
        assert_eq!(edited.name, "Alpha Renamed");

        let listed = index.projects().expect("list");
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].project_id, duplicate.project_id);
        assert_eq!(listed[1].project_id, second.project_id);
        assert_eq!(listed[2].project_id, first.project_id);
        index
            .reorder_projects(&[
                first.project_id.clone(),
                second.project_id.clone(),
                duplicate.project_id.clone(),
            ])
            .expect("reorder");
        let listed = index.projects().expect("list after reorder");
        assert_eq!(listed[0].project_id, first.project_id);

        index.delete_project(&second.project_id).expect("delete");
        assert!(
            index
                .projects()
                .expect("list after delete")
                .iter()
                .all(|p| p.project_id != second.project_id)
        );
        assert!(
            index
                .save_project(&crate::project_storage::SaveProjectInput {
                    restore_project_id: Some(second.project_id.clone()),
                    roots: Some(vec!["/repo/other".to_owned()]),
                    ..Default::default()
                })
                .is_err()
        );
        let restored = index
            .save_project(&crate::project_storage::SaveProjectInput {
                restore_project_id: Some(second.project_id.clone()),
                roots: Some(vec!["/repo/c".to_owned()]),
                ..Default::default()
            })
            .expect("restore");
        assert!(!restored.deleted);
        assert_eq!(restored.position, 1);

        let task_ref = crate::project_storage::TaskRef {
            workspace_path: workspace_path.clone(),
            workspace_identity: None,
            task_id: "s1".to_owned(),
        };
        assert!(
            index
                .move_task_to_project(&task_ref, &second.project_id, false)
                .is_err()
        );
        index
            .move_task_to_project(&task_ref, &second.project_id, true)
            .expect("move task add root");
        let second_after = index
            .projects()
            .expect("list after move")
            .into_iter()
            .find(|project| project.project_id == second.project_id)
            .expect("second");
        assert_eq!(second_after.roots.len(), 2);
        assert!(
            second_after
                .roots
                .iter()
                .any(|root| root.root_path == workspace_path)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unread_cas_watermark_search_groups_and_auto_archive() {
        let root = temp_root("state");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let workspace_path = std::path::absolute(&workspace)
            .expect("abs")
            .to_string_lossy()
            .into_owned();
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        index
            .sync_sessions(&[
                session("s1", "Alpha 任务", 1000),
                session("s2", "Beta 任务", 2000),
                session("s3", "Gamma 任务", 3000),
            ])
            .expect("sync");
        index
            .set_searchable_text("s2", "这里讨论 Rust 异步任务与分组")
            .expect("searchable");

        let hits = index.search_tasks("rust", false).expect("search rust");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].task_id, "s2");
        assert!(hits[0].snippets[0].contains("Rust"));
        let title_hits = index.search_tasks("alpha", false).expect("search title");
        assert_eq!(title_hits.len(), 1);
        assert_eq!(title_hits[0].task_id, "s1");

        let marker1 = index
            .set_unread("s1", true)
            .expect("unread")
            .expect("marker");
        let marker2 = index
            .set_unread("s1", true)
            .expect("unread again")
            .expect("marker2");
        assert!(marker2 > marker1);
        assert_eq!(index.unread_at("s1"), Some(marker2));
        assert!(
            !index
                .clear_unread_if_matches("s1", marker1)
                .expect("wrong cas")
        );
        assert_eq!(index.unread_at("s1"), Some(marker2));
        assert!(index.clear_unread_if_matches("s1", marker2).expect("cas"));
        assert_eq!(index.unread_at("s1"), None);
        let watermark: i64 = {
            let store = index.store.as_ref().expect("store");
            store
                .conn
                .query_row(
                    "SELECT last_unread_at FROM tasks WHERE task_id = 's1'",
                    [],
                    |row| row.get(0),
                )
                .expect("watermark")
        };
        assert!(watermark >= marker2);
        let marker3 = index
            .set_unread("s1", true)
            .expect("unread third")
            .expect("marker3");
        assert!(marker3 > marker2);
        assert_eq!(index.unread_count(), 1);

        index.set_pinned("s2", true).expect("pin s2");
        let archived = index
            .archive_inactive(2500, &[(workspace_path.clone(), "s3".to_owned())])
            .expect("auto archive");
        assert!(!archived.contains(&"s2".to_owned()));
        assert!(!archived.contains(&"s3".to_owned()));

        assert!(index.is_archived("s1"));
        assert_eq!(index.unread_count(), 0);
        index.set_archived("s1", false).expect("unarchive s1");
        assert_eq!(index.unread_count(), 1);
        let now = now_millis();
        let active = vec![(workspace_path.clone(), "s3".to_owned())];
        let archived_after_unarchive = index
            .archive_inactive(now.saturating_sub(1000), &active)
            .expect("auto archive after unarchive");
        assert!(!archived_after_unarchive.contains(&"s1".to_owned()));
        let store = index.store.as_mut().expect("store");
        store
            .conn
            .execute(
                "UPDATE tasks SET unarchived_at = 100 WHERE task_id = 's1' AND archived = 0",
                [],
            )
            .expect("set old unarchived_at");
        let archived_old = index
            .archive_inactive(now, &active)
            .expect("auto archive old");
        assert!(archived_old.contains(&"s1".to_owned()));

        let group = index
            .save_group(None, Some("工作"), Some("blue"))
            .expect("save group");
        let structure = index.group_structure().expect("structure");
        assert_eq!(structure.groups.len(), 1);
        let task_fact = crate::task_groups::GroupTaskRef {
            host_id: "local".to_owned(),
            workspace_path: workspace_path.clone(),
            workspace_identity: None,
            task_id: "s3".to_owned(),
        };
        index
            .move_group_node(&crate::task_groups::MoveGroupNode {
                node: crate::task_groups::GroupNode::Task { task: task_fact },
                source_group_id: None,
                group_id: Some(group.id.clone()),
                anchor: None,
            })
            .expect("move task into group");
        let structure = index.group_structure().expect("structure2");
        assert_eq!(structure.members.len(), 1);
        index.ungroup_tasks(&group.id).expect("ungroup");
        let structure = index.group_structure().expect("structure3");
        assert!(structure.groups.is_empty());
        assert!(structure.members.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sync_preserves_node_meta_and_cron_identity_for_projects_and_groups() {
        let root = temp_root("cron-meta");
        let db_path = root.join("tasks-index.sqlite");
        let legacy = root.join("legacy.json");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("mkdir workspace");
        let workspace_path = std::path::absolute(&workspace)
            .expect("abs")
            .to_string_lossy()
            .into_owned();
        let mut index = load_from_parts(&db_path, &legacy, &workspace);
        {
            let store = index.store.as_mut().expect("store");
            store
                .conn
                .execute(
                    "INSERT INTO tasks (
                       workspace_key, workspace_path, workspace_identity, task_id, title,
                       task_status, provider, mode, created_at, updated_at, pinned, archived,
                       deleted, meta_json, host_id, root_path, handoff_pending, cli_title,
                       cli_title_source, cli_created_at, cli_updated_at, cli_last_outcome,
                       cli_deleted, cron_automation_id
                     ) VALUES (
                       ?1, ?2, NULL, 'cron-1', '定时任务',
                       'completed', 'nibi-agent', 'build', 10, 20, 0, 0,
                       0, ?3, 'local', ?2, 0, '定时任务',
                       'default', 10, 20, 'completed',
                       0, 'automation-1'
                     )",
                    params![
                        workspace_path,
                        workspace_path,
                        r#"{"cronAutomationId":"automation-1","customField":"keep"}"#
                    ],
                )
                .expect("seed node task");
        }
        let mut running = session("cron-1", "定时任务更新", 30);
        running.phase = "completedSuccess".to_owned();
        index.sync_sessions(&[running]).expect("sync");
        drop(index);

        let conn = Connection::open(&db_path).expect("open db");
        let (meta_json, cron_column, task_status, cli_outcome, cli_title): (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
        ) = conn
            .query_row(
                "SELECT meta_json, cron_automation_id, task_status, cli_last_outcome, cli_title FROM tasks WHERE task_id = 'cron-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .expect("row");
        let meta: Value = serde_json::from_str(&meta_json).expect("meta");
        assert_eq!(meta["customField"], "keep");
        assert_eq!(meta["cronAutomationId"], "automation-1");
        assert_eq!(cron_column.as_deref(), Some("automation-1"));
        assert_eq!(task_status.as_deref(), Some("completed"));
        assert_eq!(cli_outcome.as_deref(), Some("completed"));
        assert_eq!(cli_title, "定时任务更新");

        let structure = crate::task_groups::read(&conn).expect("groups");
        assert_eq!(structure.groups.len(), 1);
        assert_eq!(
            structure.groups[0].id,
            crate::task_groups::CRON_DEFAULT_GROUP_ID
        );
        assert_eq!(structure.members.len(), 1);
        assert_eq!(structure.members[0].task_id, "cron-1");
        let _ = std::fs::remove_dir_all(root);
    }
}
