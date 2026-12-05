import { createHash, randomUUID } from "node:crypto";
import type {
  BotActor,
  BotConfig,
  BotContextState,
  BotGroupInputStatus,
  BotOutboundMessage,
  BotPendingElicitation,
  BotReplyGranularity,
  BotRuntimeInfo,
  BotTaskBroadcastPayload,
  Locale,
  NibiAssistantMessagePart,
  NibiStreamEvent,
  NibiTaskMeta,
  SelectionPrompt,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findBot } from "../botConfigHelpers.js";
import {
  formatBotAssistantReplyBlocks,
  formatBotPermissionRequestSummary,
  type BotAssistantReplyBlock,
  type BotReplyToolCallState,
} from "../replyFormatter.js";
import {
  formatBotPermissionOptionDescription,
  formatBotPermissionOptionLabel,
  isBotPermissionRejectOption,
  readLatestAssistantTurnChangeSummary,
  sortBotPermissionOptions,
} from "../statusFormatting.js";
import { getWorkspaceKey, isWorkspaceAllowed } from "../workspaceHelpers.js";
import { createOutbound, groupCardFor, msg, weixinContextKey } from "./helpers.js";
import type { createStreamingCardSession } from "./streamingCardController.js";
import type { BotsRuntimeState } from "./types.js";

export interface TaskStreamDeliveryDeps {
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
  broadcastTaskListChange: (
    context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    taskId: string,
    event: BotTaskBroadcastPayload["event"],
    extras?: Partial<
      Pick<BotTaskBroadcastPayload, "task" | "permissionRequest" | "requestId" | "error">
    >,
  ) => Promise<void>;
  updateGroupInputReaction: (
    bot: BotConfig,
    context: BotContextState,
    messageId: string | undefined,
    status: BotGroupInputStatus,
  ) => Promise<void>;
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
}

export interface StreamOutboundTurnHandle {
  bot: BotConfig;
  actor: BotActor;
  context: BotContextState;
  persistentPrivate: boolean;
  bindingId: string | undefined;
  automationGroupKey: string | null;
  automationAuthorizationId: string | undefined;
  isDisposed: () => boolean;
  isPrivateDeliveryFailed: () => boolean;
  setPrivateDeliveryFailed: (failed: boolean) => void;
  isImInteractionRun: () => boolean;
  getResultRunId: () => string;
  getResultSourceCommandId: () => string | undefined;
  nextResultPart: () => number;
  getResultPart: () => number;
  getResultMentionedUserIds: () => string[] | undefined;
}

export function privateSyncSupported(bot: BotConfig): boolean {
  return ["feishu", "lark", "telegram", "weixin"].includes(bot.provider);
}

export async function isPrivateAuthorizedForStream(
  state: BotsRuntimeState,
  params: {
    bot: BotConfig;
    actor: BotActor;
    context: BotContextState;
    persistentPrivate: boolean;
    bindingId: string | undefined;
  },
): Promise<boolean> {
  const { bot, actor, context, persistentPrivate, bindingId } = params;
  if (!persistentPrivate) {
    if (context.group) return true;
    const currentBot = findBot(await state.repo.readConfig(), bot.id);
    return Boolean(
      currentBot?.enabled &&
      currentBot.provider === bot.provider &&
      currentBot.providerUserId === bot.providerUserId &&
      currentBot.credentialRef === bot.credentialRef,
    );
  }
  const currentBot = findBot(await state.repo.readConfig(), bot.id);
  const latest = (await state.repo.readState()).bots[bot.id];
  const recipient =
    currentBot?.provider === "weixin" ? latest?.privateRecipientId : currentBot?.providerUserId;
  return Boolean(
    currentBot?.enabled &&
    currentBot.provider === bot.provider &&
    recipient === actor.providerUserId &&
    latest &&
    latest.privateBindingId === bindingId &&
    isWorkspaceAllowed(
      latest.workspaceId ?? getWorkspaceKey(latest.workspacePath, latest.workspaceIdentity),
      currentBot.allowedWorkspaces,
    ) &&
    latest?.activeTaskId === context.activeTaskId &&
    getWorkspaceKey(latest.workspacePath, latest.workspaceIdentity) ===
      getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
  );
}

export async function sendTaskStreamOutbound(
  state: BotsRuntimeState,
  deps: Pick<TaskStreamDeliveryDeps, "readMessageLocale" | "onDeliveryResult" | "sendOutbound">,
  handle: StreamOutboundTurnHandle,
  targetBot: BotConfig,
  message: BotOutboundMessage,
): Promise<void> {
  const {
    bot,
    actor,
    context,
    persistentPrivate,
    bindingId,
    automationGroupKey,
    automationAuthorizationId,
  } = handle;
  if (handle.isDisposed() && (context.group || persistentPrivate)) return;
  if (
    !(await isPrivateAuthorizedForStream(state, {
      bot,
      actor,
      context,
      persistentPrivate,
      bindingId,
    }))
  )
    return;
  if (handle.isPrivateDeliveryFailed()) return;
  if (
    persistentPrivate &&
    bot.provider === "weixin" &&
    !handle.isImInteractionRun() &&
    !(await state.deps.credentialService.load(weixinContextKey(bot, actor.providerUserId)))
  ) {
    handle.setPrivateDeliveryFailed(true);
    const locale = await deps.readMessageLocale();
    deps.onDeliveryResult(
      bot,
      locale === "en-US"
        ? "Send a message to the bot in Weixin, then retry."
        : "请在微信给机器人发一条消息后重试。",
    );
    return;
  }
  if (automationGroupKey) {
    const current = (await state.repo.readState()).bots[automationGroupKey]?.group;
    const currentBot = findBot(await state.repo.readConfig(), bot.id);
    if (
      !current?.enabled ||
      !currentBot?.enabled ||
      current.ownerId !== currentBot.providerUserId ||
      current.authorizationId !== automationAuthorizationId
    ) {
      return;
    }
  }
  try {
    const resultRunId = handle.getResultRunId();
    const mentionedUserIds = handle.getResultMentionedUserIds();
    await deps.sendOutbound(
      targetBot,
      context.group
        ? {
            ...message,
            groupTaskId: context.activeTaskId!,
            threadId: actor.threadId ?? context.group.threadId,
            rootMessageId: actor.rootMessageId ?? context.group.rootMessageId,
            conversationThreadId: actor.conversationThreadId,
            groupSourceCommandId: handle.getResultSourceCommandId(),
            groupCard: groupCardFor(actor, context),
            replyToMessageId: actor.providerMessageId,
            mentionedUserIds:
              message.mentionedUserIds ??
              (message.selection || handle.getResultPart() === 0 ? mentionedUserIds : undefined),
            ...(!message.selection && resultRunId
              ? {
                  deliveryId: createHash("sha256")
                    .update(
                      JSON.stringify([
                        bot.id,
                        context.group.chatId,
                        context.activeTaskId,
                        resultRunId,
                        handle.nextResultPart(),
                      ]),
                    )
                    .digest("hex"),
                }
              : {}),
            // 来源保留在关联元数据中；拼进正文会产生多余的 Desktop／Mobile Web 标签。
            text: message.text,
          }
        : message,
      automationGroupKey
        ? async () => {
            const current = (await state.repo.readState()).bots[automationGroupKey]?.group;
            const currentBot = findBot(await state.repo.readConfig(), bot.id);
            return Boolean(
              current?.enabled &&
              currentBot?.enabled &&
              current.ownerId === currentBot.providerUserId &&
              current.authorizationId === automationAuthorizationId,
            );
          }
        : undefined,
    );
  } catch (error) {
    if (!persistentPrivate) throw error;
    handle.setPrivateDeliveryFailed(true);
  }
}

export async function handleGroupTurnSteerStatusEvent(
  deps: Pick<
    TaskStreamDeliveryDeps,
    "updateGroupInputReaction" | "readMessageLocale" | "sendOutbound"
  >,
  params: {
    bot: BotConfig;
    actor: BotActor;
    context: BotContextState;
    latest: BotContextState;
    event: Extract<NibiStreamEvent, { type: "turn_steer_status" }>;
  },
): Promise<void> {
  const { bot, actor, context, latest, event } = params;
  if (!latest.group || !context.group) return;
  for (const id of event.pendingInputIds ?? []) {
    const input = latest.group.inputs?.[id];
    if (!input || input.taskId !== context.activeTaskId) continue;
    await deps.updateGroupInputReaction(
      bot,
      context,
      input.source.messageId,
      event.reason === "session_resumed" ? "discarded" : "cancelled",
    );
    // 话题不再提供排队/Steer 交互；旧运行丢弃事件只更新原输入状态与表情。
    if (latest.group.threadId) continue;
    const locale = await deps.readMessageLocale();
    const text =
      event.reason === "session_resumed"
        ? locale === "en-US"
          ? "Queued input was discarded after runtime restart; it was not executed."
          : "排队输入已在运行时重启后丢弃，未执行。"
        : locale === "en-US"
          ? "Queued input was removed or rejected; it will not execute."
          : "排队输入已删除或被拒绝，不会执行。";
    const inputActor: BotActor = {
      ...actor,
      providerUserId: input.source.senderId,
      providerMessageId: input.source.messageId,
      mentionedBot: input.source.mentionedBot,
      threadId: input.source.threadId ?? context.group.threadId,
      rootMessageId: input.source.rootMessageId ?? context.group.rootMessageId,
      conversationThreadId: context.group.threadId ?? null,
    };
    await deps.sendOutbound(bot, {
      ...createOutbound(inputActor, text),
      groupTaskId: context.activeTaskId!,
      groupCard: groupCardFor(inputActor, context),
      replyToMessageId: input.source.messageId,
      deliveryId: createHash("sha256")
        .update(`${id}:${event.status}:${event.reason}`)
        .digest("hex"),
    });
  }
}

export async function handlePermissionRequestStreamEvent(
  state: BotsRuntimeState,
  deps: Pick<
    TaskStreamDeliveryDeps,
    | "readMessageLocale"
    | "stopTyping"
    | "broadcastTaskListChange"
    | "writeContext"
    | "createSelectionReply"
    | "shouldUseTransientInteractionCard"
    | "upsertTransientInteractionCard"
    | "administratorReply"
  >,
  params: {
    bot: BotConfig;
    user: BotConfig;
    actor: BotActor;
    context: BotContextState;
    event: Extract<NibiStreamEvent, { type: "permission_request" }>;
    streamingCard: ReturnType<typeof createStreamingCardSession>;
    sendTaskOutbound: (targetBot: BotConfig, message: BotOutboundMessage) => Promise<void>;
  },
): Promise<void> {
  const { bot, user, actor, context, event, streamingCard, sendTaskOutbound } = params;
  const locale = await deps.readMessageLocale();
  deps.stopTyping(event.taskId);
  await streamingCard.seal();
  await deps.broadcastTaskListChange(context, event.taskId, "permission_request", {
    permissionRequest: event,
  });
  // Bugfix: UI 会把 Nibi Agent 原始权限选项规整成“允许/始终允许/拒绝”的固定顺序和文案；
  // 机器人之前直接展示 provider 原始英文 name，还额外加取消按钮，导致同一个权限请求在飞书和 UI 看起来不一致。
  const permissionOptions = sortBotPermissionOptions(event.options);
  const permissionSelection: SelectionPrompt = {
    id: `permission-${event.requestId}`,
    title: formatBotPermissionRequestSummary(event, {
      locale,
      workspacePath: context.workspacePath,
    }),
    action: "permission.respond",
    showCancel: false,
    options: permissionOptions.map((option) => ({
      id: isBotPermissionRejectOption(option)
        ? `/deny ${event.requestId}`
        : `/approve ${event.requestId} ${option.optionId}`,
      label: formatBotPermissionOptionLabel(option, locale),
      description: formatBotPermissionOptionDescription(option, event, locale),
    })),
  };
  // Bugfix: Telegram callback_data 只有 64 字节，真实 toolCallId/requestId 可能过长。
  // 因此按钮只回传短序号，真实 requestId/optionId 暂存在当前 bot context 中再解析。
  const pendingPermissionOptions = permissionOptions.map((option) => ({
    requestId: event.requestId,
    optionId: option.optionId,
    command: isBotPermissionRejectOption(option) ? ("deny" as const) : ("approve" as const),
    label: formatBotPermissionOptionLabel(option, locale),
    response: option.response,
  }));
  Object.assign(context, { pendingPermissionOptions });
  await deps.writeContext({ ...context, pendingPermissionOptions }, false, context.activeTaskId);
  const [permissionReply] = await deps.createSelectionReply(
    actor,
    permissionSelection,
    await deps.readMessageLocale(),
  );
  if (permissionReply) {
    if (deps.shouldUseTransientInteractionCard(bot, user)) {
      // 原因：Feishu 群配置归一化后也会走临时卡分支，不能因此跳过群卡授权字段。
      await deps.upsertTransientInteractionCard(
        bot,
        actor,
        event.taskId,
        context.group
          ? {
              ...permissionReply,
              mentionedUserIds: state.adminAttention.mention(
                actor,
                bot.providerUserId,
                `permission:${event.taskId}:${event.requestId}`,
              ),
              groupTaskId: context.activeTaskId!,
              groupCard: groupCardFor(actor, context),
            }
          : permissionReply,
      );
    } else {
      await sendTaskOutbound(
        bot,
        context.group
          ? deps.administratorReply(
              actor,
              bot,
              `permission:${event.taskId}:${event.requestId}`,
              permissionReply,
            )
          : permissionReply,
      );
    }
  }
}

export async function handleTerminalStreamEvent(
  state: BotsRuntimeState,
  deps: Pick<
    TaskStreamDeliveryDeps,
    | "updateGroupInputReaction"
    | "stopTyping"
    | "clearPendingElicitationSelection"
    | "writeContext"
    | "getActorContextKey"
    | "finalizeTransientInteractionCard"
    | "createCompletedElicitationOutbound"
    | "readMessageLocale"
    | "readTerminalTaskMeta"
    | "broadcastTaskListChange"
    | "createAssistantReplyBlocks"
  >,
  params: {
    bot: BotConfig;
    actor: BotActor;
    context: BotContextState;
    nibiTaskService: INibiTaskService;
    event: Extract<NibiStreamEvent, { type: "task_complete" | "task_error" }>;
    streamSubscriptionKey: string;
    persistentPrivate: boolean;
    resultSourceCommandId: string | undefined;
    getMode: () => BotReplyGranularity;
    assistantParts: readonly NibiAssistantMessagePart[];
    toolCalls: ReadonlyMap<string, BotReplyToolCallState>;
    streamingCard: ReturnType<typeof createStreamingCardSession>;
    flushAssistantReplyBuffer: (force?: boolean) => Promise<void>;
    sendTaskOutbound: (targetBot: BotConfig, message: BotOutboundMessage) => Promise<void>;
    hasSentAnyAssistantReply: () => boolean;
    markSentAnyAssistantReply: () => void;
  },
): Promise<void> {
  const {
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
  } = params;
  if (context.group) {
    await deps.updateGroupInputReaction(
      bot,
      context,
      actor.providerMessageId,
      event.type === "task_error"
        ? "failed"
        : /stop|cancel|interrupt|abort/iu.test(event.stopReason)
          ? "stopped"
          : "done",
    );
  }
  state.privateImTraces.delete(JSON.stringify([streamSubscriptionKey, event.traceId]));
  state.runningTasks.delete(event.taskId);
  state.liveStatusProgressByTaskId.delete(event.taskId);
  deps.stopTyping(event.taskId);
  if (context.pendingElicitation?.taskId === event.taskId) {
    deps.clearPendingElicitationSelection(context.pendingElicitation);
    await deps.writeContext(
      { ...context, pendingElicitation: undefined },
      false,
      context.activeTaskId,
    );
  }
  const transientCard = state.transientInteractionCards.get(deps.getActorContextKey(actor));
  if (transientCard?.taskId === event.taskId) {
    const pendingElicitation = context.pendingElicitation;
    await deps.finalizeTransientInteractionCard(
      actor,
      pendingElicitation
        ? deps.createCompletedElicitationOutbound(
            actor,
            pendingElicitation,
            await deps.readMessageLocale(),
            "cancel",
          )
        : createOutbound(
            actor,
            event.type === "task_error"
              ? msg(await deps.readMessageLocale(), "taskFailed", { message: event.error })
              : msg(await deps.readMessageLocale(), "received"),
          ),
    );
  }
  // Bugfix: Nibi Agent 终态事件可能先于 task index/meta 落盘广播到 Bots。
  // 如果这里立刻用旧 meta 更新 sidebar，随后列表再刷新到终态 meta，会出现状态/摘要跳一下。
  // 因此终态广播前短重试读取一次稳定 meta，尽量用同一帧完成 UI 增量更新。
  const completedTask = await deps
    .readTerminalTaskMeta(context, event.taskId, event.type)
    .catch(() => null);
  await deps.broadcastTaskListChange(
    context,
    event.taskId,
    event.type === "task_error" ? "error" : "completed",
    {
      ...(completedTask ? { task: completedTask } : {}),
      ...(event.type === "task_error" ? { error: event.error } : {}),
    },
  );
  if (!context.group && !persistentPrivate) {
    state.streamSubscriptions.get(streamSubscriptionKey)?.dispose();
    state.streamSubscriptions.delete(streamSubscriptionKey);
  }
  if (event.type === "task_error") {
    if (streamingCard.supportsStreamingCardReply()) {
      streamingCard.setStatus("error");
      if (!streamingCard.hasMessageText()) {
        streamingCard.appendMessages([
          msg(await deps.readMessageLocale(), "taskFailed", { message: event.error }),
        ]);
      }
      await streamingCard.sync(event.type, true);
      return;
    }
    await sendTaskOutbound(
      bot,
      createOutbound(
        actor,
        msg(await deps.readMessageLocale(), "taskFailed", { message: event.error }),
      ),
    );
    return;
  }
  if (context.group && /stop|cancel|interrupt|abort/iu.test(event.stopReason)) {
    // 停止通知会触发群内其他机器人继续回复；主聊天与话题统一静默，前面的状态清理仍保留。
    return;
  }
  const mode = getMode();
  const locale = await deps.readMessageLocale();
  const completedSnapshot = await nibiTaskService
    .getTaskSnapshot({
      taskId: event.taskId,
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
    })
    .catch(() => null);
  const latestTurnChangeSummary = readLatestAssistantTurnChangeSummary(completedSnapshot);
  if (streamingCard.supportsStreamingCardReply()) {
    const changeSummaryMessages = formatBotAssistantReplyBlocks(
      deps.createAssistantReplyBlocks([], new Map(), mode, latestTurnChangeSummary),
      { workspacePath: context.workspacePath, locale },
    );
    if (changeSummaryMessages.length > 0) streamingCard.appendMessages(changeSummaryMessages);
    streamingCard.setStatus("completed");
    await streamingCard.sync(event.type, true);
    params.markSentAnyAssistantReply();
    return;
  }
  let replyMessages: string[] = [];
  if (mode === "summary_changes") {
    const replyBlocks = deps.createAssistantReplyBlocks(
      assistantParts,
      toolCalls,
      mode,
      latestTurnChangeSummary,
    );
    replyMessages = formatBotAssistantReplyBlocks(replyBlocks, {
      workspacePath: context.workspacePath,
      locale,
    });
  } else {
    await flushAssistantReplyBuffer(true);
    const changeSummaryBlocks = deps.createAssistantReplyBlocks(
      [],
      new Map(),
      mode,
      latestTurnChangeSummary,
    );
    replyMessages = formatBotAssistantReplyBlocks(changeSummaryBlocks, {
      workspacePath: context.workspacePath,
      locale,
    });
  }
  if (replyMessages.length === 0 && !params.hasSentAnyAssistantReply()) {
    const source = resultSourceCommandId
      ? context.group?.inputs?.[resultSourceCommandId]?.source
      : undefined;
    // 无 @ 续聊允许模型不参与，空输出不能再被“任务已完成”兜底变成抢答。
    if (
      context.group?.threadId &&
      source?.botIdentity &&
      source.mentionedBot === false &&
      !source.messages?.some((message) => message.mentionedBot === true)
    ) {
      return;
    }
    await sendTaskOutbound(
      bot,
      createOutbound(actor, locale === "en-US" ? "Task completed." : "任务已完成。"),
    );
    return;
  }
  for (const text of replyMessages) {
    params.markSentAnyAssistantReply();
    await sendTaskOutbound(bot, createOutbound(actor, text));
  }
}

export async function recordFailedPrivateStreamDelivery(
  state: BotsRuntimeState,
  deps: Pick<
    TaskStreamDeliveryDeps,
    "readMessageLocale" | "createAssistantReplyBlocks" | "setRuntimeStatus"
  >,
  params: {
    bot: BotConfig;
    actor: BotActor;
    context: BotContextState;
    bindingId: string | undefined;
    event: Extract<NibiStreamEvent, { type: "task_complete" | "task_error" }>;
    assistantParts: readonly NibiAssistantMessagePart[];
    toolCalls: ReadonlyMap<string, BotReplyToolCallState>;
  },
): Promise<void> {
  const { bot, actor, context, bindingId, event, assistantParts, toolCalls } = params;
  const locale = await deps.readMessageLocale();
  const texts = formatBotAssistantReplyBlocks(
    deps.createAssistantReplyBlocks(assistantParts, toolCalls, "assistant_changes", undefined),
    { workspacePath: context.workspacePath, locale },
  );
  const text =
    texts.join("\n\n") || (event.type === "task_error" ? event.error : msg(locale, "received"));
  const id = randomUUID();
  state.failedPrivateDeliveries.set(bot.id, {
    id,
    bindingId,
    taskId: context.activeTaskId!,
    message: createOutbound(actor, text),
    sending: false,
  });
  const runtime = state.runtimeByBotId.get(bot.id);
  deps.setRuntimeStatus({
    botId: bot.id,
    provider: bot.provider,
    status: runtime?.status ?? "idle",
    deliveryRetryId: id,
  });
}
