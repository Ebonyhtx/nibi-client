import { randomUUID } from "node:crypto";
import type {
  BotActor,
  BotConfig,
  BotContextState,
  BotDraftOptions,
  BotOutboundMessage,
  BotRuntimeInfo,
  BotWorkspaceRef,
  BotsConfigFile,
  BotsStateFile,
} from "@nibi/shared";
import { readProjectCatalog, type ProjectCatalogSnapshot } from "#src/project-catalog/index.js";
import { findBot } from "../botConfigHelpers.js";
import { BotAdminRequiredError } from "../groupAdminAttention.js";
import { getBotConversationKey, getBotStateKey } from "../groupSessions.js";
import {
  createWorkspaceRef,
  firstAllowedWorkspace,
  getWorkspaceKey,
  normalizeConfiguredAllowedWorkspaces,
} from "../workspaceHelpers.js";
import { weixinContextKey } from "./helpers.js";
import type { BotsRuntimeState } from "./types.js";

export interface ContextPersistenceOps {
  onDeliveryResult(bot: BotConfig, deliveryError: string | undefined): void;
  setRuntimeStatus(status: BotRuntimeInfo): void;
  readTelegramOffset(botId: string): Promise<number | undefined>;
  writeTelegramOffset(botId: string, offset: number): Promise<void>;
  readWeixinGetUpdatesBuf(botId: string): Promise<string | undefined>;
  writeWeixinGetUpdatesBuf(botId: string, buf: string): Promise<void>;
  readContext(actor: BotActor, bot: BotConfig): Promise<BotContextState | null>;
  readQueueCardScope(key: string): Promise<
    | {
        state: BotsStateFile;
        context: BotContextState;
        bot: BotConfig;
        input: NonNullable<NonNullable<BotContextState["group"]>["inputs"]>[string];
      }
    | undefined
  >;
  serializeStateWrite(operation: () => Promise<void>): Promise<void>;
  writeBotConfig(next: BotsConfigFile): Promise<BotsConfigFile>;
  writeContext(
    context: BotContextState,
    updateAuthorization?: boolean,
    expectedTaskId?: string | null,
  ): Promise<void>;
  administratorReply(
    actor: BotActor,
    bot: Pick<BotConfig, "providerUserId">,
    reason: string,
    reply: BotOutboundMessage,
  ): BotOutboundMessage;
  administratorErrorReply(
    actor: BotActor,
    bot: BotConfig | null | undefined,
    error: unknown,
    reply: BotOutboundMessage,
  ): BotOutboundMessage;
  ensureBotStorageMigrated(): Promise<void>;
}

export function createContextPersistenceOps(
  state: BotsRuntimeState,
  deps: {
    normalizeWorkspaceRef: (workspace: BotWorkspaceRef) => Promise<BotWorkspaceRef>;
    upgradeLegacyContext: (
      context: BotContextState,
      catalog: ProjectCatalogSnapshot,
    ) => BotContextState;
    listWorkspaceRefs: () => Promise<BotWorkspaceRef[]>;
    bindProject: (
      workspace: BotWorkspaceRef,
    ) => Promise<
      Pick<
        BotContextState,
        | "projectId"
        | "hostId"
        | "workspacePath"
        | "workspaceIdentity"
        | "workspaceId"
        | "additionalDirectories"
      >
    >;
    buildActiveTaskDraftOptions: (context: BotContextState) => Promise<BotDraftOptions>;
    buildInitializedDraftOptions: (
      context: Pick<BotContextState, "workspacePath" | "workspaceIdentity" | "hostId">,
    ) => Promise<BotDraftOptions>;
    reconcilePrivateSynchronization: (botId: string) => Promise<void>;
    stopGroupSynchronization: (context: BotContextState) => void;
    cancelTopicInputs: (actor: BotActor) => Promise<void>;
  },
): ContextPersistenceOps {
  function onDeliveryResult(bot: BotConfig, deliveryError: string | undefined): void {
    // 收消息正常不代表回复已投递，不能把投递错误混成连接错误。
    const current = state.runtimeByBotId.get(bot.id);
    setRuntimeStatus({
      botId: bot.id,
      provider: bot.provider,
      status: current?.status ?? (bot.enabled ? "idle" : "disabled"),
      deliveryError:
        deliveryError ??
        (state.failedPrivateDeliveries.has(bot.id) ? current?.deliveryError : undefined),
    });
  }

  function setRuntimeStatus(status: BotRuntimeInfo): void {
    state.runtimeByBotId.set(status.botId, {
      ...state.runtimeByBotId.get(status.botId),
      ...status,
      lastUpdateAt: Date.now(),
    });
  }

  function serializeStateWrite(operation: () => Promise<void>): Promise<void> {
    const next = state.stateWriteTail.catch(() => undefined).then(operation);
    state.stateWriteTail = next;
    return next;
  }

  async function ensureBotStorageMigrated(): Promise<void> {
    // 单向导入已收口到 Repo；这里只等待初始化，不再读取旧模型字段或重写当前状态。
    if (!state.botStorageMigrationPromise) {
      state.botStorageMigrationPromise = Promise.all([
        state.repo.readConfig(),
        state.repo.readState(),
      ])
        .then(() => undefined)
        .catch((error: unknown) => {
          state.botStorageMigrationPromise = null;
          throw error;
        });
    }
    await state.botStorageMigrationPromise;
  }

  async function readTelegramOffset(botId: string): Promise<number | undefined> {
    return (await state.repo.readState()).bots[botId]?.telegramOffset;
  }

  async function writeTelegramOffset(botId: string, offset: number): Promise<void> {
    await updateProviderCursor(botId, { telegramOffset: offset });
  }

  async function readWeixinGetUpdatesBuf(botId: string): Promise<string | undefined> {
    return (await state.repo.readState()).bots[botId]?.weixinGetUpdatesBuf;
  }

  async function writeWeixinGetUpdatesBuf(botId: string, buf: string): Promise<void> {
    await updateProviderCursor(botId, { weixinGetUpdatesBuf: buf });
  }

  async function updateProviderCursor(
    botId: string,
    patch: Pick<BotContextState, "telegramOffset" | "weixinGetUpdatesBuf">,
  ): Promise<void> {
    const bot = findBot(await state.repo.readConfig(), botId);
    if (!bot) return;
    const context = await readContext(
      {
        botId,
        chatType: "private",
        provider: bot.provider,
        providerUserId: bot.providerUserId ?? "",
      },
      bot,
    );
    if (!context) return;
    await serializeStateWrite(async () => {
      await state.repo.updateContext(botId, (current) =>
        current ? { ...current, ...patch, updatedAt: Date.now() } : undefined,
      );
    });
  }

  async function readContext(actor: BotActor, bot: BotConfig): Promise<BotContextState | null> {
    await ensureBotStorageMigrated();
    const botsState = await state.repo.readState();
    const existing = botsState.bots[getBotConversationKey(actor)];
    if (existing) {
      if (existing.hostId !== undefined) return existing;
      // 旧 SSH alias 必须先由可信 Host 解析，再匹配项目；不能以相同路径猜测 Source。
      const resolved = await deps.normalizeWorkspaceRef(
        createWorkspaceRef(existing.workspacePath, existing.workspaceIdentity),
      );
      const next = deps.upgradeLegacyContext(
        {
          ...existing,
          workspacePath: resolved.workspacePath,
          workspaceIdentity: resolved.workspaceIdentity,
        },
        await readProjectCatalog(state.deps),
      );
      return (
        (await state.repo.updateContext(getBotConversationKey(actor), (current) =>
          current?.hostId !== undefined ? current : { ...current, ...next },
        )) ?? null
      );
    }
    if (actor.chatType === "group") {
      if (!actor.threadId) return null;
      const parent =
        botsState.bots[
          getBotConversationKey({ ...actor, threadId: undefined, conversationThreadId: undefined })
        ];
      if (!parent?.group?.enabled || parent.group.ownerId !== bot.providerUserId) return null;
      let topicTitle = actor.topicTitle;
      let topicUrl = actor.topicUrl;
      let rootMessageId = actor.rootMessageId;
      if (!topicTitle && actor.providerMessageId) {
        try {
          const resolved = await state.providers[bot.provider]?.resolveTopic?.(bot, actor);
          topicTitle = resolved?.topicTitle;
          topicUrl = resolved?.topicUrl;
          rootMessageId = resolved?.rootMessageId ?? rootMessageId;
        } catch {
          // 原生事件已带话题身份时，缺少额外读取权限仅影响标题；不扩大历史读取范围。
          topicTitle = actor.threadId;
        }
      }
      // 话题只继承配置快照；不能复制默认任务的输入、问答或审批授权。
      const topic: BotContextState = {
        botId: bot.id,
        workspacePath: parent.workspacePath,
        workspaceIdentity: parent.workspaceIdentity,
        workspaceId: parent.workspaceId,
        projectId: parent.projectId,
        hostId: parent.hostId,
        additionalDirectories: parent.additionalDirectories,
        mode: "draft",
        activeTaskId: null,
        updatedAt: Date.now(),
        draftOptions: { ...(await deps.buildActiveTaskDraftOptions(parent)), mode: "default" },
        group: {
          chatId: parent.group.chatId,
          threadId: actor.threadId,
          rootMessageId,
          topicTitle,
          topicUrl,
          name: parent.group.name,
          ownerId: parent.group.ownerId,
          enabled: true,
          authorizationId: parent.group.authorizationId,
          taskIds: [],
          currentOptions: { ...parent.group.currentOptions, mode: "default" },
        },
      };
      await serializeStateWrite(async () => {
        const latest = await state.repo.readState();
        const currentParent = latest.bots[getBotStateKey(parent)];
        const key = getBotStateKey(topic);
        if (
          latest.bots[key] ||
          !currentParent?.group?.enabled ||
          currentParent.group.authorizationId !== topic.group!.authorizationId
        ) {
          return;
        }
        latest.bots[key] = topic;
        await state.repo.writeState(latest);
      });
      return (await state.repo.readState()).bots[getBotStateKey(topic)] ?? null;
    }
    const workspaces = await deps.listWorkspaceRefs();
    const workspace = firstAllowedWorkspace(workspaces, {
      ...bot,
      allowedWorkspaces: normalizeConfiguredAllowedWorkspaces(bot.allowedWorkspaces, workspaces),
    });
    if (!workspace) return null;
    const execution = await deps.bindProject(workspace);
    const context: BotContextState = {
      botId: bot.id,
      ...execution,
      mode: "draft",
      activeTaskId: null,
      draftOptions: await deps.buildInitializedDraftOptions(execution),
      updatedAt: Date.now(),
    };
    return (
      (await state.repo.updateContext(bot.id, (current) =>
        current?.hostId !== undefined ? current : { ...current, ...context },
      )) ?? null
    );
  }

  async function readQueueCardScope(key: string) {
    const [botId, chatId, taskId, authorizationId, inputId, threadId] = JSON.parse(key) as string[];
    const botsState = await state.repo.readState();
    const context =
      botsState.bots[getBotConversationKey({ botId: botId!, chatType: "group", chatId, threadId })];
    const bot = findBot(await state.repo.readConfig(), botId!);
    const input = context?.group?.inputs?.[inputId!];
    if (
      !bot?.enabled ||
      !context?.group?.enabled ||
      context.group.ownerId !== bot.providerUserId ||
      context.group.authorizationId !== authorizationId ||
      context.activeTaskId !== taskId ||
      input?.taskId !== taskId
    ) {
      return undefined;
    }
    return { state: botsState, context, bot, input };
  }

  async function writeBotConfig(next: BotsConfigFile): Promise<BotsConfigFile> {
    const invalidatedTopics: BotActor[] = [];
    const operation = state.stateWriteTail
      .catch(() => undefined)
      .then(async () => {
        const previous = await state.repo.readConfig();
        // 原因：旧流程先写配置再读状态，状态损坏时提示保存失败却已新增 Bot。
        // 沿用状态队列先完成读取校验，避免校验与已有状态写入交错。
        const currentState = await state.repo.readState();
        const saved = await state.repo.writeConfig(next);
        const changedBindings = new Set(
          previous.bots
            .filter((before) => {
              const after = saved.bots.find((bot) => bot.id === before.id);
              return (
                !after ||
                before.providerUserId !== after.providerUserId ||
                before.provider !== after.provider ||
                before.feishuAppId !== after.feishuAppId ||
                before.credentialRef !== after.credentialRef
              );
            })
            .map((bot) => bot.id),
        );
        let changed = false;
        for (const [key, context] of Object.entries(currentState.bots)) {
          const group = context.group;
          if (!group) {
            const before = previous.bots.find((item) => item.id === context.botId);
            const after = saved.bots.find((item) => item.id === context.botId);
            if (changedBindings.has(context.botId) || before?.enabled !== after?.enabled) {
              if (
                changedBindings.has(context.botId) &&
                before?.provider === "weixin" &&
                context.privateRecipientId
              ) {
                await state.deps.credentialService.delete(
                  weixinContextKey(before, context.privateRecipientId),
                );
              }
              currentState.bots[key] = {
                ...context,
                privateBindingId: randomUUID(),
                ...(changedBindings.has(context.botId) ? { privateRecipientId: undefined } : {}),
              };
              changed = true;
            }
            continue;
          }
          const current = saved.bots.find((bot) => bot.id === context.botId);
          if (!changedBindings.has(context.botId) && current?.providerUserId === group.ownerId) {
            continue;
          }
          const originalBot = previous.bots.find((bot) => bot.id === context.botId);
          if (group.threadId && originalBot) {
            invalidatedTopics.push({
              botId: context.botId,
              provider: originalBot.provider,
              chatType: "group",
              chatId: group.chatId,
              threadId: group.threadId,
              providerUserId: group.ownerId,
            });
          }
          currentState.bots[key] = {
            ...context,
            group: {
              ...group,
              enabled: false,
              authorizationId: randomUUID(),
              deliveries: Object.fromEntries(
                Object.entries(group.deliveries ?? {}).map(([id, result]) => [
                  id,
                  result.status === "sent" ? result : { ...result, status: "invalidated" as const },
                ]),
              ),
            },
          };
          changed = true;
        }
        if (changed) await state.repo.writeState(currentState);
        return { previous, saved, changedBindings };
      });
    state.stateWriteTail = operation.then(
      () => undefined,
      () => undefined,
    );
    const { previous, saved, changedBindings } = await operation;
    // 授权变更还必须失效尚未提交的材料，不能等旧准备返回后再生成回复。
    await Promise.all(invalidatedTopics.map(deps.cancelTopicInputs));
    if (changedBindings.size) {
      await state.deps.broadcastService
        ?.send({ channel: "bots:group-state", payload: {} })
        .catch(() => undefined);
    }
    for (const botId of new Set([...previous.bots, ...saved.bots].map((item) => item.id))) {
      await deps.reconcilePrivateSynchronization(botId);
    }
    return saved;
  }

  async function writeContext(
    context: BotContextState,
    updateAuthorization = false,
    expectedTaskId?: string | null,
  ): Promise<void> {
    const next = state.stateWriteTail
      .catch(() => undefined)
      .then(async () => {
        const currentState = await state.repo.readState();
        const key = getBotStateKey(context);
        const latest = currentState.bots[key];
        const latestGroup = latest?.group;
        if (
          !context.group &&
          expectedTaskId !== undefined &&
          (latest?.activeTaskId !== expectedTaskId ||
            latest?.privateBindingId !== context.privateBindingId)
        ) {
          return;
        }
        // 群事件可能在停用、换绑或存储恢复前开始处理；旧事件也不能重新创建已清除的授权。
        if (
          context.group &&
          !updateAuthorization &&
          (!latestGroup ||
            latestGroup.authorizationId !== context.group.authorizationId ||
            (expectedTaskId !== undefined && latest?.activeTaskId !== expectedTaskId))
        ) {
          return;
        }
        const group =
          context.group && latestGroup && !updateAuthorization
            ? {
                ...context.group,
                enabled: latestGroup.enabled,
                ownerId: latestGroup.ownerId,
                authorizationId: latestGroup.authorizationId,
                // 其他话题可能已更新群级历史开关，旧输入回写不能覆盖最新配置。
                historyEnabled: latestGroup.historyEnabled,
                topicActive: latestGroup.topicActive ?? context.group.topicActive,
                taskIds: [...new Set([...latestGroup.taskIds, ...context.group.taskIds])],
                // 已确认的 admission 是终态，迟到的流事件不能写回 pending。
                inputs: Object.fromEntries(
                  Object.entries({ ...latestGroup.inputs, ...context.group.inputs }).map(
                    ([id, input]) => {
                      const latestInput = latestGroup.inputs?.[id];
                      const selected =
                        latestInput?.admission === "accepted" ||
                        latestInput?.admission === "rejected"
                          ? latestInput
                          : input;
                      // 流事件可能先于 admission 返回；写回接收结果时保留已推进的卡片状态。
                      return [
                        id,
                        { ...selected, progress: latestInput?.progress ?? selected.progress },
                      ];
                    },
                  ),
                ),
                taskWorkspaces: { ...latestGroup.taskWorkspaces, ...context.group.taskWorkspaces },
                topicAliases: latestGroup.topicAliases,
                deliveries: latestGroup.deliveries,
              }
            : context.group;
        // 自动互答次数由入口串行持久化；迟到的任务/授权回写不能用旧快照恢复额度。
        if (group && latestGroup?.autoReplyGuard) group.autoReplyGuard = latestGroup.autoReplyGuard;
        // 背景检查点由入口/接收提交更新，旧任务快照不能覆盖或复活它。
        if (group && latestGroup) group.backgroundHistory = latestGroup.backgroundHistory;
        if (
          group &&
          (!group.enabled || currentState.bots[key]?.activeTaskId !== context.activeTaskId)
        ) {
          group.deliveries = Object.fromEntries(
            Object.entries(group.deliveries ?? {}).map(([id, entry]) => [
              id,
              entry.status === "sent" ? entry : { ...entry, status: "invalidated" as const },
            ]),
          );
        }
        const taskIds =
          group && context.activeTaskId
            ? [...new Set([...group.taskIds, context.activeTaskId])]
            : group?.taskIds;
        currentState.bots[key] = {
          ...context,
          telegramOffset: latest?.telegramOffset ?? context.telegramOffset,
          weixinGetUpdatesBuf: latest?.weixinGetUpdatesBuf ?? context.weixinGetUpdatesBuf,
          ...(!group
            ? {
                privateBindingId:
                  latest?.activeTaskId === context.activeTaskId &&
                  getWorkspaceKey(latest.workspacePath, latest.workspaceIdentity) ===
                    getWorkspaceKey(context.workspacePath, context.workspaceIdentity)
                    ? (latest.privateBindingId ?? randomUUID())
                    : randomUUID(),
              }
            : {}),
          ...(group
            ? {
                group: {
                  ...group,
                  taskIds: taskIds!,
                  taskWorkspaces: {
                    ...group.taskWorkspaces,
                    ...(context.activeTaskId
                      ? {
                          [context.activeTaskId]: {
                            workspacePath: context.workspacePath,
                            workspaceIdentity: context.workspaceIdentity,
                          },
                        }
                      : {}),
                  },
                },
              }
            : {}),
          updatedAt: Date.now(),
        };
        if (updateAuthorization && group && !group.threadId) {
          // 群授权是单一权威；停用或换绑必须在同一次写入中使所有话题卡片失效。
          for (const [topicKey, topic] of Object.entries(currentState.bots)) {
            if (
              topic.botId !== context.botId ||
              topic.group?.chatId !== group.chatId ||
              !topic.group.threadId
            ) {
              continue;
            }
            deps.stopGroupSynchronization(topic);
            currentState.bots[topicKey] = {
              ...topic,
              group: {
                ...topic.group,
                enabled: group.enabled,
                ownerId: group.ownerId,
                authorizationId: group.authorizationId,
                deliveries: Object.fromEntries(
                  Object.entries(topic.group.deliveries ?? {}).map(([id, result]) => [
                    id,
                    result.status === "sent"
                      ? result
                      : { ...result, status: "invalidated" as const },
                  ]),
                ),
              },
            };
          }
        }
        await state.repo.writeState(currentState);
      });
    state.stateWriteTail = next;
    await next;
    if (!context.group) {
      context.privateBindingId = (await state.repo.readState()).bots[
        context.botId
      ]?.privateBindingId;
      await deps.reconcilePrivateSynchronization(context.botId);
    }
    if (context.group) {
      await state.deps.broadcastService
        ?.send({
          channel: "bots:group-state",
          payload: { botId: context.botId, chatId: context.group.chatId },
        })
        .catch(() => undefined);
    }
  }

  function administratorReply(
    actor: BotActor,
    bot: Pick<BotConfig, "providerUserId">,
    reason: string,
    reply: BotOutboundMessage,
  ): BotOutboundMessage {
    if (actor.chatType !== "group") return reply;
    const mentionedUserIds = state.adminAttention.mention(actor, bot.providerUserId, reason);
    return { ...reply, mentionedUserIds, administratorAttention: !!mentionedUserIds?.length };
  }

  function administratorErrorReply(
    actor: BotActor,
    bot: BotConfig | null | undefined,
    error: unknown,
    reply: BotOutboundMessage,
  ): BotOutboundMessage {
    if (!bot || actor.chatType !== "group" || !(error instanceof BotAdminRequiredError)) {
      return reply;
    }
    const hint =
      error.reason === "model"
        ? state.cachedLocale === "en-US"
          ? "Please check this conversation's model configuration."
          : "请机器人管理员检查当前会话的模型配置。"
        : undefined;
    return administratorReply(
      actor,
      bot,
      error.reason,
      hint ? { ...reply, text: `${reply.text}\n\n${hint}` } : reply,
    );
  }

  return {
    onDeliveryResult,
    setRuntimeStatus,
    readTelegramOffset,
    writeTelegramOffset,
    readWeixinGetUpdatesBuf,
    writeWeixinGetUpdatesBuf,
    readContext,
    readQueueCardScope,
    serializeStateWrite,
    writeBotConfig,
    writeContext,
    administratorReply,
    administratorErrorReply,
    ensureBotStorageMigrated,
  };
}
