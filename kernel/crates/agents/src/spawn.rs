//! 跑一个子代理：建子会话、组装子循环、等它结束、整理结果（docs/specs/rust-cli/agents.md §4、§5）。

use std::sync::Arc;

use nibi_kernel_api::abort::{Abort, AbortReason};
use nibi_kernel_api::env_shell;
use nibi_kernel_api::ids::{AgentId, OwnerEpoch, SessionId, ToolUseId, TraceId};
use nibi_kernel_api::message::{ContentBlock, Message, Usage, UserMessage, UserOrigin};
use nibi_kernel_api::metering::CallStatus;
use nibi_kernel_api::model::{ModelSelection, QuerySource};
use nibi_kernel_api::orchestration::{QueryError, QueryRequest, QueryStop, ToolRegistry};
use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::store::{
    Fact, FactBatch, SessionKind, SessionMeta, StoreError, TurnAnchor,
};
use tokio_util::sync::CancellationToken;

use crate::Core;
use crate::child::{ChildSink, Parent};
use crate::context::SubagentContext;
use crate::coordinator;
use crate::live::{AgentState, LiveAgent};
use crate::report::{self, Ending, Report};
use crate::routing;
use crate::runs::{RunInfo, Tracked};
use crate::selection::AgentModelSelection;
use crate::toolset::{FilteredTools, ToolRule};

/// 子代理的模型：设置页覆盖（`agents-state.json`）> 定义里的 pin（`model` + `thoughtLevel`）> 继承父运行。
/// 覆盖与 pin 都是完整选择（Provider 限定）；账号连接只在 provider 与父会话相同时沿用（Team Plan 的团队项目，
/// 工作线 F49）。Agent 调用参数 `effort` 最后覆盖档位（NIBI 的历史行为）。
pub(crate) fn selection(
    parent: &ModelSelection,
    pin: Option<&AgentModelSelection>,
    over: Option<&AgentModelSelection>,
    effort: Option<String>,
) -> ModelSelection {
    let mut selection = match over.or(pin) {
        Some(chosen) => chosen.selection(parent),
        None => parent.clone(),
    };
    if effort.is_some() {
        selection.reasoning = effort;
    }
    selection
}

/// 模式的严格程度（Node 3.17.2 `PERMISSION_MODE_STRICTNESS`：plan < build < edit < guarded < yolo）。
/// `auto` 尚未实现，不参与比较；`dontAsk` 是 NIBI 的命令行模式，与 build 同级（它只会多拒绝询问，不会放宽）。
fn strictness(mode: PermissionMode) -> Option<u8> {
    match mode {
        PermissionMode::Plan => Some(0),
        PermissionMode::Default | PermissionMode::DontAsk => Some(1),
        PermissionMode::AcceptEdits => Some(2),
        PermissionMode::Guarded => Some(3),
        PermissionMode::BypassPermissions => Some(4),
        PermissionMode::Auto => None,
    }
}

/// 子模式只能收紧父模式（Node `restrictPermissionMode`）：返回更严格的一个；任一方无法比较（`auto`）时
/// 继承父模式。修复线 A2：以前只收紧 bypassPermissions，`edit`/`guarded` 一类声明能把 build 父会话放宽。
pub(crate) fn restrict(parent: PermissionMode, child: PermissionMode) -> PermissionMode {
    match (strictness(parent), strictness(child)) {
        (Some(parent_rank), Some(child_rank)) if child_rank < parent_rank => child,
        _ => parent,
    }
}

/// 子代理的模式：定义里的 `permissionMode` 只能在父运行的模式上收紧；没有声明时继承父运行（含 plan）。
/// 插件 profile 的声明同样走这里（只收紧）：插件是第三方代码，不能借声明把父会话变宽。
pub(crate) fn mode(parent: PermissionMode, declared: Option<PermissionMode>) -> PermissionMode {
    match declared {
        Some(declared) => restrict(parent, declared),
        None => parent,
    }
}

/// 子代理的执行状态（Node `resolveExecutionState({mode: childMode === "plan" ? config.mode : childMode,
/// planEnabled: childMode === "plan"})`）：声明收紧后的模式是 plan 时保留 plan 开关、基础模式继承父会话；
/// 其余情况就是那个模式（plan 关着）。父会话的执行状态由 `ToolUseContext.execution` 给出。
pub(crate) fn execution(
    parent: nibi_kernel_api::permission::ExecutionState,
    declared: Option<PermissionMode>,
) -> nibi_kernel_api::permission::ExecutionState {
    let child = mode(parent.effective(), declared);
    if child == PermissionMode::Plan {
        nibi_kernel_api::permission::ExecutionState {
            mode: parent.base_mode(),
            plan: true,
        }
    } else {
        nibi_kernel_api::permission::ExecutionState::from(child)
    }
}

pub(crate) fn user(core: &Core, text: &str, origin: UserOrigin) -> Message {
    Message::User(UserMessage {
        id: core.ports.ids.message(),
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        origin,
    })
}

/// 提交到子会话；返回这一批之后的当前轮（子会话的当前轮由这里与 `ChildSink` 持有，node-store.md §4，修复线 F6）。
pub(crate) async fn commit(
    core: &Core,
    session: &SessionId,
    facts: Vec<Fact>,
    current: Option<&TurnAnchor>,
) -> Result<Option<TurnAnchor>, StoreError> {
    let turn = TurnAnchor::after(current, &facts, || core.ports.ids.turn());
    let batch = FactBatch {
        owner_epoch: OwnerEpoch::LOCAL,
        command: None,
        facts,
        turn: turn.clone(),
    };
    core.ports.store.commit(session, batch).await?;
    Ok(turn)
}

/// 建子会话并应用首批事实，一个事务写完（[`nibi_kernel_api::store::SessionStore::create_and_commit`]，
/// Node `commitForkBundle` 的同款保证）：批次失败时连会话行一起回滚，调用方也不会登记任何内存状态。
async fn create_with_facts(
    core: &Core,
    meta: SessionMeta,
    facts: Vec<Fact>,
) -> Result<Option<TurnAnchor>, StoreError> {
    let turn = TurnAnchor::after(None, &facts, || core.ports.ids.turn());
    let batch = FactBatch {
        owner_epoch: OwnerEpoch::LOCAL,
        command: None,
        facts,
        turn: turn.clone(),
    };
    core.ports.store.create_and_commit(meta, batch).await?;
    Ok(turn)
}

/// 一次运行的开头：历史（最后一条是这次运行的输入）与子会话的当前轮。
pub(crate) struct Opening {
    pub(crate) messages: Vec<Message>,
    pub(crate) turn: Option<TurnAnchor>,
}

/// 建子会话并提交模型、模式与第一条 user 消息；返回登记好的子代理（状态为运行中）。
pub(crate) async fn create(
    core: &Core,
    mut agent: LiveAgent,
    parent: &RunInfo,
    prompt: &str,
) -> Result<(LiveAgent, Opening), StoreError> {
    let meta = SessionMeta {
        id: agent.child.clone(),
        kind: SessionKind::Subagent,
        parent: Some(parent.session.clone()),
        workspace: agent.workspace.clone(),
        title: agent.description.clone(),
        trace: TraceId::new(agent.root.as_str()),
        created_at_ms: core.ports.clock.now_ms(),
    };
    let first = user(core, prompt, UserOrigin::Human);
    let mut facts = vec![
        Fact::ModelSelected {
            selection: agent.selection.clone(),
        },
        // 子会话的执行状态整体落库（基础模式 + plan）：只写 `ModeChanged{plan}` 时续写会丢掉基础模式
        // （Node 的子会话也持久化 `childExecutionState`，修复线 A1/A2）。
        Fact::ExecutionChanged {
            state: agent.execution,
        },
    ];
    // fork：子会话记下父会话与切点（溯源用，node-store.md §4.8.1）；继承的前缀不落库。
    if let Some(prefix) = &agent.fork_prefix {
        facts.push(Fact::Entry {
            kind: crate::fork::PARENT_ENTRY.to_owned(),
            id: agent.agent.as_str().to_owned(),
            data: serde_json::json!({
                "parentSession": parent.session.as_str(),
                "throughMessageId": prefix
                    .iter()
                    .rev()
                    .nth(2)
                    .map(|message| message.id().as_str().to_owned()),
                "toolUseId": agent.tool_use.as_ref().map(|id| id.as_str().to_owned()),
            }),
        });
    }
    // 重启后续跑要用的身份（docs/subagent-restart-resume.md）：与模型/模式/第一条消息同一批落库，
    // 冷加载时进程里已没有 `Live`，只有这条 entry 能说明“这个子会话是谁、属于谁”。
    facts.push(Fact::Entry {
        kind: crate::restore::SPAWN_ENTRY.to_owned(),
        id: agent.agent.as_str().to_owned(),
        data: serde_json::json!({
            "agentId": agent.agent.as_str(),
            "childSessionId": agent.child.as_str(),
            "parentSession": parent.session.as_str(),
            "rootSession": agent.root.as_str(),
            "ownerAgentId": agent.owner.as_ref().map(AgentId::as_str),
            "depth": agent.depth,
            "toolUseId": agent.tool_use.as_ref().map(ToolUseId::as_str),
            "description": &agent.description,
            "agentType": &agent.definition.agent_type,
            "workspace": &agent.workspace,
            "machine": &agent.machine,
            "selection": &agent.selection,
            "execution": agent.execution,
            "background": agent.background,
            "fork": agent.fork_prefix.is_some(),
            "createdAtMs": core.ports.clock.now_ms(),
        }),
    });
    facts.push(Fact::Entry {
        kind: crate::restore::RUN_ENTRY.to_owned(),
        id: agent.agent.as_str().to_owned(),
        data: serde_json::json!({ "startedAtMs": core.ports.clock.now_ms() }),
    });
    facts.push(Fact::MessageAppended {
        message: first.clone(),
    });
    // 会话行与首批事实一个事务写完（`SessionStore::create_and_commit`，Node `commitForkBundle` 的
    // 同款保证）：批次失败时不留子会话行。内存登记全部放在写成功之后——失败时不会留下指向不存在
    // 会话的条目（以前先建行、再登记、最后提交，提交失败会同时留下孤儿行与登记）。
    let turn = create_with_facts(core, meta, facts).await?;
    // 子代理会话看到与父会话同一批会话级 MCP 工具（Node 的子代理 app 继承父 `config.mcp`），
    // 也继承父会话的附加工作目录与插件快照（skills/hooks/agents）。这三步都是内存拷贝，不会失败。
    core.inherit_session_mcp(&parent.session, &agent.child);
    core.inherit_session_directories(&parent.session, &agent.child);
    core.inherit_session_plugins(&parent.session, &agent.child);
    // 子会话的 cwd 必须在第一次执行之前生效（`create` 返回后调用方立刻开始跑子循环）；执行环境不支持
    // 时按 F19 的契约从工作区根开始（`inherit_directory` 自己记 debug），不会留下半初始化的会话。
    inherit_directory(core, &agent).await;
    agent.state = AgentState::Running {
        abort: Abort::new(),
        mailbox: Vec::new(),
    };
    core.live.insert(agent.clone());
    // 子代理开始：告诉顶层会话（会话 actor 把它写成 `KernelEvent::Subagent`，
    // `v4/telemetry/event` 的 `subagent.lifecycle` 事实从那里来）。
    // 在 `insert` 之后发：收到信号的一方去读目录时，表里已经有它。
    core.hub.subagent_lifecycle(
        &agent,
        nibi_kernel_api::agents::SubagentLifecyclePhase::Spawned,
        // 开始时状态就是 running（Node `SubagentSpawned.payload.status`）。
        "running".to_owned(),
        None,
    );
    let messages = with_prefix(&agent, vec![first]);
    Ok((agent, Opening { messages, turn }))
}

/// 子会话的当前目录取父会话此刻的当前目录（派生时复制父会话的 cwd，之后主线程的
/// `cd` 传不过去，tools-files.md §3.3）。缺陷修复（F19）：以前子会话没有自己的 shell cwd，文件工具、判决链与 Bash 都
/// 落回工作区根——父会话 `cd sub` 之后，子代理的 `x.txt` 是根下的 x.txt。执行环境不支持时照旧（工作区根）。
async fn inherit_directory(core: &Core, agent: &LiveAgent) {
    let shell = core.ports.machine.shell().as_ref();
    let cwd = env_shell::current_dir(shell, &agent.workspace, &agent.parent).await;
    if let Err(error) = shell.set_shell_cwd(&agent.child, cwd).await {
        tracing::debug!(%error, "the subagent starts in the workspace root");
    }
}

/// 续跑已结束或停放的子代理：在子会话里追加 user 消息（SendMessage 是用户来源；通知是 meta，
/// 来源 `task-notification`，agents.md §5.1），返回完整历史。
pub(crate) async fn resume(
    core: &Core,
    agent: &LiveAgent,
    message: &str,
    origin: UserOrigin,
) -> Result<Opening, StoreError> {
    let loaded = core.ports.store.load(&agent.child).await?;
    let mut messages = with_prefix(agent, loaded.messages);
    let next = user(core, message, origin);
    let turn = commit(
        core,
        &agent.child,
        vec![
            // 新一轮开始：崩溃时用它和新旧 result 比较，旧结果不能掩盖这次运行。
            Fact::Entry {
                kind: crate::restore::RUN_ENTRY.to_owned(),
                id: agent.agent.as_str().to_owned(),
                data: serde_json::json!({ "startedAtMs": core.ports.clock.now_ms() }),
            },
            Fact::MessageAppended {
                message: next.clone(),
            },
        ],
        loaded.turn.as_ref(),
    )
    .await?;
    messages.push(next);
    Ok(Opening { messages, turn })
}

/// fork 的子会话只存自己的消息：前面拼上内存里继承的前缀（修复线 L-A，agents.md §8.1.3）。
fn with_prefix(agent: &LiveAgent, own: Vec<Message>) -> Vec<Message> {
    match &agent.fork_prefix {
        Some(prefix) => prefix.iter().cloned().chain(own).collect(),
        None => own,
    }
}

/// 一次子循环的结果。
pub(crate) struct Finished {
    pub(crate) ending: Ending,
    pub(crate) report: Report,
    /// 最后一次模型响应的用量明细（K4：失败结果也要带 usage，失败时往往只有部分响应）。
    pub(crate) usage: Option<Usage>,
    /// 子循环本身出错（不是模型的 API 错误）。
    pub(crate) error: Option<QueryError>,
}

fn abort_of(agent: &LiveAgent) -> Abort {
    match &agent.state {
        AgentState::Running { abort, .. } => abort.clone(),
        AgentState::Parked(_) | AgentState::Finished(_) => Abort::new(),
    }
}

/// 前台等待的取消面：父工具调用的取消令牌，与登记簿里这次运行的 abort（取消发生时读它的原因：
/// 只有立即发送抢占 `Submit` 认领转后台，用户中断、退出照旧取消），加上抢占后的改挂回调。
/// 改挂回调：给一条子代理审批的工具调用 id，actor 把它从回合级改挂会话级。
pub(crate) type Reclassify = Arc<
    dyn Fn(&ToolUseId) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

pub(crate) struct Foreground {
    pub(crate) cancel: CancellationToken,
    pub(crate) run_abort: Option<Abort>,
    /// 抢占认领后的改挂回调：actor 把子代理的审批从回合级改挂会话级（agents.md §4.1.1——
    /// 审批请求属于 child，不随父轮关闭）。
    pub(crate) request_reclassification: Option<Reclassify>,
}

/// 一次前台驱动（[`drive`] 带前台等待时）的结局。
pub(crate) enum Driven {
    /// 子代理在等待里结束：已经收尾结算（轮次与结果落库、停放/结束与通知路由）。`parked` 为真时
    /// 父调用回“已启动”（keepalive 停放）。
    Finished {
        finished: Box<Finished>,
        parked: bool,
    },
    /// 立即发送抢占认领：子代理转后台继续跑，父调用立即回“已启动”；轮次与结果的落库、停放与
    /// 通知由子任务在子循环结束时自己做（与 `background` 的后台续跑同一段收尾）。
    Backgrounded,
}

/// 前台等待的结束方式（两种都已完成收尾结算）。
enum Waited {
    /// 子循环结束、收尾结算已做（结果与停放与否）。
    Settled(Finished, bool),
    /// 抢占认领：子任务继续拥有子循环，收尾也在子任务里。
    Backgrounded,
}

/// 跑到结束。前台时 `foreground` 是父工具调用的取消面：取消发生时先做认领判断（同步段，见
/// [`run_loop`]），认领就转后台并立即回 [`Driven::Backgrounded`]，否则照旧取消并等收尾。
pub(crate) async fn drive(
    core: &Arc<Core>,
    agent: &LiveAgent,
    opening: Opening,
    parent: Option<Parent>,
    foreground: Option<Foreground>,
) -> Driven {
    let Opening { messages, turn } = opening;
    let started = core.ports.clock.now_ms();
    tracing::info!(
        event = "subagent.start",
        session = %agent.parent,
        agent = %agent.agent,
        child = %agent.child,
        agent_type = %agent.definition.agent_type,
        background = agent.background,
        depth = agent.depth,
        "subagent started"
    );
    let abort = abort_of(agent);
    // 这次运行开头的 user 消息是列表的最后一条（新建时是 prompt，续跑时是追加的消息）。
    let prompt = messages
        .last()
        .map_or_else(|| core.ports.ids.message(), |message| message.id().clone());
    let sink = Arc::new(
        ChildSink::new(
            core.ports.store.clone(),
            core.ports.ids.clone(),
            core.live.clone(),
            agent.agent.clone(),
            agent.child.clone(),
            prompt,
            parent,
        )
        .with_turn(turn)
        .with_execution(agent.execution)
        .asking(&agent.definition.agent_type, agent.asks.clone())
        .with_core(core.clone()),
    );
    let waited = match core.registry() {
        Some(registry) => {
            run_loop(core, agent, registry, messages, sink.clone(), abort, foreground, started)
                .await
        }
        // 主线程的注册表已随内核释放（R1-13）：不带工具空跑没有意义，按失败结束。
        None => {
            let result = Err(QueryError::Unsupported {
                what: "running a subagent after the kernel was released".to_owned(),
            });
            let (finished, parked) = settle_run(core, agent, &sink, started, result).await;
            Waited::Settled(finished, parked)
        }
    };
    match waited {
        Waited::Backgrounded => Driven::Backgrounded,
        Waited::Settled(finished, parked) => Driven::Finished {
            finished: Box::new(finished),
            parked,
        },
    }
}

/// 收尾三步：轮次与结果落库（[`finish`]）→ 结算（停放/结束 + 通知路由）→ 唤醒要续跑的。
/// 前台调用与被认领的后台续跑走同一段；返回结算是否停放。
async fn settle_run(
    core: &Arc<Core>,
    agent: &LiveAgent,
    sink: &Arc<ChildSink>,
    started: u64,
    result: Result<QueryStop, QueryError>,
) -> (Finished, bool) {
    let finished = finish(core, agent, sink, started, result).await;
    let settled = routing::settle(core, &agent.agent, &finished);
    routing::wake(core, settled.wakes).await;
    (finished, settled.parked)
}

/// 子循环结束后的落库：这一轮的用量、报表与重启恢复要用的终态（docs/subagent-restart-resume.md）。
async fn finish(
    core: &Arc<Core>,
    agent: &LiveAgent,
    sink: &Arc<ChildSink>,
    started: u64,
    result: Result<QueryStop, QueryError>,
) -> Finished {
    // 子会话这一轮的 `turn_usage`（usage.md §2.4）：用量行是观测，写不进去只记日志。
    let status = match &result {
        Ok(QueryStop::Aborted) => CallStatus::Cancelled,
        // 与终态一致：API 错误与 stop hook 阻塞都算这一轮失败（docs/subagent-restart-resume.md「顺带修正」）。
        Ok(QueryStop::ApiError { .. } | QueryStop::Blocked { .. }) | Err(_) => CallStatus::Error,
        Ok(QueryStop::Completed | QueryStop::MaxTurns) => CallStatus::Completed,
    };
    if let Err(error) = sink.commit(vec![Fact::TurnEnded { status }]).await {
        tracing::warn!(%error, "the subagent turn usage could not be stored");
    }
    let (last, tool_uses) = sink.outcome();
    let mut text = report::final_text(last.as_ref());
    let (ending, error) = ending_of(result, &mut text);
    let duration_ms = core.ports.clock.now_ms().saturating_sub(started);
    // 最后一次响应的用量明细与总数同源（`report::tokens`），失败时它就是部分产出的 usage。
    let usage = last.as_ref().and_then(|last| last.usage);
    let report = Report {
        text,
        tokens: report::tokens(usage),
        tool_uses,
        duration_ms,
    };
    // 重启后的终态（docs/subagent-restart-resume.md）：完成、失败与停止都写，恢复逻辑据此不再重跑
    // 用户停掉或已经结束的子代理；通知丢了时也靠它补发。写在 `TurnEnded` 之后，作为独立一批。
    let finished_at = core.ports.clock.now_ms();
    // 失败原因与通知同一份 provider 原文；补发通知时不再退化成 `Unknown error`。
    let failure = error.as_ref().map(QueryError::failure_message);
    let stored = Fact::Entry {
        kind: crate::restore::RESULT_ENTRY.to_owned(),
        id: agent.agent.as_str().to_owned(),
        data: serde_json::json!({
            "ending": ending.status(),
            "text": &report.text,
            "error": &failure,
            "tokens": report.tokens,
            "toolUses": report.tool_uses,
            "durationMs": report.duration_ms,
            "toolUseId": agent.tool_use.as_ref().map(ToolUseId::as_str),
            "finishedAtMs": finished_at,
        }),
    };
    if let Err(error) = sink.commit(vec![stored]).await {
        tracing::warn!(agent = %agent.agent, %error, "the subagent result could not be stored");
    }
    // `Option` 的字段在 None 时不写（logging.md §2）。
    tracing::info!(
        event = "subagent.end",
        session = %agent.parent,
        agent = %agent.agent,
        child = %agent.child,
        background = agent.background,
        ending = ?ending,
        duration_ms,
        tool_uses,
        error = failure.as_deref(),
        "subagent finished"
    );
    Finished {
        ending,
        report,
        usage,
        error,
    }
}

/// 子循环结果的终态：中止是 `Killed`；API 错误与 stop hook 阻塞是 `Failed`（以前算 `Completed`，重启恢复
/// 就无法区分“跑完了”和“网络失败”，docs/subagent-restart-resume.md「顺带修正」）；其余完成。子循环以一条
/// API 错误消息结束时，报表为空就用它当部分文本。
pub(crate) fn ending_of(
    result: Result<QueryStop, QueryError>,
    text: &mut String,
) -> (Ending, Option<QueryError>) {
    match result {
        Ok(QueryStop::Aborted) => (Ending::Killed, None),
        Ok(QueryStop::ApiError { message } | QueryStop::Blocked { message }) => {
            if text.is_empty() {
                *text = message.clone();
            }
            // `QueryError` 没有“API 错误”这一变体；`InvalidRequest` 是唯一带自由文本、且不冒充
            // 网络/协议错误的载体（错误文本原样进 `<summary>` 的 `failed: …`）。
            (
                Ending::Failed,
                Some(QueryError::Api { message }),
            )
        }
        Ok(QueryStop::Completed | QueryStop::MaxTurns) => (Ending::Completed, None),
        // 失败时 `<result>` 仍是已有的文本，错误进 `<summary>`（`failed: <error>`，agents.md §5）。
        Err(error) => (Ending::Failed, Some(error)),
    }
}

/// 组装子循环并跑到结束。前台时 `foreground` 是父工具调用的取消面：取消发生时先做认领判断——
/// 一段无 await 的同步代码里读原因、查注册表、选分支。所有等待出口（子循环先结束、取消先到、
/// 子循环出错）都汇进这段或 [`Waited`] 的两个分支：收尾期间的抢占不再误认领（注册表里已不是
/// 运行中，认领被拒），认了领的收尾按后台分支走路（agents.md §4.1.1）。
#[expect(
    clippy::too_many_arguments,
    reason = "unpacks explicit child loop wiring without adding a single-use parameter struct"
)]
async fn run_loop(
    core: &Arc<Core>,
    agent: &LiveAgent,
    registry: Arc<dyn ToolRegistry>,
    messages: Vec<Message>,
    sink: Arc<ChildSink>,
    abort: Abort,
    foreground: Option<Foreground>,
    started: u64,
) -> Waited {
    // fork：主线程的整份注册表与主线程的 system（同对照实现，修复线 L-A，agents.md §8.1.2）。
    let (tools, context): (
        Arc<dyn ToolRegistry>,
        Arc<dyn nibi_kernel_api::orchestration::ContextBuilder>,
    ) = if agent.fork_prefix.is_some() {
        (
            registry,
            Arc::new(crate::fork::ForkContext {
                inner: core.ports.context.clone(),
            }),
        )
    } else {
        // 子代理的控制工具（RespondToCoordinator）叠在按定义过滤之后的工具面上：定义点名的清单
        // 不含它也照样有，deny 仍然生效（Node `appendChildControlTool`）。
        let rule = ToolRule::new(&agent.definition, agent.background, agent.depth);
        let filtered: Arc<dyn ToolRegistry> = Arc::new(FilteredTools {
            inner: registry,
            rule: rule.clone(),
        });
        let coordinator: Arc<dyn nibi_kernel_api::tool::Tool> = Arc::new(
            coordinator::RespondToCoordinator::new(core.clone(), agent),
        );
        (
            Arc::new(coordinator::Tools::new(filtered, rule, coordinator)),
            Arc::new(SubagentContext {
                inner: core.ports.context.clone(),
                system: report::system(&agent.definition.prompt, &agent.selection),
            }),
        )
    };
    let runner = Tracked {
        inner: core.ports.queries.runner(tools, context),
        book: core.runs.clone(),
    };
    let request = QueryRequest {
        session: agent.child.clone(),
        run: core.ports.ids.run(),
        workspace: agent.workspace.clone(),
        agent: Some(agent.agent.clone()),
        messages,
        selection: agent.selection.clone(),
        mode: agent.mode(),
        source: QuerySource::Subagent(agent.definition.agent_type.clone()),
        max_turns: agent.definition.max_turns,
        prompt_hook_messages: Vec::new(),
    };
    let Some(foreground) = foreground else {
        let run_sink = sink.clone();
        let result = nibi_kernel_api::orchestration::QueryRunner::run(
            &runner, request, run_sink, abort,
        )
        .await;
        let (finished, parked) = settle_run(core, agent, &sink, started, result).await;
        return Waited::Settled(finished, parked);
    };
    // 抢占面：子循环放进 agents 作用域的任务里跑。认领后本调用立刻返回（句柄丢弃，任务仍属于
    // 作用域），任务把它跑到结束并在结束时自己收尾；照旧取消或子循环先结束时，收完尾的结果
    // 经任务交回来。
    let task_core = core.clone();
    let task_agent = agent.clone();
    let task_sink = sink.clone();
    let task_abort = abort.clone();
    let run_sink = sink.clone();
    let mut task = core.ports.spawner.spawn("subagent", async move {
        let result = nibi_kernel_api::orchestration::QueryRunner::run(
            &runner, request, run_sink, task_abort,
        )
        .await;
        settle_run(&task_core, &task_agent, &task_sink, started, result).await
    });
    tokio::select! {
        settled = &mut task => {
            let (finished, parked) = joined(settled);
            Waited::Settled(finished, parked)
        }
        () = foreground.cancel.cancelled() => {
            // 认领判断（全同步）：只有立即发送抢占（Submit）认领，Stop/断连/退出照旧取消。
            // 运行先一步结束（任务已收完尾）时不再认领——与「先结算后抢占」竞态的裁决在
            // `claim_background` 的一把锁里，以 agents 表为准。
            let reason = foreground.run_abort.as_ref().and_then(Abort::reason);
            if reason == Some(AbortReason::Submit)
                && core.live.claim_background(&agent.agent, task.is_finished())
            {
                tracing::info!(
                    event = "subagent.backgrounded",
                    session = %agent.parent,
                    agent = %agent.agent,
                    child = %agent.child,
                    "the preempted subagent keeps running in the background"
                );
                // 父调用面摘除：输出发端放手（父回合的收尾边界才到）、进度通道收走（管线以
                // 通道关闭为完成边界）；子代理的审批改挂会话级（回合收尾不再取消它们）。
                sink.claim(&|tool_use| {
                    let tool_use = tool_use.clone();
                    let request_reclassification = foreground.request_reclassification.clone();
                    Box::pin(async move {
                        if let Some(request_reclassification) = request_reclassification {
                            request_reclassification(&tool_use).await;
                        }
                    })
                        as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
                })
                .await;
                // 生命周期再宣告（按注册表现值）：启动事件当时按前台发的，投影的前台卡片
                // 靠这条 Spawned 翻成后台工作卡（`backgrounded` + `workId`），终态通知仍走原链。
                if let Some(entry) = core.live.get(&agent.agent) {
                    core.hub.subagent_lifecycle(
                        &entry,
                        nibi_kernel_api::agents::SubagentLifecyclePhase::Spawned,
                        "running".to_owned(),
                        None,
                    );
                }
                return Waited::Backgrounded;
            }
            // 照旧取消：原因原样传给子循环（用户中断、退出）。认领被拒的抢占也按普通取消传：
            // 子代理里再派生的 Agent 不因此转后台，随这次取消一起结束。
            abort.abort(match reason {
                Some(reason @ (AbortReason::User | AbortReason::Shutdown)) => reason,
                Some(AbortReason::Submit) | None => AbortReason::User,
            });
            let (finished, parked) = joined(task.await);
            Waited::Settled(finished, parked)
        }
    }
}

/// 子任务的结局：正常是收完尾的结果与停放与否；任务体出错（panic、作用域中止）按失败结束。
/// 结算没跑成时条目留在注册表里，由 TaskStop、无进展钟或关停回收——与修前子循环 panic 直接
/// 掀翻父任务相比，失败不再扩散。
fn joined(settled: Result<(Finished, bool), nibi_kernel_base::TaskError>) -> (Finished, bool) {
    match settled {
        Ok(settled) => settled,
        Err(error) => (
            Finished {
                ending: Ending::Failed,
                report: Report::default(),
                usage: None,
                error: Some(QueryError::Api {
                    message: error.to_string(),
                }),
            },
            false,
        ),
    }
}

/// 后台运行：在 agents 的作用域里跑；结束后按 agents.md §5.1 停放、续跑或送出通知
/// （收尾结算在 `drive` 里做）。
pub(crate) fn background(core: &Arc<Core>, agent: LiveAgent, opening: Opening) {
    let task_core = core.clone();
    let _task = core.ports.spawner.spawn("subagent", async move {
        drive(&task_core, &agent, opening, None, None).await;
    });
}

/// 新子代理的 ID（Node 的 `agent_<uuid>` 与 `sess_subagent_agent_<uuid>`）。
pub(crate) fn ids(core: &Core) -> (AgentId, SessionId) {
    core.ports.ids.subagent()
}

#[cfg(test)]
#[path = "spawn_tests.rs"]
mod tests;
