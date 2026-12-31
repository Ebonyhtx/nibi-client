//! 纯 Rust `nibi-rs serve` 入口（W3-02 / W3-08c）：HTTP/1.1 + RFC 6455 WebSocket 服务端、
//! 崩溃预算监督、原子元数据持久化与内嵌零 Node Folio Desk Web/Mobile 前端。
//!
//! 本模块不引入任何新 Cargo 依赖、不依赖 Node 运行时；网络 IO 统一走 `nibi_kernel_net::tcp`，
//! 文件与进程存活判断走 `nibi_kernel_fs`，时间走 `Clock`，随机/ID 走 `UuidSource` / `nibi_kernel_base::random`。

pub(crate) mod args;
pub(crate) mod http_ws;
pub(crate) mod kernel_bridge;
pub(crate) mod protocol;
pub(crate) mod supervisor;
pub(crate) mod web_assets;

#[cfg(test)]
mod serve_tests;

use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use nibi_kernel_api::clock::Clock;
use nibi_kernel_base::secret::EnvSnapshot;
use nibi_kernel_net::tcp::TcpListener;
use nibi_kernel_node_store::{FixedOffset, RandomUuids, SystemClock, UuidSource};
use tokio_util::sync::CancellationToken;

use crate::output::{eprint_line, print_line};
use crate::serve::args::{ServeAction, ServeArgs};
use crate::serve::kernel_bridge::LiveKernelRpcDispatcher;
use crate::serve::protocol::{
    DEFAULT_REPLAY_CAPACITY, ReplayLog, RpcDispatcher, ServerConfig, ServerState as ProtocolState,
    source_server_manifest,
};
use crate::serve::supervisor::{
    CrashBudget, LifecycleState, PersistedStatus, SERVER_STOP_WAIT_TIMEOUT_MS, WorkerStatus,
    clear_stop_request, has_stop_request, load_token_file, persist_generated_token, persist_status,
    persist_worker_status, read_status, remove_worker_status, render_service_template,
    request_stop, run_daemon_supervisor,
};

/// 当前二进制产品版本号（对齐 `Cargo.toml` package version）。
pub(crate) const PRODUCT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 若 `raw_args` 以 `serve` 开头则接管执行，否则返回 `None` 交给既有 CLI 路由。
pub(crate) fn try_run(
    raw_args: &[String],
    env: &EnvSnapshot,
    cwd: &Path,
    current_exe: Option<&Path>,
) -> Option<ExitCode> {
    try_run_code(raw_args, env, cwd, current_exe).map(ExitCode::from)
}

/// 同 [`try_run`]，但返回原始 `u8` 退出码，便于同步单测断言而不依赖 `ExitCode` 比较实现。
pub(crate) fn try_run_code(
    raw_args: &[String],
    env: &EnvSnapshot,
    cwd: &Path,
    current_exe: Option<&Path>,
) -> Option<u8> {
    if raw_args.first().map(String::as_str) != Some("serve") {
        return None;
    }
    let parsed = match args::parse(&raw_args[1..], env, cwd, &RandomUuids) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprint_line(&format!("nibi serve: {error:#}"));
            return Some(1);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprint_line(&format!("nibi serve: cannot start tokio runtime: {error}"));
            return Some(1);
        }
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock::new(Arc::new(FixedOffset::utc())));
    // 缺陷修复：`Stop::listen()` 内部调用 `tokio::signal::*` 与 `TaskScope::spawner().spawn(...)`，
    // 必须在活跃的 Tokio 运行时上下文内执行；原先在 `runtime.block_on` 外调用会导致所有真实
    // `nibi-rs serve` CLI 调用直接 panic（exit 101）。移入 `async` 块并保持 `stop` 存活至
    // `run_cli_command(...).await` 结束，避免 `_scope: TaskScope` 提前释放中止信号监听。
    let result = runtime.block_on(async {
        let stop = crate::signals::Stop::listen();
        run_cli_command(parsed, env, current_exe, clock, stop.token).await
    });
    Some(result.unwrap_or_else(|error| {
        eprint_line(&format!("nibi serve: {error:#}"));
        1
    }))
}

async fn run_cli_command(
    mut parsed: ServeArgs,
    env: &EnvSnapshot,
    current_exe: Option<&Path>,
    clock: Arc<dyn Clock>,
    shutdown: CancellationToken,
) -> anyhow::Result<u8> {
    if let Some(platform) = parsed.service_template {
        let template = render_service_template(platform, &parsed)?;
        print_line(&template);
        return Ok(0);
    }

    let stop_timeout = Duration::from_millis(SERVER_STOP_WAIT_TIMEOUT_MS);
    match parsed.action {
        // 元数据/状态/停止命令绝不启动 LocalKernel 或触碰工作区 SQLite。
        ServeAction::Manifest | ServeAction::Status | ServeAction::Stop => {
            run_command_with_stop_timeout(
                parsed,
                clock,
                Arc::new(crate::serve::protocol::UnavailableRpcDispatcher),
                shutdown,
                stop_timeout,
            )
            .await
        }
        ServeAction::Restart => {
            let outcome = request_stop(
                &parsed.state_dir,
                PRODUCT_VERSION,
                true,
                stop_timeout,
                clock.as_ref(),
            )
            .await?;
            if outcome.state == LifecycleState::StopFailed {
                print_line(&serde_json::to_string_pretty(&outcome.to_json())?);
                return Ok(1);
            }
            parsed.action = ServeAction::Start;
            run_live_start_or_supervisor(parsed, env, current_exe, clock, shutdown).await
        }
        ServeAction::Start => {
            run_live_start_or_supervisor(parsed, env, current_exe, clock, shutdown).await
        }
    }
}

async fn run_live_start_or_supervisor(
    mut parsed: ServeArgs,
    env: &EnvSnapshot,
    current_exe: Option<&Path>,
    clock: Arc<dyn Clock>,
    shutdown: CancellationToken,
) -> anyhow::Result<u8> {
    // `--daemon` 监督父进程不启动 LocalKernel、不打开工作区 SQLite，仅落盘私有 token 文件并拉起 `--daemon-worker`。
    if parsed.daemon && !parsed.daemon_worker {
        let Some(exe) = current_exe else {
            anyhow::bail!("cannot locate current executable for --daemon supervision");
        };
        return run_daemon_supervisor(exe, &parsed, PRODUCT_VERSION, clock, shutdown).await;
    }

    if let Some(token_path) = &parsed.token_file {
        parsed.auth_token = Some(load_token_file(token_path).await?);
    }

    let worker_generation = if parsed.daemon_worker {
        env.get("NIBI_SERVE_GENERATION")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(1)
    } else {
        1
    };

    let replay = Arc::new(ReplayLog::new(DEFAULT_REPLAY_CAPACITY));
    let bridge = LiveKernelRpcDispatcher::start(&parsed.workspace, env, replay.clone()).await?;
    let dispatcher: Arc<dyn RpcDispatcher> = bridge.clone();
    let result = run_server_with_replay(
        parsed,
        clock,
        replay,
        dispatcher,
        shutdown,
        worker_generation,
    )
    .await;
    bridge.shutdown().await;
    result
}

pub(crate) async fn run_command_with_stop_timeout(
    parsed: ServeArgs,
    clock: Arc<dyn Clock>,
    dispatcher: Arc<dyn RpcDispatcher>,
    shutdown: CancellationToken,
    stop_timeout: Duration,
) -> anyhow::Result<u8> {
    match parsed.action {
        ServeAction::Manifest => {
            let manifest = source_server_manifest(PRODUCT_VERSION, PRODUCT_VERSION);
            print_line(&serde_json::to_string_pretty(&manifest)?);
            Ok(0)
        }
        ServeAction::Status => {
            let status = read_status(&parsed.state_dir, PRODUCT_VERSION, clock.as_ref()).await?;
            print_line(&serde_json::to_string_pretty(&status.to_json())?);
            Ok(0)
        }
        ServeAction::Stop => {
            let outcome = request_stop(
                &parsed.state_dir,
                PRODUCT_VERSION,
                parsed.wait,
                stop_timeout,
                clock.as_ref(),
            )
            .await?;
            print_line(&serde_json::to_string_pretty(&outcome.to_json())?);
            Ok(if outcome.state == LifecycleState::StopFailed {
                1
            } else {
                0
            })
        }
        ServeAction::Restart => {
            // 旧实例未能在超时内退出时必须 fail-closed，避免覆盖 state.json 或误删 stop.request。
            let outcome = request_stop(
                &parsed.state_dir,
                PRODUCT_VERSION,
                true,
                stop_timeout,
                clock.as_ref(),
            )
            .await?;
            if outcome.state == LifecycleState::StopFailed {
                print_line(&serde_json::to_string_pretty(&outcome.to_json())?);
                return Ok(1);
            }
            let replay = Arc::new(ReplayLog::new(DEFAULT_REPLAY_CAPACITY));
            run_server_with_replay(parsed, clock, replay, dispatcher, shutdown, 1).await
        }
        ServeAction::Start => {
            let replay = Arc::new(ReplayLog::new(DEFAULT_REPLAY_CAPACITY));
            run_server_with_replay(parsed, clock, replay, dispatcher, shutdown, 1).await
        }
    }
}

async fn run_server_with_replay(
    parsed: ServeArgs,
    clock: Arc<dyn Clock>,
    replay: Arc<ReplayLog>,
    dispatcher: Arc<dyn RpcDispatcher>,
    shutdown: CancellationToken,
    worker_generation: u64,
) -> anyhow::Result<u8> {
    if !parsed.daemon_worker {
        clear_stop_request(&parsed.state_dir).await?;
    }

    if !parsed.daemon_worker
        && parsed.token_generated
        && let Some(token) = &parsed.auth_token
    {
        let token_path = persist_generated_token(&parsed.state_dir, token).await?;
        tracing::info!(
            target: "nibi_serve",
            token_file = %token_path.display(),
            "generated ingress token saved to private file (0600); token value is never logged"
        );
        print_line(&format!(
            "nibi serve: generated ingress token written to {}",
            token_path.display()
        ));
    }

    let bind_addr = SocketAddr::new(parsed.host, parsed.port);
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;
    let local_addr = listener.local_addr()?;
    let now_ms = clock.now_ms();

    let mut budget = CrashBudget::new();
    if parsed.daemon_worker {
        // `--daemon-worker` 只写私有 `worker.json`，绝不覆盖监督父进程独占的 `state.json` / `server.pid`。
        persist_worker_status(
            &parsed.state_dir,
            &WorkerStatus {
                pid: std::process::id(),
                host: local_addr.ip().to_string(),
                port: local_addr.port(),
                generation: worker_generation,
                started_at: now_ms,
            },
        )
        .await?;
    } else {
        let status = PersistedStatus {
            state: LifecycleState::Ready,
            pid: Some(std::process::id()),
            port: Some(local_addr.port()),
            host: Some(local_addr.ip().to_string()),
            version: PRODUCT_VERSION.to_owned(),
            generation: 1,
            started_at: Some(now_ms),
            last_exit_reason: None,
            service_registered: false,
            running_task_count: 0,
            crash_budget: budget.snapshot(now_ms),
            updated_at: now_ms,
        };
        persist_status(&parsed.state_dir, &status).await?;
    }

    // 轮询 stop.request 文件，确保跨平台 `nibi-rs serve stop` 均可触发优雅退出。
    let stop_watcher_token = shutdown.clone();
    let state_dir_for_watch = parsed.state_dir.clone();
    let stop_watch = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                () = stop_watcher_token.cancelled() => return,
                _ = interval.tick() => {
                    if has_stop_request(&state_dir_for_watch).await {
                        stop_watcher_token.cancel();
                        return;
                    }
                }
            }
        }
    });

    let epoch_ids: Arc<dyn UuidSource> = Arc::new(RandomUuids);
    let log_epoch = format!("ep_{}", epoch_ids.uuid());
    let config = ServerConfig {
        version: PRODUCT_VERSION.to_owned(),
        min_compatible_version: PRODUCT_VERSION.to_owned(),
        workspace_path: parsed.workspace.clone(),
        host: local_addr.ip().to_string(),
        port: local_addr.port(),
        auth_token: parsed.auth_token.clone(),
        serve_web: parsed.web,
        daemon: parsed.daemon || parsed.daemon_worker,
        log_epoch,
    };
    let app_state = Arc::new(ProtocolState::new(
        config,
        dispatcher,
        replay,
        clock.clone(),
    ));

    // 启动日志绝不打印 token 值。
    let auth_mode = if app_state.auth_required() {
        "token-required"
    } else {
        "no-token"
    };
    tracing::info!(
        target: "nibi_serve",
        addr = %local_addr,
        workspace = %parsed.workspace.display(),
        web = parsed.web,
        daemon = parsed.daemon,
        daemon_worker = parsed.daemon_worker,
        generation = worker_generation,
        auth = auth_mode,
        "nibi-rs serve listening"
    );
    print_line(&format!(
        "nibi serve: listening on http://{local_addr} (mode=rust-native, auth={auth_mode}, web={})",
        parsed.web
    ));

    let serve_result = http_ws::serve_listener(listener, app_state, shutdown).await;
    stop_watch.abort();

    if parsed.daemon_worker {
        remove_worker_status(&parsed.state_dir).await;
    } else {
        let exit_ms = clock.now_ms();
        let final_status = match &serve_result {
            Ok(()) => PersistedStatus {
                state: LifecycleState::Stopped,
                pid: None,
                port: None,
                host: None,
                version: PRODUCT_VERSION.to_owned(),
                generation: 1,
                started_at: Some(now_ms),
                last_exit_reason: None,
                service_registered: false,
                running_task_count: 0,
                crash_budget: budget.snapshot(exit_ms),
                updated_at: exit_ms,
            },
            Err(error) => {
                let _ = budget.record_crash(exit_ms);
                let raw_error = error.to_string();
                let sanitized = nibi_kernel_base::redact::redact_secrets(&raw_error);
                let reason = sanitized.chars().take(500).collect::<String>();
                PersistedStatus {
                    state: LifecycleState::Crashed,
                    pid: None,
                    port: None,
                    host: None,
                    version: PRODUCT_VERSION.to_owned(),
                    generation: 1,
                    started_at: Some(now_ms),
                    last_exit_reason: Some(reason),
                    service_registered: false,
                    running_task_count: 0,
                    crash_budget: budget.snapshot(exit_ms),
                    updated_at: exit_ms,
                }
            }
        };
        let _ = clear_stop_request(&parsed.state_dir).await;
        let _ = persist_status(&parsed.state_dir, &final_status).await;
    }
    serve_result?;
    Ok(0)
}
