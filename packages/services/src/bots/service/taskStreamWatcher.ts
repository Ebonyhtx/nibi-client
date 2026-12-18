import {
  appendAssistantMessagePart,
  normalizeBotReplyGranularity,
  type BotActor,
  type BotConfig,
  type BotContextState,
  type BotGroupInputStatus,
  type BotOutboundMessage,
  type BotPendingElicitation,
  type BotReplyGranularity,
  type BotRuntimeInfo,
  type BotTaskBroadcastPayload,
  type Locale,
  type NibiAssistantMessagePart,
  type NibiStreamEvent,
  type NibiTaskMeta,
  type SelectionPrompt,
  type TaskStreamMirrorableEvent,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findBot } from "../botConfigHelpers.js";
import { getBotConversationKey, getBotStateKey } from "../groupSessions.js";
import {
  extractBotAssistantResponseMessages,
  formatBotToolCallReply,
  isBotToolCallReplyTerminal,
  updateBotReplyToolCalls,
  type BotAssistantReplyBlock,
  type BotReplyToolCallState,
} from "../replyFormatter.js";
import { getWorkspaceKey } from "../workspaceHelpers.js";
import { createOutbound } from "./helpers.js";
import { createStreamingCardSession } from "./streamingCardController.js";
import {
  handleGroupTurnSteerStatusEvent,
  handlePermissionRequestStreamEvent,
  handleTerminalStreamEvent,
  isPrivateAuthorizedForStream,
  privateSyncSupported,
  recordFailedPrivateStreamDelivery,
  sendTaskStreamOutbound,
} from "./taskStreamDelivery.js";
import { botsLogger, type BotsRuntimeState } from "./types.js";

export interface TaskStreamWatcherOps {
  watchTaskStream(
    bot: BotConfig,
    actor: BotActor,
    context: BotContextState,
    user: BotConfig,
    automation?: boolean | string,
  ): Promise<void>;
}

export function createTaskStreamWatcherOps(
  state: BotsRuntimeState,
  deps: {
    taskStreamKey: (context: BotContextState, actor: BotActor) => string;
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    readMessageLocale: () => Promise<Locale | undefined>;
    onDeliveryResult: (bot: BotConfig, deliveryError: string | undefined) => void;
    setRuntimeStatus: (status: BotRuntimeInfo) => void;
    sendOutbound: (
      bot: BotConfig,
      message: BotOutboundMessage,
      authorize?: () => Promise<boolean>,
    ) => Promise<void>;
    writeContext: (
      context: BotContextState,
      updateAuthorization?: boolean,
      expectedTaskId?: string | null,
    ) => Promise<void>;
    broadcastTaskStreamEvent: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      event: NibiStreamEvent,
    ) => Promise<void>;
    broadcastTaskListChange: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      taskId: string,
      event: BotTaskBroadcastPayload["event"],
      extras?: Partial<
        Pick<BotTaskBroadcastPayload, "task" | "permissionRequest" | "requestId" | "error">
      >,
    ) => Promise<void>;
    updateLiveStatusProgress: (event: NibiStreamEvent) => void;
    updateGroupInputReaction: (
      bot: BotConfig,
      context: BotContextState,
      messageId: string | undefined,
      status: BotGroupInputStatus,
    ) => Promise<void>;
    startTyping: (bot: BotConfig, actor: BotActor, taskId: string) => void;
    stopTyping: (taskId: string) => void;
    createSelectionReply: (
      actor: BotActor,
      selection: SelectionPrompt,
      locale?: Locale,
    ) => Promise<BotOutboundMessage[]>;
    shouldUseTransientInteractionCard: (bot: BotConfig, user: BotConfig) => boolean;
    upsertTransientInteractionCard: (
      bot: BotConfig,
      actor: BotActor,
      taskId: string,
      message: BotOutboundMessage,
    ) => Promise<void>;
    finalizeTransientInteractionCard: (
      actor: BotActor,
      fallback: BotOutboundMessage,
    ) => Promise<boolean>;
    administratorReply: (
      actor: BotActor,
      bot: Pick<BotConfig, "providerUserId">,
      reason: string,
      reply: BotOutboundMessage,
    ) => BotOutboundMessage;
    handleElicitationRequest: (
      bot: BotConfig,
      user: BotConfig,
      actor: BotActor,
      context: BotContextState,
      event: Extract<NibiStreamEvent, { type: "elicitation_request" }>,
      mentionedUserIds?: string[],
    ) => Promise<void>;
    clearPendingElicitationForRequest: (
      context: BotContextState,
      requestId: string,
    ) => Promise<void>;
    clearPendingElicitationSelection: (pending: BotPendingElicitation) => void;
    createCompletedElicitationOutbound: (
      actor: BotActor,
      pending: BotPendingElicitation,
      locale: Locale | undefined,
      action: "accept" | "decline" | "cancel",
    ) => BotOutboundMessage;
    readTerminalTaskMeta: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
      taskId: string,
      eventType: "task_complete" | "task_error",
    ) => Promise<NibiTaskMeta | null>;
    createAssistantReplyBlocks: (
      parts: readonly NibiAssistantMessagePart[],
      toolCalls: ReadonlyMap<string, BotReplyToolCallState>,
      mode: BotReplyGranularity | undefined,
      changeSummary: NibiTaskMeta["changeSummary"] | null | undefined,
    ) => BotAssistantReplyBlock[];
    getActorContextKey: (actor: BotActor) => string;
  },
): TaskStreamWatcherOps {
  async function watchTaskStream(
    bot: BotConfig,
    actor: BotActor,
    context: BotContextState,
    user: BotConfig,
    automation: boolean | string = false,
  ): Promise<void> {
    const generation = state.storageGeneration;
    const key = deps.taskStreamKey(context, actor);
    const previous = state.watchStarts.get(key) ?? Promise.resolve();
    const pending = previous
      .catch(() => undefined)
      .then(() => {
        if (generation !== state.storageGeneration || state.storageRecoveryPromise) return;
        return startTaskStream(bot, actor, context, user, automation);
      });
    state.watchStarts.set(key, pending);
    try {
      await pending;
    } finally {
      if (state.watchStarts.get(key) === pending) state.watchStarts.delete(key);
    }
  }

  async function startTaskStream(
    bot: BotConfig,
    actor: BotActor,
    context: BotContextState,
    user: BotConfig,
    automation: boolean | string = false,
  ): Promise<void> {
    const generation = state.storageGeneration;
    if (!context.activeTaskId) return;
    for (const [inputId, input] of Object.entries(context.group?.inputs ?? {})) {
      if (
        input.taskId !== context.activeTaskId ||
        !input.progress?.cardMessageId ||
        input.progress.cardStatus === input.progress.status
      ) {
        continue;
      }
      await state.queueCards
        .update(
          JSON.stringify([
            bot.id,
            context.group!.chatId,
            context.activeTaskId,
            context.group!.authorizationId,
            inputId,
            context.group!.threadId,
          ]),
          input.progress.status,
        )
        .catch((error) => {
          botsLogger.warn(
            undefined,
            `restore queue card state failed: ${error instanceof Error ? error.message : String(error)}`,
          );
        });
    }
    const streamSubscriptionKey = deps.taskStreamKey(context, actor);
    const existingSubscription = state.streamSubscriptions.get(streamSubscriptionKey);
    if (existingSubscription) {
      if (automation) {
        existingSubscription.automation(typeof automation === "string" ? automation : undefined);
      }
      return;
    }
    const persistentPrivate = !context.group && !automation && privateSyncSupported(bot);
    const bindingId = context.privateBindingId;
    let automationPending = automation === true;
    let automationRun = Boolean(automation);
    const automationRuns = new Set<string>(typeof automation === "string" ? [automation] : []);
    let imInteractionRun = !persistentPrivate;
    let privateDeliveryFailed = false;
    let privateCardDeliveryUnknown = false;

    const isPrivateAuthorized = () =>
      isPrivateAuthorizedForStream(state, { bot, actor, context, persistentPrivate, bindingId });

    const nibiTaskService = await deps.resolveNibiTaskServiceForContext(context);
    if (context.group) {
      // Bug 原因：旧会话尚未冷恢复时建立结果订阅会耗尽重试；先读取权威状态，
      // 再监听未来事件，避免新请求执行结束后无人消费结果。这里不提交历史输入。
      await nibiTaskService.getBotGroupTaskBlockReason?.({
        taskId: context.activeTaskId,
        workspacePath: context.workspacePath,
        workspaceIdentity: context.workspaceIdentity,
      });
      // 启动恢复与首条输入可能并发，等待期间另一路已建立订阅时直接复用。
      if (state.streamSubscriptions.has(streamSubscriptionKey)) return;
    }

    const automationGroupKey =
      actor.chatType === "group" && !context.group ? getBotConversationKey(actor) : null;
    const automationAuthorizationId = automationGroupKey
      ? (await state.repo.readState()).bots[automationGroupKey]?.group?.authorizationId
      : undefined;

    let disposed = false;
    let resultRunId = "";
    let resultSourceCommandId: string | undefined;
    let resultInputOrigin: "desktop" | "mobile" = "desktop";
    let resultPart = 0;
    let resultMentionedUserIds: string[] | undefined;
    const terminalRuns = new Set<string>();

    const sendTaskOutbound = (targetBot: BotConfig, message: BotOutboundMessage) =>
      sendTaskStreamOutbound(
        state,
        deps,
        {
          bot,
          actor,
          context,
          persistentPrivate,
          bindingId,
          automationGroupKey,
          automationAuthorizationId,
          isDisposed: () => disposed,
          isPrivateDeliveryFailed: () => privateDeliveryFailed,
          setPrivateDeliveryFailed: (failed) => {
            privateDeliveryFailed = failed;
          },
          isImInteractionRun: () => imInteractionRun,
          getResultRunId: () => resultRunId,
          getResultSourceCommandId: () => resultSourceCommandId,
          nextResultPart: () => resultPart++,
          getResultPart: () => resultPart,
          getResultMentionedUserIds: () => resultMentionedUserIds,
        },
        targetBot,
        message,
      );

    let assistantParts: NibiAssistantMessagePart[] = [];
    let assistantReplyBuffer = "";
    let sentAnyAssistantReply = false;
    const assistantPartToolIds = new Set<string>();
    const toolCalls = new Map<string, BotReplyToolCallState>();
    const sentToolCallReplyIds = new Set<string>();
    const getMode = () =>
      context.group || automationRun
        ? "summary_changes"
        : normalizeBotReplyGranularity(bot.provider, user.replyMode);

    const streamingCard = createStreamingCardSession(state, {
      bot,
      actor,
      context,
      toolCalls,
      persistentPrivate,
      getMode,
      isDisposed: () => disposed,
      isAuthorized: isPrivateAuthorized,
      readMessageLocale: deps.readMessageLocale,
      onDeliveryResult: deps.onDeliveryResult,
      onPrivateFailure: (unknownState) => {
        privateDeliveryFailed = true;
        privateCardDeliveryUnknown = unknownState;
      },
      clearPrivateFailure: () => {
        privateDeliveryFailed = false;
      },
      isPrivateCardDeliveryUnknown: () => privateCardDeliveryUnknown,
    });

    const flushAssistantReplyBuffer = async (force = false) => {
      if (
        getMode() === "summary_changes" ||
        streamingCard.supportsStreamingCardReply() ||
        !assistantReplyBuffer
      ) {
        return;
      }
      const extracted = extractBotAssistantResponseMessages(assistantReplyBuffer, force);
      assistantReplyBuffer = extracted.rest;
      for (const text of extracted.messages) {
        sentAnyAssistantReply = true;
        await sendTaskOutbound(bot, createOutbound(actor, text));
      }
    };

    const handleStreamEventImpl = async (
      event: NibiStreamEvent | TaskStreamMirrorableEvent,
      shouldBroadcast = true,
    ): Promise<void> => {
      if (disposed) return;
      if (event.type === "task_stream_mirror_batch") {
        if (shouldBroadcast) await deps.broadcastTaskStreamEvent(context, event);
        // Bugfix: 共享 host / 远控下 UI 收到的是 workspace 级 mirror batch。
        // 旧逻辑只识别裸 stream event，导致 UI 正常流式显示但 Bot channel 没有任何可发送回复。
        for (const op of event.ops) {
          if (op.kind === "stream_event") await handleStreamEvent(op.event, false);
        }
        return;
      }
      if (
        typeof automation === "string" &&
        !persistentPrivate &&
        event.traceId !== automation &&
        event.inputId !== automation
      ) {
        return;
      }
      if (persistentPrivate) {
        if (!(await isPrivateAuthorized())) return;
        const runId = event.inputId ?? event.traceId;
        if (event.type === "task_run_started") {
          if (runId && (terminalRuns.has(runId) || resultRunId === runId)) return;
          resultRunId = runId ?? "";
          privateDeliveryFailed = false;
          privateCardDeliveryUnknown = false;
          user = findBot(await state.repo.readConfig(), bot.id) ?? user;
          resultSourceCommandId = event.inputId;
          automationRun =
            automationRuns.delete(runId ?? "") ||
            automationRuns.delete(event.traceId) ||
            automationPending;
          automationPending = false;
          // 桌面/手机轮次只能同步输出，不能凭常驻订阅增加 IM 审批入口。
          imInteractionRun = state.privateImTraces.has(
            JSON.stringify([streamSubscriptionKey, event.traceId]),
          );
          assistantParts = [];
          assistantReplyBuffer = "";
          sentAnyAssistantReply = false;
          assistantPartToolIds.clear();
          toolCalls.clear();
          sentToolCallReplyIds.clear();
          streamingCard.reset();
        } else {
          if (runId && terminalRuns.has(runId)) return;
          if (!resultRunId && runId) resultRunId = runId;
          if (resultSourceCommandId && event.inputId && resultSourceCommandId !== event.inputId) {
            return;
          }
        }
        if (event.type === "task_complete" || event.type === "task_error") {
          if (runId) terminalRuns.add(runId);
          // continuous 不重放旧轮；有界保留重复终态保护。
          if (terminalRuns.size > 128) terminalRuns.delete(terminalRuns.values().next().value!);
        }
        if (
          !imInteractionRun &&
          (event.type === "permission_request" || event.type === "elicitation_request")
        ) {
          return;
        }
      }
      if (context.group) {
        const latest = (await state.repo.readState()).bots[getBotStateKey(context)];
        const currentBot = findBot(await state.repo.readConfig(), bot.id);
        if (
          !latest?.group?.enabled ||
          latest.activeTaskId !== context.activeTaskId ||
          latest.group.ownerId !== currentBot?.providerUserId ||
          !currentBot.enabled
        ) {
          return;
        }
        // 停止续接后旧输入可能迟到；不能用它覆盖新轮的缓存、表情或投递目标。
        if (
          latest.group.threadId &&
          resultSourceCommandId &&
          event.inputId &&
          event.type !== "task_run_started" &&
          event.inputId !== resultSourceCommandId
        ) {
          return;
        }
        if (event.type === "task_complete" || event.type === "task_error") {
          const terminalKey = event.inputId ?? event.traceId ?? resultRunId;
          if (terminalKey && terminalRuns.has(terminalKey)) return;
          if (terminalKey) terminalRuns.add(terminalKey);
        }
        if (event.type === "turn_steer_status" && event.status !== "drained") {
          await handleGroupTurnSteerStatusEvent(deps, { bot, actor, context, latest, event });
          return;
        }
        if (event.type === "task_run_started") resultInputOrigin = event.inputOrigin ?? "desktop";
        if (event.type === "task_run_started" || event.inputId) {
          const source = event.inputId ? latest.group.inputs?.[event.inputId]?.source : undefined;
          // 按本轮可信输入解析，不能把无来源的桌面结果或重试归给群 owner/最近发言者。
          const isTopicReply = !!(source?.threadId ?? latest.group.threadId);
          resultMentionedUserIds = source
            ? [
                ...new Set(
                  (source.messages ?? [source])
                    .filter((item) => !isTopicReply || item.mentionedBot === true)
                    .map((item) => item.senderId),
                ),
              ]
            : undefined;
          if (!resultMentionedUserIds?.length) resultMentionedUserIds = undefined;
          actor = {
            ...actor,
            providerUserId: source?.senderId ?? latest.group.ownerId,
            displayName:
              source?.senderName ?? (resultInputOrigin === "mobile" ? "Mobile Web" : "Desktop"),
            providerMessageId: source?.messageId,
            mentionedBot: source?.mentionedBot,
            threadId: source?.threadId ?? latest.group.threadId,
            rootMessageId: source?.rootMessageId ?? latest.group.rootMessageId,
            conversationThreadId:
              source?.threadId && source.threadId !== latest.group.threadId
                ? (latest.group.threadId ?? null)
                : undefined,
          };
          context.group = { ...latest.group, initiatorId: source?.senderId };
        }
        if (event.type === "task_run_started") {
          await deps.updateGroupInputReaction(bot, context, actor.providerMessageId, "working");
          resultRunId = event.inputId ?? event.traceId;
          resultSourceCommandId = event.inputId;
          resultPart = 0;
          assistantParts = [];
          assistantReplyBuffer = "";
          sentAnyAssistantReply = false;
          assistantPartToolIds.clear();
          toolCalls.clear();
          sentToolCallReplyIds.clear();
          await deps.writeContext(context, false, context.activeTaskId);
        }
      }
      if (context.group && !resultRunId) {
        resultRunId = event.inputId ?? event.traceId;
        resultSourceCommandId = event.inputId;
      }
      if (shouldBroadcast) await deps.broadcastTaskStreamEvent(context, event);
      // Bugfix: 第三方默认回复需要随 AssistantMessageResponse 流式发送；
      // 但 /status Progress 仍然要独立缓存，避免受发送颗粒度影响。
      deps.updateLiveStatusProgress(event);

      if (event.type === "agent_message_chunk") {
        assistantParts = appendAssistantMessagePart(assistantParts, {
          type: "content",
          content: event.content,
        });
        if (streamingCard.supportsStreamingCardReply()) {
          streamingCard.appendMessageChunk(event.content);
          await streamingCard.sync(event.type, false);
          return;
        }
        if (getMode() !== "summary_changes") {
          assistantReplyBuffer += event.content;
          // 第三方平台消息是离散气泡；formatter 负责把当前 buffer 按长度约束拆成可发送消息。
          await flushAssistantReplyBuffer(false);
        }
        return;
      }
      if (event.type === "agent_thought_chunk") {
        assistantParts = appendAssistantMessagePart(assistantParts, {
          type: "thought",
          content: event.content,
        });
      }
      if (event.type === "tool_call" || event.type === "tool_call_update") {
        if (streamingCard.supportsStreamingCardReply()) streamingCard.appendTool(event.toolId);
        else await flushAssistantReplyBuffer(true);
        // Bugfix: summary_changes 完成消息需要参考 UI latestPart。
        // tool_call_update 可能在缺少 tool_call 首帧时先到，需像 UI 一样补一个 tool-call part 边界。
        if (!assistantPartToolIds.has(event.toolId)) {
          assistantPartToolIds.add(event.toolId);
          assistantParts = appendAssistantMessagePart(assistantParts, {
            type: "tool-call",
            toolId: event.toolId,
          });
        }
      }
      updateBotReplyToolCalls(toolCalls, event);
      if (event.type === "tool_call" && streamingCard.supportsStreamingCardReply()) {
        await streamingCard.sync(event.type, true);
      }
      if (event.type === "tool_call_update" && streamingCard.supportsStreamingCardReply()) {
        await streamingCard.sync(event.type, isBotToolCallReplyTerminal(event.status));
      }
      if (
        event.type === "tool_call_update" &&
        getMode() === "assistant_toolcalls_changes" &&
        isBotToolCallReplyTerminal(event.status) &&
        !sentToolCallReplyIds.has(event.toolId)
      ) {
        const toolCall = toolCalls.get(event.toolId);
        if (toolCall) {
          sentToolCallReplyIds.add(event.toolId);
          sentAnyAssistantReply = true;
          await sendTaskOutbound(
            bot,
            createOutbound(
              actor,
              formatBotToolCallReply(toolCall, {
                workspacePath: context.workspacePath,
                locale: await deps.readMessageLocale(),
              }),
            ),
          );
        }
      }
      if (event.type === "permission_request") {
        await handlePermissionRequestStreamEvent(state, deps, {
          bot,
          user,
          actor,
          context,
          event,
          streamingCard,
          sendTaskOutbound,
        });
        return;
      }
      if (event.type === "elicitation_request") {
        await streamingCard.seal();
        await deps.handleElicitationRequest(
          bot,
          user,
          actor,
          context,
          event,
          resultMentionedUserIds,
        );
        return;
      }
      if (event.type === "elicitation_response") {
        await deps.clearPendingElicitationForRequest(context, event.requestId);
        await deps.broadcastTaskListChange(context, event.taskId, "elicitation_resolved", {
          requestId: event.requestId,
        });
        return;
      }
      if (event.type === "task_complete" || event.type === "task_error") {
        await handleTerminalStreamEvent(state, deps, {
          bot,
          actor,
          context,
          nibiTaskService,
          event,
          streamSubscriptionKey,
          persistentPrivate,
          resultSourceCommandId,
          getMode,
          assistantParts,
          toolCalls,
          streamingCard,
          flushAssistantReplyBuffer,
          sendTaskOutbound,
          hasSentAnyAssistantReply: () => sentAnyAssistantReply,
          markSentAnyAssistantReply: () => {
            sentAnyAssistantReply = true;
          },
        });
      }
    };

    const handleStreamEvent = async (
      event: NibiStreamEvent | TaskStreamMirrorableEvent,
      shouldBroadcast = true,
    ): Promise<void> => {
      try {
        await handleStreamEventImpl(event, shouldBroadcast);
      } finally {
        if (
          persistentPrivate &&
          privateDeliveryFailed &&
          (event.type === "task_complete" || event.type === "task_error") &&
          (await isPrivateAuthorized())
        ) {
          privateDeliveryFailed = false;
          await recordFailedPrivateStreamDelivery(state, deps, {
            bot,
            actor,
            context,
            bindingId,
            event,
            assistantParts,
            toolCalls,
          });
        }
      }
    };

    let streamEventQueue: Promise<void> = Promise.resolve();
    const enqueueStreamEvent = (
      event: NibiStreamEvent | TaskStreamMirrorableEvent,
    ): Promise<void> => {
      const shouldBroadcast = !state.forwardedTaskEvents.has(event);
      state.forwardedTaskEvents.add(event);
      const nextStreamEvent = streamEventQueue.then(() =>
        handleStreamEvent(event, shouldBroadcast),
      );
      // Bugfix: Nibi Agent 事件分发不保证等待 async listener。微信这类离散消息如果并发发送，
      // task_complete 的 Change summary 可能抢在前面正文 flush 之前到达客户端，所以这里按任务串行消费。
      streamEventQueue = nextStreamEvent.catch((error: unknown) => {
        botsLogger.warn(
          event.traceId,
          `bot task stream event failed task=${event.taskId}: ${
            error instanceof Error ? error.message : String(error)
          }`,
        );
      });
      return streamEventQueue;
    };

    const dynamicTaskEvent = (
      nibiTaskService as Partial<Pick<INibiTaskService, "onDynamicTaskEvent">>
    ).onDynamicTaskEvent;
    // Bugfix: 远控/共享 host 场景会通过 workspace+task mirror 分发流事件。
    // 这里优先订阅 workspace 级事件，避免只监听本地 taskId relay 时漏掉 channel 回复。
    // 恢复可能发生在远端任务准备期间；旧 continuation 不能在状态重建后重新挂上订阅。
    if (
      generation !== state.storageGeneration ||
      state.storageRecoveryPromise ||
      state.shutdownPromise
    )
      return;
    const streamDisposable = state.taskStreamHub.add(
      JSON.stringify([
        getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
        context.activeTaskId,
      ]),
      streamSubscriptionKey,
      (receive) =>
        dynamicTaskEvent
          ? dynamicTaskEvent({
              workspacePath: context.workspacePath,
              workspaceIdentity: context.workspaceIdentity,
              taskId: context.activeTaskId!,
              // Bugfix: Bot channel 使用 direct stream 语义。
              // 手机远控 replayable 的 mirror replay / snapshot gap recovery 会改变 bot 回复边界，
              // 这里使用 bot 专属 continuous 订阅，避免远控恢复逻辑影响飞书/微信等 channel。
              deliveryKind: "bot-channel-continuous",
            })(receive)
          : nibiTaskService.onDynamicStreamEvent(context.activeTaskId!)(receive),
      enqueueStreamEvent,
    );
    state.streamSubscriptions.set(streamSubscriptionKey, {
      imInput() {
        if (!resultRunId) imInteractionRun = true;
      },
      automation(runId) {
        if (runId) automationRuns.add(runId);
        else {
          automationPending = true;
          if (!resultRunId) automationRun = true;
        }
      },
      dispose() {
        disposed = true;
        streamDisposable.dispose();
      },
    });
    if (!context.group && !persistentPrivate) {
      deps.startTyping(bot, actor, context.activeTaskId);
    }
  }

  return { watchTaskStream };
}
