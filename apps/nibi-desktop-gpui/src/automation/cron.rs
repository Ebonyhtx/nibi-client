//! 五段 cron（minute hour day-of-month month day-of-week）解析与本地时区下次触发计算。
//!
//! 产品只用 cron 做「合法性校验 + 算下一次/上一次触发时间」，调度循环由自动化服务
//! 自己轮询 SQLite；因此这里不需要守护进程式定时器。语法覆盖标准字符（`*`、`?`、
//! 列表、范围、步长、月份/星期缩写、星期 `#nth`），与旧桌面 `croner` 的常用输入一致。

use std::collections::BTreeSet;

use super::calendar::{
    LocalDateTime, add_days, civil_from_days, days_from_civil, days_in_month, local_date_time,
    local_to_epoch_ms, weekday_for,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct FieldMatcher {
    values: Vec<u32>,
    any: bool,
}

impl FieldMatcher {
    fn matches(&self, value: u32) -> bool {
        self.any || self.values.binary_search(&value).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DowMatcher {
    values: Vec<u32>,
    any: bool,
    nth: Option<(u32, u32)>,
}

impl DowMatcher {
    fn matches(&self, date: (i32, u32, u32)) -> bool {
        let (year, month, day) = date;
        let weekday = weekday_for(year, month, day);
        if let Some((target_weekday, nth)) = self.nth {
            if weekday != target_weekday {
                return false;
            }
            let occurrence = (day - 1) / 7 + 1;
            return occurrence == nth && day + 7 > days_in_month(year, month);
        }
        self.any || self.values.binary_search(&weekday).is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpr {
    minute: FieldMatcher,
    hour: FieldMatcher,
    dom: FieldMatcher,
    dom_last: bool,
    month: FieldMatcher,
    dow: DowMatcher,
    dom_star: bool,
    dow_star: bool,
}

fn parse_value(token: &str, names: &[(&str, u32)]) -> Option<u32> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Ok(value) = token.parse::<u32>() {
        return Some(value);
    }
    let upper = token.to_ascii_uppercase();
    names
        .iter()
        .find(|(name, _)| *name == upper)
        .map(|(_, value)| *value)
}

fn parse_field(
    token: &str,
    min: u32,
    max: u32,
    names: &[(&str, u32)],
) -> Result<(FieldMatcher, bool), String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err("cron 字段不能为空".to_owned());
    }
    let wildcard = trimmed == "*" || trimmed == "?";
    if wildcard {
        return Ok((
            FieldMatcher {
                values: Vec::new(),
                any: true,
            },
            true,
        ));
    }
    let mut values = BTreeSet::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("cron 字段包含空项：{token}"));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| format!("cron 步长不是整数：{part}"))?;
                if step == 0 {
                    return Err(format!("cron 步长必须为正数：{part}"));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" || range_part == "?" {
            (min, max)
        } else if let Some((left, right)) = range_part.split_once('-') {
            let start =
                parse_value(left, names).ok_or_else(|| format!("cron 取值无法解析：{part}"))?;
            let end =
                parse_value(right, names).ok_or_else(|| format!("cron 取值无法解析：{part}"))?;
            (start, end)
        } else {
            let value = parse_value(range_part, names)
                .ok_or_else(|| format!("cron 取值无法解析：{part}"))?;
            if part.contains('/') {
                (value, max)
            } else {
                (value, value)
            }
        };
        if start < min || end > max || start > end {
            return Err(format!("cron 取值越界或范围反向：{part}"));
        }
        let mut value = start;
        while value <= end {
            let normalized = if max == 7 && value == 7 { 0 } else { value };
            values.insert(normalized);
            match value.checked_add(step) {
                Some(next) => value = next,
                None => break,
            }
        }
    }
    if values.is_empty() {
        return Err(format!("cron 字段没有有效取值：{token}"));
    }
    Ok((
        FieldMatcher {
            values: values.into_iter().collect(),
            any: false,
        },
        false,
    ))
}

const MONTH_NAMES: &[(&str, u32)] = &[
    ("JAN", 1),
    ("FEB", 2),
    ("MAR", 3),
    ("APR", 4),
    ("MAY", 5),
    ("JUN", 6),
    ("JUL", 7),
    ("AUG", 8),
    ("SEP", 9),
    ("OCT", 10),
    ("NOV", 11),
    ("DEC", 12),
];

const DOW_NAMES: &[(&str, u32)] = &[
    ("SUN", 0),
    ("MON", 1),
    ("TUE", 2),
    ("WED", 3),
    ("THU", 4),
    ("FRI", 5),
    ("SAT", 6),
];

fn parse_dow(token: &str) -> Result<(DowMatcher, bool), String> {
    let trimmed = token.trim();
    let wildcard = trimmed == "*" || trimmed == "?";
    if wildcard {
        return Ok((
            DowMatcher {
                values: Vec::new(),
                any: true,
                nth: None,
            },
            true,
        ));
    }
    if let Some((base, nth_raw)) = trimmed.split_once('#') {
        if base.contains(',') || nth_raw.contains(',') {
            return Err("cron 星期 #nth 不能与列表组合".to_owned());
        }
        let weekday =
            parse_value(base, DOW_NAMES).ok_or_else(|| format!("cron 星期无法解析：{trimmed}"))?;
        if weekday > 7 {
            return Err(format!("cron 星期越界：{trimmed}"));
        }
        let weekday = if weekday == 7 { 0 } else { weekday };
        let nth: u32 = nth_raw
            .parse()
            .map_err(|_| format!("cron 星期序号无法解析：{trimmed}"))?;
        if !(1..=5).contains(&nth) {
            return Err(format!("cron 星期序号必须在 1-5：{trimmed}"));
        }
        return Ok((
            DowMatcher {
                values: Vec::new(),
                any: false,
                nth: Some((weekday, nth)),
            },
            false,
        ));
    }
    let (matcher, _) = parse_field(trimmed, 0, 7, DOW_NAMES)?;
    Ok((
        DowMatcher {
            values: matcher.values,
            any: matcher.any,
            nth: None,
        },
        false,
    ))
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, String> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!("cron 表达式必须为 5 段：{expr}"));
        }
        let (minute, _) = parse_field(fields[0], 0, 59, &[])?;
        let (hour, _) = parse_field(fields[1], 0, 23, &[])?;
        let dom_last = fields[2].trim().eq_ignore_ascii_case("L");
        let (dom, dom_star) = if dom_last {
            (
                FieldMatcher {
                    values: Vec::new(),
                    any: false,
                },
                false,
            )
        } else {
            parse_field(fields[2], 1, 31, &[])?
        };
        let (month, _) = parse_field(fields[3], 1, 12, MONTH_NAMES)?;
        let (dow, dow_star) = parse_dow(fields[4])?;
        Ok(Self {
            minute,
            hour,
            dom,
            dom_last,
            month,
            dow,
            dom_star,
            dow_star,
        })
    }

    fn matches_date(&self, year: i32, month: u32, day: u32) -> bool {
        if !self.month.matches(month) {
            return false;
        }
        let dom_ok = self.dom_last && day == days_in_month(year, month)
            || (self.dom_star || self.dom.matches(day));
        let dow_ok = self.dow.matches((year, month, day));
        if !self.dom_star && !self.dow_star {
            dom_ok || dow_ok
        } else {
            dom_ok && dow_ok
        }
    }

    fn minute_values(&self) -> Vec<u32> {
        if self.minute.any {
            (0..=59).collect()
        } else {
            self.minute.values.clone()
        }
    }

    fn hour_values(&self) -> Vec<u32> {
        if self.hour.any {
            (0..=23).collect()
        } else {
            self.hour.values.clone()
        }
    }

    fn candidate_after(&self, from: i64, start: LocalDateTime) -> Option<i64> {
        let hours = self.hour_values();
        let minutes = self.minute_values();
        let start_days = days_from_civil(start.year, start.month, start.day);
        for offset in 0..3660_i64 {
            let (year, month, day) = civil_from_days(start_days + offset);
            if !self.matches_date(year, month, day) {
                continue;
            }
            for hour in &hours {
                for minute in &minutes {
                    if let Some(candidate) = local_to_epoch_ms(year, month, day, *hour, *minute, 0)
                        && candidate > from
                    {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    fn candidate_before(&self, from: i64, start: LocalDateTime) -> Option<i64> {
        let hours = self.hour_values();
        let minutes = self.minute_values();
        let start_days = days_from_civil(start.year, start.month, start.day);
        for offset in 0..=731_i64 {
            let (year, month, day) = civil_from_days(start_days - offset);
            if !self.matches_date(year, month, day) {
                continue;
            }
            for hour in hours.iter().rev() {
                for minute in minutes.iter().rev() {
                    if let Some(candidate) = local_to_epoch_ms(year, month, day, *hour, *minute, 0)
                        && candidate < from
                    {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    /// 严格晚于 `from` 的下一次触发（本地时区）。
    pub fn next_after(&self, from: i64) -> Option<i64> {
        let local = local_date_time(from)?;
        self.candidate_after(from, local)
    }

    /// 严格早于 `from` 的上一次触发（本地时区）；用于一次性固定日历 cron 的陈旧目标判定。
    pub fn previous_before(&self, from: i64) -> Option<i64> {
        let local = local_date_time(from)?;
        self.candidate_before(from, local)
    }
}

pub fn is_valid_cron_expr(expr: &str) -> bool {
    CronExpr::parse(expr).is_ok()
}

pub fn compute_next_run_at(cron_expr: &str, from: i64) -> Result<Option<i64>, String> {
    let cron = CronExpr::parse(cron_expr)?;
    Ok(cron.next_after(from))
}

pub fn fixed_calendar_cron(expr: &str) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    fields.len() == 5
        && fields[..4]
            .iter()
            .all(|field| !field.is_empty() && field.chars().all(|ch| ch.is_ascii_digit()))
        && fields[4] == "*"
}

/// 把 `*/N` 识别为分钟间隔规则（需要 anchorAt）。
pub fn infer_minute_interval_schedule_rule(expr: &str, anchor_at: i64) -> Option<(u32, u32, u32)> {
    let trimmed = expr.trim();
    let mut parts = trimmed.split_whitespace();
    let first = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if rest != ["*", "*", "*", "*"] {
        return None;
    }
    let interval: u32 = first.strip_prefix("*/")?.parse().ok()?;
    if interval == 0 {
        return None;
    }
    let local = local_date_time(anchor_at)?;
    Some((interval, local.hour, local.minute))
}

pub fn add_days_helper(year: i32, month: u32, day: u32, delta: i64) -> (i32, u32, u32) {
    add_days(year, month, day, delta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::calendar::local_to_epoch_ms;

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> i64 {
        local_to_epoch_ms(y, m, d, h, min, s).expect("local time")
    }

    #[test]
    fn validates_standard_cron_expressions() {
        assert!(is_valid_cron_expr("0 9 * * *"));
        assert!(is_valid_cron_expr("*/5 * * * *"));
        assert!(is_valid_cron_expr("30 18 * * 1,3,5"));
        assert!(is_valid_cron_expr("0 9 * */2 1#1"));
        assert!(is_valid_cron_expr("0 9 1-15/2 JAN-MAR MON-FRI"));
        assert!(!is_valid_cron_expr("not a cron"));
        assert!(!is_valid_cron_expr("99 99 * * *"));
        assert!(!is_valid_cron_expr(""));
        assert!(!is_valid_cron_expr("*/0 * * * *"));
    }

    #[test]
    fn computes_daily_and_every_minute_next_runs() {
        let from = local(2023, 11, 14, 20, 0, 0);
        let next = compute_next_run_at("0 9 * * *", from)
            .expect("valid")
            .expect("next");
        assert!(next > from);
        let parts = local_date_time(next).expect("parts");
        assert_eq!((parts.hour, parts.minute), (9, 0));

        let morning = local(2023, 11, 14, 8, 0, 0);
        let next = compute_next_run_at("0 9 * * *", morning)
            .expect("valid")
            .expect("next");
        assert_eq!(next, local(2023, 11, 14, 9, 0, 0));

        let every_minute = local(2023, 11, 14, 8, 0, 30);
        let next = compute_next_run_at("* * * * *", every_minute)
            .expect("valid")
            .expect("next");
        assert_eq!(next, local(2023, 11, 14, 8, 1, 0));
    }

    #[test]
    fn cron_previous_and_monthly_dates_work() {
        let from = local(2026, 7, 16, 17, 31, 30);
        let prev = CronExpr::parse("31 17 16 7 *")
            .expect("parse")
            .previous_before(from)
            .expect("previous");
        assert_eq!(prev, local(2026, 7, 16, 17, 31, 0));

        let next = compute_next_run_at("31 17 16 7 *", local(2026, 7, 28, 14, 38, 53))
            .expect("valid")
            .expect("next");
        assert_eq!(next, local(2027, 7, 16, 17, 31, 0));
    }
}
