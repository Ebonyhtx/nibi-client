//! 自动化调度运行时（W2-06）：后台轮询 SQLite、认领到期/立即运行、通过内核 V4 派发并结算。
//!
//! 与旧桌面 Electron utility process 的调度器等价：
//! - 20 秒轮询 + 显式 wake；无内核连接时跳过认领（避免内核未就绪时把任务判失败）；
//! - 错过窗口（首轮且 `next_run_at <= now - 5min`）记 skipped，一次性任务转 completed；
//! - 定时派发失败按 transient 退避（30s 起、15min 上限、5 次后循环任务跳过本轮）；
//! - manual claim 在回合终态前保持占用，由心跳续租；退出/崩溃后 10 分钟 stale 回收；
//! - 派发走内核 `createSession`/`ensureReady` + `sendText`，携带 `automationId`、
//!   `botDeliveryTarget` 与 `toolDisallowlist: [CronCreate, CronUpdate, CronDelete]`。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

use crate::automation::service::{AutomationRun, AutomationService, ClaimedManualRun};
use crate::automation::{
    AutomationRecord, compute_automation_next_run_at, is_one_shot_automation, schedule_run_id,
};
use crate::kernel::{KernelClient, SendTextExtras};

pub const POLL_INTERVAL_MS: u64 = 20_000;
pub const MISFIRE_GRACE_MS: i64 = 5 * 60_000;
pub const AUTOMATION_MUTATION_TOOLS: [&str; 3] = ["CronCreate", "CronUpdate", "CronDelete"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunNowOutcome {
    Duplicate,
    Queued(String),
}

#[derive(Debug, Clone)]
struct InFlight {
    automation_id: String,
    workspace_key: String,
    trigger: String,
}

#[derive(Debug, Default)]
struct ControlState {
    wake_seq: u64,
    disposing: bool,
}

struct SchedulerInner {
    service: Arc<AutomationService>,
    kernel_slot: Mutex<Option<Arc<KernelClient>>>,
    control: (Mutex<ControlState>, Condvar),
    in_flight: Mutex<HashMap<String, InFlight>>,
}

impl SchedulerInner {
    fn is_disposing(&self) -> bool {
        self.control
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .disposing
    }

    fn kernel(&self) -> Option<Arc<KernelClient>> {
        self.kernel_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn add_in_flight(&self, run_id: &str, info: InFlight) {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(run_id.to_owned(), info);
    }

    fn remove_in_flight(&self, run_id: &str) {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(run_id);
    }

    fn release_all_in_flight(&self) {
        let entries: Vec<(String, InFlight)> = {
            let mut in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            in_flight.drain().collect()
        };
        for (run_id, info) in entries {
            let result = if info.trigger == "manual" {
                self.service
                    .release_manual_claim(&info.automation_id, &info.workspace_key)
            } else {
                self.service.release_claim(&info.automation_id)
            };
            if let Err(error) = result {
                crate::logging::warn(
                    "automation",
                    &format!("释放自动化认领失败 run={run_id}：{error}"),
                );
            }
        }
    }

    fn tick(&self, now: i64) -> Result<(), String> {
        let Some(kernel) = self.kernel() else {
            return Ok(());
        };
        if let Err(error) = self.service.heartbeat_manual_claims() {
            crate::logging::warn("automation", &format!("续租立即运行失败：{error}"));
        }
        let due = self.service.claim_due(now)?;
        for automation in due {
            if self.is_disposing() {
                let _ = self.service.release_claim(&automation.automation_id);
                continue;
            }
            self.handle_due(&kernel, automation, now);
        }
        let manual_runs = self.service.claim_manual_runs(now)?;
        for claimed in manual_runs {
            if self.is_disposing() {
                let _ = self.service.release_manual_claim(
                    &claimed.automation.automation_id,
                    &claimed.automation.workspace_key,
                );
                continue;
            }
            self.handle_claimed_manual(&kernel, claimed);
        }
        Ok(())
    }

    fn handle_due(&self, kernel: &KernelClient, automation: AutomationRecord, now: i64) {
        let workspace_key = automation.workspace_key.clone();
        let scheduled_at = automation
            .next_run_at
            .or(automation.retry_at)
            .unwrap_or(now);
        let run_id = schedule_run_id(&automation.automation_id, scheduled_at);
        let is_retry = automation.dispatch_attempts > 0;
        let missed = !is_retry
            && automation
                .next_run_at
                .is_some_and(|next| next <= now - MISFIRE_GRACE_MS);
        if missed {
            let finalize = is_one_shot_automation(automation.recurring, automation.max_runs);
            let next_run_at = if finalize {
                None
            } else {
                match compute_automation_next_run_at(
                    &automation.cron_expr,
                    automation.schedule_rule.as_ref(),
                    now,
                ) {
                    Ok(next) => next,
                    Err(error) => {
                        crate::logging::warn(
                            "automation",
                            &format!(
                                "跳过错过窗口时重算失败 automation={}：{error}",
                                automation.automation_id
                            ),
                        );
                        None
                    }
                }
            };
            match self.service.skip_and_reschedule(
                &automation.automation_id,
                &run_id,
                &workspace_key,
                Some(scheduled_at),
                "computer_asleep_or_app_not_running",
                next_run_at,
                finalize,
            ) {
                Ok(()) => crate::logging::info(
                    "automation",
                    &format!(
                        "跳过错过窗口 automation={} scheduledAt={scheduled_at}{}",
                        automation.automation_id,
                        if finalize { " finalized=one-shot" } else { "" }
                    ),
                ),
                Err(error) => crate::logging::warn(
                    "automation",
                    &format!(
                        "记录跳过窗口失败 automation={}：{error}",
                        automation.automation_id
                    ),
                ),
            }
            return;
        }
        let run = match self.service.upsert_run_claimed(
            &run_id,
            &automation.automation_id,
            &workspace_key,
            Some(scheduled_at),
            "schedule",
            None,
        ) {
            Ok(run) => run,
            Err(error) => {
                crate::logging::warn(
                    "automation",
                    &format!(
                        "写入运行记录失败 automation={}：{error}",
                        automation.automation_id
                    ),
                );
                let _ = self.service.release_claim(&automation.automation_id);
                return;
            }
        };
        self.add_in_flight(
            &run_id,
            InFlight {
                automation_id: automation.automation_id.clone(),
                workspace_key: workspace_key.clone(),
                trigger: "schedule".to_owned(),
            },
        );
        let result = dispatch_automation_run(&self.service, kernel, &automation, &run);
        if self.is_disposing() {
            self.remove_in_flight(&run_id);
            return;
        }
        self.remove_in_flight(&run_id);
        match result {
            Ok(session_id) => {
                if let Err(error) =
                    self.service
                        .mark_run_dispatch(&run_id, "dispatched", Some(&session_id), None)
                {
                    crate::logging::warn(
                        "automation",
                        &format!("回写运行派发成功失败 run={run_id}：{error}"),
                    );
                }
                let next_run_at = match self.service.get(&automation.automation_id, None) {
                    Ok(Some(fresh)) => compute_automation_next_run_at(
                        &fresh.cron_expr,
                        fresh.schedule_rule.as_ref(),
                        now,
                    )
                    .unwrap_or(None),
                    Ok(None) => None,
                    Err(_) => None,
                };
                if let Err(error) =
                    self.service
                        .mark_dispatched(&automation.automation_id, now, next_run_at)
                {
                    crate::logging::warn(
                        "automation",
                        &format!(
                            "结算定时派发失败 automation={}：{error}",
                            automation.automation_id
                        ),
                    );
                }
            }
            Err(error) => {
                if let Err(write_error) = self.service.mark_run_dispatch(
                    &run_id,
                    "failed_to_dispatch",
                    None,
                    Some(&error),
                ) {
                    crate::logging::warn(
                        "automation",
                        &format!("回写运行派发失败失败 run={run_id}：{write_error}"),
                    );
                }
                let next_run_at = match self.service.get(&automation.automation_id, None) {
                    Ok(Some(fresh)) => compute_automation_next_run_at(
                        &fresh.cron_expr,
                        fresh.schedule_rule.as_ref(),
                        now,
                    )
                    .unwrap_or(None),
                    Ok(None) => None,
                    Err(_) => None,
                };
                if let Err(write_error) = self.service.mark_dispatch_failed(
                    &automation.automation_id,
                    now,
                    &error,
                    false,
                    next_run_at,
                ) {
                    crate::logging::warn(
                        "automation",
                        &format!(
                            "记录自动化派发失败结果失败 automation={}：{write_error}",
                            automation.automation_id
                        ),
                    );
                }
                crate::logging::warn(
                    "automation",
                    &format!(
                        "自动化派发失败 automation={} run={run_id}：{error}",
                        automation.automation_id
                    ),
                );
            }
        }
    }

    fn handle_claimed_manual(&self, kernel: &KernelClient, claimed: ClaimedManualRun) {
        let run_id = claimed.run.run_id.clone();
        let automation_id = claimed.automation.automation_id.clone();
        let workspace_key = claimed.automation.workspace_key.clone();
        self.add_in_flight(
            &run_id,
            InFlight {
                automation_id: automation_id.clone(),
                workspace_key: workspace_key.clone(),
                trigger: "manual".to_owned(),
            },
        );
        let result =
            dispatch_automation_run(&self.service, kernel, &claimed.automation, &claimed.run);
        if self.is_disposing() {
            self.remove_in_flight(&run_id);
            return;
        }
        self.remove_in_flight(&run_id);
        match result {
            Ok(session_id) => {
                let _ = self.service.mark_manual_run_dispatched(
                    &run_id,
                    Some(&session_id),
                    self.service.now(),
                );
                let _ = self.service.mark_run_outcome(&run_id, "running", None);
            }
            Err(error) => {
                let _ = self.service.mark_run_dispatch(
                    &run_id,
                    "failed_to_dispatch",
                    None,
                    Some(&error),
                );
                let _ = self
                    .service
                    .release_manual_claim(&automation_id, &workspace_key);
                crate::logging::warn(
                    "automation",
                    &format!("立即运行派发失败 automation={automation_id} run={run_id}：{error}"),
                );
            }
        }
    }
}

pub struct AutomationScheduler {
    inner: Arc<SchedulerInner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AutomationScheduler {
    pub fn start(service: Arc<AutomationService>) -> Arc<Self> {
        let inner = Arc::new(SchedulerInner {
            service,
            kernel_slot: Mutex::new(None),
            control: (Mutex::new(ControlState::default()), Condvar::new()),
            in_flight: Mutex::new(HashMap::new()),
        });
        let thread_inner = inner.clone();
        let handle = thread::Builder::new()
            .name("nibi-automation-scheduler".to_owned())
            .spawn(move || run_loop(thread_inner))
            .ok();
        Arc::new(Self {
            inner,
            thread: Mutex::new(handle),
        })
    }

    /// 更新当前内核连接；内核就绪后立即 wake 一次，及时派发到期任务。
    pub fn set_kernel(&self, kernel: Option<Arc<KernelClient>>) {
        let has_kernel = kernel.is_some();
        *self
            .inner
            .kernel_slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = kernel;
        if has_kernel {
            self.wake();
        }
    }

    pub fn wake(&self) {
        let (lock, condvar) = &self.inner.control;
        let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        state.wake_seq = state.wake_seq.wrapping_add(1);
        condvar.notify_all();
    }

    /// 停止调度器并释放当前在途认领（不阻塞等待正在进行的 kernel 请求）。
    pub fn dispose(&self) {
        {
            let (lock, condvar) = &self.inner.control;
            let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
            state.disposing = true;
            state.wake_seq = state.wake_seq.wrapping_add(1);
            condvar.notify_all();
        }
        self.inner.release_all_in_flight();
    }

    /// 供测试/诊断调用：执行一次完整 tick（认领到期 + 立即运行恢复）。
    #[allow(dead_code, reason = "保留给诊断与后续测试入口")]
    pub(crate) fn tick_once(&self, now: i64) -> Result<(), String> {
        self.inner.tick(now)
    }

    /// UI「立即运行」：认领 manual run 并直接通过内核派发；重复触发返回 `Duplicate`。
    pub fn run_now(
        &self,
        automation_id: &str,
        scope: Option<&crate::automation::service::WorkspaceScope>,
    ) -> Result<RunNowOutcome, String> {
        if self.inner.is_disposing() {
            return Err("Automation immediate dispatcher is unavailable.".to_owned());
        }
        let Some(kernel) = self.inner.kernel() else {
            return Err("Automation immediate dispatcher is unavailable.".to_owned());
        };
        let Some(claimed) = self.inner.service.run_now(automation_id, scope)? else {
            return Ok(RunNowOutcome::Duplicate);
        };
        let run_id = claimed.run.run_id.clone();
        let automation_id = claimed.automation.automation_id.clone();
        let workspace_key = claimed.automation.workspace_key.clone();
        self.inner.add_in_flight(
            &run_id,
            InFlight {
                automation_id: automation_id.clone(),
                workspace_key: workspace_key.clone(),
                trigger: "manual".to_owned(),
            },
        );
        let result = dispatch_automation_run(
            &self.inner.service,
            &kernel,
            &claimed.automation,
            &claimed.run,
        );
        if self.inner.is_disposing() {
            self.inner.remove_in_flight(&run_id);
            return Err("app is shutting down".to_owned());
        }
        self.inner.remove_in_flight(&run_id);
        let now = self.inner.service.now();
        match result {
            Ok(session_id) => {
                if let Err(error) =
                    self.inner
                        .service
                        .mark_manual_run_dispatched(&run_id, Some(&session_id), now)
                {
                    crate::logging::warn(
                        "automation",
                        &format!("写回立即运行成功失败 run={run_id}：{error}"),
                    );
                }
                if let Err(error) = self
                    .inner
                    .service
                    .mark_run_outcome(&run_id, "running", None)
                {
                    crate::logging::warn(
                        "automation",
                        &format!("标记立即运行 running 失败 run={run_id}：{error}"),
                    );
                }
                Ok(RunNowOutcome::Queued(session_id))
            }
            Err(error) => {
                let _ = self.inner.service.mark_run_dispatch(
                    &run_id,
                    "failed_to_dispatch",
                    None,
                    Some(&error),
                );
                let _ = self
                    .inner
                    .service
                    .release_manual_claim(&automation_id, &workspace_key);
                Err(error)
            }
        }
    }
}

impl Drop for AutomationScheduler {
    fn drop(&mut self) {
        self.dispose();
        if let Some(handle) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = handle;
        }
    }
}

fn run_loop(inner: Arc<SchedulerInner>) {
    loop {
        if inner.is_disposing() {
            break;
        }
        let now = inner.service.now();
        if let Err(error) = inner.tick(now) {
            crate::logging::warn("automation", &format!("调度器 tick 失败：{error}"));
        }
        let (lock, condvar) = &inner.control;
        let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if state.disposing {
            break;
        }
        let observed = state.wake_seq;
        let (state, _) = condvar
            .wait_timeout(state, Duration::from_millis(POLL_INTERVAL_MS))
            .unwrap_or_else(PoisonError::into_inner);
        if state.disposing || state.wake_seq != observed {
            continue;
        }
    }
    inner.release_all_in_flight();
}

fn selection_triplet(selection: &Value) -> Result<(String, String, String), String> {
    let provider = selection["providerId"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Automation 模型选择不可用，请重新选择模型与思考档位".to_owned())?;
    let model = selection["modelId"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Automation 模型选择不可用，请重新选择模型与思考档位".to_owned())?;
    let thought = selection["options"]["reasoningLevel"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Automation 模型选择不可用，请重新选择模型与思考档位".to_owned())?;
    Ok((provider.to_owned(), model.to_owned(), thought.to_owned()))
}

fn resolve_dispatch_selection(
    service: &AutomationService,
    automation: &AutomationRecord,
    run: &AutomationRun,
) -> Result<Option<Value>, String> {
    if let Some(frozen) = &run.model_selection {
        return Ok(Some(frozen.clone()));
    }
    match service
        .get_model_selection_for_dispatch(&automation.automation_id, &automation.workspace_key)?
    {
        Some(selection) => service
            .fix_run_model_selection(&run.run_id, &selection)
            .map(Some),
        None => Ok(None),
    }
}

fn dispatch_automation_run(
    service: &AutomationService,
    kernel: &KernelClient,
    automation: &AutomationRecord,
    run: &AutomationRun,
) -> Result<String, String> {
    if automation.workspace_path.trim().is_empty() {
        return Err("Automation 缺少工作区路径".to_owned());
    }
    let selection = resolve_dispatch_selection(service, automation, run)?;
    let selection_triplet = selection.as_ref().map(selection_triplet).transpose()?;
    let bot_delivery_target = service
        .get_bot_delivery_target(&automation.automation_id, Some(&automation.workspace_key))
        .ok()
        .flatten();
    let tools: Vec<String> = AUTOMATION_MUTATION_TOOLS
        .iter()
        .map(|tool| (*tool).to_owned())
        .collect();
    let workspace = Path::new(&automation.workspace_path);
    let session_id = if let Some(target_task_id) = automation.target_task_id.as_deref() {
        kernel
            .ensure_session_ready(target_task_id)
            .map_err(|error| format!("自动化目标会话不可用：{error}"))?;
        target_task_id.to_owned()
    } else {
        kernel.create_empty_session(workspace, &automation.additional_directories)?
    };
    let mode = automation.mode.as_deref();
    let plan_enabled = match mode {
        Some("plan") => Some(true),
        Some(_) => Some(false),
        None => None,
    };
    let model_ref = selection_triplet
        .as_ref()
        .map(|(provider, model, thought)| (provider.as_str(), model.as_str(), thought.as_str()));
    kernel.send_text(
        &session_id,
        &automation.prompt,
        &[],
        SendTextExtras {
            automation_id: Some(&automation.automation_id),
            bot_delivery_target: bot_delivery_target.as_ref(),
            tool_disallowlist: Some(&tools),
            mode,
            plan_enabled,
            model_selection: model_ref,
            ..SendTextExtras::default()
        },
    )?;
    if automation.target_task_id.is_none() {
        let _ = service.bind_task_cron_automation(
            &automation.workspace_key,
            &session_id,
            &automation.automation_id,
        );
    }
    Ok(session_id)
}

/// 从内核会话终态（`SessionSummary::phase`）映射自动化 run outcome。
pub fn outcome_from_session_phase(phase: &str) -> Option<&'static str> {
    match phase {
        "completedSuccess" | "completed" => Some("succeeded"),
        "completedInterrupted" | "interrupted" => Some("stopped"),
        "error" | "failed" => Some("failed"),
        _ => None,
    }
}

/// 终态会话错误文案兜底（内核 summary 不带错误时使用）。
pub fn error_from_session_phase(phase: &str) -> Option<&'static str> {
    matches!(phase, "error" | "failed").then_some("会话运行失败")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selection_triplet_requires_provider_model_and_reasoning() {
        assert_eq!(
            selection_triplet(&json!({
                "providerId": "nibi-agent",
                "modelId": "GLM-5.4",
                "options": {"reasoningLevel": "high"}
            }))
            .unwrap(),
            (
                "nibi-agent".to_owned(),
                "GLM-5.4".to_owned(),
                "high".to_owned()
            )
        );
        assert!(selection_triplet(&json!({"providerId": "p", "modelId": "m"})).is_err());
        assert!(selection_triplet(&json!({"providerId": "p"})).is_err());
    }

    #[test]
    fn session_phase_maps_to_run_outcome() {
        assert_eq!(
            outcome_from_session_phase("completedSuccess"),
            Some("succeeded")
        );
        assert_eq!(
            outcome_from_session_phase("completedInterrupted"),
            Some("stopped")
        );
        assert_eq!(outcome_from_session_phase("error"), Some("failed"));
        assert_eq!(outcome_from_session_phase("running"), None);
        assert_eq!(error_from_session_phase("error"), Some("会话运行失败"));
        assert_eq!(error_from_session_phase("completedSuccess"), None);
    }
}
