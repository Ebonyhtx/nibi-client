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
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

use crate::automation::service::{AutomationRun, AutomationService, ClaimedManualRun};
use crate::automation::{
    AutomationRecord, compute_automation_next_run_at, is_one_shot_automation, schedule_run_id,
};
use crate::bots::BotCredentialResolver;
use crate::http::HttpTransport;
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
    http_transport: Arc<dyn HttpTransport>,
    bot_config_dir: PathBuf,
    bot_credential_resolver: BotCredentialResolver,
    bot_bridge: Mutex<Option<Arc<crate::bots::BotReverseBridge>>>,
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

    fn bot_bridge(&self) -> Option<Arc<crate::bots::BotReverseBridge>> {
        self.bot_bridge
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
        let result = dispatch_automation_run(
            &self.service,
            kernel,
            &automation,
            &run,
            self.bot_bridge().as_deref(),
        );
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
                self.deliver_bot_target_guarded(
                    &automation.automation_id,
                    &workspace_key,
                    &automation.title,
                    &format!("定时任务已派发（run={run_id}，session={session_id}）。"),
                    true,
                    &format!("{run_id}:dispatched"),
                    now,
                );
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
                let brief = crate::bots::truncate_utf8_chars(&error, 500);
                self.deliver_bot_target_guarded(
                    &automation.automation_id,
                    &workspace_key,
                    &automation.title,
                    &format!("定时任务派发失败（run={run_id}）：{brief}"),
                    false,
                    &format!("{run_id}:dispatch-failed"),
                    now,
                );
            }
        }
    }

    fn handle_claimed_manual(&self, kernel: &KernelClient, claimed: ClaimedManualRun) {
        let run_id = claimed.run.run_id.clone();
        let automation_id = claimed.automation.automation_id.clone();
        let workspace_key = claimed.automation.workspace_key.clone();
        let title = claimed.automation.title.clone();
        self.add_in_flight(
            &run_id,
            InFlight {
                automation_id: automation_id.clone(),
                workspace_key: workspace_key.clone(),
                trigger: "manual".to_owned(),
            },
        );
        let result = dispatch_automation_run(
            &self.service,
            kernel,
            &claimed.automation,
            &claimed.run,
            self.bot_bridge().as_deref(),
        );
        if self.is_disposing() {
            self.remove_in_flight(&run_id);
            return;
        }
        self.remove_in_flight(&run_id);
        let now = self.service.now();
        match result {
            Ok(session_id) => {
                let _ = self
                    .service
                    .mark_manual_run_dispatched(&run_id, Some(&session_id), now);
                let _ = self.service.mark_run_outcome(&run_id, "running", None);
                self.deliver_bot_target_guarded(
                    &automation_id,
                    &workspace_key,
                    &title,
                    &format!("立即运行已派发（run={run_id}，session={session_id}）。"),
                    true,
                    &format!("{run_id}:dispatched"),
                    now,
                );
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
                let brief = crate::bots::truncate_utf8_chars(&error, 500);
                self.deliver_bot_target_guarded(
                    &automation_id,
                    &workspace_key,
                    &title,
                    &format!("立即运行派发失败（run={run_id}）：{brief}"),
                    false,
                    &format!("{run_id}:dispatch-failed"),
                    now,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_bot_target_guarded(
        &self,
        automation_id: &str,
        workspace_key: &str,
        title: &str,
        summary: &str,
        succeeded: bool,
        run_id: &str,
        now_ms: i64,
    ) {
        let target = match self
            .service
            .get_bot_delivery_target(automation_id, Some(workspace_key))
        {
            Ok(Some(target)) => target,
            Ok(None) => return,
            Err(error) => {
                crate::logging::warn(
                    "automation",
                    &format!(
                        "读取 Bot 投递目标失败 automation={automation_id} run={run_id}：{error}"
                    ),
                );
                return;
            }
        };
        match crate::bots::deliver_automation_bot_target(
            &self.bot_config_dir,
            self.http_transport.as_ref(),
            &self.bot_credential_resolver,
            &target,
            title,
            summary,
            succeeded,
            run_id,
            now_ms,
        ) {
            Ok(outcome) => crate::logging::info(
                "automation",
                &format!(
                    "Bot 投递成功 automation={automation_id} run={run_id} status={} profile={}",
                    outcome.status, outcome.link_profile
                ),
            ),
            Err(error) => crate::logging::warn(
                "automation",
                &format!(
                    "Bot 投递失败 automation={automation_id} run={run_id}：{}",
                    error.message
                ),
            ),
        }
    }
}

pub struct AutomationScheduler {
    inner: Arc<SchedulerInner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AutomationScheduler {
    pub fn start(service: Arc<AutomationService>) -> Arc<Self> {
        let bot_config_dir = crate::paths::ShellPaths::resolve()
            .map(|p| p.config_dir().to_path_buf())
            .unwrap_or_default();
        Self::start_with_bot_delivery(
            service,
            Arc::new(crate::http::CurlTransport),
            bot_config_dir,
            crate::bots::default_bot_credential_resolver(),
        )
    }

    /// 显式注入 HTTP 传输、Bot 配置目录与凭据解析器（供宿主装配或测试 mock）。
    pub fn start_with_bot_delivery(
        service: Arc<AutomationService>,
        http_transport: Arc<dyn HttpTransport>,
        bot_config_dir: PathBuf,
        bot_credential_resolver: BotCredentialResolver,
    ) -> Arc<Self> {
        Self::start_with_bot_delivery_and_bridge(
            service,
            http_transport,
            bot_config_dir,
            bot_credential_resolver,
            None,
        )
    }

    /// 显式注入 HTTP 传输、Bot 配置目录、凭据解析器及共享 `BotReverseBridge`。
    pub fn start_with_bot_delivery_and_bridge(
        service: Arc<AutomationService>,
        http_transport: Arc<dyn HttpTransport>,
        bot_config_dir: PathBuf,
        bot_credential_resolver: BotCredentialResolver,
        bot_bridge: Option<Arc<crate::bots::BotReverseBridge>>,
    ) -> Arc<Self> {
        let inner = Arc::new(SchedulerInner {
            service,
            kernel_slot: Mutex::new(None),
            control: (Mutex::new(ControlState::default()), Condvar::new()),
            in_flight: Mutex::new(HashMap::new()),
            http_transport,
            bot_config_dir,
            bot_credential_resolver,
            bot_bridge: Mutex::new(bot_bridge),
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

    /// 绑定与 `Host::spawn_kernel` 的 `ReverseRouter` 共享的实时 `BotReverseBridge`。
    pub fn set_bot_bridge(&self, bot_bridge: Option<Arc<crate::bots::BotReverseBridge>>) {
        *self
            .inner
            .bot_bridge
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = bot_bridge;
    }

    /// 供会话终态回调通知 `botDeliveryTarget`；投递失败仅记录脱敏告警，不影响 SQLite 终态。
    #[allow(clippy::too_many_arguments)]
    pub fn notify_terminal_outcome(
        &self,
        automation_id: &str,
        workspace_key: &str,
        title: &str,
        summary: &str,
        succeeded: bool,
        run_id: &str,
    ) {
        let now = self.inner.service.now();
        self.inner.deliver_bot_target_guarded(
            automation_id,
            workspace_key,
            title,
            summary,
            succeeded,
            run_id,
            now,
        );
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
        let title = claimed.automation.title.clone();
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
            self.inner.bot_bridge().as_deref(),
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
                if self
                    .inner
                    .service
                    .get_bot_delivery_target(&automation_id, Some(&workspace_key))
                    .ok()
                    .flatten()
                    .is_some()
                {
                    let inner = self.inner.clone();
                    let delivery_run_id = format!("{run_id}:dispatched");
                    let summary = format!("立即运行已派发（run={run_id}，session={session_id}）。");
                    let _ = thread::Builder::new()
                        .name("nibi-automation-bot-delivery".to_owned())
                        .spawn(move || {
                            inner.deliver_bot_target_guarded(
                                &automation_id,
                                &workspace_key,
                                &title,
                                &summary,
                                true,
                                &delivery_run_id,
                                now,
                            );
                        });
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
                if self
                    .inner
                    .service
                    .get_bot_delivery_target(&automation_id, Some(&workspace_key))
                    .ok()
                    .flatten()
                    .is_some()
                {
                    let inner = self.inner.clone();
                    let delivery_run_id = format!("{run_id}:dispatch-failed");
                    let brief = crate::bots::truncate_utf8_chars(&error, 500);
                    let summary = format!("立即运行派发失败（run={run_id}）：{brief}");
                    let _ = thread::Builder::new()
                        .name("nibi-automation-bot-delivery".to_owned())
                        .spawn(move || {
                            inner.deliver_bot_target_guarded(
                                &automation_id,
                                &workspace_key,
                                &title,
                                &summary,
                                false,
                                &delivery_run_id,
                                now,
                            );
                        });
                }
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

fn register_bot_reply_target_guarded(
    bot_bridge: &crate::bots::BotReverseBridge,
    automation_id: &str,
    session_id: &str,
    target_val: &Value,
) {
    let target = match crate::bots::parse_bot_delivery_target(target_val) {
        Ok(target) => target,
        Err(error) => {
            crate::logging::warn(
                "automation",
                &format!(
                    "解析 Bot 回复目标失败 automation={automation_id} session={session_id}：{}",
                    crate::logging::redact_log_text(&error.message)
                ),
            );
            return;
        }
    };
    if let Err(error) = bot_bridge.register_reply_target(session_id, None, target) {
        crate::logging::warn(
            "automation",
            &format!(
                "注册 Bot 回复目标失败 automation={automation_id} session={session_id}：{}",
                crate::logging::redact_log_text(&error.message)
            ),
        );
    }
}

fn dispatch_automation_run(
    service: &AutomationService,
    kernel: &KernelClient,
    automation: &AutomationRecord,
    run: &AutomationRun,
    bot_bridge: Option<&crate::bots::BotReverseBridge>,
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
    // 必须在 kernel.send_text 之前注册回复目标（键为 task_id == session_id），
    // 否则内核回合早期发起 bot/channel/reply 反向 RPC 会因找不到绑定而 fail-closed。
    if let (Some(bridge), Some(target_val)) = (bot_bridge, bot_delivery_target.as_ref()) {
        register_bot_reply_target_guarded(
            bridge,
            &automation.automation_id,
            &session_id,
            target_val,
        );
    }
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

    struct NoRedirectMockTransport {
        requests: Arc<Mutex<Vec<crate::http::HttpRequest>>>,
        response: Result<crate::http::HttpResponse, String>,
    }

    impl HttpTransport for NoRedirectMockTransport {
        fn execute(
            &self,
            _request: &crate::http::HttpRequest,
        ) -> Result<crate::http::HttpResponse, String> {
            panic!("Automation Bot delivery MUST call execute_no_redirect");
        }

        fn execute_no_redirect(
            &self,
            request: &crate::http::HttpRequest,
        ) -> Result<crate::http::HttpResponse, String> {
            self.requests.lock().unwrap().push(request.clone());
            self.response.clone()
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "nibi-gpui-auto-sched-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn write_feishu_webhook_channel(config_dir: &Path) {
        let channel = crate::bots::BotChannelConfig {
            id: "fs-auto".to_owned(),
            name: "Automation Feishu".to_owned(),
            kind: crate::bots::BotChannelKind::FeishuLark,
            enabled: true,
            region: crate::bots::FeishuRegion::Feishu,
            app_id: None,
            default_chat_id: Some("oc_auto".to_owned()),
            webhook_url: Some("http://127.0.0.1:18082/hook?token=AUTO_URL_SECRET".to_owned()),
            auth_header_name: None,
            credential_ref: None,
            signing_secret_ref: Some(crate::bots::build_bot_signing_secret_ref("fs-auto")),
            secret_hint: Some(crate::bots::mask_secret("AUTO_SIGN_SECRET")),
            allow_group_threads: true,
            allow_loopback_http: true,
            updated_at_ms: 1_760_000_000_000,
        };
        crate::bots::save_bot_channels(config_dir, &[channel]).expect("save bot channel");
    }

    fn test_resolver() -> BotCredentialResolver {
        Arc::new(|cred_ref| {
            (cred_ref == "bot:fs-auto:webhook-secret").then(|| "AUTO_SIGN_SECRET".to_owned())
        })
    }

    #[test]
    fn terminal_outcome_skips_when_unbound_and_survives_http_error() {
        let dir = temp_dir("terminal");
        std::fs::create_dir_all(&dir).expect("mkdir");
        write_feishu_webhook_channel(&dir);
        let service = Arc::new(
            AutomationService::open(&dir.join("tasks-index.sqlite")).expect("open sqlite"),
        );

        let unbound = service
            .create(crate::automation::AutomationCreateParams {
                title: "NoBot".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(60),
                prompt: "ping".to_owned(),
                workspace_path: dir.to_string_lossy().into_owned(),
                ..Default::default()
            })
            .expect("create unbound");
        let bound = service
            .create(crate::automation::AutomationCreateParams {
                title: "WithBot".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(60),
                prompt: "report".to_owned(),
                workspace_path: dir.to_string_lossy().into_owned(),
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "fs-auto",
                    "providerUserId": "ou_owner",
                    "chatType": "private"
                })),
                ..Default::default()
            })
            .expect("create bound");
        service
            .upsert_run_claimed(
                "run-term-1",
                &bound.automation_id,
                &bound.workspace_key,
                bound.next_run_at,
                "schedule",
                None,
            )
            .expect("insert run");
        service
            .mark_run_outcome("run-term-1", "succeeded", None)
            .expect("mark succeeded");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(NoRedirectMockTransport {
            requests: requests.clone(),
            response: Ok(crate::http::HttpResponse {
                status: 500,
                headers: Vec::new(),
                body: b"server error".to_vec(),
            }),
        });
        let scheduler = AutomationScheduler::start_with_bot_delivery(
            service.clone(),
            transport,
            dir.clone(),
            test_resolver(),
        );

        // 未绑定 botDeliveryTarget 不发起任何出站请求
        scheduler.notify_terminal_outcome(
            &unbound.automation_id,
            &unbound.workspace_key,
            "NoBot",
            "done",
            true,
            "run-unbound",
        );
        assert!(requests.lock().unwrap().is_empty());

        // HTTP 500 不篡改 SQLite 中已落库的 run outcome
        scheduler.notify_terminal_outcome(
            &bound.automation_id,
            &bound.workspace_key,
            "WithBot",
            "日报完成",
            true,
            "run-term-1",
        );
        assert_eq!(requests.lock().unwrap().len(), 1);
        let run = service.get_run("run-term-1").unwrap().unwrap();
        assert_eq!(run.outcome.as_deref(), Some("succeeded"));
        assert_eq!(run.error, None);

        scheduler.dispose();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn scheduled_automation_delivers_bot_card_and_survives_delivery_failure() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("scheduled");
        std::fs::create_dir_all(&dir).expect("mkdir");
        write_feishu_webhook_channel(&dir);

        let fake_kernel = dir.join("fake-kernel.sh");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":[[:space:]]*\([0-9][0-9]*\).*/\1/p')
  if [ -n "$id" ]; then
    printf '{"id":%s,"result":{"status":"accepted","result":{"sessionId":"s-auto-1"}}}\n' "$id"
  fi
done
"#;
        std::fs::write(&fake_kernel, script).expect("write fake kernel");
        std::fs::set_permissions(&fake_kernel, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake kernel");

        let kernel =
            KernelClient::spawn_with_binary(&fake_kernel, &dir).expect("spawn fake kernel");
        let service = Arc::new(
            AutomationService::open(&dir.join("tasks-index.sqlite")).expect("open sqlite"),
        );

        let ok_auto = service
            .create(crate::automation::AutomationCreateParams {
                title: "Daily Digest".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(60),
                prompt: "生成日报".to_owned(),
                model_selection: Some(json!({
                    "providerId": "nibi-agent",
                    "modelId": "GLM-5.4",
                    "options": {"reasoningLevel": "high"}
                })),
                workspace_path: dir.to_string_lossy().into_owned(),
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "fs-auto",
                    "providerUserId": "oc_team",
                    "chatType": "group",
                    "threadId": "om_thread_1"
                })),
                ..Default::default()
            })
            .expect("create ok automation");
        let due_at = ok_auto.next_run_at.expect("next_run_at") + 1_000;

        let ok_requests = Arc::new(Mutex::new(Vec::new()));
        let ok_scheduler = AutomationScheduler::start_with_bot_delivery(
            service.clone(),
            Arc::new(NoRedirectMockTransport {
                requests: ok_requests.clone(),
                response: Ok(crate::http::HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: br#"{"code":0,"data":{"message_id":"om_auto_1"}}"#.to_vec(),
                }),
            }),
            dir.clone(),
            test_resolver(),
        );
        ok_scheduler.set_kernel(Some(kernel.clone()));
        ok_scheduler.tick_once(due_at).expect("tick ok");

        let sent = ok_requests.lock().unwrap();
        assert_eq!(sent.len(), 1);
        let payload: Value = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(payload["msg_type"], "interactive");
        assert_eq!(
            payload["card"]["header"]["title"]["content"],
            "Daily Digest"
        );
        assert!(payload.get("sign").is_some());
        drop(sent);

        let ok_run_id = schedule_run_id(&ok_auto.automation_id, ok_auto.next_run_at.unwrap());
        let ok_run = service.get_run(&ok_run_id).unwrap().expect("ok run");
        assert_eq!(ok_run.dispatch_status, "dispatched");
        assert_eq!(ok_run.session_id.as_deref(), Some("s-auto-1"));
        ok_scheduler.dispose();

        // 投递返回 302 失败时，SQLite run 仍保持 dispatched，不被破坏
        let fail_auto = service
            .create(crate::automation::AutomationCreateParams {
                title: "Redirect Fail Digest".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(60),
                prompt: "生成周报".to_owned(),
                model_selection: Some(json!({
                    "providerId": "nibi-agent",
                    "modelId": "GLM-5.4",
                    "options": {"reasoningLevel": "high"}
                })),
                workspace_path: dir.to_string_lossy().into_owned(),
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "fs-auto",
                    "providerUserId": "ou_owner",
                    "chatType": "private"
                })),
                ..Default::default()
            })
            .expect("create fail automation");
        let fail_due_at = fail_auto.next_run_at.expect("next_run_at") + 1_000;
        let fail_requests = Arc::new(Mutex::new(Vec::new()));
        let fail_scheduler = AutomationScheduler::start_with_bot_delivery(
            service.clone(),
            Arc::new(NoRedirectMockTransport {
                requests: fail_requests.clone(),
                response: Ok(crate::http::HttpResponse {
                    status: 302,
                    headers: vec![("Location".to_owned(), "http://169.254.169.254/".to_owned())],
                    body: Vec::new(),
                }),
            }),
            dir.clone(),
            test_resolver(),
        );
        fail_scheduler.set_kernel(Some(kernel.clone()));
        fail_scheduler.tick_once(fail_due_at).expect("tick fail");

        assert_eq!(fail_requests.lock().unwrap().len(), 1);
        let fail_run_id = schedule_run_id(&fail_auto.automation_id, fail_auto.next_run_at.unwrap());
        let fail_run = service.get_run(&fail_run_id).unwrap().expect("fail run");
        assert_eq!(fail_run.dispatch_status, "dispatched");
        assert_eq!(fail_run.session_id.as_deref(), Some("s-auto-1"));
        assert_eq!(fail_run.error, None);
        let fresh_auto = service
            .get(&fail_auto.automation_id, None)
            .unwrap()
            .expect("automation");
        assert_eq!(fresh_auto.run_count, 1);
        assert_eq!(fresh_auto.dispatch_status, "dispatched");

        fail_scheduler.dispose();
        kernel.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_bot_reply_target_invalid_payload_does_not_bind() {
        let dir = temp_dir("invalid-target");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(NoRedirectMockTransport {
            requests: requests.clone(),
            response: Ok(crate::http::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"code":0,"data":{"message_id":"om_unused"}}"#.to_vec(),
            }),
        });
        let bridge = Arc::new(crate::bots::BotReverseBridge::new(
            dir.clone(),
            transport,
            test_resolver(),
            Arc::new(crate::bots::TopicResourceStore::default()),
        ));

        register_bot_reply_target_guarded(
            &bridge,
            "auto-invalid",
            "s-invalid",
            &json!({
                "provider": "feishu",
                "botId": "fs-auto",
                "token": "sk-fake-secret-999"
            }),
        );
        let req = crate::bots::ChannelReplyRequest {
            task_id: "s-invalid".to_owned(),
            input_id: "in-invalid".to_owned(),
            authorization_id: None,
            tool_call_id: "tc-invalid".to_owned(),
            parts: vec![crate::bots::ChannelReplyPart::Text("hi".to_owned())],
        };
        let err = bridge
            .handle_channel_reply(&req)
            .expect_err("invalid target must not register");
        assert_eq!(err.kind, crate::bots::BotErrorKind::InvalidConfig);
        assert!(!err.message.contains("sk-fake-secret-999"));
        assert!(requests.lock().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn shared_bot_bridge_registers_before_send_text_and_delivers_channel_reply() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("shared-bridge");
        std::fs::create_dir_all(&dir).expect("mkdir");
        write_feishu_webhook_channel(&dir);
        let replies_log = dir.join("reverse-replies.jsonl");

        // fake kernel 在收到 sendText 后立即反向调用 bot/channel/reply 并等待响应，
        // 从而严格验证 register_reply_target 已在 kernel.send_text 发出前完成。
        let fake_kernel = dir.join("fake-kernel-reverse.sh");
        let script = format!(
            r#"#!/bin/sh
REPLIES_LOG='{}'
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":[[:space:]]*\([0-9][0-9]*\).*/\1/p')
  if [ -z "$id" ]; then
    continue
  fi
  case "$line" in
    *'"type":"sendText"'*|*'"type": "sendText"'*)
      sid=$(printf '%s\n' "$line" | sed -n 's/.*"sessionId":[[:space:]]*"\([^"]*\)".*/\1/p')
      rev_id=$((9000 + id))
      printf '{{"id":%s,"method":"bot/channel/reply","params":{{"taskId":"%s","inputId":"in-rev-%s","toolCallId":"tc-rev-%s","parts":[{{"type":"text","text":"shared-bridge-reply-%s"}}]}}}}\n' "$rev_id" "$sid" "$id" "$id" "$sid"
      IFS= read -r reply_line
      printf '%s\n' "$reply_line" >> "$REPLIES_LOG"
      printf '{{"id":%s,"result":{{"status":"accepted","result":{{"sessionId":"%s"}}}}}}\n' "$id" "$sid"
      ;;
    *'"session/lifecycle/ensureReady"'*)
      printf '{{"id":%s,"result":{{"completed":true}}}}\n' "$id"
      ;;
    *)
      printf '{{"id":%s,"result":{{"status":"accepted","result":{{"sessionId":"s-auto-shared"}}}}}}\n' "$id"
      ;;
  esac
done
"#,
            replies_log.display()
        );
        std::fs::write(&fake_kernel, script).expect("write fake kernel");
        std::fs::set_permissions(&fake_kernel, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake kernel");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let transport = Arc::new(NoRedirectMockTransport {
            requests: requests.clone(),
            response: Ok(crate::http::HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: br#"{"code":0,"data":{"message_id":"om_shared_1"}}"#.to_vec(),
            }),
        });
        let bridge = Arc::new(crate::bots::BotReverseBridge::new(
            dir.clone(),
            transport.clone(),
            test_resolver(),
            Arc::new(crate::bots::TopicResourceStore::default()),
        ));
        let router = Arc::new(crate::reverse::ReverseRouter::new().with_bot_bridge(bridge.clone()));
        let kernel = KernelClient::spawn_with_binary_and_router(&fake_kernel, &dir, router)
            .expect("spawn fake kernel with shared router");
        let service = Arc::new(
            AutomationService::open(&dir.join("tasks-index.sqlite")).expect("open sqlite"),
        );

        let sched_auto = service
            .create(crate::automation::AutomationCreateParams {
                title: "Shared Scheduled".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(60),
                prompt: "触发定时回复".to_owned(),
                model_selection: Some(json!({
                    "providerId": "nibi-agent",
                    "modelId": "GLM-5.4",
                    "options": {"reasoningLevel": "high"}
                })),
                workspace_path: dir.to_string_lossy().into_owned(),
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "fs-auto",
                    "providerUserId": "oc_shared",
                    "chatType": "group",
                    "threadId": "om_thread_shared"
                })),
                ..Default::default()
            })
            .expect("create scheduled automation");
        let manual_auto = service
            .create(crate::automation::AutomationCreateParams {
                title: "Shared Manual".to_owned(),
                cron_expr: "0 9 * * *".to_owned(),
                relative_delay_minutes: Some(180),
                prompt: "触发手动回复".to_owned(),
                model_selection: Some(json!({
                    "providerId": "nibi-agent",
                    "modelId": "GLM-5.4",
                    "options": {"reasoningLevel": "high"}
                })),
                target_task_id: Some("s-manual-shared".to_owned()),
                workspace_path: dir.to_string_lossy().into_owned(),
                bot_delivery_target: Some(json!({
                    "provider": "feishu",
                    "botId": "fs-auto",
                    "providerUserId": "ou_shared_manual",
                    "chatType": "private"
                })),
                ..Default::default()
            })
            .expect("create manual automation");
        service
            .upsert_run_claimed(
                "run-manual-shared",
                &manual_auto.automation_id,
                &manual_auto.workspace_key,
                None,
                "manual",
                None,
            )
            .expect("queue manual run");

        // 不启动后台 run_loop，确保 tick_once 与 fake kernel 的 stdin/stdout 严格串行无竞态
        let inner = Arc::new(SchedulerInner {
            service: service.clone(),
            kernel_slot: Mutex::new(Some(kernel.clone())),
            control: (Mutex::new(ControlState::default()), Condvar::new()),
            in_flight: Mutex::new(HashMap::new()),
            http_transport: transport.clone(),
            bot_config_dir: dir.clone(),
            bot_credential_resolver: test_resolver(),
            bot_bridge: Mutex::new(None),
        });
        let scheduler = AutomationScheduler {
            inner,
            thread: Mutex::new(None),
        };
        scheduler.set_bot_bridge(Some(bridge.clone()));
        assert!(Arc::ptr_eq(
            &scheduler.inner.bot_bridge().expect("bridge wired"),
            &bridge
        ));

        let wired_scheduler = AutomationScheduler::start_with_bot_delivery_and_bridge(
            service.clone(),
            transport,
            dir.clone(),
            test_resolver(),
            Some(bridge.clone()),
        );
        assert!(Arc::ptr_eq(
            &wired_scheduler.inner.bot_bridge().expect("bridge injected"),
            &bridge
        ));
        wired_scheduler.dispose();

        let due_at = sched_auto.next_run_at.expect("next_run_at") + 1_000;
        scheduler.tick_once(due_at).expect("tick scheduled+manual");

        let raw_replies = std::fs::read_to_string(&replies_log).expect("read reverse replies");
        let reply_lines: Vec<Value> = raw_replies
            .lines()
            .map(|line| serde_json::from_str(line).expect("parse reverse reply json"))
            .collect();
        assert_eq!(reply_lines.len(), 2, "expected scheduled + manual replies");
        for line in &reply_lines {
            let serialized = line.to_string();
            assert!(!serialized.contains("AUTO_URL_SECRET"));
            assert!(!serialized.contains("AUTO_SIGN_SECRET"));
            assert_eq!(line["result"]["delivered"], true);
            assert_eq!(line["result"]["channelId"], "fs-auto");
            assert_eq!(line["result"]["providerMessageId"], "om_shared_1");
            assert_eq!(line["result"]["linkProfile"], crate::bots::BOT_LINK_PROFILE);
        }

        // 每个派发触发 1 次 bot/channel/reply + 1 次派发后通知卡片，共 4 次 execute_no_redirect
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 4);
        let bodies: Vec<String> = captured
            .iter()
            .map(|req| String::from_utf8_lossy(req.body.as_deref().unwrap_or(&[])).into_owned())
            .collect();
        assert!(
            bodies
                .iter()
                .any(|b| b.contains("shared-bridge-reply-s-auto-shared"))
        );
        assert!(
            bodies
                .iter()
                .any(|b| b.contains("shared-bridge-reply-s-manual-shared"))
        );
        for body in &bodies {
            assert!(!body.contains("AUTO_URL_SECRET"));
            assert!(!body.contains("AUTO_SIGN_SECRET"));
        }
        drop(captured);

        scheduler.dispose();
        kernel.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
