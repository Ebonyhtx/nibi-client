//! 纯 Rust 崩溃退避预算、原子元数据持久化（Unix `0600`）、`status`/`stop`/`restart` 语义
//! 与平台服务单元模板生成器（systemd / launchd / schtasks，仅生成不擅自安装）。
//!
//! 对齐 `packages/nibi-server-cli/src/supervisor/crashBudget.ts` 与 `contracts.ts`：
//! 滚动窗口 `CRASH_WINDOW_MS = 5 分钟`，退避序列 `[1s, 2s, 4s, 8s, 16s]`，超限熔断停止拉起。
//! 安全红线：状态文件与 PID 文件权限为 Unix `0600`，绝不写入或记录 ingress token。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_exec_server::Activity;
use nibi_kernel_fs::{
    FileMode, NODE_RENAME_RETRY, ParentDir, TempName, WriteOptions, atomic_write,
    create_private_dir_all, process_alive, read_optional, remove_optional,
};
use serde_json::{Value, json};

use crate::serve::args::{ServeArgs, ServicePlatform};

pub(crate) const SERVER_CLI_PROTOCOL_VERSION: u32 = 1;
pub(crate) const CRASH_WINDOW_MS: u64 = 5 * 60_000;
pub(crate) const CRASH_BACKOFF_MS: [u64; 5] = [1_000, 2_000, 4_000, 8_000, 16_000];
pub(crate) const CORE_STOP_GRACE_TIMEOUT_MS: u64 = 5_000;
pub(crate) const CORE_KILL_TIMEOUT_MS: u64 = 10_000;
pub(crate) const CONTROL_CLOSE_TIMEOUT_MS: u64 = 2_000;
pub(crate) const SERVER_STOP_WAIT_TIMEOUT_MS: u64 =
    CORE_STOP_GRACE_TIMEOUT_MS + CORE_KILL_TIMEOUT_MS + CONTROL_CLOSE_TIMEOUT_MS + 3_000;

const STATE_FILE_NAME: &str = "state.json";
const PID_FILE_NAME: &str = "server.pid";
const STOP_REQUEST_FILE_NAME: &str = "stop.request";
const GENERATED_TOKEN_FILE_NAME: &str = "auth.token";
const WORKER_STATUS_FILE_NAME: &str = "worker.json";
const MAX_EXIT_REASON_CHARS: usize = 500;
const MAX_WORKER_STDERR_BYTES: usize = 4 * 1024;

const PRIVATE_WRITE: WriteOptions = WriteOptions {
    mode: FileMode::Private,
    temp_name: TempName::Hidden,
    parent: ParentDir::Create,
    rename_retry: NODE_RENAME_RETRY,
};

/// 生命周期状态（对齐 `lifecycleStateSchema` 并补充守护恢复/耗尽语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LifecycleState {
    Starting,
    Ready,
    Recovering,
    Stopping,
    StopFailed,
    Stopped,
    Crashed,
    Failed,
    CrashLoopStopped,
}

impl LifecycleState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Recovering => "recovering",
            Self::Stopping => "stopping",
            Self::StopFailed => "stop-failed",
            Self::Stopped => "stopped",
            Self::Crashed => "crashed",
            Self::Failed => "failed",
            Self::CrashLoopStopped => "crash-loop-stopped",
        }
    }

    fn from_str(raw: &str) -> Self {
        match raw {
            "starting" => Self::Starting,
            "ready" => Self::Ready,
            "recovering" => Self::Recovering,
            "stopping" => Self::Stopping,
            "stop-failed" => Self::StopFailed,
            "crashed" => Self::Crashed,
            "failed" => Self::Failed,
            "crash-loop-stopped" => Self::CrashLoopStopped,
            _ => Self::Stopped,
        }
    }

    fn is_live_state(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Ready | Self::Recovering | Self::Stopping
        )
    }
}

/// 崩溃记录结果（对齐 `CrashBudget.recordCrash()`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CrashDecision {
    pub should_restart: bool,
    pub delay_ms: u64,
    pub exhausted: bool,
}

/// 崩溃预算快照（对齐 `crashBudgetSchema`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CrashBudgetSnapshot {
    pub window_started_at: Option<u64>,
    pub crash_count: u32,
    pub next_restart_delay_ms: u64,
    pub exhausted: bool,
}

impl CrashBudgetSnapshot {
    pub(crate) fn to_json(self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(started) = self.window_started_at {
            map.insert("windowStartedAt".to_owned(), json!(started));
        }
        map.insert("crashCount".to_owned(), json!(self.crash_count));
        map.insert(
            "nextRestartDelayMs".to_owned(),
            json!(self.next_restart_delay_ms),
        );
        map.insert("exhausted".to_owned(), json!(self.exhausted));
        Value::Object(map)
    }

    fn from_json(value: &Value) -> Self {
        let window_started_at = value.get("windowStartedAt").and_then(Value::as_u64);
        let crash_count = value
            .get("crashCount")
            .and_then(Value::as_u64)
            .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
        let next_restart_delay_ms = value
            .get("nextRestartDelayMs")
            .and_then(Value::as_u64)
            .unwrap_or(CRASH_BACKOFF_MS[0]);
        let exhausted = value
            .get("exhausted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Self {
            window_started_at,
            crash_count,
            next_restart_delay_ms,
            exhausted,
        }
    }
}

/// 滚动时间窗崩溃预算器（精确对齐 `packages/nibi-server-cli/src/supervisor/crashBudget.ts`）。
#[derive(Debug, Clone, Default)]
pub(crate) struct CrashBudget {
    window_started_at: Option<u64>,
    crash_count: u32,
}

impl CrashBudget {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn record_crash(&mut self, now_ms: u64) -> CrashDecision {
        if self
            .window_started_at
            .is_none_or(|started| now_ms.saturating_sub(started) >= CRASH_WINDOW_MS)
        {
            self.window_started_at = Some(now_ms);
            self.crash_count = 0;
        }
        let index = self.crash_count as usize;
        self.crash_count = self.crash_count.saturating_add(1);
        let delay_ms = CRASH_BACKOFF_MS[index.min(CRASH_BACKOFF_MS.len() - 1)];
        let exhausted = index >= CRASH_BACKOFF_MS.len();
        CrashDecision {
            should_restart: !exhausted,
            delay_ms,
            exhausted,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.window_started_at = None;
        self.crash_count = 0;
    }

    pub(crate) fn snapshot(&mut self, now_ms: u64) -> CrashBudgetSnapshot {
        if self
            .window_started_at
            .is_some_and(|started| now_ms.saturating_sub(started) >= CRASH_WINDOW_MS)
        {
            self.reset();
        }
        let next_restart_delay_ms = CRASH_BACKOFF_MS
            .get(self.crash_count as usize)
            .copied()
            .unwrap_or(0);
        CrashBudgetSnapshot {
            window_started_at: self.window_started_at,
            crash_count: self.crash_count,
            next_restart_delay_ms,
            exhausted: (self.crash_count as usize) > CRASH_BACKOFF_MS.len(),
        }
    }
}

/// 持久化状态元数据（不含任何敏感 token）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersistedStatus {
    pub state: LifecycleState,
    pub pid: Option<u32>,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub version: String,
    pub generation: u64,
    pub started_at: Option<u64>,
    pub last_exit_reason: Option<String>,
    pub service_registered: bool,
    pub running_task_count: u64,
    pub crash_budget: CrashBudgetSnapshot,
    pub updated_at: u64,
}

impl PersistedStatus {
    pub(crate) fn stopped(version: impl Into<String>, now_ms: u64) -> Self {
        Self {
            state: LifecycleState::Stopped,
            pid: None,
            port: None,
            host: None,
            version: version.into(),
            generation: 0,
            started_at: None,
            last_exit_reason: None,
            service_registered: false,
            running_task_count: 0,
            crash_budget: CrashBudgetSnapshot {
                window_started_at: None,
                crash_count: 0,
                next_restart_delay_ms: CRASH_BACKOFF_MS[0],
                exhausted: false,
            },
            updated_at: now_ms,
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "protocolVersion": SERVER_CLI_PROTOCOL_VERSION,
            "state": self.state.as_str(),
            "pid": self.pid,
            "port": self.port,
            "host": self.host,
            "version": self.version,
            "generation": self.generation,
            "startedAt": self.started_at,
            "lastExitReason": self.last_exit_reason,
            "serviceRegistered": self.service_registered,
            "runningTaskCount": self.running_task_count,
            "crashBudget": self.crash_budget.to_json(),
            "updatedAt": self.updated_at,
        })
    }

    fn from_json(value: &Value, fallback_version: &str, now_ms: u64) -> Self {
        let state = value
            .get("state")
            .and_then(Value::as_str)
            .map_or(LifecycleState::Stopped, LifecycleState::from_str);
        let pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0);
        let port = value
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok());
        let host = value
            .get("host")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let version = value
            .get("version")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_version)
            .to_owned();
        let generation = value.get("generation").and_then(Value::as_u64).unwrap_or(0);
        let started_at = value.get("startedAt").and_then(Value::as_u64);
        let last_exit_reason = value
            .get("lastExitReason")
            .and_then(Value::as_str)
            .map(|s| s.chars().take(500).collect::<String>());
        let service_registered = value
            .get("serviceRegistered")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let running_task_count = value
            .get("runningTaskCount")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let crash_budget = value.get("crashBudget").map_or_else(
            || CrashBudgetSnapshot {
                window_started_at: None,
                crash_count: 0,
                next_restart_delay_ms: CRASH_BACKOFF_MS[0],
                exhausted: false,
            },
            CrashBudgetSnapshot::from_json,
        );
        let updated_at = value
            .get("updatedAt")
            .and_then(Value::as_u64)
            .unwrap_or(now_ms);
        Self {
            state,
            pid,
            port,
            host,
            version,
            generation,
            started_at,
            last_exit_reason,
            service_registered,
            running_task_count,
            crash_budget,
            updated_at,
        }
    }
}

/// 严格对齐规格 §3 的空闲判定：仅当连接数、在途调用数与活跃流数（含 MCP 事件流）均为 0 时才视为空闲。
#[allow(dead_code)] // 供 daemon 空闲回收调用
pub(crate) fn is_idle(activity: Activity) -> bool {
    activity.clients == 0 && activity.calls == 0 && activity.streams == 0
}

pub(crate) fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

pub(crate) fn pid_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(PID_FILE_NAME)
}

pub(crate) fn stop_request_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STOP_REQUEST_FILE_NAME)
}

/// 将自动生成的高熵 ingress token 单独以 `0600` 权限落盘，绝不混入 `state.json` 或日志。
pub(crate) async fn persist_generated_token(
    state_dir: &Path,
    token: &nibi_kernel_base::secret::RedactedString,
) -> anyhow::Result<PathBuf> {
    create_private_dir_all(state_dir).await?;
    let path = state_dir.join(GENERATED_TOKEN_FILE_NAME);
    atomic_write(
        &path,
        format!("{}\n", token.expose()).as_bytes(),
        PRIVATE_WRITE,
    )
    .await
    .with_context(|| format!("failed to write generated token file {}", path.display()))?;
    Ok(path)
}

/// 原子持久化状态与 PID 元数据（目录 `0700`，文件 `0600`）。
pub(crate) async fn persist_status(
    state_dir: &Path,
    status: &PersistedStatus,
) -> anyhow::Result<()> {
    create_private_dir_all(state_dir).await?;
    let bytes = serde_json::to_vec_pretty(&status.to_json())?;
    let state_path = state_file_path(state_dir);
    atomic_write(&state_path, &bytes, PRIVATE_WRITE)
        .await
        .with_context(|| format!("failed to write state file {}", state_path.display()))?;

    let pid_path = pid_file_path(state_dir);
    if let Some(pid) = status.pid {
        atomic_write(&pid_path, format!("{pid}\n").as_bytes(), PRIVATE_WRITE)
            .await
            .with_context(|| format!("failed to write pid file {}", pid_path.display()))?;
    } else {
        remove_optional(&pid_path).await?;
    }
    Ok(())
}

/// 读取状态并核对 PID 真实存活状态。
pub(crate) async fn read_status(
    state_dir: &Path,
    fallback_version: &str,
    clock: &dyn Clock,
) -> anyhow::Result<PersistedStatus> {
    let now_ms = clock.now_ms();
    let Some(bytes) = read_optional(&state_file_path(state_dir)).await? else {
        return Ok(PersistedStatus::stopped(fallback_version, now_ms));
    };
    let parsed: Value =
        serde_json::from_slice(&bytes).with_context(|| "corrupted serve state.json")?;
    let mut status = PersistedStatus::from_json(&parsed, fallback_version, now_ms);
    if status.state.is_live_state() {
        let alive = status.pid.is_some_and(process_alive);
        if !alive {
            status.state = LifecycleState::Stopped;
            status.pid = None;
            status.port = None;
            status.host = None;
            status.running_task_count = 0;
        }
    }
    Ok(status)
}

pub(crate) async fn has_stop_request(state_dir: &Path) -> bool {
    nibi_kernel_fs::exists(&stop_request_path(state_dir)).await
}

pub(crate) async fn clear_stop_request(state_dir: &Path) -> anyhow::Result<()> {
    remove_optional(&stop_request_path(state_dir)).await?;
    Ok(())
}

/// 写入优雅停止标记，并按 `wait` 决定是否等待目标进程退出。
pub(crate) async fn request_stop(
    state_dir: &Path,
    version: &str,
    wait: bool,
    timeout: Duration,
    clock: &dyn Clock,
) -> anyhow::Result<PersistedStatus> {
    let current = read_status(state_dir, version, clock).await?;
    if !current.state.is_live_state() {
        clear_stop_request(state_dir).await?;
        let stopped = PersistedStatus::stopped(version, clock.now_ms());
        return Ok(stopped);
    }
    create_private_dir_all(state_dir).await?;
    atomic_write(
        &stop_request_path(state_dir),
        format!("stop:{}\n", clock.now_ms()).as_bytes(),
        PRIVATE_WRITE,
    )
    .await?;

    let Some(pid) = current.pid else {
        clear_stop_request(state_dir).await?;
        let stopped = PersistedStatus::stopped(version, clock.now_ms());
        persist_status(state_dir, &stopped).await?;
        return Ok(stopped);
    };

    if !wait {
        let mut stopping = current;
        stopping.state = LifecycleState::Stopping;
        stopping.updated_at = clock.now_ms();
        persist_status(state_dir, &stopping).await?;
        return Ok(stopping);
    }

    if wait_for_exit(pid, timeout).await {
        clear_stop_request(state_dir).await?;
        let stopped = PersistedStatus::stopped(version, clock.now_ms());
        persist_status(state_dir, &stopped).await?;
        Ok(stopped)
    } else {
        let mut failed = current;
        failed.state = LifecycleState::StopFailed;
        failed.last_exit_reason = Some("timed out waiting for serve process to exit".to_owned());
        failed.updated_at = clock.now_ms();
        persist_status(state_dir, &failed).await?;
        Ok(failed)
    }
}

/// 轮询等待目标 PID 退出（用于 `stop --wait` 与 `restart`）。
pub(crate) async fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if !process_alive(pid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(crate) fn worker_status_path(state_dir: &Path) -> PathBuf {
    state_dir.join(WORKER_STATUS_FILE_NAME)
}

/// 守护子进程（`--daemon-worker`）的私有状态文件，避免覆盖监督父进程独占的 `state.json` / `server.pid`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkerStatus {
    pub pid: u32,
    pub host: String,
    pub port: u16,
    pub generation: u64,
    pub started_at: u64,
}

impl WorkerStatus {
    fn to_json(&self) -> Value {
        json!({
            "pid": self.pid,
            "host": self.host,
            "port": self.port,
            "generation": self.generation,
            "startedAt": self.started_at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let pid = u32::try_from(value.get("pid").and_then(Value::as_u64)?).ok()?;
        let host = value
            .get("host")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?
            .to_owned();
        let port = u16::try_from(value.get("port").and_then(Value::as_u64)?).ok()?;
        let generation = value.get("generation").and_then(Value::as_u64)?;
        let started_at = value.get("startedAt").and_then(Value::as_u64).unwrap_or(0);
        Some(Self {
            pid,
            host,
            port,
            generation,
            started_at,
        })
    }
}

pub(crate) async fn persist_worker_status(
    state_dir: &Path,
    status: &WorkerStatus,
) -> anyhow::Result<()> {
    create_private_dir_all(state_dir).await?;
    let bytes = serde_json::to_vec_pretty(&status.to_json())?;
    let path = worker_status_path(state_dir);
    atomic_write(&path, &bytes, PRIVATE_WRITE)
        .await
        .with_context(|| format!("failed to write worker status file {}", path.display()))?;
    Ok(())
}

pub(crate) async fn read_worker_status(state_dir: &Path) -> Option<WorkerStatus> {
    let bytes = read_optional(&worker_status_path(state_dir)).await.ok()??;
    let parsed: Value = serde_json::from_slice(&bytes).ok()?;
    WorkerStatus::from_json(&parsed)
}

pub(crate) async fn remove_worker_status(state_dir: &Path) {
    let _ = remove_optional(&worker_status_path(state_dir)).await;
}

/// 从私有 token 文件读取 ingress token（绝不通过 CLI argv 传递 token 明文）。
pub(crate) async fn load_token_file(
    path: &Path,
) -> anyhow::Result<nibi_kernel_base::secret::RedactedString> {
    let bytes = read_optional(path)
        .await
        .with_context(|| format!("failed to read token file {}", path.display()))?
        .ok_or_else(|| anyhow::anyhow!("token file does not exist: {}", path.display()))?;
    let text = String::from_utf8(bytes)
        .with_context(|| format!("token file is not valid UTF-8: {}", path.display()))?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        anyhow::bail!("token file is empty: {}", path.display());
    }
    Ok(nibi_kernel_base::secret::RedactedString::new(trimmed))
}

/// 对子进程退出原因与 stderr 尾部执行密钥脱敏并截断至 500 字符。
pub(crate) fn sanitize_exit_reason(raw: &str) -> String {
    let redacted = nibi_kernel_base::redact::redact_secrets(raw);
    redacted
        .trim()
        .chars()
        .take(MAX_EXIT_REASON_CHARS)
        .collect()
}

/// 构造 `--daemon-worker` 子进程参数：去掉 `--daemon`，绝不透传 `--token` 明文，改用 `--token-file`。
pub(crate) fn build_worker_args(parsed: &ServeArgs, token_file: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "serve".to_owned(),
        "start".to_owned(),
        "--daemon-worker".to_owned(),
        "--workspace".to_owned(),
        parsed.workspace.to_string_lossy().into_owned(),
        "--host".to_owned(),
        parsed.host.to_string(),
        "--port".to_owned(),
        parsed.port.to_string(),
        "--state-dir".to_owned(),
        parsed.state_dir.to_string_lossy().into_owned(),
    ];
    if parsed.web {
        args.push("--web".to_owned());
    }
    if parsed.no_token {
        args.push("--no-token".to_owned());
    } else if let Some(path) = token_file {
        args.push("--token-file".to_owned());
        args.push(path.to_string_lossy().into_owned());
    }
    args
}

/// 守护监督时序策略（测试可缩短退避/超时避免慢用例）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct SupervisorPolicy {
    pub grace_timeout: Duration,
    pub kill_timeout: Duration,
    pub backoff_scale: fn(u64) -> Duration,
}

impl Default for SupervisorPolicy {
    fn default() -> Self {
        Self {
            grace_timeout: Duration::from_millis(CORE_STOP_GRACE_TIMEOUT_MS),
            kill_timeout: Duration::from_millis(CORE_KILL_TIMEOUT_MS),
            backoff_scale: Duration::from_millis,
        }
    }
}

/// 启动 `--daemon` 多进程监督父进程：落盘 `0600` token 文件（如需），独占 `CrashBudget` 与 `state.json`。
pub(crate) async fn run_daemon_supervisor(
    program: &Path,
    parsed: &ServeArgs,
    version: &str,
    clock: std::sync::Arc<dyn Clock>,
    shutdown: tokio_util::sync::CancellationToken,
) -> anyhow::Result<u8> {
    let effective_token_file = if parsed.no_token {
        None
    } else if let Some(existing) = &parsed.token_file {
        // 启动前验证 token 文件可读且非空，避免 worker 无休止崩溃。
        let _ = load_token_file(existing).await?;
        Some(existing.clone())
    } else if let Some(token) = &parsed.auth_token {
        let token_path = persist_generated_token(&parsed.state_dir, token).await?;
        if parsed.token_generated {
            tracing::info!(
                target: "nibi_serve",
                token_file = %token_path.display(),
                "generated ingress token saved to private file (0600); token value is never logged"
            );
            crate::output::print_line(&format!(
                "nibi serve: generated ingress token written to {}",
                token_path.display()
            ));
        }
        Some(token_path)
    } else {
        None
    };

    let worker_args = build_worker_args(parsed, effective_token_file.as_deref());
    supervise_command(
        program,
        &worker_args,
        parsed,
        version,
        clock,
        shutdown,
        SupervisorPolicy::default(),
    )
    .await
}

/// 监督指定子进程命令，处理 `CrashBudget` 退避重启、`generation` 递增与 `stop.request` 优雅关停。
pub(crate) async fn supervise_command(
    program: &Path,
    worker_args: &[String],
    parsed: &ServeArgs,
    version: &str,
    clock: std::sync::Arc<dyn Clock>,
    shutdown: tokio_util::sync::CancellationToken,
    policy: SupervisorPolicy,
) -> anyhow::Result<u8> {
    clear_stop_request(&parsed.state_dir).await?;
    remove_worker_status(&parsed.state_dir).await;

    let supervisor_pid = std::process::id();
    let started_at = clock.now_ms();
    let mut budget = CrashBudget::new();
    let mut generation: u64 = 1;
    let mut last_exit_reason: Option<String> = None;

    loop {
        if shutdown.is_cancelled() || has_stop_request(&parsed.state_dir).await {
            let exit_ms = clock.now_ms();
            remove_worker_status(&parsed.state_dir).await;
            let _ = clear_stop_request(&parsed.state_dir).await;
            let _ = persist_status(
                &parsed.state_dir,
                &PersistedStatus {
                    state: LifecycleState::Stopped,
                    pid: None,
                    port: None,
                    host: None,
                    version: version.to_owned(),
                    generation,
                    started_at: Some(started_at),
                    last_exit_reason,
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(exit_ms),
                    updated_at: exit_ms,
                },
            )
            .await;
            return Ok(0);
        }

        let now_ms = clock.now_ms();
        persist_status(
            &parsed.state_dir,
            &PersistedStatus {
                state: if generation == 1 {
                    LifecycleState::Starting
                } else {
                    LifecycleState::Recovering
                },
                pid: Some(supervisor_pid),
                port: None,
                host: None,
                version: version.to_owned(),
                generation,
                started_at: Some(started_at),
                last_exit_reason: last_exit_reason.clone(),
                service_registered: false,
                running_task_count: 0,
                crash_budget: budget.snapshot(now_ms),
                updated_at: now_ms,
            },
        )
        .await?;

        let mut command = nibi_kernel_proc::command(program);
        command
            .args(worker_args)
            .env("NIBI_SERVE_GENERATION", generation.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let fail_ms = clock.now_ms();
                let reason =
                    sanitize_exit_reason(&format!("failed to spawn serve worker: {error}"));
                let decision = budget.record_crash(fail_ms);
                last_exit_reason = Some(reason.clone());
                if !decision.should_restart {
                    persist_status(
                        &parsed.state_dir,
                        &PersistedStatus {
                            state: LifecycleState::Failed,
                            pid: None,
                            port: None,
                            host: None,
                            version: version.to_owned(),
                            generation,
                            started_at: Some(started_at),
                            last_exit_reason,
                            service_registered: false,
                            running_task_count: 0,
                            crash_budget: budget.snapshot(fail_ms),
                            updated_at: fail_ms,
                        },
                    )
                    .await?;
                    return Ok(1);
                }
                persist_status(
                    &parsed.state_dir,
                    &PersistedStatus {
                        state: LifecycleState::Recovering,
                        pid: Some(supervisor_pid),
                        port: None,
                        host: None,
                        version: version.to_owned(),
                        generation,
                        started_at: Some(started_at),
                        last_exit_reason: last_exit_reason.clone(),
                        service_registered: false,
                        running_task_count: 0,
                        crash_budget: budget.snapshot(fail_ms),
                        updated_at: fail_ms,
                    },
                )
                .await?;
                if sleep_interruptible(
                    (policy.backoff_scale)(decision.delay_ms),
                    &parsed.state_dir,
                    &shutdown,
                )
                .await
                {
                    let stop_ms = clock.now_ms();
                    let _ = clear_stop_request(&parsed.state_dir).await;
                    let _ = persist_status(
                        &parsed.state_dir,
                        &PersistedStatus {
                            state: LifecycleState::Stopped,
                            pid: None,
                            port: None,
                            host: None,
                            version: version.to_owned(),
                            generation,
                            started_at: Some(started_at),
                            last_exit_reason,
                            service_registered: false,
                            running_task_count: 0,
                            crash_budget: budget.snapshot(stop_ms),
                            updated_at: stop_ms,
                        },
                    )
                    .await;
                    return Ok(0);
                }
                generation = generation.saturating_add(1);
                continue;
            }
        };

        let child_pid = child.id();
        let stderr_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let stderr_drain = child.stderr.take().map(|mut stderr| {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut buf = [0_u8; 1024];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            let mut guard = tail
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            guard.extend_from_slice(&buf[..read]);
                            if guard.len() > MAX_WORKER_STDERR_BYTES {
                                let overflow = guard.len() - MAX_WORKER_STDERR_BYTES;
                                guard.drain(..overflow);
                            }
                        }
                    }
                }
            })
        });

        let mut marked_ready = false;
        let mut poll = tokio::time::interval(Duration::from_millis(50));
        let (exit_status, stop_requested) = loop {
            tokio::select! {
                () = shutdown.cancelled() => {
                    // 确保 worker 也观察到 stop.request 并优雅刷出 WS Close。
                    let _ = write_stop_request_marker(&parsed.state_dir, clock.now_ms()).await;
                    let status = stop_child_gracefully(
                        &mut child,
                        &parsed.state_dir,
                        version,
                        supervisor_pid,
                        generation,
                        started_at,
                        &mut budget,
                        clock.as_ref(),
                        policy,
                    )
                    .await;
                    break (status, true);
                }
                status = child.wait() => {
                    let stop_req = has_stop_request(&parsed.state_dir).await;
                    break (status.ok(), stop_req);
                }
                _ = poll.tick() => {
                    if has_stop_request(&parsed.state_dir).await {
                        let status = stop_child_gracefully(
                            &mut child,
                            &parsed.state_dir,
                            version,
                            supervisor_pid,
                            generation,
                            started_at,
                            &mut budget,
                            clock.as_ref(),
                            policy,
                        )
                        .await;
                        break (status, true);
                    }
                    if !marked_ready
                        && let Some(worker) = read_worker_status(&parsed.state_dir).await
                        && worker.generation == generation
                        && child_pid.is_none_or(|pid| worker.pid == pid)
                    {
                        marked_ready = true;
                        let ready_ms = clock.now_ms();
                        let _ = persist_status(
                            &parsed.state_dir,
                            &PersistedStatus {
                                state: LifecycleState::Ready,
                                pid: Some(supervisor_pid),
                                port: Some(worker.port),
                                host: Some(worker.host),
                                version: version.to_owned(),
                                generation,
                                started_at: Some(worker.started_at.max(started_at)),
                                last_exit_reason: None,
                                service_registered: false,
                                running_task_count: 0,
                                crash_budget: budget.snapshot(ready_ms),
                                updated_at: ready_ms,
                            },
                        )
                        .await;
                    }
                }
            }
        };

        if let Some(drain) = stderr_drain {
            let _ = tokio::time::timeout(Duration::from_millis(200), drain).await;
        }
        remove_worker_status(&parsed.state_dir).await;

        let stderr_text = {
            let guard = stderr_tail
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            String::from_utf8_lossy(&guard).into_owned()
        };

        if stop_requested {
            let stop_ms = clock.now_ms();
            let _ = clear_stop_request(&parsed.state_dir).await;
            let state = if exit_status.is_some() {
                LifecycleState::Stopped
            } else {
                LifecycleState::StopFailed
            };
            persist_status(
                &parsed.state_dir,
                &PersistedStatus {
                    state,
                    pid: None,
                    port: None,
                    host: None,
                    version: version.to_owned(),
                    generation,
                    started_at: Some(started_at),
                    last_exit_reason: (state == LifecycleState::StopFailed)
                        .then(|| "timed out waiting for serve worker to exit".to_owned()),
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(stop_ms),
                    updated_at: stop_ms,
                },
            )
            .await?;
            return Ok(if state == LifecycleState::StopFailed {
                1
            } else {
                0
            });
        }

        // 子进程正常 0 退出视为显式收尾，不触发崩溃退避重启。
        if exit_status.is_some_and(|status| status.success()) {
            let exit_ms = clock.now_ms();
            let _ = clear_stop_request(&parsed.state_dir).await;
            persist_status(
                &parsed.state_dir,
                &PersistedStatus {
                    state: LifecycleState::Stopped,
                    pid: None,
                    port: None,
                    host: None,
                    version: version.to_owned(),
                    generation,
                    started_at: Some(started_at),
                    last_exit_reason: None,
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(exit_ms),
                    updated_at: exit_ms,
                },
            )
            .await?;
            return Ok(0);
        }

        let crash_ms = clock.now_ms();
        let summary = match exit_status.and_then(|status| status.code()) {
            Some(code) => format!("worker exited with status {code}"),
            None => "worker terminated unexpectedly".to_owned(),
        };
        let combined = if stderr_text.trim().is_empty() {
            summary
        } else {
            format!("{summary}: {}", stderr_text.trim())
        };
        last_exit_reason = Some(sanitize_exit_reason(&combined));

        let decision = budget.record_crash(crash_ms);
        if !decision.should_restart {
            tracing::error!(
                target: "nibi_serve",
                generation,
                reason = %last_exit_reason.as_deref().unwrap_or("unknown"),
                "nibi-rs serve crash budget exhausted; entering failed state"
            );
            persist_status(
                &parsed.state_dir,
                &PersistedStatus {
                    state: LifecycleState::Failed,
                    pid: None,
                    port: None,
                    host: None,
                    version: version.to_owned(),
                    generation,
                    started_at: Some(started_at),
                    last_exit_reason,
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(crash_ms),
                    updated_at: crash_ms,
                },
            )
            .await?;
            return Ok(1);
        }

        tracing::warn!(
            target: "nibi_serve",
            generation,
            next_generation = generation.saturating_add(1),
            backoff_ms = decision.delay_ms,
            reason = %last_exit_reason.as_deref().unwrap_or("unknown"),
            "nibi-rs serve worker exited non-zero; scheduling recovery restart"
        );
        persist_status(
            &parsed.state_dir,
            &PersistedStatus {
                state: LifecycleState::Recovering,
                pid: Some(supervisor_pid),
                port: None,
                host: None,
                version: version.to_owned(),
                generation,
                started_at: Some(started_at),
                last_exit_reason: last_exit_reason.clone(),
                service_registered: false,
                running_task_count: 0,
                crash_budget: budget.snapshot(crash_ms),
                updated_at: crash_ms,
            },
        )
        .await?;

        let interrupted = sleep_interruptible(
            (policy.backoff_scale)(decision.delay_ms),
            &parsed.state_dir,
            &shutdown,
        )
        .await;
        if interrupted {
            let stop_ms = clock.now_ms();
            let _ = clear_stop_request(&parsed.state_dir).await;
            persist_status(
                &parsed.state_dir,
                &PersistedStatus {
                    state: LifecycleState::Stopped,
                    pid: None,
                    port: None,
                    host: None,
                    version: version.to_owned(),
                    generation,
                    started_at: Some(started_at),
                    last_exit_reason,
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(stop_ms),
                    updated_at: stop_ms,
                },
            )
            .await?;
            return Ok(0);
        }
        generation = generation.saturating_add(1);
    }
}

async fn write_stop_request_marker(state_dir: &Path, now_ms: u64) -> anyhow::Result<()> {
    create_private_dir_all(state_dir).await?;
    atomic_write(
        &stop_request_path(state_dir),
        format!("stop:{now_ms}\n").as_bytes(),
        PRIVATE_WRITE,
    )
    .await?;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "persists stopping snapshot and enforces grace+kill timeouts for daemon worker"
)]
async fn stop_child_gracefully(
    child: &mut tokio::process::Child,
    state_dir: &Path,
    version: &str,
    supervisor_pid: u32,
    generation: u64,
    started_at: u64,
    budget: &mut CrashBudget,
    clock: &dyn Clock,
    policy: SupervisorPolicy,
) -> Option<std::process::ExitStatus> {
    let now_ms = clock.now_ms();
    let _ = persist_status(
        state_dir,
        &PersistedStatus {
            state: LifecycleState::Stopping,
            pid: Some(supervisor_pid),
            port: None,
            host: None,
            version: version.to_owned(),
            generation,
            started_at: Some(started_at),
            last_exit_reason: None,
            service_registered: false,
            running_task_count: 0,
            crash_budget: budget.snapshot(now_ms),
            updated_at: now_ms,
        },
    )
    .await;

    if let Ok(Ok(status)) = tokio::time::timeout(policy.grace_timeout, child.wait()).await {
        return Some(status);
    }
    let _ = child.start_kill();
    tokio::time::timeout(policy.kill_timeout, child.wait())
        .await
        .ok()
        .and_then(Result::ok)
}

async fn sleep_interruptible(
    duration: Duration,
    state_dir: &Path,
    shutdown: &tokio_util::sync::CancellationToken,
) -> bool {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        if shutdown.is_cancelled() || has_stop_request(state_dir).await {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let step = (deadline - now).min(Duration::from_millis(50));
        tokio::select! {
            () = shutdown.cancelled() => return true,
            () = tokio::time::sleep(step) => {}
        }
    }
}

/// 生成平台守护服务单元文本（仅输出文本，不擅自写入系统目录或执行安装命令）。
/// 绝不把 token 值内联到单元文件命令行参数中。
pub(crate) fn render_service_template(
    platform: ServicePlatform,
    args: &ServeArgs,
) -> anyhow::Result<String> {
    let raw_workspace = args.workspace.display().to_string();
    let raw_state_dir = args.state_dir.display().to_string();
    let host = args.host.to_string();
    let port = args.port;
    let web_flag = if args.web { " --web" } else { "" };
    let no_token_flag = if args.no_token { " --no-token" } else { "" };

    match platform {
        ServicePlatform::Systemd => {
            let workspace = escape_systemd_quoted(&raw_workspace);
            let state_dir = escape_systemd_quoted(&raw_state_dir);
            Ok(format!(
                "[Unit]\n\
Description=NIBI Rust Source Server (nibi-rs serve)\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart=/usr/bin/env nibi-rs serve start --daemon --workspace \"{workspace}\" --host {host} --port {port} --state-dir \"{state_dir}\"{web_flag}{no_token_flag}\n\
Restart=on-failure\n\
RestartSec=2\n\
EnvironmentFile=-\"{state_dir}/service.env\"\n\
\n\
[Install]\n\
WantedBy=default.target\n"
            ))
        }
        ServicePlatform::Launchd => {
            let ws_xml = escape_xml(&strip_control_chars(&raw_workspace));
            let sd_xml = escape_xml(&strip_control_chars(&raw_state_dir));
            let mut program_args = vec![
                "nibi-rs".to_owned(),
                "serve".to_owned(),
                "start".to_owned(),
                "--daemon".to_owned(),
                "--workspace".to_owned(),
                ws_xml,
                "--host".to_owned(),
                host,
                "--port".to_owned(),
                port.to_string(),
                "--state-dir".to_owned(),
                sd_xml,
            ];
            if args.web {
                program_args.push("--web".to_owned());
            }
            if args.no_token {
                program_args.push("--no-token".to_owned());
            }
            let args_xml = program_args
                .into_iter()
                .map(|item| format!("    <string>{item}</string>"))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>com.nibi.server</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
{args_xml}\n\
  </array>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>KeepAlive</key>\n\
  <dict>\n\
    <key>SuccessfulExit</key>\n\
    <false/>\n\
  </dict>\n\
</dict>\n\
</plist>\n"
            ))
        }
        ServicePlatform::Schtasks => {
            // Windows cmd.exe 会解释 %、&、|、^、<、>、! 与双引号；拒绝含元字符的路径防注入。
            validate_schtasks_arg("--workspace", &raw_workspace)?;
            validate_schtasks_arg("--state-dir", &raw_state_dir)?;
            let workspace = escape_double_quoted(&raw_workspace);
            let state_dir = escape_double_quoted(&raw_state_dir);
            Ok(format!(
                "schtasks /Create /TN \"NIBI Source Server\" /SC ONLOGON /F /TR \"\\\"nibi-rs.exe\\\" serve start --daemon --workspace \\\"{workspace}\\\" --host {host} --port {port} --state-dir \\\"{state_dir}\\\"{web_flag}{no_token_flag}\"\n"
            ))
        }
    }
}

fn strip_control_chars(raw: &str) -> String {
    raw.chars()
        .filter(|ch| *ch != '\r' && *ch != '\n' && *ch != '\0')
        .collect()
}

fn escape_double_quoted(raw: &str) -> String {
    strip_control_chars(raw)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// systemd 单元双引号参数需同时转义 `\`、`"` 以及占位符 `% -> %%`。
fn escape_systemd_quoted(raw: &str) -> String {
    escape_double_quoted(raw).replace('%', "%%")
}

fn validate_schtasks_arg(flag: &str, raw: &str) -> anyhow::Result<()> {
    if raw.chars().any(|ch| {
        matches!(
            ch,
            '\r' | '\n' | '\0' | '%' | '&' | '|' | '^' | '<' | '>' | '!' | '"'
        )
    }) {
        anyhow::bail!(
            "refusing to render schtasks template: {flag} contains unsafe cmd.exe metacharacters"
        );
    }
    Ok(())
}

fn escape_xml(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
