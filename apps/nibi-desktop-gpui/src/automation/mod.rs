//! 自动化（定时任务 / Cron）领域模块：本地时区调度、SQLite 存储、生命周期与运行结算。
//!
//! 桌面端自动化权威在 Host（与旧 Electron/Node Host 共用 `tasks-index.sqlite` 的
//! `automations` / `automation_runs` 表）；Rust 内核只把会话内 `CronCreate` 等工具调用
//! 转成反向请求 `automation/*`，不保存定义也不运行桌面调度器。这里提供：
//! - 协议参数解析与字段校验（cron、scheduleRule、interval carrier、相对延迟）；
//! - `AutomationService`：CRUD、20 条全局上限事务、runNow 单飞、认领/重试/崩溃恢复；
//! - 供调度器与内核派发使用的记录/运行账本模型。

pub mod calendar;
pub mod cron;
pub mod schedule;
pub mod service;

use serde_json::{Map, Value, json};

pub use calendar::{format_gmt_offset, local_date_time, local_offset_minutes, local_to_epoch_ms};
pub use cron::{CronExpr, compute_next_run_at, is_valid_cron_expr};
pub use schedule::{
    ScheduleRule, ScheduleUnit, build_interval_schedule_rule, build_relative_delay_schedule,
    compute_automation_next_run_at, compute_initial_automation_next_run_at,
    compute_schedule_rule_next_run_at, infer_minute_interval_rule, is_one_shot_automation,
};
pub use service::{AutomationRun, AutomationService};

pub const AUTOMATION_CREATE_LIMIT: usize = 20;
pub const AUTOMATION_CREATE_LIMIT_ERROR_CODE: &str = "AUTOMATION_CREATE_LIMIT_REACHED";
pub const AUTOMATION_CREATE_LIMIT_MESSAGE: &str = "[AUTOMATION_CREATE_LIMIT_REACHED] At most 20 automations may be retained. Delete an existing automation before creating another.";

pub const VALID_MODES: &[&str] = &[
    "default",
    "yolo",
    "guarded",
    "plan",
    "edit",
    "acceptEdits",
    "auto",
    "dontAsk",
    "bypassPermissions",
    "autoEdit",
    "build",
];

#[derive(Debug, Clone, PartialEq)]
pub struct AutomationRecord {
    pub automation_id: String,
    pub title: String,
    pub cron_expr: String,
    pub prompt: String,
    pub model_selection: Option<Value>,
    pub mode: Option<String>,
    pub workspace_key: String,
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub project_id: Option<String>,
    pub host_id: Option<String>,
    pub additional_directories: Vec<String>,
    pub target_task_id: Option<String>,
    pub bot_delivery_target: Option<Value>,
    pub location_kind: String,
    pub recurring: bool,
    pub max_runs: Option<i64>,
    pub end_at: Option<i64>,
    pub schedule_rule: Option<ScheduleRule>,
    pub schedule_edited_by_user: bool,
    pub run_count: i64,
    pub scheduled_run_count: i64,
    pub enabled: bool,
    pub lifecycle_status: String,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub running: bool,
    pub claimed_at: Option<i64>,
    pub dispatch_status: String,
    pub dispatch_attempts: i64,
    pub retry_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl AutomationRecord {
    /// 反向请求 `automation/create|update|list` 的严格协议记录（`nibiAutomationProtocolSchema`）。
    pub fn to_protocol_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("automationId".to_owned(), json!(self.automation_id));
        object.insert("title".to_owned(), json!(self.title));
        object.insert("cronExpr".to_owned(), json!(self.cron_expr));
        object.insert("prompt".to_owned(), json!(self.prompt));
        if let Some(model_selection) = &self.model_selection {
            object.insert("modelSelection".to_owned(), model_selection.clone());
        }
        if let Some(mode) = &self.mode {
            object.insert("mode".to_owned(), json!(mode));
        }
        if let Some(target_task_id) = &self.target_task_id {
            object.insert("targetTaskId".to_owned(), json!(target_task_id));
        }
        object.insert("enabled".to_owned(), json!(self.enabled));
        object.insert("lifecycleStatus".to_owned(), json!(self.lifecycle_status));
        if let Some(next_run_at) = self.next_run_at {
            object.insert("nextRunAt".to_owned(), json!(next_run_at));
        }
        if let Some(last_run_at) = self.last_run_at {
            object.insert("lastRunAt".to_owned(), json!(last_run_at));
        }
        object.insert("runCount".to_owned(), json!(self.run_count));
        object.insert("recurring".to_owned(), json!(self.recurring));
        if let Some(max_runs) = self.max_runs {
            object.insert("maxRuns".to_owned(), json!(max_runs));
        }
        if let Some(schedule_rule) = &self.schedule_rule {
            object.insert("scheduleRule".to_owned(), schedule_rule.to_json());
        }
        Value::Object(object)
    }

    pub fn is_one_shot(&self) -> bool {
        is_one_shot_automation(self.recurring, self.max_runs)
    }

    /// 与 `resolveWorkspaceKey` 一致：`workspaceIdentity.trim() || workspacePath`。
    pub fn resolve_workspace_key(workspace_path: &str, workspace_identity: Option<&str>) -> String {
        workspace_identity
            .map(str::trim)
            .filter(|identity| !identity.is_empty())
            .unwrap_or(workspace_path)
            .to_owned()
    }

    pub fn model_selection_display(&self) -> String {
        format_model_selection(self.model_selection.as_ref())
    }
}

pub fn format_model_selection(selection: Option<&Value>) -> String {
    let Some(selection) = selection else {
        return String::new();
    };
    let provider = selection["providerId"].as_str().unwrap_or_default();
    let model = selection["modelId"].as_str().unwrap_or_default();
    let reasoning = selection["options"]["reasoningLevel"].as_str();
    match reasoning.filter(|value| !value.is_empty()) {
        Some(reasoning) => format!("{provider}/{model}${reasoning}"),
        None => format!("{provider}/{model}"),
    }
}

/// 解析 UI 的 `provider/model[ $reasoning ]` 展示值为严格 ModelSelection。
pub fn parse_model_selection_display(value: &str) -> Result<Option<Value>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some((provider, rest)) = trimmed.split_once('/') else {
        return Err("模型选择格式应为 provider/model 或 provider/model$thought".to_owned());
    };
    let provider = provider.trim();
    let rest = rest.trim();
    if provider.is_empty() || rest.is_empty() {
        return Err("模型选择缺少 Provider 或 Model".to_owned());
    }
    let (model, reasoning) = match rest.split_once('$') {
        Some((model, reasoning)) if !model.is_empty() && !reasoning.is_empty() => {
            (model, Some(reasoning))
        }
        Some(_) => {
            return Err("思考档位不能为空".to_owned());
        }
        None => (rest, None),
    };
    let selection = if let Some(reasoning) = reasoning {
        json!({
            "providerId": provider,
            "modelId": model,
            "options": {"reasoningLevel": reasoning}
        })
    } else {
        json!({"providerId": provider, "modelId": model})
    };
    validate_model_selection(&selection)?;
    Ok(Some(selection))
}

pub fn validate_model_selection(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "modelSelection 必须是对象".to_owned())?;
    for key in object.keys() {
        if !matches!(key.as_str(), "providerId" | "modelId" | "options") {
            return Err(format!("modelSelection 包含未知字段 {key}"));
        }
    }
    for key in ["providerId", "modelId"] {
        let text = object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| format!("modelSelection.{key} 必须是非空字符串"))?;
        let _ = text;
    }
    if let Some(options) = object.get("options") {
        let options = options
            .as_object()
            .ok_or_else(|| "modelSelection.options 必须是对象".to_owned())?;
        for key in options.keys() {
            if key != "reasoningLevel" {
                return Err(format!("modelSelection.options 包含未知字段 {key}"));
            }
        }
        if let Some(level) = options.get("reasoningLevel") {
            let valid = level
                .as_str()
                .map(str::trim)
                .is_some_and(|text| !text.is_empty());
            if !valid {
                return Err("modelSelection.options.reasoningLevel 必须是非空字符串".to_owned());
            }
        }
    }
    Ok(())
}

pub fn validate_mode(mode: &str) -> Result<(), String> {
    if VALID_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(format!("Invalid automation mode: {mode}"))
    }
}

pub fn normalize_mode_for_read(mode: Option<&str>) -> Option<String> {
    mode.map(str::trim)
        .filter(|mode| VALID_MODES.contains(mode))
        .map(str::to_owned)
}

pub fn validate_bot_delivery_target(value: &Value) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or_else(|| "botDeliveryTarget 必须是对象".to_owned())?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "provider" | "botId" | "providerUserId" | "chatType" | "threadId" | "rootMessageId"
        ) {
            return Err(format!("botDeliveryTarget 包含未知字段 {key}"));
        }
    }
    match object.get("provider").and_then(Value::as_str) {
        Some("feishu" | "lark" | "weixin") => {}
        _ => return Err("botDeliveryTarget.provider 不受支持".to_owned()),
    }
    for key in ["botId", "providerUserId"] {
        let valid = object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|text| !text.is_empty());
        if !valid {
            return Err(format!("botDeliveryTarget.{key} 必须是非空字符串"));
        }
    }
    match object.get("chatType").and_then(Value::as_str) {
        Some("private" | "group") => {}
        _ => return Err("botDeliveryTarget.chatType 不受支持".to_owned()),
    }
    for key in ["threadId", "rootMessageId"] {
        if let Some(option) = object.get(key)
            && !option.as_str().is_some_and(|text| !text.is_empty())
        {
            return Err(format!("botDeliveryTarget.{key} 必须是非空字符串"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct AutomationCreateParams {
    pub title: String,
    pub cron_expr: String,
    pub relative_delay_minutes: Option<i64>,
    pub prompt: String,
    pub model_selection: Option<Value>,
    pub mode: Option<String>,
    pub target_task_id: Option<String>,
    pub bot_delivery_target: Option<Value>,
    pub recurring: Option<bool>,
    pub max_runs: Option<i64>,
    pub interval_unit: Option<ScheduleUnit>,
    pub interval: Option<i64>,
    // 管理面 / 反向请求上下文注入
    pub workspace_path: String,
    pub workspace_identity: Option<String>,
    pub project_id: Option<String>,
    pub host_id: Option<String>,
    pub additional_directories: Vec<String>,
    pub end_at: Option<i64>,
    pub schedule_rule: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaxRunsPatch {
    #[default]
    Keep,
    Clear,
    Set(i64),
}

#[derive(Debug, Clone, Default)]
pub struct AutomationUpdateParams {
    pub title: Option<String>,
    pub cron_expr: Option<String>,
    pub prompt: Option<String>,
    pub model_selection: Option<Option<Value>>,
    pub mode: Option<Option<String>>,
    pub recurring: Option<bool>,
    pub max_runs: MaxRunsPatch,
    pub end_at: Option<Option<i64>>,
    pub schedule_rule: Option<Option<Value>>,
    pub interval_unit: Option<ScheduleUnit>,
    pub interval: Option<i64>,
    pub schedule_edited_by_user: Option<bool>,
}

impl AutomationUpdateParams {
    pub fn has_any_field(&self) -> bool {
        self.title.is_some()
            || self.cron_expr.is_some()
            || self.prompt.is_some()
            || self.model_selection.is_some()
            || self.mode.is_some()
            || self.recurring.is_some()
            || self.max_runs != MaxRunsPatch::Keep
            || self.end_at.is_some()
            || self.schedule_rule.is_some()
            || self.interval_unit.is_some()
            || self.interval.is_some()
    }
}

fn reject_unknown_fields(
    object: &Map<String, Value>,
    allowed: &[&str],
    label: &str,
) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{label}包含未知字段 {key}"));
        }
    }
    Ok(())
}

fn non_empty_string(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
        Some(_) => Err(format!("{key} 必须是非空字符串")),
    }
}

fn optional_string(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("{key} 必须是字符串")),
    }
}

fn optional_positive_i64(object: &Map<String, Value>, key: &str) -> Result<Option<i64>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => {
            let number = value.as_i64().ok_or_else(|| format!("{key} 必须是整数"))?;
            if number < 1 {
                return Err(format!("{key} 必须是正整数"));
            }
            Ok(Some(number))
        }
    }
}

/// 解析反向请求 `automation/create` 的严格协议参数（workspace 等由 Host 注入）。
pub fn parse_create_protocol_params(params: &Value) -> Result<AutomationCreateParams, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "params 必须是对象".to_owned())?;
    reject_unknown_fields(
        object,
        &[
            "title",
            "cronExpr",
            "relativeDelayMinutes",
            "prompt",
            "modelSelection",
            "mode",
            "targetTaskId",
            "botDeliveryTarget",
            "recurring",
            "maxRuns",
            "intervalUnit",
            "interval",
        ],
        "",
    )?;
    let cron_expr = non_empty_string(object, "cronExpr")?
        .ok_or_else(|| "cronExpr 必须是非空字符串".to_owned())?;
    let prompt =
        non_empty_string(object, "prompt")?.ok_or_else(|| "prompt 必须是非空字符串".to_owned())?;
    let title = optional_string(object, "title")?.unwrap_or_default();
    let relative_delay_minutes = match optional_positive_i64(object, "relativeDelayMinutes")? {
        Some(value) if value > 525_600 => {
            return Err("relativeDelayMinutes 不能超过 525600".to_owned());
        }
        other => other,
    };
    let model_selection = match object.get("modelSelection") {
        None => None,
        Some(value) => {
            validate_model_selection(value)?;
            Some(value.clone())
        }
    };
    let mode = match object.get("mode") {
        None => None,
        Some(Value::String(mode)) => {
            validate_mode(mode)?;
            Some(mode.clone())
        }
        Some(_) => return Err("mode 必须是字符串".to_owned()),
    };
    let target_task_id = non_empty_string(object, "targetTaskId")?;
    let bot_delivery_target = match object.get("botDeliveryTarget") {
        None => None,
        Some(value) => {
            validate_bot_delivery_target(value)?;
            Some(value.clone())
        }
    };
    let recurring = match object.get("recurring") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err("recurring 必须是布尔值".to_owned()),
    };
    let max_runs = optional_positive_i64(object, "maxRuns")?;
    let interval_unit = match object.get("intervalUnit") {
        None => None,
        Some(Value::String(unit)) => Some(
            ScheduleUnit::parse(unit).ok_or_else(|| format!("intervalUnit 不受支持：{unit}"))?,
        ),
        Some(_) => return Err("intervalUnit 必须是字符串".to_owned()),
    };
    let interval = match object.get("interval") {
        None => None,
        Some(value) => {
            let number = value
                .as_i64()
                .ok_or_else(|| "interval 必须是整数".to_owned())?;
            if !(1..=200).contains(&number) {
                return Err("interval 必须是 1-200 的整数".to_owned());
            }
            Some(number)
        }
    };
    if interval_unit.is_some() != interval.is_some() {
        return Err("intervalUnit 与 interval 必须同时提交或同时省略".to_owned());
    }
    if interval_unit.is_some() && relative_delay_minutes.is_some() {
        return Err("intervalUnit 是周期 carrier，不能与 relativeDelayMinutes 同时提交".to_owned());
    }
    if interval_unit.is_some() && recurring == Some(false) {
        return Err("intervalUnit carrier 必须使用 recurring=true".to_owned());
    }
    if interval_unit.is_some() && max_runs.is_some() {
        return Err("intervalUnit carrier 不能与有限 maxRuns 同时提交".to_owned());
    }
    Ok(AutomationCreateParams {
        title,
        cron_expr,
        relative_delay_minutes,
        prompt,
        model_selection,
        mode,
        target_task_id,
        bot_delivery_target,
        recurring,
        max_runs,
        interval_unit,
        interval,
        ..Default::default()
    })
}

/// 解析反向请求 `automation/update` 的严格协议参数。
pub fn parse_update_protocol_params(params: &Value) -> Result<AutomationUpdateParams, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "params 必须是对象".to_owned())?;
    reject_unknown_fields(
        object,
        &[
            "automationId",
            "title",
            "cronExpr",
            "prompt",
            "recurring",
            "maxRuns",
            "intervalUnit",
            "interval",
        ],
        "",
    )?;
    non_empty_string(object, "automationId")?
        .ok_or_else(|| "automationId 必须是非空字符串".to_owned())?;
    let title = non_empty_string(object, "title")?;
    let cron_expr = non_empty_string(object, "cronExpr")?;
    let prompt = non_empty_string(object, "prompt")?;
    let recurring = match object.get("recurring") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err("recurring 必须是布尔值".to_owned()),
    };
    let max_runs = match object.get("maxRuns") {
        None => MaxRunsPatch::Keep,
        Some(Value::Null) => MaxRunsPatch::Clear,
        Some(value) => {
            let number = value
                .as_i64()
                .ok_or_else(|| "maxRuns 必须是整数".to_owned())?;
            if number < 1 {
                return Err("maxRuns 必须是正整数".to_owned());
            }
            MaxRunsPatch::Set(number)
        }
    };
    let interval_unit = match object.get("intervalUnit") {
        None => None,
        Some(Value::String(unit)) => Some(
            ScheduleUnit::parse(unit).ok_or_else(|| format!("intervalUnit 不受支持：{unit}"))?,
        ),
        Some(_) => return Err("intervalUnit 必须是字符串".to_owned()),
    };
    let interval = match object.get("interval") {
        None => None,
        Some(value) => {
            let number = value
                .as_i64()
                .ok_or_else(|| "interval 必须是整数".to_owned())?;
            if !(1..=200).contains(&number) {
                return Err("interval 必须是 1-200 的整数".to_owned());
            }
            Some(number)
        }
    };
    if interval_unit.is_some() != interval.is_some() {
        return Err("intervalUnit 与 interval 必须同时提交或同时省略".to_owned());
    }
    if max_runs == MaxRunsPatch::Clear && recurring != Some(true) {
        return Err("清空 maxRuns 时必须在同一次更新中设置 recurring=true".to_owned());
    }
    if recurring == Some(true) && matches!(max_runs, MaxRunsPatch::Set(_)) {
        return Err("无限循环任务不能设置有限次数 maxRuns".to_owned());
    }
    if interval_unit.is_some() && recurring == Some(false) {
        return Err("intervalUnit carrier 必须使用 recurring=true".to_owned());
    }
    if interval_unit.is_some() && matches!(max_runs, MaxRunsPatch::Set(_)) {
        return Err("intervalUnit carrier 不能与有限 maxRuns 同时提交".to_owned());
    }
    if interval_unit.is_some() && max_runs == MaxRunsPatch::Clear && recurring != Some(true) {
        return Err(
            "intervalUnit carrier 只允许同时提交 maxRuns=null 与 recurring=true".to_owned(),
        );
    }
    let update = AutomationUpdateParams {
        title,
        cron_expr,
        prompt,
        recurring,
        max_runs,
        interval_unit,
        interval,
        ..Default::default()
    };
    let has_any = update.title.is_some()
        || update.cron_expr.is_some()
        || update.prompt.is_some()
        || update.recurring.is_some()
        || update.max_runs != MaxRunsPatch::Keep
        || update.interval_unit.is_some();
    if !has_any {
        return Err("automation update requires at least one field".to_owned());
    }
    Ok(update)
}

pub fn parse_automation_id(params: &Value, key: &str, label: &str) -> Result<String, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "params 必须是对象".to_owned())?;
    reject_unknown_fields(object, &[key], label)?;
    extract_automation_id(params, key)
}

/// 从已通过完整字段校验的参数里取出必填字符串字段（不检查其它字段）。
pub fn extract_automation_id(params: &Value, key: &str) -> Result<String, String> {
    let object = params
        .as_object()
        .ok_or_else(|| "params 必须是对象".to_owned())?;
    non_empty_string(object, key)?.ok_or_else(|| format!("{key} 必须是非空字符串"))
}

/// runId 契约解析：`automationId:scheduledAt` 或 `automationId:manual:uuid`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRunId {
    pub automation_id: String,
    pub trigger: String,
    pub scheduled_at: Option<i64>,
}

pub fn parse_automation_run_id(run_id: &str) -> Option<ParsedRunId> {
    let separator = run_id.find(':')?;
    if separator == 0 {
        return None;
    }
    let automation_id = &run_id[..separator];
    let rest = &run_id[separator + 1..];
    if let Some(tail) = rest.strip_prefix("manual:") {
        return (!tail.is_empty()).then(|| ParsedRunId {
            automation_id: automation_id.to_owned(),
            trigger: "manual".to_owned(),
            scheduled_at: None,
        });
    }
    let scheduled_at = rest.parse::<i64>().ok()?;
    (scheduled_at > 0).then(|| ParsedRunId {
        automation_id: automation_id.to_owned(),
        trigger: "schedule".to_owned(),
        scheduled_at: Some(scheduled_at),
    })
}

pub fn schedule_run_id(automation_id: &str, scheduled_at: i64) -> String {
    format!("{automation_id}:{scheduled_at}")
}

pub fn manual_run_id(automation_id: &str) -> String {
    format!("{automation_id}:manual:{}", uuid_like_token())
}

/// 轻量 UUID v4 风格标识（不引入第三方 uuid 依赖）。
pub fn uuid_like_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    // 使用 std 的随机 SipHasher 混合时间与计数器，生成 32 位十六进制。
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hash, Hasher};
    let state = RandomState::new();
    let mut first = state.build_hasher();
    now.hash(&mut first);
    sequence.hash(&mut first);
    let high = first.finish();
    let mut second = state.build_hasher();
    high.hash(&mut second);
    SystemTime::now().hash(&mut second);
    let low = second.finish();
    format!("{high:016x}{low:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_protocol_create_and_refines_carrier_rules() {
        let create = parse_create_protocol_params(&json!({
            "cronExpr": "0 9 * * *",
            "prompt": "日报",
            "recurring": true,
            "title": "日报"
        }))
        .expect("create");
        assert_eq!(create.cron_expr, "0 9 * * *");
        assert_eq!(create.recurring, Some(true));

        assert!(
            parse_create_protocol_params(&json!({
                "cronExpr": "* * * * *", "prompt": "x", "intervalUnit": "hourly"
            }))
            .is_err()
        );
        assert!(
            parse_create_protocol_params(&json!({
                "cronExpr": "* * * * *", "prompt": "x", "intervalUnit": "hourly",
                "interval": 50, "maxRuns": 2
            }))
            .is_err()
        );
        assert!(
            parse_create_protocol_params(&json!({
                "cronExpr": "* * * * *", "prompt": "x", "unknown": true
            }))
            .is_err()
        );
    }

    #[test]
    fn parses_protocol_update_max_runs_shapes() {
        let update = parse_update_protocol_params(&json!({
            "automationId": "automation-1",
            "recurring": true,
            "maxRuns": null
        }))
        .expect("update");
        assert_eq!(update.max_runs, MaxRunsPatch::Clear);
        assert_eq!(update.recurring, Some(true));
        assert!(
            parse_update_protocol_params(&json!({
                "automationId": "automation-1", "maxRuns": null
            }))
            .is_err()
        );
        assert!(
            parse_update_protocol_params(&json!({
                "automationId": "automation-1", "recurring": true, "maxRuns": 3
            }))
            .is_err()
        );
        assert!(
            parse_update_protocol_params(&json!({
                "automationId": "automation-1"
            }))
            .is_err()
        );
    }

    #[test]
    fn model_selection_and_run_id_contracts() {
        let selection = parse_model_selection_display("nibi-agent/GLM-5.4$high")
            .expect("selection")
            .unwrap();
        assert_eq!(selection["providerId"], "nibi-agent");
        assert_eq!(selection["options"]["reasoningLevel"], "high");
        assert_eq!(
            format_model_selection(Some(&selection)),
            "nibi-agent/GLM-5.4$high"
        );
        assert!(parse_model_selection_display("bad").is_err());

        let parsed = parse_automation_run_id("automation-1:1700000000000").expect("schedule");
        assert_eq!(parsed.trigger, "schedule");
        assert_eq!(parsed.scheduled_at, Some(1_700_000_000_000));
        let parsed = parse_automation_run_id("automation-1:manual:abc").expect("manual");
        assert_eq!(parsed.trigger, "manual");
        assert_eq!(parsed.scheduled_at, None);
        assert!(parse_automation_run_id("automation-1:manual:").is_none());
        assert!(parse_automation_run_id("automation-1:0").is_none());
        assert!(parse_automation_run_id("bad").is_none());
    }
}
