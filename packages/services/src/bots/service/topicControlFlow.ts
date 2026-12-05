import type {
  BotActor,
  BotConfig,
  BotContextState,
  BotGroupInputStatus,
  BotInboundMessage,
  BotOutboundMessage,
  Locale,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findBot } from "../botConfigHelpers.js";
import { parseBotCommand } from "../commandParser.js";
import { getBotConversationKey, getBotStateKey } from "../groupSessions.js";
import { BotReplyError } from "../groupAdminAttention.js";
import { createTopicContinuation } from "../topicContinuation.js";
import { getWorkspaceKey } from "../workspaceHelpers.js";
import { createOutbound } from "./helpers.js";
import type {
  BotAuthorizedCommand,
  BotContextAuthResult,
  BotsRuntimeState,
  PreparedBotMessageContent,
  PreparedTopicMessage,
} from "./types.js";

export interface TopicControlFlowOps {
  stopTopicRun(
    context: BotContextState,
    executionId: string,
    sourceCommandId?: string,
  ): Promise<void>;
  cancelGroupTopicInputs(actor: BotActor): Promise<void>;
  cancelTopicInputs(actor: BotActor): Promise<void>;
  admitAutoReplyTurn(message: BotInboundMessage): Promise<boolean>;
  receiveTopicMessage(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
}

export function createTopicControlFlowOps(
  state: BotsRuntimeState,
  deps: {
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    serializeStateWrite: (operation: () => Promise<void>) => Promise<void>;
    updateGroupInputReaction: (
      bot: BotConfig,
      context: BotContextState,
      messageId: string | undefined,
      inputState: BotGroupInputStatus,
    ) => Promise<void>;
    withAuthorizedContext: (
      message: BotInboundMessage,
      requestedCommand: BotAuthorizedCommand,
    ) => Promise<BotContextAuthResult>;
    prepareBotMessageContent: (
      bot: BotConfig,
      message: BotInboundMessage,
      locale: Locale | undefined,
    ) => Promise<PreparedBotMessageContent>;
    administratorErrorReply: (
      actor: BotActor,
      bot: BotConfig | null | undefined,
      error: unknown,
      reply: BotOutboundMessage,
    ) => BotOutboundMessage;
    handleMessage: (
      message: BotInboundMessage,
      topicBatch?: PreparedTopicMessage[],
      isCurrent?: () => boolean,
    ) => Promise<BotOutboundMessage[]>;
  },
): TopicControlFlowOps {
  async function stopTopicRun(
    context: BotContextState,
    executionId: string,
    sourceCommandId?: string,
  ): Promise<void> {
    const taskId = context.activeTaskId;
    if (!taskId) return;
    const key = JSON.stringify([
      getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
      taskId,
      executionId,
    ]);
    const existing = state.topicStops.get(key);
    if (existing) return existing;
    const stopping = deps.resolveNibiTaskServiceForContext(context).then(async (service) => {
      if (!service.stopBotTopicExecution) throw new Error("Topic stop is unavailable");
      await service.stopBotTopicExecution({
        taskId,
        workspacePath: context.workspacePath,
        workspaceIdentity: context.workspaceIdentity,
        executionId,
      });
      if (sourceCommandId)
        await deps.serializeStateWrite(async () => {
          const storedState = await state.repo.readState();
          const latest = storedState.bots[getBotStateKey(context)];
          const input = latest?.group?.inputs?.[sourceCommandId];
          if (
            !input ||
            input.taskId !== taskId ||
            input.progress?.status === "done" ||
            input.progress?.status === "failed"
          )
            return;
          input.progress = {
            ...input.progress,
            status: "stopped",
            interruptionReason: "newMessage",
          };
          await state.repo.writeState(storedState);
        });
      if (sourceCommandId)
        await state.deps.broadcastService?.send({ channel: "bots:group-state", payload: {} });
    });
    state.topicStops.set(key, stopping);
    const release = () => {
      if (state.topicStops.get(key) === stopping) state.topicStops.delete(key);
    };
    void stopping.then(release, release);
    return stopping;
  }

  async function cancelTopicInputs(actor: BotActor): Promise<void> {
    const key = getBotConversationKey(actor);
    state.topicPreparation.clear(key);
    state.topicGenerations.set(key, (state.topicGenerations.get(key) ?? 0) + 1);
    state.topicHistoryReady.delete(key);
    state.topicContinuations.get(key)?.cancel();
    const cancelledIds = [...(state.topicReplies.get(key)?.keys() ?? [])];
    for (const resolve of state.topicReplies.get(key)?.values() ?? []) resolve([]);
    state.topicReplies.get(key)?.clear();
    const context = (await state.repo.readState()).bots[key];
    const bot = findBot(await state.repo.readConfig(), actor.botId);
    if (context && bot) {
      await Promise.all(
        cancelledIds.map((id) => deps.updateGroupInputReaction(bot, context, id, "cancelled")),
      );
    }
    if (context?.activeTaskId) {
      const service = await deps.resolveNibiTaskServiceForContext(context);
      if (!service.invalidateBotTopicInputs)
        throw new Error("Topic preparation cancellation is unavailable");
      await service.invalidateBotTopicInputs({
        taskId: context.activeTaskId,
        workspacePath: context.workspacePath,
        workspaceIdentity: context.workspaceIdentity,
      });
    }
    await state.publishTopicPreparation();
  }

  async function cancelGroupTopicInputs(actor: BotActor): Promise<void> {
    // 群级撤销必须覆盖所有话题，包括尚未创建任务、仍在准备历史的输入。
    const states = (await state.repo.readState()).bots;
    const keys = new Set([...Object.keys(states), ...state.topicContinuations.keys()]);
    await Promise.all(
      [...keys].flatMap((key) => {
        if (!key.startsWith("[")) return [];
        const [botId, chatId, threadId] = JSON.parse(key) as string[];
        return botId === actor.botId && chatId === actor.chatId && threadId
          ? [cancelTopicInputs({ ...actor, threadId, conversationThreadId: undefined })]
          : [];
      }),
    );
  }

  async function admitAutoReplyTurn(message: BotInboundMessage): Promise<boolean> {
    if (
      message.actor.chatType !== "group" ||
      message.groupCardAction ||
      message.elicitationResponse
    )
      return true;
    const id = message.actor.providerMessageId;
    if (!id) return message.senderType !== "app";
    let admitted = false;
    // 新消息 ID 去重不足以阻断两台机器人互答。必须在停止/准备前原子占用次数，
    // 与去重一起持久化；准备失败仍占一次，避免重投、并发和重启绕过上限。
    await deps.serializeStateWrite(async () => {
      const storedState = await state.repo.readState();
      const context = storedState.bots[getBotConversationKey(message.actor)];
      const group = context?.group;
      if (!group?.enabled) {
        admitted = message.senderType !== "app";
        return;
      }
      const bot = findBot(await state.repo.readConfig(), message.botId);
      if (!bot?.enabled || bot.providerUserId !== group.ownerId) return;
      if (
        !group.autoReplyGuard &&
        message.senderType !== "app" &&
        parseBotCommand(message.commandText ?? message.text).type !== "message"
      ) {
        admitted = true;
        return;
      }
      const guard = group.autoReplyGuard ?? { consecutive: 0, messageIds: [] };
      if (
        guard.messageIds.includes(id) ||
        Object.values(group.inputs ?? {}).some(
          (input) =>
            input.source.messageId === id ||
            input.source.messages?.some((original) => original.messageId === id),
        )
      ) {
        // 真人重试仍走原有准备/命令幂等流程，但不能重复恢复机器人额度。
        admitted = message.senderType !== "app";
        return;
      }
      if (
        message.senderType === "app" &&
        (guard.consecutive >= 5 ||
          (message.actor.threadId ? group.topicActive !== true : message.mentionedBot !== true))
      )
        return;
      group.autoReplyGuard = {
        consecutive: message.senderType === "app" ? guard.consecutive + 1 : 0,
        messageIds: [...guard.messageIds, id],
      };
      await state.repo.writeState(storedState);
      admitted = true;
    });
    return admitted;
  }

  async function receiveTopicMessage(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    const key = getBotConversationKey(message.actor);
    const id = message.actor.providerMessageId;
    if (!id) throw new Error("Topic message identity is missing");
    // 去重必须早于停止副作用；重投的已接收事件不能打断正在运行的新轮。
    const stored = (await state.repo.readState()).bots[key];
    if (
      Object.values(stored?.group?.inputs ?? {}).some(
        (input) =>
          input.source.messageId === id ||
          input.source.messages?.some((original) => original.messageId === id),
      )
    )
      return [];

    let replies = state.topicReplies.get(key);
    if (!replies) {
      replies = new Map();
      state.topicReplies.set(key, replies);
    }
    // 持久化接收去重在 handleMessage；这里只合并同时到达的同一事件。
    if (replies.has(id)) return [];
    const pendingReplies = replies;
    const result = new Promise<BotOutboundMessage[]>((resolve) => pendingReplies.set(id, resolve));
    let continuation = state.topicContinuations.get(key);
    if (!continuation) {
      const continuationGeneration = state.topicGenerations.get(key) ?? 0;
      const current = async () => (await state.repo.readState()).bots[key];
      let observedSourceCommandId: string | undefined;
      continuation = createTopicContinuation<PreparedTopicMessage>({
        readRunningRun: async () => {
          const context = await current();
          if (!context?.activeTaskId) return undefined;
          const service = await deps.resolveNibiTaskServiceForContext(context);
          if (!service.readBotTopicExecution)
            throw new Error("Topic runtime control is unavailable");
          const execution = await service.readBotTopicExecution({
            taskId: context.activeTaskId,
            workspacePath: context.workspacePath,
            workspaceIdentity: context.workspaceIdentity,
          });
          observedSourceCommandId = execution?.sourceCommandId;
          return execution?.executionId;
        },
        stopAndWait: async (executionId) => {
          const context = await current();
          if (!context?.activeTaskId) throw new Error("Topic task disappeared during stop");
          state.topicPreparation.setWaitingStop(key, true);
          await state.publishTopicPreparation();
          try {
            await stopTopicRun(context, executionId, observedSourceCommandId);
          } finally {
            if (continuationGeneration === (state.topicGenerations.get(key) ?? 0)) {
              state.topicPreparation.setWaitingStop(key, false);
              await state.publishTopicPreparation();
            }
          }
        },
        submit: async (batch) => {
          state.topicPreparation.update(
            key,
            batch.map((entry) => entry.message.actor.providerMessageId!),
            "preparing",
          );
          await state.publishTopicPreparation();
          const last = batch.at(-1)!;
          const combined = {
            ...last.message,
            text:
              batch.length === 1
                ? last.message.text
                : batch
                    .map(
                      ({ message: original }) =>
                        `${original.actor.displayName || original.actor.providerUserId}: ${original.text}`,
                    )
                    .join("\n\n"),
          };
          const isCurrent = () =>
            batch.every((entry) => entry.generation === (state.topicGenerations.get(key) ?? 0));
          const outgoing = await deps.handleMessage(combined, batch, isCurrent);
          const context = await current();
          const accepted = Object.values(context?.group?.inputs ?? {}).some(
            (input) =>
              input.admission === "accepted" &&
              input.source.messageId === last.message.actor.providerMessageId,
          );
          if (isCurrent() && !accepted && context) {
            const bot = findBot(await state.repo.readConfig(), message.botId);
            if (bot)
              await Promise.all(
                batch.map((entry) =>
                  deps.updateGroupInputReaction(
                    bot,
                    context,
                    entry.message.actor.providerMessageId,
                    "failed",
                  ),
                ),
              );
          }
          const ids = batch.map((entry) => entry.message.actor.providerMessageId!);
          if (isCurrent()) {
            if (accepted) state.topicPreparation.remove(key, ids);
            else
              state.topicPreparation.update(
                key,
                ids,
                "failed",
                outgoing.map((reply) => reply.text).join("\n"),
              );
            await state.publishTopicPreparation();
          }
          for (const entry of batch) {
            const messageId = entry.message.actor.providerMessageId!;
            pendingReplies.get(messageId)?.(entry === last ? outgoing : []);
            pendingReplies.delete(messageId);
          }
        },
        failed: async (ids, error) => {
          // 取消后的旧下载/停止异常不得修改新一代消息的状态或表情。
          if (continuationGeneration !== (state.topicGenerations.get(key) ?? 0)) return;
          state.topicPreparation.update(
            key,
            ids,
            "failed",
            error instanceof Error ? error.message : String(error),
          );
          await state.publishTopicPreparation();
          const context = await current();
          const bot = findBot(await state.repo.readConfig(), message.botId);
          if (context && bot)
            await Promise.all(
              ids.map((id) => deps.updateGroupInputReaction(bot, context, id, "failed")),
            );
          for (const messageId of ids) {
            pendingReplies.get(messageId)?.(
              error instanceof BotReplyError
                ? error.replies
                : [
                    deps.administratorErrorReply(
                      message.actor,
                      bot,
                      error,
                      createOutbound(
                        message.actor,
                        error instanceof Error ? error.message : String(error),
                      ),
                    ),
                  ],
            );
            pendingReplies.delete(messageId);
          }
        },
      });
      state.topicContinuations.set(key, continuation);
    }
    const generation = state.topicGenerations.get(key) ?? 0;
    const received = continuation.receive(id, async () => {
      const auth = await deps.withAuthorizedContext(message, "message");
      if (!auth.ok) throw new BotReplyError(auth.reply);
      if (generation !== (state.topicGenerations.get(key) ?? 0))
        throw new Error("Topic input cancelled");
      state.topicPreparation.add(key, message);
      await state.publishTopicPreparation();
      await deps.updateGroupInputReaction(auth.bot, auth.context, id, "waiting");
      return {
        message,
        generation,
        prepared: await deps.prepareBotMessageContent(auth.bot, message, auth.locale),
      };
    });
    if (!received) {
      pendingReplies.get(id)?.([]);
      pendingReplies.delete(id);
    }
    const active = continuation;
    void active.settled().finally(() => {
      if (pendingReplies.size === 0 && state.topicContinuations.get(key) === active) {
        state.topicContinuations.delete(key);
        state.topicReplies.delete(key);
      }
    });
    return result;
  }

  return {
    stopTopicRun,
    cancelGroupTopicInputs,
    cancelTopicInputs,
    admitAutoReplyTurn,
    receiveTopicMessage,
  };
}
