//! 能力之间的编排接口（docs/specs/rust-cli/README.md §3.1 规则 3）。
//!
//! 内核能力 crate 只依赖 kernel-api，彼此通过这里的 trait 调用，由 runtime 组装实现：
//! - query 用 [`ContextBuilder`]、[`ToolRegistry`]、[`ToolExecutor`]、[`Compactor`]、[`HookRunner`]；
//! - tools 的执行管线用 [`PermissionGate`]、[`HookRunner`]、[`Interactions`]；
//! - agents 与 compact 用 [`QueryRunner`] 跑子循环或摘要请求。

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::abort::Abort;
use crate::env::{EnvPath, WorkspaceRef};
use crate::ids::{AgentId, OperationId, RunId, SessionId, ToolUseId};
use crate::mcp_state::{McpConnections, McpView};
use crate::message::{AttachmentMessage, CompactTrigger, Message, UserMessage};
use crate::model::{BlockDelta, ModelError, ModelSelection, QuerySource, SystemBlock};
use crate::permission::{PermissionDecision, PermissionMode};
use crate::plan::PlanModeFlags;
use crate::store::StoreError;
use crate::tool::{Tool, ToolOutput, ToolProgress, ToolUseContext};

pub use crate::compaction::{
    AutoCompactOutcome, CompactRequest, CompactResult, CompactTracking, Compactor,
};
pub use crate::hooks::Absorbed;
pub use crate::hooks::{HookContext, HookEvent, HookEventName, HookOutcome, HookRunner, Steered};
pub use crate::hooks::{StopCondition, StopVerdict};

/// 一次主循环（或子代理、摘要）所需的输入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryRequest {
    pub session: SessionId,
    pub run: RunId,
    pub workspace: WorkspaceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    pub messages: Vec<Message>,
    pub selection: ModelSelection,
    pub mode: PermissionMode,
    pub source: QuerySource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// 人类输入的 UserPromptSubmit 结果（hook 的附加上下文等，还没有提交）。主循环在运行开始时先产生当步的
    /// attachment（[`ContextBuilder::turn_attachments`]），再提交它们（先产生 attachment、再跑
    /// UserPromptSubmit，docs/specs/rust-cli/query.md §1.1）。其他运行为空（修复线 F10 新增）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_hook_messages: Vec<Message>,
}

/// 主循环产生的、不需要持久化的事件（流式增量与工具进度）。完整的消息经
/// [`RunSink::commit_message`] 提交。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueryEvent {
    /// 模型流的增量；`message` 是正在生成的 assistant 消息的位置序号（本次运行内）。
    Delta {
        message: usize,
        index: usize,
        delta: BlockDelta,
    },
    ToolStarted {
        tool_use: ToolUseId,
        name: String,
        input: Value,
    },
    ToolProgress {
        tool_use: ToolUseId,
        progress: ToolProgress,
    },
    ToolFinished {
        tool_use: ToolUseId,
        output: ToolOutput,
    },
    /// 模型端口的通知（重试、停顿、恢复），只供显示（docs/specs/rust-cli/stall-visibility.md §1）。
    ModelNotice { notice: crate::model::ModelNotice },
    /// 模型请求的生命周期状态（`v4/telemetry/event` 的 `model.request.status` 事实来源）。
    ModelRequestStatus {
        status: crate::model::ModelRequestStatus,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum QueryStop {
    Completed,
    MaxTurns,
    Aborted,
    /// Stop hook 阻止了结束且次数用尽等由主循环判定的终止。
    Blocked {
        message: String,
    },
    /// 恢复分支用尽后以 API 错误结束（终止原因 `api_error` / `malformed_tool_use_exhausted`；
    /// `message` 是给用户的错误消息）。
    ApiError {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum QueryError {
    #[error(transparent)]
    Model(#[from] ModelError),
    #[error(transparent)]
    Store(#[from] StoreError),
    /// 模型请求以 API 错误结束（重试耗尽、内容拦截等），但错误不在 [`ModelError`] 的分类里。
    /// 子代理把它记成失败终态并原样展示；主循环用 `QueryStop::ApiError` 的同一段文字。
    #[error("{message}")]
    Api { message: String },
    #[error("not implemented: {what}")]
    Unsupported { what: String },
}

impl QueryError {
    /// 失败通知与 UI hover 使用的错误原文：模型/API 错误取 provider 返回的 message，
    /// 不附加 `rate limited:` / `server error 500:` 这类内核分类前缀（Node
    /// `selectExecutionErrorMessage` 同样只保留最内层原文）。没有 provider 原文的
    /// 错误（取消、存储、未实现）退回 `Display`。
    pub fn failure_message(&self) -> String {
        match self {
            Self::Api { message } => message.clone(),
            Self::Model(error) => error.provider_message(),
            Self::Store(_) | Self::Unsupported { .. } => self.to_string(),
        }
    }
}

/// 主循环的输出端，由会话 actor 实现（子代理、压缩各有自己的实现）。
///
/// 提交屏障：`commit_message` 与 `commit_intent` 在存储事务成功后才返回，主循环拿到 `Ok` 才继续
/// 下一步（执行工具、发下一次请求）。这样崩溃后，存储里的事实总是领先于外部副作用。
/// 待回答的交互（[`Interactions`]）也经这里：先持久化再通知前端。
#[async_trait]
pub trait RunSink: Interactions {
    /// 一条完整的消息（assistant、tool_result、attachment、system）：提交、进入会话历史、通知前端。
    async fn commit_message(&self, message: Message) -> Result<(), StoreError>;

    /// 执行有副作用的操作前登记意图（spec §6 规则 3）。
    async fn commit_intent(
        &self,
        operation: OperationId,
        fingerprint: String,
    ) -> Result<(), StoreError>;

    /// 不需要持久化的事件；返回 false 表示接收方已经关闭，主循环按中止处理。
    async fn emit(&self, event: QueryEvent) -> bool;

    /// 一组必须一起成立的消息（压缩的边界、摘要与附件，docs/specs/rust-cli/compact.md §6）：在一个
    /// 存储事务里提交。默认实现逐条提交，只用于没有事务的输出端（测试替身、只收集的输出端）。
    async fn commit_messages(&self, messages: Vec<Message>) -> Result<(), StoreError> {
        for message in messages {
            self.commit_message(message).await?;
        }
        Ok(())
    }

    /// 一条消息与它的计量事实在一个存储事务里提交（docs/specs/rust-cli/usage.md §2.5）：assistant 消息带这次
    /// 模型请求，工具结果带这次工具调用；`message` 为 None 时只提交计量（没有内容的失败请求、丢弃的响应）。
    /// 默认实现只提交消息、丢弃计量，只用于没有存储的输出端（测试替身、只收集的输出端）。
    async fn commit_metered(
        &self,
        message: Option<Message>,
        _metered: crate::metering::Metered,
    ) -> Result<(), StoreError> {
        match message {
            Some(message) => self.commit_message(message).await,
            None => Ok(()),
        }
    }

    /// 主循环开始一次压缩（自动或反应式），前端据此显示进度；默认忽略。
    async fn compact_started(&self, _trigger: CompactTrigger) {}

    /// 工具边界取走插话（`Delivery::Steer`）的输入，按提交顺序（docs/specs/rust-cli/query.md §4）。
    /// 取走即属于当前回合；本回合已中止时返回空，输入继续排队。没有插话来源的输出端用默认实现。
    async fn take_steering(&self) -> Vec<String> {
        Vec::new()
    }

    /// 工具边界并入的插话，带各自 UserPromptSubmit 的消息（query.md §4.1）。缺省：`take_steering`
    /// 的文本，没有 hook 消息。
    async fn take_steered(&self) -> Vec<Steered> {
        let prompts = self.take_steering().await;
        prompts.into_iter().map(Steered::plain).collect()
    }

    /// 工具边界取走发给这次运行的通知，按到达顺序，每条是通知全文（子代理派生的后台子代理结束，
    /// docs/specs/rust-cli/agents.md §5.1）。缺省为空：顶层会话的通知由会话 actor 在回合结束后
    /// 开新回合（query.md §5）。
    async fn take_notices(&self) -> Vec<String> {
        Vec::new()
    }

    /// 工具边界并入的插话与通知，按到达顺序（L18，query.md §5）。缺省：先插话、后通知。
    async fn take_absorbed(&self) -> Vec<Absorbed> {
        Absorbed::ordered(self.take_steered().await, self.take_notices().await)
    }

    /// 文本轮收口前的并入（Node 的 active-loop 在 text-only 收口后仍会读一次 priority <= next 的
    /// command snapshot）：**只有批里有插话（guide 输入）** 时才交出这一批并沿同一轮继续；只有通知
    /// 时返回 None，通知留在通道里，由会话在回合结束后开 model-only 轮（query.md §5）。
    ///
    /// 缺省不继续（测试替身与只看一次运行的输出端）。
    async fn take_absorbed_at_text_end(&self) -> Option<Vec<Absorbed>> {
        None
    }

    /// 会话现在的权限模式；主循环每一步与每次工具调用前读一次，工具改过的模式在同一回合里立即
    /// 生效（docs/specs/rust-cli/tools-more.md §2.3）。没有会话 owner 的输出端返回 None，主循环用
    /// 请求里的模式。
    async fn current_mode(&self) -> Option<PermissionMode> {
        None
    }

    /// 会话现在的权限模式与计划模式的会话标志，一次取回同一个快照（docs/specs/rust-cli/context.md
    /// §13.4）；主循环组装上下文时用。缺省：`current_mode` 加默认标志。
    async fn current_mode_and_plan_flags(&self) -> Option<(PermissionMode, PlanModeFlags)> {
        self.current_mode()
            .await
            .map(|mode| (mode, PlanModeFlags::default()))
    }

    /// 会话现在的执行状态（权限模式 + plan 开关），每次工具调用组装上下文时读一次。缺省：`current_mode`
    /// 换成的单值状态（plan 开时基础模式记作 default）。owner 是会话 actor 的输出端给完整快照，判决链据此在
    /// plan 开着时仍能认出 guarded 的危险命令。
    async fn current_execution(&self) -> Option<crate::permission::ExecutionState> {
        self.current_mode()
            .await
            .map(crate::permission::ExecutionState::from)
    }

    /// 会话现在的工作目录，读法同 `current_mode`（tools-more.md §11.4）；None 时用请求里的。
    async fn current_workspace(&self) -> Option<WorkspaceRef> {
        None
    }

    /// 这次运行的工具缺省在哪台机器上跑（R3，remote-exec.md §20.6）：子代理派生时 Agent 的 `machine`；None 是本机。
    async fn default_machine(&self) -> Option<String> {
        None
    }

    /// 会话现在的目标条件（`/goal`，docs/specs/rust-cli/goal.md §4）：主循环要正常结束时读一次。
    /// owner 是会话 actor；子代理与没有会话 owner 的输出端返回 None（不检查）。
    async fn current_goal(&self) -> Option<String> {
        None
    }

    /// 报告一次目标评估（goal.md §3）：actor 按判定提交反馈与 `goal_status`、改目标，返回已提交的
    /// 消息（主循环并入自己的历史）。`condition` 不是当前目标时什么都不做。缺省不提交。
    async fn goal_checked(
        &self,
        _condition: String,
        _verdict: crate::hooks::StopVerdict,
    ) -> Result<Vec<Message>, StoreError> {
        Ok(Vec::new())
    }

    /// 主会话当前的 prompt 快照（K6，[`crate::prompt_snapshot`]）：有快照时给出；`{cleared: true}` 与没有快照都是
    /// None。子代理、压缩与没有会话 owner 的输出端不持有快照，用缺省值。
    async fn prompt_snapshot(&self) -> Option<crate::prompt_snapshot::PromptSnapshot> {
        None
    }

    /// 主循环请求组装之后、模型调用之前记录 system 快照（K6）：只有主会话的输出端做（请求模型是会话模型选择、
    /// 且当前没有适用的快照时写）；写入失败只记 warning，不阻断回合。其他输出端忽略。
    async fn record_prompt_snapshot(&self, _selection: &ModelSelection, _system: &[SystemBlock]) {}

    /// 主会话这一刻钉住的模型可见输入（R09，[`crate::session_prompt::SessionPrompt`]）：主循环每一步读它（与
    /// 模式、工作区同一个快照）。没有会话 owner 的输出端返回 None，context 按进程配置组装（这个改动之前的行为）。
    async fn session_prompt(&self) -> Option<Arc<crate::session_prompt::SessionPrompt>> {
        None
    }

    /// 这一轮的工具禁用名单（NIBI #21，turn 级 toolDisallowlist）：主循环每一步与并入插话后读一次——
    /// 并入的插话会把它的名单并进正在跑的同一轮，所以与模式、工作区一样按 owner（会话 actor）的现值
    /// 读。命中的工具不进模型请求的工具清单，派发处再按 no_such_tool 同款结果复查，绝不执行。缺省空：
    /// 子代理、压缩与没有会话 owner 的输出端没有名单。
    async fn turn_tool_disallowlist(&self) -> Vec<String> {
        Vec::new()
    }
}

#[async_trait]
pub trait QueryRunner: Send + Sync {
    /// 跑到结束、中断或出错。消息经 `sink` 提交，返回值只给出停止原因。
    async fn run(
        &self,
        request: QueryRequest,
        sink: Arc<dyn RunSink>,
        abort: Abort,
    ) -> Result<QueryStop, QueryError>;
}

/// 组装一次模型请求的上下文所需的输入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextRequest {
    pub session: SessionId,
    pub workspace: WorkspaceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    pub source: QuerySource,
    pub mode: PermissionMode,
    pub tool_names: Vec<String>,
    /// 这一步请求的模型：决定模型身份段、知识截止时间与提示词变体。
    pub selection: ModelSelection,
    /// 计划模式的会话标志，与 `mode` 来自会话 actor 的同一个快照（docs/specs/rust-cli/context.md
    /// §13.4）。没有会话 owner 的输出端（子代理）为默认值。
    #[serde(default)]
    pub plan_flags: PlanModeFlags,
    /// 这一步模型的能力（生效配置，docs/specs/rust-cli/model.md §11，修复线 F23）：system 里提醒的措辞看它是否
    /// 支持对话中间的 system 消息。模型端口答不出时为 None（按模型卡片回退）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<crate::provider::ModelCapabilities>,
    /// 这一步的 MCP 状态，与 `tool_names` 出自同一份工具快照（[`ToolRegistry::snapshot`]，修复线 F36）：延迟工具
    /// 清单里的连接中服务器与 `mcp_instructions_delta` 看它（context.md §4.2）。没有快照的调用方为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<McpView>,
    /// 这次运行的缺省机器（远端执行 F98，docs/specs/rust-cli/remote-exec.md §25.2.1）：子代理派生时 Agent 的 `machine`
    /// （`RunSink::default_machine`）；本机为 None。机器清单提醒按它写“不写 `machine` 时在哪台机器上”。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_machine: Option<String>,
    /// 这一步会话钉住的模型可见输入（R09，[`crate::session_prompt::SessionPrompt`]）：system 段读 `system`，前端
    /// 能力（skill 提及）读 `live`；与 `mode`、`workspace` 出自同一个快照。None 时按进程配置组装（旧行为）。
    /// 只在内存：不从请求的线格式恢复，也不写进线格式。
    #[serde(skip)]
    pub prompt: Option<Arc<crate::session_prompt::SessionPrompt>>,
}

/// system prompt 段落、user / system context，以及这一步要追加的 attachment。
///
/// attachment 发给模型时的位置由 normalize 的规则决定，不在这里表达：
/// [`AttachmentMessage::role`] 为 user 的排在本轮人类输入之前、并进同一条 user 消息；为 system
/// 的折叠成紧跟其后的 `role: system` 消息（docs/specs/rust-cli/context.md §3）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuiltContext {
    pub system: Vec<SystemBlock>,
    /// 作为首条 meta user 消息注入、不落库的上下文（inline 渲染）。默认走 announced
    /// 渲染，规则文件与会话上下文都是 attachment，这里通常为空。
    pub user_context: Vec<UserMessage>,
    /// 这一步新增的 attachment；会作为消息落库，resume 后原样重放。
    pub attachments: Vec<AttachmentMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrchestrationError {
    #[error("{message}")]
    Failed { message: String },
    #[error("not implemented: {what}")]
    Unsupported { what: String },
}

#[async_trait]
pub trait ContextBuilder: Send + Sync {
    /// 一步的 system 段与这一步的 attachment。实现了 [`Self::turn_attachments`] 的，这里只给每一步的上下文
    /// 宣布（规则文件、会话上下文、日期、署名）。
    async fn build(
        &self,
        request: ContextRequest,
        history: &[Message],
    ) -> Result<BuiltContext, OrchestrationError>;

    /// 当步的 attachment（环境、模型、清单、nested memory、计划模式、剩余 token 等）。
    /// 主循环在运行开始（人类输入之后、UserPromptSubmit 的结果之前）与每个工具轮结束时调用，排在下一次自动
    /// 压缩之前（docs/specs/rust-cli/query.md §1.1，修复线 F10 新增）。缺省为空：没有拆开的实现在 `build`
    /// 里给出全部 attachment。
    async fn turn_attachments(
        &self,
        _request: ContextRequest,
        _history: &[Message],
    ) -> Result<Vec<AttachmentMessage>, OrchestrationError> {
        Ok(Vec::new())
    }

    /// 一次运行开始时的当步 attachment。主循环在运行开始时调它（不是 [`Self::turn_attachments`]），工具轮结束时
    /// 仍调 `turn_attachments`。缺省同 `turn_attachments`（主线程两处相同）；子代理给出进入子循环
    /// 前产生的那几项（延迟工具、环境、模型、skill，docs/specs/rust-cli/agents.md §4.3，修复线 F16 新增）。
    async fn start_attachments(
        &self,
        request: ContextRequest,
        history: &[Message],
    ) -> Result<Vec<AttachmentMessage>, OrchestrationError> {
        self.turn_attachments(request, history).await
    }
}

/// 新工作目录里还没宣布过的规则文件（`/cd` 给模型的说明的后半，docs/specs/rust-cli/tui-manage.md §7.1）。
/// context 实现；会话 actor 判定可以移动后用自己的活动历史调用（不复制历史）。
#[async_trait]
pub trait DirectoryRules: Send + Sync {
    /// `workspace.root` 的规则文件文字（`instructions` 的格式）；没有新文件时为 None。
    async fn directory_rules(
        &self,
        workspace: &WorkspaceRef,
        history: &[Message],
    ) -> Option<String>;
}

/// 没有规则文件的来源（测试与嵌入）。
pub struct NoDirectoryRules;

#[async_trait]
impl DirectoryRules for NoDirectoryRules {
    async fn directory_rules(
        &self,
        _workspace: &WorkspaceRef,
        _history: &[Message],
    ) -> Option<String> {
        None
    }
}

/// 当前可用的工具（内置 + MCP + 插件），按名字或别名查找。
pub trait ToolRegistry: Send + Sync {
    fn tools(&self) -> Vec<Arc<dyn Tool>>;
    fn find(&self, name: &str) -> Option<Arc<dyn Tool>>;

    /// 会话的工具查找（NIBI `createSession.mcpServers`）：会话级 MCP 工具只在创建它的会话里可见，
    /// 只按名字找会串到别的会话。缺省与 [`Self::find`] 相同（进程级注册表）。
    fn find_for(&self, _session: &SessionId, name: &str) -> Option<Arc<dyn Tool>> {
        self.find(name)
    }

    /// 注册了、但按暴露规则不出现在 [`Self::tools`] 里的工具（有 Bash 时的 Glob / Grep，内嵌搜索，
    /// docs/specs/rust-cli/tools-files.md §1.1）。子代理的工具清单点名它们、又没有 Bash 时补回（
    /// agents.md §4.2，修复线 F16 新增）。缺省没有。
    fn withheld(&self, _name: &str) -> Option<Arc<dyn Tool>> {
        None
    }

    /// 叠在这个注册表上的工具里，名字为 `name` 的要不要藏起来（整个工具的 deny 规则把它从清单里去掉，
    /// docs/specs/rust-cli/tools-files.md §1.1.1，工作线 F69 新增）。外层注册表（Agent 等工具）按它过滤自己的工具。
    /// 缺省 false。
    fn hides(&self, _name: &str) -> bool {
        false
    }

    /// 会话版的 [`Self::hides`]：会话级工具清单（NIBI `toolAllowlist/toolDenylist`）也要算进去。
    /// 外层注册表（Agent 等）在按会话列工具、找工具时用它；缺省与 [`Self::hides`] 相同。
    fn hides_for(&self, _session: &SessionId, name: &str) -> bool {
        self.hides(name)
    }

    /// [`Self::tools`] 的顺序就是发给模型的顺序（子代理按点名的工具清单排，agents.md §4.2，修复线 F16 新增）。
    /// 缺省 false：主循环发请求前按名字排序（tools-more.md §3.3）。
    fn keeps_order(&self) -> bool {
        false
    }

    /// 同一时点的工具与 MCP 状态（docs/specs/rust-cli/query.md §1.3，修复线 F36）：主循环在运行开始与每个工具批
    /// 之后各取一次，当步 attachment 与之后的请求都用它。`session` 是
    /// 这次运行的会话（WaitForMcpServers 的 declared 按会话，ext.md §3.8）。缺省是 [`Self::tools`]、没有 MCP 状态。
    fn snapshot(&self, _session: &SessionId) -> ToolSnapshot {
        ToolSnapshot {
            tools: self.tools(),
            mcp: None,
        }
    }

    /// MCP 连接（ToolSearch、WaitForMcpServers 与直接调用连接中服务器的工具时等待，ext.md §3.8，修复线 F36）。
    /// 缺省没有。
    fn mcp(&self) -> Option<Arc<dyn McpConnections>> {
        None
    }

    /// 会话的 MCP 连接（NIBI `createSession.mcpServers`）：会话带了自己的服务器时是会话那一套，
    /// 否则与 [`Self::mcp`] 相同。缺省与 [`Self::mcp`] 相同。
    fn mcp_for(&self, _session: &SessionId) -> Option<Arc<dyn McpConnections>> {
        self.mcp()
    }

    /// 会话级 MCP 的连接（NIBI `createSession.mcpServers`）：与 [`Self::mcp_for`] 不同，这里只给
    /// **会话自己**那一套；None 表示这个会话没有会话级 MCP（TUI / `-p` / 没带服务器）。主循环在首个
    /// 模型请求前等它离开 Pending（Node 的 `startMcpStartup` 同样）。缺省没有。
    fn session_mcp(&self, _session: &SessionId) -> Option<Arc<dyn McpConnections>> {
        None
    }

    /// 子代理会话继承父会话的会话级 MCP（NIBI `createSession.mcpServers`）：Node 的子代理 app 直接
    /// 继承父的 `config.mcp`。缺省什么都不做。
    fn inherit_session_mcp(&self, _parent: &SessionId, _child: &SessionId) {}
}

/// [`ToolRegistry::snapshot`] 的结果。
#[derive(Clone, Default)]
pub struct ToolSnapshot {
    pub tools: Vec<Arc<dyn Tool>>,
    /// 注册表接了 MCP 时，与 `tools` 同一时点的连接状态；没有时 None。
    pub mcp: Option<McpView>,
}

/// 执行管线的完整结果：工具结果加上 hook 产生的消息（docs/specs/rust-cli/hooks.md §6）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolExecution {
    pub output: ToolOutput,
    /// 排在 tool_result 之前提交的消息（PreToolUse 的附加上下文）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<Message>,
    /// 排在 tool_result 之后提交的消息（PostToolUse 的附加上下文、阻塞错误、停止说明）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<Message>,
    /// hook 要求这批工具结束后停止本轮（`continue: false`）。
    #[serde(default)]
    pub prevent_continuation: bool,
    /// PermissionRequest hook 的拒绝要求中止整个回合（`interrupt: true`，docs/specs/rust-cli/hooks.md §6.2）：
    /// 执行器中止回合，同用户的停止（这次调用也按被中止交付）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupt: bool,
}

impl ToolExecution {
    pub fn output(output: ToolOutput) -> Self {
        Self {
            output,
            before: Vec::new(),
            after: Vec::new(),
            prevent_continuation: false,
            interrupt: false,
        }
    }
}

/// 工具执行管线（validate → PreToolUse → 权限 → call → PostToolUse），主循环逐个调用。
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    async fn execute(
        &self,
        tool: Arc<dyn Tool>,
        input: Value,
        context: ToolUseContext,
        progress: mpsc::Sender<ToolProgress>,
    ) -> ToolOutput;

    /// 与 [`execute`](Self::execute) 相同，另外带上 hook 的消息与停止请求。默认实现没有 hook 消息。
    async fn execute_full(
        &self,
        tool: Arc<dyn Tool>,
        input: Value,
        context: ToolUseContext,
        progress: mpsc::Sender<ToolProgress>,
    ) -> ToolExecution {
        ToolExecution::output(self.execute(tool, input, context, progress).await)
    }

    /// 只跑校验、PreToolUse hooks 与权限判决链，**不执行工具本身**（Node `executor.authorizeAppTool`）：
    /// MCP Apps 的页面调用复用宿主的审批链，批准之后由调用方直接发 `tools/call`。返回批准后的输入
    /// （hook 或判决链可能改过）；拒绝时给出拒绝结果。
    ///
    /// 缺省实现一律拒绝：没有审批能力的执行器不能为回合外调用开门。
    async fn authorize(
        &self,
        _tool: Arc<dyn Tool>,
        _input: Value,
        _context: ToolUseContext,
    ) -> Result<Value, ToolOutput> {
        Err(ToolOutput {
            content: vec![crate::message::ToolResultContent::Text {
                text: "Tool authorization is not available".to_owned(),
            }],
            is_error: true,
            display: Value::Null,
        })
    }
}

/// 通用权限判决链（deny 规则 → 工具自身检查 → 模式 → allow 规则 → 询问）。
#[async_trait]
pub trait PermissionGate: Send + Sync {
    async fn decide(
        &self,
        tool: &dyn Tool,
        input: &Value,
        context: &ToolUseContext,
    ) -> PermissionDecision;

    /// 用户在询问里选了“总是允许”：把规则加进本会话（持久化到配置由实现决定，
    /// docs/specs/rust-cli/shell-permissions.md §5）。F1 起没有调用方：落库后改走
    /// [`PermissionGate::local_rules_committed`]。
    async fn remember(&self, _session: &SessionId, _rules: &[crate::permission::PermissionRule]) {}

    /// PermissionRequest hook 的 `updatedPermissions`（docs/specs/rust-cli/permission-updates.md §2.4）：把规则、
    /// 目录更新套进本回合的权限结果。规则去处的判据与询问相同（`Session` 只在内存，`Local` 落本机项目规则集）；
    /// `SetMode` 不在这里（模式的 owner 是会话 actor，执行管线经 [`Interactions::set_mode_for_hook`] 交）。
    ///
    /// 失败时调用方只记日志、这次调用照 hook 的结论走（规则没落下只影响以后的询问）。缺省什么都不做（测试替身）。
    async fn apply_permission_updates(
        &self,
        _session: &SessionId,
        _workspace: &crate::env::WorkspaceRef,
        _updates: &[crate::permission_updates::PermissionUpdate],
    ) -> Result<(), String> {
        Ok(())
    }

    /// “总是允许”的规则已与交互的解决同一批写进 `workspace` 的本机项目规则集（docs/specs/rust-cli/shell-permissions.md
    /// §5）：判决链按 `/permissions` 的同一条路径读回库值、换上 LocalSettings 层，同一进程里的子代理与之后的会话都
    /// 看到它（共享的权限上下文）。缺省什么都不做。
    async fn local_rules_committed(&self, _workspace: &crate::env::WorkspaceRef) {}

    /// “总是允许”的规则已写进**会话自己**的规则集（`permission.scope = "session"`，Node
    /// `persistProjectPermissionUpdates` 的会话分支）：判决链重新读会话行，换掉这个会话的规则层。
    /// 缺省什么都不做（不是群协作会话的实现不需要）。
    async fn session_rules_committed(
        &self,
        _session: &crate::ids::SessionId,
        _workspace: &crate::env::WorkspaceRef,
    ) {
    }

    /// hook 放行或要求询问时仍然生效的检查：
    /// deny / ask 规则、工具自身检查的拒绝、规则与安全路径的询问。没有命中时为 None
    /// （docs/specs/rust-cli/hooks.md §6）。
    async fn check_rules(
        &self,
        _tool: &dyn Tool,
        _input: &Value,
        _context: &ToolUseContext,
    ) -> Option<PermissionDecision> {
        None
    }

    /// 这次调用的询问只批准这一次（Node guarded 的 `approvalMode: "user-once"`，修复线 F20，
    /// docs/specs/rust-cli/shell-permissions.md §4.6.1）：执行管线不跑 PermissionRequest hooks，询问没有
    /// “总是允许”。缺省 false。
    async fn ask_once(&self, _tool: &dyn Tool, _input: &Value, _context: &ToolUseContext) -> bool {
        false
    }
}

/// 需要用户回答的交互。会话 actor 实现：先持久化待回答事实，再通知前端，回答后唤醒等待方。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InteractionRequest {
    Permission {
        tool_use: ToolUseId,
        tool: String,
        input: Value,
        message: String,
        /// 判决链建议的规则：用户选"不再询问"时随 `PermissionAnswer::Allow { remember }` 带回。
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        suggestions: Vec<crate::permission::PermissionRule>,
        /// 发起询问的子代理的名字（agent 类型）；主线程的询问为 None。界面在标题后标出它（docs/specs/rust-cli/
        /// agents.md §4.1.1）。最里层的子代理写入，外层转发时不改。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_by: Option<String>,
        /// 调用在哪台远端机器上执行（R3，remote-exec.md §20.8）；本机为 None。界面的标记在 R4。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
    },
    Question {
        tool_use: ToolUseId,
        questions: Value,
    },
    PlanApproval {
        tool_use: ToolUseId,
        plan: String,
    },
}

impl InteractionRequest {
    /// 发起询问的工具调用（三种询问都带它；同一个调用同时只有一个询问）。
    pub fn tool_use(&self) -> &ToolUseId {
        match self {
            Self::Permission { tool_use, .. }
            | Self::Question { tool_use, .. }
            | Self::PlanApproval { tool_use, .. } => tool_use,
        }
    }
}

pub use crate::interaction::{
    DetachedAsk, DetachedEvent, InteractionAnswer, PermissionAnswer, PlanApprovalAnswer,
    QuestionAnnotation, QuestionAnswer,
};

#[async_trait]
pub trait Interactions: Send + Sync {
    async fn ask(
        &self,
        session: &SessionId,
        request: InteractionRequest,
    ) -> Result<InteractionAnswer, OrchestrationError>;

    /// 撤回 `tool_use` 还没有回答的询问（工具被取消，docs/specs/rust-cli/session-lifecycle.md §2）：交互的 owner
    /// 清掉它并通知前端关闭对话框，之后到达的回答被拒绝。取消是一条消息，不靠丢弃 `ask` 的 future（README §6
    /// 规则 5）。没有这个询问时什么都不做；不持有交互的实现缺省什么都不做。
    async fn cancel_ask(&self, _session: &SessionId, _tool_use: &ToolUseId) {}

    /// 工具请求修改会话的权限模式。模式的 owner 是会话 actor：先提交事实再通知前端，返回后新模式已生效
    /// （docs/specs/rust-cli/tools-more.md §2.3）。`Plan` 是旧写法，只打开 plan。不持有会话模式的实现（子代理、
    /// 测试替身）返回 `Unsupported`。
    async fn set_mode(
        &self,
        _session: &SessionId,
        _mode: PermissionMode,
    ) -> Result<(), OrchestrationError> {
        Err(OrchestrationError::Unsupported {
            what: "changing the permission mode".to_owned(),
        })
    }

    /// PermissionRequest hook 的 `SetMode`（docs/specs/rust-cli/hooks.md §6.2、permission-updates.md §2.4）：
    /// `persist` 为真时（`destination` 落在本机）另记项目的持久模式，否则只改这个会话。缺省转给
    /// [`Interactions::set_mode`]（不区分持久化），不持有会话的实现照旧 `Unsupported`。
    async fn set_mode_for_hook(
        &self,
        session: &SessionId,
        mode: PermissionMode,
        _persist: bool,
    ) -> Result<(), OrchestrationError> {
        self.set_mode(session, mode).await
    }

    /// 工具请求打开或关掉 plan 开关（EnterPlanMode、ExitPlanMode，修复线 F20），权限模式不变。owner 与时序同
    /// [`Interactions::set_mode`]。缺省 `Unsupported`。
    async fn set_plan(
        &self,
        _session: &SessionId,
        _enabled: bool,
    ) -> Result<(), OrchestrationError> {
        Err(OrchestrationError::Unsupported {
            what: "changing plan mode".to_owned(),
        })
    }

    /// 接收交互与排队输入的顶层会话（tools-more.md §10.2）：前台子代理转给父会话，其余是自己。
    async fn owner_session(&self, session: &SessionId) -> SessionId {
        session.clone()
    }

    /// 会话已提交的消息（这次回复之前的历史）：fork 子代理继承它（修复线 L-A，docs/specs/rust-cli/agents.md §8.1.2）。
    /// 对话的 owner 是会话 actor；不持有会话对话的实现（子代理、测试替身）缺省 None。
    async fn conversation(&self, _session: &SessionId) -> Option<Vec<crate::message::Message>> {
        None
    }

    /// 改会话的工作目录（EnterWorktree / ExitWorktree）；owner 是会话 actor，它同时设执行环境的
    /// shell cwd（tools-more.md §11.4）。不持有会话的实现返回 `Unsupported`。
    async fn set_workspace(
        &self,
        _session: &SessionId,
        _root: EnvPath,
    ) -> Result<(), OrchestrationError> {
        Err(OrchestrationError::Unsupported {
            what: "changing the working directory".to_owned(),
        })
    }

    /// 会话现在的主模型选择（工具与 hook 在请求时取，旁路请求再经 `model::small_fast_model`，
    /// docs/specs/rust-cli/model.md §6.1）。选择的 owner 是会话 actor；子代理转给父会话；不持有会话的
    /// 实现（测试替身）返回 None，调用方用自己的回退值。
    async fn current_selection(
        &self,
        _session: &SessionId,
    ) -> Option<crate::model::ModelSelection> {
        None
    }

    /// 本轮输入携带的固定事实（`sendText` 的 `automationId` / `botDeliveryTarget`）：owner 是会话
    /// actor 的当前回合，只在开这一轮的命令上有效，不写进会话级配置。子代理转给父会话；没有会话
    /// 的实现（测试替身）返回 None。
    async fn turn_facts(&self, _session: &SessionId) -> Option<crate::automation::TurnFacts> {
        None
    }

    /// 一次旁路辅助模型补全（Node `model.generateText`；当前无内置工具调用）。
    /// 模型选择、辅助档与请求计时都在会话 actor。`Ok(None)` 表示没有辅助模型（测试替身、没有会话的
    /// sink），调用方用本地结果；`Err` 是这次请求失败（调用方按 Node 记 `fallback` 并附错误）。
    /// 这一笔不写会话用量（Node 的 `generateText` 同样不记）。
    async fn auxiliary_text(
        &self,
        _session: &SessionId,
        _request: crate::auxiliary::AuxiliaryTextRequest,
    ) -> Result<Option<String>, OrchestrationError> {
        Ok(None)
    }

    /// Monitor 工具起好的 monitor 交给会话 actor（工作线 F83 新增，docs/specs/rust-cli/tools-more.md §19.6）：actor 是
    /// 切行、批、限流与通知的唯一 owner，按游标读它的输出。不持有会话的实现（子代理、测试替身）返回 `Unsupported`，
    /// 调用方停掉已经起的命令。
    async fn arm_monitor(
        &self,
        _session: &SessionId,
        _monitor: crate::monitor::MonitorArmed,
    ) -> Result<(), OrchestrationError> {
        Err(OrchestrationError::Unsupported {
            what: "monitors".to_owned(),
        })
    }

    /// 不随当前回合结束的询问入口（docs/specs/rust-cli/agents.md §4.1.1）：后台工作（交互界面里的后台子代理）
    /// 在父回合结束之后仍经它询问会话的用户。会话 actor 的回合通道给出会话级的入口，它的询问不随回合结束取消、
    /// 只随会话关闭取消；子代理的 sink 转给父会话。入口的 `session` 参数不用（询问总是交给给出入口的会话）。
    /// 不能询问的实现缺省 None，调用方按“没有人能回答”处理。
    fn lasting(&self, _session: &SessionId) -> Option<Arc<dyn Interactions>> {
        None
    }

    /// 本回合挂起的、发起方是子代理工具调用的询问（`asked_by` 是子代理名的）：立即发送抢占把前台
    /// 子代理转后台时，actor 借它把这些审批从回合级改挂会话级（agents.md §4.1.1——审批请求属于
    /// child，不随父轮关闭）。缺省空：没有挂起询问面的实现没有可改挂的。
    async fn turn_asks_by_agent(&self, _session: &SessionId, _asked_by: &str) -> Vec<ToolUseId> {
        Vec::new()
    }

    /// 把一条回合级询问改挂会话级（抢占的同一后续）：等待方不动，回合收尾不再取消它。
    async fn reclassify_ask(&self, _session: &SessionId, _tool_use: &ToolUseId) {}
}

#[cfg(test)]
#[path = "orchestration_tests.rs"]
mod tests;
