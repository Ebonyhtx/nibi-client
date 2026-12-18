import { randomUUID } from "node:crypto";
import {
  isFeishuBotProvider,
  type BotActor,
  type BotCommand,
  type BotConfig,
  type BotContextState,
  type BotDraftOptions,
  type BotInboundMessage,
  type BotOutboundMessage,
  type BotRuntimeInfo,
  type Locale,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findAuthorizedBot, findBot } from "../botConfigHelpers.js";
import { getBotConversationKey, getBotStateKey } from "../groupSessions.js";
import { getWorkspaceKey, isWorkspaceAllowed } from "../workspaceHelpers.js";
import { createOutbound, msg, weixinContextKey } from "./helpers.js";
import { botsLogger, type BotContextAuthResult, type BotsRuntimeState } from "./types.js";

export interface SyncAndActivationOps {
  taskStreamKey(context: BotContextState, actor: BotActor): string;
  reconcilePrivateSynchronization(botId: string): Promise<void>;
  capturePrivateContextToken(message: BotInboundMessage): Promise<void>;
  stopGroupSynchronization(context: BotContextState): void;
  restoreGroupSynchronization(context: BotContextState): Promise<void>;
  handleGroupActivation(
    message: BotInboundMessage,
    enabled: boolean,
  ): Promise<BotOutboundMessage[]>;
  handleGroupHistory(message: BotInboundMessage, enabled?: boolean): Promise<BotOutboundMessage[]>;
  writeDraftContext(
    context: BotContextState,
    draftOptions?: BotDraftOptions,
  ): Promise<BotContextState>;
  handleWeixinFirstActivation(
    message: BotInboundMessage,
    command: BotCommand,
  ): Promise<BotOutboundMessage[] | null>;
}

export function createSyncAndActivationOps(
  state: BotsRuntimeState,
  deps: {
    onDeliveryResult: (bot: BotConfig, deliveryError: string | undefined) => void;
    setRuntimeStatus: (status: BotRuntimeInfo) => void;
    serializeStateWrite: (operation: () => Promise<void>) => Promise<void>;
    readContext: (actor: BotActor, bot: BotConfig) => Promise<BotContextState | null>;
    writeContext: (
      context: BotContextState,
      updateAuthorization?: boolean,
      expectedTaskId?: string | null,
    ) => Promise<void>;
    administratorReply: (
      actor: BotActor,
      bot: Pick<BotConfig, "providerUserId">,
      reason: string,
      reply: BotOutboundMessage,
    ) => BotOutboundMessage;
    readMessageLocale: () => Promise<Locale | undefined>;
    isRemoteWorkspaceConnected: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<boolean>;
    resolveNibiTaskServiceForContext: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<INibiTaskService>;
    watchTaskStream: (
      bot: BotConfig,
      actor: BotActor,
      context: BotContextState,
      user: BotConfig,
    ) => Promise<void>;
    buildActiveTaskDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
    cancelGroupTopicInputs: (actor: BotActor) => Promise<void>;
    clearPrivatePendingSelectionsForBot: (botId: string) => void;
    withAuthorizedContext: (
      message: BotInboundMessage,
      requestedCommand: import("./types.js").BotAuthorizedCommand,
    ) => Promise<BotContextAuthResult>;
    buildHelpText: (locale: Locale | undefined, bot: BotConfig) => string;
  },
): SyncAndActivationOps {
  function privateSyncSupported(bot: BotConfig): boolean {
    return ["feishu", "lark", "telegram", "weixin"].includes(bot.provider);
  }

  function taskStreamKey(context: BotContextState, actor: BotActor): string {
    return [
      getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
      context.activeTaskId,
      getBotConversationKey(actor),
    ].join("::");
  }

  function stopGroupSynchronization(context: BotContextState): void {
    if (!context.group || !context.activeTaskId) return;
    const key = [
      getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
      context.activeTaskId,
      getBotStateKey(context),
    ].join("::");
    state.streamSubscriptions.get(key)?.dispose();
    state.streamSubscriptions.delete(key);
  }

  async function restorePrivateSynchronization(botId: string): Promise<void> {
    const generation = state.storageGeneration;
    const bot = findBot(await state.repo.readConfig(), botId);
    let context = (await state.repo.readState()).bots[botId];
    const recipient =
      bot?.provider === "weixin" ? context?.privateRecipientId : bot?.providerUserId;
    const valid =
      !state.shutdownPromise &&
      !state.storageRecoveryPromise &&
      bot?.enabled &&
      recipient &&
      privateSyncSupported(bot) &&
      context &&
      !context.group &&
      context.mode === "task" &&
      context.activeTaskId &&
      isWorkspaceAllowed(
        context.workspaceId ?? getWorkspaceKey(context.workspacePath, context.workspaceIdentity),
        bot.allowedWorkspaces,
      ) &&
      (await deps.isRemoteWorkspaceConnected(context));
    if (valid && context && !context.privateBindingId) {
      await deps.serializeStateWrite(async () => {
        const latestState = await state.repo.readState();
        const latest = latestState.bots[botId];
        if (latest && !latest.privateBindingId) {
          latestState.bots[botId] = { ...latest, privateBindingId: randomUUID() };
          await state.repo.writeState(latestState);
        }
      });
      context = (await state.repo.readState()).bots[botId];
    }
    const signature = valid
      ? JSON.stringify([
          context?.privateBindingId,
          bot?.provider,
          recipient,
          context?.activeTaskId,
          context?.workspacePath,
          context?.workspaceIdentity,
        ])
      : "";
    const existing = state.privateWatches.get(botId);
    if (existing && existing.signature !== signature) {
      state.streamSubscriptions.get(existing.key)?.dispose();
      state.streamSubscriptions.delete(existing.key);
      state.privateWatches.delete(botId);
      state.failedPrivateDeliveries.delete(botId);
      const runtime = state.runtimeByBotId.get(botId);
      if (runtime) {
        deps.setRuntimeStatus({
          ...runtime,
          deliveryRetryId: undefined,
          deliveryError: undefined,
        });
      }
    }
    if (!valid || !bot || !context || !signature || state.privateWatches.has(botId)) return;
    if (generation !== state.storageGeneration || state.storageRecoveryPromise) return;
    if (!(await deps.isRemoteWorkspaceConnected(context))) return;
    const taskService = await deps.resolveNibiTaskServiceForContext(context);
    const deleted = await taskService.listDeletedTaskIds?.({
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
    });
    if (deleted?.includes(context.activeTaskId!)) return;
    // 只读取权威快照以冷恢复，不提交输入，也不回放快照中的历史正文。
    await taskService.getTaskSnapshot({
      taskId: context.activeTaskId!,
      workspacePath: context.workspacePath,
      workspaceIdentity: context.workspaceIdentity,
      clientMode: "desktop-continuous",
    });
    if (
      state.shutdownPromise ||
      generation !== state.storageGeneration ||
      state.storageRecoveryPromise
    )
      return;
    const actor: BotActor = {
      botId,
      provider: bot.provider,
      providerUserId: recipient!,
      chatType: "private",
    };
    const key = taskStreamKey(context, actor);
    await deps.watchTaskStream(bot, actor, context, bot);
    state.privateWatches.set(botId, { signature, key });
  }

  async function reconcilePrivateSynchronization(botId: string): Promise<void> {
    const previous = state.privateReconciliations.get(botId) ?? Promise.resolve();
    const pending = previous
      .catch(() => undefined)
      .then(() => restorePrivateSynchronization(botId))
      .catch(async (error: unknown) => {
        const bot = findBot(await state.repo.readConfig(), botId);
        if (bot) deps.onDeliveryResult(bot, error instanceof Error ? error.message : String(error));
        botsLogger.warn(undefined, `Private Bot subscription failed bot=${botId}`);
      });
    state.privateReconciliations.set(botId, pending);
    try {
      await pending;
    } finally {
      if (state.privateReconciliations.get(botId) === pending) {
        state.privateReconciliations.delete(botId);
      }
    }
  }

  async function capturePrivateContextToken(message: BotInboundMessage): Promise<void> {
    if (message.actor.provider !== "weixin" || message.actor.chatType !== "private") return;
    const bot = findAuthorizedBot(await state.repo.readConfig(), message.actor);
    if (!bot || bot.id !== message.botId) return;
    const context = await deps.readContext(message.actor, bot);
    if (!context) return;
    // iLink 的 config.providerUserId 是机器人身份，不能把它当成出站接收人。
    await deps.serializeStateWrite(async () => {
      const currentState = await state.repo.readState();
      const latest = currentState.bots[bot.id];
      if (!latest) return;
      if (latest.privateRecipientId !== message.actor.providerUserId) {
        currentState.bots[bot.id] = {
          ...latest,
          privateRecipientId: message.actor.providerUserId,
          privateBindingId: randomUUID(),
        };
        await state.repo.writeState(currentState);
      }
    });
    if (message.actor.providerContextToken) {
      await state.deps.credentialService.save(
        weixinContextKey(bot, message.actor.providerUserId),
        message.actor.providerContextToken,
      );
    }
    await reconcilePrivateSynchronization(bot.id);
  }

  async function restoreGroupSynchronization(context: BotContextState): Promise<void> {
    if (!context.group?.enabled || !context.activeTaskId || state.shutdownPromise) return;
    const bot = findBot(await state.repo.readConfig(), context.botId);
    if (
      !bot?.enabled ||
      !isFeishuBotProvider(bot.provider) ||
      bot.providerUserId !== context.group.ownerId
    ) {
      return;
    }
    // 恢复仅订阅后续事件；远端断开时不建立新连接，也不重放已接收输入。
    if (!(await deps.isRemoteWorkspaceConnected(context))) return;
    await deps.watchTaskStream(
      bot,
      {
        botId: bot.id,
        provider: bot.provider,
        chatType: "group",
        chatId: context.group.chatId,
        threadId: context.group.threadId,
        rootMessageId: context.group.rootMessageId,
        providerUserId: context.group.ownerId,
      },
      context,
      { ...bot, currentOptions: context.group.currentOptions, replyMode: "summary_changes" },
    );
  }

  async function handleGroupActivation(
    message: BotInboundMessage,
    enabled: boolean,
  ): Promise<BotOutboundMessage[]> {
    const locale = await deps.readMessageLocale();
    const config = await state.repo.readConfig();
    const bot = findBot(config, message.botId);
    if (
      !bot?.enabled ||
      !isFeishuBotProvider(bot.provider) ||
      message.actor.chatType !== "group" ||
      !message.actor.chatId
    ) {
      return [createOutbound(message.actor, msg(locale, "privateChatOnly"))];
    }
    if (bot.providerUserId !== message.actor.providerUserId) {
      return [
        {
          ...deps.administratorReply(
            message.actor,
            bot,
            "owner-command",
            createOutbound(message.actor, msg(locale, "groupOwnerOnly")),
          ),
          callbackToastOnly: true,
        },
      ];
    }
    // 群启用不等于平台授权；首次与再次启用都提供同一权限入口。
    const activationValues = {
      permissionsUrl:
        bot.provider === "lark" ? "https://open.larksuite.com/app" : "https://open.feishu.cn/app",
    };
    const key = getBotConversationKey({
      ...message.actor,
      threadId: undefined,
      conversationThreadId: undefined,
    });
    const existing = (await state.repo.readState()).bots[key];
    if (existing?.group?.ownerId === bot.providerUserId) {
      if (existing.group.enabled !== enabled) {
        stopGroupSynchronization(existing);
        const updated = {
          ...existing,
          group: { ...existing.group, enabled, authorizationId: randomUUID() },
        };
        await deps.writeContext(updated, true);
        if (!enabled) await deps.cancelGroupTopicInputs(message.actor);
        if (enabled) {
          for (const candidate of Object.values((await state.repo.readState()).bots)) {
            if (candidate.botId === bot.id && candidate.group?.chatId === message.actor.chatId) {
              await restoreGroupSynchronization(candidate);
            }
          }
        }
      }
      return [
        createOutbound(
          message.actor,
          msg(locale, enabled ? "groupEnabled" : "groupDisabled", activationValues),
        ),
      ];
    }
    if (!enabled) return [createOutbound(message.actor, msg(locale, "groupDisabled"))];
    const privateContext = await deps.readContext(
      { ...message.actor, chatType: "private", chatId: undefined },
      bot,
    );
    if (!privateContext) {
      return [
        deps.administratorReply(
          message.actor,
          bot,
          "workspace",
          createOutbound(message.actor, msg(locale, "noWorkspaceAllowed")),
        ),
      ];
    }
    const inherited = await deps.buildActiveTaskDraftOptions(privateContext);
    const info = await state.providers[bot.provider]?.getGroupInfo?.(bot, message.actor.chatId);
    const context: BotContextState = {
      botId: bot.id,
      workspacePath: privateContext.workspacePath,
      workspaceIdentity: privateContext.workspaceIdentity,
      workspaceId: privateContext.workspaceId,
      mode: "draft",
      activeTaskId: null,
      updatedAt: Date.now(),
      draftOptions: { ...inherited, mode: "default" },
      group: {
        chatId: message.actor.chatId,
        chatMode: info?.chatMode,
        name: info?.name ?? message.actor.chatId,
        ownerId: bot.providerUserId!,
        enabled: true,
        authorizationId: randomUUID(),
        taskIds: [],
        currentOptions: {
          // 模型重构后需继承完整选择，旧 model/thoughtLevel 字段已不再持久化。
          modelSelection: bot.currentOptions.modelSelection,
          mode: "default",
        },
      },
    };
    await deps.writeContext(context, true);
    return [createOutbound(message.actor, msg(locale, "groupEnabled", activationValues))];
  }

  async function handleGroupHistory(
    message: BotInboundMessage,
    enabled?: boolean,
  ): Promise<BotOutboundMessage[]> {
    const auth = await deps.withAuthorizedContext(message, "workspace");
    if (!auth.ok) return auth.reply;
    if (!auth.context.group) {
      return [
        createOutbound(
          message.actor,
          auth.locale === "en-US"
            ? "Topic history is configured in a group."
            : "请在群里配置话题历史读取。",
        ),
      ];
    }
    const key = getBotConversationKey({
      ...message.actor,
      threadId: undefined,
      conversationThreadId: undefined,
    });
    let active = false;
    await deps.serializeStateWrite(async () => {
      const currentState = await state.repo.readState();
      const parent = currentState.bots[key];
      if (!parent?.group?.enabled || parent.group.ownerId !== message.actor.providerUserId) {
        throw new Error("Group authorization changed");
      }
      if (enabled !== undefined) {
        parent.group.historyEnabled = enabled;
        await state.repo.writeState(currentState);
        const epochKey = JSON.stringify([message.botId, parent.group.chatId]);
        state.groupHistoryEpoch.set(epochKey, (state.groupHistoryEpoch.get(epochKey) ?? 0) + 1);
      }
      active = parent.group.historyEnabled !== false;
    });
    if (enabled === false) await deps.cancelGroupTopicInputs(message.actor);
    return [
      createOutbound(
        message.actor,
        auth.locale === "en-US"
          ? active
            ? "Topic history enabled. The next topic input reconciles discussion history."
            : "Topic history is off. Topic input is paused."
          : active
            ? "已开启话题历史读取。下次话题输入会补齐讨论历史。"
            : "话题历史读取已关闭，话题输入已暂停。",
      ),
    ];
  }

  async function writeDraftContext(
    context: BotContextState,
    draftOptions?: BotDraftOptions,
  ): Promise<BotContextState> {
    // Bugfix: 新建草稿状态以前散落在 /new 和 /workspace 分支里，各自手写 activeTaskId=null。
    // workspace 切换后如果还带着旧 task/pending permission，Telegram 权限按钮会命中错误上下文。
    // 这里把“进入新任务草稿”的服务端状态变更收口到同一个 helper，避免跨 workspace 复用旧任务状态。
    const draftContext: BotContextState = {
      ...context,
      mode: "draft",
      activeTaskId: null,
      draftOptions,
      pendingPermissionOptions: undefined,
      pendingElicitation: undefined,
    };
    if (context.group) {
      const prefix = `${context.botId}::`;
      for (const key of state.pendingSelectionsByContext.keys()) {
        if (key.startsWith(prefix) && key.includes(`::${context.group.chatId}::`)) {
          state.pendingSelectionsByContext.delete(key);
          state.pendingTaskSelectionsByContext.delete(key);
          state.pendingWorkspaceSelectionsByContext.delete(key);
        }
      }
    } else {
      deps.clearPrivatePendingSelectionsForBot(context.botId);
    }
    await deps.writeContext(draftContext);
    stopGroupSynchronization(context);
    return draftContext;
  }

  async function handleWeixinFirstActivation(
    message: BotInboundMessage,
    command: BotCommand,
  ): Promise<BotOutboundMessage[] | null> {
    if (message.actor.provider !== "weixin" || command.type !== "message") {
      return null;
    }
    const currentState = await state.repo.readState();
    const existing = currentState.bots[message.botId];
    if (
      existing?.weixinActivatedAt ||
      existing?.draftOptions ||
      existing?.activeTaskId ||
      existing?.pendingPermissionOptions ||
      existing?.pendingElicitation
    ) {
      return null;
    }
    const auth = await deps.withAuthorizedContext(message, "help");
    if (!auth.ok) {
      return auth.reply;
    }
    if (auth.context.weixinActivatedAt) {
      return null;
    }
    // Bugfix: 微信扫码登录只返回 bot token/id，不返回可投递的用户 id。
    // 第一条微信入站消息用于建立会话目标，因此只回激活说明，不把“你好”这类激活文本误当成任务 prompt。
    await deps.writeContext({
      ...auth.context,
      weixinActivatedAt: Date.now(),
    });
    return [
      createOutbound(
        message.actor,
        [
          msg(auth.locale, "weixinActivatedWelcome"),
          deps.buildHelpText(auth.locale, auth.bot),
        ].join("\n\n"),
      ),
    ];
  }

  return {
    taskStreamKey,
    reconcilePrivateSynchronization,
    capturePrivateContextToken,
    stopGroupSynchronization,
    restoreGroupSynchronization,
    handleGroupActivation,
    handleGroupHistory,
    writeDraftContext,
    handleWeixinFirstActivation,
  };
}
