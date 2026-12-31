//! 纯 Rust 动态工作流引擎单元测试与集成测试。
//! 覆盖：JSON/DSL 解析、DAG 拓扑排序与环检测、JS/TS 脚本拒绝提示、并发上限、
//! actor 调度成功/失败、取消、question 问答恢复、hole 留白填充、amend 就地/后继修订、
//! resume 热缓存重放、journal 脱敏落盘与截断恢复、作者工具 display/adjustable_settings、
//! saved 工作流 hub CRUD 与路径穿越防护。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use nibi_kernel_api::env::{EnvPath, WorkspaceRef};
use nibi_kernel_api::ids::{EnvironmentId, SessionId, TraceId};
use nibi_kernel_api::model::ModelSelection;
use nibi_kernel_api::provider::{CatalogModel, ModelCatalog, ModelDirectory, WireProtocol};
use nibi_kernel_api::residency::ResidencyLease;
use nibi_kernel_api::session_api::{
    CreateSession, Kernel, KernelError, SessionHandle, SessionView, WorkflowLifecycleFact,
};
use nibi_kernel_api::store::{SessionFilter, SessionKind, SessionMeta, SessionSummary};
use nibi_kernel_api::testing::{FixedClock, SequentialIds, machine};
use nibi_kernel_api::workflow::{
    WorkflowActorRequest, WorkflowActorTurn, WorkflowAmend, WorkflowAuthorRequest, WorkflowEngine,
    WorkflowFillOutcome, WorkflowNotices, WorkflowQuestionResolved, WorkflowRunProgress,
};
use nibi_kernel_base::TaskScope;
use nibi_kernel_env_local::LocalEnvironment;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{
    DEFAULT_CONCURRENCY_LIMIT, RustWorkflowEngine, SUPPORTED_WORKFLOW_FORMAT_EXAMPLE,
    command_is_available, parse_and_compile, replay_journal_file, validate_workflow_name,
};

struct TestModels {
    catalog: ModelCatalog,
}

impl TestModels {
    fn with_models() -> Arc<Self> {
        Arc::new(Self {
            catalog: ModelCatalog {
                revision: 1,
                models: vec![
                    CatalogModel {
                        provider: "demo".to_owned(),
                        provider_name: "Demo".to_owned(),
                        model: "alpha".to_owned(),
                        protocol: WireProtocol::OpenAiChatCompletions,
                        reasoning_levels: vec!["low".to_owned(), "high".to_owned()],
                        context_window: 128_000,
                        max_output_tokens: 16_000,
                        capabilities: Default::default(),
                        connection: None,
                    },
                    CatalogModel {
                        provider: "demo".to_owned(),
                        provider_name: "Demo".to_owned(),
                        model: "beta".to_owned(),
                        protocol: WireProtocol::OpenAiChatCompletions,
                        reasoning_levels: vec![],
                        context_window: 128_000,
                        max_output_tokens: 16_000,
                        capabilities: Default::default(),
                        connection: None,
                    },
                ],
                default: Some(ModelSelection {
                    provider: "demo".to_owned(),
                    model: "alpha".to_owned(),
                    reasoning: None,
                    connection: None,
                }),
            },
        })
    }

    fn empty() -> Arc<Self> {
        Arc::new(Self {
            catalog: ModelCatalog {
                revision: 1,
                models: Vec::new(),
                default: None,
            },
        })
    }
}

#[async_trait]
impl ModelDirectory for TestModels {
    async fn catalog(&self) -> ModelCatalog {
        self.catalog.clone()
    }
}

struct TestNotices {
    entries: Mutex<Vec<(SessionId, String, Option<Value>)>>,
}

impl TestNotices {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(Vec::new()),
        })
    }

    fn list(&self) -> Vec<(SessionId, String, Option<Value>)> {
        self.entries.lock().unwrap().clone()
    }
}

impl WorkflowNotices for TestNotices {
    fn notify(&self, session: &SessionId, text: String) {
        self.entries
            .lock()
            .unwrap()
            .push((session.clone(), text, None));
    }

    fn notify_with(&self, session: &SessionId, text: String, origin_meta: Option<Value>) {
        self.entries
            .lock()
            .unwrap()
            .push((session.clone(), text, origin_meta));
    }
}

type ActorHandler = Arc<
    dyn Fn(
            WorkflowActorRequest,
            Option<CancellationToken>,
        )
            -> futures_util::future::BoxFuture<'static, Result<WorkflowActorTurn, KernelError>>
        + Send
        + Sync,
>;

struct FakeKernel {
    cwd: String,
    handler: ActorHandler,
    progress: Mutex<Vec<(SessionId, WorkflowRunProgress)>>,
    lifecycles: Mutex<Vec<WorkflowLifecycleFact>>,
    notices: Arc<TestNotices>,
    calls: Mutex<Vec<WorkflowActorRequest>>,
}

impl FakeKernel {
    fn new(cwd: String, handler: ActorHandler) -> Arc<Self> {
        Arc::new(Self {
            cwd,
            handler,
            progress: Mutex::new(Vec::new()),
            lifecycles: Mutex::new(Vec::new()),
            notices: TestNotices::new(),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn events(&self) -> Vec<WorkflowRunProgress> {
        self.progress
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| p.clone())
            .collect()
    }

    fn recorded_calls(&self) -> Vec<WorkflowActorRequest> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Kernel for FakeKernel {
    async fn create_session(&self, _request: CreateSession) -> Result<SessionId, KernelError> {
        Err(KernelError::Unsupported {
            what: "create_session".to_owned(),
        })
    }

    async fn open_session(
        &self,
        _session: &SessionId,
    ) -> Result<Arc<dyn SessionHandle>, KernelError> {
        Err(KernelError::Unsupported {
            what: "open_session".to_owned(),
        })
    }

    async fn list_sessions(
        &self,
        _filter: SessionFilter,
    ) -> Result<Vec<SessionSummary>, KernelError> {
        Ok(Vec::new())
    }

    async fn acquire_residency_lease(&self, _sessions: &[SessionId]) -> Option<ResidencyLease> {
        Some(ResidencyLease::new(|| {}))
    }

    async fn session_snapshot(&self, session: &SessionId) -> Result<SessionView, KernelError> {
        Ok(SessionView {
            meta: SessionMeta {
                id: session.clone(),
                kind: SessionKind::Interactive,
                parent: None,
                workspace: WorkspaceRef {
                    environment: EnvironmentId::new("local"),
                    root: EnvPath::new(self.cwd.clone()),
                },
                title: "test".to_owned(),
                trace: TraceId::new("trace-1"),
                created_at_ms: 0,
            },
            messages: Vec::new(),
            selection: ModelSelection {
                provider: "demo".to_owned(),
                model: "alpha".to_owned(),
                reasoning: None,
                connection: None,
            },
            mode: nibi_kernel_api::permission::PermissionMode::Default,
            plan: false,
            pending: Vec::new(),
            queue: Vec::new(),
            last_seq: 0,
            revision: 0,
            running: false,
            background: Vec::new(),
            peer_held: Vec::new(),
            context_usage: None,
            context_notice: Default::default(),
            output_speed: None,
            launches: Vec::new(),
            model_turns: Vec::new(),
            worktree_creations: Vec::new(),
            input_intents: Vec::new(),
        })
    }

    async fn run_workflow_actor(
        &self,
        request: WorkflowActorRequest,
        cancel: Option<CancellationToken>,
    ) -> Result<WorkflowActorTurn, KernelError> {
        self.calls.lock().unwrap().push(request.clone());
        (self.handler)(request, cancel).await
    }

    fn workflow_notices(&self) -> Option<Arc<dyn WorkflowNotices>> {
        Some(self.notices.clone())
    }

    fn note_workflow_lifecycle(&self, _session: &SessionId, fact: WorkflowLifecycleFact) -> bool {
        self.lifecycles.lock().unwrap().push(fact);
        true
    }

    fn note_workflow_run_progress(
        &self,
        session: &SessionId,
        progress: WorkflowRunProgress,
    ) -> bool {
        self.progress
            .lock()
            .unwrap()
            .push((session.clone(), progress));
        true
    }
}

fn make_engine(temp: &TempDir, models: Arc<dyn ModelDirectory>) -> (TaskScope, RustWorkflowEngine) {
    let scope = TaskScope::root("dwf-test", |_| {});
    let env = Arc::new(LocalEnvironment::new(None));
    let engine = RustWorkflowEngine::with_dirs(
        scope.spawner(),
        Arc::new(SequentialIds::default()),
        Arc::new(FixedClock(1_700_000_000_000)),
        machine(env),
        temp.path().join("journal"),
        temp.path().join("global-workflows"),
        models,
    );
    (scope, engine)
}

// `dwf_rust_engine.rs` 先释放 `run.mutable` 并写入 `state.status`（如 `"completed"`），
// 随后再异步调用 `shared.emit(&run, "run-settled", ...).await`（先落盘 journal，再推送 progress 事件）。
// `wait_for_terminal` 只轮询状态快照，可能先于 `run-settled` 事件到达返回，
// 因此在断言事件序列或重放 journal 中的 `run-settled` 前，必须先调用 `wait_for_event(&kernel, "run-settled")`。
async fn wait_for_terminal(engine: &RustWorkflowEngine, run_id: &str) -> super::RunSnapshot {
    for _ in 0..400 {
        if let Some(snap) = engine.run_snapshot(run_id)
            && matches!(snap.status.as_str(), "completed" | "errored" | "stopped")
        {
            return snap;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("run {run_id} did not settle in time");
}

async fn wait_for_event(kernel: &FakeKernel, event_type: &str) -> WorkflowRunProgress {
    for _ in 0..400 {
        if let Some(ev) = kernel
            .events()
            .into_iter()
            .find(|e| e.event_type == event_type)
        {
            return ev;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("event `{event_type}` not observed in time");
}

#[test]
fn parses_json_fenced_and_dsl_and_builds_topological_order() {
    let json_spec = r#"{
        "name": "pipeline",
        "concurrencyLimit": 3,
        "phases": ["plan", "build"],
        "steps": [
            { "id": "b", "phase": "build", "actor": "dev", "dependsOn": ["a"], "prompt": "Build {{steps.a.text}}" },
            { "id": "a", "phase": "plan", "actor": "arch", "prompt": "Plan {{args.topic}}" }
        ]
    }"#;
    let compiled = parse_and_compile(json_spec).unwrap();
    let order: Vec<&str> = compiled
        .topo_order
        .iter()
        .map(|&i| compiled.spec.steps[i].id.as_str())
        .collect();
    assert_eq!(order, vec!["a", "b"]);
    assert_eq!(compiled.effective_concurrency(None), 3);
    assert_eq!(compiled.phase_names, vec!["plan", "build"]);
    let display = compiled.display();
    assert_eq!(display["kind"], "create_workflow");
    assert_eq!(display["ok"], true);
    assert_eq!(
        display["causalityGraph"]["steps"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        display["causalityGraph"]["phaseEdges"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let fenced = format!("```workflow\n{json_spec}\n```");
    assert!(parse_and_compile(&fenced).is_ok());

    let headered = format!("/* @nibi-workflow */\n{json_spec}");
    assert!(parse_and_compile(&headered).is_ok());

    let dsl = r#"
        # sample workflow
        workflow dsl-flow
        concurrency 2
        model demo/alpha$high
        phase gather
        phase write
        ask scan phase=gather actor=reader: Scan repo
        ask report_step phase=write actor=writer deps=scan: Write {{steps.scan.text}}
        hole review phase=write type=Verdict deps=report_step: Confirm plan
    "#;
    let compiled_dsl = parse_and_compile(dsl).unwrap();
    assert_eq!(compiled_dsl.spec.name.as_deref(), Some("dsl-flow"));
    assert_eq!(compiled_dsl.effective_concurrency(None), 2);
    assert_eq!(compiled_dsl.spec.steps.len(), 3);
    assert_eq!(compiled_dsl.hole_site_ids.len(), 1);
}

#[test]
fn detects_cycles_unknown_deps_and_duplicates() {
    let self_loop = r#"{ "steps": [{ "id": "a", "prompt": "x", "depends_on": ["a"] }] }"#;
    let err = parse_and_compile(self_loop).unwrap_err();
    assert_eq!(err.code, "compile_failed");
    assert!(err.message.contains("cycle"), "{}", err.message);

    let cycle = r#"{
        "steps": [
            { "id": "a", "prompt": "x", "depends_on": ["c"] },
            { "id": "b", "prompt": "y", "depends_on": ["a"] },
            { "id": "c", "prompt": "z", "depends_on": ["b"] }
        ]
    }"#;
    let err = parse_and_compile(cycle).unwrap_err();
    assert!(err.message.contains("cycle"), "{}", err.message);

    let unknown = r#"{ "steps": [{ "id": "a", "prompt": "x", "depends_on": ["missing"] }] }"#;
    let err = parse_and_compile(unknown).unwrap_err();
    assert!(err.message.contains("missing"), "{}", err.message);

    let dup = r#"{ "steps": [{ "id": "a", "prompt": "x" }, { "id": "a", "prompt": "y" }] }"#;
    let err = parse_and_compile(dup).unwrap_err();
    assert!(err.message.contains("Duplicate"), "{}", err.message);

    let bad_id = r#"{ "steps": [{ "id": "../escape", "prompt": "x" }] }"#;
    assert!(parse_and_compile(bad_id).is_err());

    let zero_conc = r#"{ "concurrency_limit": 0, "steps": [{ "id": "a", "prompt": "x" }] }"#;
    assert!(parse_and_compile(zero_conc).is_err());
}

#[test]
fn rejects_arbitrary_js_ts_scripts_with_format_examples() {
    let js = r#"
        const worker = agent("researcher", { system: "help" });
        const result = await worker.ask("hello");
        return result;
    "#;
    let err = parse_and_compile(js).unwrap_err();
    assert_eq!(err.code, "unsupported_script_format");
    assert!(
        err.message.contains("JSON specification"),
        "{}",
        err.message
    );
    assert!(err.message.contains("Declarative DSL"), "{}", err.message);
    assert!(SUPPORTED_WORKFLOW_FORMAT_EXAMPLE.contains("NIBI_DWF_ENGINE_CMD"));
}

#[tokio::test]
async fn executes_dag_respecting_concurrency_limit_and_emits_events() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let active_clone = active.clone();
    let peak_clone = peak.clone();

    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(move |req, _cancel| {
            let active = active_clone.clone();
            let peak = peak_clone.clone();
            Box::pin(async move {
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now_active, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: format!("ok:{}", req.message),
                    tokens: 10,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "fanout",
        "concurrency_limit": 2,
        "phases": ["work", "join"],
        "steps": [
            { "id": "s1", "phase": "work", "actor": "w1", "prompt": "one-{{args.tag}}" },
            { "id": "s2", "phase": "work", "actor": "w2", "prompt": "two" },
            { "id": "s3", "phase": "work", "actor": "w3", "prompt": "three" },
            { "id": "s4", "phase": "work", "actor": "w4", "prompt": "four" },
            { "id": "final", "phase": "join", "actor": "sum", "depends_on": ["s1", "s2", "s3", "s4"], "prompt": "joined {{steps.s1.text}}" }
        ]
    })
    .to_string();

    let reply = engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({
                "name": "fanout",
                "script": script,
                "args": { "tag": "alpha" },
            }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_parent".to_owned(),
            tool_call: "tc_1".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["display"]["kind"], "create_workflow");
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    let snap = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(snap.status, "completed");
    assert_eq!(snap.spent_tokens, 50);
    assert_eq!(peak.load(Ordering::SeqCst), 2);
    assert!(
        snap.result_text
            .as_deref()
            .unwrap()
            .contains("joined ok:one-alpha")
    );
    // `wait_for_terminal` 仅观察状态快照，先等待 `run-settled` 事件到达再快照 `kernel.events()`。
    wait_for_event(&kernel, "run-settled").await;
    let types: Vec<String> = kernel.events().into_iter().map(|e| e.event_type).collect();
    for required in [
        "run-started",
        "run-launched",
        "phase-entered",
        "actor-created",
        "node-queued",
        "node-dispatched",
        "node-executing",
        "node-settled",
        "usage-updated",
        "run-settled",
    ] {
        assert!(
            types.iter().any(|t| t == required),
            "missing {required}: {types:?}"
        );
    }
    assert!(!kernel.notices.list().is_empty());
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn actor_failure_cancels_siblings_and_skips_downstream() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let started_slow = Arc::new(Notify::new());
    let slow_flag = started_slow.clone();

    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(move |req, cancel| {
            let slow_flag = slow_flag.clone();
            Box::pin(async move {
                if req.message == "fail-now" {
                    return Ok(WorkflowActorTurn {
                        child: req.actor.child,
                        text: String::new(),
                        tokens: 5,
                        tool_uses: 0,
                        stopped: "failed".to_owned(),
                        error: Some("boom".to_owned()),
                        submitted: None,
                        message_count: 1,
                    });
                }
                if req.message == "slow" {
                    slow_flag.notify_one();
                    if let Some(tok) = cancel {
                        tokio::select! {
                            () = tok.cancelled() => {
                                return Ok(WorkflowActorTurn {
                                    child: req.actor.child,
                                    text: String::new(),
                                    tokens: 0,
                                    tool_uses: 0,
                                    stopped: "aborted".to_owned(),
                                    error: None,
                                    submitted: None,
                                    message_count: 0,
                                });
                            }
                            () = tokio::time::sleep(Duration::from_secs(5)) => {}
                        }
                    }
                }
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: "unexpected".to_owned(),
                    tokens: 1,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "failing",
        "concurrency_limit": 2,
        "steps": [
            { "id": "bad", "actor": "a", "prompt": "fail-now" },
            { "id": "slow", "actor": "b", "prompt": "slow" },
            { "id": "after", "actor": "c", "depends_on": ["bad"], "prompt": "never" }
        ]
    })
    .to_string();

    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "failing", "script": script }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_p".to_owned(),
            tool_call: "tc_f".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    let snap = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(snap.status, "errored");
    assert!(snap.error.as_deref().unwrap().contains("boom"));
    assert!(!kernel.recorded_calls().iter().any(|c| c.message == "never"));
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn cancel_stops_running_workflow_and_resume_replays_completed_steps() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let first_phase_done = Arc::new(Notify::new());
    let notify = first_phase_done.clone();
    let allow_second = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let allow_second_flag = allow_second.clone();

    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(move |req, cancel| {
            let notify = notify.clone();
            let allow_second = allow_second_flag.clone();
            Box::pin(async move {
                if req.message == "step-one" {
                    return Ok(WorkflowActorTurn {
                        child: req.actor.child,
                        text: "cached-one".to_owned(),
                        tokens: 4,
                        tool_uses: 0,
                        stopped: "completed".to_owned(),
                        error: None,
                        submitted: None,
                        message_count: 1,
                    });
                }
                if !allow_second.load(Ordering::Acquire) {
                    notify.notify_one();
                    if let Some(tok) = cancel {
                        tok.cancelled().await;
                    }
                    return Ok(WorkflowActorTurn {
                        child: req.actor.child,
                        text: String::new(),
                        tokens: 0,
                        tool_uses: 0,
                        stopped: "aborted".to_owned(),
                        error: None,
                        submitted: None,
                        message_count: 0,
                    });
                }
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: format!("resumed-{}", req.message),
                    tokens: 6,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "cancel-resume",
        "steps": [
            { "id": "s1", "actor": "a", "prompt": "step-one" },
            { "id": "s2", "actor": "b", "depends_on": ["s1"], "prompt": "step-two-{{steps.s1.text}}" }
        ]
    })
    .to_string();

    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "cancel-resume", "script": script }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_cr".to_owned(),
            tool_call: "tc_cr".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    first_phase_done.notified().await;
    engine.cancel(&run_id).await.unwrap();
    let stopped = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(stopped.status, "stopped");
    assert_eq!(stopped.stop_reason.as_deref(), Some("user"));
    assert!(!engine.live_run_ids().unwrap().contains(&run_id));

    // 恢复：s1 命中缓存不重跑，s2 继续执行。
    allow_second.store(true, Ordering::Release);
    let resumed = engine.resume(&run_id, None).await.unwrap();
    assert_eq!(resumed.run_id, run_id);
    let completed = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(completed.status, "completed");
    assert!(
        completed
            .result_text
            .as_deref()
            .unwrap()
            .contains("resumed-step-two-cached-one")
    );
    let s1_calls = kernel
        .recorded_calls()
        .iter()
        .filter(|c| c.message == "step-one")
        .count();
    assert_eq!(s1_calls, 1);
    // 已完成的 run 不允许再 resume。
    let err = engine.resume(&run_id, None).await.unwrap_err();
    assert_eq!(err.reason, "not_resumable");
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn question_pauses_validates_session_and_resumes_downstream() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(|req, _| {
            Box::pin(async move {
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: format!("final:{}", req.message),
                    tokens: 3,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let dsl = r#"
        workflow qa-flow
        question confirm actor=lead: Proceed with release?
        ask deploy actor=ops deps=confirm: Decision={{questions.confirm}}
    "#;
    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "qa-flow", "script": dsl }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_owner".to_owned(),
            tool_call: "tc_q".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    let raised = wait_for_event(&kernel, "escalation-raised").await;
    let qid = raised.payload["qid"].as_str().unwrap().to_owned();

    // 跨会话答题必须拒绝。
    let rejected = engine
        .resolve_question(&SessionId::new("sess_other"), &qid, "yes")
        .await;
    assert!(matches!(
        rejected,
        WorkflowQuestionResolved::Rejected { .. }
    ));

    // 父会话答题放行下游。
    let accepted = engine
        .resolve_question(&SessionId::new("sess_owner"), &qid, "approved")
        .await;
    assert_eq!(accepted, WorkflowQuestionResolved::Answered { qid });
    let snap = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(snap.status, "completed");
    assert_eq!(snap.result_text.as_deref(), Some("final:Decision=approved"));
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn hole_fill_refuses_bad_json_without_side_effects_then_resumes() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(|req, _| {
            Box::pin(async move {
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: req.message,
                    tokens: 2,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "hole-flow",
        "steps": [
            { "id": "h1", "kind": "hole", "hole_name": "verdict", "hole_type": "Verdict", "prompt": "Supply verdict" },
            { "id": "after", "kind": "ask", "depends_on": ["h1"], "prompt": "Apply {{holes.h1}}" }
        ]
    })
    .to_string();

    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "hole-flow", "script": script }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_h".to_owned(),
            tool_call: "tc_h".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    let reached = wait_for_event(&kernel, "hole-reached").await;
    let site_id = reached.payload["instance"]["siteId"]
        .as_str()
        .unwrap()
        .to_owned();

    let target = engine.fill_target(&run_id).await.unwrap();
    assert_eq!(target.holes.len(), 1);
    assert!(target.holes[0].waiting);

    // 跨会话补全必须被拒绝，留白仍在等。
    let cross_session = engine
        .fill_hole(
            &SessionId::new("sess_other"),
            &run_id,
            &site_id,
            r#"{"decision":"hijack"}"#,
        )
        .await
        .unwrap();
    assert!(matches!(
        cross_session,
        WorkflowFillOutcome::Refused { ref reason, .. } if reason == "run_not_found"
    ));
    assert!(engine.fill_target(&run_id).await.unwrap().holes[0].waiting);

    // 损坏的 JSON 必须零副作用拒绝，留白仍在等。
    let refused = engine
        .fill_hole(&SessionId::new("sess_h"), &run_id, &site_id, "{bad json")
        .await
        .unwrap();
    assert!(
        matches!(refused, WorkflowFillOutcome::Refused { ref reason, .. } if reason == "compile_failed")
    );
    assert!(engine.fill_target(&run_id).await.unwrap().holes[0].waiting);

    // 合法补全放行下游。
    let filled = engine
        .fill_hole(
            &SessionId::new("sess_h"),
            &run_id,
            &site_id,
            r#"{"decision":"ship"}"#,
        )
        .await
        .unwrap();
    assert!(matches!(filled, WorkflowFillOutcome::Filled { .. }));
    let snap = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(snap.status, "completed");
    assert_eq!(
        snap.result_text.as_deref(),
        Some(r#"Apply {"decision":"ship"}"#)
    );
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn amend_updates_concurrency_in_place_and_forks_successor_for_model() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let gate = Arc::new(Notify::new());
    let gate_clone = gate.clone();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released_clone = released.clone();

    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(move |req, cancel| {
            let gate_clone = gate_clone.clone();
            let released_clone = released_clone.clone();
            Box::pin(async move {
                if req.message == "hold"
                    && !released_clone.load(Ordering::Acquire)
                    && let Some(tok) = cancel
                {
                    let notified = gate_clone.notified();
                    if !released_clone.load(Ordering::Acquire) {
                        tokio::select! {
                            () = tok.cancelled() => {
                                return Ok(WorkflowActorTurn {
                                    child: req.actor.child,
                                    text: String::new(),
                                    tokens: 0,
                                    tool_uses: 0,
                                    stopped: "aborted".to_owned(),
                                    error: None,
                                    submitted: None,
                                    message_count: 0,
                                });
                            }
                            () = notified => {}
                        }
                    }
                }
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: req
                        .actor
                        .selection
                        .map(|s| format!("{}/{}", s.provider, s.model))
                        .unwrap_or_else(|| "default".to_owned()),
                    tokens: 2,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "amend-demo",
        "concurrency_limit": 1,
        "steps": [
            { "id": "s1", "actor": "a", "prompt": "hold" },
            { "id": "s2", "actor": "b", "depends_on": ["s1"], "prompt": "after" }
        ]
    })
    .to_string();

    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "amend-demo", "script": script }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_a".to_owned(),
            tool_call: "tc_a".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    wait_for_event(&kernel, "node-executing").await;

    // 仅调整并发：就地生效，同 run_id，无 predecessorRunId。
    let inplace = engine
        .amend(WorkflowAmend {
            run_id: run_id.clone(),
            subagent_model: None,
            max_concurrency: Some(Some(3)),
        })
        .await
        .unwrap();
    assert_eq!(inplace.run_id, run_id);
    assert!(inplace.superseded_run_id.is_none());
    let turn = inplace.settings_turn.unwrap();
    assert!(turn.amend.get("predecessorRunId").is_none());
    assert_eq!(turn.amend["maxConcurrency"]["to"], 3);
    assert_eq!(engine.run_snapshot(&run_id).unwrap().concurrency_limit, 3);

    // 切换模型：停止旧 run（superseded），派生后继 run。
    released.store(true, Ordering::Release);
    let forked = engine
        .amend(WorkflowAmend {
            run_id: run_id.clone(),
            subagent_model: Some(Some("demo/beta".to_owned())),
            max_concurrency: None,
        })
        .await
        .unwrap();
    assert_ne!(forked.run_id, run_id);
    assert_eq!(forked.superseded_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(
        forked.settings_turn.unwrap().amend["predecessorRunId"],
        run_id
    );
    gate.notify_waiters();
    let old_snap = wait_for_terminal(&engine, &run_id).await;
    assert_eq!(old_snap.stop_reason.as_deref(), Some("superseded"));
    assert_eq!(
        old_snap.superseded_by.as_deref(),
        Some(forked.run_id.as_str())
    );
    let new_snap = wait_for_terminal(&engine, &forked.run_id).await;
    assert_eq!(new_snap.subagent_model.as_deref(), Some("demo/beta"));
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn journal_redacts_secrets_and_ignores_truncated_tail_on_replay() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::with_models());
    let kernel = FakeKernel::new(
        temp.path().to_string_lossy().into_owned(),
        Arc::new(|req, _| {
            Box::pin(async move {
                Ok(WorkflowActorTurn {
                    child: req.actor.child,
                    text: "leaked Bearer super-secret-token-value-123456".to_owned(),
                    tokens: 1,
                    tool_uses: 0,
                    stopped: "completed".to_owned(),
                    error: None,
                    submitted: None,
                    message_count: 1,
                })
            })
        }),
    );
    engine.attach_kernel(kernel.clone());

    let script = json!({
        "name": "secret-check",
        "steps": [{ "id": "s1", "prompt": "Authorization: Bearer another-secret-token-99999" }]
    })
    .to_string();

    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "secret-check", "script": script }),
            cwd: temp.path().to_string_lossy().into_owned(),
            session: "sess_s".to_owned(),
            tool_call: "tc_s".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let run_id = engine.live_run_ids().unwrap().into_iter().next().unwrap();
    wait_for_terminal(&engine, &run_id).await;
    // `emit` 先写入 journal 再推送事件；先等待 `run-settled` 事件确保终态记录已落盘。
    wait_for_event(&kernel, "run-settled").await;

    let path = engine.journal_dir().join(format!("{run_id}.jsonl"));
    let raw_bytes = nibi_kernel_fs::read_optional(&path).await.unwrap().unwrap();
    let raw = String::from_utf8(raw_bytes).unwrap();
    assert!(!raw.contains("super-secret-token-value-123456"), "{raw}");
    assert!(!raw.contains("another-secret-token-99999"), "{raw}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = nibi_kernel_fs::open_read(&path).await.unwrap();
        let mode = file.metadata().await.unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // 模拟崩溃导致的尾部截断半行，重放不得报错。
    let mut with_tail = raw;
    with_tail.push_str(r#"{"sequence":999,"at":1,"type":"broken"#);
    nibi_kernel_fs::atomic_write(
        &path,
        with_tail.as_bytes(),
        nibi_kernel_fs::WriteOptions {
            mode: nibi_kernel_fs::FileMode::Private,
            temp_name: nibi_kernel_fs::TempName::Hidden,
            parent: nibi_kernel_fs::ParentDir::Existing,
            rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
        },
    )
    .await
    .unwrap();
    let replayed = engine.replay_run_events(&run_id).await.unwrap();
    assert!(replayed.iter().any(|r| r.event_type == "run-settled"));
    let replayed_direct = replay_journal_file(engine.journal_dir(), &run_id)
        .await
        .unwrap();
    assert_eq!(replayed.len(), replayed_direct.len());
    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn author_prepare_emits_display_adjustable_settings_and_hub_crud_blocks_traversal() {
    let temp = TempDir::new().unwrap();
    let (scope, engine) = make_engine(&temp, TestModels::empty());
    let cwd = temp.path().to_string_lossy().into_owned();
    let script = json!({
        "name": "saved-demo",
        "description": "Demo",
        "phases": ["p1"],
        "steps": [{ "id": "s1", "phase": "p1", "prompt": "hi" }]
    })
    .to_string();

    // 空模型目录：subagent_model=false，并发天花板仍给出默认值。
    let prepared = engine
        .author_prepare(WorkflowAuthorRequest {
            tool: "CreateWorkflow".to_owned(),
            input: json!({ "name": "saved-demo", "script": script }),
            cwd: cwd.clone(),
            session: "sess_h".to_owned(),
            tool_call: "tc_p".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    assert_eq!(prepared["ok"], true);
    assert_eq!(prepared["adjustable_settings"]["subagent_model"], false);
    assert_eq!(
        prepared["adjustable_settings"]["concurrency_ceiling"],
        DEFAULT_CONCURRENCY_LIMIT
    );
    assert_eq!(prepared["display"]["kind"], "create_workflow");

    // 路径穿越拒绝。
    assert!(validate_workflow_name("../evil").is_err());
    assert!(validate_workflow_name("a/b").is_err());
    assert!(
        engine
            .hub_get_saved_workflow(&cwd, "../evil", "project")
            .await
            .unwrap()["ok"]
            == false
    );

    // Save → Get → UpdateMeta → Delete。
    engine
        .author_execute(WorkflowAuthorRequest {
            tool: "SaveWorkflow".to_owned(),
            input: json!({
                "name": "saved-demo",
                "scope": "global",
                "description": "initial",
                "script": script,
            }),
            cwd: cwd.clone(),
            session: "sess_h".to_owned(),
            tool_call: "tc_save".to_owned(),
            has_loaded_skill: true,
            current: None,
        })
        .await
        .unwrap();
    let fetched = engine
        .hub_get_saved_workflow(&cwd, "saved-demo", "global")
        .await
        .unwrap();
    assert_eq!(fetched["ok"], true);
    assert_eq!(fetched["description"], "initial");

    engine
        .hub_update_saved_workflow_meta(
            &cwd,
            "saved-demo",
            json!({ "description": "updated" }),
            "global",
        )
        .await
        .unwrap();
    assert_eq!(
        engine
            .hub_get_saved_workflow(&cwd, "saved-demo", "global")
            .await
            .unwrap()["description"],
        "updated"
    );

    let moved = engine
        .hub_move_saved_workflow(&cwd, "saved-demo")
        .await
        .unwrap();
    assert_eq!(moved["ok"], true);
    assert_eq!(moved["scope"], "project");
    assert_eq!(
        engine
            .hub_delete_saved_workflow(&cwd, "saved-demo", "project")
            .await
            .unwrap()["ok"],
        true
    );

    let _ = scope.close(Duration::from_secs(1)).await;
}

#[tokio::test]
async fn command_is_available_checks_existing_and_missing_files() {
    let temp = TempDir::new().unwrap();
    let bin = temp.path().join("fake-node");
    nibi_kernel_fs::atomic_write(
        &bin,
        b"",
        nibi_kernel_fs::WriteOptions {
            mode: nibi_kernel_fs::FileMode::Executable,
            temp_name: nibi_kernel_fs::TempName::Hidden,
            parent: nibi_kernel_fs::ParentDir::Existing,
            rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
        },
    )
    .await
    .unwrap();
    assert!(command_is_available(&bin.to_string_lossy(), None).await);
    assert!(!command_is_available(&temp.path().join("missing").to_string_lossy(), None).await);
    assert!(!command_is_available("", None).await);
    assert!(command_is_available("fake-node", Some(&temp.path().to_string_lossy())).await);
    assert!(
        !command_is_available("nonexistent-dwf-bin", Some(&temp.path().to_string_lossy())).await
    );

    #[cfg(unix)]
    {
        let non_exec = temp.path().join("plain-text");
        nibi_kernel_fs::atomic_write(
            &non_exec,
            b"not executable",
            nibi_kernel_fs::WriteOptions {
                mode: nibi_kernel_fs::FileMode::Private,
                temp_name: nibi_kernel_fs::TempName::Hidden,
                parent: nibi_kernel_fs::ParentDir::Existing,
                rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
            },
        )
        .await
        .unwrap();
        assert!(!command_is_available(&non_exec.to_string_lossy(), None).await);
    }

    assert!(
        super::resolve_safe_path(&temp.path().to_string_lossy(), "../outside.json", true)
            .await
            .is_err()
    );
    assert!(
        super::resolve_safe_path(&temp.path().to_string_lossy(), "sub/../ok.json", true)
            .await
            .is_ok()
    );
}

#[tokio::test]
#[expect(
    clippy::disallowed_methods,
    reason = "test creates real temp symlinks to verify workspace confinement"
)]
async fn path_confinement_blocks_abs_escape_nonexistent_ancestors_and_symlinks() {
    let ws = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let ws_str = ws.path().to_string_lossy().into_owned();

    // 绝对路径越出工作区必须拒绝；落在工作区内允许。
    let outside_abs = outside.path().join("secret.dwf.json");
    assert!(
        super::resolve_safe_path(&ws_str, &outside_abs.to_string_lossy(), true)
            .await
            .is_err()
    );
    let inside_abs = ws.path().join("ok.dwf.json");
    assert!(
        super::resolve_safe_path(&ws_str, &inside_abs.to_string_lossy(), true)
            .await
            .is_ok()
    );

    // 多级不存在的 `..` 穿越必须拒绝。
    assert!(
        super::ensure_inside_dir(ws.path(), &ws.path().join("missing/../../evil.dwf.json"))
            .await
            .is_err()
    );

    // Windows 保留设备名与尾随点拒绝。
    for bad in ["CON", "nul.dwf", "COM1", "LPT9.json", "bad."] {
        assert!(
            validate_workflow_name(bad).is_err(),
            "expected `{bad}` rejected"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let escape_link = ws.path().join("link_out");
        symlink(outside.path(), &escape_link).unwrap();
        let dangling_link = ws.path().join("dangling.dwf.json");
        symlink(outside.path().join("does-not-exist"), &dangling_link).unwrap();

        // 目标尚未存在但祖先是越界符号链接。
        assert!(
            super::resolve_safe_path(&ws_str, "link_out/sub/new.dwf.json", true)
                .await
                .is_err()
        );
        assert!(
            super::ensure_inside_dir(ws.path(), &ws.path().join("link_out/sub/new.dwf.json"))
                .await
                .is_err()
        );
        // 悬空符号链接拒绝。
        assert!(
            super::ensure_inside_dir(ws.path(), &dangling_link)
                .await
                .is_err()
        );
        assert!(
            super::resolve_safe_path(&ws_str, "dangling.dwf.json", true)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn journal_first_write_failure_keeps_created_false_and_redacts_sensitive_keys() {
    use std::sync::atomic::AtomicBool;

    let temp = TempDir::new().unwrap();
    // 让 journal_dir 指向一个普通文件，迫使首次 atomic_write 创建目录/文件失败。
    let blocking_file = temp.path().join("not-a-dir");
    nibi_kernel_fs::atomic_write(
        &blocking_file,
        b"occupied",
        nibi_kernel_fs::WriteOptions {
            mode: nibi_kernel_fs::FileMode::Private,
            temp_name: nibi_kernel_fs::TempName::Hidden,
            parent: nibi_kernel_fs::ParentDir::Existing,
            rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
        },
    )
    .await
    .unwrap();
    let created = AtomicBool::new(false);
    let record = super::JournalRecord {
        sequence: 1,
        at: 100,
        event_type: "run-started".to_owned(),
        event: json!({ "type": "run-started" }),
    };
    assert!(
        super::append_journal_record(&blocking_file, "dwfrun-fail1", &created, &record)
            .await
            .is_err()
    );
    assert!(!created.load(Ordering::Acquire));

    let redacted = super::redact_json(&json!({
        "apiKey": "plain-api-key",
        "authorization": "custom-auth-header",
        "nested": { "password": "pw", "keep": "safe-value" }
    }));
    assert_eq!(redacted["apiKey"], "<redacted>");
    assert_eq!(redacted["authorization"], "<redacted>");
    assert_eq!(redacted["nested"]["password"], "<redacted>");
    assert_eq!(redacted["nested"]["keep"], "safe-value");
}

#[tokio::test]
async fn read_workflow_file_bounded_rejects_oversized_file() {
    let temp = TempDir::new().unwrap();
    let big = temp.path().join("oversized.dwf.json");
    let payload = vec![b'a'; (super::MAX_WORKFLOW_FILE_BYTES as usize) + 1];
    nibi_kernel_fs::atomic_write(
        &big,
        &payload,
        nibi_kernel_fs::WriteOptions {
            mode: nibi_kernel_fs::FileMode::Default,
            temp_name: nibi_kernel_fs::TempName::Hidden,
            parent: nibi_kernel_fs::ParentDir::Existing,
            rename_retry: nibi_kernel_fs::NODE_RENAME_RETRY,
        },
    )
    .await
    .unwrap();
    let err = super::read_workflow_file_bounded(&big).await.unwrap_err();
    assert!(err.contains("byte limit"), "{err}");
}
