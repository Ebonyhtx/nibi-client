import { randomUUID } from "node:crypto";
import type {
  BotActor,
  BotCommand,
  BotContextState,
  BotInboundMessage,
  BotOutboundMessage,
  BotProvider,
  BotProviderCallbackResult,
  BotStructuredElicitationResponse,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findBot } from "../botConfigHelpers.js";
import { parseBotCommand } from "../commandParser.js";
import { getBotConversationKey } from "../groupSessions.js";
import { createOutbound, groupCardFor } from "./helpers.js";
import { botsLogger, type BotsRuntimeState } from "./types.js";

export interface BotsInboundAndShutdownOps {
  handleInboundMessage(message: BotInboundMessage): Promise<BotOutboundMessage[]>;
  handleProviderCallback(provider: BotProvider, payload: unknown): Promise<BotOutboundMessage[]>;
  handleProviderCallbackResponse(
    provider: BotProvider,
    payload: unknown,
  ): Promise<BotProviderCallbackResult>;
  getStorageIssues(): Promise<import("../bots.js").BotStorageIssue[]>;
  recoverStorage(issues: import("../bots.js").BotStorageIssue[]): Promise<void>;
  disposeAll(): void;
  disposeAllAndWait(): Promise<void>;
  startBackgroundTasks(): void;
}

export function createBotsInboundAndShutdownOps(
  state: BotsRuntimeState,
  deps: {
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    serializeStateWrite: (operation: () => Promise<void>) => Promise<void>;
    capturePrivateContextToken: (message: BotInboundMessage) => Promise<void>;
    handleStructuredElicitationResponse: (
      message: BotInboundMessage,
      response: BotStructuredElicitationResponse,
    ) => Promise<BotOutboundMessage[]>;
    resolvePendingSelectionCommand: (actor: BotActor, value: string) => BotCommand | null;
    clearPendingSelection: (actor: BotActor) => void;
    handleWeixinFirstActivation: (
      message: BotInboundMessage,
      command: BotCommand,
    ) => Promise<BotOutboundMessage[] | null>;
    dispatchBotCommand: (
      message: BotInboundMessage,
      command: BotCommand,
    ) => Promise<BotOutboundMessage[]>;
    admitAutoReplyTurn: (message: BotInboundMessage) => Promise<boolean>;
    receiveTopicMessage: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    enqueueInboundProcessing: <T>(
      actor: BotActor,
      task: () => Promise<T>,
      control?: boolean,
    ) => Promise<T>;
    processProviderCallback: (
      provider: BotProvider,
      payload: unknown,
    ) => Promise<BotProviderCallbackResult>;
    stopTyping: (taskId: string) => void;
    reconcilePrivateSynchronization: (botId: string) => Promise<void>;
    restoreGroupSynchronization: (context: BotContextState) => Promise<void>;
    ensureBotStorageMigrated: () => Promise<void>;
    telegramRuntime: {
      refresh(config?: import("@nibi/shared").BotsConfigFile): Promise<void>;
      scheduleRefresh?: () => void;
      dispose(): Promise<void>;
    };
    weixinRuntime: {
      refresh(config?: import("@nibi/shared").BotsConfigFile): Promise<void>;
      scheduleRefresh?: () => void;
      dispose(): Promise<void>;
    };
    feishuRuntime: {
      refresh(config?: import("@nibi/shared").BotsConfigFile): Promise<void>;
      scheduleRefresh?: () => void;
      dispose(): Promise<void>;
    };
  },
): BotsInboundAndShutdownOps {
  async function handleInboundMessage(message: BotInboundMessage): Promise<BotOutboundMessage[]> {
    if (state.shutdownPromise) return [];
    if (message.senderType === "app") {
      // 机器人只能使用真人已启用的群/话题；原生 @ 可触发普通群输入，不能获取控制权限。
      if (
        message.actor.chatType !== "group" ||
        message.groupCardAction ||
        message.elicitationResponse
      )
        return [];
      const topic = (await state.repo.readState()).bots[
        getBotConversationKey({ ...message.actor, conversationThreadId: undefined })
      ];
      if (!topic?.group?.enabled) return [];
      if (message.actor.threadId) {
        if (topic.group.topicActive !== true) return [];
      } else if (message.mentionedBot !== true || topic.group.chatMode === "topic") {
        return [];
      }
    }
    message = {
      ...message,
      actor: { ...message.actor, mentionedBot: message.mentionedBot === true },
    };
    if (
      message.actor.chatType === "group" &&
      message.mentionedBot === false &&
      !message.groupCardAction
    ) {
      const topic = (await state.repo.readState()).bots[
        getBotConversationKey({ ...message.actor, conversationThreadId: undefined })
      ];
      if (
        !message.actor.threadId ||
        topic?.group?.topicActive === false ||
        (!topic?.group?.topicActive &&
          message.topicRootIsCurrentBot !== true &&
          !state.topicContinuations.has(getBotConversationKey(message.actor)))
      )
        return [];
    }

    if (message.actor.chatType === "group" && message.actor.threadId) {
      const actor: BotActor = { ...message.actor, conversationThreadId: undefined };
      const storedState = await state.repo.readState();
      if (!storedState.bots[getBotConversationKey(actor)]) {
        // alias 仅用于一次性安全迁移检查，不能再把话题路由到默认任务。
        for (const candidate of Object.values(storedState.bots)) {
          const group = candidate.group;
          if (!group || candidate.botId !== actor.botId || group.chatId !== actor.chatId) continue;
          const alias = group.topicAliases?.[actor.threadId!];
          if (!alias) continue;
          // 默认会话可能已切换工作区；迁移检查必须使用旧任务自己的完整工作区身份。
          const workspace = group.taskWorkspaces?.[alias.taskId] ?? candidate;
          const service = await deps.resolveNibiTaskServiceForContext({
            ...candidate,
            ...workspace,
          });
          if (
            !service.getBotGroupTaskBlockReason ||
            (await service.getBotGroupTaskBlockReason({
              taskId: alias.taskId,
              workspacePath: workspace.workspacePath,
              workspaceIdentity: workspace.workspaceIdentity,
            }))
          ) {
            return [createOutbound(actor, "原话题任务仍在执行，请结束后重新接入话题。")];
          }
        }
      }
      message = { ...message, actor };
    }
    if (message.actor.chatType === "group" && !message.groupCardAction) {
      const parent = (await state.repo.readState()).bots[
        getBotConversationKey({
          ...message.actor,
          threadId: undefined,
          conversationThreadId: undefined,
        })
      ];
      // 专用话题群根事件可能缺失 thread_id，必须通过原生消息解析，不能进入默认任务。
      if (parent?.group?.enabled && parent.group.chatMode === "topic" && !message.actor.threadId) {
        const bot = findBot(await state.repo.readConfig(), message.botId);
        const resolve = bot && state.providers[bot.provider]?.resolveTopic;
        if (!bot || !resolve) throw new Error("Topic routing is unavailable");
        message = {
          ...message,
          actor: { ...message.actor, ...(await resolve(bot, message.actor)) },
        };
      }
    }
    if (
      message.actor.chatType === "group" &&
      !message.groupCardAction &&
      !message.elicitationResponse &&
      message.mentionedBot === false &&
      message.contentParts?.some((part) => part.type === "channelMention")
    ) {
      // 已接入话题曾把发给别人的任务也当成新指令；只记录补读边界，不触发停止或 CLI admission。
      if (message.actor.threadId)
        await deps.serializeStateWrite(async () => {
          const storedState = await state.repo.readState();
          const current = storedState.bots[getBotConversationKey(message.actor)];
          if (!current?.group?.enabled || current.group.topicActive !== true) return;
          const accepted = Object.values(current.group.inputs ?? {}).filter(
            (input) => input.admission === "accepted",
          );
          current.group.backgroundHistory = {
            revision: randomUUID(),
            checkpoint: current.group.backgroundHistory
              ? current.group.backgroundHistory.checkpoint
              : accepted.at(-1)?.source.messageId,
          };
          await state.repo.writeState(storedState);
        });
      return [];
    }
    // 机器人生成的 slash/审批文字只能作为输入材料，不能进入控制分支。
    const commandType =
      message.senderType === "app"
        ? "message"
        : parseBotCommand(message.commandText ?? message.text).type;
    const isGroupControl =
      message.actor.chatType === "group" &&
      (Boolean(message.elicitationResponse) ||
        [
          "queue.cancel",
          "stop",
          "topic.leave",
          "permission.respond",
          "approve",
          "deny",
          "elicitation.respond",
          "elicitation.submit",
        ].includes(commandType));
    const processInbound = async () => {
      await deps.capturePrivateContextToken(message);
      if (message.elicitationResponse) {
        return deps.handleStructuredElicitationResponse(message, message.elicitationResponse);
      }
      const parsedCommand = parseBotCommand(message.commandText ?? message.text);
      // 群主聊天也会进入此分发器；仅改外层 commandType 不能阻止机器人触发控制/数字选择。
      const command =
        message.senderType === "app"
          ? ({ type: "message", text: message.text } as const)
          : parsedCommand.type === "message"
            ? (deps.resolvePendingSelectionCommand(message.actor, parsedCommand.text) ??
              parsedCommand)
            : parsedCommand.type === "selection.cancel" &&
                message.actor.provider !== "weixin" &&
                (message.commandText ?? message.text).trim() === "0"
              ? (deps.clearPendingSelection(message.actor),
                { type: "message", text: message.text } as const)
              : parsedCommand;
      const weixinActivationReply = await deps.handleWeixinFirstActivation(message, command);
      if (weixinActivationReply) {
        await deps.capturePrivateContextToken(message);
        return weixinActivationReply;
      }
      return deps.dispatchBotCommand(message, command);
    };
    if (!(await deps.admitAutoReplyTurn(message))) return [];
    const replies =
      message.actor.chatType === "group" && message.actor.threadId && commandType === "message"
        ? await deps.receiveTopicMessage(message)
        : await deps.enqueueInboundProcessing(message.actor, processInbound, isGroupControl);
    if (message.actor.chatType !== "group") return replies;
    const current = (await state.repo.readState()).bots[getBotConversationKey(message.actor)];
    return replies.map((reply) =>
      reply.selection && current?.group?.authorizationId
        ? {
            ...reply,
            threadId: message.actor.threadId ?? current.group.threadId,
            rootMessageId: message.actor.rootMessageId ?? current.group.rootMessageId,
            groupCard: groupCardFor(message.actor, current),
          }
        : reply,
    );
  }

  async function handleProviderCallback(provider: BotProvider, payload: unknown) {
    return (await deps.processProviderCallback(provider, payload)).replies;
  }

  async function handleProviderCallbackResponse(provider: BotProvider, payload: unknown) {
    return deps.processProviderCallback(provider, payload);
  }

  function invalidateBotActivity(reason: string): string[] {
    state.storageGeneration += 1;
    state.topicPreparation.clear();
    const pendingTopicKeys = [...state.topicContinuations.keys()];
    for (const key of pendingTopicKeys) {
      state.topicGenerations.set(key, (state.topicGenerations.get(key) ?? 0) + 1);
      state.topicContinuations.get(key)?.cancel();
      for (const resolve of state.topicReplies.get(key)?.values() ?? []) resolve([]);
      state.topicReplies.get(key)?.clear();
    }
    for (const controller of state.streamingCardRequestControllers) {
      controller.abort(new Error(reason));
    }
    state.streamingCardRequestControllers.clear();
    for (const subscription of state.streamSubscriptions.values()) {
      subscription.dispose();
    }
    state.streamSubscriptions.clear();
    state.taskStreamHub.dispose();
    state.privateImTraces.clear();
    state.privateWatches.clear();
    state.failedPrivateDeliveries.clear();
    state.transientInteractionCards.clear();
    state.adminAttention.clear();
    for (const intervalId of state.typingIntervals.values()) {
      clearInterval(intervalId);
    }
    state.typingIntervals.clear();
    for (const [taskId] of state.typingTargets) {
      deps.stopTyping(taskId);
    }
    state.runningTasks.clear();
    state.liveStatusProgressByTaskId.clear();
    state.pendingRemoteReconnectsByKey.clear();
    state.recentRemoteReconnectAtByKey.clear();
    state.recentRemoteReconnectDeliveryAtByKey.clear();
    state.recentInboundDeliveryAtByKey.clear();
    state.automationDeliveryWarningAtByKey.clear();
    return pendingTopicKeys;
  }

  function disposeAll() {
    void disposeAllAndWait().catch((error: unknown) => {
      botsLogger.warn(
        undefined,
        `dispose Bot runtimes failed: ${error instanceof Error ? error.message : String(error)}`,
      );
    });
  }

  function disposeAllAndWait() {
    if (state.shutdownPromise) {
      return state.shutdownPromise;
    }
    state.memoryDiagnostics.dispose();
    // 材料下载可能晚于 Host 关闭返回；先同步失效，再回收上传侧的取消代次。
    const pendingTopicKeys = invalidateBotActivity("Bot service disposed.");
    const cancelUploads = (async () => {
      const states = (await state.repo.readState()).bots;
      await Promise.all(
        pendingTopicKeys.map(async (key) => {
          const context = states[key];
          if (!context?.activeTaskId) return;
          const taskService = await deps.resolveNibiTaskServiceForContext(context);
          await taskService.invalidateBotTopicInputs?.({
            taskId: context.activeTaskId,
            workspacePath: context.workspacePath,
            workspaceIdentity: context.workspaceIdentity,
          });
        }),
      );
    })();
    if (state.privateRecoveryTimer) clearInterval(state.privateRecoveryTimer);
    state.inboundProcessingQueuesByContext.clear();
    // Bugfix：host 的异步资源回收会优先调用 disposeAllAndWait。保留统一 Promise，确保并发关闭
    // 只执行一次，并在返回前等三类 Provider runtime 的请求、WebSocket 和跨进程锁全部收口。
    state.shutdownPromise = Promise.allSettled([
      cancelUploads,
      deps.telegramRuntime.dispose(),
      deps.weixinRuntime.dispose(),
      deps.feishuRuntime.dispose(),
    ]).then(() => undefined);
    return state.shutdownPromise;
  }

  function getStorageIssues() {
    return state.repo.getStorageIssues();
  }

  function recoverStorage(issues: import("../bots.js").BotStorageIssue[]): Promise<void> {
    if (state.storageRecoveryPromise) return state.storageRecoveryPromise;
    const recovery = (async () => {
      // 先失效旧准备和订阅，再等待渠道收口；不能把 dispose 放进状态队列，避免回调等待同一队列死锁。
      const pendingInputs = [...state.inboundProcessingQueuesByContext.values()];
      invalidateBotActivity("Bot activity invalidated.");
      await Promise.all([
        deps.telegramRuntime.dispose(),
        deps.weixinRuntime.dispose(),
        deps.feishuRuntime.dispose(),
      ]);
      await Promise.allSettled([
        ...pendingInputs,
        ...state.watchStarts.values(),
        ...state.privateReconciliations.values(),
      ]);
      await deps.serializeStateWrite(() => state.repo.recoverStorage(issues));
      state.botStorageMigrationPromise = null;
      state.bindCodes.clear();
      state.pendingSelectionsByContext.clear();
      state.pendingTaskSelectionsByContext.clear();
      state.pendingWorkspaceSelectionsByContext.clear();
      state.topicHistoryReady.clear();
      state.runtimeByBotId.clear();
    })();
    state.storageRecoveryPromise = recovery.finally(() => {
      state.storageRecoveryPromise = null;
      if (!state.shutdownPromise) {
        for (const runtime of [deps.telegramRuntime, deps.weixinRuntime, deps.feishuRuntime]) {
          if (runtime.scheduleRefresh) runtime.scheduleRefresh();
          else void runtime.refresh().catch(() => undefined);
        }
      }
    });
    return state.storageRecoveryPromise;
  }

  function startBackgroundTasks() {
    if (!state.runStartupBackgroundTasks) return;
    // 远端连接没有 Bot 专属事件源；只检查已存在的连接，不建立额外连接或重放历史。
    state.privateRecoveryTimer = setInterval(() => {
      if (state.shutdownPromise || state.storageRecoveryPromise || state.privateRecoveryPending)
        return;
      state.privateRecoveryPending = true;
      void state.repo
        .readState()
        .then(async (storedState) => {
          for (const context of Object.values(storedState.bots))
            if (!context.group) await deps.reconcilePrivateSynchronization(context.botId);
        })
        .catch(() => botsLogger.warn(undefined, "Private Bot recovery state unavailable"))
        .finally(() => {
          state.privateRecoveryPending = false;
        });
    }, 10_000);
    state.privateRecoveryTimer.unref();
    void deps.telegramRuntime.refresh();
    void deps.weixinRuntime.refresh();
    void deps.feishuRuntime.refresh();
    void deps
      .ensureBotStorageMigrated()
      .then(async () => {
        for (const context of Object.values((await state.repo.readState()).bots)) {
          await deps.restoreGroupSynchronization(context);
          if (!context.group) await deps.reconcilePrivateSynchronization(context.botId);
        }
      })
      .catch((error: unknown) => {
        // 首次读取失败必须可见，不能产生未处理 rejection；交互入口仍直接收到该错误。
        botsLogger.error(
          undefined,
          `Bot storage initialization failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      });
  }

  return {
    handleInboundMessage,
    handleProviderCallback,
    handleProviderCallbackResponse,
    getStorageIssues,
    recoverStorage,
    disposeAll,
    disposeAllAndWait,
    startBackgroundTasks,
  };
}
