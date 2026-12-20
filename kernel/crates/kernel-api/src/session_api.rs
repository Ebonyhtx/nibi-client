//! 前端使用的内核会话 API（docs/specs/rust-cli/README.md §3、§7）。
//!
//! TUI 与 headless 只经这里驱动内核；第二阶段的 NIBI Protocol 前端也一样。事件覆盖 spec §7
//! 列出的 V4 适配层输入，每个事件带会话内单调递增的 seq，并能从持久事实重建（§6 规则 13）。

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::env::{EnvPath, WorkspaceRef};
use crate::ids::{
    AgentId, CommandId, InteractionId, MessageId, SessionId, ShellTaskId, ToolUseId, TurnId,
};
use crate::message::{CompactTrigger, Message, Usage};
use crate::model::{BlockDelta, ModelSelection};
use crate::orchestration::InteractionRequest;
use crate::permission::{PermissionMode, ToolPolicy};
use crate::store::{
    ArtifactRef, MessageTime, SessionFilter, SessionLaunchTurn, SessionMeta, SessionSummary,
};
use crate::tool::{ToolOutput, ToolProgress};

/// 轮的执行种类（Node `TurnExecutionKind`，contracts session.events.ts）：`agent` 是普通模型
/// 回合；`controlOnly` 不开模型回合——NIBI 中枢启动 / run 卡「配置」的控制轮
/// （docs/dynamic-workflow/launch.md「The settings turn」）。事件上缺席（`None`）按 `agent` 读，
/// 与 Node 的 `payload.executionKind ?? "agent"` 同一读法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnExecutionKind {
    Agent,
    ControlOnly,
}

/// 合成输入开的轮的来源（Node `TurnStarted.inputSource`，contracts session.events.ts 的
/// `SyntheticUserMessageSource` 子集）：投影据它在轮头行派生 `origin`（Node `turnHeaderOrigin`
/// 的同一张表——`background_task` → `backgroundResult`；`subagent_message` 缺省 `userInput`，
/// 它的 carrier 是 model-only）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnInputSource {
    /// 后台任务通知（`<task-notification>` 信封开的 model-only 轮；shell / 子代理 / 工作流 run
    /// 的完成与提问通知都走它）。
    BackgroundTask,
    /// 子代理的 coordinator 回复（`<subagent-message>` carrier 开的 model-only 轮，
    /// docs/subagent-respond-to-coordinator.md）。
    SubagentMessage,
}

/// 运行中提交的输入怎样投递（工具边界吸收排队消息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// 当前回合结束后作为新回合发送。
    Queue,
    /// 在下一个工具边界注入当前回合。
    Steer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindScope {
    Conversation,
    Code,
    Both,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Submit {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<ArtifactRef>,
        delivery: Delivery,
    },
    /// 下一条 `command` 输入的规范意图（Node `canonical intent` / `conversationInputIntent`）：
    /// 机器人来源、引用与插件来源。协议层在 `Submit` / `SubmitContent` 之前发；会话 actor 记住它，
    /// 在该输入的消息落库时把同一份 JSON 写进消息的 `metadata.conversationInputIntent`
    /// （Node 同一个键），冷投影与话题工具都从这里读。没有意图的输入不发这条。
    RecordInputIntent {
        command: CommandId,
        intent: Value,
    },
    /// 这一轮输入的固定事实（Host `sendText` 的 `automationId` / `botDeliveryTarget`）：协议层在
    /// `Submit` 之前发；会话 actor 只在开这一轮时取走，不写会话级配置。没有事实的输入不发这条。
    SetTurnFacts {
        command: CommandId,
        facts: crate::automation::TurnFacts,
    },
    /// 这一轮的工具禁用名单（NIBI #21，`sendText.toolDisallowlist`，turn 级）：协议层在 `Submit`
    /// 之前发；会话 actor 只在开这一轮时取走（并入的插话把它自己的名单并进正在跑的同一轮），
    /// 不写会话级配置。名单按工具名精确匹配（含 `mcp__` 前缀名），主循环的快照过滤与派发复查
    /// 都读它。没有名单的输入不发这条。
    SetTurnToolDisallowlist {
        command: CommandId,
        tools: Vec<String>,
    },
    /// 受管 worktree 的创建结果（NIBI `createSession.worktreeCreation`）：协议层在建会话之后、首条
    /// 输入之前发；会话 actor 只在首轮持久化时取走，写成 timeline part 并发 [`KernelEvent::WorktreeCreated`]。
    /// 重复发送保持第一次的事实。
    SetWorktreeCreation {
        creation: WorktreeCreation,
    },
    /// 分享导入的共享上下文（`sharedContext`）：协议层在首条 `context_refs` 带
    /// `shared_context_import` 的提交之前发；会话 actor 追加一条只给模型看的 Meta user 消息
    /// （源 `shared_context`，`origin_meta` 带 provenance）并落库，随后才提交用户输入。
    AttachSharedContext {
        text: String,
        provenance: Value,
    },
    Interrupt,
    /// 进程要退出（修复线 F38，docs/specs/rust-cli/session-lifecycle.md §3.5）：以 [`crate::abort::AbortReason::Shutdown`]
    /// 中止在跑的回合（之后这个回合不再记录），此后不再开回合。没有回合在跑时也 `Accepted`。
    Shutdown,
    /// esc 撤回刚发的输入（修复线 F38，session-lifecycle.md §5.5）：空闲、队列为空、
    /// 最后一条可选的人类输入之后没有回答时，对话回退到它之前（与 `Rewind{conversation}` 同一个 `session.revert`）。
    /// `Accepted.result` 是 `{message, removed}`：`message` 是这条输入（[`crate::message::Message`]，前端放回输入框）。
    /// 条件不满足时 `Rejected`。
    RestoreCancelled,
    ResolveInteraction {
        interaction: InteractionId,
        answer: Value,
    },
    SetModel {
        selection: ModelSelection,
    },
    /// 改权限模式（plan 开关不变）；`Plan` 是旧写法，只打开 plan（修复线 F20，shell-permissions.md §4.6）。
    SetMode {
        mode: PermissionMode,
    },
    /// 打开或关掉 plan 开关，权限模式不变（修复线 F20，TUI 的 `/plan`；Node `setExecutionState({planEnabled})`）。
    SetPlan {
        enabled: bool,
    },
    Compact {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    Rewind {
        target: MessageId,
        scope: RewindScope,
    },
    /// 只回退文件、不动对话，且只回退给定消息集合里的 checkpoint（NIBI `applyFileRewind` 的
    /// turn 语义：一轮里的 user / assistant 消息 id）。`turn` 有值时成功后发
    /// [`KernelEvent::FilesRestored`]，投影据此把这一轮的 `fileChanges.state` 标成 `reverted`。
    RestoreFiles {
        messages: Vec<MessageId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnId>,
    },
    /// 从 `at` 处分叉出新会话；Ack 的 `result` 是新会话 ID。
    /// `child` 是 Host 预分配的 child ID（`forkAssistant.targetCwd`）；`cwd` 是 child 的执行目录
    /// （受管 worktree）。两者缺席时沿用原行为：内核生成 ID、child 用父会话 workspace。
    Fork {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<MessageId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        child: Option<SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<EnvPath>,
    },
    /// 用户改名（`/rename`，Node `setCustomSessionTitle`）：标题来源记为 `custom`，之后不再自动生成
    /// （docs/specs/rust-cli/titles.md §4）。
    Rename {
        title: String,
    },
    /// 不带参数的 `/rename`（docs/specs/rust-cli/titles.md §8）：会话 actor
    /// 用模型从对话起名，再按 `Rename` 写入。回执等名字：`Accepted.result` 是 `{name, message}`，
    /// 起不出名字时 `Rejected.reason` 是给用户看的文本。
    GenerateName,
    /// 带内容块的输入（文字加粘贴的图片，docs/specs/rust-cli/tui-input.md §3）：回合与 [`Command::Submit`]
    /// 相同，输入消息的内容就是这些块；UPS、标题与斜杠展开只看文字块。
    SubmitContent {
        content: Vec<crate::message::ContentBlock>,
        delivery: Delivery,
    },
    /// 改一条排队输入的正文（NIBI `editQueueItem`）：同 id 原地更新，位置与种类不变。
    /// `editor_id` 有值时必须是该项编辑锁的持有者（成功后锁自动释放）；缺省是旧客户端路径，
    /// 只允许编辑未加锁的项。
    EditQueued {
        item: CommandId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        editor_id: Option<String>,
    },
    /// 给一条排队输入加编辑锁（NIBI `lockQueueItemEdit`）：只允许 queued + 未加锁的项。
    LockQueueItemEdit {
        item: CommandId,
        editor_id: String,
        client_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_origin: Option<String>,
    },
    /// 释放一条排队输入的编辑锁（NIBI `releaseQueueItemEdit`）：任意端、任意状态；锁不存在时
    /// 幂等成功。
    ReleaseQueueItemEdit { item: CommandId },
    /// 删一条排队输入（NIBI `deleteQueueItem`）：不在队列里时 `Rejected`（调用方按 noop 处理）。
    DeleteQueued { item: CommandId },
    /// 移动一条排队输入（NIBI `reorderQueueItem`）：`before` 为 None 时移到队尾。
    ReorderQueued {
        item: CommandId,
        before: Option<CommandId>,
    },
    /// 自动排空（NIBI `setAutoDrain`）：关掉时回合结束后不自动开队首（通知与定时任务照常）；
    /// 打开且空闲时立刻按队列开回合。
    SetAutoDrain { enabled: bool },
    /// 立刻发送一条排队输入（NIBI `sendQueuedNow`）：忙时先中止当前回合再开它，空闲时直接开。
    SendQueuedNow { item: CommandId },
    /// 从当前对话派生一个侧聊会话（NIBI `createSelectionSideSession`）：复制到最近一条消息为止，
    /// 选择可覆盖（`selection` 为空时继承当前），文件不动。只在空闲时接受。
    /// `Accepted.result` 是 `{session, copied}`。
    CreateSelectionSideSession {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<ModelSelection>,
    },
    /// 暂停或恢复 `/goal` 的续跑（NIBI `pauseGoal` / `resumeGoal`）：暂停时条件仍保存，但回合结束
    /// 不再按它续跑；恢复只是重新武装（下一个回合结束照常判定）。暂停会中止正在跑的回合。
    /// `Accepted.result` 是 `{active, paused}`：没有目标时两者都是 false（幂等成功）。
    SetGoalPaused { paused: bool },
    /// bash 模式的输入（`!命令`，tui-input.md §2）：会话经 [`crate::user_input::UserInputs::bash`] 执行，
    /// 记下 `<bash-input>` 与输出两条 user 消息，再调模型。
    Bash {
        command: String,
        delivery: Delivery,
    },
    /// `/fork`（docs/specs/rust-cli/session-lifecycle.md §6.5，工作线 F75）：从一条可选的用户输入分出新会话，
    /// 新会话带到这一轮为止（这一轮最后一条 assistant），文件不动。只在空闲时接受；`Accepted.result` 是
    /// `{session, response, copied, message}`（`message` 是复制到的那条消息，F78）。`input` 不是可选的输入时 `Rejected`。
    ForkFromInput {
        input: MessageId,
    },
    /// 批准或拒绝一条扣住的同伴消息（docs/specs/rust-cli/cross-session.md §2.4，F28）：`message` 是
    /// [`crate::peers::HeldPeerMessage::msg_id`]。已经解决（过期、改模式放行）时 `Rejected`。
    ResolvePeerMessage {
        message: String,
        approve: bool,
    },
    /// 停止会话里的一个后台任务（`/tasks`，docs/specs/rust-cli/tui-display.md §3.1）：与 TaskStop 工具同一条
    /// 停止路径。`task` 是 [`crate::manage::BackgroundEntry::id`]；回执 `Accepted.result` 是 `{message}`，
    /// 找不到或不在跑时 `Rejected.reason` 是给用户看的文本。
    StopTask {
        task: String,
    },
    /// `/cd`（docs/specs/rust-cli/tui-manage.md §7）：把会话的工作目录换成 `root`（会话 actor 先设执行环境的
    /// shell cwd），`note` 是给模型的说明，作为 meta 用户消息一起提交。运行中时 `Rejected`。
    SetWorkspace {
        root: crate::env::EnvPath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// `/cd` 由会话 actor 判定（docs/specs/rust-cli/tui-manage.md §7.1，F1）：运行中 `Rejected`（固定的文字）；
    /// 否则 `Accepted.result` 是 [`crate::manage::DirectoryOutcome`]。移动时 actor 设 shell cwd、改工作区、
    /// 发 [`KernelEvent::WorkspaceChanged`]，给模型的说明（固定的说明文字加新目录的规则文件）由 actor 组成并提交。
    ChangeDirectory {
        root: crate::env::EnvPath,
    },
    /// 同 [`Command::ChangeDirectory`]，移动成功时 `record` 与说明文字同一批、排在它之前提交（修复线 L-A，
    /// docs/specs/rust-cli/tui-manage.md §11.2：对照实现的 `/cd` 先记命令输入与输出，说明文字是之后的 meta 消息）。
    ChangeDirectoryRecorded {
        root: crate::env::EnvPath,
        record: crate::user_command::LocalCommandRecord,
    },
    /// 本地命令写进对话的记录（修复线 L-A，docs/specs/rust-cli/tui-manage.md §11）：空闲时马上提交一批；回合或压缩在跑时
    /// 留到它收尾、开下一个回合之前提交。总是 `Accepted`（提交失败只记日志）。
    RecordLocalCommand {
        record: crate::user_command::LocalCommandRecord,
    },
    /// 把这个会话在跑的前台 Bash 转到后台（修复线 L-A，docs/specs/rust-cli/tui-input.md §11）：用户的转后台键
    /// （`User`），或低延迟投递的输入（`DeliverMessage`）。会话 actor 交给本机的执行环境；总是 `Accepted`，`result`
    /// 是转了的个数。
    BackgroundForeground {
        reason: crate::env_command::BackgroundReason,
    },
    /// 把续写时补在内存里、还没落库的 assistant（`No response requested.`，docs/specs/rust-cli/session-lifecycle.md
    /// §6.3.1，工作线 F79；有补给未结调用的中断结果时一起，§6.3，工作线 F81）现在单独提交一批。交互界面在会话里切到这个会话（`/resume`、`/fork`）之后发：切过去就算换了
    /// 对话。没有要写的（没有补、已经写过、被回退掉）时什么都不做，回执是 `Accepted`；提交失败时 `Rejected`，它留到下一批
    /// 带消息的提交。
    StoreResumeSentinel,
    /// 工作流控制轮（NIBI 中枢与 run 卡「配置」的 controlOnly 记录，docs/dynamic-workflow/launch.md
    /// 「The settings turn」）：落一条可见的合成 user 消息（文本进模型上下文，`metadata.workflowLaunch`
    /// 与 `source: "workflow_launch"` 供 GUI 与冷恢复认它），不开模型回合。忙时排队，回合收尾先落。
    /// 总是 `Accepted`（提交失败 `Rejected`）。
    WorkflowLaunch {
        /// 模型可见的规范句（Node `buildSettingsMessageText` 的逐字移植）。
        text: String,
        /// `metadata.workflowLaunch`（runId/toolCallId/name?/amend，有界后的 JSON）。
        launch: Value,
    },
}

/// 带 ID 的命令；同一个 ID 重复提交时返回 [`Ack::Duplicate`]，不重复执行。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub id: CommandId,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Ack {
    Accepted {
        #[serde(default, skip_serializing_if = "Value::is_null")]
        result: Value,
    },
    Duplicate,
    Rejected {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TurnOutcome {
    Success,
    Interrupted,
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    /// 文件所在的远端机器（远端执行 F98，docs/specs/rust-cli/remote-exec.md §25.4.5：`/rewind` 写成 `dev-a:README.md`）；
    /// 本机为 None，不写出。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// 排队输入的编辑锁（NIBI `queueItem.editLock`）：持有者在自己的 composer 里编辑，
/// 其他端只读显示。锁只在内存里，随队列一起消失。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueEditLock {
    pub editor_id: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_origin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedInput {
    pub command: CommandId,
    pub text: String,
    pub delivery: Delivery,
    /// 编辑锁；有锁时删除/重排/立即发送都被拒绝，自动排空也不开加锁的队首。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_lock: Option<QueueEditLock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentPhase {
    Spawned,
    Done,
}

/// 只供显示的系统提示的级别（informational system 消息的 `level`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
}

/// 内核事件。新增变体时同步更新前端与 spec §7。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KernelEvent {
    SessionCreated {
        meta: SessionMeta,
    },
    TitleChanged {
        title: String,
    },
    ModelChanged {
        selection: ModelSelection,
    },
    /// 权限模式变了（修复线 F20 起只带权限模式，不会是 `Plan`；plan 开关见 [`KernelEvent::PlanChanged`]）。
    ModeChanged {
        mode: PermissionMode,
    },
    /// plan 开关变了（修复线 F20）。
    PlanChanged {
        enabled: bool,
    },
    /// 受管 worktree 已创建（NIBI `createSession.worktreeCreation`）：首轮输入落库后、模型开跑前发出；
    /// 投影在轮顶落 `worktreeCreated` 标记（与 Node 的 lightBoundary 同义）。
    WorktreeCreated {
        creation: WorktreeCreation,
    },
    #[serde(rename_all = "camelCase")]
    TurnStarted {
        turn: TurnId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<CommandId>,
        /// 控制轮标记（NIBI 中枢启动/设置轮）：投影据它在轮头行写 `executionKind: "controlOnly"`，
        /// 不把会话 control 推进 running（Node 的 onTurnStarted 只在 agent 分支动 control）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        execution_kind: Option<TurnExecutionKind>,
        /// 控制轮的 `metadata.workflowLaunch`（与消息记录上同一份）：轮头行与 userInput 行
        /// 的 `workflowLaunch` 字段、`origin: "workflowLaunch"` 都由它驱动。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow_launch: Option<Value>,
        /// 合成输入的来源（后台通知等）：轮头行的 `origin` 由它派生（Node
        /// `turnHeaderOrigin(inputSource)`）；缺席是普通用户输入轮。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_source: Option<TurnInputSource>,
        /// 后台通知的结构化 originMeta（Node `BackgroundResultOriginMeta`）：轮头行的
        /// `originMeta` 字段（GUI 运行卡的关联键）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_meta: Option<Value>,
    },
    TurnFinished {
        turn: TurnId,
        outcome: TurnOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
    },
    /// 正文、thinking、工具输入的流式增量；`response` 是本回合内第几次模型响应。
    StreamDelta {
        turn: TurnId,
        response: u32,
        index: usize,
        delta: BlockDelta,
    },
    /// 一条消息已完整并已落库。
    MessageDone {
        message: Message,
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
    ToolDone {
        tool_use: ToolUseId,
        output: ToolOutput,
    },
    FileChanges {
        turn: TurnId,
        files: Vec<FileChange>,
        rewindable: bool,
    },
    /// 只回退文件的回退成功了（NIBI `applyFileRewind`）：投影把这一轮的 `fileChanges.state`
    /// 标成 `reverted`（Node `RewindTriggered{scope: workspace, reason: file_summary_rewind}`）。
    FilesRestored {
        turn: TurnId,
    },
    InteractionAsked {
        interaction: InteractionId,
        request: InteractionRequest,
    },
    InteractionResolved {
        interaction: InteractionId,
    },
    ContextUsage {
        used_tokens: u64,
        max_tokens: u64,
        /// 模型的原始窗口（未减摘要预留；App 的「总量」显示它）。旧事件没有时按 `max_tokens` 显示。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_tokens: Option<u64>,
        /// 上下文分项（ContextUsage 面板）；旧事件没有时保留上一次的分项。
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        breakdown: Vec<crate::context_usage::ContextBreakdownItem>,
    },
    /// 上下文快满的提示（docs/specs/rust-cli/compact.md §2.1）：提交带用量的 assistant 与压缩结果之后重算。
    ContextNotice {
        notice: crate::compaction::ContextNotice,
    },
    /// 完成的主回合请求的输出速度（footer 的 TPS，tui-display.md §2.6，F105）：计量提交之后发，不落库。
    OutputSpeed {
        speed: crate::metering::OutputSpeed,
    },
    TasksChanged {
        tasks: Value,
    },
    QueueChanged {
        items: Vec<QueuedInput>,
    },
    BackgroundWork {
        work: String,
        status: String,
    },
    Subagent {
        agent: AgentId,
        phase: SubagentPhase,
        child: SessionId,
        parent_tool_use: ToolUseId,
        /// 定义里的类型名（Node `SubagentSpawned.payload.agentType`）。
        agent_type: String,
        /// 后台运行的吗（Node `payload.background`）。
        background: bool,
        /// `running` / `completed` / `failed` / `killed`（Node `payload.status`）。
        status: String,
        /// 失败原因；只有失败时在场。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    CompactStarted {
        trigger: CompactTrigger,
    },
    CompactDone {
        boundary: MessageId,
    },
    /// 历史被改写（rewind、编辑重发）；前端丢弃旧视图后重新取快照。
    ///
    /// `truncate_from_entity` 是截断点（rewind 目标消息 id，含）——v4 投影按它做部分
    /// 截断（`row.removed{fromRowId}`），保留的历史继续留在投影里。None/找不到该行时
    /// 退回整表清空兜底。旧日志里的历史事件没有这个字段，serde default 兜底。
    HistoryRewritten {
        generation: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncate_from_entity: Option<String>,
    },
    /// 定时任务触发的界面行（tools-more.md §18.3，L22）：不进模型上下文、不落库，
    /// 紧接着是这次触发开的回合。`at` 是本地时间（`Oct 18 3:04pm`）；`fold` 有值时前端收起上一个 loop tick。
    ScheduledFire {
        at: String,
        kind: crate::cron::CronFireKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fold: Option<crate::cron::LoopFold>,
    },
    /// 只供显示的系统提示，不发给模型、不落库（L18：插话被 UserPromptSubmit 阻塞，
    /// docs/specs/rust-cli/query.md §4.2）。
    SystemNotice {
        level: NoticeLevel,
        text: String,
    },
    /// 会话的工作目录换了（EnterWorktree / ExitWorktree / `/cd`，F1）：前端的工作区只从这里与快照的
    /// `meta.workspace` 取（tools-more.md §11.4、tui-manage.md §7.1）。
    WorkspaceChanged {
        workspace: WorkspaceRef,
    },
    /// 扣住的同伴消息变了（cross-session.md §2.4，F28）：整份快照，界面的批准框只从它与
    /// [`SessionView::peer_held`] 取。
    PeerHeldChanged {
        held: Vec<crate::peers::HeldPeerMessage>,
    },
    /// 主线程模型请求的通知（重试、停顿、恢复）：不落库，前端用它显示重试与停顿
    /// （docs/specs/rust-cli/stall-visibility.md §3）。
    ModelNotice {
        notice: crate::model::ModelNotice,
    },
    /// 模型请求的生命周期状态（`v4/telemetry/event` 的 `model.request.status` 事实来源）：
    /// 只落实时日志，不落库、不进模型上下文。
    ModelRequestStatus {
        status: crate::model::ModelRequestStatus,
    },
    /// 动态工作流的归属事实（`v4/telemetry/event` 的 `workflow.lifecycle` 事实来源）：DWF 引擎的
    /// `actor-created` / `run-settled` 写进父会话的事件流。不落库、不进模型上下文。
    WorkflowLifecycle {
        fact: WorkflowLifecycleFact,
    },
    /// 动态工作流的实时进度（快照 `workflowRuns` 状态键的事实来源）：引擎 sidecar 的每条
    /// `run/event` 一条。只广播、不落库、不进模型上下文；投影按它推进 run 卡与详情页。
    WorkflowRunProgress {
        progress: crate::workflow::WorkflowRunProgress,
    },
}

/// `workflow.lifecycle` 的两个阶段（Host `workflowLifecycleFactSchema.phase` 的拼写）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowLifecyclePhase {
    ActorSpawned,
    RunSettled,
}

/// 动态工作流子代理的归属事实（Node `conversation-telemetry-workflow-facts.ts` 同源同向）：
/// 只带 id 与状态，不带脚本、prompt、结果正文。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowLifecycleFact {
    pub run_id: String,
    pub phase: WorkflowLifecyclePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// `actor-spawned` 必带：`siteId@ordinal`（与引擎 refToString 同串）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// `actor-spawned` 必带：引擎铸的 actor 子会话 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
    /// `run-settled` 必带：`completed` / `errored` / `stopped`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// 只在 `stopped` 时在场。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// 发起这个 run 的输入 id（Node 的 `launchInputId`）。内核的引擎客户端拿不到时缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_command_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SequencedEvent {
    pub seq: u64,
    pub event: KernelEvent,
    /// 会话的状态 revision（缺口 G1，docs/specs/rust-cli/app-protocol.md §6.4）：会话 actor 在可见状态变化时加一
    /// （回合开始与结束、消息落定、工具开始与结束、询问、队列、模式、模型、plan、标题、历史改写、压缩、工作区、子代理与
    /// 后台任务）；流式增量、进度、用量与只供显示的提示不加。新会话从 0 开始，只在 actor 的寿命内单调（进程重启后从 0
    /// 重来）。这条事件之后的值；serde 缺省 0。
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateSession {
    /// 第二阶段由 Host 给出会话 ID；为空时内核生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<SessionId>,
    pub workspace: WorkspaceRef,
    pub selection: ModelSelection,
    /// 权限模式；`Plan` 是旧写法（plan 开、default）。
    pub mode: PermissionMode,
    /// plan 开关（修复线 F20；serde 缺省 false）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
}

/// 受管 worktree 的创建结果（Host 可信事实，Node `createSession.worktreeCreation` 同形）：
/// 首轮持久化后写成 `worktree_creation` timeline part，并投影为 `worktreeCreated` 标记。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreation {
    pub path: String,
    pub sha: String,
    /// 创建时的起点；detached / 无分支时为空（Node 的 `null`）。
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default)]
    pub output: String,
}

/// `session/releaseUnderDirectory` 的结论：cwd 位于目录内的驻留会话。
///
/// 任一会话忙时 `released` 为空、`busy` 列全部忙的会话（全部不卸载）；否则 `released`
/// 是已卸载的会话、`busy` 为空。只去激活运行实例，不删除持久会话事实。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseUnderDirectoryReport {
    pub released: Vec<SessionId>,
    pub busy: Vec<SessionId>,
}

/// 动态工作流的灰度结论（Node `resolveDynamicWorkflowRuntimeGate` 的镜像）。
///
/// Host 才发 `workspace/updateDynamicWorkflowPolicy`（关闭时它什么都不发），而 CLI/TUI 根本不参加
/// 灰度：两者都没有策略时只能按调用方区分。内核因此把「本进程在服务 Host 协议」与「workspace 级
/// 结论」分开记，会话出生/冷恢复时合成这一个值：
///
/// - `enabled` 为假时，三个有实现的工作流工具（`FillWorkflowHole` / `GetWorkflowRun` /
///   `ResolveWorkflowQuestion`）不进该会话的工具表（Node `DYNAMIC_WORKFLOW_TOOL_NAMES` 关闭时的
///   同一语义；Node 还下架另外八个内核没有的工具）。
/// - `on_demand` 是 Node 的 `dynamicWorkflowToolsOnDemand`：作者工具出生时下架、首次使用时激活。
///   内核没有 authoring 工具（`CreateWorkflow` 等不在 Rust 工具面里），这一位只记录，不影响工具表。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicWorkflowGate {
    pub enabled: bool,
    #[serde(default)]
    pub on_demand: bool,
}

impl DynamicWorkflowGate {
    pub fn new(enabled: bool, on_demand: bool) -> Self {
        Self { enabled, on_demand }
    }

    /// CLI/TUI 的「不参加灰度」：工具全注册。
    pub const UNGATED: Self = Self {
        enabled: true,
        on_demand: false,
    };
}

/// 导入的历史消息（NIBI `createSession.importedHistory`，Claude Code 迁移）：只有角色、正文与
/// 原时间戳；时间戳用于展示，内核消息本身仍按提交时间落库。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
}

/// 会话的当前视图（前端重连或首次打开时用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    pub meta: SessionMeta,
    /// 显示用的历史：冷读取时是只供显示的压缩点之前的消息（[`crate::store::LoadedSession::earlier`]）接上会话 actor 的
    /// 历史（工作线 F102，docs/specs/rust-cli/compact.md §5.1）。要模型侧的那一段时取 [`crate::history::active`]。
    pub messages: Vec<Message>,
    pub selection: ModelSelection,
    /// 权限模式（修复线 F20 起不会是 `Plan`）。
    pub mode: PermissionMode,
    /// plan 开关（修复线 F20；serde 缺省 false）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    pub pending: Vec<(InteractionId, InteractionRequest)>,
    pub queue: Vec<QueuedInput>,
    pub last_seq: u64,
    /// `last_seq` 时的状态 revision（缺口 G1，同 [`SequencedEvent::revision`]；serde 缺省 0）。
    #[serde(default)]
    pub revision: u64,
    /// 有回合正在运行。
    #[serde(default)]
    pub running: bool,
    /// 执行环境里还没有处理完的后台命令（`ShellState::background`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<ShellTaskId>,
    /// 扣住、等用户批准的同伴消息（cross-session.md §2.4，F28；serde 缺省为空）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_held: Vec<crate::peers::HeldPeerMessage>,
    /// 上下文用量（token、有效窗口）：会话 actor 按当前历史与模型经 `Compactor::context_usage` 算（compact.md §2.1、
    /// tui-display.md §2.6，修复线 F27；子代理的快照由 agents 按子会话同样算，F112）；压缩模块不知道时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<crate::compaction::ContextOccupancy>,
    /// 上下文快满的提示（同一处算，F27）：冷加载后不用等下一条回复。
    #[serde(default)]
    pub context_notice: crate::compaction::ContextNotice,
    /// 本进程里最近一个完成的主回合请求（子代理的快照是子代理请求，F112）的输出速度（F105）：只在内存里，冷打开的为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_speed: Option<crate::metering::OutputSpeed>,
    /// 这段历史里的工作流控制轮（NIBI 中枢启动 / run 卡「配置」的消息记录带 `source: "workflow_launch"`
    /// 与 `metadata.workflowLaunch`，launch.md）：冷投影据它在 real-user 轮边界里重建 controlOnly 的
    /// 启动/设置轮（Node transcript-hydration 的 `workflowLaunchOfMessage` 同一判据）。serde 缺省为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launches: Vec<SessionLaunchTurn>,
    /// 每轮用户输入时刻的模型选择（Node 消息记录上的 `modelSelection`）：冷投影据它在轮边界补
    /// `modelChange` 分隔线。serde 缺省为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_turns: Vec<crate::store::SessionModelTurn>,
    /// 受管 worktree 的创建结果（Node transcript 的 `worktree_creation` timeline part）：冷投影
    /// 在首轮轮顶落 `worktreeCreated` 标记（新建会话）或随 fork 分隔标记之后出现。serde 缺省为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_creations: Vec<crate::store::WorktreeCreationTurn>,
    /// 每条真人输入的规范意图（Node `metadata.conversationInputIntent`），键是那条 user 消息：
    /// 冷投影用它恢复行上原文、机器人来源与引用（`botGroupSource` 等）。serde 缺省为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_intents: Vec<(crate::ids::MessageId, Value)>,
}

// 会话生命周期的类型（SessionStart / SessionEnd 的来源、rewind 选择器的条目）放在分出的文件里（400 行上限，
// L24 合并后拆出；路径与名字不变）。
#[path = "session_api_lifecycle.rs"]
mod lifecycle;
pub use lifecycle::{EndReason, RewindOption, StartSource};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KernelError {
    #[error("session not found: {session}")]
    NotFound { session: SessionId },
    #[error("{message}")]
    Failed { message: String },
    #[error("not implemented: {what}")]
    Unsupported { what: String },
}

#[async_trait]
pub trait SessionHandle: Send + Sync {
    fn id(&self) -> &SessionId;

    /// 这个会话还是草稿（legacy `session/create` 的 `persistence: "deferred"`，第一条用户输入之前
    /// 还没有会话行）。`session/close` 的 `expectedPersistence` 条件关闭用它。缺省不是草稿。
    fn is_draft(&self) -> bool {
        false
    }

    /// actor 已经退出（句柄是关闭后留下的旧实例）。协议桥据此丢弃缓存的打开结果、重新冷加载：
    /// 常驻池回收会话时不会通知协议层，桥里的旧条目必须自己失效。
    fn is_closed(&self) -> bool {
        false
    }

    /// 常驻池的轻量事实（不复制历史）。缺省 `Unsupported`：池按“事实未知 = 不淘汰”处理。
    async fn residency_facts(&self) -> Result<crate::residency::SessionResidencyFacts, KernelError> {
        Err(KernelError::Unsupported {
            what: "session residency facts".to_owned(),
        })
    }

    async fn send(&self, command: CommandEnvelope) -> Ack;

    /// 订阅 `after` 之后的事件；`after` 为空时从当前位置开始。
    fn subscribe(&self, after: Option<u64>) -> BoxStream<'static, SequencedEvent>;

    async fn view(&self) -> Result<SessionView, KernelError>;

    /// 此刻在跑的执行身份（会话控制工具的 `executionId`）：有回合在跑时是那个回合的 ID，
    /// 空闲时 None。跨会话控制的中断要求模型原样回传它，避免停错执行。缺省 None（实现未知）。
    async fn current_execution(&self) -> Result<Option<String>, KernelError> {
        Ok(None)
    }

    /// 前端离开会话时调用：运行 SessionEnd hook，返回只给用户看的提示（失败的 hook）。
    async fn close(&self, _reason: EndReason) -> Vec<String> {
        Vec::new()
    }

    /// rewind 选择器的条目（活动历史里可选的 user 消息，按顺序）。
    async fn rewind_options(&self) -> Result<Vec<RewindOption>, KernelError> {
        Err(KernelError::Unsupported {
            what: "rewind options".to_owned(),
        })
    }

    /// `/goal` 面板的数据：会话 actor 的当前目标与最近一次达成的结果（docs/specs/rust-cli/goal.md §6.2）。
    async fn goal(&self) -> Result<crate::goal::GoalView, KernelError> {
        Err(KernelError::Unsupported {
            what: "goal".to_owned(),
        })
    }

    /// 会话里还在跑的后台命令与后台子代理（`/tasks` 与 footer 的计数，tui-display.md §2.3、§3.1）。
    async fn background_tasks(&self) -> Result<Vec<crate::manage::BackgroundEntry>, KernelError> {
        Err(KernelError::Unsupported {
            what: "background tasks".to_owned(),
        })
    }

    /// 这个顶层会话里本进程启动过的子代理（含嵌套的），按启动顺序（tui-panels.md §1.1，L30）。
    async fn subagents(&self) -> Result<Vec<crate::panels::SubagentEntry>, KernelError> {
        Err(KernelError::Unsupported {
            what: "subagents".to_owned(),
        })
    }

    /// 已持久化的子代理调用关联（[`crate::agents::SubagentLink`]）：冷投影据此恢复父会话 timeline 的
    /// `subagent` 行与右侧会话入口；只含本会话直接发起的调用。默认没有。
    async fn subagent_links(&self) -> Result<Vec<crate::agents::SubagentLink>, KernelError> {
        Ok(Vec::new())
    }

    /// 子代理的状态有变化时产生一项（多次变化可能合并成一项）；收到后重取 [`SessionHandle::subagents`]
    /// （修复线 F34 起前端重取 [`SessionHandle::tasks_snapshot`]）。
    fn subagent_changes(&self) -> BoxStream<'static, ()> {
        futures_util::stream::pending().boxed()
    }

    /// 子代理列表与后台任务的同一份快照（修复线 F34，tui-panels.md §0、§3.1）：一次查询、一次回执。前端在子代理的变化
    /// 通知与后台任务相关的事件之后都重取它，不再分别取 [`SessionHandle::subagents`] 与
    /// [`SessionHandle::background_tasks`]（两者保留，只加不改）。缺省实现依次取那两个方法（不是同一次读取，只为别的
    /// 实现照常可用）。
    async fn tasks_snapshot(&self) -> Result<crate::panels::TasksSnapshot, KernelError> {
        Ok(crate::panels::TasksSnapshot {
            subagents: self.subagents().await?,
            background: self.background_tasks().await?,
        })
    }

    /// 子代理的只读快照：子会话里已提交的消息；`running` 是它是否在跑（tui-panels.md §1.4）。
    async fn subagent_view(&self, _agent: &AgentId) -> Result<SessionView, KernelError> {
        Err(KernelError::Unsupported {
            what: "subagent view".to_owned(),
        })
    }

    /// 一个后台命令的详情（Shell 详情，tui-panels.md §3.3）；不认识时为 None。
    /// 一个后台命令的输出尾窗（`v4/conversation/backgroundBashOutput`）：`max_bytes` 由协议层给
    /// （Host 的界是 8 KiB）。任务不认识、或所在的机器不支持时 `None`。
    async fn background_output(
        &self,
        _task: &str,
        _max_bytes: u64,
    ) -> Result<Option<crate::manage::BackgroundOutput>, KernelError> {
        Ok(None)
    }

    /// 每一轮的改动摘要（冷投影的轮头 `fileChanges`）：按开启这一轮的 user 消息分组。
    /// 读不出 artifact 的回合跳过（只影响轮头角标，不影响会话打开）。
    async fn file_change_summaries(
        &self,
    ) -> Result<Vec<crate::file_changes::TurnFileSummary>, KernelError> {
        Err(KernelError::Unsupported {
            what: "file change summaries".to_owned(),
        })
    }

    /// `v4/conversation/fileChanges`：给定消息集合（一轮里的 user / assistant 消息）的文件改动明细。
    async fn file_changes(
        &self,
        _messages: &[MessageId],
    ) -> Result<crate::file_changes::FileChangesReport, KernelError> {
        Err(KernelError::Unsupported {
            what: "file changes".to_owned(),
        })
    }

    /// `v4/conversation/fileRewindPreview`：给定消息集合的只读回退预览（不登记 token、不改文件）。
    async fn file_rewind_preview(
        &self,
        _messages: &[MessageId],
    ) -> Result<crate::file_changes::RewindPreview, KernelError> {
        Err(KernelError::Unsupported {
            what: "file rewind preview".to_owned(),
        })
    }

    async fn shell_detail(
        &self,
        _task: &str,
    ) -> Result<Option<crate::panels::ShellDetail>, KernelError> {
        Err(KernelError::Unsupported {
            what: "shell detail".to_owned(),
        })
    }
}

#[async_trait]
pub trait Kernel: Send + Sync {
    async fn create_session(&self, request: CreateSession) -> Result<SessionId, KernelError>;

    /// 建会话并写入导入的历史（NIBI `createSession.importedHistory`）：标题、创建时间与父会话
    /// 一起落库，历史消息按提交顺序写进同一个会话。缺省 `Unsupported`，调用方必须 fail-closed，
    /// 不能静默建一个空会话。
    async fn create_session_with_history(
        &self,
        _request: CreateSession,
        _title: Option<String>,
        _created_at_ms: Option<u64>,
        _parent: Option<SessionId>,
        _history: Vec<ImportedMessage>,
    ) -> Result<SessionId, KernelError> {
        Err(KernelError::Unsupported {
            what: "imported session history".to_owned(),
        })
    }

    /// 建会话时落父会话（legacy `session/create` 的 `parentSessionId`）：fork / 项目会话的父链。
    /// 缺省忽略父会话、照常建会话；能落父链的入口覆写（运行时的实现与 `create_session_with_history`
    /// 共用一条写入路径）。
    async fn create_session_with_parent(
        &self,
        request: CreateSession,
        _parent: Option<SessionId>,
    ) -> Result<SessionId, KernelError> {
        self.create_session(request).await
    }

    /// 建会话但先不落库（legacy `session/create` 的 `persistence: "deferred"`）：草稿只在内存里，
    /// 不出现在会话列表、`sessions-index` 与搜索里；第一条用户输入提交时才写会话行与历史
    /// （Node `ensureSessionPersisted`）。`parent` 同 [`Self::create_session_with_parent`]。
    /// 缺省 `Unsupported`，调用方降级成立即落库并在日志里点名。
    async fn create_session_deferred(
        &self,
        _request: CreateSession,
        _parent: Option<SessionId>,
    ) -> Result<SessionId, KernelError> {
        Err(KernelError::Unsupported {
            what: "deferred session persistence".to_owned(),
        })
    }

    async fn open_session(
        &self,
        session: &SessionId,
    ) -> Result<Arc<dyn SessionHandle>, KernelError>;

    async fn list_sessions(
        &self,
        filter: SessionFilter,
    ) -> Result<Vec<SessionSummary>, KernelError>;

    // ── 运行实例的生命周期与常驻池（`session/lifecycle/*`，NIBI 3.17.2）──
    //
    // 只管理**本进程里的运行实例**：不创建、不删除持久会话；`session/open|close` 的对外语义不变。
    // 缺省全部 `Unsupported`：旧 Host 不调用时行为不变，嵌入/测试的内核不必实现。

    /// 一个协议请求的常驻租约：持有期间这些会话不被池回收，`Drop` 时释放并触发收敛。
    /// 缺省 `None`（没有池的内核不做回收）。
    async fn acquire_residency_lease(
        &self,
        _sessions: &[SessionId],
    ) -> Option<crate::residency::ResidencyLease> {
        None
    }

    /// `session/lifecycle/getState`：只读；会话不存在时报错，不隐式启动。
    async fn session_lifecycle_state(
        &self,
        _session: &SessionId,
    ) -> Result<crate::residency::SessionLifecycleSnapshot, KernelError> {
        Err(KernelError::Unsupported {
            what: "session lifecycle state".to_owned(),
        })
    }

    /// `session/lifecycle/ensureReady`：幂等恢复已有会话；完成时实例 ready。
    async fn ensure_session_ready(
        &self,
        _session: &SessionId,
        _workspace: Option<WorkspaceRef>,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session lifecycle ensureReady".to_owned(),
        })
    }

    /// `session/lifecycle/stop`：幂等释放运行实例；不删除持久事实，不发 `session.removed`。
    async fn stop_session_runtime(&self, _session: &SessionId) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session lifecycle stop".to_owned(),
        })
    }

    /// `session/lifecycle/restart`：原子占有整个 stop → ensureReady。
    async fn restart_session_runtime(
        &self,
        _session: &SessionId,
        _workspace: Option<WorkspaceRef>,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session lifecycle restart".to_owned(),
        })
    }

    /// `session/releaseUnderDirectory`：Host 删除受管 worktree 前卸载 cwd 位于 `directory`
    /// 内的全部驻留会话。忙闲以本进程常驻事实为准，任一会话忙时全部不卸载。
    /// 缺省 `Unsupported`；实现不能把部分失败报成空结果。
    async fn release_sessions_under_directory(
        &self,
        _directory: &str,
    ) -> Result<ReleaseUnderDirectoryReport, KernelError> {
        Err(KernelError::Unsupported {
            what: "session release under directory".to_owned(),
        })
    }

    /// 正在释放运行实例：`stopping` 期间的业务命令/订阅按上游语义拒绝（`fault.sessionLifecycle.stopping`）。
    fn is_session_stopping(&self, _session: &SessionId) -> bool {
        false
    }

    /// 协议层注入常驻事实（Live/分享订阅）。缺省忽略；池只在内核里读。
    fn set_session_residency_watch(&self, _watch: Arc<dyn crate::residency::SessionResidencyWatch>) {}

    /// 协议层注入生命周期观察者（`session/lifecycle/changed` 的推送来源）。缺省忽略；没有协议前端的
    /// 入口（TUI、`-p`、测试）不需要推送。
    fn set_session_lifecycle_observer(
        &self,
        _observer: Arc<dyn crate::residency::SessionLifecycleObserver>,
    ) {
    }

    /// 会话目录（legacy `session/list`）：比 [`Kernel::list_sessions`] 多带原始 `task_type`、
    /// 标题来源、父链与 `workspace_id`——Host 的任务列表与项目谱系校验要这些列。
    /// 缺省 `Unsupported`，调用方降级为空列表并记日志。
    async fn session_directory(
        &self,
        _query: crate::store::SessionDirectoryQuery,
    ) -> Result<Vec<crate::store::SessionDirectoryEntry>, KernelError> {
        Err(KernelError::Unsupported {
            what: "session directory".to_owned(),
        })
    }

    /// 同 [`Kernel::create_session`]，另给 SessionStart 的来源（`/clear` 之后的新会话是 `Clear`）。
    async fn create_session_as(
        &self,
        request: CreateSession,
        _source: StartSource,
    ) -> Result<SessionId, KernelError> {
        self.create_session(request).await
    }

    /// 同 [`Kernel::open_session`]，另给 SessionStart 的来源（刚 fork 出的会话是 `Fork`）。
    /// 会话已经打开时来源不起作用。
    async fn open_session_as(
        &self,
        session: &SessionId,
        _source: StartSource,
    ) -> Result<Arc<dyn SessionHandle>, KernelError> {
        self.open_session(session).await
    }

    /// 上下文用量（`/context`，docs/specs/rust-cli/context-usage.md）：只读，不改会话。
    async fn context_usage(
        &self,
        _query: crate::context_usage::ContextUsageQuery,
    ) -> Result<crate::context_usage::ContextUsage, KernelError> {
        Err(KernelError::Unsupported {
            what: "context usage".to_owned(),
        })
    }

    /// 给会话装上创建期给的 MCP 服务器（NIBI 协议 `createSession.mcpServers`）：
    /// 这批服务器属于这个会话，连接在后台建立、不等结果；会话的工具表就是它们（与 Node 的
    /// runtimeConfig.mcp 同语义）。空列表表示"这个会话没有 MCP"，不连接任何服务器。
    ///
    /// 缺省实现不接（TUI / `-p` 用进程级配置，不经过这里）：返回 `Unsupported`，调用方只记日志。
    async fn start_session_mcp(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
        _servers: Vec<crate::mcp_session::SessionMcpServer>,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session MCP servers".to_owned(),
        })
    }

    /// 会话关闭时释放它的 MCP 连接（含连接任务）：之后打开同一会话要由调用方重新给。
    /// 缺省什么都不做。
    fn stop_session_mcp(&self, _session: &SessionId) {}

    /// 草稿会话（`persistence: "deferred"`）首轮发送前补装插件/配置的 MCP，并等连接落定。
    ///
    /// 草稿创建时只冻结 skills/hooks/agents，不连 MCP——上游 Node 也是懒连接：草稿期不应为了
    /// "可能不会发送的输入"起整套插件子进程。首轮 turn 开始前调用本方法，保证工具表就绪。
    /// 非草稿或已经装过的会话上是空操作。缺省实现什么都不做。
    async fn attach_session_plugin_mcp(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
    ) -> Result<(), KernelError> {
        Ok(())
    }

    /// 给会话装上附加工作目录（NIBI `createSession.additionalDirectories`）：判决链把它们按
    /// "在工作区内"处理，提示词的环境段列出它们。空列表等于没有。缺省实现返回 `Unsupported`。
    async fn set_session_directories(
        &self,
        _session: &SessionId,
        _directories: Vec<crate::env::EnvPath>,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session additional directories".to_owned(),
        })
    }

    /// 记下 Host 在会话物化时给的记忆开关（NIBI 设置页「工作区记忆」）。只影响这个会话之后的回合；
    /// 缺省什么都不做（CLI/TUI 与旧 Host 按开启）。
    async fn set_session_memory_enabled(
        &self,
        _session: &SessionId,
        _enabled: bool,
    ) -> Result<(), KernelError> {
        Ok(())
    }

    /// 记下 Host 在会话物化时给的执行偏好（NIBI 设置页的工具搜索、增强 Find/Grep、集成 Shell）。
    /// 只影响这个会话之后的回合；缺省什么都不做。
    async fn set_session_execution_preferences(
        &self,
        _session: &SessionId,
        _preferences: crate::session_prefs::SessionExecutionPreferences,
    ) -> Result<(), KernelError> {
        Ok(())
    }

    /// 这个会话已经记下的执行偏好（协议层判断子会话是否已有继承值）。缺省 None。
    async fn session_execution_preferences(
        &self,
        _session: &SessionId,
    ) -> Option<crate::session_prefs::SessionExecutionPreferences> {
        None
    }

    /// NIBI `createSession.permissionScope: "session"`（群协作会话）：创建后把
    /// `{version:1, scope:"session", mode:"build"}` 写进会话行，并让这个已打开的会话换用它自己的
    /// 规则集（Node `createSessionRecordForV4` 的 `updateSession` + 每次判决读会话行）。
    /// 缺省实现返回 `Unsupported`，调用方 fail-closed。
    async fn apply_session_permission_scope(
        &self,
        _session: &SessionId,
        _scope: &str,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session permission scope".to_owned(),
        })
    }

    /// Host 同步到进程的动态工作流灰度结论（Node `workspace/updateDynamicWorkflowPolicy` →
    /// `appRuntimePreferences`，workspace 级）。只影响之后创建/恢复的会话——与 Node 一样，
    /// 已活跃会话的工具面不回收。CLI/TUI 的进程从不调它。缺省实现什么都不做。
    async fn update_dynamic_workflow_policy(
        &self,
        _workspace: &WorkspaceRef,
        _gate: DynamicWorkflowGate,
    ) -> Result<(), KernelError> {
        Ok(())
    }

    /// 这个工作区此刻是否开启动态工作流（`workspace/readPresentation` 决定是否列出内置
    /// `/workflow`：Node 只在 `dynamicWorkflowEnabled !== false` 时提供）。CLI/TUI 恒为真；
    /// Host 进程读它同步来的策略，缺席按关闭。
    async fn dynamic_workflow_enabled(&self, _workspace: &WorkspaceRef) -> bool {
        true
    }

    /// 会话出生/冷恢复后覆盖它的动态工作流灰度门（NIBI `createSession.dynamicWorkflowEnabled/
    /// Mode`，只有 Host 显式 `true` 时才带）：显式值与 workspace 结论取或，与 Node
    /// `resolveDynamicWorkflowRuntimeGate` 同序。缺省实现什么都不做。
    async fn set_session_dynamic_workflow(
        &self,
        _session: &SessionId,
        _gate: DynamicWorkflowGate,
    ) -> Result<(), KernelError> {
        Ok(())
    }

    /// 激活一个 `onDemand` 会话的工作流工具面（Node `activateDynamicWorkflowTools`）：
    /// `/workflow`、GUI 的启动/恢复/修订与冷恢复历史扫描都调它。只加不减；缺省什么都不做。
    async fn activate_dynamic_workflow(&self, _session: &SessionId) -> Result<(), KernelError> {
        Ok(())
    }

    /// 工作区钩子的评审快照（NIBI `requestWorkspaceHookReview` 的数据来源）：bundle 摘要、逐条钩子
    /// 与它们的信任状态。只读。缺省实现返回 `Unsupported`。
    async fn workspace_hook_review(
        &self,
        _workspace: &WorkspaceRef,
    ) -> Result<crate::hook_review::WorkspaceHookReview, KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace hook review".to_owned(),
        })
    }

    /// 按评审项授权持久信任（NIBI `respondWorkspaceHookReview`）：返回授了几条。
    /// 不在快照里的 id 忽略。缺省实现返回 `Unsupported`。
    async fn grant_workspace_hooks(
        &self,
        _workspace: &WorkspaceRef,
        _review_item_ids: &[String],
    ) -> Result<usize, KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace hook review".to_owned(),
        })
    }

    /// 按声明摘要撤销持久信任（NIBI `revokeWorkspaceHookTrust`）：返回撤了几条。
    /// 缺省实现返回 `Unsupported`。
    async fn revoke_workspace_hooks(
        &self,
        _workspace: &WorkspaceRef,
        _declaration_digests: &[String],
    ) -> Result<usize, KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace hook review".to_owned(),
        })
    }

    /// 在可编辑的项目配置（`<工作区根>/.nibi/config.json`）里打开或关闭一条钩子（NIBI
    /// `toggleWorkspaceHookReviewItem`）：只改 `enabled`，声明本体与信任记录不动。
    /// 缺省实现返回 `Unsupported`。
    async fn set_workspace_hook_enabled(
        &self,
        _workspace: &WorkspaceRef,
        _review_item_id: &str,
        _enabled: bool,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace hook config writes".to_owned(),
        })
    }

    /// 无会话的一次性模型补全（NIBI `workspace/generateText`）：Host 的「生成提交信息」。
    /// `cancel` 由协议层按 `operationId` 持有，`workspace/cancelGenerateText` 触发它。
    /// 缺省实现返回 `Unsupported`（没接模型的入口）。
    async fn generate_text(
        &self,
        _request: crate::generate_text::GenerateTextRequest,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Result<crate::generate_text::GenerateTextReply, KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace generate text".to_owned(),
        })
    }

    /// 会话的分享导入状态（NIBI 快照的 `sharedContextImport`）：冷打开时喂给投影。没有导入时 None。
    async fn shared_context_import(
        &self,
        _session: &SessionId,
    ) -> Result<Option<crate::shared_context::SharedContextImportState>, KernelError> {
        Ok(None)
    }

    /// NIBI `discardSharedContext`：把还没附加（`pending`）的分享导入标成 `discarded`，返回更新后的
    /// 状态（没有可放进快照的元数据时是 None，但写入照常发生）。缺省实现返回 `Unsupported`。
    async fn discard_shared_context(
        &self,
        _session: &SessionId,
        _context_id: &str,
    ) -> Result<Option<crate::shared_context::SharedContextImportState>, KernelError> {
        Err(KernelError::Unsupported {
            what: "shared context imports".to_owned(),
        })
    }

    /// 建会话并写入 `sharedContext` 分享导入：正文不落成可见用户消息（首次发送带 `context_refs`
    /// 时才附加为只给模型看的 Meta 消息）；同时落 `v4/shared_context_import` 会话记录（快照
    /// `sharedContextImport` 的种子）。缺省 `Unsupported`，调用方 fail-closed。
    async fn create_session_with_shared_context(
        &self,
        _request: CreateSession,
        _title: Option<String>,
        _created_at_ms: Option<u64>,
        _parent: Option<SessionId>,
        _markdown: String,
        _provenance: Value,
    ) -> Result<SessionId, KernelError> {
        Err(KernelError::Unsupported {
            what: "shared context import".to_owned(),
        })
    }

    /// 首次发送附加共享上下文：把 `pending`/`reserved` 的导入记录标成 `attached` 并返回正文与
    /// provenance（由协议层追加 Meta 消息）；不存在或已验证附加时返回稳定错误。缺省 `Unsupported`。
    async fn shared_context_attach(
        &self,
        _session: &SessionId,
        _context_id: &str,
    ) -> Result<Option<crate::shared_context::SharedContextAttach>, KernelError> {
        Err(KernelError::Unsupported {
            what: "shared context imports".to_owned(),
        })
    }

    /// 会话发起的 DWF run（NIBI run 卡 / 详情页的只读数据，`dwf_run` 表）。run 的真相在引擎的
    /// journal；这里只是读面。缺省实现返回空（TUI / `-p` 不展示 run）。
    async fn dynamic_workflow_runs(
        &self,
        _session: &SessionId,
    ) -> Result<Vec<crate::workflow::DynamicWorkflowRun>, KernelError> {
        Ok(Vec::new())
    }

    // ——— v4 查询面（141 审计 §9 第 2 项）———
    //
    // 六条 run 读面与两条 usage 聚合。**缺省一律返回空 / `Unsupported`**：这些是 NIBI 桌面
    // 的投影面，TUI 与 `-p` 没有读者；协议层按「内核不支持 → 回空结果」处理，与 Node 的
    // journal 缺席同规（中枢显示「尚未运行」而不是报错）。

    /// 本会话的 run 目录（`v4/conversation/workflowRuns`），最近更新在前。
    async fn workflow_run_summaries(
        &self,
        _session: &SessionId,
        _limit: usize,
    ) -> Result<Vec<crate::workflow::WorkflowRunSummaryRow>, KernelError> {
        Ok(Vec::new())
    }

    /// 一个 run 的事件日志的一页（`v4/conversation/workflowRunEvents`）。
    async fn workflow_run_events(
        &self,
        _session: &SessionId,
        _run_id: &str,
        _query: crate::workflow::WorkflowRunEventQuery,
    ) -> Result<crate::workflow::WorkflowRunEventPage, KernelError> {
        Ok(crate::workflow::WorkflowRunEventPage {
            events: Vec::new(),
            has_more: false,
        })
    }

    /// 一个 run 的用户面产物清单（`v4/conversation/workflowRunArtifacts`）。未知 / 不属于本会话
    /// 回 `None`。
    async fn workflow_run_artifacts(
        &self,
        _session: &SessionId,
        _run_id: &str,
    ) -> Result<Option<Vec<crate::workflow::WorkflowRunArtifactDetail>>, KernelError> {
        Ok(None)
    }

    /// 喂给某个预置产物的 `report` 条目的一页（`v4/conversation/workflowRunArtifactData`）。
    async fn workflow_run_artifact_items(
        &self,
        _session: &SessionId,
        _run_id: &str,
        _query: crate::workflow::WorkflowRunArtifactItemQuery,
    ) -> Result<crate::workflow::WorkflowRunArtifactItemPage, KernelError> {
        Ok(crate::workflow::WorkflowRunArtifactItemPage {
            items: Vec::new(),
            has_more: false,
        })
    }

    /// 一个产物版本的字节（`v4/conversation/workflowRunArtifactRead`）：run 属于本会话 ∧
    /// journal 里有该版本的 completed 行才读。无此版本 / 不是你的 run / 是看板 → `None`。
    async fn workflow_run_artifact_bytes(
        &self,
        _session: &SessionId,
        _run_id: &str,
        _artifact_id: &str,
        _version: u64,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, KernelError> {
        Ok(None)
    }

    /// 一个 run 的工作区 transcript 清单（`v4/conversation/workflowRunWorkspace`，不带正文）。
    async fn workflow_run_workspace(
        &self,
        _session: &SessionId,
        _run_id: &str,
    ) -> Result<Option<Vec<crate::workflow::WorkflowRunWorkspaceNode>>, KernelError> {
        Ok(None)
    }

    /// 一个工作区节点的正文（`v4/conversation/workflowRunNodeResult`），按 `max_bytes` 保形有界化。
    async fn workflow_run_node_result(
        &self,
        _session: &SessionId,
        _run_id: &str,
        _site_id: &str,
        _ordinal: u64,
        _max_bytes: u64,
    ) -> Result<Option<crate::workflow::WorkflowRunNodeResult>, KernelError> {
        Ok(None)
    }

    /// 应用级用量聚合（`v4/usage/stats`）。缺省 `Unsupported`：协议层据此回空快照（UI 显示空态）。
    async fn app_usage(
        &self,
        _query: crate::usage::AppUsageQuery,
    ) -> Result<crate::usage::AppUsage, KernelError> {
        Err(KernelError::Unsupported {
            what: "app usage aggregation".to_owned(),
        })
    }

    /// 会话级 token 用量（`v4/conversation/usage`）。缺省 `Unsupported`，协议层回零值结果。
    async fn session_usage(
        &self,
        _session: &SessionId,
    ) -> Result<crate::usage::SessionUsage, KernelError> {
        Err(KernelError::Unsupported {
            what: "session usage aggregation".to_owned(),
        })
    }

    /// NIBI `startSavedWorkflow`：按名字启动一个已保存的工作流（引擎在 sidecar）。
    /// 缺省实现返回 `Unsupported`（引擎没接的入口）。
    async fn start_saved_workflow(
        &self,
        _parent: &SessionId,
        _request: crate::workflow::WorkflowStart,
    ) -> Result<crate::workflow::WorkflowRunStarted, KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow engine".to_owned(),
        })
    }

    /// NIBI `resumeWorkflowRun`：恢复一个可恢复的 run（`workId ≡ runId`）。
    async fn resume_workflow_run(
        &self,
        _run_id: &str,
        _name: Option<&str>,
    ) -> Result<crate::workflow::WorkflowRunStarted, KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow engine".to_owned(),
        })
    }

    /// NIBI `cancelBackgroundWork` 的 DWF 分支：`workId ≡ runId` 指向一个 DWF run 时取消它。
    /// 缺省实现返回 `Unsupported`（没有引擎的入口）。
    async fn cancel_workflow_run(&self, _run_id: &str) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow engine".to_owned(),
        })
    }

    /// NIBI `amendWorkflowRunSettings`：以新设置修订一个 run（两项设置三态）。
    async fn amend_workflow_run(
        &self,
        _request: crate::workflow::WorkflowAmend,
    ) -> Result<crate::workflow::WorkflowRunStarted, KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow engine".to_owned(),
        })
    }

    /// 跑一轮 DWF actor（路线 C：引擎在 Node sidecar，actor 的模型轮在 Rust）。
    ///
    /// `first` 为真时先建 actor 子会话；`cancel` 取消时按 `aborted` 收口。缺省实现返回 `Unsupported`
    /// （TUI / `-p` 不跑 DWF）。
    async fn run_workflow_actor(
        &self,
        _request: crate::workflow::WorkflowActorRequest,
        _cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::workflow::WorkflowActorTurn, KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow actors".to_owned(),
        })
    }

    /// 回答一个 actor 升级上来的阻塞问题（主代理的 `ResolveWorkflowQuestion` 工具）。
    ///
    /// 只有 run 的父会话能回答自己的问题（跨会话的 qid 按 `unknown_question` 拒绝）。
    /// 缺省实现返回 `Unsupported`（没有 DWF 引擎的入口）。
    async fn resolve_workflow_question(
        &self,
        _session: &SessionId,
        _qid: &str,
        _answer: &str,
    ) -> Result<crate::workflow::WorkflowQuestionResolved, KernelError> {
        Err(KernelError::Unsupported {
            what: "dynamic workflow questions".to_owned(),
        })
    }

    /// 一个会话名下的 run 还欠答案的问题（按提问顺序）。缺省为空。
    async fn pending_workflow_questions(
        &self,
        _session: &SessionId,
    ) -> Result<Vec<crate::workflow::WorkflowQuestion>, KernelError> {
        Ok(Vec::new())
    }

    /// 读出一条会话附件（NIBI `AttachmentRef`）：artifact URI 经会话的 artifact 存储，路径经会话所在
    /// 机器的文件端口。`workspace` 是这条命令的会话工作区（相对路径按它解析）。
    ///
    /// 缺省实现返回 `Unsupported`：调用方按"附件不可用"拒绝这条命令（不静默丢内容）。
    async fn load_attachment(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
        _source: crate::attachment::AttachmentSource,
    ) -> Result<crate::attachment::LoadedAttachment, KernelError> {
        Err(KernelError::Unsupported {
            what: "session attachments".to_owned(),
        })
    }

    /// 把一次上传事务的完整内容写进会话的 artifact 存储（`v4/attachment/commit`）。
    ///
    /// 调用方（协议层）已经逐片核过总量与 checksum；这里只负责**原子写**并回引用。会话不存在时
    /// `NotFound`。缺省实现 `Unsupported`，协议层回结构化的 `fault.attachment.putUnsupported`。
    async fn store_attachment(
        &self,
        _session: &SessionId,
        _file_name: &str,
        _media_type: &str,
        _bytes: Vec<u8>,
    ) -> Result<crate::attachment::StoredAttachment, KernelError> {
        Err(KernelError::Unsupported {
            what: "session attachment storage".to_owned(),
        })
    }

    /// 读出一条**已发送**附件的内容与元数据（`v4/attachment/read` 与 share 的
    /// `conversation/attachmentRead|attachmentStat`）。与 [`Self::load_attachment`] 的区别：那条是
    /// 命令准入时把引用变成内容块，这条是 UI 按已授权的行/引用回读，`mtime_ms` 供 share 预检判断
    /// 文件是否在选中之后被改过。
    ///
    /// 缺省实现 `Unsupported`，协议层回 `fault.attachment.readUnsupported` / `statUnsupported`。
    async fn read_attachment(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
        _source: crate::attachment::AttachmentSource,
        _media_type: &str,
    ) -> Result<crate::attachment::AttachmentPayload, KernelError> {
        Err(KernelError::Unsupported {
            what: "session attachment reads".to_owned(),
        })
    }

    /// `@` 补全的文件清单（docs/specs/rust-cli/tui-input.md §1.2）：相对 shell 当前目录的文件路径。
    async fn workspace_files(
        &self,
        _workspace: &crate::env::WorkspaceRef,
    ) -> Result<Vec<String>, KernelError> {
        Err(KernelError::Unsupported {
            what: "workspace files".to_owned(),
        })
    }

    /// 这个工作区里用户可调用的斜杠命令（skill，TUI 的补全；ext.md §2.7，L22）。默认没有。
    async fn user_commands(
        &self,
        _workspace: &crate::env::WorkspaceRef,
    ) -> Vec<crate::user_command::UserCommand> {
        Vec::new()
    }

    /// MCP 服务器的状态（`/mcp`、`/status`，tui-display.md §3.4，L28）。默认没有。
    async fn mcp_servers(&self) -> Vec<crate::manage::McpServerInfo> {
        Vec::new()
    }

    /// `mcp/list`（141 审计 §9 第 6 项，Host `nibiMcpListParamsSchema`）：`connect` 收敛连接集合并
    /// 等连接落定，`status` 只读快照。默认 `Unsupported`（没有 MCP 能力的实现）。
    /// Composer 的 `@` 技能引用面板（NIBI `skills/referenceCatalog`）：`session` 有值时取该会话创建时
    /// 冻结的发现结果，没有时现扫当前工作区。内置（bundled）skill 不进面板（Node 同口径）。
    /// 缺省实现返回空（没接扩展的入口）。
    async fn skill_reference_catalog(
        &self,
        _session: Option<&SessionId>,
        _workspace: &crate::env::WorkspaceRef,
    ) -> Result<Vec<crate::listing::SkillReference>, KernelError> {
        Ok(Vec::new())
    }

    /// Composer 的 `@` **插件**引用面板（NIBI `plugins/referenceCatalog`）：带 `session` 时取该会话创建时
    /// 冻结的插件身份目录（含停用条目，供 `disabled_in_session` 诊断），不带时现扫当前工作区。
    /// 缺省实现返回空（没接扩展的入口）。
    async fn plugin_reference_catalog(
        &self,
        _session: Option<&SessionId>,
        _workspace: &crate::env::WorkspaceRef,
    ) -> Result<Vec<crate::listing::PluginReference>, KernelError> {
        Ok(Vec::new())
    }

    /// 推荐插件的安装前可信解析（NIBI `plugins/resolveSuggestedReference` 的数据面）：已发现的身份条目
    /// 与官方市场目录里的条目，两者都可缺。来源信任判定（只认官方市场）在协议层。
    /// 缺省实现两条都缺（没接扩展的入口）。
    async fn suggested_plugin_facts(
        &self,
        _workspace: &crate::env::WorkspaceRef,
        _stable_id: &str,
    ) -> Result<crate::listing::SuggestedPluginFacts, KernelError> {
        Ok(crate::listing::SuggestedPluginFacts::default())
    }

    async fn mcp_list(
        &self,
        _request: crate::mcp_status::McpListRequest,
    ) -> Result<Vec<crate::mcp_status::McpServerStatus>, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP server status listing".to_owned(),
        })
    }

    /// `mcp/uiOpenInstance`（MCP Apps）：为页面开一个实例凭证。默认 `Unsupported`。
    async fn mcp_ui_open(
        &self,
        _request: crate::mcp_ui::McpUiOpenRequest,
    ) -> Result<crate::mcp_ui::McpAppInstance, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app instances".to_owned(),
        })
    }

    /// `mcp/uiCloseInstance`：`only_if_idle` 时只关没有进行中调用的实例。
    async fn mcp_ui_close(
        &self,
        _request: crate::mcp_ui::McpUiInstanceRequest,
        _only_if_idle: bool,
    ) -> Result<bool, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app instances".to_owned(),
        })
    }

    /// `mcp/uiValidateInstance`：凭证、作用域与当前连接三者都对上才算有效。
    async fn mcp_ui_validate(
        &self,
        _request: crate::mcp_ui::McpUiInstanceRequest,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app instances".to_owned(),
        })
    }

    /// `mcp/readResource`：宿主取页面的 `ui://` HTML（实例绑定的资源）。
    async fn mcp_ui_read_resource(
        &self,
        _request: crate::mcp_ui::McpUiReadRequest,
    ) -> Result<Vec<crate::mcp_ui::McpResourceContent>, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resources".to_owned(),
        })
    }

    /// `mcp/uiReadResource`：页面发起的资源读取（`_meta` 由协议层剥掉并判界）。
    async fn mcp_ui_read_resource_for_ui(
        &self,
        _request: crate::mcp_ui::McpUiReadRequest,
    ) -> Result<Vec<crate::mcp_ui::McpResourceContent>, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resources".to_owned(),
        })
    }

    /// `mcp/uiListResources`：页面发起的 `resources/list`（一页）。
    async fn mcp_ui_list_resources(
        &self,
        _request: crate::mcp_ui::McpUiListRequest,
    ) -> Result<crate::mcp_ui::McpResourcePage, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resources".to_owned(),
        })
    }

    /// `mcp/uiListResourceTemplates`：页面发起的 `resources/templates/list`（一页）。
    async fn mcp_ui_list_resource_templates(
        &self,
        _request: crate::mcp_ui::McpUiListRequest,
    ) -> Result<crate::mcp_ui::McpResourceTemplatePage, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resources".to_owned(),
        })
    }

    /// `mcp/uiSubscribeResource`：页面订阅一个资源（按服务器与 URI 引用计数）。
    async fn mcp_ui_subscribe(
        &self,
        _request: crate::mcp_ui::McpUiSubscriptionRequest,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resource subscriptions".to_owned(),
        })
    }

    /// `mcp/uiUnsubscribeResource`：页面退订一个资源（最后一个订阅者退订时通知服务器）。
    async fn mcp_ui_unsubscribe(
        &self,
        _request: crate::mcp_ui::McpUiSubscriptionRequest,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app resource subscriptions".to_owned(),
        })
    }

    /// `mcp/uiCallTool`：页面回调一个本服务器的工具（工具名是服务器给的原始名）。
    ///
    /// 复用宿主的工具审批链（schema → PreToolUse hooks → 权限判决，可能经会话询问用户），
    /// 批准后直接发 `tools/call`；结果是 MCP 的原始 `CallToolResult`，不产生对话回合、不落库。
    /// 缺省 `Unsupported`（没有 MCP 能力的实现）。
    async fn mcp_ui_call_tool(
        &self,
        _request: crate::mcp_ui::McpUiCallToolRequest,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tool calls".to_owned(),
        })
    }

    /// `mcp/uiCancelCall`：取消一个进行中的页面工具调用；没有这个调用时 `false`（幂等）。
    async fn mcp_ui_cancel_call(
        &self,
        _request: crate::mcp_ui::McpUiCancelCallRequest,
    ) -> Result<bool, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tool calls".to_owned(),
        })
    }

    /// `mcp/uiRegisterAppTools`（App-Provided Tools）：页面把它的工具登记给模型，返回曝光部分的
    /// 页面名与模型名。缺省 `Unsupported`。
    async fn mcp_ui_register_app_tools(
        &self,
        _request: crate::mcp_ui::McpUiRegisterAppToolsRequest,
    ) -> Result<Vec<crate::mcp_ui::McpUiAppToolRegistration>, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tools".to_owned(),
        })
    }

    /// `mcp/uiUnregisterAppTools`：收回实例的工具，返回它登记时声明的工具数。
    async fn mcp_ui_unregister_app_tools(
        &self,
        _request: crate::mcp_ui::McpUiUnregisterAppToolsRequest,
    ) -> Result<usize, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tools".to_owned(),
        })
    }

    /// `mcp/uiClaimAppToolCall`：渲染端认领一次待执行的 AppTool 调用。
    async fn mcp_ui_claim_app_tool_call(
        &self,
        _request: crate::mcp_ui::McpUiClaimAppToolCallRequest,
    ) -> Result<bool, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tools".to_owned(),
        })
    }

    /// `mcp/uiResolveAppToolCall`：页面回传执行结果或错误（二者恰有一个）。
    async fn mcp_ui_resolve_app_tool_call(
        &self,
        _request: crate::mcp_ui::McpUiResolveAppToolCallRequest,
    ) -> Result<bool, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app tools".to_owned(),
        })
    }

    /// `mcp/uiSampling`：页面请求宿主模型采样一次（回合外的一次性模型请求）。
    async fn mcp_ui_sampling(
        &self,
        _request: crate::mcp_ui::McpUiSamplingRequest,
    ) -> Result<crate::mcp_ui::McpUiSamplingResult, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app sampling".to_owned(),
        })
    }

    /// `mcp/uiCancelSampling`：取消进行中的采样；没有时 `false`（幂等）。
    async fn mcp_ui_cancel_sampling(
        &self,
        _request: crate::mcp_ui::McpUiCancelSamplingRequest,
    ) -> Result<bool, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP app sampling".to_owned(),
        })
    }

    /// 仍在运行的 MCP 子进程（`process/childProcesses`，141 审计 §9 F3）：pid 与归属，不含采样值。
    /// 桌面按 pid 把整机进程表归到插件；缺省为空（没有 MCP 能力的实现）。
    async fn mcp_child_processes(&self) -> Vec<crate::mcp_state::McpChildProcess> {
        Vec::new()
    }

    /// 五分钟 MCP 资源采样的目标（`process/mcpResourceSamples`，141 审计 §9 F3）：与
    /// [`mcp_child_processes`](Self::mcp_child_processes) 同一份清单，另带 `mcpId` / 实例标识 /
    /// 启动时刻。缺省为空（没有 MCP 能力的实现）。
    async fn mcp_resource_targets(&self) -> Vec<crate::process_table::McpResourceTarget> {
        Vec::new()
    }

    /// `/plan open`（tui-manage.md §8，L29）：会话的计划文件位置，以及它是否有内容。
    async fn plan_file(
        &self,
        _query: crate::manage::PlanFileQuery,
    ) -> Result<crate::manage::PlanFile, KernelError> {
        Err(KernelError::Unsupported {
            what: "plan file".to_owned(),
        })
    }

    /// `/cd <path>`（tui-manage.md §7，L29）：解析与检查路径；有会话时经会话 actor 换工作目录。错误是给用户看的
    /// 文字（`Failed`）。
    async fn change_directory(
        &self,
        _request: crate::manage::ChangeDirectory,
    ) -> Result<crate::manage::DirectoryChanged, KernelError> {
        Err(KernelError::Unsupported {
            what: "changing the working directory".to_owned(),
        })
    }

    /// `/mcp reconnect|enable|disable`（tui-manage.md §6，L29）：经 ext 的连接管理改连接，返回这些服务器
    /// 改动后的状态。默认 `Unsupported`。
    async fn mcp_control(
        &self,
        _control: crate::manage::McpControl,
    ) -> Result<Vec<crate::manage::McpServerInfo>, KernelError> {
        Err(KernelError::Unsupported {
            what: "MCP server control".to_owned(),
        })
    }

    /// 当前生效的 hook 配置（`/hooks`，tui-display.md §3.5，L28）：只读。默认没有。
    async fn hooks(&self) -> Vec<crate::manage::HookEntry> {
        Vec::new()
    }

    /// `/diff` 的未提交改动（tui-manage.md §4，L29）：执行环境里 git 的原始输出。
    async fn uncommitted_diff(
        &self,
        _workspace: &crate::env::WorkspaceRef,
    ) -> Result<crate::env_git::GitDiff, KernelError> {
        Err(KernelError::Unsupported {
            what: "uncommitted diff".to_owned(),
        })
    }

    /// `/export <文件名>`（tui-manage.md §3，L29）：经执行环境写文件，返回写入的绝对路径。
    async fn write_export(&self, _file: crate::manage::ExportFile) -> Result<String, KernelError> {
        Err(KernelError::Unsupported {
            what: "exporting the conversation".to_owned(),
        })
    }

    /// `/permissions` 的规则列表（tui-manage.md §1.1，L29）：规则快照、本机项目规则集（现读）与会话规则。
    async fn permission_rules(
        &self,
        _query: crate::permission::PermissionRulesQuery,
    ) -> Result<Vec<crate::permission::SourcedRule>, KernelError> {
        Err(KernelError::Unsupported {
            what: "permission rules".to_owned(),
        })
    }

    /// `/permissions` 的修改（tui-manage.md §1.1）：落库后换上新的规则快照，返回修改后的列表。
    async fn change_permission_rules(
        &self,
        _change: crate::permission::PermissionRulesChange,
    ) -> Result<Vec<crate::permission::SourcedRule>, KernelError> {
        Err(KernelError::Unsupported {
            what: "changing permission rules".to_owned(),
        })
    }

    /// `/usage` 的 API 时长（docs/specs/rust-cli/usage.md §4）：从存储的用量表查。默认 `Unsupported`。
    async fn session_metering(
        &self,
        _session: &SessionId,
    ) -> Result<crate::metering::SessionMetering, KernelError> {
        Err(KernelError::Unsupported {
            what: "session metering".to_owned(),
        })
    }

    /// footer 的请求统计（TPS 与缓存命中率，docs/specs/rust-cli/tui-display.md §2.6，修复线 F27）：从存储的用量表查。
    /// 默认 `Unsupported`。
    async fn request_stats(
        &self,
        _session: &SessionId,
    ) -> Result<crate::metering::RequestStats, KernelError> {
        Err(KernelError::Unsupported {
            what: "request stats".to_owned(),
        })
    }

    /// 活动统计（`/stats`，usage.md §5）：今天与时区偏移取自内核的时钟，聚合在存储。默认 `Unsupported`。
    async fn activity(
        &self,
        _range: crate::metering::ActivityRange,
    ) -> Result<crate::metering::ActivityStats, KernelError> {
        Err(KernelError::Unsupported {
            what: "activity stats".to_owned(),
        })
    }

    /// ← 项目页与 `/resume` 页的会话（修复线 F29，tui-panels.md §2.1）：存储的查询加本进程里打开着的会话的
    /// 实时状态与目录的分支。默认 `Unsupported`。
    async fn project_sessions(
        &self,
        _query: crate::store::SessionQuery,
    ) -> Result<crate::panels::ProjectSessions, KernelError> {
        Err(KernelError::Unsupported {
            what: "project sessions".to_owned(),
        })
    }

    /// 给会话改名（F29，tui-manage.md §10.6）：打开着的经它的 actor（`Command::Rename`），否则直接写存储。
    async fn rename_session(
        &self,
        _session: &SessionId,
        _title: String,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "renaming sessions".to_owned(),
        })
    }

    /// 关闭一个**已经打开**的会话（没有打开时 `Ok(false)`）：SessionEnd、后台收尾与关闭 actor 都走
    /// [`SessionHandle::close`] 同一条路。
    ///
    /// 删除路径要它：协议层的 Live 只在有订阅者时存在，归档任务在设置页删除时 Live 往往已经撤了，
    /// 但内核会话表里的 actor 还开着——只按 Live 判断能否关闭，`delete_session` 会一直拒绝
    /// （`The session is open in this window.`，2026-11-09 真机：归档管理里 5 个会话全删不掉）。
    async fn close_open_session(&self, _session: &SessionId) -> Result<bool, KernelError> {
        Ok(false)
    }

    /// 删除会话（F29，tui-manage.md §10.6）：打开着的拒绝（`Failed`），否则存储软删除。
    async fn delete_session(&self, _session: &SessionId) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "deleting sessions".to_owned(),
        })
    }

    /// 测量会话数据（`v4/storage/sessionData/measure`，上游项目彻底删除的数据用量）。只读：
    /// 不打开会话、不启动 actor、不改任何事实。缺省 `Unsupported`，协议层回标准错误。
    async fn measure_session_data(
        &self,
        _params: crate::session_data::SessionDataParams,
    ) -> Result<crate::session_data::SessionDataMeasure, KernelError> {
        Err(KernelError::Unsupported {
            what: "session data measurement".to_owned(),
        })
    }

    /// 彻底删除会话数据（`v4/storage/sessionData/purge`）：运行中/被引用的会话整棵保留；
    /// 其余先删文件再删行，幂等。缺省 `Unsupported`，协议层回标准错误。
    async fn purge_session_data(
        &self,
        _params: crate::session_data::SessionDataParams,
    ) -> Result<crate::session_data::SessionDataPurge, KernelError> {
        Err(KernelError::Unsupported {
            what: "session data purge".to_owned(),
        })
    }

    /// 归档会话的永久删除预检（`v4/storage/sessionData/deletionPreview`）：只读库、列文件、问打开着的会话在不在用。
    /// 缺省 `Unsupported`，协议层回标准错误。
    async fn deletion_preview(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
    ) -> Result<crate::deletion::DeletionPreview, KernelError> {
        Err(KernelError::Unsupported {
            what: "session deletion preview".to_owned(),
        })
    }

    /// 执行归档会话的永久删除（`v4/storage/sessionData/deletionExecute`）：占住会话、再预检、写删除凭据、删文件、删行。
    /// `operation` 写进凭据的 `operation_id`。缺省 `Unsupported`，协议层回标准错误。
    async fn delete_permanently(
        &self,
        _session: &SessionId,
        _workspace: &WorkspaceRef,
        _revision: &str,
        _operation: &str,
    ) -> Result<crate::deletion::DeletionResult, KernelError> {
        Err(KernelError::Unsupported {
            what: "permanent session deletion".to_owned(),
        })
    }

    /// 会话的只读快照（F29，`/resume` 页的预览与全屏对话）：打开着的问它的 actor，否则从存储冷加载；不打开会话、
    /// 不启动 actor、不跑 SessionStart。
    async fn session_snapshot(&self, _session: &SessionId) -> Result<SessionView, KernelError> {
        Err(KernelError::Unsupported {
            what: "session snapshots".to_owned(),
        })
    }

    /// `sessions-index/reconcile` 的单条事实：与 [`Self::session_snapshot`] 不同，**软删除的会话也要读出来**
    /// 并带 `deleted: true`（Host 靠它把 tasks-index 的行落墓碑）。缺省没有这份读面。
    async fn session_index_fact(
        &self,
        _session: &SessionId,
    ) -> Result<Option<crate::store::SessionIndexFact>, KernelError> {
        Ok(None)
    }

    /// 会话里每条消息的持久时间（旧协议快照的时间戳）。缺省 `Unsupported`，调用方回退到会话
    /// 创建时间；node-store 从 `message` 行的 `time_created/time_updated` 读出。
    async fn session_message_times(
        &self,
        _session: &SessionId,
    ) -> Result<HashMap<MessageId, MessageTime>, KernelError> {
        Err(KernelError::Unsupported {
            what: "message timestamps".to_owned(),
        })
    }

    /// 设置会话级工具清单（NIBI `createSession.toolAllowlist/toolDenylist`）：判决链与工具注册表
    /// 都按它过滤。缺省 `Unsupported`，调用方必须 fail-closed，不能继续用未限制的工具面。
    async fn set_session_tool_policy(
        &self,
        _session: &SessionId,
        _policy: ToolPolicy,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "session tool policies".to_owned(),
        })
    }

    /// 会话可用的工具、agent 与 skill（`-p` 的 stream-json 写 `system/init`，docs/specs/rust-cli/headless.md §3.3，
    /// 修复线 F39）：只读。默认 `Unsupported`。
    async fn session_catalog(
        &self,
        _query: crate::catalog::CatalogQuery,
    ) -> Result<crate::catalog::SessionCatalog, KernelError> {
        Err(KernelError::Unsupported {
            what: "session catalog".to_owned(),
        })
    }

    /// 给会话投一条后台通知（`Agents::notify` 的 `task-notification` 同一条路，空闲时开 model-only
    /// 的通知轮）：工作流 run 的终态通知从这里进父会话（升级提示同路，runtime 组装时接上通知中心）。
    /// 缺省没有通知中心（TUI / `-p` 不经这里）。
    fn workflow_notices(&self) -> Option<std::sync::Arc<dyn crate::workflow::WorkflowNotices>> {
        None
    }

    /// 「run 还欠着决定、主代理闲着」提醒钟的会话侧边（[`crate::workflow::WorkflowBlockedEdges`]，
    /// docs/dynamic-workflow/transcript-and-notifications.md「Reminding an idle main agent」）：
    /// 会话 actor 在忙闲转换处调用，引擎客户端把 run 的开集事件经这里转发给父会话的钟。
    /// 缺省没有（TUI / `-p` 不经这里）。
    fn workflow_blocked(&self) -> Option<std::sync::Arc<dyn crate::workflow::WorkflowBlockedEdges>> {
        None
    }

    /// 把 DWF 引擎的归属事实写进父会话的事件流（`v4/telemetry/event` 的 `workflow.lifecycle`
    /// 事实来源）：`actor-created` → `actor-spawned`，`run-settled` → `run-settled`。会话不在本进程
    /// （已关闭）或入口没有会话事件流时返回 false，调用方只记日志。
    fn note_workflow_lifecycle(&self, _session: &SessionId, _fact: WorkflowLifecycleFact) -> bool {
        false
    }

    /// 把 DWF 引擎的一条进度事件写进父会话的事件流（快照 `workflowRuns` 的实时来源）。会话不在
    /// 本进程（已关闭）或入口没有会话事件流时返回 false，调用方只记日志。
    fn note_workflow_run_progress(
        &self,
        _session: &SessionId,
        _progress: crate::workflow::WorkflowRunProgress,
    ) -> bool {
        false
    }

    /// GUI 中枢的已保存工作流读面（`workflows/list` / `workflows/get`）：frontmatter 解析器在
    /// sidecar 的 @nibi/core，没接 sidecar 的入口回 `Unsupported`（协议层按空页 / not_found 降级）。
    async fn hub_list_saved_workflows(
        &self,
        _workspace_path: &str,
        _scope: &str,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow listing".to_owned(),
        })
    }

    async fn hub_get_saved_workflow(
        &self,
        _workspace_path: &str,
        _name: &str,
        _scope: &str,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow lookup".to_owned(),
        })
    }

    /// GUI 中枢的已保存工作流写面（`workflows/save` / `updateMeta` / `delete` / `move`）：
    /// 序列化器与编译检查在 sidecar，没接 sidecar 的入口**没有降级**——写面没有「照旧空页」
    /// 的诚实形状（假装删除了一个看不见的文件、或写一个解析不了的文件都是谎），缺省 `Unsupported`
    /// 由 runtime 层升为明确失败。
    async fn hub_save_workflow_from_run(
        &self,
        _workspace_path: &str,
        _run_id: &str,
        _name: &str,
        _meta: serde_json::Value,
        _scope: &str,
        _overwrite: bool,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saving workflows from runs".to_owned(),
        })
    }

    async fn hub_update_saved_workflow_meta(
        &self,
        _workspace_path: &str,
        _name: &str,
        _meta: serde_json::Value,
        _scope: &str,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow meta updates".to_owned(),
        })
    }

    async fn hub_delete_saved_workflow(
        &self,
        _workspace_path: &str,
        _name: &str,
        _scope: &str,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow deletion".to_owned(),
        })
    }

    async fn hub_move_saved_workflow(
        &self,
        _workspace_path: &str,
        _name: &str,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow moves".to_owned(),
        })
    }

    /// `workflows/forRun`（完成卡的推导判定）：候选与脚本比对都要 sidecar 的 frontmatter
    /// 解析器。没接 sidecar 的入口回 `Unsupported`，runtime 层按「run 记录缺席」的原形降级
    /// （Node 自己查不到 run 时回的就是空对象）。
    async fn hub_find_saved_workflow_for_run(
        &self,
        _workspace_path: &str,
        _run_id: &str,
        _candidates: serde_json::Value,
    ) -> Result<serde_json::Value, KernelError> {
        Err(KernelError::Unsupported {
            what: "saved workflow lookup for a run".to_owned(),
        })
    }

    /// `workflows/runs`（NIBI 协议中枢）：运行历史的一页（journal 直读，**跨会话**）。
    /// 不支持的入口回 `Unsupported`——协议层按 Node 的 journal 缺席同规回空页。
    async fn workflow_runs_page(
        &self,
        _cwd: Option<String>,
        _name: Option<String>,
        _limit: usize,
    ) -> Result<Vec<crate::workflow::WorkflowRunPageRow>, KernelError> {
        Err(KernelError::Unsupported {
            what: "workflow runs page".to_owned(),
        })
    }

    /// 旧会话的询问（docs/specs/rust-cli/agents.md §4.1.2，工作线 F72）：先给出还没回答的，再给出之后的变化。缺省
    /// 没有（流不结束）。
    fn detached_asks(&self) -> BoxStream<'static, crate::interaction::DetachedEvent> {
        futures_util::stream::pending().boxed()
    }

    /// 回答旧会话的询问（回答的形状同 [`Command::ResolveInteraction`]）。缺省 `Unsupported`。
    async fn resolve_detached(
        &self,
        _interaction: &InteractionId,
        _answer: Value,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "answering questions of closed sessions".to_owned(),
        })
    }

    /// 写一条前端记录（缺口 G2，docs/specs/rust-cli/app-protocol.md §5.2）：内核不解释它，经存储端口原样落库（同 key
    /// 覆盖）；会话不存在时 `NotFound`。缺省 `Unsupported`。
    async fn put_session_record(
        &self,
        _session: &SessionId,
        _record: crate::store::FrontendRecord,
    ) -> Result<(), KernelError> {
        Err(KernelError::Unsupported {
            what: "frontend records".to_owned(),
        })
    }

    /// 这个会话里某一种前端记录，按写入顺序（缺口 G2）。缺省没有。
    async fn session_records(
        &self,
        _session: &SessionId,
        _kind: &str,
    ) -> Result<Vec<crate::store::FrontendRecord>, KernelError> {
        Ok(Vec::new())
    }

    /// 工作区的会话（与 [`Kernel::list_sessions`] 同一个来源），合并本进程里打开着的会话的实时状态
    /// （← 面板，tui-panels.md §2.1，L30）。默认没有实时状态。
    async fn workspace_sessions(
        &self,
        filter: SessionFilter,
    ) -> Result<Vec<crate::panels::WorkspaceSession>, KernelError> {
        Ok(self
            .list_sessions(filter)
            .await?
            .into_iter()
            .map(|summary| crate::panels::WorkspaceSession {
                summary,
                activity: None,
                last_reply: None,
            })
            .collect())
    }
}
