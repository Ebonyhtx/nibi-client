//! 回合内的逻辑：开始回合、处理主循环的提交请求、待回答的交互、回合收尾。
//!
//! 每条消息先提交到存储，成功后才进入内存历史并发出事件；提交失败时中止本回合并以失败收尾。

use nibi_kernel_api::abort::{Abort, AbortReason};
use nibi_kernel_api::hooks::HookOutcome;
use nibi_kernel_api::ids::{CommandId, InteractionId, MessageId, OperationId};
use nibi_kernel_api::message::{ContentBlock, Message, Usage, UserMessage, UserOrigin};
use nibi_kernel_api::metering::{CallStatus, Metered, ModelCall, OutputSpeed};
use nibi_kernel_api::model::QuerySource;
use nibi_kernel_api::orchestration::{
    InteractionAnswer, InteractionRequest, OrchestrationError, QueryEvent, QueryRequest, QueryStop,
};
use nibi_kernel_api::project_memory::ProjectMemoryTurn;
use nibi_kernel_api::session_api::{Ack, KernelEvent, TurnInputSource, TurnOutcome};
use nibi_kernel_api::store::{Fact, SessionKind, StoreError};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

use crate::actor::{Actor, Pending, Running, accepted, rejected};
use crate::lane::Waiting;
use crate::sink::SinkRequest;

/// 主循环提交请求的缓冲；满了时主循环等待，不丢请求。人类输入的 Bash 与 hook 的回合任务用同一个值（F55）。
pub(crate) const SINK_REQUESTS: usize = 256;
/// 待回答交互在存储里的 entry 种类（node-store 映射成 `nibi-kernel/<kind>`）。
const PENDING_INTERACTION: &str = "pending_interaction";
const INTERACTION_RESOLVED: &str = "interaction_resolved";

fn store_error(reason: String) -> StoreError {
    StoreError::Storage { message: reason }
}

fn metered_fact(metered: Metered) -> Fact {
    match metered {
        Metered::Model(call) => Fact::ModelCalled { call },
        Metered::Tool(call) => Fact::ToolCalled { call },
    }
}

/// footer 的 TPS（修复线 F105，docs/specs/rust-cli/tui-display.md §2.6）：只有完成的主回合请求才有；子代理、旁路与压缩
/// 请求、中断与失败的请求不更新。时刻都相对请求开始。
pub(crate) fn output_speed(call: &ModelCall) -> Option<OutputSpeed> {
    // 写法与子代理共用（kernel-api `OutputSpeed::of`，F112），这里只筛主回合。
    (call.source == QuerySource::MainThread)
        .then(|| OutputSpeed::of(call))
        .flatten()
}

/// 本回合所有主回合模型请求的用量合计（Node `recordMainTurnCacheHitUsage` 的口径）：
/// 不是最后一条 assistant 的用量。一个回合里可能有工具轮，多次请求都要算进累计缓存命中率；
/// 只取最后一条会把冷启动的第一次大请求漏掉，把命中率虚高。找不到开启本回合的 user 消息时
/// （压缩/控制轮等）退回旧行为：最后一条带用量的 assistant。
pub(crate) fn turn_usage(messages: &[Message], prompt: Option<&MessageId>) -> Option<Usage> {
    let Some(start) =
        prompt.and_then(|prompt| messages.iter().position(|message| message.id() == prompt))
    else {
        return messages.iter().rev().find_map(|message| match message {
            Message::Assistant(assistant) => assistant.usage,
            _ => None,
        });
    };
    let mut total = Usage::default();
    let mut found = false;
    for message in &messages[start + 1..] {
        if let Message::Assistant(assistant) = message
            && let Some(usage) = assistant.usage
        {
            total.input_tokens = total.input_tokens.saturating_add(usage.input_tokens);
            total.output_tokens = total.output_tokens.saturating_add(usage.output_tokens);
            total.cache_creation_input_tokens = total
                .cache_creation_input_tokens
                .saturating_add(usage.cache_creation_input_tokens);
            total.cache_read_input_tokens = total
                .cache_read_input_tokens
                .saturating_add(usage.cache_read_input_tokens);
            found = true;
        }
    }
    found.then_some(total)
}

/// 成批进同一个回合的一条后续输入（修复线 L-A，query.md §4.3）。
#[derive(Debug)]
pub(crate) struct MorePrompt {
    pub(crate) text: String,
    /// 在工具边界已跑过的 UserPromptSubmit 结果。
    pub(crate) screened: Option<Box<HookOutcome>>,
}

/// 开启一个回合的输入。
pub(crate) enum TurnInput {
    Human {
        command: CommandId,
        text: String,
        /// 插话在并入点已跑过的 UserPromptSubmit 结果（query.md §4.1）；有值时不再跑 hook。
        screened: Option<Box<HookOutcome>>,
        /// 与它成批进这个回合的后续排队输入（修复线 L-A，query.md §4.3），按队列顺序。
        more: Vec<MorePrompt>,
    },
    /// 回合结束后还没并入的后台通知（命令与子代理，到达顺序）：连续的几条合成一个回合，每条一条
    /// meta user 消息、只调一次模型（docs/specs/rust-cli/query.md §5，通知合并）。
    Notices(Vec<Waiting>),
    /// 到期的定时任务：prompt 原文作为 meta user 消息（docs/specs/rust-cli/tools-more.md §10.4）。
    Cron(nibi_kernel_api::cron::CronFire),
    /// 排队的 bash 模式命令（tui-input.md §2.2）。
    Bash { command: CommandId, line: String },
    /// 带内容块的人类输入（粘贴的图片，tui-input.md §3.2）。
    Content {
        command: CommandId,
        content: Vec<ContentBlock>,
    },
}

impl Actor {
    /// 真人发话（prompt / steer 进在跑的一轮）：提醒钟给每个 run 重新一对。合成来源的注入
    /// （通知、定时任务、同伴消息）不经过这里（Node 命令队列的「prompt 且无合成来源」与
    /// steering.ts 的 `user_steer` 同一判据）。
    pub(crate) fn user_spoke(&self) {
        if let Some(blocked) = &self.deps.blocked {
            blocked.user_spoke(&self.meta.id);
        }
    }

    pub(crate) async fn start_turn(&mut self, input: TurnInput) -> Result<(), String> {
        let meta = |source: &str, origin_meta: Option<serde_json::Value>| UserOrigin::Meta {
            source: source.to_owned(),
            origin_meta,
        };
        // 定时任务触发：界面行与 `/loop` 的折叠说明（排在 prompt 之前，tools-more.md §18.3）。
        let mut fired = None;
        let (texts, notices) = match input {
            // 人类输入先跑 UserPromptSubmit（hooks.rs），输入在回合任务里提交。
            TurnInput::Human {
                command,
                text,
                screened,
                more,
            } => {
                // 真人发话：每个 run 重新得到一对提醒（Node `noteWorkflowReminderCommandStarted`
                // 的「prompt 且无合成来源」——Rust 里 Human/Content/Bash 三种回合都是真人输入，
                // 通知与定时任务走别的变体）。
                self.user_spoke();
                self.start_human_turn(command, vec![ContentBlock::Text { text }], screened, more);
                return Ok(());
            }
            TurnInput::Content { command, content } => {
                self.user_spoke();
                self.start_human_turn(command, content, None, Vec::new());
                return Ok(());
            }
            TurnInput::Bash { command, line } => {
                self.user_spoke();
                self.start_bash_turn(command, line);
                return Ok(());
            }
            TurnInput::Cron(fire) => {
                fired = Some(self.fire_prelude(fire.kind));
                // `/loop` 的哨兵在这里展开（tools-more.md §17.3）。
                let prompt = self.resolve_loop_prompt(fire.prompt).await;
                (
                    vec![(prompt, meta(crate::cron::CRON_SOURCE, None))],
                    Vec::new(),
                )
            }
            TurnInput::Notices(notices) => {
                // 同伴消息开回合时用空闲的写法与自己的来源（cross-session.md §1.7）。
                // 通知的结构化 originMeta（后台通知的运行卡关联键）整批取第一份——Node 的
                // 通知批单来源一致时才带，混合批本来就是缺席。
                let origin_meta = notices
                    .iter()
                    .find_map(|notice| notice.origin_meta().cloned());
                let texts = notices
                    .iter()
                    .map(|notice| {
                        (
                            notice.turn_text(),
                            meta(notice.source(), origin_meta.clone()),
                        )
                    })
                    .collect();
                (texts, notices)
            }
        };
        let before = fired
            .as_ref()
            .map(|fired| fired.before.clone())
            .unwrap_or_default();
        let users: Vec<Message> = before
            .into_iter()
            .chain(texts.into_iter().map(|(text, origin)| {
                Message::User(UserMessage {
                    id: self.deps.ids.message(),
                    content: vec![ContentBlock::Text { text }],
                    origin,
                })
            }))
            .collect();
        let facts = users
            .iter()
            .map(|message| Fact::MessageAppended {
                message: message.clone(),
            })
            .collect();
        // 一个事务：几条通知一起成立；折叠说明与定时任务的 prompt 一起成立。
        self.commit(None, facts).await?;
        self.messages.extend(users.iter().cloned());
        if let (Some(fired), Some(prompt)) = (fired, users.last()) {
            self.fired(fired, prompt.id().clone());
        }
        // 通知已经在对话里：现在才 ack（至少一次）。
        for notice in &notices {
            self.ack_notice(notice).await;
        }
        let turn = self.deps.ids.turn();
        // 通知轮的轮头 origin（Node `turnHeaderOrigin`）：后台通知开的是 backgroundResult；
        // 同伴消息在 Node 的表里落默认 userInput，不带标记；子代理的 coordinator 回复带
        // `subagent_message`（它也是 model-only，不显示成人类输入）。
        let input_source = if notices
            .iter()
            .all(|notice| matches!(notice, Waiting::Peer(_)))
        {
            None
        } else if notices.iter().all(|notice| {
            matches!(notice, Waiting::Agent(notice) if notice.kind == nibi_kernel_api::agents::AgentNoticeKind::SubagentMessage)
        }) {
            Some(TurnInputSource::SubagentMessage)
        } else {
            Some(TurnInputSource::BackgroundTask)
        };
        // 模型轮也带一个内部 command id：V4 遥测监督器只对带 sourceCommandId 的
        // background_task 轮建 seed，否则后台通知/子代理完成不会上报 message_completion。
        // 它不是用户输入，别处不按队列命令消费。
        let command = Some(self.deps.ids.command());
        self.log.append(KernelEvent::TurnStarted {
            turn: turn.clone(),
            command,
            execution_kind: None,
            workflow_launch: None,
            input_source,
            origin_meta: notices
                .iter()
                .find_map(|notice| notice.origin_meta().cloned()),
        });
        for message in &users {
            self.log.append(KernelEvent::MessageDone {
                message: message.clone(),
            });
        }
        let abort = Abort::new();
        let (sender, requests) = mpsc::channel(SINK_REQUESTS);
        let run = self.deps.ids.run();
        let request = QueryRequest {
            session: self.meta.id.clone(),
            run: run.clone(),
            workspace: self.meta.workspace.clone(),
            agent: None,
            messages: self.messages.clone(),
            selection: self.selection.clone(),
            mode: self.mode(),
            source: QuerySource::MainThread,
            max_turns: self.deps.max_turns,
            prompt_hook_messages: Vec::new(),
        };
        let runner = self.deps.runner.clone();
        let sink = Arc::new(self.sink(sender));
        let signal = abort.clone();
        let task = self.deps.spawner.spawn("query-run", async move {
            runner.run(request, sink, signal).await
        });
        self.running = Some(Running {
            turn,
            run: Some(run),
            abort,
            requests,
            task,
            failure: None,
            // checkpoint 挂在这次运行最后一条 user 消息上（drive 的同一规则）。
            prompt: users.last().map(|message| message.id().clone()),
            command: None,
            turn_facts: Default::default(),
            // 通知/定时任务开的合成回合不来自 sendText，没有轮级名单。
            tool_disallowlist: Vec::new(),
        });
        Ok(())
    }

    pub(crate) async fn on_sink(&mut self, request: SinkRequest) {
        match request {
            SinkRequest::Message { message, reply } => {
                let _ = reply.send(self.record(message).await);
            }
            SinkRequest::Intent {
                operation,
                fingerprint,
                reply,
            } => {
                let _ = reply.send(self.intent(operation, fingerprint).await);
            }
            SinkRequest::Event(event) => self.forward(event),
            SinkRequest::ArmMonitor { monitor, reply } => {
                let _ = reply.send(self.arm_monitor(monitor));
            }
            SinkRequest::Ask { request, reply } => {
                self.ask(request, reply, crate::actor::AskScope::Turn).await
            }
            SinkRequest::CancelAsk { tool_use } => self.cancel_ask(&tool_use).await,
            // 抢占认领的改挂清单：本回合挂起的、发起方是子代理工具调用的询问（agents.md §4.1.1）。
            SinkRequest::TurnAsksByAgent { asked_by, reply } => {
                let _ = reply.send(self.turn_asks_by_agent(&asked_by));
            }
            // 把一条回合级询问改挂会话级：等待方不动，回合收尾不再取消它（审批请求属于 child）。
            SinkRequest::ReclassifyAsk { tool_use, reply } => {
                self.reclassify_ask(&tool_use);
                let _ = reply.send(());
            }
            SinkRequest::ClaimSteering { reply } => {
                let claimed = self.claim_steering();
                // 用户 steer 进在跑的一轮：每个 run 重新得到一对提醒（Node steering.ts 的
                // `user_steer` 同一入口）。
                if claimed
                    .as_ref()
                    .is_some_and(crate::steering::Claimed::has_prompt)
                {
                    self.user_spoke();
                }
                let _ = reply.send(claimed);
            }
            SinkRequest::SettleSteering { fates, reply } => {
                self.settle_steering(fates);
                let _ = reply.send(());
            }
            SinkRequest::Metered {
                message,
                metered,
                reply,
            } => {
                let speed = match metered.as_ref() {
                    Metered::Model(call) => output_speed(call),
                    Metered::Tool(_) => None,
                };
                let usage = vec![metered_fact(*metered)];
                let result = match message {
                    Some(message) => self.record_with(message, usage).await,
                    None => self.record_facts(usage).await,
                };
                // 先落库，再记下并发出（只在内存，F105）。
                if let (Ok(()), Some(speed)) = (&result, speed) {
                    self.output_speed = Some(speed);
                    self.log.append(KernelEvent::OutputSpeed { speed });
                }
                let _ = reply.send(result);
            }
            SinkRequest::Messages { messages, reply } => {
                let _ = reply.send(self.record_all(messages).await);
            }
            SinkRequest::CompactStarted(trigger) => crate::compact::compact_started(self, trigger),
            SinkRequest::SetMode { mode, reply } => {
                let changed = self.change_mode(None, mode).await;
                let _ =
                    reply.send(changed.map_err(|message| OrchestrationError::Failed { message }));
            }
            SinkRequest::SetModeForHook {
                mode,
                persist,
                reply,
            } => {
                let changed = self.hook_mode(mode, persist).await;
                let _ =
                    reply.send(changed.map_err(|message| OrchestrationError::Failed { message }));
            }
            SinkRequest::SetPlan { enabled, reply } => {
                let changed = self.change_plan(enabled).await;
                let _ =
                    reply.send(changed.map_err(|message| OrchestrationError::Failed { message }));
            }
            SinkRequest::Mode { reply } => {
                let _ = reply.send(self.mode());
            }
            SinkRequest::Execution { reply } => {
                let _ = reply.send(self.execution);
            }
            SinkRequest::ModeAndPlanFlags { reply } => {
                let _ = reply.send((self.mode(), self.plan_flags));
            }
            SinkRequest::Title(title) => self.retitle(title).await,
            SinkRequest::SetWorkspace { root, reply } => {
                let _ = reply.send(self.change_workspace(root).await);
            }
            SinkRequest::Workspace { reply } => {
                let _ = reply.send(self.meta.workspace.clone());
            }
            SinkRequest::Conversation { reply } => {
                let _ = reply.send(self.messages.clone());
            }
            SinkRequest::Selection { reply } => {
                let _ = reply.send(self.selection.clone());
            }
            SinkRequest::Auxiliary { request, reply } => self.auxiliary(request, reply),
            SinkRequest::TurnFacts { reply } => {
                let _ = reply.send(
                    self.running
                        .as_ref()
                        .map(|running| running.turn_facts.clone())
                        .unwrap_or_default(),
                );
            }
            SinkRequest::TurnToolDisallowlist { reply } => {
                // 每步读现值：并入的插话会往当前轮并名单（steering.rs），开轮时的快照会落后。
                let _ = reply.send(
                    self.running
                        .as_ref()
                        .map(|running| running.tool_disallowlist.clone())
                        .unwrap_or_default(),
                );
            }
            SinkRequest::Goal { reply } => {
                let _ = reply.send(self.goal.condition());
            }
            SinkRequest::GoalChecked {
                condition,
                verdict,
                reply,
            } => {
                let _ = reply.send(self.goal_checked(condition, verdict).await);
            }
            SinkRequest::PromptSnapshot { reply } => {
                let _ = reply.send(self.prompt_snapshot_present());
            }
            SinkRequest::SessionPrompt { reply } => {
                let _ = reply.send(Some(self.current_prompt()));
            }
            SinkRequest::RecordPromptSnapshot { selection, system } => {
                self.record_prompt_snapshot(&selection, &system).await;
            }
        }
    }

    fn failure(&self) -> Option<StoreError> {
        self.running
            .as_ref()
            .and_then(|running| running.failure.clone())
            .map(store_error)
    }

    /// 提交失败：记下原因并中止本回合，之后的提交一律拒绝。
    ///
    /// 工作线 F77：记一条 warn。以前原因只进回合的结局（界面上的 `storage error: …`），日志里没有一行。
    fn fail(&mut self, reason: &str) -> StoreError {
        if let Some(running) = &mut self.running {
            running.abort.abort(AbortReason::User);
            running.failure.get_or_insert_with(|| reason.to_owned());
        }
        tracing::warn!(event = "session.write.failed", session = %self.meta.id, %reason, "a turn write could not be stored; the turn stops");
        store_error(reason.to_owned())
    }

    async fn record(&mut self, message: Message) -> Result<(), StoreError> {
        self.record_with(message, Vec::new()).await
    }

    /// 同 [`Self::record`]，`usage` 是同一批里的计量事实（排在消息与 checkpoint 之后，usage.md §2.5）。
    async fn record_with(&mut self, message: Message, usage: Vec<Fact>) -> Result<(), StoreError> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let fact = Fact::MessageAppended {
            message: message.clone(),
        };
        // 工具结果与它的 checkpoint 在一个事务里提交（checkpoints.rs）。
        let (checkpoints, extra) = self.settle_checkpoints(&message);
        let command = self.command_of(message.id());
        // 本回合开头的人类输入：之前没有 user 消息时是首个回合（会话标题，title.rs）。
        // 受管 worktree 的创建事实只在这一刻取走：首轮输入落库时写成 timeline part
        // （Node：ensureSessionPersisted 之后、TurnStarted 之前），之后的回合不会重复写。
        let prompt = self
            .running
            .as_ref()
            .is_some_and(|running| running.prompt.as_ref() == Some(message.id()));
        let worktree_creation = prompt
            .then(|| self.pending_worktree_creation.take())
            .flatten();
        // 这条输入带了规范意图：与消息同一批落库（Node 消息的 `metadata.conversationInputIntent`）。
        let intent = prompt
            .then(|| {
                self.running
                    .as_ref()
                    .and_then(|running| running.command.clone())
            })
            .flatten()
            .and_then(|command| self.pending_intents.remove(&command));
        let mut facts = vec![fact];
        if let Some(creation) = &worktree_creation {
            // 与 Node 同一存储顺序：timeline-only assistant 消息排在首轮 user 消息之前。
            facts.insert(
                0,
                Fact::WorktreeCreation {
                    creation: creation.clone(),
                },
            );
        }
        if let Some(intent) = &intent {
            facts.insert(
                0,
                Fact::Entry {
                    kind: nibi_kernel_api::store::INPUT_INTENT_ENTRY.to_owned(),
                    id: message.id().as_str().to_owned(),
                    data: intent.clone(),
                },
            );
        }
        // 本地命令的记录不算（修复线 L-A：`/clear` 之后的新会话以 `/clear` 的记录开头，第一条输入照样起标题）。
        let first = !self
            .messages
            .iter()
            .any(|m| matches!(m, Message::User(user) if !crate::local_record::is_record(user)));
        if let Err(reason) = self.commit(command, [facts, extra, usage].concat()).await {
            return Err(self.fail(&reason));
        }
        if let Some(intent) = intent {
            self.input_intents.push((message.id().clone(), intent));
        }
        self.plan_attachment_committed(&message);
        self.goal_committed(&message);
        // 工具边界并入的通知：提交后才从通道去掉并 ack（lane.rs）。
        self.notice_absorbed(&message).await;
        self.messages.push(message.clone());
        if prompt {
            self.after_prompt(&message, first);
        }
        // 缺陷修复（R5-8）：原来内核从不发上下文用量，footer 的上下文提示永远不出现（单测手工注入所以通过）。
        // 在每条带用量的 assistant 之后重算；提示的级别与文字选择由压缩模块给出（compact.md §2.1，F14 起是
        // ContextNotice：以前只发 `(token, 有效窗口)`，TUI 只能显示 `N% context used` 一种）。F27 起同一处另发
        // `(token, 有效窗口)`，给 footer 的 ctx。
        let usage = matches!(&message, Message::Assistant(assistant) if assistant.usage.is_some());
        // 首轮输入与 worktree_creation part 已同批落库：现在发事件，投影在用户输入行之前落轮顶标记。
        if let Some(creation) = worktree_creation {
            self.worktree_creations
                .push(nibi_kernel_api::store::WorktreeCreationTurn {
                    message: message.id().clone(),
                    creation: creation.clone(),
                });
            self.log.append(KernelEvent::WorktreeCreated { creation });
        }
        self.log.append(KernelEvent::MessageDone { message });
        if usage {
            self.context_changed();
        }
        self.checkpoints_settled(checkpoints);
        Ok(())
    }

    /// 没有消息的计量（没有内容的失败请求、丢弃的响应）：单独一批，失败时与其他提交一样中止本回合。
    async fn record_facts(&mut self, facts: Vec<Fact>) -> Result<(), StoreError> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        self.commit(None, facts)
            .await
            .map_err(|reason| self.fail(&reason))
    }

    async fn intent(
        &mut self,
        operation: OperationId,
        fingerprint: String,
    ) -> Result<(), StoreError> {
        if let Some(error) = self.failure() {
            return Err(error);
        }
        let fact = Fact::OperationIntent {
            operation,
            fingerprint,
        };
        self.commit(None, vec![fact])
            .await
            .map_err(|reason| self.fail(&reason))
    }

    fn forward(&mut self, event: QueryEvent) {
        let Some(turn) = self.running.as_ref().map(|running| running.turn.clone()) else {
            return;
        };
        let event = match event {
            QueryEvent::Delta {
                message,
                index,
                delta,
            } => KernelEvent::StreamDelta {
                turn,
                response: u32::try_from(message).unwrap_or(u32::MAX),
                index,
                delta,
            },
            QueryEvent::ToolStarted {
                tool_use,
                name,
                input,
            } => KernelEvent::ToolStarted {
                tool_use,
                name,
                input,
            },
            QueryEvent::ToolProgress { tool_use, progress } => {
                KernelEvent::ToolProgress { tool_use, progress }
            }
            QueryEvent::ToolFinished { tool_use, output } => {
                self.unsettle(&tool_use, &output);
                KernelEvent::ToolDone { tool_use, output }
            }
            // 模型通知只供显示，不落库（stall-visibility.md §1）。
            QueryEvent::ModelNotice { notice } => KernelEvent::ModelNotice { notice },
            // 请求生命周期状态只进实时事件流（`v4/telemetry/event` 的事实来源），不落库。
            QueryEvent::ModelRequestStatus { status } => KernelEvent::ModelRequestStatus { status },
        };
        self.log.append(event);
    }

    pub(crate) async fn finish_turn(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        self.cancel_turn_asks().await;
        let result = running.task.await;
        let outcome = match (running.failure, result) {
            (Some(message), _) => TurnOutcome::Failed { message },
            (None, Ok(Ok(QueryStop::Completed))) => TurnOutcome::Success,
            (None, Ok(Ok(QueryStop::Aborted))) => TurnOutcome::Interrupted,
            (None, Ok(Ok(QueryStop::MaxTurns))) => TurnOutcome::Failed {
                message: "reached the maximum number of turns".to_owned(),
            },
            (None, Ok(Ok(QueryStop::Blocked { message } | QueryStop::ApiError { message }))) => {
                TurnOutcome::Failed { message }
            }
            (None, Ok(Err(error))) => TurnOutcome::Failed {
                message: error.to_string(),
            },
            (None, Err(error)) => TurnOutcome::Failed {
                message: error.to_string(),
            },
        };
        // Node `turn_usage`（usage.md §2.4）：只在这次运行的输入已经落库时写；压缩运行没有输入。用量行是观测，
        // 写不进去只记日志，不改回合的结果。
        let prompted = running
            .prompt
            .as_ref()
            .is_some_and(|prompt| self.messages.iter().rev().any(|m| m.id() == prompt));
        if prompted {
            let status = match &outcome {
                TurnOutcome::Success => CallStatus::Completed,
                TurnOutcome::Interrupted => CallStatus::Cancelled,
                TurnOutcome::Failed { .. } => CallStatus::Error,
            };
            if let Err(reason) = self.commit(None, vec![Fact::TurnEnded { status }]).await {
                tracing::warn!(%reason, "the turn usage could not be stored");
            }
        }
        let usage = turn_usage(&self.messages, running.prompt.as_ref());
        // 每轮结束算一次上下文分项（与 `/context` 同一个分析器）：contextUsage 面板的消息/系统/
        // 工具/MCP/技能占比从这里来。分析失败只少分项，不改回合结果。
        if let Some(source) = self.deps.context_usage.clone() {
            let query = nibi_kernel_api::context_usage::ContextUsageQuery {
                session: Some(self.meta.id.clone()),
                workspace: self.meta.workspace.clone(),
                selection: self.selection.clone(),
                mode: self.mode(),
            };
            if let Ok(context) = source.analyze(query, &self.messages).await
                && context.total_tokens > 0
            {
                self.log.append(KernelEvent::ContextUsage {
                    used_tokens: context.total_tokens,
                    max_tokens: context.raw_max_tokens,
                    window_tokens: Some(context.raw_max_tokens),
                    breakdown: nibi_kernel_api::context_usage::breakdown(&context.categories),
                });
            }
        }
        let succeeded = matches!(outcome, TurnOutcome::Success);
        self.log.append(KernelEvent::TurnFinished {
            turn: running.turn,
            outcome,
            usage,
        });
        // 项目记忆：只在主/分叉/辅助会话的成功回合后调度（Node `isMainMemoryTaskType`）；子代理不写主记忆。
        if succeeded
            && prompted
            && self.meta.kind != SessionKind::Subagent
            && let Some(memory) = &self.deps.memory
        {
            memory.schedule(ProjectMemoryTurn {
                session: self.meta.id.clone(),
                workspace: self.meta.workspace.clone(),
                selection: self.selection.clone(),
                mode: self.mode(),
                messages: Arc::from(self.messages.clone()),
            });
        }
        self.start_next().await;
    }

    /// 空闲时开下一个回合：先 next 通道（插话与后台通知，到达顺序），再 `Queue` 输入（优先级 `later`），
    /// 最后是到期的定时任务（lane.rs）。
    pub(crate) async fn start_next(&mut self) {
        // 关闭中（R1-1）：排队的输入、通知与定时任务都不再开回合；通知没有 ack，会话再打开时送达。进程要退出
        // （`Shutdown`，修复线 F38）时同样。
        if self.closing.is_some() || self.shutting_down {
            return;
        }
        // 这次工作期间到达的本地命令记录先进对话，再开下一个回合（修复线 L-A，tui-manage.md §11.3）。
        self.flush_held_records().await;
        // 排队的工作流控制轮先落（NIBI 中枢/「配置」的 controlOnly 记录；与 Node 的 runtime 命令队列
        // 同优先级：先于新 run 的任何通知，launch.md「The settings turn」）。它不开模型回合；落库失败
        // 只记日志（记录是观测，回滚一条提交换不回已在飞的新 run）。
        while let Some(launch) = self.pending_launch.pop_front() {
            if let Err(reason) = self
                .write_launch(launch.command, launch.text, launch.launch)
                .await
            {
                tracing::warn!(%reason, "a queued workflow launch turn could not be stored");
            }
        }
        // 被提升的输入（NIBI sendQueuedNow）先开：抢占的回合刚收尾，队列顺序让位给这次显式提升。
        let input = if let Some((input, kind)) = self.promote.take() {
            self.promoted_input(input, kind)
        } else if let Some(input) = self.next_turn_input(self.auto_drain) {
            input
        } else if let Some(fire) = self.next_cron().await {
            TurnInput::Cron(fire)
        } else {
            return;
        };
        // 提交失败时只记日志：排队输入已出队，前端从 QueueChanged 看到它消失；通知没有 ack，
        // 会再次送达。
        if let Err(reason) = self.start_turn(input).await {
            tracing::warn!(%reason, "queued input could not start a turn");
        }
    }
}

#[path = "turn_interact.rs"]
mod interact;

#[cfg(test)]
#[path = "turn_usage_tests.rs"]
mod turn_usage_tests;

#[cfg(test)]
#[path = "write_failure_tests.rs"]
mod write_failure_tests;
