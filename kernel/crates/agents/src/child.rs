//! 子循环的输出端：消息与意图提交到子会话（提交屏障：存储成功后才返回），进度转给父工具调用，
//! 交互转给父会话：前台经父工具调用，后台经父会话的会话级入口（交互界面里，docs/specs/rust-cli/agents.md
//! §4.1.1）；没有入口的后台子代理（`-p`）按“没有人能回答”处理。

use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use nibi_kernel_api::checkpoint::PendingCheckpoints;
use nibi_kernel_api::clock::Ids;
use nibi_kernel_api::ids::{AgentId, MessageId, OperationId, OwnerEpoch, SessionId, ToolUseId};
use nibi_kernel_api::message::{AssistantMessage, ContentBlock, Message};
use nibi_kernel_api::orchestration::{
    Absorbed, InteractionAnswer, InteractionRequest, Interactions, OrchestrationError,
    PermissionAnswer, PlanApprovalAnswer, QueryEvent, QuestionAnswer, RunSink,
};
use nibi_kernel_api::store::{Fact, FactBatch, SessionStore, StoreError, TurnAnchor};
use nibi_kernel_api::tool::ToolProgress;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::doing::Doing;
use crate::live::{Live, Mail};

/// 子代理输入在会话记录上的合成来源（Node `SyntheticUserMessageSource` 的 `subagent`）。
const SUBAGENT_SOURCE: &str = "subagent";

pub(crate) type ReclassifyFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
pub(crate) type ReclassifyAskFn<'a> = dyn Fn(&ToolUseId) -> ReclassifyFuture + Send + Sync + 'a;

/// 父会话的会话级询问入口（`Interactions::lasting`）：后台子代理在父回合结束之后经它询问。子代理的条目要能复制、
/// 打印，所以包一层。
#[derive(Clone)]
pub(crate) struct Asks(pub(crate) Arc<dyn Interactions>);

impl std::fmt::Debug for Asks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Asks")
    }
}

/// 前台子代理的父工具调用：进度与交互都交给它。可克隆（认领时从 sink 整份摘除）。
#[derive(Clone)]
pub(crate) struct Parent {
    pub(crate) session: SessionId,
    pub(crate) interactions: Arc<dyn Interactions>,
    /// 父工具调用的进度通道：执行管线的进度转发以通道关闭为完成边界；认领后收走发端。
    pub(crate) progress: Arc<Mutex<Option<mpsc::Sender<ToolProgress>>>>,
}

#[derive(Default)]
struct Record {
    last: Option<AssistantMessage>,
    tool_uses: usize,
    /// 已结束、结果还没提交的工具带出的 checkpoint（与会话 actor 同一份规则）。
    checkpoints: PendingCheckpoints,
}

pub(crate) struct ChildSink {
    pub(crate) store: Arc<dyn SessionStore>,
    pub(crate) ids: Arc<dyn Ids>,
    pub(crate) live: Arc<Live>,
    pub(crate) agent: AgentId,
    pub(crate) session: SessionId,
    /// 这次运行开头的 user 消息：子会话里写文件的 checkpoint 挂在它上面（Node `messageId`）。
    prompt: MessageId,
    /// None：后台子代理。认领后摘除（Mutex）：前台与后台的收尾不同路（agents.md §4.1.1）。
    parent: Mutex<Option<Parent>>,
    /// 后台子代理询问用的父会话入口；没有时（`-p`）不询问。
    asks: Option<Asks>,
    /// 写进询问的子代理名字（agent 类型）。
    name: String,
    record: Mutex<Record>,
    /// 子会话的当前轮：随每个批次交给存储（node-store.md §4，修复线 F6）。
    turn: Mutex<Option<TurnAnchor>>,
    /// 子代理里的 Monitor 交给 agents（agents.md §5.3，工作线 F83）；没有时（测试）不支持。
    core: Option<Arc<crate::Core>>,
    /// 子代理的执行状态（基础权限模式 + plan 开关）：主循环组装工具上下文时读它，判决链据此在 plan
    /// 开着时仍认出基础模式（修复线 A1/A2）。None：测试夹具不持有，主循环用请求里的模式。
    execution: Option<nibi_kernel_api::permission::ExecutionState>,
}

impl ChildSink {
    pub(crate) fn new(
        store: Arc<dyn SessionStore>,
        ids: Arc<dyn Ids>,
        live: Arc<Live>,
        agent: AgentId,
        session: SessionId,
        prompt: MessageId,
        parent: Option<Parent>,
    ) -> Self {
        Self {
            store,
            ids,
            live,
            agent,
            session,
            prompt,
            parent: Mutex::new(parent),
            asks: None,
            name: String::new(),
            record: Mutex::default(),
            turn: Mutex::default(),
            core: None,
            execution: None,
        }
    }

    /// 子代理的执行状态（`spawn::drive` 给出：判决链在 plan 开着时也要认出基础模式）。
    pub(crate) fn with_execution(
        self,
        execution: nibi_kernel_api::permission::ExecutionState,
    ) -> Self {
        Self {
            execution: Some(execution),
            ..self
        }
    }

    /// 子代理里的 Monitor 经 agents 起转发任务（`spawn::drive` 给出）。
    pub(crate) fn with_core(self, core: Arc<crate::Core>) -> Self {
        Self {
            core: Some(core),
            ..self
        }
    }

    /// 这次运行开头时子会话的当前轮（`spawn::create` / `resume` 提交输入时给出）。
    pub(crate) fn with_turn(self, turn: Option<TurnAnchor>) -> Self {
        Self {
            turn: Mutex::new(turn),
            ..self
        }
    }

    /// 写进询问的名字与后台询问的入口（`spawn::drive` 按子代理的条目给出）。
    pub(crate) fn asking(self, name: &str, asks: Option<Asks>) -> Self {
        Self {
            name: name.to_owned(),
            asks,
            ..self
        }
    }

    /// 询问要交给谁：前台是父工具调用，后台是父会话的入口；都没有时为 None。
    fn asker(&self) -> Option<(SessionId, Arc<dyn Interactions>)> {
        match self.parent() {
            Some(parent) => Some((parent.session.clone(), parent.interactions.clone())),
            None => self
                .asks
                .as_ref()
                .map(|asks| (self.session.clone(), asks.0.clone())),
        }
    }

    /// 抢占认领（前台转后台，agents.md §4.1.1）：摘除父工具调用面。
    ///
    /// 输出端（`interactions`）不放手，父回合的收尾边界（`RunSink` 全部引用释放）就永远不到——
    /// 父回合卡在收尾、提升的输入开不了轮；进度通道同样收走（管线以通道关闭为完成边界）。
    /// 之后再没有父工具调用的收尾步骤（PostToolUse、checkpoint 都属于已交回 async_launched 的
    /// 那次调用），摘除不影响子代理的落库。
    ///
    /// 等审批的子代理同样转后台：它挂在父回合上的审批（`asked_by` 是子代理名的，agents.md
    /// §4.1.1 的同一判据）改挂到会话级——回合收尾的 `cancel_turn_asks` 只清回合级，这条询问
    /// 留着，用户批准或拒绝后子代理继续（上游：审批请求属于 child，不随父轮关闭）。
    pub(crate) async fn claim(&self, request_reclassification: &ReclassifyAskFn<'_>) {
        let Some(parent) = self.parent() else {
            return;
        };
        *self
            .parent
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        parent
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        for tool_use in parent
            .interactions
            .turn_asks_by_agent(&parent.session, &self.name)
            .await
        {
            request_reclassification(&tool_use).await;
        }
    }

    /// 认领后的父工具调用面（None：已是后台）。
    fn parent(&self) -> Option<Parent> {
        self.parent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn record(&self) -> std::sync::MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 本次运行最后一条 assistant 消息与 tool_use 块数。
    pub(crate) fn outcome(&self) -> (Option<AssistantMessage>, usize) {
        let record = self.record();
        (record.last.clone(), record.tool_uses)
    }

    pub(crate) async fn commit(&self, facts: Vec<Fact>) -> Result<(), StoreError> {
        // 当前轮随批次给出，存储不再逐行从库里推导（修复线 F6，审查 R5-3）；提交成功后才记下。
        let current = self
            .turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let turn = TurnAnchor::after(current.as_ref(), &facts, || self.ids.turn());
        let batch = FactBatch {
            owner_epoch: OwnerEpoch::LOCAL,
            command: None,
            facts,
            turn: turn.clone(),
        };
        self.store.commit(&self.session, batch).await?;
        *self.turn.lock().unwrap_or_else(PoisonError::into_inner) = turn;
        Ok(())
    }
}

/// 经父会话询问的这段时间：开始时记一次等待，结束（含被取消、future 被丢弃）时复原。等权限审批的
/// 那一次另记在活动里（后台无进展提醒在此期间不提醒，审批结束从那一刻重新计时）。
struct Waiting<'a> {
    live: &'a Live,
    agent: &'a AgentId,
    permission: Option<ToolUseId>,
}

impl<'a> Waiting<'a> {
    fn start(live: &'a Live, agent: &'a AgentId, permission: Option<ToolUseId>) -> Self {
        live.waiting(agent, true);
        if let Some(tool_use) = &permission {
            live.permission_started(agent, tool_use);
        }
        Self {
            live,
            agent,
            permission,
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(tool_use) = &self.permission {
            self.live.permission_ended(self.agent, tool_use);
        }
        self.live.waiting(self.agent, false);
    }
}

/// 没有入口的后台子代理（`-p`）的交互没有人回答：权限按“不能询问”（`NoPrompts`，管线给拒绝的文字，agents.md
/// §4.1.1），提问按不回答，计划审批按继续计划。
fn unanswered(request: &InteractionRequest) -> Value {
    let answer = match request {
        InteractionRequest::Permission { .. } => serde_json::to_value(PermissionAnswer::NoPrompts),
        InteractionRequest::Question { .. } => serde_json::to_value(QuestionAnswer::Declined),
        InteractionRequest::PlanApproval { .. } => {
            serde_json::to_value(PlanApprovalAnswer::KeepPlanning { feedback: None })
        }
    };
    answer.unwrap_or(Value::Null)
}

#[async_trait]
impl Interactions for ChildSink {
    async fn ask(
        &self,
        _session: &SessionId,
        request: InteractionRequest,
    ) -> Result<InteractionAnswer, OrchestrationError> {
        let Some((session, asker)) = self.asker() else {
            return Ok(InteractionAnswer {
                interaction: self.ids.interaction(),
                answer: unanswered(&request),
            });
        };
        // 修复线 F67：以前后台子代理一律按没人回答处理，交互界面里也不询问；现在经父会话的会话级入口询问，
        // 界面在标题后标出发起询问的子代理（最里层写入，外层转发时不改）。
        let request = match request {
            InteractionRequest::Permission {
                tool_use,
                tool,
                input,
                message,
                suggestions,
                asked_by: None,
                machine,
            } => InteractionRequest::Permission {
                machine,
                tool_use,
                tool,
                input,
                message,
                suggestions,
                asked_by: Some(self.name.clone()),
            },
            other => other,
        };
        // 等用户回答期间列表显示 ` · waiting`（tui-panels.md §1.1）；被取消时 guard 复原。等权限审批的那
        // 一次另记在活动里：审批期间无进展钟不提醒，审批结束从那一刻重新计时。
        let permission = match &request {
            InteractionRequest::Permission { tool_use, .. } => Some(tool_use.clone()),
            _ => None,
        };
        let _waiting = Waiting::start(&self.live, &self.agent, permission);
        asker.ask(&session, request).await
    }

    /// 询问转给父会话，撤回也转过去（没有入口的后台子代理的询问当场按没人回答处理，没有可撤回的）。
    async fn cancel_ask(
        &self,
        _session: &SessionId,
        tool_use: &nibi_kernel_api::ids::ToolUseId,
    ) {
        if let Some((session, asker)) = self.asker() {
            asker.cancel_ask(&session, tool_use).await;
        }
    }

    /// 子代理里的 Monitor：状态与送达在 agents（agents.md §5.3，工作线 F83）。
    async fn arm_monitor(
        &self,
        _session: &SessionId,
        monitor: nibi_kernel_api::monitor::MonitorArmed,
    ) -> Result<(), OrchestrationError> {
        match &self.core {
            Some(core) => crate::monitors::arm(core, &self.agent, monitor),
            None => Err(OrchestrationError::Unsupported {
                what: "monitors".to_owned(),
            }),
        }
    }

    /// 子代理里再派生的后台子代理也经最外层会话的入口询问：前台转给父工具调用，后台就是自己的入口。
    fn lasting(&self, _session: &SessionId) -> Option<Arc<dyn Interactions>> {
        match self.parent() {
            Some(parent) => parent.interactions.lasting(&parent.session),
            None => self.asks.as_ref().map(|asks| asks.0.clone()),
        }
    }

    /// 前台子代理的会话级状态（定时任务、worktree）记在父会话名下（docs/specs/rust-cli/tools-more.md
    /// §10.2）；后台子代理没有父调用，是它自己。
    async fn owner_session(&self, session: &SessionId) -> SessionId {
        match self.parent() {
            Some(parent) => parent.interactions.owner_session(&parent.session).await,
            None => session.clone(),
        }
    }

    /// 前台子代理改的是父会话的工作目录（工作目录是进程级的，tools-more.md §11.4）。
    async fn set_workspace(
        &self,
        _session: &SessionId,
        root: nibi_kernel_api::env::EnvPath,
    ) -> Result<(), OrchestrationError> {
        match self.parent() {
            Some(parent) => {
                parent
                    .interactions
                    .set_workspace(&parent.session, root)
                    .await
            }
            None => Err(OrchestrationError::Unsupported {
                what: "changing the working directory from a background agent".to_owned(),
            }),
        }
    }

    /// 子代理的旁路请求跟随父会话当前的主模型（小模型槽位来自主循环模型，model.md §6.1）。
    async fn current_selection(
        &self,
        _session: &SessionId,
    ) -> Option<nibi_kernel_api::model::ModelSelection> {
        let parent = self.parent()?;
        parent.interactions.current_selection(&parent.session).await
    }

    /// 子代理看到父会话本轮的事实（定时任务执行轮的子代理同样不能自改任务）。
    async fn turn_facts(
        &self,
        _session: &SessionId,
    ) -> Option<nibi_kernel_api::automation::TurnFacts> {
        let parent = self.parent()?;
        parent.interactions.turn_facts(&parent.session).await
    }

    /// 子代理里的辅助补全用父会话的模型与辅助档；没有入口的
    /// 后台子代理（`-p`）没有辅助模型，调用方用本地结果。
    async fn auxiliary_text(
        &self,
        _session: &SessionId,
        request: nibi_kernel_api::auxiliary::AuxiliaryTextRequest,
    ) -> Result<Option<String>, OrchestrationError> {
        match self.asker() {
            Some((session, asker)) => asker.auxiliary_text(&session, request).await,
            None => Ok(None),
        }
    }
}

impl ChildSink {
    /// 一条消息、它的 checkpoint 与计量在一个事务里（`usage` 排在最后，usage.md §2.5）。`speed` 是这条回复所属的完成的
    /// 子代理请求的输出速度（F112），提交成功后与版本一起记进 `Live`。
    async fn commit_with(
        &self,
        message: Message,
        usage: Vec<Fact>,
        speed: Option<nibi_kernel_api::metering::OutputSpeed>,
    ) -> Result<(), StoreError> {
        // 工具结果与它的 checkpoint 在一个事务里提交（session-lifecycle.md §4.2）。子代理的提交不经
        // 会话 actor，所以在这里按同一份规则配对；以前这里不配对，子会话里的写入没有 checkpoint。
        let settled = self
            .record()
            .checkpoints
            .settle(&message, &self.prompt, self.ids.as_ref());
        let mut facts = vec![Fact::MessageAppended {
            message: message.clone(),
        }];
        facts.extend(
            settled
                .into_iter()
                .map(|(checkpoint, _)| Fact::CheckpointCreated { checkpoint }),
        );
        facts.extend(usage);
        self.commit(facts).await?;
        // 提交之后才加版本：只读查看看到新版本时去取，存储里一定已有这条消息（tui-panels.md §1.4）。
        self.live.committed(&self.agent, speed);
        if let Message::Assistant(assistant) = message {
            let mut record = self.record();
            record.tool_uses += assistant
                .content
                .iter()
                .filter(|block| matches!(block, ContentBlock::ToolUse { .. }))
                .count();
            record.last = Some(assistant);
        }
        Ok(())
    }
}

#[async_trait]
impl RunSink for ChildSink {
    async fn commit_message(&self, message: Message) -> Result<(), StoreError> {
        self.commit_with(message, Vec::new(), None).await
    }

    /// 子代理的执行状态由父会话的 `ToolUseContext.execution` 派生（`spawn::execution`）：工具上下文与
    /// 判决链拿到的 `mode` / `execution` 是同一个快照，plan 开着时也分得出基础模式（修复线 A1/A2）。
    async fn current_execution(
        &self,
    ) -> Option<nibi_kernel_api::permission::ExecutionState> {
        self.execution
    }

    /// 子代理的请求与工具调用写在子会话（Node `query_source = subagent`，usage.md §2.1）。完成的子代理请求另把输出速度
    /// 记进 `Live`（F112，查看时 footer 的 TPS）；失败、中断的请求与子循环里的压缩、旁路请求不记。
    async fn commit_metered(
        &self,
        message: Option<Message>,
        metered: nibi_kernel_api::metering::Metered,
    ) -> Result<(), StoreError> {
        let (fact, speed) = match metered {
            nibi_kernel_api::metering::Metered::Model(call) => {
                let speed = matches!(
                    call.source,
                    nibi_kernel_api::model::QuerySource::Subagent(_)
                )
                .then(|| nibi_kernel_api::metering::OutputSpeed::of(&call))
                .flatten();
                (Fact::ModelCalled { call }, speed)
            }
            nibi_kernel_api::metering::Metered::Tool(call) => (Fact::ToolCalled { call }, None),
        };
        match message {
            Some(message) => self.commit_with(message, vec![fact], speed).await,
            None => self.commit(vec![fact]).await,
        }
    }

    async fn commit_intent(
        &self,
        operation: OperationId,
        fingerprint: String,
    ) -> Result<(), StoreError> {
        self.commit(vec![Fact::OperationIntent {
            operation,
            fingerprint,
        }])
        .await
    }

    async fn emit(&self, event: QueryEvent) -> bool {
        // `ToolFinished` 先于工具结果的提交到达（同一个任务里按顺序调用）：记下 checkpoint。
        if let QueryEvent::ToolFinished { tool_use, output } = &event {
            self.record().checkpoints.note(tool_use, output);
        }
        // 列表行的当前活动（前台与后台都记，L35，stall-visibility.md §4.3）。
        if let Some(doing) = Doing::after(&event) {
            self.live.doing(&self.agent, doing);
        }
        // 后台无进展提醒的进展与在途工具（stall.rs）：同一条事件路径折进条目，不另起总线。
        self.live.note_event(&self.agent, &event);
        // 进度只给 UI：通道满了就丢，不拖慢子循环；认领后收走（通道关闭，父调用收尾）。
        if let Some(parent) = self.parent()
            && let Some(progress) = parent.progress.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        {
            let data = json!({ "agentId": self.agent, "event": event });
            let _ = progress.try_send(ToolProgress { data });
        }
        true
    }

    async fn take_steering(&self) -> Vec<String> {
        self.live.take_mailbox(&self.agent)
    }

    /// 文本轮收口：收到 coordinator 的中途消息（`Mail::Message`）就并入并继续本轮
    /// （Node 的 active-loop 只被 guide 输入拉长回合）；只有通知时不继续，留给回合结束后的处理。
    async fn take_absorbed_at_text_end(&self) -> Option<Vec<Absorbed>> {
        if !self.live.has_steering(&self.agent) {
            return None;
        }
        Some(self.take_absorbed().await)
    }

    /// 工具边界并入的插话与通知，按到达顺序（L18）：插话是 coordinator 的中途消息
    /// （`The coordinator sent a message while you were working:` 写法，Node `coordinator_steer`），
    /// 通知是后台终态通知或子代理自己的 coordinator 回复（`subagent_message`）。
    async fn take_absorbed(&self) -> Vec<Absorbed> {
        use nibi_kernel_api::agents::AgentNoticeKind;

        self.live
            .take_absorbed_mail(&self.agent)
            .into_iter()
            .map(|mail| match mail {
                Mail::Message(text) => Absorbed::Coordinator {
                    text: nibi_kernel_prompts::texts::render(
                        nibi_kernel_prompts::agents::stranded_message(),
                        &[("message", &text)],
                    ),
                    source: SUBAGENT_SOURCE.to_owned(),
                },
                Mail::Notice(notice) => match notice.kind {
                    AgentNoticeKind::TaskNotification => Absorbed::Notice {
                        text: nibi_kernel_prompts::agents::notification_wrap(&notice.envelope),
                        source: nibi_kernel_api::message::TASK_NOTIFICATION_SOURCE.to_owned(),
                        // 子代理这一层没有工作流 run 的关联键（与 Hub 的普通通知同形）。
                        origin_meta: None,
                    },
                    AgentNoticeKind::SubagentMessage => Absorbed::Notice {
                        text: nibi_kernel_prompts::peers::wrap(&notice.envelope, true),
                        source: nibi_kernel_api::message::SUBAGENT_MESSAGE_SOURCE.to_owned(),
                        origin_meta: None,
                    },
                },
            })
            .collect()
    }

    /// 子代理的缺省机器（R3，remote-exec.md §20.6）：派生时 Agent 的 `machine`。
    async fn default_machine(&self) -> Option<String> {
        self.live.get(&self.agent).and_then(|agent| agent.machine)
    }

    /// 它派生的后台子代理的通知（agents.md §5.1）：全文，在工具边界作为 `task-notification` 并入。
    async fn take_notices(&self) -> Vec<String> {
        self.live
            .take_notices(&self.agent)
            .into_iter()
            .map(|notice| nibi_kernel_prompts::agents::notification_wrap(&notice.envelope))
            .collect()
    }
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "child_owner_tests.rs"]
mod owner_tests;

#[cfg(test)]
#[path = "child_ask_tests.rs"]
mod ask_tests;
