//! 调度规则（`scheduleRule`）与 cron 的领域计算/校验。
//!
//! 口径对齐旧桌面 `automationCron.ts` / `automationCronValidation.ts`：
//! - 全部使用本地日历时间；cron 与 scheduleRule 都可作为权威来源，有 rule 时 rule 优先；
//! - `anchorAt` 是固定 epoch 毫秒锚点，minute/hourly 从锚点推进，避免墙钟对齐与晚派发漂移；
//! - 一次性固定日历 cron 刚错过目标分钟（<60s）立即补跑，超过 1 分钟且在 30 分钟窗口内拒绝创建；
//! - interval carrier 支持 1..200 的长间隔（cron 无法直接表达 50 小时/40 天/13 个月）。

use serde_json::{Map, Value, json};

use super::calendar::{
    add_days, add_months, days_in_month, local_date_time, local_to_epoch_ms, weekday_for,
};
use super::cron::{CronExpr, fixed_calendar_cron, infer_minute_interval_schedule_rule};

pub const MAX_MONTHLY_SCHEDULE_INTERVAL: i64 = 1_200;
pub const MAX_INTERVAL_CARRIER: i64 = 200;
pub const ONE_SHOT_MISSED_RUN_GRACE_MS: i64 = 60_000;
pub const ONE_SHOT_STALE_TARGET_WINDOW_MS: i64 = 30 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScheduleUnit {
    Minute,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl ScheduleUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Hourly => "hourly",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "minute" => Some(Self::Minute),
            "hourly" => Some(Self::Hourly),
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            "yearly" => Some(Self::Yearly),
            _ => None,
        }
    }

    pub const ALL: [Self; 6] = [
        Self::Minute,
        Self::Hourly,
        Self::Daily,
        Self::Weekly,
        Self::Monthly,
        Self::Yearly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Minute => "分钟",
            Self::Hourly => "小时",
            Self::Daily => "天",
            Self::Weekly => "周",
            Self::Monthly => "月",
            Self::Yearly => "年",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRule {
    pub unit: ScheduleUnit,
    pub interval: i64,
    pub hour: u32,
    pub minute: u32,
    pub anchor_at: i64,
    pub weekdays: Option<Vec<u32>>,
    pub month_days: Option<Vec<u32>>,
    pub months: Option<Vec<u32>>,
    pub monthly_mode: Option<String>,
}

fn invalid_rule(message: impl Into<String>) -> String {
    format!("非法的定时任务调度规则：{}", message.into())
}

fn parse_optional_u32_array(
    value: Option<&Value>,
    field: &str,
) -> Result<Option<Vec<u32>>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let array = value
        .as_array()
        .ok_or_else(|| invalid_rule(format!("{field} 必须是数组")))?;
    let mut values = Vec::with_capacity(array.len());
    for item in array {
        let number = item
            .as_u64()
            .and_then(|number| u32::try_from(number).ok())
            .ok_or_else(|| invalid_rule(format!("{field} 必须是整数数组")))?;
        values.push(number);
    }
    Ok(Some(values))
}

impl ScheduleRule {
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or_else(|| invalid_rule("规则必须是对象"))?;
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "unit"
                    | "interval"
                    | "hour"
                    | "minute"
                    | "anchorAt"
                    | "weekdays"
                    | "monthDays"
                    | "months"
                    | "monthlyMode"
            ) {
                return Err(invalid_rule(format!("未知字段 {key}")));
            }
        }
        let unit_raw = object
            .get("unit")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_rule("unit 不受支持"))?;
        let unit = ScheduleUnit::parse(unit_raw).ok_or_else(|| invalid_rule("unit 不受支持"))?;
        let interval = object
            .get("interval")
            .and_then(Value::as_i64)
            .ok_or_else(|| invalid_rule("interval 必须是正整数"))?;
        let hour = object
            .get("hour")
            .and_then(Value::as_i64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| invalid_rule("hour 必须是 0-23 的整数"))?;
        let minute = object
            .get("minute")
            .and_then(Value::as_i64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| invalid_rule("minute 必须是 0-59 的整数"))?;
        let anchor_at = object
            .get("anchorAt")
            .and_then(Value::as_i64)
            .ok_or_else(|| invalid_rule("anchorAt 必须是时间戳"))?;
        let weekly_mode = object
            .get("monthlyMode")
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid_rule("monthlyMode 不受支持"))
            })
            .transpose()?;
        let rule = Self {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: parse_optional_u32_array(object.get("weekdays"), "weekdays")?,
            month_days: parse_optional_u32_array(object.get("monthDays"), "monthDays")?,
            months: parse_optional_u32_array(object.get("months"), "months")?,
            monthly_mode: weekly_mode,
        };
        rule.validate()?;
        Ok(rule)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.interval < 1 {
            return Err(invalid_rule("interval 必须是正整数"));
        }
        if self.unit == ScheduleUnit::Monthly && self.interval > MAX_MONTHLY_SCHEDULE_INTERVAL {
            return Err(invalid_rule(format!(
                "monthly interval 不能超过 {MAX_MONTHLY_SCHEDULE_INTERVAL}"
            )));
        }
        if self.hour > 23 {
            return Err(invalid_rule("hour 必须是 0-23 的整数"));
        }
        if self.minute > 59 {
            return Err(invalid_rule("minute 必须是 0-59 的整数"));
        }
        if let Some(mode) = &self.monthly_mode
            && mode != "date"
            && mode != "weekday"
        {
            return Err(invalid_rule("monthlyMode 不受支持"));
        }
        let valid_range = |values: &Option<Vec<u32>>, min: u32, max: u32| {
            values.as_ref().is_some_and(|items| {
                !items.is_empty() && items.iter().all(|v| (min..=max).contains(v))
            })
        };
        if self.weekdays.is_some() && !valid_range(&self.weekdays, 0, 6) {
            return Err(invalid_rule("weekdays 必须是 0-6 的非空整数数组"));
        }
        if self.unit == ScheduleUnit::Weekly && !valid_range(&self.weekdays, 0, 6) {
            return Err(invalid_rule("weekly 规则必须包含有效的 weekdays"));
        }
        if self.unit == ScheduleUnit::Monthly {
            if self.monthly_mode.as_deref() == Some("weekday") {
                if !valid_range(&self.weekdays, 0, 6) {
                    return Err(invalid_rule("monthly weekday 规则必须包含有效的 weekdays"));
                }
            } else if !valid_range(&self.month_days, 1, 31) {
                return Err(invalid_rule("monthly date 规则必须包含有效的 monthDays"));
            }
        }
        if self.months.is_some() && !valid_range(&self.months, 1, 12) {
            return Err(invalid_rule("months 必须是 1-12 的非空整数数组"));
        }
        if self.month_days.is_some() && !valid_range(&self.month_days, 1, 31) {
            return Err(invalid_rule("monthDays 必须是 1-31 的非空整数数组"));
        }
        Ok(())
    }

    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("unit".to_owned(), json!(self.unit.as_str()));
        object.insert("interval".to_owned(), json!(self.interval));
        object.insert("hour".to_owned(), json!(self.hour));
        object.insert("minute".to_owned(), json!(self.minute));
        object.insert("anchorAt".to_owned(), json!(self.anchor_at));
        if let Some(weekdays) = &self.weekdays {
            object.insert("weekdays".to_owned(), json!(weekdays));
        }
        if let Some(month_days) = &self.month_days {
            object.insert("monthDays".to_owned(), json!(month_days));
        }
        if let Some(months) = &self.months {
            object.insert("months".to_owned(), json!(months));
        }
        if let Some(mode) = &self.monthly_mode {
            object.insert("monthlyMode".to_owned(), json!(mode));
        }
        Value::Object(object)
    }

    /// 规则定义是否相同（忽略 anchorAt），用于编辑其它字段时保留旧锚点。
    pub fn same_definition(&self, other: &Self) -> bool {
        fn normalized(values: &Option<Vec<u32>>) -> Option<Vec<u32>> {
            values.as_ref().map(|items| {
                let mut sorted = items.clone();
                sorted.sort_unstable();
                sorted
            })
        }
        self.unit == other.unit
            && self.interval == other.interval
            && self.hour == other.hour
            && self.minute == other.minute
            && normalized(&self.weekdays) == normalized(&other.weekdays)
            && normalized(&self.month_days) == normalized(&other.month_days)
            && normalized(&self.months) == normalized(&other.months)
            && self.monthly_mode == other.monthly_mode
    }

    pub fn summary(&self) -> String {
        match self.unit {
            ScheduleUnit::Minute => format!("每 {} 分钟", self.interval),
            ScheduleUnit::Hourly => format!("每 {} 小时（第 {} 分）", self.interval, self.minute),
            ScheduleUnit::Daily => {
                format!(
                    "每 {} 天 {:02}:{:02}",
                    self.interval, self.hour, self.minute
                )
            }
            ScheduleUnit::Weekly => {
                let days = self
                    .weekdays
                    .clone()
                    .unwrap_or_else(|| vec![1])
                    .into_iter()
                    .map(weekday_label)
                    .collect::<Vec<_>>()
                    .join("、");
                format!(
                    "每 {} 周 · {} {:02}:{:02}",
                    self.interval, days, self.hour, self.minute
                )
            }
            ScheduleUnit::Monthly => {
                if self.monthly_mode.as_deref() == Some("weekday") {
                    let weekday = self
                        .weekdays
                        .as_ref()
                        .and_then(|items| items.first())
                        .copied()
                        .unwrap_or(1);
                    format!(
                        "每 {} 月第 1 个{} {:02}:{:02}",
                        self.interval,
                        weekday_label(weekday),
                        self.hour,
                        self.minute
                    )
                } else {
                    let days = self
                        .month_days
                        .clone()
                        .unwrap_or_else(|| vec![1])
                        .into_iter()
                        .map(|day| day.to_string())
                        .collect::<Vec<_>>()
                        .join("、");
                    format!(
                        "每 {} 月 {} 日 {:02}:{:02}",
                        self.interval, days, self.hour, self.minute
                    )
                }
            }
            ScheduleUnit::Yearly => {
                let month = self
                    .months
                    .as_ref()
                    .and_then(|months| months.first())
                    .copied()
                    .unwrap_or(1);
                let day = self
                    .month_days
                    .as_ref()
                    .and_then(|days| days.first())
                    .copied()
                    .unwrap_or(1);
                format!(
                    "每 {} 年 {} 月 {} 日 {:02}:{:02}",
                    self.interval, month, day, self.hour, self.minute
                )
            }
        }
    }
}

pub fn weekday_label(weekday: u32) -> &'static str {
    match weekday {
        0 => "周日",
        1 => "周一",
        2 => "周二",
        3 => "周三",
        4 => "周四",
        5 => "周五",
        6 => "周六",
        _ => "未知",
    }
}

fn add_i64_saturated(left: i64, right: i64) -> Option<i64> {
    left.checked_add(right)
}

fn candidate_at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Option<i64> {
    local_to_epoch_ms(year, month, day, hour, minute, 0)
}

pub fn compute_schedule_rule_next_run_at(rule: &ScheduleRule, from: i64) -> Option<i64> {
    let interval = rule.interval.max(1);
    let anchor = local_date_time(rule.anchor_at)?;
    match rule.unit {
        ScheduleUnit::Minute => {
            let step = interval.checked_mul(60_000)?;
            let delta = from.checked_sub(rule.anchor_at)?;
            let steps = (delta.div_euclid(step) + 1).max(1);
            rule.anchor_at.checked_add(steps.checked_mul(step)?)
        }
        ScheduleUnit::Hourly => {
            let base = candidate_at(
                anchor.year,
                anchor.month,
                anchor.day,
                anchor.hour,
                rule.minute,
            )
            .or_else(|| {
                // DST 缺口等无法直接构造时按锚点分钟对齐回退。
                let anchor_minute_start = rule.anchor_at.div_euclid(60_000) * 60_000;
                add_i64_saturated(
                    anchor_minute_start,
                    (i64::from(rule.minute) - i64::from(anchor.minute)) * 60_000,
                )
            })?;
            let step = interval.checked_mul(3_600_000)?;
            let delta = from.checked_sub(base)?;
            let steps = (delta.div_euclid(step) + 1).max(0);
            base.checked_add(steps.checked_mul(step)?)
        }
        ScheduleUnit::Daily => {
            for index in 0..36_600_i64 {
                let (year, month, day) =
                    add_days(anchor.year, anchor.month, anchor.day, index * interval);
                if let Some(candidate) = candidate_at(year, month, day, rule.hour, rule.minute)
                    && candidate > from
                {
                    return Some(candidate);
                }
            }
            None
        }
        ScheduleUnit::Weekly => {
            let anchor_days_offset = (anchor.weekday + 6) % 7;
            let (anchor_monday_y, anchor_monday_m, anchor_monday_d) = add_days(
                anchor.year,
                anchor.month,
                anchor.day,
                -i64::from(anchor_days_offset),
            );
            let mut weekdays = rule.weekdays.clone().unwrap_or_else(|| vec![1]);
            weekdays.sort_unstable();
            weekdays.dedup();
            let mut week = 0_i64;
            while week < 5_220 {
                for weekday in &weekdays {
                    let day_offset = i64::from((weekday + 6) % 7);
                    let (year, month, day) = add_days(
                        anchor_monday_y,
                        anchor_monday_m,
                        anchor_monday_d,
                        week * 7 + day_offset,
                    );
                    if let Some(candidate) = candidate_at(year, month, day, rule.hour, rule.minute)
                        && candidate > from
                    {
                        return Some(candidate);
                    }
                }
                week += interval;
            }
            None
        }
        ScheduleUnit::Monthly => {
            let mut offset = 0_i64;
            while offset <= MAX_MONTHLY_SCHEDULE_INTERVAL {
                let (year, month) = add_months(anchor.year, anchor.month, offset);
                let month_days = if rule.monthly_mode.as_deref() == Some("weekday") {
                    let target_weekday = rule
                        .weekdays
                        .as_ref()
                        .and_then(|days| days.first())
                        .copied()
                        .unwrap_or(1);
                    let first_weekday = weekday_for(year, month, 1);
                    vec![1 + ((target_weekday + 7 - first_weekday) % 7)]
                } else {
                    let mut days = rule.month_days.clone().unwrap_or_else(|| vec![1]);
                    days.sort_unstable();
                    days.dedup();
                    let limit = days_in_month(year, month);
                    days.into_iter().filter(|day| *day <= limit).collect()
                };
                for day in month_days {
                    if let Some(candidate) = candidate_at(year, month, day, rule.hour, rule.minute)
                        && candidate > from
                    {
                        return Some(candidate);
                    }
                }
                offset += interval;
            }
            None
        }
        ScheduleUnit::Yearly => {
            let target_month = rule
                .months
                .as_ref()
                .and_then(|months| months.first())
                .copied()
                .unwrap_or(anchor.month);
            let target_day = rule
                .month_days
                .as_ref()
                .and_then(|days| days.first())
                .copied()
                .unwrap_or(anchor.day);
            let mut offset = 0_i64;
            while offset < 400 {
                let year = anchor.year.saturating_add(offset as i32);
                if (1..=12).contains(&target_month)
                    && target_day >= 1
                    && target_day <= days_in_month(year, target_month)
                    && let Some(candidate) =
                        candidate_at(year, target_month, target_day, rule.hour, rule.minute)
                    && candidate > from
                {
                    return Some(candidate);
                }
                offset += interval;
            }
            None
        }
    }
}

pub fn compute_automation_next_run_at(
    cron_expr: &str,
    schedule_rule: Option<&ScheduleRule>,
    from: i64,
) -> Result<Option<i64>, String> {
    if let Some(rule) = schedule_rule {
        return Ok(compute_schedule_rule_next_run_at(rule, from));
    }
    let cron = CronExpr::parse(cron_expr)?;
    Ok(cron.next_after(from))
}

pub fn build_relative_delay_schedule(
    delay_minutes: i64,
    from: i64,
) -> Result<(String, ScheduleRule), String> {
    let target_ms = from
        .checked_add(
            delay_minutes
                .checked_mul(60_000)
                .ok_or_else(|| "delayMinutes 过大".to_owned())?,
        )
        .ok_or_else(|| "delayMinutes 过大".to_owned())?;
    let target = local_date_time(target_ms).ok_or_else(|| "无法解析本地时间".to_owned())?;
    Ok((
        format!(
            "{} {} {} {} *",
            target.minute, target.hour, target.day, target.month
        ),
        ScheduleRule {
            unit: ScheduleUnit::Minute,
            interval: delay_minutes,
            hour: target.hour,
            minute: target.minute,
            anchor_at: from,
            weekdays: None,
            month_days: None,
            months: None,
            monthly_mode: None,
        },
    ))
}

pub fn compute_initial_automation_next_run_at(
    cron_expr: &str,
    recurring: bool,
    schedule_rule: Option<&ScheduleRule>,
    from: i64,
) -> Result<Option<i64>, String> {
    let next_run_at = compute_automation_next_run_at(cron_expr, schedule_rule, from)?;
    if recurring || schedule_rule.is_some() || !fixed_calendar_cron(cron_expr) {
        return Ok(next_run_at);
    }
    let cron = CronExpr::parse(cron_expr)?;
    let previous_run = cron.previous_before(from);
    let target_age = previous_run.and_then(|previous| {
        if from >= previous && from - previous <= ONE_SHOT_STALE_TARGET_WINDOW_MS {
            Some(from - previous)
        } else {
            None
        }
    });
    let rolled = next_run_at.is_none_or(|next| next - from > ONE_SHOT_STALE_TARGET_WINDOW_MS);
    if let Some(age) = target_age
        && rolled
    {
        if age < ONE_SHOT_MISSED_RUN_GRACE_MS {
            return Ok(Some(from));
        }
        let target = previous_run.unwrap_or(from);
        let target_text = local_date_time(target)
            .map(|value| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    value.year, value.month, value.day, value.hour, value.minute
                )
            })
            .unwrap_or_else(|| target.to_string());
        return Err(format!(
            "一次性定时任务的目标时间（{target_text}）已过去；相对时间请使用 delayMinutes，绝对时间请确认未来时刻后重试"
        ));
    }
    Ok(next_run_at)
}

pub fn is_one_shot_automation(recurring: bool, max_runs: Option<i64>) -> bool {
    !recurring && max_runs.unwrap_or(1) <= 1
}

pub fn infer_minute_interval_rule(cron_expr: &str, anchor_at: i64) -> Option<ScheduleRule> {
    let (interval, hour, minute) = infer_minute_interval_schedule_rule(cron_expr, anchor_at)?;
    Some(ScheduleRule {
        unit: ScheduleUnit::Minute,
        interval: i64::from(interval),
        hour,
        minute,
        anchor_at,
        weekdays: None,
        month_days: None,
        months: None,
        monthly_mode: None,
    })
}

#[derive(Default)]
struct CronFields {
    minute: Option<u32>,
    hour: Option<u32>,
    month_days: Option<Vec<u32>>,
    months: Option<Vec<u32>>,
    weekdays: Option<Vec<u32>>,
}

fn parse_cron_fields(cron_expr: &str) -> CronFields {
    let parts: Vec<&str> = cron_expr.split_whitespace().collect();
    if parts.len() < 5 {
        return CronFields::default();
    }
    let parse_single = |token: &str| -> Option<u32> {
        if token == "*" || token == "?" {
            return None;
        }
        token.parse::<u32>().ok()
    };
    let parse_list = |token: &str| -> Option<Vec<u32>> {
        if token == "*" || token == "?" {
            return None;
        }
        let values: Vec<u32> = token
            .split(',')
            .filter_map(|piece| piece.parse::<u32>().ok())
            .collect();
        (!values.is_empty()).then_some(values)
    };
    CronFields {
        minute: parse_single(parts[0]),
        hour: parse_single(parts[1]),
        month_days: parse_list(parts[2]),
        months: parse_list(parts[3]),
        weekdays: parse_list(parts[4]),
    }
}

pub fn build_interval_schedule_rule(
    unit: ScheduleUnit,
    interval: i64,
    cron_expr: &str,
    anchor_at: i64,
) -> Result<ScheduleRule, String> {
    if !(1..=MAX_INTERVAL_CARRIER).contains(&interval) {
        return Err(format!(
            "非法的自定义重复入参：interval 必须是 1-{MAX_INTERVAL_CARRIER} 的整数"
        ));
    }
    let anchor = local_date_time(anchor_at).ok_or_else(|| "无法解析锚点时间".to_owned())?;
    let fields = parse_cron_fields(cron_expr);
    let minute = fields.minute.unwrap_or(anchor.minute);
    let hour = fields.hour.unwrap_or(anchor.hour);
    let month_days = fields.month_days.unwrap_or_else(|| vec![anchor.day]);
    let months = fields.months.unwrap_or_else(|| vec![anchor.month]);
    let weekdays = fields.weekdays.unwrap_or_else(|| vec![1]);
    let rule = match unit {
        ScheduleUnit::Minute => ScheduleRule {
            unit,
            interval,
            hour: anchor.hour,
            minute: anchor.minute,
            anchor_at,
            weekdays: None,
            month_days: None,
            months: None,
            monthly_mode: None,
        },
        ScheduleUnit::Hourly => ScheduleRule {
            unit,
            interval,
            hour: 0,
            minute,
            anchor_at,
            weekdays: None,
            month_days: None,
            months: None,
            monthly_mode: None,
        },
        ScheduleUnit::Daily => ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: None,
            month_days: None,
            months: None,
            monthly_mode: None,
        },
        ScheduleUnit::Weekly => ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: Some(weekdays),
            month_days: None,
            months: None,
            monthly_mode: None,
        },
        ScheduleUnit::Monthly => ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: None,
            month_days: Some(month_days),
            months: None,
            monthly_mode: Some("date".to_owned()),
        },
        ScheduleUnit::Yearly => ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: None,
            month_days: Some(month_days),
            months: Some(months),
            monthly_mode: None,
        },
    };
    rule.validate()?;
    Ok(rule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::calendar::local_to_epoch_ms;

    fn ms(y: i32, m: u32, d: u32, h: u32, min: u32, sec: u32) -> i64 {
        local_to_epoch_ms(y, m, d, h, min, sec).expect("local time")
    }

    fn rule(
        unit: ScheduleUnit,
        interval: i64,
        hour: u32,
        minute: u32,
        anchor_at: i64,
    ) -> ScheduleRule {
        ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at,
            weekdays: None,
            month_days: None,
            months: None,
            monthly_mode: None,
        }
    }

    #[test]
    fn one_shot_classification_and_relative_delay() {
        assert!(is_one_shot_automation(false, None));
        assert!(is_one_shot_automation(false, Some(1)));
        assert!(!is_one_shot_automation(false, Some(3)));
        assert!(!is_one_shot_automation(true, None));

        let from = ms(2026, 7, 28, 14, 44, 28);
        let (cron, schedule) = build_relative_delay_schedule(3, from).expect("schedule");
        assert_eq!(cron, "47 14 28 7 *");
        assert_eq!(schedule.unit, ScheduleUnit::Minute);
        assert_eq!(schedule.interval, 3);
        assert_eq!(schedule.anchor_at, from);
        assert_eq!(
            compute_schedule_rule_next_run_at(&schedule, from),
            Some(from + 3 * 60_000)
        );
    }

    #[test]
    fn one_shot_fixed_calendar_grace_and_stale_window() {
        let from = ms(2026, 7, 16, 17, 31, 30);
        assert_eq!(
            compute_initial_automation_next_run_at("31 17 16 7 *", false, None, from),
            Ok(Some(from))
        );
        let stale = ms(2026, 7, 28, 14, 38, 53);
        let error = compute_initial_automation_next_run_at("34 14 28 7 *", false, None, stale)
            .expect_err("stale one-shot");
        assert!(error.contains("一次性定时任务的目标时间"));
        let exact_minute = ms(2026, 7, 28, 14, 35, 0);
        assert!(
            compute_initial_automation_next_run_at("34 14 28 7 *", false, None, exact_minute)
                .is_err()
        );

        let from = ms(2026, 7, 16, 17, 31, 30);
        assert_eq!(
            compute_initial_automation_next_run_at("31 17 16 7 *", true, None, from),
            Ok(Some(ms(2027, 7, 16, 17, 31, 0)))
        );
        assert_eq!(
            compute_initial_automation_next_run_at("32 17 16 7 *", false, None, from),
            Ok(Some(ms(2026, 7, 16, 17, 32, 0)))
        );
        let after_month = ms(2026, 8, 16, 12, 0, 0);
        assert_eq!(
            compute_initial_automation_next_run_at("31 17 16 7 *", false, None, after_month),
            Ok(Some(ms(2027, 7, 16, 17, 31, 0)))
        );
    }

    #[test]
    fn schedule_rule_advances_from_anchor_and_handles_calendars() {
        let anchor = ms(2026, 7, 4, 18, 38, 0);
        let hourly = rule(ScheduleUnit::Hourly, 31, 0, 49, anchor);
        let first = compute_schedule_rule_next_run_at(&hourly, anchor).expect("first");
        assert_eq!(first, ms(2026, 7, 4, 18, 49, 0));
        assert_eq!(
            compute_schedule_rule_next_run_at(&hourly, first),
            Some(ms(2026, 7, 6, 1, 49, 0))
        );

        let weekly_anchor = ms(2024, 1, 1, 8, 0, 0);
        let mut weekly = rule(ScheduleUnit::Weekly, 2, 9, 0, weekly_anchor);
        weekly.weekdays = Some(vec![2]);
        assert_eq!(
            compute_schedule_rule_next_run_at(&weekly, ms(2024, 1, 2, 10, 0, 0)),
            Some(ms(2024, 1, 16, 9, 0, 0))
        );

        let minute_anchor = ms(2026, 6, 20, 11, 46, 15);
        let inferred = infer_minute_interval_rule("*/10 * * * *", minute_anchor).expect("rule");
        assert_eq!(inferred.interval, 10);
        assert_eq!(
            compute_schedule_rule_next_run_at(&inferred, minute_anchor),
            Some(ms(2026, 6, 20, 11, 56, 15))
        );
        assert_eq!(
            compute_schedule_rule_next_run_at(&inferred, ms(2026, 6, 20, 11, 57, 0)),
            Some(ms(2026, 6, 20, 12, 6, 15))
        );

        let yearly_anchor = ms(2026, 6, 12, 8, 0, 0);
        let mut yearly = rule(ScheduleUnit::Yearly, 2, 9, 30, yearly_anchor);
        yearly.month_days = Some(vec![12]);
        assert_eq!(
            compute_schedule_rule_next_run_at(&yearly, ms(2026, 6, 13, 0, 0, 0)),
            Some(ms(2028, 6, 12, 9, 30, 0))
        );

        let monthly_anchor = ms(2026, 1, 1, 10, 0, 0);
        let mut monthly = rule(ScheduleUnit::Monthly, 1200, 9, 0, monthly_anchor);
        monthly.month_days = Some(vec![1]);
        monthly.monthly_mode = Some("date".to_owned());
        assert_eq!(
            compute_schedule_rule_next_run_at(&monthly, monthly_anchor),
            Some(ms(2126, 1, 1, 9, 0, 0))
        );

        let mut yearly_months = rule(ScheduleUnit::Yearly, 1, 9, 30, yearly_anchor);
        yearly_months.months = Some(vec![3]);
        yearly_months.month_days = Some(vec![5]);
        assert_eq!(
            compute_schedule_rule_next_run_at(&yearly_months, ms(2026, 6, 13, 0, 0, 0)),
            Some(ms(2027, 3, 5, 9, 30, 0))
        );

        let leap_anchor = ms(2025, 1, 1, 8, 0, 0);
        let mut leap = rule(ScheduleUnit::Yearly, 1, 9, 30, leap_anchor);
        leap.months = Some(vec![2]);
        leap.month_days = Some(vec![29]);
        assert_eq!(
            compute_schedule_rule_next_run_at(&leap, ms(2025, 5, 1, 0, 0, 0)),
            Some(ms(2028, 2, 29, 9, 30, 0))
        );
    }

    #[test]
    fn interval_carrier_builds_authoritative_rules_for_all_units() {
        let anchor = ms(2026, 7, 4, 10, 30, 0);

        let hourly = build_interval_schedule_rule(ScheduleUnit::Hourly, 50, "15 * * * *", anchor)
            .expect("hourly");
        assert_eq!(
            (hourly.unit, hourly.interval, hourly.hour, hourly.minute),
            (ScheduleUnit::Hourly, 50, 0, 15)
        );
        assert_eq!(hourly.weekdays, None);
        assert_eq!(
            compute_schedule_rule_next_run_at(&hourly, anchor),
            Some(ms(2026, 7, 4, 10, 15, 0) + 50 * 3_600_000)
        );

        let daily = build_interval_schedule_rule(ScheduleUnit::Daily, 40, "9 9 * * *", anchor)
            .expect("daily");
        assert_eq!((daily.hour, daily.minute), (9, 9));
        assert_eq!(
            compute_schedule_rule_next_run_at(&daily, anchor),
            Some(ms(2026, 8, 13, 9, 9, 0))
        );

        let weekly = build_interval_schedule_rule(ScheduleUnit::Weekly, 8, "0 9 * * 1,3,5", anchor)
            .expect("weekly");
        assert_eq!(weekly.weekdays, Some(vec![1, 3, 5]));

        let monthly = build_interval_schedule_rule(ScheduleUnit::Monthly, 13, "0 9 15 * *", anchor)
            .expect("monthly");
        assert_eq!(monthly.month_days, Some(vec![15]));
        assert_eq!(monthly.monthly_mode.as_deref(), Some("date"));

        let yearly = build_interval_schedule_rule(ScheduleUnit::Yearly, 2, "0 9 15 6 *", anchor)
            .expect("yearly");
        assert_eq!(yearly.months, Some(vec![6]));
        assert_eq!(yearly.month_days, Some(vec![15]));

        let minute = build_interval_schedule_rule(ScheduleUnit::Minute, 90, "* * * * *", anchor)
            .expect("minute");
        assert_eq!((minute.hour, minute.minute), (10, 30));

        let weekly_default =
            build_interval_schedule_rule(ScheduleUnit::Weekly, 5, "* * * * *", anchor)
                .expect("weekly default");
        assert_eq!(weekly_default.weekdays, Some(vec![1]));
        assert_eq!((weekly_default.hour, weekly_default.minute), (10, 30));
        let monthly_default =
            build_interval_schedule_rule(ScheduleUnit::Monthly, 7, "* * * * *", anchor)
                .expect("monthly default");
        assert_eq!(monthly_default.month_days, Some(vec![4]));
        let yearly_default =
            build_interval_schedule_rule(ScheduleUnit::Yearly, 3, "* * * * *", anchor)
                .expect("yearly default");
        assert_eq!(yearly_default.months, Some(vec![7]));
        assert_eq!(yearly_default.month_days, Some(vec![4]));

        assert!(
            build_interval_schedule_rule(ScheduleUnit::Minute, 201, "* * * * *", anchor).is_err()
        );
    }

    #[test]
    fn schedule_rule_json_and_validation_match_contract() {
        let value = json!({
            "unit": "monthly",
            "interval": 13,
            "hour": 9,
            "minute": 0,
            "anchorAt": 1_700_000_000_000_i64,
            "monthDays": [15],
            "monthlyMode": "date"
        });
        let rule = ScheduleRule::from_json(&value).expect("rule");
        assert_eq!(rule.to_json(), value);
        assert!(
            ScheduleRule::from_json(&json!({
                "unit": "weekly", "interval": 1, "hour": 9, "minute": 0, "anchorAt": 0
            }))
            .is_err()
        );
        assert!(
            ScheduleRule::from_json(&json!({
                "unit": "monthly", "interval": 1201, "hour": 9, "minute": 0,
                "anchorAt": 0, "monthDays": [1]
            }))
            .is_err()
        );
        let other_anchor = ScheduleRule {
            anchor_at: 42,
            ..rule.clone()
        };
        assert!(rule.same_definition(&other_anchor));
    }
}
