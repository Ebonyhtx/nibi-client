//! 会话 actor 给主循环的输出端（[`RunSink`]）：每个请求经通道交给 actor，在 actor 里提交后
//! 才回复，所以提交顺序与 actor 内的状态变更顺序一致（会话状态只有 actor 一个写者）。

use std::sync::Arc;

use async_trait::async_trait;
use nibi_kernel_api::ids::{OperationId, SessionId, ToolUseId};
use nibi_kernel_api::message::{CompactTrigger, Message};
use nibi_kernel_api::model::ModelSelection;
use nibi_kernel_api::orchestration::{
    Absorbed, InteractionAnswer, InteractionRequest, Interactions, OrchestrationError, QueryEvent,
    RunSink,
};
use nibi_kernel_api::permission::PermissionMode;
use nibi_kernel_api::plan::PlanModeFlags;
use nibi_kernel_api::store::StoreError;
use tokio::sync::{mpsc, oneshot};

pub(crate) enum SinkRequest {
    Message {
        message: Message,
        reply: oneshot::Sender<Result<(), StoreError>>,
    },
    Intent {
        operation: OperationId,
        fingerprint: String,
        reply: oneshot::Sender<Result<(), StoreError>>,
    },
    Event(QueryEvent),
    Ask {
        request: InteractionRequest,
        reply: oneshot::Sender<Result<InteractionAnswer, OrchestrationError>>,
    },
    /// 工具被取消：撤回它还没回答的询问（与 `Ask` 走同一个通道，所以总排在它的 `Ask` 之后）。
    CancelAsk {
        tool_use: nibi_kernel_api::ids::ToolUseId,
    },
    /// 抢占认领的改挂清单（agents.md §4.1.1）：本回合挂起的、发起方是子代理的询问（`asked_by`
    /// 是子代理名的）。
    TurnAsksByAgent {
        asked_by: String,
        reply: oneshot::Sender<Vec<nibi_kernel_api::ids::ToolUseId>>,
    },
    /// 把一条回合级询问改挂会话级：等待方不动，回合收尾不再取消它（审批请求属于 child）。
    ReclassifyAsk {
        tool_use: nibi_kernel_api::ids::ToolUseId,
        reply: oneshot::Sender<()>,
    },
    /// 工具边界领取插话与通知（不出队，query.md §4.1、§5）。
    ClaimSteering {
        reply: oneshot::Sender<Option<crate::steering::Claimed>>,
    },
    /// 插话的结局：出队或留下。
    SettleSteering {
        fates: Vec<(nibi_kernel_api::ids::CommandId, crate::steering::Fate)>,
        reply: oneshot::Sender<()>,
    },
    /// 一条消息（可以没有）与它的计量一个事务（docs/specs/rust-cli/usage.md §2.5）。
    Metered {
        message: Option<Message>,
        metered: Box<nibi_kernel_api::metering::Metered>,
        reply: oneshot::Sender<Result<(), StoreError>>,
    },
    /// 一组消息一个事务（压缩的边界、摘要与附件）。
    Messages {
        messages: Vec<Message>,
        reply: oneshot::Sender<Result<(), StoreError>>,
    },
    /// 主循环开始压缩。
    CompactStarted(CompactTrigger),
    /// 工具请求修改权限模式（docs/specs/rust-cli/tools-more.md §2.3）。
    SetMode {
        mode: PermissionMode,
        reply: oneshot::Sender<Result<(), OrchestrationError>>,
    },
    /// PermissionRequest hook 的 `SetMode`（hooks.md §6.2）：`persist` 为真时（落本机）另记项目的持久模式。
    SetModeForHook {
        mode: PermissionMode,
        persist: bool,
        reply: oneshot::Sender<Result<(), OrchestrationError>>,
    },
    /// 工具请求打开或关掉 plan 开关（EnterPlanMode / ExitPlanMode，修复线 F20）。
    SetPlan {
        enabled: bool,
        reply: oneshot::Sender<Result<(), OrchestrationError>>,
    },
    /// 主循环读判决用的模式（plan 开时是 plan）。
    Mode {
        reply: oneshot::Sender<PermissionMode>,
    },
    /// 主循环组装工具上下文时读完整的执行状态（判决用的模式 + 基础权限模式 + plan 开关；修复线 A1）。
    Execution {
        reply: oneshot::Sender<nibi_kernel_api::permission::ExecutionState>,
    },
    /// 主循环组装上下文时读模式与计划模式的会话标志（同一个快照，context.md §13.4）。
    ModeAndPlanFlags {
        reply: oneshot::Sender<(PermissionMode, PlanModeFlags)>,
    },
    /// hook 给出的会话标题（UserPromptSubmit / SessionStart 的 `sessionTitle`）。
    Title(String),
    /// 工具请求修改工作目录（docs/specs/rust-cli/tools-more.md §11.4）。
    SetWorkspace {
        root: nibi_kernel_api::env::EnvPath,
        reply: oneshot::Sender<Result<(), OrchestrationError>>,
    },
    /// 主循环读当前的工作目录。
    Workspace {
        reply: oneshot::Sender<nibi_kernel_api::env::WorkspaceRef>,
    },
    /// 工具与 hook 读会话当前的主模型（小模型槽位的输入，docs/specs/rust-cli/model.md §6.1）。
    Selection {
        reply: oneshot::Sender<ModelSelection>,
    },
    /// 工具读本轮的 automationId / botDeliveryTarget（只在当前轮有效，不进会话配置）。
    TurnFacts {
        reply: oneshot::Sender<nibi_kernel_api::automation::TurnFacts>,
    },
    /// 主循环读这一轮的工具禁用名单（turn 级 toolDisallowlist，NIBI #21）：并入的插话会把它的
    /// 名单并进当前轮，所以每一步都读 actor 的现值，不用开轮时的快照。
    TurnToolDisallowlist {
        reply: oneshot::Sender<Vec<String>>,
    },
    /// fork 子代理读已提交的对话（修复线 L-A，agents.md §8.1.2）。
    Conversation {
        reply: oneshot::Sender<Vec<Message>>,
    },
    /// Monitor 工具起好的 monitor 交给 actor（工作线 F83，tools-more.md §19.6）。
    ArmMonitor {
        monitor: nibi_kernel_api::monitor::MonitorArmed,
        reply: oneshot::Sender<Result<(), OrchestrationError>>,
    },
    /// 主循环读会话的目标条件（docs/specs/rust-cli/goal.md §4）。
    Goal {
        reply: oneshot::Sender<Option<String>>,
    },
    /// 主循环报告目标的判定：actor 提交反馈与 `goal_status`，回复已提交的消息（goal.md §3）。
    GoalChecked {
        condition: String,
        verdict: nibi_kernel_api::hooks::StopVerdict,
        reply: oneshot::Sender<Result<Vec<Message>, StoreError>>,
    },
    /// 工具请求一次旁路辅助模型补全：选择与辅助档的 owner 是 actor。
    Auxiliary {
        request: nibi_kernel_api::auxiliary::AuxiliaryTextRequest,
        reply: oneshot::Sender<Result<Option<String>, OrchestrationError>>,
    },
    /// 主循环读当前可套用的 prompt 快照（K6；墓碑与没有快照都是 None）。
    PromptSnapshot {
        reply: oneshot::Sender<Option<nibi_kernel_api::prompt_snapshot::PromptSnapshot>>,
    },
    /// 主循环读会话钉住的模型可见输入（R09）。
    SessionPrompt {
        reply:
            oneshot::Sender<Option<std::sync::Arc<nibi_kernel_api::session_prompt::SessionPrompt>>>,
    },
    /// 主循环请求组装之后记录 system 快照（K6）：写入由 actor 完成，失败不阻断回合。
    RecordPromptSnapshot {
        selection: ModelSelection,
        system: Vec<nibi_kernel_api::model::SystemBlock>,
    },
}

pub(crate) struct ActorSink {
    pub(crate) sender: mpsc::Sender<SinkRequest>,
    /// 会话的请求通道（弱引用）：会话级的询问入口经它（`Interactions::lasting`），不让 actor 因此不退出。
    pub(crate) asks: mpsc::WeakSender<crate::actor::Request>,
    /// 会话自己的 ID 与会话关闭之后的询问入口（agents.md §4.1.2，工作线 F72）：会话级的询问入口带上它们。
    pub(crate) session: nibi_kernel_api::ids::SessionId,
    pub(crate) detached: Option<Arc<crate::detached::DetachedAsks>>,
}

fn closed() -> StoreError {
    StoreError::Storage {
        message: "the session is closed".to_owned(),
    }
}

impl ActorSink {
    /// 改标题（不等待提交结果：失败只记日志，不影响回合）。
    pub(crate) async fn title(&self, title: String) {
        let _ = self.sender.send(SinkRequest::Title(title)).await;
    }

    async fn call<T>(
        &self,
        request: impl FnOnce(oneshot::Sender<Result<T, StoreError>>) -> SinkRequest,
    ) -> Result<T, StoreError> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(request(reply))
            .await
            .map_err(|_| closed())?;
        answer.await.map_err(|_| closed())?
    }
}

#[async_trait]
impl Interactions for ActorSink {
    async fn ask(
        &self,
        _session: &SessionId,
        request: InteractionRequest,
    ) -> Result<InteractionAnswer, OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the interaction ended without an answer".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Ask { request, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    async fn cancel_ask(&self, _session: &SessionId, tool_use: &nibi_kernel_api::ids::ToolUseId) {
        let request = SinkRequest::CancelAsk {
            tool_use: tool_use.clone(),
        };
        // 回合已经结束（通道关了）时，回合收尾已经取消了全部待回答的交互。
        let _ = self.sender.send(request).await;
    }

    async fn set_mode(
        &self,
        _session: &SessionId,
        mode: PermissionMode,
    ) -> Result<(), OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::SetMode { mode, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    async fn set_plan(
        &self,
        _session: &SessionId,
        enabled: bool,
    ) -> Result<(), OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::SetPlan { enabled, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// PermissionRequest hook 的 `SetMode`：落本机的另记项目的持久模式（permission-updates.md §2.4）。
    async fn set_mode_for_hook(
        &self,
        _session: &SessionId,
        mode: PermissionMode,
        persist: bool,
    ) -> Result<(), OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::SetModeForHook {
                mode,
                persist,
                reply,
            })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    async fn set_workspace(
        &self,
        _session: &SessionId,
        root: nibi_kernel_api::env::EnvPath,
    ) -> Result<(), OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::SetWorkspace { root, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// monitor 的 owner 是会话 actor（工作线 F83）。
    async fn arm_monitor(
        &self,
        _session: &SessionId,
        monitor: nibi_kernel_api::monitor::MonitorArmed,
    ) -> Result<(), OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::ArmMonitor { monitor, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// 本轮事实的 owner 是会话 actor 的当前回合；没有回合时返回默认（空）。
    async fn turn_facts(
        &self,
        _session: &SessionId,
    ) -> Option<nibi_kernel_api::automation::TurnFacts> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::TurnFacts { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    /// 选择的 owner 是会话 actor：按请求时的值回答，不另存副本。
    async fn current_selection(&self, _session: &SessionId) -> Option<ModelSelection> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Selection { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    /// 辅助补全的 owner 是会话 actor（当前选择、辅助档与任务作用域都在它那里）。
    async fn auxiliary_text(
        &self,
        _session: &SessionId,
        request: nibi_kernel_api::auxiliary::AuxiliaryTextRequest,
    ) -> Result<Option<String>, OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Auxiliary { request, reply })
            .await
            .map_err(|_| gone())?;
        answer.await.map_err(|_| gone())?
    }

    /// 对话的 owner 是会话 actor：按请求时已提交的消息回答（fork 子代理继承它，修复线 L-A）。
    async fn conversation(&self, _session: &SessionId) -> Option<Vec<Message>> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Conversation { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    /// 会话级的询问入口（docs/specs/rust-cli/agents.md §4.1.1）：回合通道在回合结束时关闭，后台子代理在那之后仍要问。
    fn lasting(&self, _session: &SessionId) -> Option<Arc<dyn Interactions>> {
        Some(Arc::new(SessionAsks {
            requests: self.asks.clone(),
            session: self.session.clone(),
            detached: self.detached.clone(),
        }))
    }

    /// 抢占认领的改挂清单：本回合挂起的、发起方是子代理工具调用的询问。
    async fn turn_asks_by_agent(&self, _session: &SessionId, asked_by: &str) -> Vec<ToolUseId> {
        let (reply, answer) = oneshot::channel();
        let _ = self
            .sender
            .clone()
            .send(SinkRequest::TurnAsksByAgent {
                asked_by: asked_by.to_owned(),
                reply,
            })
            .await;
        answer.await.unwrap_or_default()
    }

    /// 把一条回合级询问改挂会话级：等待方不动，回合收尾不再取消它。
    async fn reclassify_ask(&self, _session: &SessionId, tool_use: &ToolUseId) {
        let (reply, answer) = oneshot::channel();
        let _ = self
            .sender
            .clone()
            .send(SinkRequest::ReclassifyAsk {
                tool_use: tool_use.clone(),
                reply,
            })
            .await;
        let _ = answer.await;
    }
}

/// 会话级的询问入口：询问经会话的请求通道交给 actor，登记为不属于回合的交互，只随会话关闭取消。actor 收不下时
/// （已经退出、正在关闭，或关闭时取消了这条询问）改走进程级的入口（agents.md §4.1.2）。
pub(crate) struct SessionAsks {
    pub(crate) requests: mpsc::WeakSender<crate::actor::Request>,
    pub(crate) session: SessionId,
    pub(crate) detached: Option<Arc<crate::detached::DetachedAsks>>,
}

impl SessionAsks {
    /// 交给会话 actor；actor 收不下（发不出去或回复被丢下）时为 None。
    async fn to_actor(
        &self,
        request: InteractionRequest,
    ) -> Option<Result<InteractionAnswer, OrchestrationError>> {
        let (reply, answer) = oneshot::channel();
        // 只在发送时持有强引用：等回答的这段时间不拖住会话的请求通道。
        let requests = self.requests.upgrade()?;
        requests
            .send(crate::actor::Request::Ask { request, reply })
            .await
            .ok()?;
        drop(requests);
        answer.await.ok()
    }
}

#[async_trait]
impl Interactions for SessionAsks {
    async fn ask(
        &self,
        _session: &SessionId,
        request: InteractionRequest,
    ) -> Result<InteractionAnswer, OrchestrationError> {
        if let Some(answered) = self.to_actor(request.clone()).await {
            return answered;
        }
        // 修复（工作线 F72）：以前父会话关闭之后这里直接按会话已关闭失败，后台子代理按拒绝处理。
        match &self.detached {
            Some(detached) => detached.ask(&self.session, request).await,
            None => Err(OrchestrationError::Failed {
                message: "the session is closed".to_owned(),
            }),
        }
    }

    async fn cancel_ask(&self, _session: &SessionId, tool_use: &nibi_kernel_api::ids::ToolUseId) {
        // 会话已关闭时，关闭已经取消了全部待回答的交互；询问可能已转到进程级的入口。
        if let Some(requests) = self.requests.upgrade() {
            let request = crate::actor::Request::CancelAsk {
                tool_use: tool_use.clone(),
            };
            let _ = requests.send(request).await;
        }
        if let Some(detached) = &self.detached {
            detached.cancel(&self.session, tool_use);
        }
    }

    /// 后台子代理的辅助补全：回合通道可能已经关了，走会话的请求通道（actor 收不下时按会话已关闭失败）。
    async fn auxiliary_text(
        &self,
        _session: &SessionId,
        request: nibi_kernel_api::auxiliary::AuxiliaryTextRequest,
    ) -> Result<Option<String>, OrchestrationError> {
        let gone = || OrchestrationError::Failed {
            message: "the session is closed".to_owned(),
        };
        let (reply, answer) = oneshot::channel();
        let requests = self.requests.upgrade().ok_or_else(gone)?;
        requests
            .send(crate::actor::Request::Auxiliary { request, reply })
            .await
            .map_err(|_| gone())?;
        drop(requests);
        answer.await.map_err(|_| gone())?
    }

    fn lasting(&self, _session: &SessionId) -> Option<Arc<dyn Interactions>> {
        Some(Arc::new(Self {
            requests: self.requests.clone(),
            session: self.session.clone(),
            detached: self.detached.clone(),
        }))
    }
}

#[async_trait]
impl RunSink for ActorSink {
    async fn commit_message(&self, message: Message) -> Result<(), StoreError> {
        self.call(|reply| SinkRequest::Message { message, reply })
            .await
    }

    async fn commit_intent(
        &self,
        operation: OperationId,
        fingerprint: String,
    ) -> Result<(), StoreError> {
        self.call(|reply| SinkRequest::Intent {
            operation,
            fingerprint,
            reply,
        })
        .await
    }

    async fn commit_messages(&self, messages: Vec<Message>) -> Result<(), StoreError> {
        self.call(|reply| SinkRequest::Messages { messages, reply })
            .await
    }

    async fn commit_metered(
        &self,
        message: Option<Message>,
        metered: nibi_kernel_api::metering::Metered,
    ) -> Result<(), StoreError> {
        self.call(|reply| SinkRequest::Metered {
            message,
            metered: Box::new(metered),
            reply,
        })
        .await
    }

    async fn compact_started(&self, trigger: CompactTrigger) {
        let _ = self.sender.send(SinkRequest::CompactStarted(trigger)).await;
    }

    async fn emit(&self, event: QueryEvent) -> bool {
        self.sender.send(SinkRequest::Event(event)).await.is_ok()
    }

    /// 插话（并入前先跑 UserPromptSubmit）与后台通知，按到达顺序（steering.rs，query.md §5）。
    async fn take_absorbed(&self) -> Vec<Absorbed> {
        self.absorbed().await
    }

    /// 文本轮收口：只有批里有插话才并入（bookkeeping 与工具边界同一路径）；只有通知时留在通道里。
    async fn take_absorbed_at_text_end(&self) -> Option<Vec<Absorbed>> {
        self.absorbed_at_text_end().await
    }

    async fn current_mode(&self) -> Option<PermissionMode> {
        let (reply, answer) = oneshot::channel();
        self.sender.send(SinkRequest::Mode { reply }).await.ok()?;
        answer.await.ok()
    }

    /// 判决链要的完整执行状态：plan 开着时 `current_mode` 只给 plan，分不出基础模式（修复线 A1）。
    async fn current_execution(&self) -> Option<nibi_kernel_api::permission::ExecutionState> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Execution { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    async fn current_mode_and_plan_flags(&self) -> Option<(PermissionMode, PlanModeFlags)> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::ModeAndPlanFlags { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    async fn current_workspace(&self) -> Option<nibi_kernel_api::env::WorkspaceRef> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::Workspace { reply })
            .await
            .ok()?;
        answer.await.ok()
    }

    async fn current_goal(&self) -> Option<String> {
        let (reply, answer) = oneshot::channel();
        self.sender.send(SinkRequest::Goal { reply }).await.ok()?;
        answer.await.ok().flatten()
    }

    /// 这一轮名单的 owner 是会话 actor 的当前回合（NIBI #21）：每步读现值，并入的插话会往当前轮
    /// 并名单；没有回合或回合已收尾时为空。
    async fn turn_tool_disallowlist(&self) -> Vec<String> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::TurnToolDisallowlist { reply })
            .await
            .ok();
        answer.await.unwrap_or_default()
    }

    /// R09：会话钉住的模型可见输入（每一步读一次；与模式、工作区同一个快照）。
    async fn session_prompt(
        &self,
    ) -> Option<std::sync::Arc<nibi_kernel_api::session_prompt::SessionPrompt>> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::SessionPrompt { reply })
            .await
            .ok()?;
        answer.await.ok().flatten()
    }

    async fn goal_checked(
        &self,
        condition: String,
        verdict: nibi_kernel_api::hooks::StopVerdict,
    ) -> Result<Vec<Message>, StoreError> {
        self.call(|reply| SinkRequest::GoalChecked {
            condition,
            verdict,
            reply,
        })
        .await
    }

    /// K6：主会话当前可套用的 system 快照；墓碑与没有快照都是 None。
    async fn prompt_snapshot(&self) -> Option<nibi_kernel_api::prompt_snapshot::PromptSnapshot> {
        let (reply, answer) = oneshot::channel();
        self.sender
            .send(SinkRequest::PromptSnapshot { reply })
            .await
            .ok()?;
        answer.await.ok().flatten()
    }

    /// K6：请求组装之后记录 system 快照；是否写、写哪份由 actor 判断，失败不阻断回合。
    async fn record_prompt_snapshot(
        &self,
        selection: &ModelSelection,
        system: &[nibi_kernel_api::model::SystemBlock],
    ) {
        let _ = self
            .sender
            .send(SinkRequest::RecordPromptSnapshot {
                selection: selection.clone(),
                system: system.to_vec(),
            })
            .await;
    }
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod tests;
