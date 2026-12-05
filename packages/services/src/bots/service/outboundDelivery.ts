import { createHash } from "node:crypto";
import {
  BOT_TASK_BROADCAST_CHANNEL,
  BOT_TASK_STREAM_BROADCAST_CHANNEL,
  isFeishuBotProvider,
  normalizeBotReplyGranularity,
  type BotActor,
  type BotConfig,
  type BotContextState,
  type BotGroupDelivery,
  type BotInboundMessage,
  type BotOutboundMessage,
  type BotTaskBroadcastPayload,
  type BotTaskStreamBroadcastPayload,
  type Locale,
  type NibiStreamEvent,
} from "@nibi/shared";
import { findBot } from "../botConfigHelpers.js";
import { createGroupDeliveryThrottle } from "../groupDeliveryThrottle.js";
import { createGroupResultDelivery } from "../groupResultDelivery.js";
import { getBotConversationKey } from "../groupSessions.js";
import { splitFeishuText } from "../providers/feishuProvider.js";
import type { BotProviderAdapter, BotTypingTarget } from "../providers/types.js";
import {
  formatStatusStreamToolProgress,
  normalizeStatusProgressText,
  truncateLiveStatusProgressText,
} from "../statusFormatting.js";
import { weixinContextKey } from "./helpers.js";
import {
  BOT_INBOUND_DELIVERY_DEDUPE_TTL_MS,
  BOT_TYPING_INTERVAL_MS,
  botsLogger,
  type BotsRuntimeState,
} from "./types.js";

export interface OutboundDeliveryOps {
  shouldUseTransientInteractionCard(bot: BotConfig, user: BotConfig): boolean;
  upsertTransientInteractionCard(
    bot: BotConfig,
    actor: BotActor,
    taskId: string,
    message: BotOutboundMessage,
  ): Promise<void>;
  finalizeTransientInteractionCard(actor: BotActor, fallback: BotOutboundMessage): Promise<boolean>;
  getGroupDeliverySender(
    bot: BotConfig,
    chatId: string,
    threadId?: string,
  ): ReturnType<typeof createGroupResultDelivery>;
  sendOutbound(
    bot: BotConfig,
    message: BotOutboundMessage,
    authorize?: () => Promise<boolean>,
  ): Promise<void>;
  releaseInboundDelivery(message: BotInboundMessage): void;
  enqueueInboundProcessing<T>(
    actor: BotActor,
    task: () => Promise<T>,
    control?: boolean,
  ): Promise<T>;
  markInboundDelivery(message: BotInboundMessage): boolean;
  sendTyping(bot: BotConfig, actor: BotActor): Promise<void>;
  stopInboundTyping(bot: BotConfig, actor: BotActor): Promise<void>;
  startTyping(bot: BotConfig, actor: BotActor, taskId: string): void;
  stopTyping(taskId: string): void;
  updateLiveStatusProgress(event: NibiStreamEvent): void;
  broadcastTaskListChange(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    taskId: string,
    event: BotTaskBroadcastPayload["event"],
    extras?: Partial<
      Pick<
        BotTaskBroadcastPayload,
        | "task"
        | "provider"
        | "configOptions"
        | "prompt"
        | "permissionRequest"
        | "elicitationRequest"
        | "requestId"
        | "error"
      >
    >,
  ): Promise<void>;
  broadcastTaskStreamEvent(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    event: NibiStreamEvent,
  ): Promise<void>;
}

export function createOutboundDeliveryOps(
  state: BotsRuntimeState,
  deps: {
    getActorContextKey: (actor: BotActor) => string;
    onDeliveryResult: (bot: BotConfig, deliveryError: string | undefined) => void;
    readMessageLocale: () => Promise<Locale | undefined>;
  },
): OutboundDeliveryOps {
  const waitForGroupDeliverySlot = createGroupDeliveryThrottle();

  function shouldUseTransientInteractionCard(bot: BotConfig, user: BotConfig): boolean {
    const adapter = state.providers[bot.provider];
    return (
      isFeishuBotProvider(bot.provider) &&
      normalizeBotReplyGranularity(bot.provider, user.replyMode) === "streaming_card" &&
      Boolean(adapter?.createTransientInteractionCard) &&
      Boolean(adapter?.updateTransientInteractionCard)
    );
  }

  async function upsertTransientInteractionCard(
    bot: BotConfig,
    actor: BotActor,
    taskId: string,
    message: BotOutboundMessage,
  ): Promise<void> {
    const adapter = state.providers[bot.provider];
    const key = deps.getActorContextKey(actor);
    const existing = state.transientInteractionCards.get(key);
    if (existing) {
      // 修复原因：交互推进时 POST 新卡再 DELETE 旧卡会显示撤回痕迹。
      // callback token 更新失败后的降级路径也只能 PATCH 原 message_id，保持单卡身份稳定。
      await adapter?.updateTransientInteractionCard?.(existing.bot, existing.handle, message);
      return;
    }
    const handle = await adapter?.createTransientInteractionCard?.(bot, message);
    if (!handle) return;
    state.transientInteractionCards.set(key, { bot, taskId, handle });
  }

  async function finalizeTransientInteractionCard(
    actor: BotActor,
    fallback: BotOutboundMessage,
  ): Promise<boolean> {
    const key = deps.getActorContextKey(actor);
    const existing = state.transientInteractionCards.get(key);
    if (!existing) return false;
    const adapter = state.providers[existing.bot.provider];
    try {
      // 修复原因：交互完成后撤回卡片会让问答和计划从聊天历史消失，用户无法回看
      // 决策上下文。终态只更新为无控件卡片并释放运行时句柄，后续交互会创建新卡。
      await adapter?.updateTransientInteractionCard?.(existing.bot, existing.handle, fallback);
    } catch (error) {
      botsLogger.warn(
        undefined,
        `finalize interaction card failed bot=${existing.bot.id} task=${existing.taskId}: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      state.transientInteractionCards.delete(key);
    }
    return true;
  }

  function getGroupDeliverySender(bot: BotConfig, chatId: string, threadId?: string) {
    const key = getBotConversationKey({ botId: bot.id, chatType: "group", chatId, threadId });
    const existing = state.groupDeliverySenders.get(key);
    if (existing) return existing;
    const authorized = async (result: BotGroupDelivery): Promise<boolean> => {
      const botState = (await state.repo.readState()).bots[key];
      const currentBot = findBot(await state.repo.readConfig(), bot.id);
      return Boolean(
        currentBot?.enabled &&
        (!result.appId || result.appId === currentBot.feishuAppId) &&
        (!result.contentParts ||
          !["cancelled", "discarded", "stopped"].includes(
            botState?.group?.inputs?.[result.sourceCommandId ?? ""]?.progress?.status ?? "",
          )) &&
        botState?.group?.enabled &&
        botState.group.ownerId === currentBot.providerUserId &&
        botState.activeTaskId === result.taskId &&
        botState.group.deliveries?.[result.id]?.status !== "invalidated" &&
        (!result.authorizationId || result.authorizationId === botState.group.authorizationId),
      );
    };
    const sender = createGroupResultDelivery({
      onSettled: async () => {
        await state.deps.broadcastService
          ?.send({ channel: "bots:group-state", payload: { botId: bot.id, chatId } })
          .catch(() => undefined);
      },
      read: async (id) => (await state.repo.readState()).bots[key]?.group?.deliveries?.[id],
      authorized,
      write: async (result) => {
        const operation = state.stateWriteTail
          .catch(() => undefined)
          .then(async () => {
            const currentState = await state.repo.readState();
            const context = currentState.bots[key];
            if (!context?.group) return;
            const invalidated =
              !context.group.enabled ||
              context.activeTaskId !== result.taskId ||
              (Boolean(result.authorizationId) &&
                context.group.authorizationId !== result.authorizationId) ||
              context.group.deliveries?.[result.id]?.status === "invalidated";
            currentState.bots[key] = {
              ...context,
              group: {
                ...context.group,
                deliveries: {
                  ...context.group.deliveries,
                  [result.id]: invalidated ? { ...result, status: "invalidated" } : result,
                },
              },
            };
            await state.repo.writeState(currentState);
          });
        state.stateWriteTail = operation;
        await operation;
        await state.deps.broadcastService
          ?.send({ channel: "bots:group-state", payload: { botId: bot.id, chatId } })
          .catch(() => undefined);
      },
      send: async (result) => {
        await waitForGroupDeliverySlot(`${bot.provider}:${chatId}`);
        if (!(await authorized(result))) {
          throw Object.assign(new Error("Group delivery authorization changed"), {
            deliveryRejected: true,
          });
        }
        const currentBot = findBot(await state.repo.readConfig(), bot.id);
        const adapter = currentBot && state.providers[currentBot.provider];
        if (!adapter || !currentBot) {
          throw Object.assign(new Error("Bot provider unavailable"), { deliveryRejected: true });
        }
        if (
          result.contentParts &&
          (currentBot.provider !== bot.provider || currentBot.feishuAppId !== result.appId)
        ) {
          throw Object.assign(new Error("Channel reply application changed"), {
            deliveryRejected: true,
          });
        }
        return adapter.send(currentBot, {
          botId: bot.id,
          provider: bot.provider,
          providerUserId: chatId,
          text: result.text,
          deliveryId: result.id,
          replyToMessageId: result.replyToMessageId,
          mentionedUserIds: result.mentionedUserIds,
          contentParts: result.contentParts,
          trace: result.trace,
          threadId: result.threadId ?? threadId,
          rootMessageId:
            result.rootMessageId ?? (await state.repo.readState()).bots[key]?.group?.rootMessageId,
        });
      },
    });
    state.groupDeliverySenders.set(key, sender);
    return sender;
  }

  async function sendOutbound(
    bot: BotConfig,
    message: BotOutboundMessage,
    authorize?: () => Promise<boolean>,
  ): Promise<void> {
    const conversationThreadId =
      message.conversationThreadId !== undefined
        ? (message.conversationThreadId ?? undefined)
        : message.threadId;
    if (isFeishuBotProvider(bot.provider) && message.groupTaskId && message.deliveryId) {
      const parts = splitFeishuText(message.text);
      const group = (await state.repo.readState()).bots[
        getBotConversationKey({
          botId: bot.id,
          chatType: "group",
          chatId: message.providerUserId,
          threadId: message.threadId,
          conversationThreadId: message.conversationThreadId,
        })
      ]?.group;
      const authorizationId = message.groupCard?.authorizationId ?? group?.authorizationId;
      for (const [index, text] of parts.entries()) {
        const id = createHash("sha256").update(`${message.deliveryId}:${index}`).digest("hex");
        const result: BotGroupDelivery = {
          authorizationId,
          id,
          taskId: message.groupTaskId,
          sourceCommandId: message.groupSourceCommandId,
          text,
          replyToMessageId: message.replyToMessageId,
          mentionedUserIds: index === 0 ? message.mentionedUserIds : undefined,
          threadId: message.threadId,
          rootMessageId: message.rootMessageId,
          status: "pending",
          updatedAt: Date.now(),
        };
        await getGroupDeliverySender(bot, message.providerUserId, conversationThreadId)(result);
      }
      return;
    }
    if (isFeishuBotProvider(bot.provider) && message.providerUserId.startsWith("oc_")) {
      await waitForGroupDeliverySlot(`${bot.provider}:${message.providerUserId}`);
    }
    // 定时任务也使用稳定群目标；等待发送额度之后重新检查启用状态。
    if (authorize && !(await authorize())) return;
    if (isFeishuBotProvider(bot.provider) && message.groupTaskId) {
      const groupState = (await state.repo.readState()).bots[
        getBotConversationKey({
          botId: bot.id,
          chatType: "group",
          chatId: message.providerUserId,
          threadId: message.threadId,
          conversationThreadId: message.conversationThreadId,
        })
      ];
      const currentBot = findBot(await state.repo.readConfig(), bot.id);
      if (
        !currentBot?.enabled ||
        !groupState?.group?.enabled ||
        groupState.group.ownerId !== currentBot.providerUserId ||
        groupState.activeTaskId !== message.groupTaskId
      ) {
        return;
      }
    }
    const adapter = state.providers[bot.provider];
    if (!adapter) return;
    if (bot.provider === "weixin") {
      const token = await state.deps.credentialService.load(
        weixinContextKey(bot, message.providerUserId),
      );
      if (token) message = { ...message, providerContextToken: token };
    }
    let handle: Awaited<ReturnType<BotProviderAdapter["send"]>>;
    try {
      handle = await adapter.send(bot, message);
      deps.onDeliveryResult(bot, undefined);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      const locale = await deps.readMessageLocale();
      deps.onDeliveryResult(
        bot,
        bot.provider === "weixin"
          ? locale === "en-US"
            ? `${detail}. Send a message to the bot in Weixin, then retry.`
            : `${detail}。请在微信给机器人发一条消息后重试。`
          : detail,
      );
      throw error;
    }
    if (
      message.selection?.action === "queue.cancel" &&
      message.groupSourceCommandId &&
      message.groupCard?.taskId &&
      handle?.providerMessageId
    ) {
      await state.queueCards
        .attach(
          JSON.stringify([
            bot.id,
            message.groupCard.chatId,
            message.groupCard.taskId,
            message.groupCard.authorizationId,
            message.groupSourceCommandId,
            message.groupCard.conversationThreadId !== undefined
              ? message.groupCard.conversationThreadId
              : message.groupCard.threadId,
          ]),
          handle.providerMessageId,
        )
        .catch((error) => {
          botsLogger.warn(
            undefined,
            `queue card catch-up failed: ${error instanceof Error ? error.message : String(error)}`,
          );
        });
    }
  }

  function buildInboundDeliveryKey(message: BotInboundMessage): string | null {
    const providerMessageId = message.actor.providerMessageId?.trim();
    if (!providerMessageId) return null;
    return [
      message.actor.botId,
      message.actor.provider,
      message.actor.chatId ?? message.actor.providerUserId,
      providerMessageId,
    ].join("::");
  }

  function releaseInboundDelivery(message: BotInboundMessage): void {
    const deliveryKey = buildInboundDeliveryKey(message);
    if (deliveryKey) state.recentInboundDeliveryAtByKey.delete(deliveryKey);
  }

  async function enqueueInboundProcessing<T>(
    actor: BotActor,
    task: () => Promise<T>,
    control = false,
  ): Promise<T> {
    // 控制请求独立串行，不能被等待附件或 admission 的普通输入挡住。
    const actorContextKey = `${getBotConversationKey(actor)}${control ? ":control" : ""}`;
    const previous =
      state.inboundProcessingQueuesByContext.get(actorContextKey) ?? Promise.resolve();
    let releaseQueue = (): void => undefined;
    const current = previous
      .catch(() => undefined)
      .then(
        () =>
          new Promise<void>((resolve) => {
            releaseQueue = resolve;
          }),
      );
    state.inboundProcessingQueuesByContext.set(actorContextKey, current);
    await previous.catch(() => undefined);
    try {
      // Bugfix: 同一个用户可能连续点击 AskUserQuestion 按钮或快速回复多条消息。
      // 这里按 actor 串行化入站处理，避免两个并发请求同时读取同一个 pendingElicitation 并重复 respondElicitation。
      return await task();
    } finally {
      releaseQueue();
      if (state.inboundProcessingQueuesByContext.get(actorContextKey) === current) {
        state.inboundProcessingQueuesByContext.delete(actorContextKey);
      }
    }
  }

  function pruneRecentInboundDeliveryDedupe(now: number): void {
    for (const [key, at] of state.recentInboundDeliveryAtByKey) {
      if (now - at >= BOT_INBOUND_DELIVERY_DEDUPE_TTL_MS) {
        state.recentInboundDeliveryAtByKey.delete(key);
      }
    }
  }

  function markInboundDelivery(message: BotInboundMessage): boolean {
    const now = Date.now();
    pruneRecentInboundDeliveryDedupe(now);
    const deliveryKey = buildInboundDeliveryKey(message);
    if (!deliveryKey) return true;
    if (state.recentInboundDeliveryAtByKey.has(deliveryKey)) return false;
    // Bugfix: 飞书 WebSocket 可能重投同一条 im.message.receive_v1，微信/Telegram 也可能在重试后重放同一 message id。
    // 普通消息有创建/发送任务的副作用，必须在进入业务处理前按 provider message id 幂等，避免同一句 hello 被执行两轮。
    state.recentInboundDeliveryAtByKey.set(deliveryKey, now);
    return true;
  }

  async function sendTyping(bot: BotConfig, actor: BotActor): Promise<void> {
    const adapter = state.providers[bot.provider];
    const targetId = actor.chatId ?? actor.providerUserId;
    if (!adapter?.sendTyping || !targetId) return;
    await adapter
      .sendTyping(bot, {
        providerUserId: targetId,
        providerMessageId: actor.providerMessageId,
        providerContextToken: actor.providerContextToken,
      })
      .catch(() => undefined);
  }

  async function stopInboundTyping(bot: BotConfig, actor: BotActor): Promise<void> {
    const adapter = state.providers[bot.provider];
    const targetId = actor.chatId ?? actor.providerUserId;
    if (!adapter?.stopTyping || !targetId || !actor.providerMessageId) return;
    const isLongRunningTyping = Array.from(state.typingTargets.values()).some(
      (typing) =>
        typing.bot.id === bot.id && typing.target.providerMessageId === actor.providerMessageId,
    );
    if (isLongRunningTyping) return;
    // Bugfix: 飞书 sendTyping 只负责给本次入站消息加 Typing reaction。
    // 短命令回复发送完成后必须按同一 messageId 显式删除，避免依赖定时兜底或等下一条命令清理。
    await adapter
      .stopTyping(bot, {
        providerUserId: targetId,
        providerMessageId: actor.providerMessageId,
        providerContextToken: actor.providerContextToken,
      })
      .catch(() => undefined);
  }

  function startTyping(bot: BotConfig, actor: BotActor, taskId: string): void {
    const adapter = state.providers[bot.provider];
    const targetId = actor.chatId ?? actor.providerUserId;
    if (
      !adapter ||
      !targetId ||
      state.typingTargets.has(taskId) ||
      state.typingIntervals.has(taskId)
    ) {
      return;
    }
    const target: BotTypingTarget = {
      providerUserId: targetId,
      providerMessageId: actor.providerMessageId,
      providerContextToken: actor.providerContextToken,
    };
    if (adapter.startTyping) {
      state.typingTargets.set(taskId, { bot, target });
      void adapter.startTyping(bot, target).catch(() => undefined);
      return;
    }
    if (adapter.sendTyping) {
      void adapter.sendTyping(bot, target).catch(() => undefined);
      state.typingIntervals.set(
        taskId,
        setInterval(() => {
          void adapter.sendTyping?.(bot, target).catch(() => undefined);
        }, BOT_TYPING_INTERVAL_MS),
      );
    }
  }

  function stopTyping(taskId: string): void {
    const activeTyping = state.typingTargets.get(taskId);
    if (activeTyping) {
      state.typingTargets.delete(taskId);
      const adapter = state.providers[activeTyping.bot.provider];
      void adapter?.stopTyping?.(activeTyping.bot, activeTyping.target).catch(() => undefined);
    }
    const intervalId = state.typingIntervals.get(taskId);
    if (!intervalId) return;
    clearInterval(intervalId);
    state.typingIntervals.delete(taskId);
  }

  function updateLiveStatusProgress(event: NibiStreamEvent): void {
    if (event.type === "agent_message_chunk" || event.type === "agent_thought_chunk") {
      const text = normalizeStatusProgressText(event.content);
      if (!text) return;
      const kind = event.type === "agent_message_chunk" ? "message" : "thought";
      const previous = state.liveStatusProgressByTaskId.get(event.taskId);
      state.liveStatusProgressByTaskId.set(event.taskId, {
        kind,
        text: truncateLiveStatusProgressText(
          previous?.kind === kind ? `${previous.text}${text}` : text,
        ),
      });
      return;
    }
    if (event.type === "tool_call" || event.type === "tool_call_update") {
      const text = formatStatusStreamToolProgress(event);
      if (text) state.liveStatusProgressByTaskId.set(event.taskId, { kind: "tool", text });
    }
  }

  async function broadcastTaskListChange(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    taskId: string,
    event: BotTaskBroadcastPayload["event"],
    extras: Partial<
      Pick<
        BotTaskBroadcastPayload,
        | "task"
        | "provider"
        | "configOptions"
        | "prompt"
        | "permissionRequest"
        | "elicitationRequest"
        | "requestId"
        | "error"
      >
    > = {},
  ): Promise<void> {
    await state.deps.broadcastService
      ?.send({
        channel: BOT_TASK_BROADCAST_CHANNEL,
        payload: {
          workspacePath: context.workspacePath,
          workspaceIdentity: context.workspaceIdentity,
          taskId,
          event,
          updatedAt: Date.now(),
          ...extras,
        },
      })
      .catch(() => undefined);
  }

  async function broadcastTaskStreamEvent(
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    event: NibiStreamEvent,
  ): Promise<void> {
    const payload: BotTaskStreamBroadcastPayload = {
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
      taskId: event.taskId,
      event,
      updatedAt: Date.now(),
    };
    await state.deps.broadcastService
      ?.send({ channel: BOT_TASK_STREAM_BROADCAST_CHANNEL, payload })
      .catch(() => undefined);
  }

  return {
    shouldUseTransientInteractionCard,
    upsertTransientInteractionCard,
    finalizeTransientInteractionCard,
    getGroupDeliverySender,
    sendOutbound,
    releaseInboundDelivery,
    enqueueInboundProcessing,
    markInboundDelivery,
    sendTyping,
    stopInboundTyping,
    startTyping,
    stopTyping,
    updateLiveStatusProgress,
    broadcastTaskListChange,
    broadcastTaskStreamEvent,
  };
}
