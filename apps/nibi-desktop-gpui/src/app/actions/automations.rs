//! 自动化主视图动作（W2-06）：列表/编辑/历史/Run Now/20 上限/生命周期动作与终态结算。

use crate::app::*;
use crate::automation::service::WorkspaceScope;
use crate::automation::{
    AUTOMATION_CREATE_LIMIT, AUTOMATION_CREATE_LIMIT_ERROR_CODE, AutomationCreateParams,
    AutomationRecord, AutomationUpdateParams, MaxRunsPatch, ScheduleRule, ScheduleUnit,
    format_gmt_offset, is_valid_cron_expr, local_date_time, local_offset_minutes,
    local_to_epoch_ms, parse_model_selection_display,
};
use crate::automation_scheduler::{
    RunNowOutcome, error_from_session_phase, outcome_from_session_phase,
};

const AUTOMATION_CREATE_LIMIT_UI_MESSAGE: &str =
    "最多保留 20 个定时任务（含暂停、完成与失败）；请先删除一个再创建。";

pub(in crate::app) fn automation_now_millis() -> i64 {
    now_millis() as i64
}

pub(in crate::app) fn automation_error_message(error: &str) -> String {
    if error.contains(AUTOMATION_CREATE_LIMIT_ERROR_CODE) {
        AUTOMATION_CREATE_LIMIT_UI_MESSAGE.to_owned()
    } else {
        error.to_owned()
    }
}

pub(in crate::app) fn automation_mode_label(mode: Option<&str>) -> String {
    match mode {
        None => "跟随工作区默认".to_owned(),
        Some(mode) => mode.to_owned(),
    }
}

fn mode_options() -> Vec<Option<String>> {
    let mut modes = vec![None];
    modes.extend(
        crate::automation::VALID_MODES
            .iter()
            .map(|mode| Some((*mode).to_owned())),
    );
    modes
}

pub(in crate::app) fn local_datetime_label(ms: i64) -> String {
    local_date_time(ms)
        .map(|value| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                value.year, value.month, value.day, value.hour, value.minute
            )
        })
        .unwrap_or_else(|| ms.to_string())
}

pub(in crate::app) fn local_date_label(ms: i64) -> String {
    local_date_time(ms)
        .map(|value| format!("{:04}-{:02}-{:02}", value.year, value.month, value.day))
        .unwrap_or_default()
}

pub(in crate::app) fn parse_local_end_of_day(value: &str) -> Result<Option<i64>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
    if parts.len() != 3 {
        return Err("截止日期格式应为 YYYY-MM-DD".to_owned());
    }
    let year: i32 = parts[0]
        .parse()
        .map_err(|_| "截止日期年份不是整数".to_owned())?;
    let month: u32 = parts[1]
        .parse()
        .map_err(|_| "截止日期月份不是整数".to_owned())?;
    let day: u32 = parts[2]
        .parse()
        .map_err(|_| "截止日期日期不是整数".to_owned())?;
    let ms = local_to_epoch_ms(year, month, day, 23, 59, 59)
        .ok_or_else(|| "截止日期不是有效日期".to_owned())?;
    Ok(Some(ms + 999))
}

fn parse_i64_field(value: &str, label: &str) -> Result<i64, String> {
    let trimmed = value.trim();
    trimmed
        .parse::<i64>()
        .map_err(|_| format!("{label}必须是整数"))
}

fn parse_u32_field(value: &str, label: &str) -> Result<u32, String> {
    let trimmed = value.trim();
    trimmed
        .parse::<u32>()
        .map_err(|_| format!("{label}必须是 0 或正整数"))
}

fn parse_u32_list_field(value: &str, label: &str) -> Result<Option<Vec<u32>>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut values = Vec::new();
    for piece in trimmed
        .split(|ch: char| ch == ',' || ch == '，' || ch.is_whitespace())
        .filter(|piece| !piece.is_empty())
    {
        let number: u32 = piece
            .parse()
            .map_err(|_| format!("{label}必须是逗号分隔的整数"))?;
        values.push(number);
    }
    if values.is_empty() {
        return Ok(None);
    }
    Ok(Some(values))
}

fn compat_cron_for_rule(rule: &ScheduleRule) -> String {
    match rule.unit {
        ScheduleUnit::Minute => "* * * * *".to_owned(),
        ScheduleUnit::Hourly => format!("{} * * * *", rule.minute),
        ScheduleUnit::Daily => format!("{} {} * * *", rule.minute, rule.hour),
        ScheduleUnit::Weekly => {
            let weekdays = rule
                .weekdays
                .as_ref()
                .map(|days| {
                    days.iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_else(|| "1".to_owned());
            format!("{} {} * * {}", rule.minute, rule.hour, weekdays)
        }
        ScheduleUnit::Monthly => {
            let day = rule
                .month_days
                .as_ref()
                .and_then(|days| days.first())
                .copied()
                .unwrap_or(1);
            format!("{} {} {} * *", rule.minute, rule.hour, day)
        }
        ScheduleUnit::Yearly => {
            let month = rule
                .months
                .as_ref()
                .and_then(|months| months.first())
                .copied()
                .unwrap_or(1);
            let day = rule
                .month_days
                .as_ref()
                .and_then(|days| days.first())
                .copied()
                .unwrap_or(1);
            format!("{} {} {} {} *", rule.minute, rule.hour, day, month)
        }
    }
}

fn format_list(values: &Option<Vec<u32>>) -> String {
    values
        .as_ref()
        .map(|values| {
            values
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default()
}

fn rule_changed(before: Option<&ScheduleRule>, after: Option<&ScheduleRule>) -> bool {
    match (before, after) {
        (None, None) => false,
        (Some(before), Some(after)) => !before.same_definition(after),
        _ => true,
    }
}

impl NibiDesktopApp {
    fn set_automation_input(
        &self,
        input: &Entity<TextareaState>,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }

    fn reset_automation_form_defaults(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = automation_now_millis();
        let local = local_date_time(now);
        let month = local.map(|value| value.month).unwrap_or(1);
        let day = local.map(|value| value.day).unwrap_or(1);
        self.automation_form_error = None;
        self.automation_form_use_rule = false;
        self.automation_form_unit = ScheduleUnit::Daily;
        self.automation_form_monthly_weekday = false;
        self.automation_form_recurring = true;
        self.automation_form_mode = None;
        self.automation_form_anchor_at = Some(now);
        self.automation_form_initial_cron = String::new();
        self.automation_form_initial_rule = None;
        self.automation_form_target_task_id = None;
        self.automation_form_has_bot_target = false;
        self.automation_editor_history_tab = false;
        self.automation_editor_runs.clear();
        self.automation_runs_error = None;
        let title_input = self.automation_title_input.clone();
        let prompt_input = self.automation_prompt_input.clone();
        let cron_input = self.automation_cron_input.clone();
        let interval_input = self.automation_interval_input.clone();
        let hour_input = self.automation_hour_input.clone();
        let minute_input = self.automation_minute_input.clone();
        let weekdays_input = self.automation_weekdays_input.clone();
        let monthdays_input = self.automation_monthdays_input.clone();
        let months_input = self.automation_months_input.clone();
        let model_input = self.automation_model_input.clone();
        let end_at_input = self.automation_end_at_input.clone();
        let max_runs_input = self.automation_max_runs_input.clone();
        self.set_automation_input(&title_input, "", window, cx);
        self.set_automation_input(&prompt_input, "", window, cx);
        self.set_automation_input(&cron_input, "0 9 * * *", window, cx);
        self.set_automation_input(&interval_input, "1", window, cx);
        self.set_automation_input(&hour_input, "9", window, cx);
        self.set_automation_input(&minute_input, "0", window, cx);
        self.set_automation_input(&weekdays_input, "1", window, cx);
        self.set_automation_input(&monthdays_input, &day.to_string(), window, cx);
        self.set_automation_input(&months_input, &month.to_string(), window, cx);
        self.set_automation_input(&model_input, "", window, cx);
        self.set_automation_input(&end_at_input, "", window, cx);
        self.set_automation_input(&max_runs_input, "", window, cx);
    }

    pub(in crate::app) fn toggle_automations_view(&mut self, cx: &mut Context<Self>) {
        self.automations_view_open = !self.automations_view_open;
        if self.automations_view_open {
            self.automation_editor_open = false;
            self.automation_editing_id = None;
            self.automation_filter = "all".to_owned();
            self.automations_error = None;
            self.automations_notice = None;
            self.refresh_automations(cx);
        } else {
            self.automation_delete_confirm = None;
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_automations(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.automation_service.clone() else {
            self.automations_error = Some("自动化服务不可用。".to_owned());
            cx.notify();
            return;
        };
        let scope = self.automation_scope();
        match service.list(Some(&scope)) {
            Ok(records) => {
                self.automations = records;
                self.automations_error = None;
            }
            Err(error) => {
                self.automations_error = Some(format!("读取定时任务失败：{error}"));
            }
        }
        if self.automation_editor_open && self.automation_editing_id.is_some() {
            self.load_automation_runs_for_editing(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn refresh_automations_silent(&mut self) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        let scope = self.automation_scope();
        match service.list(Some(&scope)) {
            Ok(records) => self.automations = records,
            Err(error) => crate::logging::warn("automation", &format!("刷新定时任务失败：{error}")),
        }
        if let Some(id) = self.automation_editing_id.clone()
            && let Ok(runs) = service.list_runs(&id, None)
        {
            self.automation_editor_runs = runs;
            self.automation_runs_error = None;
        }
    }

    /// 会话进入终态后回写自动化运行结果，并释放 manual run 的单飞认领。
    pub(in crate::app) fn settle_automation_outcomes_from_sessions(&mut self) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        for session in &self.sessions {
            let Some(outcome) = outcome_from_session_phase(&session.phase) else {
                continue;
            };
            if let Err(error) = service.settle_session_outcome(
                &session.id,
                outcome,
                error_from_session_phase(&session.phase),
                session.last_activity_at.min(i64::MAX as u64) as i64,
            ) {
                crate::logging::warn(
                    "automation",
                    &format!("结算自动化会话结果失败 session={}：{error}", session.id),
                );
            }
        }
    }

    pub(in crate::app) fn begin_new_automation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.automation_service.is_none() {
            self.automations_error = Some("自动化服务不可用。".to_owned());
            cx.notify();
            return;
        }
        if self.automations.len() >= AUTOMATION_CREATE_LIMIT {
            self.automations_error = Some(AUTOMATION_CREATE_LIMIT_UI_MESSAGE.to_owned());
            cx.notify();
            return;
        }
        self.automation_editing_id = None;
        self.reset_automation_form_defaults(window, cx);
        self.automation_editor_open = true;
        self.automation_editor_history_tab = false;
        self.automation_editor_runs.clear();
        self.automations_notice = None;
        self.automations_error = None;
        cx.notify();
    }

    pub(in crate::app) fn begin_edit_automation(
        &mut self,
        automation_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.automation_service.clone() else {
            self.automations_error = Some("自动化服务不可用。".to_owned());
            cx.notify();
            return;
        };
        let record = self
            .automations
            .iter()
            .find(|record| record.automation_id == automation_id)
            .cloned()
            .or_else(|| service.get(&automation_id, None).ok().flatten());
        let Some(record) = record else {
            self.automations_error = Some("定时任务不存在或已被删除。".to_owned());
            cx.notify();
            return;
        };
        self.automation_editing_id = Some(record.automation_id.clone());
        self.reset_automation_form_defaults(window, cx);
        self.automation_form_initial_cron = record.cron_expr.clone();
        self.automation_form_initial_rule = record.schedule_rule.clone();
        self.automation_form_recurring = record.recurring;
        self.automation_form_mode = record.mode.clone();
        self.automation_form_target_task_id = record.target_task_id.clone();
        self.automation_form_has_bot_target = record.bot_delivery_target.is_some();
        if let Some(rule) = &record.schedule_rule {
            self.automation_form_use_rule = true;
            self.automation_form_unit = rule.unit;
            self.automation_form_monthly_weekday = rule.monthly_mode.as_deref() == Some("weekday");
            self.automation_form_anchor_at = Some(rule.anchor_at);
        }
        let (interval, hour, minute, weekdays, month_days, months) =
            if let Some(rule) = &record.schedule_rule {
                (
                    rule.interval.to_string(),
                    rule.hour.to_string(),
                    rule.minute.to_string(),
                    format_list(&rule.weekdays),
                    format_list(&rule.month_days),
                    format_list(&rule.months),
                )
            } else {
                let local = local_date_time(automation_now_millis());
                (
                    "1".to_owned(),
                    "9".to_owned(),
                    "0".to_owned(),
                    "1".to_owned(),
                    local
                        .map(|value| value.day.to_string())
                        .unwrap_or_else(|| "1".to_owned()),
                    local
                        .map(|value| value.month.to_string())
                        .unwrap_or_else(|| "1".to_owned()),
                )
            };
        let title_input = self.automation_title_input.clone();
        let prompt_input = self.automation_prompt_input.clone();
        let cron_input = self.automation_cron_input.clone();
        let interval_input = self.automation_interval_input.clone();
        let hour_input = self.automation_hour_input.clone();
        let minute_input = self.automation_minute_input.clone();
        let weekdays_input = self.automation_weekdays_input.clone();
        let monthdays_input = self.automation_monthdays_input.clone();
        let months_input = self.automation_months_input.clone();
        let model_input = self.automation_model_input.clone();
        let end_at_input = self.automation_end_at_input.clone();
        let max_runs_input = self.automation_max_runs_input.clone();
        let error = {
            let title = record.title.clone();
            let prompt = record.prompt.clone();
            let cron = record.cron_expr.clone();
            let model = record.model_selection_display();
            let end_at = record.end_at.map(local_date_label).unwrap_or_default();
            let max_runs = record
                .max_runs
                .map(|value| value.to_string())
                .unwrap_or_default();
            (
                title, prompt, cron, interval, hour, minute, weekdays, month_days, months, model,
                end_at, max_runs,
            )
        };
        self.set_automation_input(&title_input, &error.0, window, cx);
        self.set_automation_input(&prompt_input, &error.1, window, cx);
        self.set_automation_input(&cron_input, &error.2, window, cx);
        self.set_automation_input(&interval_input, &error.3, window, cx);
        self.set_automation_input(&hour_input, &error.4, window, cx);
        self.set_automation_input(&minute_input, &error.5, window, cx);
        self.set_automation_input(&weekdays_input, &error.6, window, cx);
        self.set_automation_input(&monthdays_input, &error.7, window, cx);
        self.set_automation_input(&months_input, &error.8, window, cx);
        self.set_automation_input(&model_input, &error.9, window, cx);
        self.set_automation_input(&end_at_input, &error.10, window, cx);
        self.set_automation_input(&max_runs_input, &error.11, window, cx);
        self.automation_editor_open = true;
        self.automation_editor_history_tab = false;
        self.automations_notice = None;
        self.automations_error = None;
        self.load_automation_runs_for_editing(cx);
        cx.notify();
    }

    pub(in crate::app) fn close_automation_editor(&mut self, cx: &mut Context<Self>) {
        self.automation_editor_open = false;
        self.automation_editing_id = None;
        self.automation_editor_history_tab = false;
        self.automation_editor_runs.clear();
        self.automation_runs_error = None;
        self.automation_form_error = None;
        self.automation_delete_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn toggle_automation_form_use_rule(&mut self, cx: &mut Context<Self>) {
        self.automation_form_use_rule = !self.automation_form_use_rule;
        self.automation_form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn cycle_automation_form_unit(&mut self, cx: &mut Context<Self>) {
        let units = ScheduleUnit::ALL;
        let index = units
            .iter()
            .position(|unit| *unit == self.automation_form_unit)
            .unwrap_or(0);
        self.automation_form_unit = units[(index + 1) % units.len()];
        self.automation_form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn toggle_automation_form_monthly_weekday(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.automation_form_monthly_weekday = !self.automation_form_monthly_weekday;
        self.automation_form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn toggle_automation_form_recurring(&mut self, cx: &mut Context<Self>) {
        self.automation_form_recurring = !self.automation_form_recurring;
        self.automation_form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn cycle_automation_form_mode(&mut self, cx: &mut Context<Self>) {
        let options = mode_options();
        let index = options
            .iter()
            .position(|mode| mode == &self.automation_form_mode)
            .unwrap_or(0);
        self.automation_form_mode = options[(index + 1) % options.len()].clone();
        self.automation_form_error = None;
        cx.notify();
    }

    pub(in crate::app) fn set_automation_history_tab(
        &mut self,
        history: bool,
        cx: &mut Context<Self>,
    ) {
        self.automation_editor_history_tab = history;
        if history && self.automation_editing_id.is_some() {
            self.load_automation_runs_for_editing(cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn load_automation_runs_for_editing(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        let Some(automation_id) = self.automation_editing_id.clone() else {
            self.automation_editor_runs.clear();
            return;
        };
        match service.list_runs(&automation_id, None) {
            Ok(runs) => {
                self.automation_editor_runs = runs;
                self.automation_runs_error = None;
            }
            Err(error) => {
                self.automation_runs_error = Some(format!("读取运行历史失败：{error}"));
            }
        }
        cx.notify();
    }

    fn build_schedule_rule_from_form(
        &self,
        cx: &mut Context<Self>,
    ) -> Result<Option<ScheduleRule>, String> {
        if !self.automation_form_use_rule {
            return Ok(None);
        }
        let interval =
            parse_i64_field(&self.automation_interval_input.read(cx).value(), "重复间隔")?;
        let hour = parse_u32_field(&self.automation_hour_input.read(cx).value(), "小时")?;
        let minute = parse_u32_field(&self.automation_minute_input.read(cx).value(), "分钟")?;
        let unit = self.automation_form_unit;
        let weekdays = match unit {
            ScheduleUnit::Weekly => {
                let parsed =
                    parse_u32_list_field(&self.automation_weekdays_input.read(cx).value(), "星期")?;
                Some(parsed.unwrap_or_else(|| vec![1]))
            }
            ScheduleUnit::Monthly if self.automation_form_monthly_weekday => {
                let parsed =
                    parse_u32_list_field(&self.automation_weekdays_input.read(cx).value(), "星期")?;
                Some(parsed.unwrap_or_else(|| vec![1]))
            }
            _ => None,
        };
        let month_days = match unit {
            ScheduleUnit::Monthly if !self.automation_form_monthly_weekday => {
                let parsed = parse_u32_list_field(
                    &self.automation_monthdays_input.read(cx).value(),
                    "日期",
                )?;
                Some(parsed.unwrap_or_else(|| vec![1]))
            }
            ScheduleUnit::Yearly => {
                let parsed = parse_u32_list_field(
                    &self.automation_monthdays_input.read(cx).value(),
                    "日期",
                )?;
                Some(parsed.unwrap_or_else(|| vec![1]))
            }
            _ => None,
        };
        let months = if unit == ScheduleUnit::Yearly {
            let parsed =
                parse_u32_list_field(&self.automation_months_input.read(cx).value(), "月份")?;
            Some(parsed.unwrap_or_else(|| {
                vec![
                    local_date_time(automation_now_millis())
                        .map(|v| v.month)
                        .unwrap_or(1),
                ]
            }))
        } else {
            None
        };
        let monthly_mode = if unit == ScheduleUnit::Monthly {
            Some(
                if self.automation_form_monthly_weekday {
                    "weekday"
                } else {
                    "date"
                }
                .to_owned(),
            )
        } else {
            None
        };
        let rule = ScheduleRule {
            unit,
            interval,
            hour,
            minute,
            anchor_at: self
                .automation_form_anchor_at
                .unwrap_or_else(automation_now_millis),
            weekdays,
            month_days,
            months,
            monthly_mode,
        };
        rule.validate()?;
        Ok(Some(rule))
    }

    pub(in crate::app) fn save_automation_form(&mut self, run_after: bool, cx: &mut Context<Self>) {
        let Some(service) = self.automation_service.clone() else {
            self.automation_form_error = Some("自动化服务不可用。".to_owned());
            cx.notify();
            return;
        };
        let result = self.save_automation_form_inner(&service, cx);
        match result {
            Ok(saved_id) => {
                self.automation_form_error = None;
                self.automations_notice = Some("定时任务已保存。".to_owned());
                self.automation_editor_open = false;
                self.automation_editing_id = None;
                self.automation_editor_history_tab = false;
                self.automation_editor_runs.clear();
                self.refresh_automations(cx);
                if run_after {
                    self.run_automation_now(saved_id, cx);
                } else {
                    cx.notify();
                }
            }
            Err(error) => {
                self.automation_form_error = Some(automation_error_message(&error));
                cx.notify();
            }
        }
    }

    fn save_automation_form_inner(
        &mut self,
        service: &Arc<crate::automation::AutomationService>,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let title = self
            .automation_title_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let prompt = self
            .automation_prompt_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if prompt.is_empty() {
            return Err("任务指令不能为空。".to_owned());
        }
        let rule = self.build_schedule_rule_from_form(cx)?;
        let cron_expr = match rule.as_ref() {
            // scheduleRule 是权威定义，cronExpr 仅作兼容展示：由规则生成，避免表单默认 cron 干扰。
            Some(rule) => compat_cron_for_rule(rule),
            None => self
                .automation_cron_input
                .read(cx)
                .value()
                .trim()
                .to_owned(),
        };
        if !is_valid_cron_expr(&cron_expr) {
            return Err(format!("非法的 cron 表达式：{cron_expr}"));
        }
        let model_input = self.automation_model_input.read(cx).value();
        let model_selection = parse_model_selection_display(&model_input)?;
        let end_at = parse_local_end_of_day(&self.automation_end_at_input.read(cx).value())?;
        let max_runs_input = self.automation_max_runs_input.read(cx).value();
        let max_runs = if self.automation_form_recurring || max_runs_input.trim().is_empty() {
            None
        } else {
            let value = parse_i64_field(&max_runs_input, "最大运行次数")?;
            if value < 1 {
                return Err("最大运行次数必须是正整数。".to_owned());
            }
            Some(value)
        };
        if let Some(editing_id) = self.automation_editing_id.clone() {
            let schedule_changed = cron_expr != self.automation_form_initial_cron
                || rule_changed(self.automation_form_initial_rule.as_ref(), rule.as_ref());
            let max_runs_patch = if self.automation_form_recurring {
                MaxRunsPatch::Clear
            } else if let Some(value) = max_runs {
                MaxRunsPatch::Set(value)
            } else {
                MaxRunsPatch::Keep
            };
            let update = AutomationUpdateParams {
                title: Some(title),
                cron_expr: Some(cron_expr),
                prompt: Some(prompt),
                model_selection: Some(model_selection),
                mode: Some(self.automation_form_mode.clone()),
                recurring: Some(self.automation_form_recurring),
                max_runs: max_runs_patch,
                end_at: Some(end_at),
                schedule_rule: Some(rule.as_ref().map(ScheduleRule::to_json)),
                schedule_edited_by_user: schedule_changed.then_some(true),
                ..Default::default()
            };
            let updated = service
                .update(&editing_id, &update, None)?
                .ok_or_else(|| "Scheduled task not found in the current workspace.".to_owned())?;
            Ok(updated.automation_id)
        } else {
            if self.automations.len() >= AUTOMATION_CREATE_LIMIT {
                return Err(AUTOMATION_CREATE_LIMIT_UI_MESSAGE.to_owned());
            }
            let create = AutomationCreateParams {
                title,
                cron_expr,
                prompt,
                model_selection,
                mode: self.automation_form_mode.clone(),
                recurring: Some(self.automation_form_recurring),
                max_runs,
                workspace_path: self.workspace.to_string_lossy().into_owned(),
                end_at,
                schedule_rule: rule.as_ref().map(ScheduleRule::to_json),
                ..Default::default()
            };
            let created = service.create(create)?;
            self.automation_form_anchor_at = created.schedule_rule.map(|rule| rule.anchor_at);
            Ok(created.automation_id)
        }
    }

    pub(in crate::app) fn request_delete_automation(
        &mut self,
        automation_id: String,
        cx: &mut Context<Self>,
    ) {
        self.automation_delete_confirm = Some(automation_id);
        cx.notify();
    }

    pub(in crate::app) fn cancel_delete_automation(&mut self, cx: &mut Context<Self>) {
        self.automation_delete_confirm = None;
        cx.notify();
    }

    pub(in crate::app) fn confirm_delete_automation(&mut self, cx: &mut Context<Self>) {
        let Some(automation_id) = self.automation_delete_confirm.take() else {
            return;
        };
        let Some(service) = self.automation_service.clone() else {
            self.automations_error = Some("自动化服务不可用。".to_owned());
            cx.notify();
            return;
        };
        match service.delete(&automation_id, None) {
            Ok(deleted) => {
                if deleted {
                    self.automations_notice = Some("定时任务已删除。".to_owned());
                    self.automations_error = None;
                    if self.automation_editing_id.as_deref() == Some(automation_id.as_str()) {
                        self.automation_editor_open = false;
                        self.automation_editing_id = None;
                        self.automation_editor_runs.clear();
                    }
                } else {
                    self.automations_error = Some("定时任务不存在或已被删除。".to_owned());
                }
                self.refresh_automations(cx);
            }
            Err(error) => {
                self.automations_error = Some(format!("删除定时任务失败：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn toggle_automation_enabled(
        &mut self,
        automation_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        let enabled = self
            .automations
            .iter()
            .find(|record| record.automation_id == automation_id)
            .map(|record| record.enabled)
            .unwrap_or(false);
        match service.set_enabled(&automation_id, !enabled, None) {
            Ok(changed) => {
                self.automations_notice = Some(if changed {
                    if enabled {
                        "已暂停定时任务。".to_owned()
                    } else {
                        "已继续定时任务。".to_owned()
                    }
                } else {
                    "定时任务不存在或已被删除。".to_owned()
                });
                self.automations_error = None;
                self.refresh_automations(cx);
            }
            Err(error) => {
                self.automations_error = Some(format!("更新任务启停失败：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn restart_automation(
        &mut self,
        automation_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        match service.restart(&automation_id, None) {
            Ok(true) => {
                self.automations_notice = Some("已重新启动定时任务。".to_owned());
                self.automations_error = None;
                self.refresh_automations(cx);
            }
            Ok(false) => {
                self.automations_notice = Some("只有失败状态的定时任务可以手动重启。".to_owned());
                cx.notify();
            }
            Err(error) => {
                self.automations_error = Some(format!("重启定时任务失败：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn run_automation_now(
        &mut self,
        automation_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(scheduler) = self.automation_scheduler.clone() else {
            self.automations_error =
                Some("Automation immediate dispatcher is unavailable.".to_owned());
            cx.notify();
            return;
        };
        if self.automation_action_busy {
            return;
        }
        self.automation_action_busy = true;
        self.automations_error = None;
        self.automations_notice = None;
        let id_for_call = automation_id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { scheduler.run_now(&id_for_call, None) })
                .await;
            let Some(entity) = this.upgrade() else {
                return;
            };
            entity.update(cx, |app, cx| {
                app.automation_action_busy = false;
                match result {
                    Ok(RunNowOutcome::Queued(session_id)) => {
                        app.automations_notice = Some("已触发立即运行（已入队）。".to_owned());
                        app.automations_last_run_session = Some(session_id);
                        app.refresh_automations_silent();
                        if app.automation_editor_open && app.automation_editing_id.is_some() {
                            app.load_automation_runs_for_editing(cx);
                        }
                    }
                    Ok(RunNowOutcome::Duplicate) => {
                        app.automations_notice =
                            Some("任务已在运行中，请等待当前运行结束。".to_owned());
                    }
                    Err(error) => {
                        app.automations_error = Some(format!("立即运行失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn delete_automation_run(&mut self, run_id: String, cx: &mut Context<Self>) {
        let Some(service) = self.automation_service.clone() else {
            return;
        };
        match service.delete_run(&run_id, None) {
            Ok(_) => self.load_automation_runs_for_editing(cx),
            Err(error) => {
                self.automation_runs_error = Some(format!("删除运行历史失败：{error}"));
                cx.notify();
            }
        }
    }

    pub(in crate::app) fn open_automation_run_session(
        &mut self,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        self.automations_view_open = false;
        self.automation_editor_open = false;
        self.automation_editing_id = None;
        self.automation_delete_confirm = None;
        self.activate_session(session_id, cx);
    }

    pub(in crate::app) fn open_last_automation_run_session(&mut self, cx: &mut Context<Self>) {
        if let Some(session_id) = self.automations_last_run_session.clone() {
            self.open_automation_run_session(session_id, cx);
        }
    }

    pub(in crate::app) fn automation_scope(&self) -> WorkspaceScope {
        WorkspaceScope::new(self.workspace.to_string_lossy().into_owned(), None)
    }

    pub(in crate::app) fn automation_timezone_label(&self) -> String {
        format_gmt_offset(local_offset_minutes(automation_now_millis()))
    }

    pub(in crate::app) fn automation_records_for_filter(&self) -> Vec<AutomationRecord> {
        self.automations
            .iter()
            .filter(|record| match self.automation_filter.as_str() {
                "completed" => automation_status_kind(record) == "completed",
                "failed" => automation_status_kind(record) == "failed",
                "inProgress" => matches!(automation_status_kind(record), "active" | "paused"),
                _ => true,
            })
            .cloned()
            .collect()
    }
}

pub(in crate::app) fn automation_status_kind(record: &AutomationRecord) -> &'static str {
    if record.lifecycle_status == "failed"
        || record.dispatch_status == "failed_to_dispatch"
        || record
            .last_error
            .as_deref()
            .is_some_and(|error| !error.trim().is_empty())
    {
        return "failed";
    }
    if record.lifecycle_status == "completed" {
        return "completed";
    }
    if record.lifecycle_status == "paused" || !record.enabled {
        return "paused";
    }
    "active"
}

pub(in crate::app) fn automation_status_label(record: &AutomationRecord) -> &'static str {
    match automation_status_kind(record) {
        "failed" => "失败",
        "completed" => "已完成",
        "paused" => "已暂停",
        _ => "进行中",
    }
}

pub(in crate::app) fn automation_run_status_label(
    run: &crate::automation::AutomationRun,
) -> String {
    if run.dispatch_status == "skipped" {
        return "已跳过".to_owned();
    }
    if run.dispatch_status == "failed_to_dispatch" {
        return "派发失败".to_owned();
    }
    match run.outcome.as_deref() {
        Some("running") => "运行中".to_owned(),
        Some("succeeded") => "已完成".to_owned(),
        Some("failed") => "失败".to_owned(),
        Some("stopped") => "已停止".to_owned(),
        _ if run.dispatch_status == "dispatched" => "已派发".to_owned(),
        _ => "等待派发".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AUTOMATION_CREATE_LIMIT_ERROR_CODE, AUTOMATION_CREATE_LIMIT_UI_MESSAGE, ScheduleRule,
        ScheduleUnit, automation_error_message, automation_mode_label, automation_run_status_label,
        compat_cron_for_rule, format_list, local_date_time, local_to_epoch_ms,
        parse_local_end_of_day, parse_u32_list_field,
    };
    use crate::automation::service::AutomationRun;

    #[test]
    fn parses_end_of_day_local_date() {
        assert_eq!(parse_local_end_of_day("   ").unwrap(), None);
        let end = parse_local_end_of_day("2026-12-31")
            .expect("valid")
            .expect("some");
        let local = local_date_time(end).expect("local");
        assert_eq!((local.year, local.month, local.day), (2026, 12, 31));
        assert_eq!((local.hour, local.minute, local.second), (23, 59, 59));
        assert_eq!(
            local_to_epoch_ms(2026, 12, 31, 23, 59, 59).unwrap() + 999,
            end
        );
        assert!(parse_local_end_of_day("2026/12/31").unwrap().is_some());
        assert!(parse_local_end_of_day("2026-12").is_err());
        assert!(parse_local_end_of_day("2026-12-32").is_err());
    }

    #[test]
    fn maps_create_limit_error_to_ui_message() {
        let raw = format!(
            "[{AUTOMATION_CREATE_LIMIT_ERROR_CODE}] At most 20 automations may be retained."
        );
        assert_eq!(
            automation_error_message(&raw),
            AUTOMATION_CREATE_LIMIT_UI_MESSAGE
        );
        assert_eq!(automation_error_message("其他错误"), "其他错误");
        assert_eq!(automation_mode_label(None), "跟随工作区默认");
        assert_eq!(automation_mode_label(Some("plan")), "plan");
    }

    #[test]
    fn builds_compat_cron_for_each_schedule_unit() {
        let base = ScheduleRule {
            unit: ScheduleUnit::Minute,
            interval: 1,
            hour: 9,
            minute: 5,
            anchor_at: 0,
            weekdays: Some(vec![1, 3]),
            month_days: Some(vec![15]),
            months: Some(vec![2]),
            monthly_mode: None,
        };
        assert_eq!(compat_cron_for_rule(&base), "* * * * *");
        assert_eq!(
            compat_cron_for_rule(&ScheduleRule {
                unit: ScheduleUnit::Hourly,
                ..base.clone()
            }),
            "5 * * * *"
        );
        assert_eq!(
            compat_cron_for_rule(&ScheduleRule {
                unit: ScheduleUnit::Daily,
                ..base.clone()
            }),
            "5 9 * * *"
        );
        assert_eq!(
            compat_cron_for_rule(&ScheduleRule {
                unit: ScheduleUnit::Weekly,
                ..base.clone()
            }),
            "5 9 * * 1,3"
        );
        assert_eq!(
            compat_cron_for_rule(&ScheduleRule {
                unit: ScheduleUnit::Monthly,
                ..base.clone()
            }),
            "5 9 15 * *"
        );
        assert_eq!(
            compat_cron_for_rule(&ScheduleRule {
                unit: ScheduleUnit::Yearly,
                ..base
            }),
            "5 9 15 2 *"
        );
    }

    #[test]
    fn parses_integer_lists_and_formats_run_status() {
        assert_eq!(parse_u32_list_field("", "x").unwrap(), None);
        assert_eq!(
            parse_u32_list_field("1, 2，3 4", "x").unwrap(),
            Some(vec![1, 2, 3, 4])
        );
        assert!(parse_u32_list_field("1,a", "x").is_err());
        assert_eq!(format_list(&None), "");
        assert_eq!(format_list(&Some(vec![0, 2, 6])), "0,2,6");

        let run = |dispatch: &str, outcome: Option<&str>| AutomationRun {
            run_id: "r".to_owned(),
            automation_id: "a".to_owned(),
            workspace_key: "w".to_owned(),
            scheduled_at: None,
            trigger: "schedule".to_owned(),
            model_selection: None,
            dispatch_status: dispatch.to_owned(),
            outcome: outcome.map(str::to_owned),
            session_id: None,
            error: None,
            attempts: 0,
            created_at: 0,
            updated_at: 0,
        };
        assert_eq!(automation_run_status_label(&run("skipped", None)), "已跳过");
        assert_eq!(
            automation_run_status_label(&run("failed_to_dispatch", None)),
            "派发失败"
        );
        assert_eq!(
            automation_run_status_label(&run("dispatched", Some("running"))),
            "运行中"
        );
        assert_eq!(
            automation_run_status_label(&run("dispatched", Some("succeeded"))),
            "已完成"
        );
        assert_eq!(
            automation_run_status_label(&run("dispatched", Some("failed"))),
            "失败"
        );
        assert_eq!(
            automation_run_status_label(&run("dispatched", Some("stopped"))),
            "已停止"
        );
        assert_eq!(
            automation_run_status_label(&run("dispatched", None)),
            "已派发"
        );
        assert_eq!(
            automation_run_status_label(&run("claimed", None)),
            "等待派发"
        );
    }
}
