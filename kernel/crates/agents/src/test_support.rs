//! 测试替身：假的子循环工厂（记录它看到的工具、system 段与请求）、调用工具的父运行。

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use nibi_kernel_base::TaskScope;
use nibi_kernel_api::abort::{Abort, AbortReason};
use nibi_kernel_api::agents::{SubagentQueries, TaskListStore};
use nibi_kernel_api::env::{EnvPath, OperationContext, Origin, WorkspaceRef};
use nibi_kernel_api::ids::{
    EnvironmentId, Generation, OperationId, OwnerEpoch, RunId, SessionId, ToolUseId,
};
use nibi_kernel_api::local_services::LocalServices;
use nibi_kernel_api::machine::MachineEnv;
use nibi_kernel_api::message::ToolResultContent;
use nibi_kernel_api::message::{AssistantMessage, ContentBlock, Message, StopReason, Usage};
use nibi_kernel_api::model::{QuerySource, SystemBlock};
use nibi_kernel_api::orchestration::{
    ContextBuilder, ContextRequest, QueryError, QueryRequest, QueryRunner, QueryStop, RunSink,
    ToolRegistry,
};
use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::store::SessionStore;
use nibi_kernel_api::testing::{
    AllPorts, FakeTool, FixedClock, FixedContext, ListTools, MemoryStore, RecordingSink,
    SequentialIds, UnusedEnvironment, local_services, machine, selection,
};
use nibi_kernel_api::tool::{Tool, ToolOutput, ToolUseContext, Validation};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{Agents, AgentsConfig, AgentsPorts, MemoryTaskLists, MemoryTodos};

/// 子循环看到的东西。
#[derive(Clone)]
pub(crate) struct Seen {
    pub(crate) tools: Vec<String>,
    pub(crate) system: Vec<SystemBlock>,
    pub(crate) request: QueryRequest,
    /// 子代理运行的缺省机器（`RunSink::default_machine`，R3）。
    pub(crate) default_machine: Option<String>,
}

/// 子循环在哪里等（后台场景）；中止时提前返回。
#[derive(Clone)]
pub(crate) enum Gate {
    /// 所有运行共用一个。
    Shared(Arc<Notify>),
    /// 每个子会话一个（嵌套场景：分别放行），见 [`Gates::release`]。
    PerSession(Gates),
}

/// 按子会话的放行信号；先放行后等待也不会丢（`Notify` 存一个许可）。
#[derive(Clone, Default)]
pub(crate) struct Gates(Arc<Mutex<std::collections::HashMap<SessionId, Arc<Notify>>>>);

impl Gates {
    fn of(&self, session: &SessionId) -> Arc<Notify> {
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        gates.entry(session.clone()).or_default().clone()
    }

    pub(crate) fn release(&self, session: &str) {
        self.of(&SessionId::new(session)).notify_one();
    }
}

#[derive(Default)]
pub(crate) struct FakeQueries {
    pub(crate) seen: Arc<Mutex<Vec<Seen>>>,
    pub(crate) gate: Option<Gate>,
    /// 放行后、结束前在“工具边界”取走的通知：(子会话, 通知全文)。
    pub(crate) absorbed: Arc<Mutex<Vec<(SessionId, String)>>>,
    /// K4：先产出一段报告再以模型错误结束（部分输出后失败的替身）。
    pub(crate) partial_failure: bool,
}

struct FakeRunner {
    tools: Arc<dyn ToolRegistry>,
    context: Arc<dyn ContextBuilder>,
    seen: Arc<Mutex<Vec<Seen>>>,
    gate: Option<Gate>,
    absorbed: Arc<Mutex<Vec<(SessionId, String)>>>,
    partial_failure: bool,
}

impl SubagentQueries for FakeQueries {
    fn runner(
        &self,
        tools: Arc<dyn ToolRegistry>,
        context: Arc<dyn ContextBuilder>,
    ) -> Arc<dyn QueryRunner> {
        Arc::new(FakeRunner {
            tools,
            context,
            seen: self.seen.clone(),
            gate: self.gate.clone(),
            absorbed: self.absorbed.clone(),
            partial_failure: self.partial_failure,
        })
    }
}

pub(crate) fn report_message(text: &str) -> Message {
    Message::Assistant(AssistantMessage {
        id: nibi_kernel_api::ids::MessageId::new("msg_report"),
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        model: "claude-opus-5-5".to_owned(),
        stop_reason: Some(StopReason::EndTurn),
        usage: Some(Usage {
            input_tokens: 10,
            output_tokens: 3,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
        }),
    })
}

#[async_trait]
impl QueryRunner for FakeRunner {
    async fn run(
        &self,
        request: QueryRequest,
        sink: Arc<dyn RunSink>,
        abort: Abort,
    ) -> Result<QueryStop, QueryError> {
        let context = ContextRequest {
            default_machine: None,
            capabilities: None,
            session: request.session.clone(),
            workspace: request.workspace.clone(),
            agent: request.agent.clone(),
            source: request.source.clone(),
            mode: request.mode,
            tool_names: Vec::new(),
            selection: request.selection.clone(),
            plan_flags: Default::default(),
            mcp: None,
            prompt: None,
        };
        let system = self
            .context
            .build(context, &request.messages)
            .await
            .unwrap()
            .system;
        let tools = self
            .tools
            .tools()
            .iter()
            .map(|tool| tool.name().to_owned())
            .collect();
        let session = request.session.clone();
        let default_machine = sink.default_machine().await;
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Seen {
                tools,
                system,
                request,
                default_machine,
            });
        let gate = match &self.gate {
            Some(Gate::Shared(gate)) => Some(gate.clone()),
            Some(Gate::PerSession(gates)) => Some(gates.of(&session)),
            None => None,
        };
        if let Some(gate) = gate {
            tokio::select! {
                () = gate.notified() => {}
                () = abort.aborted() => return Ok(QueryStop::Aborted),
            }
        }
        // 一个工具边界：取走发给这次运行的通知（query.md §5.1）。
        for notice in sink.take_notices().await {
            self.absorbed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((session.clone(), notice));
        }
        sink.commit_message(report_message("Hello from the subagent."))
            .await?;
        // K4：报告已提交后以模型错误结束——失败结果的 `<result>` 里就该有这段部分文本。
        if self.partial_failure {
            return Err(QueryError::Api {
                message: "simulated model failure".to_owned(),
            });
        }
        Ok(QueryStop::Completed)
    }
}

/// 父运行：在登记过的运行里调用一个工具，记下结果。校验不过时结果同执行管线
/// （`<tool_use_error>…</tool_use_error>`，is_error）。
pub(crate) struct ParentRunner {
    pub(crate) registry: Arc<dyn ToolRegistry>,
    /// 工具调用看到的机器与本机服务。
    pub(crate) machine: MachineEnv,
    pub(crate) local: LocalServices,
    pub(crate) tool: String,
    pub(crate) input: Value,
    pub(crate) output: Arc<Mutex<Option<ToolOutput>>>,
    /// 工具调用以错误结束时的文字（`ToolError::Cancelled` 一类；正常结束为空）。
    pub(crate) failure: Arc<Mutex<Option<String>>>,
    /// 这次父运行的 abort（登记簿里也有；抢占测试经它发 User/Submit）。
    pub(crate) run_abort: Arc<Mutex<Option<Abort>>>,
}

pub(crate) fn workspace() -> WorkspaceRef {
    WorkspaceRef {
        environment: EnvironmentId::new("local"),
        root: EnvPath::new("/Users/dev/work"),
    }
}

pub(crate) fn tool_context(session: &SessionId, run: &RunId) -> ToolUseContext {
    let env = Arc::new(UnusedEnvironment);
    ToolUseContext {
        session: session.clone(),
        run: run.clone(),
        tool_use: ToolUseId::new("toolu_1"),
        agent: None,
        workspace: workspace(),
        mode: PermissionMode::DontAsk,
        execution: nibi_kernel_api::permission::ExecutionState::from(PermissionMode::DontAsk),
        cancel: CancellationToken::new(),
        machine: machine(env.clone()),
        local: local_services(env),
        artifacts: Arc::new(MemoryStore::default()),
        interactions: Arc::new(RecordingSink::default()),
        operation: OperationContext {
            environment: EnvironmentId::new("local"),
            generation: Generation::new("g1"),
            owner_epoch: OwnerEpoch::LOCAL,
            operation: OperationId::new("op_1"),
            origin: Origin::Agent {
                session: session.clone(),
                run: run.clone(),
            },
        },
    }
}

#[async_trait]
impl QueryRunner for ParentRunner {
    async fn run(
        &self,
        request: QueryRequest,
        _sink: Arc<dyn RunSink>,
        abort: Abort,
    ) -> Result<QueryStop, QueryError> {
        *self
            .run_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(abort.clone());
        let tool = self.registry.find(&self.tool).unwrap();
        let (progress, _updates) = mpsc::channel(16);
        let mut context = tool_context(&request.session, &request.run);
        context.agent = request.agent.clone();
        context.machine = self.machine.clone();
        context.local = self.local.clone();
        // 执行管线给工具的取消令牌是这次运行的子令牌（executor.rs 的同一接法）：中止父运行
        // 时工具看得到（前台抢占测试靠它触发 Agent 的认领判断）。
        context.cancel = abort.token().child_token();
        let output = match tool.validate_input(&self.input, &context).await {
            Validation::Invalid { message, .. } => Some(ToolOutput {
                content: vec![ToolResultContent::Text {
                    text: format!("<tool_use_error>{message}</tool_use_error>"),
                }],
                is_error: true,
                display: Value::Null,
            }),
            Validation::Ok => match tool.call(self.input.clone(), context, progress).await {
                Ok(output) => Some(output),
                // 被取消的工具调用（ToolError::Cancelled）：记下错误文字，结果留空。
                Err(error) => {
                    *self.failure.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(error.to_string());
                    None
                }
            },
        };
        if let Some(output) = output {
            *self.output.lock().unwrap_or_else(PoisonError::into_inner) = Some(output);
        }
        Ok(QueryStop::Completed)
    }
}

/// 一次还在跑的可抢占调用（[`Harness::call_preemptible`] 的产物）。
pub(crate) struct PreemptibleCall {
    /// 调用的任务：结束时结果是结果文字（`None` 表示工具以错误结束，见 `failure`）。
    pub(crate) task: nibi_kernel_base::Task<Option<ToolOutput>>,
    /// 这次父运行的 abort（抢占用）。
    pub(crate) run_abort: Arc<Mutex<Option<Abort>>>,
    /// 工具调用以错误结束时的文字。
    pub(crate) failure: Arc<Mutex<Option<String>>>,
}

impl PreemptibleCall {
    /// 发出这次运行的抢占/中断。`run_abort` 已登记（测试先等它）。
    pub(crate) fn abort(&self, reason: AbortReason) {
        self.run_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .expect("the parent run is not registered yet")
            .abort(reason);
    }

    /// 等父运行的 abort 登记好（`ParentRunner::run` 的第一件事）。
    pub(crate) async fn registered(&self) {
        for _ in 0..10_000 {
            if self
                .run_abort
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
            {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the parent run was not registered");
    }
}

pub(crate) struct Harness {
    pub(crate) agents: Agents,
    pub(crate) store: Arc<MemoryStore>,
    pub(crate) tasks: Arc<MemoryTaskLists>,
    /// 子会话继承的附加目录（`spawn::create` 在写成功之后登记；测试据此核对顺序）。
    pub(crate) directories: Arc<nibi_kernel_api::session_paths::SessionDirectories>,
    pub(crate) seen: Arc<Mutex<Vec<Seen>>>,
    pub(crate) absorbed: Arc<Mutex<Vec<(SessionId, String)>>>,
    /// 父运行里工具调用看到的机器与本机服务（缺省什么都不支持）。
    pub(crate) machine: MachineEnv,
    pub(crate) local: LocalServices,
    /// 只读快照问过的压缩器（F112）：每次问的模型与档位。
    pub(crate) compactor: Arc<ContextFake>,
    pub(crate) _scope: TaskScope,
}

/// 只读快照用的压缩器替身（修复线 F112，tui-panels.md §1.7）：上下文用量是“历史条数 × 1000 / 10000”，提示是
/// `Used{历史条数}`；记下每次问的（模型，档位），好核对用的是子代理的选择。
#[derive(Default)]
pub(crate) struct ContextFake {
    pub(crate) asked: Mutex<Vec<(String, Option<String>)>>,
}

impl ContextFake {
    fn ask(&self, selection: &nibi_kernel_api::model::ModelSelection) {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((selection.model.clone(), selection.reasoning.clone()));
    }
}

#[async_trait]
impl nibi_kernel_api::compaction::Compactor for ContextFake {
    fn should_auto_compact(
        &self,
        _history: &[Message],
        _selection: &nibi_kernel_api::model::ModelSelection,
    ) -> bool {
        false
    }

    fn context_usage(
        &self,
        history: &[Message],
        selection: &nibi_kernel_api::model::ModelSelection,
    ) -> Option<(u64, u64)> {
        self.ask(selection);
        Some((history.len() as u64 * 1_000, 10_000))
    }

    fn context_notice(
        &self,
        history: &[Message],
        _selection: &nibi_kernel_api::model::ModelSelection,
    ) -> Option<nibi_kernel_api::compaction::ContextNotice> {
        Some(nibi_kernel_api::compaction::ContextNotice::Used {
            percent: history.len() as u64,
        })
    }

    async fn compact(
        &self,
        _request: nibi_kernel_api::compaction::CompactRequest,
        _cancel: CancellationToken,
    ) -> Result<
        nibi_kernel_api::compaction::CompactResult,
        nibi_kernel_api::orchestration::OrchestrationError,
    > {
        Err(
            nibi_kernel_api::orchestration::OrchestrationError::Unsupported {
                what: "compact".to_owned(),
            },
        )
    }
}

pub(crate) fn harness(gate: Option<Arc<Notify>>) -> Harness {
    built(
        gate.map(Gate::Shared),
        true,
        machine(Arc::new(UnusedEnvironment)),
        no_peers(),
    )
}

fn no_peers() -> Arc<dyn nibi_kernel_api::peers::PeerMessaging> {
    Arc::new(nibi_kernel_api::peers::NoPeers)
}

/// 同伴会话换成 `peers`（cross-session.md §1.3、§1.4）。
pub(crate) fn with_peers(peers: Arc<dyn nibi_kernel_api::peers::PeerMessaging>) -> Harness {
    built(None, true, machine(Arc::new(UnusedEnvironment)), peers)
}

/// 每个子会话分别放行；`keep_alive` 是交互模式（停放）还是 `-p`。
pub(crate) fn held(gates: &Gates, keep_alive: bool) -> Harness {
    held_with_env(gates, keep_alive, Arc::new(UnusedEnvironment))
}

/// 同 [`held`]，agents 自己用的执行环境换成 `env`（子会话里后台命令的通知，agents.md §5.2）。
pub(crate) fn held_with_env<E: AllPorts + 'static>(
    gates: &Gates,
    keep_alive: bool,
    env: Arc<E>,
) -> Harness {
    built(
        Some(Gate::PerSession(gates.clone())),
        keep_alive,
        machine(env),
        no_peers(),
    )
}

/// 基础注册表按规则藏起 `hidden` 里的名字（整个工具的 deny 规则，tools-files.md §1.1.1）。
pub(crate) fn hiding(hidden: &'static [&'static str]) -> Harness {
    built_with(
        None,
        true,
        machine(Arc::new(UnusedEnvironment)),
        no_peers(),
        hidden,
        Arc::new(FixedClock(1_000)),
        false,
    )
}

/// 藏起一些名字的基础注册表：自己的工具里去掉它们，`hides` 告诉外层。
struct Hiding {
    inner: ListTools,
    hidden: &'static [&'static str],
}

impl ToolRegistry for Hiding {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let mut tools = self.inner.tools();
        tools.retain(|tool| !self.hidden.contains(&tool.name()));
        tools
    }

    fn find(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.inner
            .find(name)
            .filter(|_| !self.hidden.contains(&name))
    }

    fn hides(&self, name: &str) -> bool {
        self.hidden.contains(&name)
    }
}

fn built(
    gate: Option<Gate>,
    keep_alive: bool,
    machine: MachineEnv,
    peers: Arc<dyn nibi_kernel_api::peers::PeerMessaging>,
) -> Harness {
    built_with(
        gate,
        keep_alive,
        machine,
        peers,
        &[],
        Arc::new(FixedClock(1_000)),
        false,
    )
}

/// 同 [`held_with_env`]，另给时钟（子代理里 monitor 的批与到期按时钟算，agents.md §5.3）。
pub(crate) fn held_with_clock<E: AllPorts + 'static>(
    gates: &Gates,
    keep_alive: bool,
    env: Arc<E>,
    clock: Arc<dyn nibi_kernel_api::clock::Clock>,
) -> Harness {
    built_with(
        Some(Gate::PerSession(gates.clone())),
        keep_alive,
        machine(env),
        no_peers(),
        &[],
        clock,
        false,
    )
}

/// 同 [`harness`]，另给执行环境的注册表（R3：远端机器上的 TaskStop、子代理的缺省机器）。
pub(crate) fn with_machines(
    machines: Arc<dyn nibi_kernel_api::env_registry::EnvironmentRegistry>,
) -> Harness {
    let local = machines.local_machine();
    built_full(
        None,
        false,
        local,
        no_peers(),
        &[],
        Arc::new(FixedClock(1_000)),
        Some(machines),
        false,
    )
}

fn built_with(
    gate: Option<Gate>,
    keep_alive: bool,
    machine_env: MachineEnv,
    peers: Arc<dyn nibi_kernel_api::peers::PeerMessaging>,
    hidden: &'static [&'static str],
    clock: Arc<dyn nibi_kernel_api::clock::Clock>,
    partial_failure: bool,
) -> Harness {
    built_full(
        gate,
        keep_alive,
        machine_env,
        peers,
        hidden,
        clock,
        None,
        partial_failure,
    )
}

/// 同 [`harness`]，但子循环先产出一段报告再失败（K4：失败回传部分结果）。
pub(crate) fn failing_harness(gate: Option<Arc<Notify>>) -> Harness {
    built_with(
        gate.map(Gate::Shared),
        true,
        machine(Arc::new(UnusedEnvironment)),
        no_peers(),
        &[],
        Arc::new(FixedClock(1_000)),
        true,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "test harness matrix builder preserves explicit per-dimension overrides"
)]
fn built_full(
    gate: Option<Gate>,
    keep_alive: bool,
    machine_env: MachineEnv,
    peers: Arc<dyn nibi_kernel_api::peers::PeerMessaging>,
    hidden: &'static [&'static str],
    clock: Arc<dyn nibi_kernel_api::clock::Clock>,
    machines: Option<Arc<dyn nibi_kernel_api::env_registry::EnvironmentRegistry>>,
    partial_failure: bool,
) -> Harness {
    let scope = TaskScope::root("agents-test", |_| {});
    let store = Arc::new(MemoryStore::default());
    let tasks = Arc::new(MemoryTaskLists::default());
    let directories = Arc::new(nibi_kernel_api::session_paths::SessionDirectories::new());
    let queries = FakeQueries {
        gate,
        partial_failure,
        ..FakeQueries::default()
    };
    let seen = queries.seen.clone();
    let absorbed = queries.absorbed.clone();
    let base: Vec<Arc<dyn Tool>> = ["Bash", "Read", "Edit", "Workflow"]
        .into_iter()
        .map(|name| Arc::new(FakeTool::new(name, true, "")) as Arc<dyn Tool>)
        .collect();
    let compactor = Arc::new(ContextFake::default());
    let ports = AgentsPorts {
        directories: directories.clone(),
        plugins: None,
        store: store.clone(),
        ids: Arc::new(SequentialIds::default()),
        clock,
        compactor: compactor.clone(),
        machines: machines.unwrap_or_else(|| {
            Arc::new(nibi_kernel_api::env_registry::LocalRegistry::new(
                machine_env.clone(),
                nibi_kernel_api::testing::local_services(Arc::new(UnusedEnvironment)),
            ))
        }),
        machine: machine_env,
        catalog: Arc::new(crate::AgentCatalog::new(
            Arc::new(UnusedEnvironment),
            Arc::new(UnusedEnvironment),
        )),
        tasks: tasks.clone() as Arc<dyn TaskListStore>,
        todos: Arc::new(MemoryTodos::default()),
        queries: Arc::new(queries),
        context: Arc::new(FixedContext(Vec::new())),
        spawner: scope.spawner(),
        shell_notice: |notice| ("completed", format!("<task-id>{}</task-id>", notice.task)),
        monitor: crate::MonitorTexts {
            notice: |notice| format!("{notice:?}"),
            end: |notice, events| {
                (
                    "completed",
                    format!("<task-id>{}</task-id> end {events:?}", notice.task),
                )
            },
        },
        peers,
    };
    let agents = Agents::new(
        ports,
        Arc::new(Hiding {
            inner: ListTools(base),
            hidden,
        }),
        AgentsConfig {
            task_tools: true,
            todo_tools: true,
            keep_alive,
            // 交互模式（停放）时后台子代理也能询问（agents.md §4.1.1）；测试的交互替身不给会话级入口。
            background_prompts: keep_alive,
            // fork 子代理由 TUI 的集成测试与 fork_tests.rs 覆盖（agents.md §8.1）。
            fork: false,
            subagents_enabled: true,
        },
    );
    Harness {
        agents,
        store,
        tasks,
        directories,
        seen,
        absorbed,
        machine: machine(Arc::new(UnusedEnvironment)),
        local: local_services(Arc::new(UnusedEnvironment)),
        compactor,
        _scope: scope,
    }
}

impl Harness {
    /// 同一份存储上的第二套 `Agents`（模拟进程重启：`Live`、Hub 与子循环记录都是新的）。
    /// 返回的 `seen` 是新进程的子循环记录。
    pub(crate) fn reboot(&self) -> (Agents, Arc<Mutex<Vec<Seen>>>) {
        let queries = FakeQueries::default();
        let seen = queries.seen.clone();
        let base: Vec<Arc<dyn Tool>> = ["Bash", "Read", "Edit", "Workflow"]
            .into_iter()
            .map(|name| Arc::new(FakeTool::new(name, true, "")) as Arc<dyn Tool>)
            .collect();
        let ports = AgentsPorts {
            directories: self.directories.clone(),
            plugins: None,
            store: self.store.clone(),
            ids: Arc::new(SequentialIds::default()),
            clock: Arc::new(FixedClock(1_000)),
            compactor: Arc::new(ContextFake::default()),
            machines: Arc::new(nibi_kernel_api::env_registry::LocalRegistry::new(
                self.machine.clone(),
                self.local.clone(),
            )),
            machine: self.machine.clone(),
            catalog: Arc::new(crate::AgentCatalog::new(
                Arc::new(UnusedEnvironment),
                Arc::new(UnusedEnvironment),
            )),
            tasks: self.tasks.clone() as Arc<dyn TaskListStore>,
            todos: Arc::new(MemoryTodos::default()),
            queries: Arc::new(queries),
            context: Arc::new(FixedContext(Vec::new())),
            spawner: self._scope.spawner(),
            shell_notice: |notice| ("completed", format!("<task-id>{}</task-id>", notice.task)),
            monitor: crate::MonitorTexts {
                notice: |notice| format!("{notice:?}"),
                end: |notice, events| {
                    (
                        "completed",
                        format!("<task-id>{}</task-id> end {events:?}", notice.task),
                    )
                },
            },
            peers: no_peers(),
        };
        let agents = Agents::new(
            ports,
            Arc::new(ListTools(base)),
            AgentsConfig {
                task_tools: true,
                todo_tools: true,
                keep_alive: false,
                background_prompts: false,
                fork: false,
                subagents_enabled: true,
            },
        );
        (agents, seen)
    }

    /// 父运行里工具调用看到的机器与本机服务换成 `env`（一个替身实现全部端口）。
    pub(crate) fn set_env<E: AllPorts + 'static>(&mut self, env: Arc<E>) {
        self.machine = machine(env.clone());
        self.local = local_services(env);
    }

    /// 在会话 `session` 的一次运行里调用 `tool`。
    pub(crate) async fn call(&self, session: &str, tool: &str, input: Value) -> ToolOutput {
        let output = Arc::new(Mutex::new(None));
        let parent = ParentRunner {
            registry: self.agents.registry(),
            machine: self.machine.clone(),
            local: self.local.clone(),
            tool: tool.to_owned(),
            input,
            output: output.clone(),
            failure: Arc::new(Mutex::new(None)),
            run_abort: Arc::new(Mutex::new(None)),
        };
        let runner = self.agents.track(Arc::new(parent));
        let session = SessionId::new(session);
        self.store
            .create(nibi_kernel_api::store::SessionMeta {
                id: session.clone(),
                kind: nibi_kernel_api::store::SessionKind::Interactive,
                parent: None,
                workspace: workspace(),
                title: String::new(),
                trace: nibi_kernel_api::ids::TraceId::new(session.as_str()),
                created_at_ms: 0,
            })
            .await
            .unwrap();
        // 子会话里的调用带子代理 ID（与主循环相同）：`sess_subagent_<id>` 里的 `<id>`。
        let agent = session
            .as_str()
            .strip_prefix("sess_subagent_")
            .map(nibi_kernel_api::ids::AgentId::new);
        let request = QueryRequest {
            session,
            run: RunId::new(format!("run_parent_{tool}")),
            workspace: workspace(),
            agent,
            messages: Vec::new(),
            selection: selection(),
            mode: PermissionMode::DontAsk,
            source: QuerySource::MainThread,
            max_turns: None,
            prompt_hook_messages: Vec::new(),
        };
        runner
            .run(request, Arc::new(RecordingSink::default()), Abort::new())
            .await
            .unwrap();
        output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap()
    }

    /// 同 [`Harness::call`]，但父运行的 abort 交给调用方（前台抢占测试用）：调用在 agents 的
    /// 作用域任务里跑，工具调用的取消令牌接在这次运行的 abort 上。工具以错误结束时结果为空、
    /// 错误文字在 `failure`。
    pub(crate) fn call_preemptible(
        &self,
        session: &str,
        tool: &str,
        input: Value,
    ) -> PreemptibleCall {
        let output = Arc::new(Mutex::new(None));
        let failure = Arc::new(Mutex::new(None));
        let run_abort = Arc::new(Mutex::new(None));
        let parent = ParentRunner {
            registry: self.agents.registry(),
            machine: self.machine.clone(),
            local: self.local.clone(),
            tool: tool.to_owned(),
            input,
            output: output.clone(),
            failure: failure.clone(),
            run_abort: run_abort.clone(),
        };
        let runner = self.agents.track(Arc::new(parent));
        let store = self.store.clone();
        let spawner = self._scope.spawner();
        let name = tool.to_owned();
        let target = session.to_owned();
        let task = spawner.spawn("test-parent", async move {
            let session = SessionId::new(target);
            store
                .create(nibi_kernel_api::store::SessionMeta {
                    id: session.clone(),
                    kind: nibi_kernel_api::store::SessionKind::Interactive,
                    parent: None,
                    workspace: workspace(),
                    title: String::new(),
                    trace: nibi_kernel_api::ids::TraceId::new(session.as_str()),
                    created_at_ms: 0,
                })
                .await
                .unwrap();
            let agent = session
                .as_str()
                .strip_prefix("sess_subagent_")
                .map(nibi_kernel_api::ids::AgentId::new);
            let request = QueryRequest {
                session,
                run: RunId::new(format!("run_parent_{name}")),
                workspace: workspace(),
                agent,
                messages: Vec::new(),
                selection: selection(),
                mode: PermissionMode::DontAsk,
                source: QuerySource::MainThread,
                max_turns: None,
                prompt_hook_messages: Vec::new(),
            };
            runner
                .run(request, Arc::new(RecordingSink::default()), Abort::new())
                .await
                .unwrap();
            output
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        });
        PreemptibleCall {
            task,
            run_abort,
            failure,
        }
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 后台子代理在自己的任务里跑：让出执行权，直到子循环至少开始了 `count` 次。
    pub(crate) async fn started(&self, count: usize) -> Vec<Seen> {
        for _ in 0..10_000 {
            let seen = self.seen();
            if seen.len() >= count {
                return seen;
            }
            tokio::task::yield_now().await;
        }
        panic!("the subagent loop did not start {count} times");
    }
}

pub(crate) fn text(output: &ToolOutput) -> String {
    match output.content.as_slice() {
        [nibi_kernel_api::message::ToolResultContent::Text { text }] => text.clone(),
        other => panic!("unexpected content {other:?}"),
    }
}
