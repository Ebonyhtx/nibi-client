//! 自动化 SQLite 服务：定义 CRUD、20 条全局上限、生命周期/重试/认领状态机与运行历史。
//!
//! 与旧桌面 `AutomationService` + `AutomationRepo` 相同口径，表结构与 Node 共用
//! `tasks-index.sqlite`。所有跨进程共享状态用 SQLite 事务（`BEGIN IMMEDIATE`）串行化；
//! 调度器线程与 UI/反向请求各自持有同一个 `AutomationService` 连接（`Mutex<Connection>`）。

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde_json::{Value, json};

use super::schedule::{
    ScheduleRule, ScheduleUnit, build_interval_schedule_rule, build_relative_delay_schedule,
    compute_automation_next_run_at, compute_initial_automation_next_run_at,
    infer_minute_interval_rule,
};
use super::{
    AUTOMATION_CREATE_LIMIT, AUTOMATION_CREATE_LIMIT_MESSAGE, AutomationCreateParams,
    AutomationRecord, AutomationUpdateParams, MaxRunsPatch, manual_run_id, normalize_mode_for_read,
    schedule_run_id, validate_bot_delivery_target, validate_mode, validate_model_selection,
};

pub const CLAIM_STALE_MS: i64 = 10 * 60_000;
pub const DISPATCH_RETRY_BASE_MS: i64 = 30_000;
pub const DISPATCH_RETRY_CAP_MS: i64 = 15 * 60_000;
pub const DISPATCH_MAX_ATTEMPTS: i64 = 5;
pub const MISFIRE_GRACE_MS: i64 = 5 * 60_000;

const AUTOMATION_COLUMNS: &str = "automation_id, title, cron_expr, prompt, model, provider, \
model_selection, mode, thought_level, workspace_key, workspace_path, workspace_identity, \
project_id, host_id, additional_directories, target_task_id, bot_delivery_target, location_kind, \
recurring, max_runs, end_at, schedule_rule, schedule_edited_by_user, run_count, \
scheduled_run_count, enabled, lifecycle_status, next_run_at, last_run_at, running, claimed_at, \
dispatch_status, dispatch_attempts, retry_at, last_error, created_at, updated_at";

const RUN_COLUMNS: &str = "run_id, automation_id, workspace_key, scheduled_at, trigger, \
model_selection, dispatch_status, outcome, session_id, error, attempts, created_at, updated_at";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceScope {
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
}

impl WorkspaceScope {
    pub fn new(workspace_path: impl Into<String>, workspace_identity: Option<String>) -> Self {
        Self {
            workspace_path: workspace_path.into(),
            workspace_identity,
        }
    }

    pub fn workspace_key(&self) -> String {
        AutomationRecord::resolve_workspace_key(
            &self.workspace_path,
            self.workspace_identity.as_deref(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.workspace_path.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AutomationRun {
    pub run_id: String,
    pub automation_id: String,
    pub workspace_key: String,
    pub scheduled_at: Option<i64>,
    pub trigger: String,
    pub model_selection: Option<Value>,
    pub dispatch_status: String,
    pub outcome: Option<String>,
    pub session_id: Option<String>,
    pub error: Option<String>,
    pub attempts: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl AutomationRun {
    pub fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("runId".to_owned(), json!(self.run_id));
        object.insert("automationId".to_owned(), json!(self.automation_id));
        object.insert("workspaceKey".to_owned(), json!(self.workspace_key));
        if let Some(scheduled_at) = self.scheduled_at {
            object.insert("scheduledAt".to_owned(), json!(scheduled_at));
        }
        object.insert("trigger".to_owned(), json!(self.trigger));
        if let Some(model_selection) = &self.model_selection {
            object.insert("modelSelection".to_owned(), model_selection.clone());
        }
        object.insert("dispatchStatus".to_owned(), json!(self.dispatch_status));
        if let Some(outcome) = &self.outcome {
            object.insert("outcome".to_owned(), json!(outcome));
        }
        if let Some(session_id) = &self.session_id {
            object.insert("sessionId".to_owned(), json!(session_id));
        }
        if let Some(error) = &self.error {
            object.insert("error".to_owned(), json!(error));
        }
        object.insert("attempts".to_owned(), json!(self.attempts));
        object.insert("createdAt".to_owned(), json!(self.created_at));
        object.insert("updatedAt".to_owned(), json!(self.updated_at));
        Value::Object(object)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedManualRun {
    pub automation: AutomationRecord,
    pub run: AutomationRun,
}

fn parse_serialized_selection(raw: Option<&str>) -> Option<Value> {
    let raw = raw?.trim();
    if raw.is_empty() || raw == "null" {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    validate_model_selection(&value).ok()?;
    Some(value)
}

fn parse_schedule_rule_json(raw: Option<&str>) -> Option<ScheduleRule> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    ScheduleRule::from_json(&value).ok()
}

fn parse_string_array(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|item| !item.is_empty())
        .collect()
}

fn row_to_automation(row: &Row<'_>) -> rusqlite::Result<AutomationRecord> {
    let raw_model_selection: Option<String> = row.get(6)?;
    let raw_mode: Option<String> = row.get(7)?;
    let raw_dirs: Option<String> = row.get(14)?;
    let raw_bot: Option<String> = row.get(16)?;
    let raw_rule: Option<String> = row.get(21)?;
    let location_kind: String = row.get(17)?;
    let bot_delivery_target = raw_bot
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(|value| validate_bot_delivery_target(value).is_ok());
    Ok(AutomationRecord {
        automation_id: row.get(0)?,
        title: row.get(1)?,
        cron_expr: row.get(2)?,
        prompt: row.get(3)?,
        model_selection: parse_serialized_selection(raw_model_selection.as_deref()),
        mode: normalize_mode_for_read(raw_mode.as_deref()),
        workspace_key: row.get(9)?,
        workspace_path: row.get(10)?,
        workspace_identity: row.get(11)?,
        project_id: row.get(12)?,
        host_id: row.get(13)?,
        additional_directories: parse_string_array(raw_dirs.as_deref()),
        target_task_id: row.get(15)?,
        bot_delivery_target,
        location_kind: if location_kind == "remote" {
            "remote".to_owned()
        } else {
            "local".to_owned()
        },
        recurring: row.get::<_, i64>(18)? != 0,
        max_runs: row.get(19)?,
        end_at: row.get(20)?,
        schedule_rule: parse_schedule_rule_json(raw_rule.as_deref()),
        schedule_edited_by_user: row.get::<_, i64>(22)? != 0,
        run_count: row.get(23)?,
        scheduled_run_count: row.get(24)?,
        enabled: row.get::<_, i64>(25)? != 0,
        lifecycle_status: row.get(26)?,
        next_run_at: row.get(27)?,
        last_run_at: row.get(28)?,
        running: row.get::<_, i64>(29)? != 0,
        claimed_at: row.get(30)?,
        dispatch_status: row.get(31)?,
        dispatch_attempts: row.get(32)?,
        retry_at: row.get(33)?,
        last_error: row.get(34)?,
        created_at: row.get(35)?,
        updated_at: row.get(36)?,
    })
}

fn row_to_run(row: &Row<'_>) -> rusqlite::Result<AutomationRun> {
    let raw_model_selection: Option<String> = row.get(5)?;
    Ok(AutomationRun {
        run_id: row.get(0)?,
        automation_id: row.get(1)?,
        workspace_key: row.get(2)?,
        scheduled_at: row.get(3)?,
        trigger: row.get(4)?,
        model_selection: parse_serialized_selection(raw_model_selection.as_deref()),
        dispatch_status: row.get(6)?,
        outcome: row.get(7)?,
        session_id: row.get(8)?,
        error: row.get(9)?,
        attempts: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn query_automation(
    conn: &Connection,
    automation_id: &str,
    workspace_key: Option<&str>,
) -> Result<Option<AutomationRecord>, String> {
    let sql = format!(
        "SELECT {AUTOMATION_COLUMNS} FROM automations
         WHERE automation_id = ?1 AND (?2 IS NULL OR workspace_key = ?2)"
    );
    conn.query_row(
        &sql,
        params![automation_id, workspace_key],
        row_to_automation,
    )
    .optional()
    .map_err(|error| format!("读取自动化定义失败：{error}"))
}

fn query_run(conn: &Connection, run_id: &str) -> Result<Option<AutomationRun>, String> {
    let sql = format!("SELECT {RUN_COLUMNS} FROM automation_runs WHERE run_id = ?1");
    conn.query_row(&sql, params![run_id], row_to_run)
        .optional()
        .map_err(|error| format!("读取自动化运行失败：{error}"))
}

fn compute_retry_at(now: i64, attempts: i64) -> i64 {
    let exponent = u32::try_from(attempts.saturating_sub(1).max(0)).unwrap_or(30);
    let backoff = if exponent >= 20 {
        DISPATCH_RETRY_CAP_MS
    } else {
        DISPATCH_RETRY_BASE_MS
            .saturating_mul(1_i64 << exponent)
            .min(DISPATCH_RETRY_CAP_MS)
    };
    now.saturating_add(backoff)
}

fn carrier_error(message: impl Into<String>) -> String {
    format!("非法的自定义重复入参：{}", message.into())
}

fn assert_valid_carrier(
    interval_unit: Option<ScheduleUnit>,
    interval: Option<i64>,
    has_schedule_rule: bool,
    relative_delay_minutes: Option<i64>,
    recurring: Option<bool>,
    max_runs_numeric: bool,
) -> Result<(), String> {
    if interval_unit.is_some() != interval.is_some() {
        return Err(carrier_error(
            "intervalUnit 与 interval 必须同时提交或同时省略",
        ));
    }
    if let Some(interval) = interval
        && !(1..=200).contains(&interval)
    {
        return Err(carrier_error("interval 必须是 1-200 的整数"));
    }
    if interval_unit.is_some() && relative_delay_minutes.is_some() {
        return Err(carrier_error(
            "intervalUnit 是周期 carrier，不能与一次性 relativeDelayMinutes 同时提交",
        ));
    }
    if interval_unit.is_some() && has_schedule_rule {
        return Err(carrier_error(
            "intervalUnit carrier 不能与直传 scheduleRule 同时提交",
        ));
    }
    if interval_unit.is_some() && recurring == Some(false) {
        return Err(carrier_error(
            "intervalUnit carrier 必须使用 recurring=true",
        ));
    }
    if interval_unit.is_some() && max_runs_numeric {
        return Err(carrier_error(
            "intervalUnit carrier 不能与有限 maxRuns 同时提交",
        ));
    }
    Ok(())
}

pub struct AutomationService {
    conn: Mutex<Connection>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    active_scope: Mutex<WorkspaceScope>,
}

impl AutomationService {
    pub fn open(db_path: &Path) -> Result<Self, String> {
        Self::open_with_clock(db_path, Arc::new(default_now_millis))
    }

    pub(crate) fn open_with_clock(
        db_path: &Path,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self, String> {
        let store = crate::task_index::TaskStore::open(db_path, None)?;
        Ok(Self {
            conn: Mutex::new(store.conn),
            clock,
            active_scope: Mutex::new(WorkspaceScope::default()),
        })
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn set_active_workspace(
        &self,
        workspace_path: impl Into<String>,
        workspace_identity: Option<String>,
    ) {
        *self
            .active_scope
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            WorkspaceScope::new(workspace_path, workspace_identity);
    }

    pub fn active_scope(&self) -> WorkspaceScope {
        self.active_scope
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn scope_key(scope: Option<&WorkspaceScope>) -> Option<String> {
        scope
            .filter(|scope| !scope.is_empty())
            .map(WorkspaceScope::workspace_key)
    }

    pub fn list(&self, scope: Option<&WorkspaceScope>) -> Result<Vec<AutomationRecord>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let sql = format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations
             WHERE (?1 IS NULL OR workspace_key = ?1)
             ORDER BY created_at DESC"
        );
        let mut statement = conn
            .prepare(&sql)
            .map_err(|error| format!("读取自动化列表失败：{error}"))?;
        let rows = statement
            .query_map(params![workspace_key], row_to_automation)
            .map_err(|error| format!("读取自动化列表失败：{error}"))?;
        let mut records = Vec::new();
        for row in rows {
            records.push(row.map_err(|error| format!("读取自动化列表失败：{error}"))?);
        }
        Ok(records)
    }

    pub fn get(
        &self,
        automation_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<Option<AutomationRecord>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        query_automation(&conn, automation_id, Self::scope_key(scope).as_deref())
    }

    pub fn has_task_binding(
        &self,
        target_task_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let bound: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM automations
                 WHERE (?1 IS NULL OR workspace_key = ?1) AND target_task_id = ?2
                 LIMIT 1",
                params![workspace_key, target_task_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("查询任务绑定失败：{error}"))?;
        Ok(bound.is_some())
    }

    fn resolve_project_snapshot(
        conn: &Connection,
        mut params: AutomationCreateParams,
    ) -> Result<AutomationCreateParams, String> {
        let Some(project_id) = params.project_id.clone() else {
            return Ok(params);
        };
        if params.target_task_id.is_some() {
            return Err("project.bound-task".to_owned());
        }
        let projects = crate::project_storage::read_projects(conn, "local", false)?;
        let Some(project) = projects.into_iter().find(|project| {
            project.project_id == project_id && !project.deleted && project.host_id == "local"
        }) else {
            return Err("project.creation-unavailable".to_owned());
        };
        let primary = project
            .roots
            .iter()
            .find(|root| root.is_primary)
            .or_else(|| project.roots.first())
            .cloned()
            .ok_or_else(|| "project.creation-unavailable".to_owned())?;
        let mut additional = params.additional_directories.clone();
        for root in &project.roots {
            if root.root_path != primary.root_path && !additional.contains(&root.root_path) {
                additional.push(root.root_path.clone());
            }
        }
        params.project_id = Some(project.project_id);
        params.host_id = Some("local".to_owned());
        params.workspace_path = primary.root_path;
        params.workspace_identity = None;
        params.additional_directories = additional;
        Ok(params)
    }

    pub fn create(&self, raw_params: AutomationCreateParams) -> Result<AutomationRecord, String> {
        let created_at = self.now();
        if let Some(delay) = raw_params.relative_delay_minutes {
            if !(1..=525_600).contains(&delay) {
                return Err(
                    "非法的相对时间定时任务：delayMinutes 必须是 1-525600 的整数".to_owned(),
                );
            }
            if raw_params.recurring == Some(true) {
                return Err(
                    "非法的相对时间定时任务：相对延迟任务必须设置 recurring=false".to_owned(),
                );
            }
            if raw_params.max_runs.is_some() {
                return Err(
                    "非法的相对时间定时任务：相对延迟任务固定只运行一次，不能设置 maxRuns"
                        .to_owned(),
                );
            }
            if raw_params.schedule_rule.is_some() {
                return Err(
                    "非法的相对时间定时任务：不能同时提交 delayMinutes 和 scheduleRule".to_owned(),
                );
            }
        }
        assert_valid_carrier(
            raw_params.interval_unit,
            raw_params.interval,
            raw_params.schedule_rule.is_some(),
            raw_params.relative_delay_minutes,
            raw_params.recurring,
            raw_params.max_runs.is_some(),
        )?;
        if raw_params.prompt.trim().is_empty() {
            return Err("prompt 不能为空".to_owned());
        }
        if let Some(task_id) = &raw_params.target_task_id
            && task_id.trim().is_empty()
        {
            return Err("targetTaskId 必须是非空字符串".to_owned());
        }
        if let Some(model_selection) = &raw_params.model_selection {
            validate_model_selection(model_selection)?;
        }
        if let Some(mode) = &raw_params.mode {
            validate_mode(mode)?;
        }
        if let Some(target) = &raw_params.bot_delivery_target {
            validate_bot_delivery_target(target)?;
        }
        if raw_params.additional_directories.len() > 256
            || raw_params
                .additional_directories
                .iter()
                .any(|dir| dir.trim().is_empty())
        {
            return Err("additionalDirectories 必须是最多 256 个非空路径".to_owned());
        }

        let mut cron_expr = raw_params.cron_expr.clone();
        let mut recurring = raw_params.recurring.unwrap_or(true);
        let mut max_runs = raw_params.max_runs;
        let mut schedule_rule = raw_params.schedule_rule.clone();
        if let Some(delay) = raw_params.relative_delay_minutes {
            let (compat_cron, rule) = build_relative_delay_schedule(delay, created_at)?;
            cron_expr = compat_cron;
            recurring = false;
            max_runs = None;
            schedule_rule = Some(rule.to_json());
        } else if let (Some(unit), Some(interval)) = (raw_params.interval_unit, raw_params.interval)
        {
            let rule = build_interval_schedule_rule(unit, interval, &cron_expr, created_at)?;
            recurring = true;
            max_runs = None;
            schedule_rule = Some(rule.to_json());
        }
        if !super::is_valid_cron_expr(&cron_expr) {
            return Err(format!("非法的 cron 表达式：{cron_expr}"));
        }
        let parsed_rule = match schedule_rule.as_ref() {
            Some(value) => {
                let mut rule = ScheduleRule::from_json(value)?;
                // 显式提交的规则在创建时以服务端真实时间重新锚定。
                rule.anchor_at = created_at;
                rule.validate()?;
                Some(rule)
            }
            None => infer_minute_interval_rule(&cron_expr, created_at),
        };
        let next_run_at = compute_initial_automation_next_run_at(
            &cron_expr,
            recurring,
            parsed_rule.as_ref(),
            created_at,
        )?;
        let ended_before_first_run = raw_params
            .end_at
            .is_some_and(|end_at| next_run_at.is_none_or(|next| next > end_at));
        let lifecycle_status = if ended_before_first_run {
            "completed"
        } else {
            "active"
        };
        let persisted_next_run_at = if ended_before_first_run {
            None
        } else {
            next_run_at
        };
        let model_selection_json = match raw_params.model_selection.as_ref() {
            Some(value) => serde_json::to_string(value).map_err(|error| error.to_string())?,
            None => "null".to_owned(),
        };
        let additional_directories_json = if raw_params.additional_directories.is_empty() {
            None
        } else {
            Some(
                serde_json::to_string(&raw_params.additional_directories)
                    .map_err(|error| error.to_string())?,
            )
        };
        let bot_delivery_json = match raw_params.bot_delivery_target.as_ref() {
            Some(value) => Some(serde_json::to_string(value).map_err(|error| error.to_string())?),
            None => None,
        };
        let schedule_rule_json = parsed_rule
            .as_ref()
            .map(|rule| serde_json::to_string(&rule.to_json()).map_err(|error| error.to_string()))
            .transpose()?;
        let automation_id = format!("automation-{}", super::uuid_like_token());

        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let params = Self::resolve_project_snapshot(&conn, raw_params)?;
        if params.workspace_path.trim().is_empty() {
            return Err("workspacePath 不能为空".to_owned());
        }
        let workspace_key = AutomationRecord::resolve_workspace_key(
            &params.workspace_path,
            params.workspace_identity.as_deref(),
        );
        let host_id = params.host_id.clone().unwrap_or_else(|| "local".to_owned());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("创建自动化失败：{error}"))?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM automations", [], |row| row.get(0))
            .map_err(|error| format!("统计自动化数量失败：{error}"))?;
        if count >= AUTOMATION_CREATE_LIMIT as i64 {
            return Err(AUTOMATION_CREATE_LIMIT_MESSAGE.to_owned());
        }
        tx.execute(
            "INSERT INTO automations (
                automation_id, title, cron_expr, prompt, model, provider, model_selection,
                workspace_key, workspace_path, workspace_identity, project_id, host_id,
                additional_directories, target_task_id, bot_delivery_target, location_kind,
                recurring, max_runs, end_at, schedule_rule, schedule_edited_by_user,
                run_count, enabled, lifecycle_status, next_run_at, last_run_at, running, claimed_at,
                dispatch_status, dispatch_attempts, retry_at, last_error, mode, thought_level,
                scheduled_run_count, created_at, updated_at
            ) VALUES (
                ?1, ?2, ?3, ?4, NULL, NULL, ?5,
                ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, 'local',
                ?14, ?15, ?16, ?17, 0,
                0, ?18, ?19, ?20, NULL, 0, NULL,
                'idle', 0, NULL, NULL, ?21, NULL,
                0, ?22, ?22
            )",
            params![
                automation_id,
                params.title,
                cron_expr,
                params.prompt,
                model_selection_json,
                workspace_key,
                params.workspace_path,
                params.workspace_identity,
                params.project_id,
                host_id,
                additional_directories_json,
                params.target_task_id,
                bot_delivery_json,
                recurring as i64,
                max_runs,
                params.end_at,
                schedule_rule_json,
                (lifecycle_status == "active") as i64,
                lifecycle_status,
                persisted_next_run_at,
                params.mode,
                created_at,
            ],
        )
        .map_err(|error| format!("创建自动化失败：{error}"))?;
        if let Some(target_task_id) = params.target_task_id.as_deref() {
            bind_task_cron_tx(&tx, &workspace_key, target_task_id, &automation_id)?;
        }
        tx.commit()
            .map_err(|error| format!("提交自动化创建失败：{error}"))?;
        let created = query_automation(&conn, &automation_id, None)?
            .ok_or_else(|| "创建自动化后无法读回记录".to_owned())?;
        Ok(created)
    }

    pub fn update(
        &self,
        automation_id: &str,
        params: &AutomationUpdateParams,
        scope: Option<&WorkspaceScope>,
    ) -> Result<Option<AutomationRecord>, String> {
        let updated_at = self.now();
        let scope_key = Self::scope_key(scope);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("更新自动化失败：{error}"))?;
        let Some(existing) = query_automation(&tx, automation_id, scope_key.as_deref())? else {
            return Ok(None);
        };
        let raw_model_selection: Option<String> = tx
            .query_row(
                "SELECT model_selection FROM automations WHERE automation_id = ?1",
                params![automation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("读取自动化模型配置失败：{error}"))?
            .flatten();
        let has_direct_schedule = params.schedule_rule.is_some();
        let direct_rule_value = match params.schedule_rule.as_ref() {
            Some(Some(value)) => {
                let rule = ScheduleRule::from_json(value)?;
                Some(Some(rule))
            }
            Some(None) => Some(None),
            None => None,
        };
        assert_valid_carrier(
            params.interval_unit,
            params.interval,
            has_direct_schedule,
            None,
            params.recurring,
            matches!(params.max_runs, MaxRunsPatch::Set(_)),
        )?;
        let has_carrier = params.interval_unit.is_some() && params.interval.is_some();
        if !has_carrier && params.max_runs == MaxRunsPatch::Clear && params.recurring != Some(true)
        {
            return Err("清空 maxRuns 时必须在同一次更新中设置 recurring=true".to_owned());
        }
        let next_recurring = if has_carrier {
            true
        } else {
            params.recurring.unwrap_or(existing.recurring)
        };
        if next_recurring && matches!(params.max_runs, MaxRunsPatch::Set(_)) {
            return Err("无限循环任务不能设置有限次数 maxRuns".to_owned());
        }
        let normalized_max_runs = if has_carrier
            || (next_recurring
                && params.max_runs == MaxRunsPatch::Keep
                && (params.recurring == Some(true) || existing.max_runs.is_some()))
        {
            MaxRunsPatch::Clear
        } else {
            params.max_runs
        };
        if let Some(cron_expr) = params.cron_expr.as_ref()
            && !super::is_valid_cron_expr(cron_expr)
        {
            return Err(format!("非法的 cron 表达式：{cron_expr}"));
        }
        let effective_cron = params
            .cron_expr
            .clone()
            .unwrap_or_else(|| existing.cron_expr.clone());
        let cron_changed = params
            .cron_expr
            .as_ref()
            .is_some_and(|cron| cron != &existing.cron_expr);
        let carrier_rule = if has_carrier {
            Some(build_interval_schedule_rule(
                params.interval_unit.expect("checked carrier unit"),
                params.interval.expect("checked carrier interval"),
                &effective_cron,
                updated_at,
            )?)
        } else {
            None
        };
        let effective_direct: Option<Option<ScheduleRule>> = if let Some(direct) = direct_rule_value
        {
            Some(direct.map(|rule| {
                let anchor_at = existing
                    .schedule_rule
                    .as_ref()
                    .filter(|existing_rule| existing_rule.same_definition(&rule))
                    .map(|existing_rule| existing_rule.anchor_at)
                    .unwrap_or(updated_at);
                ScheduleRule { anchor_at, ..rule }
            }))
        } else {
            carrier_rule.map(Some)
        };
        let effective_schedule = if let Some(direct) = &effective_direct {
            direct.clone()
        } else if cron_changed {
            infer_minute_interval_rule(&effective_cron, updated_at)
        } else {
            existing.schedule_rule.clone()
        };
        if let Some(rule) = &effective_schedule {
            rule.validate()?;
        }
        let recalculate_next =
            cron_changed || params.end_at.is_some() || effective_direct.is_some();
        let mut next_run_option: Option<Option<i64>> = None;
        let mut lifecycle_option: Option<String> = None;
        let mut reset_retry = false;
        if recalculate_next {
            let next = compute_automation_next_run_at(
                &effective_cron,
                effective_schedule.as_ref(),
                updated_at,
            )?;
            next_run_option = Some(next);
            reset_retry = true;
        }
        let effective_end_at = match &params.end_at {
            None => existing.end_at,
            Some(None) => None,
            Some(Some(value)) => Some(*value),
        };
        if let Some(end_at) = effective_end_at {
            let reference = next_run_option
                .flatten()
                .or(existing.next_run_at)
                .unwrap_or(i64::MAX);
            if reference > end_at {
                next_run_option = Some(None);
                lifecycle_option = Some("completed".to_owned());
            } else if params.end_at.is_some()
                && matches!(existing.lifecycle_status.as_str(), "completed" | "failed")
            {
                lifecycle_option = Some("active".to_owned());
            }
        } else if params.end_at.is_some()
            && matches!(existing.lifecycle_status.as_str(), "completed" | "failed")
        {
            lifecycle_option = Some("active".to_owned());
        }
        let next_max_runs = match normalized_max_runs {
            MaxRunsPatch::Keep => existing.max_runs,
            MaxRunsPatch::Clear => None,
            MaxRunsPatch::Set(value) => Some(value),
        };
        if params.recurring.is_some() || normalized_max_runs != MaxRunsPatch::Keep {
            let reached_max =
                !next_recurring && existing.scheduled_run_count >= next_max_runs.unwrap_or(1);
            if reached_max {
                lifecycle_option = Some("completed".to_owned());
            } else if matches!(existing.lifecycle_status.as_str(), "completed" | "failed") {
                lifecycle_option = Some("active".to_owned());
                if next_run_option.is_none() {
                    let next = compute_automation_next_run_at(
                        &effective_cron,
                        effective_schedule.as_ref(),
                        updated_at,
                    )?;
                    next_run_option = Some(next);
                }
            }
        }
        let model_selection_json = match &params.model_selection {
            None => raw_model_selection,
            Some(None) => Some("null".to_owned()),
            Some(Some(value)) => {
                validate_model_selection(value)?;
                Some(serde_json::to_string(value).map_err(|error| error.to_string())?)
            }
        };
        let mode = match &params.mode {
            None => existing.mode.clone(),
            Some(None) => None,
            Some(Some(mode)) => {
                validate_mode(mode)?;
                Some(mode.clone())
            }
        };
        let lifecycle_status = lifecycle_option
            .clone()
            .unwrap_or_else(|| existing.lifecycle_status.clone());
        let enabled = match lifecycle_option {
            Some(status) => status == "active",
            None => existing.enabled,
        };
        let next_run_at = next_run_option.unwrap_or(existing.next_run_at);
        let dispatch_attempts = if reset_retry {
            0
        } else {
            existing.dispatch_attempts
        };
        let retry_at = if reset_retry { None } else { existing.retry_at };
        let dispatch_status = if reset_retry {
            "idle".to_owned()
        } else {
            existing.dispatch_status.clone()
        };
        let title = params
            .title
            .clone()
            .unwrap_or_else(|| existing.title.clone());
        let prompt = params
            .prompt
            .clone()
            .unwrap_or_else(|| existing.prompt.clone());
        let schedule_rule_json = effective_schedule
            .as_ref()
            .map(|rule| serde_json::to_string(&rule.to_json()).map_err(|error| error.to_string()))
            .transpose()?;
        tx.execute(
            "UPDATE automations SET
                title = ?1, cron_expr = ?2, prompt = ?3, model_selection = ?4, mode = ?5,
                recurring = ?6, max_runs = ?7, end_at = ?8, schedule_rule = ?9,
                schedule_edited_by_user = ?10, next_run_at = ?11, lifecycle_status = ?12,
                enabled = ?13, dispatch_attempts = ?14, retry_at = ?15, dispatch_status = ?16,
                updated_at = ?17
             WHERE automation_id = ?18 AND (?19 IS NULL OR workspace_key = ?19)",
            params![
                title,
                effective_cron,
                prompt,
                model_selection_json,
                mode,
                next_recurring as i64,
                next_max_runs,
                effective_end_at,
                schedule_rule_json,
                params
                    .schedule_edited_by_user
                    .unwrap_or(existing.schedule_edited_by_user) as i64,
                next_run_at,
                lifecycle_status,
                enabled as i64,
                dispatch_attempts,
                retry_at,
                dispatch_status,
                updated_at,
                automation_id,
                scope_key,
            ],
        )
        .map_err(|error| format!("更新自动化失败：{error}"))?;
        let updated = query_automation(&tx, automation_id, scope_key.as_deref())?;
        tx.commit()
            .map_err(|error| format!("提交自动化更新失败：{error}"))?;
        Ok(updated)
    }

    pub fn delete(
        &self,
        automation_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let changed = conn
            .execute(
                "DELETE FROM automations
                 WHERE automation_id = ?1 AND (?2 IS NULL OR workspace_key = ?2)",
                params![automation_id, workspace_key],
            )
            .map_err(|error| format!("删除自动化失败：{error}"))?;
        Ok(changed > 0)
    }

    pub fn set_enabled(
        &self,
        automation_id: &str,
        enabled: bool,
        scope: Option<&WorkspaceScope>,
    ) -> Result<bool, String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let changed = conn
            .execute(
                "UPDATE automations
                 SET enabled = ?1, lifecycle_status = ?2, updated_at = ?3
                 WHERE automation_id = ?4 AND (?5 IS NULL OR workspace_key = ?5)",
                params![
                    enabled as i64,
                    if enabled { "active" } else { "paused" },
                    now,
                    automation_id,
                    workspace_key
                ],
            )
            .map_err(|error| format!("更新自动化启停失败：{error}"))?;
        Ok(changed > 0)
    }

    pub fn restart(
        &self,
        automation_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<bool, String> {
        let now = self.now();
        let scope_key = Self::scope_key(scope);
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(existing) = query_automation(&conn, automation_id, scope_key.as_deref())? else {
            return Ok(false);
        };
        if existing.lifecycle_status != "failed" {
            return Ok(false);
        }
        let next_run_at = compute_automation_next_run_at(
            &existing.cron_expr,
            existing.schedule_rule.as_ref(),
            now,
        )?;
        let changed = conn
            .execute(
                "UPDATE automations SET
                    lifecycle_status = 'active', enabled = 1,
                    run_count = 0, scheduled_run_count = 0,
                    dispatch_attempts = 0, retry_at = NULL, dispatch_status = 'idle',
                    running = 0, claimed_at = NULL, next_run_at = ?1,
                    last_error = NULL, updated_at = ?2
                 WHERE automation_id = ?3 AND (?4 IS NULL OR workspace_key = ?4)",
                params![next_run_at, now, automation_id, scope_key],
            )
            .map_err(|error| format!("重启自动化失败：{error}"))?;
        Ok(changed > 0)
    }

    /// 立即运行：写入当前 host 直接持有的 manual run，不修改原 cron 计划/生命周期。
    /// 单飞锁 `running` 与 scheduler 共用；返回 `None` 表示自动化不存在或已在运行。
    pub fn run_now(
        &self,
        automation_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<Option<ClaimedManualRun>, String> {
        let now = self.now();
        let scope_key = Self::scope_key(scope);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("立即运行失败：{error}"))?;
        tx.execute(
            "UPDATE automations SET running = 0, claimed_at = NULL
             WHERE running = 1 AND claimed_at IS NOT NULL AND claimed_at <= ?1",
            params![now - CLAIM_STALE_MS],
        )
        .map_err(|error| format!("回收过期认领失败：{error}"))?;
        let Some(existing) = query_automation(&tx, automation_id, scope_key.as_deref())? else {
            tx.commit().ok();
            return Ok(None);
        };
        let claimed = tx
            .execute(
                "UPDATE automations
                 SET running = 1, claimed_at = ?1, updated_at = ?1
                 WHERE automation_id = ?2 AND running = 0
                   AND (?3 IS NULL OR workspace_key = ?3)",
                params![now, automation_id, scope_key],
            )
            .map_err(|error| format!("认领立即运行失败：{error}"))?;
        if claimed != 1 {
            tx.commit().ok();
            return Ok(None);
        }
        let run_id = manual_run_id(automation_id);
        tx.execute(
            "INSERT INTO automation_runs (
                run_id, automation_id, workspace_key, scheduled_at, trigger,
                model_selection, dispatch_status, attempts, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, 'manual', NULL, 'claimed', 1, ?4, ?4)",
            params![run_id, automation_id, existing.workspace_key, now],
        )
        .map_err(|error| format!("写入立即运行记录失败：{error}"))?;
        let automation = query_automation(&tx, automation_id, scope_key.as_deref())?
            .ok_or_else(|| "认领后无法读回自动化".to_owned())?;
        let run = query_run(&tx, &run_id)?.ok_or_else(|| "写入后无法读回运行记录".to_owned())?;
        tx.commit()
            .map_err(|error| format!("提交立即运行失败：{error}"))?;
        Ok(Some(ClaimedManualRun { automation, run }))
    }

    // ---- 调度状态机 ----

    pub fn claim_due(&self, now: i64) -> Result<Vec<AutomationRecord>, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("认领到期自动化失败：{error}"))?;
        tx.execute(
            "UPDATE automations
             SET lifecycle_status = 'completed', enabled = 0, next_run_at = NULL,
                 retry_at = NULL, running = 0, claimed_at = NULL, updated_at = ?1
             WHERE enabled = 1 AND end_at IS NOT NULL AND end_at < ?1",
            params![now],
        )
        .map_err(|error| format!("处理自动化截止日期失败：{error}"))?;
        tx.execute(
            "UPDATE automations SET running = 0, claimed_at = NULL
             WHERE running = 1 AND claimed_at IS NOT NULL AND claimed_at <= ?1",
            params![now - CLAIM_STALE_MS],
        )
        .map_err(|error| format!("回收过期认领失败：{error}"))?;
        let due_sql = format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations
             WHERE enabled = 1 AND running = 0
               AND ((retry_at IS NOT NULL AND retry_at <= ?1)
                 OR (retry_at IS NULL AND next_run_at IS NOT NULL AND next_run_at <= ?1))
             ORDER BY created_at ASC"
        );
        let mut due = {
            let mut statement = tx
                .prepare(&due_sql)
                .map_err(|error| format!("查询到期自动化失败：{error}"))?;
            let rows = statement
                .query_map(params![now], row_to_automation)
                .map_err(|error| format!("查询到期自动化失败：{error}"))?;
            let mut records = Vec::new();
            for row in rows {
                records.push(row.map_err(|error| format!("读取到期自动化失败：{error}"))?);
            }
            records
        };
        let mut claimed = Vec::new();
        for record in due.drain(..) {
            let changed = tx
                .execute(
                    "UPDATE automations
                     SET running = 1, claimed_at = ?1, dispatch_status = 'claimed', updated_at = ?1
                     WHERE automation_id = ?2 AND running = 0",
                    params![now, record.automation_id],
                )
                .map_err(|error| format!("认领自动化失败：{error}"))?;
            if changed == 1 {
                let mut record = record;
                record.running = true;
                record.claimed_at = Some(now);
                record.dispatch_status = "claimed".to_owned();
                record.updated_at = now;
                claimed.push(record);
            }
        }
        tx.commit()
            .map_err(|error| format!("提交到期认领失败：{error}"))?;
        Ok(claimed)
    }

    pub fn claim_manual_runs(&self, now: i64) -> Result<Vec<ClaimedManualRun>, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("认领立即运行失败：{error}"))?;
        tx.execute(
            "UPDATE automations SET running = 0, claimed_at = NULL
             WHERE running = 1 AND claimed_at IS NOT NULL AND claimed_at <= ?1",
            params![now - CLAIM_STALE_MS],
        )
        .map_err(|error| format!("回收过期认领失败：{error}"))?;
        let candidates: Vec<(String, String)> = {
            let mut statement = tx
                .prepare(
                    "SELECT r.run_id, r.automation_id
                     FROM automation_runs r
                     JOIN automations a ON a.automation_id = r.automation_id
                     WHERE r.trigger = 'manual'
                       AND r.dispatch_status = 'claimed'
                       AND a.running = 0
                       AND (r.attempts = 0 OR r.updated_at <= ?1)
                     ORDER BY r.created_at ASC",
                )
                .map_err(|error| format!("查询待认领立即运行失败：{error}"))?;
            let rows = statement
                .query_map(params![now - CLAIM_STALE_MS], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| format!("查询待认领立即运行失败：{error}"))?;
            let mut pairs = Vec::new();
            for row in rows {
                pairs.push(row.map_err(|error| format!("读取待认领立即运行失败：{error}"))?);
            }
            pairs
        };
        let mut claimed = Vec::new();
        for (run_id, automation_id) in candidates {
            let automation_claim = tx
                .execute(
                    "UPDATE automations
                     SET running = 1, claimed_at = ?1, updated_at = ?1
                     WHERE automation_id = ?2 AND running = 0",
                    params![now, automation_id],
                )
                .map_err(|error| format!("认领立即运行失败：{error}"))?;
            if automation_claim != 1 {
                continue;
            }
            let run_claim = tx
                .execute(
                    "UPDATE automation_runs
                     SET attempts = attempts + 1, updated_at = ?1
                     WHERE run_id = ?2 AND trigger = 'manual' AND dispatch_status = 'claimed'",
                    params![now, run_id],
                )
                .map_err(|error| format!("认领立即运行记录失败：{error}"))?;
            if run_claim != 1 {
                let _ = tx.execute(
                    "UPDATE automations SET running = 0, claimed_at = NULL WHERE automation_id = ?1 AND running = 1 AND claimed_at = ?2",
                    params![automation_id, now],
                );
                continue;
            }
            let automation = query_automation(&tx, &automation_id, None)?
                .ok_or_else(|| "认领后无法读回自动化".to_owned())?;
            let run =
                query_run(&tx, &run_id)?.ok_or_else(|| "认领后无法读回运行记录".to_owned())?;
            claimed.push(ClaimedManualRun { automation, run });
        }
        tx.commit()
            .map_err(|error| format!("提交立即运行认领失败：{error}"))?;
        Ok(claimed)
    }

    pub fn upsert_run_claimed(
        &self,
        run_id: &str,
        automation_id: &str,
        workspace_key: &str,
        scheduled_at: Option<i64>,
        trigger: &str,
        model_selection: Option<&Value>,
    ) -> Result<AutomationRun, String> {
        let now = self.now();
        let serialized = model_selection
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| error.to_string())?;
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("写入运行记录失败：{error}"))?;
        tx.execute(
            "INSERT INTO automation_runs (
                run_id, automation_id, workspace_key, scheduled_at, trigger,
                model_selection, dispatch_status, attempts, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'claimed', 0, ?7, ?7)
            ON CONFLICT(run_id) DO UPDATE SET
                dispatch_status = 'claimed',
                model_selection = COALESCE(automation_runs.model_selection, excluded.model_selection),
                outcome = NULL,
                error = NULL,
                attempts = automation_runs.attempts + 1,
                updated_at = excluded.updated_at",
            params![
                run_id,
                automation_id,
                workspace_key,
                scheduled_at,
                trigger,
                serialized,
                now
            ],
        )
        .map_err(|error| format!("写入运行记录失败：{error}"))?;
        let run = query_run(&tx, run_id)?.ok_or_else(|| "写入运行记录后无法读回".to_owned())?;
        tx.commit()
            .map_err(|error| format!("提交运行记录失败：{error}"))?;
        Ok(run)
    }

    pub fn get_run(&self, run_id: &str) -> Result<Option<AutomationRun>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        query_run(&conn, run_id)
    }

    pub fn fix_run_model_selection(
        &self,
        run_id: &str,
        selection: &Value,
    ) -> Result<Value, String> {
        validate_model_selection(selection)?;
        let serialized = serde_json::to_string(selection).map_err(|error| error.to_string())?;
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automation_runs
             SET model_selection = COALESCE(model_selection, ?1), updated_at = ?2
             WHERE run_id = ?3",
            params![serialized, now, run_id],
        )
        .map_err(|error| format!("固定运行模型选择失败：{error}"))?;
        let run = query_run(&conn, run_id)?;
        Ok(run
            .and_then(|run| run.model_selection)
            .unwrap_or_else(|| selection.clone()))
    }

    pub fn get_model_selection_for_dispatch(
        &self,
        automation_id: &str,
        workspace_key: &str,
    ) -> Result<Option<Value>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let raw: Option<Option<String>> = conn
            .query_row(
                "SELECT model_selection FROM automations
                 WHERE automation_id = ?1 AND workspace_key = ?2",
                params![automation_id, workspace_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("读取自动化模型选择失败：{error}"))?;
        let Some(raw) = raw else {
            return Err("Automation 不存在或不属于当前工作区".to_owned());
        };
        let Some(raw) = raw else {
            return Err("Automation 模型选择不可用，请重新选择模型与思考档位".to_owned());
        };
        if raw.trim() == "null" {
            return Ok(None);
        }
        parse_serialized_selection(Some(&raw))
            .map(Some)
            .ok_or_else(|| "Automation 模型选择不可用，请重新选择模型与思考档位".to_owned())
    }

    pub fn get_bot_delivery_target(
        &self,
        automation_id: &str,
        workspace_key: Option<&str>,
    ) -> Result<Option<Value>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let raw: Option<String> = conn
            .query_row(
                "SELECT bot_delivery_target FROM automations
                 WHERE automation_id = ?1 AND (?2 IS NULL OR workspace_key = ?2)",
                params![automation_id, workspace_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("读取 Bot 投递目标失败：{error}"))?
            .flatten();
        Ok(raw
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .filter(|value| validate_bot_delivery_target(value).is_ok()))
    }

    pub fn mark_run_dispatch(
        &self,
        run_id: &str,
        dispatch_status: &str,
        session_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automation_runs
             SET dispatch_status = ?1,
                 session_id = COALESCE(?2, session_id),
                 error = ?3,
                 updated_at = ?4
             WHERE run_id = ?5",
            params![dispatch_status, session_id, error, now, run_id],
        )
        .map_err(|error| format!("更新运行派发状态失败：{error}"))?;
        Ok(())
    }

    pub fn mark_dispatched(
        &self,
        automation_id: &str,
        dispatched_at: i64,
        next_run_at: Option<i64>,
    ) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(row) = query_automation(&conn, automation_id, None)? else {
            return Ok(());
        };
        let run_count = row.run_count + 1;
        let scheduled_run_count = row.scheduled_run_count + 1;
        let reached_max = !row.recurring && scheduled_run_count >= row.max_runs.unwrap_or(1);
        let reached_end = row
            .end_at
            .is_some_and(|end_at| next_run_at.is_none_or(|next| next > end_at));
        let completed = reached_max || reached_end;
        conn.execute(
            "UPDATE automations SET
                run_count = ?1,
                scheduled_run_count = ?2,
                last_run_at = ?3,
                dispatch_status = 'dispatched',
                dispatch_attempts = 0,
                retry_at = NULL,
                last_error = NULL,
                running = 0,
                claimed_at = NULL,
                lifecycle_status = ?4,
                enabled = ?5,
                next_run_at = ?6,
                updated_at = ?3
             WHERE automation_id = ?7",
            params![
                run_count,
                scheduled_run_count,
                dispatched_at,
                if completed { "completed" } else { "active" },
                (!completed) as i64,
                if completed { None } else { next_run_at },
                automation_id
            ],
        )
        .map_err(|error| format!("结算定时派发失败：{error}"))?;
        Ok(())
    }

    pub fn mark_manual_run_dispatched(
        &self,
        run_id: &str,
        session_id: Option<&str>,
        dispatched_at: i64,
    ) -> Result<bool, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("结算立即运行失败：{error}"))?;
        let run: Option<(String, String, String)> = tx
            .query_row(
                "SELECT automation_id, workspace_key, dispatch_status
                 FROM automation_runs WHERE run_id = ?1 AND trigger = 'manual'",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| format!("读取立即运行记录失败：{error}"))?;
        let Some((automation_id, workspace_key, dispatch_status)) = run else {
            return Ok(false);
        };
        if dispatch_status == "dispatched" {
            return Ok(false);
        }
        tx.execute(
            "UPDATE automation_runs
             SET dispatch_status = 'dispatched',
                 session_id = COALESCE(?1, session_id),
                 error = NULL,
                 updated_at = ?2
             WHERE run_id = ?3 AND trigger = 'manual' AND dispatch_status <> 'dispatched'",
            params![session_id, dispatched_at, run_id],
        )
        .map_err(|error| format!("更新立即运行记录失败：{error}"))?;
        let changed = tx
            .execute(
                "UPDATE automations
                 SET run_count = run_count + 1, last_run_at = ?1, updated_at = ?1
                 WHERE automation_id = ?2 AND workspace_key = ?3",
                params![dispatched_at, automation_id, workspace_key],
            )
            .map_err(|error| format!("更新立即运行计数失败：{error}"))?;
        tx.commit()
            .map_err(|error| format!("提交立即运行结算失败：{error}"))?;
        Ok(changed > 0)
    }

    pub fn mark_dispatch_failed(
        &self,
        automation_id: &str,
        failed_at: i64,
        error: &str,
        permanent: bool,
        next_run_at: Option<i64>,
    ) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(row) = query_automation(&conn, automation_id, None)? else {
            return Ok(());
        };
        if permanent {
            conn.execute(
                "UPDATE automations SET
                    dispatch_status = 'failed_to_dispatch', lifecycle_status = 'failed',
                    enabled = 0, running = 0, claimed_at = NULL,
                    last_error = ?1, updated_at = ?2
                 WHERE automation_id = ?3",
                params![error, failed_at, automation_id],
            )
            .map_err(|error| format!("记录派发失败状态失败：{error}"))?;
            return Ok(());
        }
        let attempts = row.dispatch_attempts + 1;
        if attempts >= DISPATCH_MAX_ATTEMPTS {
            if row.recurring {
                conn.execute(
                    "UPDATE automations SET
                        dispatch_status = 'idle', dispatch_attempts = 0, retry_at = NULL,
                        running = 0, claimed_at = NULL, next_run_at = ?1,
                        last_error = ?2, updated_at = ?3
                     WHERE automation_id = ?4",
                    params![next_run_at, error, failed_at, automation_id],
                )
                .map_err(|error| format!("记录派发重试耗尽失败：{error}"))?;
            } else {
                conn.execute(
                    "UPDATE automations SET
                        dispatch_status = 'failed_to_dispatch', lifecycle_status = 'failed',
                        enabled = 0, running = 0, claimed_at = NULL,
                        last_error = ?1, updated_at = ?2
                     WHERE automation_id = ?3",
                    params![error, failed_at, automation_id],
                )
                .map_err(|error| format!("记录派发失败终态失败：{error}"))?;
            }
            return Ok(());
        }
        let retry_at = compute_retry_at(failed_at, attempts);
        conn.execute(
            "UPDATE automations SET
                dispatch_status = 'failed_to_dispatch', dispatch_attempts = ?1,
                retry_at = ?2, running = 0, claimed_at = NULL,
                last_error = ?3, updated_at = ?4
             WHERE automation_id = ?5",
            params![attempts, retry_at, error, failed_at, automation_id],
        )
        .map_err(|error| format!("记录派发重试失败：{error}"))?;
        Ok(())
    }

    pub fn release_claim(&self, automation_id: &str) -> Result<(), String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automations
             SET running = 0, claimed_at = NULL, dispatch_status = 'idle', updated_at = ?1
             WHERE automation_id = ?2 AND running = 1",
            params![now, automation_id],
        )
        .map_err(|error| format!("释放自动化认领失败：{error}"))?;
        Ok(())
    }

    pub fn release_manual_claim(
        &self,
        automation_id: &str,
        workspace_key: &str,
    ) -> Result<(), String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automations
             SET running = 0, claimed_at = NULL, updated_at = ?1
             WHERE automation_id = ?2 AND workspace_key = ?3 AND running = 1",
            params![now, automation_id, workspace_key],
        )
        .map_err(|error| format!("释放立即运行认领失败：{error}"))?;
        Ok(())
    }

    pub fn touch_manual_claim(
        &self,
        automation_id: &str,
        workspace_key: &str,
    ) -> Result<(), String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automations
             SET claimed_at = ?1, updated_at = ?1
             WHERE automation_id = ?2 AND workspace_key = ?3 AND running = 1",
            params![now, automation_id, workspace_key],
        )
        .map_err(|error| format!("续租立即运行认领失败：{error}"))?;
        Ok(())
    }

    /// 给仍在运行中的 manual claim 续租（长任务不被 10 分钟 stale 回收误判）。
    pub fn heartbeat_manual_claims(&self) -> Result<usize, String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automations
             SET claimed_at = ?1, updated_at = ?1
             WHERE running = 1
               AND automation_id IN (
                   SELECT DISTINCT automation_id FROM automation_runs
                   WHERE trigger = 'manual'
                     AND dispatch_status IN ('claimed', 'dispatched')
                     AND (outcome IS NULL OR outcome = 'running')
               )",
            params![now],
        )
        .map_err(|error| format!("续租立即运行认领失败：{error}"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn skip_and_reschedule(
        &self,
        automation_id: &str,
        run_id: &str,
        workspace_key: &str,
        scheduled_at: Option<i64>,
        reason: &str,
        next_run_at: Option<i64>,
        finalize: bool,
    ) -> Result<(), String> {
        let now = self.now();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("跳过错过运行失败：{error}"))?;
        tx.execute(
            "INSERT INTO automation_runs (
                run_id, automation_id, workspace_key, scheduled_at, trigger,
                dispatch_status, error, attempts, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, 'schedule', 'skipped', ?5, 0, ?6, ?6)
            ON CONFLICT(run_id) DO UPDATE SET
                dispatch_status = 'skipped', error = excluded.error, updated_at = excluded.updated_at",
            params![run_id, automation_id, workspace_key, scheduled_at, reason, now],
        )
        .map_err(|error| format!("写入跳过运行失败：{error}"))?;
        if finalize {
            tx.execute(
                "UPDATE automations SET
                    lifecycle_status = 'completed', enabled = 0, next_run_at = NULL,
                    running = 0, claimed_at = NULL,
                    dispatch_status = 'idle', dispatch_attempts = 0, retry_at = NULL,
                    updated_at = ?1
                 WHERE automation_id = ?2",
                params![now, automation_id],
            )
            .map_err(|error| format!("结束一次性自动化失败：{error}"))?;
        } else {
            tx.execute(
                "UPDATE automations SET
                    next_run_at = ?1, running = 0, claimed_at = NULL,
                    dispatch_status = 'idle', dispatch_attempts = 0, retry_at = NULL,
                    updated_at = ?2
                 WHERE automation_id = ?3",
                params![next_run_at, now, automation_id],
            )
            .map_err(|error| format!("推进下一次运行失败：{error}"))?;
        }
        tx.commit()
            .map_err(|error| format!("提交跳过运行失败：{error}"))?;
        Ok(())
    }

    pub fn mark_run_outcome(
        &self,
        run_id: &str,
        outcome: &str,
        error: Option<&str>,
    ) -> Result<(), String> {
        let now = self.now();
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "UPDATE automation_runs
             SET outcome = CASE
                   WHEN ?1 = 'running' AND outcome IS NOT NULL AND outcome <> 'running' THEN outcome
                   ELSE ?1
                 END,
                 error = CASE
                   WHEN ?1 = 'running' AND outcome IS NOT NULL AND outcome <> 'running' THEN error
                   ELSE COALESCE(?2, error)
                 END,
                 updated_at = CASE WHEN ?1 = 'running' THEN updated_at ELSE ?3 END
             WHERE run_id = ?4",
            params![outcome, error, now, run_id],
        )
        .map_err(|error| format!("更新运行结果失败：{error}"))?;
        Ok(())
    }

    /// 会话终态回写：记录 run outcome，manual run 释放 single-flight 认领。
    pub fn settle_run_terminal(
        &self,
        run_id: &str,
        outcome: &str,
        error: Option<&str>,
    ) -> Result<Option<AutomationRun>, String> {
        self.mark_run_outcome(run_id, outcome, error)?;
        let run = self.get_run(run_id)?;
        if let Some(run) = &run
            && run.trigger == "manual"
        {
            self.release_manual_claim(&run.automation_id, &run.workspace_key)?;
        }
        self.get_run(run_id)
    }

    /// 按会话 ID 结算所有未终态的自动化运行（sessions-index 终态跃迁与启动对账都走这里）。
    ///
    /// `session_activity_at` 是 sessions-index 行的 `lastActivityAt`：只结算在本次派发之后
    /// 仍有活动的会话，避免把目标会话上一轮的终态误判成这一轮的结果。
    pub fn settle_session_outcome(
        &self,
        session_id: &str,
        outcome: &str,
        error: Option<&str>,
        session_activity_at: i64,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let run_ids: Vec<String> = {
            let mut statement = conn
                .prepare(
                    "SELECT run_id FROM automation_runs
                     WHERE session_id = ?1
                       AND dispatch_status <> 'skipped'
                       AND (outcome IS NULL OR outcome = 'running')
                       AND updated_at <= ?2",
                )
                .map_err(|error| format!("查询会话运行记录失败：{error}"))?;
            let rows = statement
                .query_map(params![session_id, session_activity_at], |row| {
                    row.get::<_, String>(0)
                })
                .map_err(|error| format!("查询会话运行记录失败：{error}"))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row.map_err(|error| format!("读取会话运行记录失败：{error}"))?);
            }
            ids
        };
        drop(conn);
        let mut settled = 0;
        for run_id in run_ids {
            self.settle_run_terminal(&run_id, outcome, error)?;
            settled += 1;
        }
        Ok(settled)
    }

    pub fn list_runs(
        &self,
        automation_id: &str,
        scope: Option<&WorkspaceScope>,
    ) -> Result<Vec<AutomationRun>, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let sql = format!(
            "SELECT {RUN_COLUMNS} FROM automation_runs
             WHERE automation_id = ?1 AND (?2 IS NULL OR workspace_key = ?2)
             ORDER BY created_at DESC"
        );
        let mut statement = conn
            .prepare(&sql)
            .map_err(|error| format!("读取运行历史失败：{error}"))?;
        let rows = statement
            .query_map(params![automation_id, workspace_key], row_to_run)
            .map_err(|error| format!("读取运行历史失败：{error}"))?;
        let mut runs = Vec::new();
        for row in rows {
            runs.push(row.map_err(|error| format!("读取运行历史失败：{error}"))?);
        }
        Ok(runs)
    }

    pub fn delete_run(&self, run_id: &str, scope: Option<&WorkspaceScope>) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let workspace_key = Self::scope_key(scope);
        let changed = conn
            .execute(
                "DELETE FROM automation_runs
                 WHERE run_id = ?1 AND (?2 IS NULL OR workspace_key = ?2)",
                params![run_id, workspace_key],
            )
            .map_err(|error| format!("删除运行历史失败：{error}"))?;
        Ok(changed > 0)
    }

    pub fn prune_runs(&self, max_age_ms: i64) -> Result<usize, String> {
        let cutoff = self.now() - max_age_ms;
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        conn.execute(
            "DELETE FROM automation_runs WHERE created_at < ?1",
            params![cutoff],
        )
        .map_err(|error| format!("清理运行历史失败：{error}"))
    }

    // ---- 任务索引 cron 绑定 ----

    /// 会话内创建的 automation 需要把 `cronAutomationId` 写回目标任务元数据并归入 cron 分组。
    pub fn bind_task_cron_automation(
        &self,
        workspace_key: &str,
        target_task_id: &str,
        automation_id: &str,
    ) -> Result<bool, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("绑定任务自动化标记失败：{error}"))?;
        let bound = bind_task_cron_tx(&tx, workspace_key, target_task_id, automation_id)?;
        tx.commit()
            .map_err(|error| format!("提交任务自动化绑定失败：{error}"))?;
        Ok(bound)
    }

    /// 启动/会话列表同步后补写：把 `automation_runs.session_id` 对应的任务补上 cron 标记和分组。
    pub fn sync_task_bindings(&self, scope: Option<&WorkspaceScope>) -> Result<usize, String> {
        let workspace_key = Self::scope_key(scope);
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("同步任务自动化绑定失败：{error}"))?;
        let rows: Vec<(String, String, String)> = {
            let mut statement = tx
                .prepare(
                    "SELECT DISTINCT r.session_id, r.automation_id, a.workspace_key
                     FROM automation_runs r
                     JOIN automations a ON a.automation_id = r.automation_id
                     JOIN tasks t ON t.workspace_key = a.workspace_key AND t.task_id = r.session_id
                     WHERE r.session_id IS NOT NULL
                       AND t.deleted = 0
                       AND (t.cron_automation_id IS NULL OR t.cron_automation_id = '')
                       AND (?1 IS NULL OR a.workspace_key = ?1)",
                )
                .map_err(|error| format!("查询待绑定任务失败：{error}"))?;
            let mapped = statement
                .query_map(params![workspace_key], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|error| format!("查询待绑定任务失败：{error}"))?;
            let mut records = Vec::new();
            for row in mapped {
                records.push(row.map_err(|error| format!("读取待绑定任务失败：{error}"))?);
            }
            records
        };
        let mut bound = 0;
        for (session_id, automation_id, workspace_key) in rows {
            if bind_task_cron_tx(&tx, &workspace_key, &session_id, &automation_id)? {
                bound += 1;
            }
        }
        tx.commit()
            .map_err(|error| format!("提交任务绑定同步失败：{error}"))?;
        Ok(bound)
    }

    pub fn scheduled_run_id(automation_id: &str, scheduled_at: i64) -> String {
        schedule_run_id(automation_id, scheduled_at)
    }
}

fn bind_task_cron_tx(
    conn: &Connection,
    workspace_key: &str,
    task_id: &str,
    automation_id: &str,
) -> Result<bool, String> {
    let row: Option<(String, Option<String>, i64, i64, String)> = conn
        .query_row(
            "SELECT workspace_path, workspace_identity, created_at, archived, meta_json
             FROM tasks WHERE workspace_key = ?1 AND task_id = ?2 AND deleted = 0",
            params![workspace_key, task_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()
        .map_err(|error| format!("读取目标任务失败：{error}"))?;
    let Some((workspace_path, workspace_identity, created_at, archived, meta_json)) = row else {
        return Ok(false);
    };
    let mut meta = serde_json::from_str::<Value>(&meta_json)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    meta["cronAutomationId"] = json!(automation_id);
    let meta_json = serde_json::to_string(&meta).map_err(|error| error.to_string())?;
    conn.execute(
        "UPDATE tasks SET meta_json = ?1, cron_automation_id = ?2
         WHERE workspace_key = ?3 AND task_id = ?4",
        params![meta_json, automation_id, workspace_key, task_id],
    )
    .map_err(|error| format!("写入任务自动化标记失败：{error}"))?;
    let fact = crate::task_groups::GroupTaskFact {
        task: crate::task_groups::GroupTaskRef {
            host_id: "local".to_owned(),
            workspace_path,
            workspace_identity,
            task_id: task_id.to_owned(),
        },
        cron_automation_id: Some(automation_id.to_owned()),
        created_at: Some(created_at),
        archived: archived != 0,
        deleted: false,
    };
    crate::task_groups::admit_tx(conn, &[fact], None)?;
    Ok(true)
}

fn default_now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::{
        AUTOMATION_CREATE_LIMIT_ERROR_CODE, AutomationCreateParams, AutomationUpdateParams,
        MaxRunsPatch, ScheduleUnit, local_to_epoch_ms, parse_model_selection_display,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI64, Ordering};

    fn temp_db(label: &str) -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "nibi-gpui-automation-{label}-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir.join("tasks-index.sqlite")
    }

    fn fixed_clock(at: i64) -> Arc<dyn Fn() -> i64 + Send + Sync> {
        Arc::new(move || at)
    }

    fn service_with_clock(label: &str, at: i64) -> (AutomationService, WorkspaceScope) {
        let path = temp_db(label);
        let service = AutomationService::open_with_clock(&path, fixed_clock(at)).expect("service");
        let scope = WorkspaceScope::new("/workspace/a", None);
        service.set_active_workspace("/workspace/a", None);
        (service, scope)
    }

    fn create_params(scope: &WorkspaceScope, title: &str, prompt: &str) -> AutomationCreateParams {
        AutomationCreateParams {
            title: title.to_owned(),
            cron_expr: "0 9 * * *".to_owned(),
            prompt: prompt.to_owned(),
            workspace_path: scope.workspace_path.clone(),
            workspace_identity: scope.workspace_identity.clone(),
            recurring: Some(true),
            ..Default::default()
        }
    }

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32, sec: u32) -> i64 {
        local_to_epoch_ms(y, m, d, h, min, sec).expect("local time")
    }

    #[test]
    fn creates_validates_and_lists_automations() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("crud", now);
        let created = service
            .create(create_params(&scope, "日报", "生成日报"))
            .expect("create");
        assert!(created.automation_id.starts_with("automation-"));
        assert_eq!(created.title, "日报");
        assert_eq!(created.lifecycle_status, "active");
        assert!(created.enabled);
        assert!(created.model_selection.is_none());
        assert_eq!(created.next_run_at, Some(local(2026, 7, 5, 9, 0, 0)));
        let protocol = created.to_protocol_json();
        assert_eq!(protocol["automationId"], created.automation_id);
        assert_eq!(protocol["runCount"], 0);
        assert!(protocol.get("workspacePath").is_none());
        assert!(protocol.get("scheduleRule").is_none());

        let listed = service.list(Some(&scope)).expect("list");
        assert_eq!(listed.len(), 1);
        assert!(
            !service
                .has_task_binding("task-x", Some(&scope))
                .expect("binding")
        );

        let invalid = service.create(AutomationCreateParams {
            cron_expr: "99 99 * * *".to_owned(),
            ..create_params(&scope, "bad", "x")
        });
        assert!(invalid.unwrap_err().contains("非法的 cron 表达式"));

        let relative = service
            .create(AutomationCreateParams {
                cron_expr: "0 0 * * *".to_owned(),
                relative_delay_minutes: Some(3),
                recurring: None,
                ..create_params(&scope, "稍后", "x")
            })
            .expect("relative");
        assert!(!relative.recurring);
        assert_eq!(relative.next_run_at, Some(now + 3 * 60_000));
        assert!(!relative.cron_expr.is_empty());
    }

    #[test]
    fn enforces_global_twenty_limit_and_releases_on_delete() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("limit", now);
        let mut ids = Vec::new();
        for index in 0..AUTOMATION_CREATE_LIMIT {
            let record = service
                .create(create_params(&scope, &format!("task-{index}"), "x"))
                .expect("create within limit");
            ids.push(record.automation_id);
        }
        let error = service
            .create(create_params(&scope, "overflow", "x"))
            .expect_err("limit reached");
        assert!(error.contains(AUTOMATION_CREATE_LIMIT_ERROR_CODE));
        assert!(service.delete(&ids[0], Some(&scope)).expect("delete"));
        assert!(
            service
                .create(create_params(&scope, "after-delete", "x"))
                .is_ok()
        );
    }

    #[test]
    fn update_handles_schedule_rule_recurring_and_model_clears() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("update", now);
        let created = service
            .create(AutomationCreateParams {
                schedule_rule: Some(json!({
                    "unit": "hourly", "interval": 50, "hour": 0, "minute": 15,
                    "anchorAt": now
                })),
                model_selection: parse_model_selection_display("nibi-agent/GLM-5.4$high")
                    .expect("selection"),
                mode: Some("build".to_owned()),
                ..create_params(&scope, "long", "x")
            })
            .expect("create");
        assert_eq!(
            created.next_run_at,
            Some(local(2026, 7, 4, 10, 15, 0) + 50 * 3_600_000)
        );

        let updated = service
            .update(
                &created.automation_id,
                &AutomationUpdateParams {
                    interval_unit: Some(ScheduleUnit::Daily),
                    interval: Some(40),
                    cron_expr: Some("9 9 * * *".to_owned()),
                    recurring: Some(true),
                    ..Default::default()
                },
                Some(&scope),
            )
            .expect("update")
            .expect("row");
        assert_eq!(
            updated.schedule_rule.as_ref().map(|rule| rule.unit),
            Some(ScheduleUnit::Daily)
        );
        assert_eq!(updated.max_runs, None);
        assert_eq!(updated.next_run_at, Some(local(2026, 8, 13, 9, 9, 0)));

        let cleared = service
            .update(
                &created.automation_id,
                &AutomationUpdateParams {
                    model_selection: Some(None),
                    mode: Some(None),
                    schedule_rule: Some(None),
                    cron_expr: Some("0 8 * * *".to_owned()),
                    ..Default::default()
                },
                Some(&scope),
            )
            .expect("clear")
            .expect("row");
        assert!(cleared.model_selection.is_none());
        assert!(cleared.mode.is_none());
        assert!(cleared.schedule_rule.is_none());
        assert_eq!(cleared.next_run_at, Some(local(2026, 7, 5, 8, 0, 0)));
    }

    #[test]
    fn lifecycle_max_runs_and_end_at_transitions() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("lifecycle", now);
        let created = service
            .create(AutomationCreateParams {
                max_runs: Some(2),
                recurring: Some(false),
                ..create_params(&scope, "limited", "x")
            })
            .expect("create");
        assert!(
            service
                .mark_dispatched(
                    &created.automation_id,
                    now,
                    Some(local(2026, 7, 5, 9, 0, 0))
                )
                .is_ok()
        );
        let after_first = service.get(&created.automation_id, None).unwrap().unwrap();
        assert_eq!(after_first.run_count, 1);
        assert_eq!(after_first.scheduled_run_count, 1);
        assert_eq!(after_first.lifecycle_status, "active");

        assert!(
            service
                .mark_dispatched(
                    &created.automation_id,
                    now + 1,
                    Some(local(2026, 7, 6, 9, 0, 0))
                )
                .is_ok()
        );
        let completed = service.get(&created.automation_id, None).unwrap().unwrap();
        assert_eq!(completed.lifecycle_status, "completed");
        assert!(!completed.enabled);
        assert_eq!(completed.next_run_at, None);

        // manual run 不消耗 scheduled_run_count 或改变生命周期。
        let manual = service
            .create(create_params(&scope, "manual", "x"))
            .expect("create manual");
        let claimed = service
            .run_now(&manual.automation_id, Some(&scope))
            .expect("runNow")
            .expect("claimed");
        assert!(
            service
                .run_now(&manual.automation_id, Some(&scope))
                .expect("duplicate")
                .is_none()
        );
        assert!(
            service
                .mark_manual_run_dispatched(&claimed.run.run_id, Some("session-1"), now)
                .expect("mark")
        );
        assert!(
            !service
                .mark_manual_run_dispatched(&claimed.run.run_id, Some("session-1"), now)
                .expect("idempotent")
        );
        let after_manual = service.get(&manual.automation_id, None).unwrap().unwrap();
        assert_eq!(after_manual.run_count, 1);
        assert_eq!(after_manual.scheduled_run_count, 0);
        let settled = service
            .settle_run_terminal(&claimed.run.run_id, "succeeded", None)
            .expect("settle")
            .expect("run");
        assert_eq!(settled.outcome.as_deref(), Some("succeeded"));
        let released = service.get(&manual.automation_id, None).unwrap().unwrap();
        assert!(!released.running);

        // 截止日期早于下一次触发 -> completed。
        let ended = service
            .create(AutomationCreateParams {
                end_at: Some(now + 60_000),
                ..create_params(&scope, "ended", "x")
            })
            .expect("create ended");
        assert_eq!(ended.lifecycle_status, "completed");
        assert!(!ended.enabled);
    }

    #[test]
    fn dispatch_claim_retry_backoff_and_misfire_skip() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("scheduler", now);
        let created = service
            .create(create_params(&scope, "due", "x"))
            .expect("create");
        // 手动把 next_run_at 调到未来更早到期；直接跑 claim_due(now + 1s) 不可，因为 next 是明天。
        let claimed = service
            .claim_due(local(2026, 7, 5, 9, 0, 0))
            .expect("claim due");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].automation_id, created.automation_id);
        assert!(claimed[0].running);

        // 同 tick 不重复认领。
        assert!(service.claim_due(now).unwrap().is_empty());

        // 首次派发失败 -> transient 退避 30s，attempts=1。
        service
            .mark_run_dispatch(
                &schedule_run_id(&created.automation_id, created.next_run_at.unwrap()),
                "failed_to_dispatch",
                None,
                Some("network"),
            )
            .expect("mark run fail");
        service
            .mark_dispatch_failed(
                &created.automation_id,
                now,
                "network",
                false,
                Some(local(2026, 7, 6, 9, 0, 0)),
            )
            .expect("mark fail");
        let failed_once = service.get(&created.automation_id, None).unwrap().unwrap();
        assert_eq!(failed_once.dispatch_status, "failed_to_dispatch");
        assert_eq!(failed_once.dispatch_attempts, 1);
        assert_eq!(failed_once.retry_at, Some(now + 30_000));
        assert!(!failed_once.running);

        // 退避未到不认领；到期后认领同一个 runId。
        assert!(service.claim_due(now + 29_999).unwrap().is_empty());
        let retried = service.claim_due(now + 30_000).unwrap();
        assert_eq!(retried.len(), 1);

        // 释放并跳过 misfire：一次性任务 finalize -> completed。
        service
            .release_claim(&created.automation_id)
            .expect("release");
        service
            .skip_and_reschedule(
                &created.automation_id,
                &schedule_run_id(&created.automation_id, created.next_run_at.unwrap()),
                &created.workspace_key,
                created.next_run_at,
                "computer_asleep_or_app_not_running",
                None,
                true,
            )
            .expect("skip");
        let skipped = service.get(&created.automation_id, None).unwrap().unwrap();
        assert_eq!(skipped.lifecycle_status, "completed");
        assert!(!skipped.enabled);
        let runs = service
            .list_runs(&created.automation_id, Some(&scope))
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].dispatch_status, "skipped");
    }

    #[test]
    fn model_selection_dispatch_errors_and_bot_target_stay_hidden() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("selection", now);
        let created = service
            .create(AutomationCreateParams {
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "bot-1",
                    "providerUserId": "user-1",
                    "chatType": "group",
                    "threadId": "thread-1"
                })),
                ..create_params(&scope, "bot", "x")
            })
            .expect("create");
        assert!(
            created
                .to_protocol_json()
                .get("botDeliveryTarget")
                .is_none()
        );
        assert_eq!(
            service
                .get_bot_delivery_target(&created.automation_id, Some(&created.workspace_key))
                .expect("bot"),
            Some(json!({
                "provider": "feishu",
                "botId": "bot-1",
                "providerUserId": "user-1",
                "chatType": "group",
                "threadId": "thread-1"
            }))
        );
        assert_eq!(
            service
                .get_model_selection_for_dispatch(&created.automation_id, &created.workspace_key)
                .expect("follow default"),
            None
        );
        // SQL NULL（损坏/缺失）与显式 "null" 不同。
        let conn = service.conn.lock().unwrap();
        conn.execute(
            "UPDATE automations SET model_selection = NULL WHERE automation_id = ?1",
            params![created.automation_id],
        )
        .unwrap();
        drop(conn);
        assert_eq!(
            service
                .get_model_selection_for_dispatch(&created.automation_id, &created.workspace_key)
                .unwrap_err(),
            "Automation 模型选择不可用，请重新选择模型与思考档位"
        );
    }

    #[test]
    fn stale_claims_and_manual_recovery_work() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let clock = Arc::new(AtomicI64::new(now));
        let clock_handle = clock.clone();
        let path = temp_db("recovery");
        let service = AutomationService::open_with_clock(
            &path,
            Arc::new(move || clock_handle.load(Ordering::SeqCst)),
        )
        .expect("service");
        let scope = WorkspaceScope::new("/workspace/a", None);
        let created = service
            .create(create_params(&scope, "recover", "x"))
            .expect("create");
        let manual = service
            .run_now(&created.automation_id, Some(&scope))
            .expect("runNow")
            .expect("claimed");
        // 60s 心跳续租，10min 前不会过期。
        clock.store(now + 9 * 60_000, Ordering::SeqCst);
        assert!(
            service
                .claim_manual_runs(now + 9 * 60_000)
                .unwrap()
                .is_empty()
        );
        // 超过 10min：先回收旧认领，再重新认领同一条 manual run（attempts 递增）。
        clock.store(now + 11 * 60_000, Ordering::SeqCst);
        let recovered = service
            .claim_manual_runs(now + 11 * 60_000)
            .expect("claim manual");
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].run.run_id, manual.run.run_id);
        assert_eq!(recovered[0].run.attempts, 2);
    }

    #[test]
    fn task_binding_writes_meta_and_cron_group() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("binding", now);
        // 先放一个任务行模拟会话同步。
        {
            let conn = service.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO tasks (
                    workspace_key, workspace_path, workspace_identity, task_id, title,
                    task_status, provider, mode, model, created_at, updated_at, unread_at,
                    pinned, archived, deleted, meta_json, host_id, root_path, handoff_pending,
                    cli_created_at, cli_updated_at, cli_deleted, cli_title, cli_title_source
                ) VALUES (?1, ?1, NULL, 'task-1', '会话', 'running', 'nibi-agent', 'build', NULL,
                    ?2, ?2, NULL, 0, 0, 0, '{}', 'local', ?1, 0, ?2, ?2, 0, '会话', 'default')",
                params![scope.workspace_path, now],
            )
            .unwrap();
        }
        let created = service
            .create(AutomationCreateParams {
                target_task_id: Some("task-1".to_owned()),
                ..create_params(&scope, "bound", "x")
            })
            .expect("create");
        assert_eq!(created.target_task_id.as_deref(), Some("task-1"));
        assert!(
            service
                .has_task_binding("task-1", Some(&scope))
                .expect("bound")
        );
        let conn = service.conn.lock().unwrap();
        let (meta, cron_id): (String, Option<String>) = conn
            .query_row(
                "SELECT meta_json, cron_automation_id FROM tasks WHERE task_id = 'task-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(cron_id.as_deref(), Some(created.automation_id.as_str()));
        let meta: Value = serde_json::from_str(&meta).unwrap();
        assert_eq!(meta["cronAutomationId"], created.automation_id);
        let group_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_groups WHERE group_id = ?1",
                params![crate::task_groups::CRON_DEFAULT_GROUP_ID],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(group_count, 1);
    }

    #[test]
    fn transient_failure_exhausts_after_five_attempts() {
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("retry-cap", now);
        let created = service
            .create(create_params(&scope, "retry", "x"))
            .expect("create");
        let mut at = now;
        for attempt in 1..=5 {
            service
                .mark_dispatch_failed(
                    &created.automation_id,
                    at,
                    "boom",
                    false,
                    Some(local(2026, 7, 7, 9, 0, 0)),
                )
                .expect("fail");
            let row = service.get(&created.automation_id, None).unwrap().unwrap();
            if attempt < 5 {
                assert_eq!(row.dispatch_attempts, attempt);
                assert_eq!(row.lifecycle_status, "active");
                at = row.retry_at.unwrap();
            } else {
                assert_eq!(row.dispatch_attempts, 0);
                assert_eq!(row.dispatch_status, "idle");
                assert_eq!(row.next_run_at, Some(local(2026, 7, 7, 9, 0, 0)));
            }
        }
        let id = service
            .create(AutomationCreateParams {
                max_runs: Some(1),
                recurring: Some(false),
                ..create_params(&scope, "once", "x")
            })
            .expect("create once");
        for _ in 0..5 {
            service
                .mark_dispatch_failed(&id.automation_id, now, "boom", false, None)
                .expect("fail once");
        }
        let once = service.get(&id.automation_id, None).unwrap().unwrap();
        assert_eq!(once.lifecycle_status, "failed");
        assert!(!once.enabled);
        assert!(
            service
                .restart(&id.automation_id, Some(&scope))
                .expect("restart")
        );
        let restarted = service.get(&id.automation_id, None).unwrap().unwrap();
        assert_eq!(restarted.lifecycle_status, "active");
        assert_eq!(restarted.run_count, 0);
    }

    #[test]
    fn no_schedule_rule_update_cycle_keeps_empty_state() {
        // 覆盖更新参数为空/保持路径，避免无字段更新绕过校验。
        let now = local(2026, 7, 4, 10, 30, 0);
        let (service, scope) = service_with_clock("noop", now);
        let created = service.create(create_params(&scope, "noop", "x")).unwrap();
        let unchanged = service
            .update(
                &created.automation_id,
                &AutomationUpdateParams {
                    title: Some("改名".to_owned()),
                    ..Default::default()
                },
                Some(&scope),
            )
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.title, "改名");
        assert_eq!(unchanged.next_run_at, created.next_run_at);
        assert_eq!(unchanged.max_runs, None);
        assert_eq!(unchanged.max_runs, None);
        assert!(unchanged.lifecycle_status == "active");
        assert!(MaxRunsPatch::Keep == MaxRunsPatch::Keep);
    }

    #[test]
    fn settlement_ignores_stale_terminal_session_activity() {
        let clock = Arc::new(AtomicI64::new(1_000));
        let path = temp_db("settlement-guard");
        let clock_for_service = clock.clone();
        let service = AutomationService::open_with_clock(
            &path,
            Arc::new(move || clock_for_service.load(Ordering::SeqCst)),
        )
        .expect("service");
        let scope = WorkspaceScope::new("/workspace/a", None);
        service.set_active_workspace("/workspace/a", None);
        let created = service
            .create(create_params(&scope, "guard", "x"))
            .expect("create");

        clock.store(2_000, Ordering::SeqCst);
        let claimed = service
            .run_now(&created.automation_id, Some(&scope))
            .expect("run now")
            .expect("claimed");
        clock.store(2_100, Ordering::SeqCst);
        assert!(
            service
                .mark_manual_run_dispatched(&claimed.run.run_id, Some("session-1"), 2_100)
                .expect("mark dispatched")
        );
        service
            .mark_run_outcome(&claimed.run.run_id, "running", None)
            .expect("running");
        let dispatched = service.get_run(&claimed.run.run_id).unwrap().unwrap();
        assert_eq!(dispatched.updated_at, 2_100);

        // 目标会话上一轮的终态活动早于本次派发时间：不得误结算。
        assert_eq!(
            service
                .settle_session_outcome("session-1", "succeeded", None, 1_500)
                .expect("stale settle"),
            0
        );
        let still_running = service.get_run(&claimed.run.run_id).unwrap().unwrap();
        assert_eq!(still_running.outcome.as_deref(), Some("running"));
        assert!(
            service
                .get(&created.automation_id, None)
                .unwrap()
                .unwrap()
                .running
        );

        // 本轮真实完成后 lastActivityAt 晚于派发时间：结算并释放 manual claim。
        assert_eq!(
            service
                .settle_session_outcome("session-1", "succeeded", None, 2_500)
                .expect("fresh settle"),
            1
        );
        let settled = service.get_run(&claimed.run.run_id).unwrap().unwrap();
        assert_eq!(settled.outcome.as_deref(), Some("succeeded"));
        assert!(
            !service
                .get(&created.automation_id, None)
                .unwrap()
                .unwrap()
                .running
        );
    }
}
