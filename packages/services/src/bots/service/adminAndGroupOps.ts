import { Buffer } from "node:buffer";
import {
  ALL_BOT_WORKSPACES,
  isFeishuBotProvider,
  normalizeBotReplyGranularity,
  type BotConfig,
  type BotGroupDelivery,
  type BotInboundMessage,
  type BotOutboundMessage,
  type BotRuntimeInfo,
  type BotWorkspaceRef,
  type BotsConfigFile,
  type NibiConfigOption,
} from "@nibi/shared";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import { findBot, normalizeBotConfig, normalizeConfigBots } from "../botConfigHelpers.js";
import type {
  BotAutomationRunWatchParams,
  BotBindCodeResult,
  BotCreateBindCodeParams,
  BotListWorkspaceRefsParams,
  BotSaveBotParams,
  BotTestResult,
  BotUserConfigOptionsParams,
  IBotsService,
} from "../bots.js";
import { replyToBotChannel } from "../channelReply.js";
import {
  BOT_BIND_CODE_TTL_MS,
  buildBotCredentialKey,
  buildBotWebhookSecretKey,
  normalizeBotCommandPolicy,
  normalizeBotCurrentOptions,
} from "../config.js";
import type { createGroupResultDelivery } from "../groupResultDelivery.js";
import { getBotConversationKey } from "../groupSessions.js";
import {
  beginFeishuAppRegistration,
  pollFeishuAppRegistration,
} from "../providers/feishuAppRegistration.js";
import {
  beginWeixinRegistration as beginWeixinQrRegistration,
  pollWeixinRegistration as pollWeixinQrRegistration,
} from "../providers/weixinRegistration.js";
import { authorizeTopicResource, readAuthorizedTopicResource } from "../topicResource.js";
import { getWorkspaceKey, normalizeAllowedWorkspaces } from "../workspaceHelpers.js";
import { createCode, delay, validateBotConfig } from "./helpers.js";
import { botsLogger, type BotsRuntimeState } from "./types.js";

export type BotsAdminAndGroupPublicOps = Omit<
  IBotsService,
  | "handleInboundMessage"
  | "handleProviderCallback"
  | "handleProviderCallbackResponse"
  | "getStorageIssues"
  | "recoverStorage"
>;

export function createBotsAdminAndGroupOps(
  state: BotsRuntimeState,
  deps: {
    listWorkspaceRefs: (params?: BotListWorkspaceRefsParams) => Promise<BotWorkspaceRef[]>;
    listUserConfigOptions: (params: BotUserConfigOptionsParams) => Promise<NibiConfigOption[]>;
    writeBotConfig: (next: BotsConfigFile) => Promise<BotsConfigFile>;
    resolveNibiTaskServiceForContext: (
      context: Pick<
        import("@nibi/shared").BotContextState,
        "workspacePath" | "workspaceIdentity" | "hostId"
      >,
    ) => Promise<INibiTaskService>;
    getGroupDeliverySender: (
      bot: BotConfig,
      chatId: string,
      threadId?: string,
    ) => ReturnType<typeof createGroupResultDelivery>;
    sendOutbound: (
      bot: BotConfig,
      message: BotOutboundMessage,
      authorize?: () => Promise<boolean>,
    ) => Promise<void>;
    handleInboundMessage: (message: BotInboundMessage) => Promise<BotOutboundMessage[]>;
    handleGroupActivation: (
      message: BotInboundMessage,
      enabled: boolean,
    ) => Promise<BotOutboundMessage[]>;
    serializeStateWrite: (operation: () => Promise<void>) => Promise<void>;
    setRuntimeStatus: (status: BotRuntimeInfo) => void;
    reconcilePrivateSynchronization: (botId: string) => Promise<void>;
    watchAutomationRun: (params: BotAutomationRunWatchParams) => Promise<void>;
    telegramRuntime: {
      scheduleRefresh(config?: BotsConfigFile): void;
      syncCommands(bot: BotConfig): Promise<void>;
    };
    weixinRuntime: {
      scheduleRefresh(config?: BotsConfigFile): void;
      stopPolling(botId: string): void;
    };
    feishuRuntime: {
      scheduleRefresh(config?: BotsConfigFile): void;
      stopWebSocket(botId: string): void;
    };
  },
): BotsAdminAndGroupPublicOps {
  return {
    async syncAppRuntimePreferences(preferences) {
      await state.deps.remoteWorkspaceService?.syncAppRuntimePreferences?.(preferences);
    },
    async getStatus() {
      const config = await state.repo.readConfig();
      const storedState = await state.repo.readState();
      return {
        botsCount: config.bots.length,
        enabledBotsCount: config.bots.filter((bot) => bot.enabled).length,
        contextsCount: Object.keys(storedState.bots).length,
        botRuntime: config.bots.map((bot) => {
          const runtime = state.runtimeByBotId.get(bot.id);
          return (
            runtime ?? {
              botId: bot.id,
              provider: bot.provider,
              status: bot.enabled ? "idle" : "disabled",
              message: bot.enabled ? "Bot is configured." : "Bot is disabled.",
              offset: storedState.bots[bot.id]?.telegramOffset,
            }
          );
        }),
      };
    },
    getConfig: () => state.repo.readConfig(),
    listWorkspaceRefs: deps.listWorkspaceRefs,
    getUserConfigOptions: deps.listUserConfigOptions,
    beginFeishuRegistration(params) {
      return beginFeishuAppRegistration(params?.domain);
    },
    pollFeishuRegistration(params) {
      return pollFeishuAppRegistration(params);
    },
    beginWeixinRegistration() {
      return beginWeixinQrRegistration();
    },
    pollWeixinRegistration(params) {
      return pollWeixinQrRegistration(params);
    },
    async saveConfig(config) {
      const savedConfig = await deps.writeBotConfig(normalizeConfigBots(config));
      deps.telegramRuntime.scheduleRefresh(savedConfig);
      deps.weixinRuntime.scheduleRefresh(savedConfig);
      deps.feishuRuntime.scheduleRefresh(savedConfig);
      return savedConfig;
    },
    async listBots() {
      return (await state.repo.readConfig()).bots;
    },
    async saveBot(params: BotSaveBotParams) {
      const config = await state.repo.readConfig();
      let bot: BotConfig = {
        ...params.bot,
        id: params.bot.id.trim(),
        name: params.bot.name.trim(),
        allowedWorkspaces: normalizeAllowedWorkspaces(params.bot.allowedWorkspaces),
        allowedCommands: normalizeBotCommandPolicy(params.bot.allowedCommands),
        currentOptions: normalizeBotCurrentOptions(params.bot.currentOptions),
        replyMode: normalizeBotReplyGranularity(params.bot.provider, params.bot.replyMode),
      };
      if (params.credentialValue?.trim()) {
        const key = buildBotCredentialKey(bot.id);
        await state.deps.credentialService.save(key, params.credentialValue.trim());
        bot = { ...bot, credentialRef: key };
      }
      if (params.webhookSecretValue?.trim()) {
        const key = buildBotWebhookSecretKey(bot.id);
        await state.deps.credentialService.save(key, params.webhookSecretValue.trim());
        bot = { ...bot, webhookSecretRef: key };
      }
      if (params.credentialValue?.trim() || !bot.name.trim()) {
        const adapter = state.providers[bot.provider];
        const resolveRetryDelaysMs = isFeishuBotProvider(bot.provider) ? [0, 800, 1_800] : [0];
        let resolvedName: string | null | undefined = null;
        let lastResolveNameError: unknown;
        for (const retryDelayMs of resolveRetryDelaysMs) {
          if (retryDelayMs > 0) {
            // Bugfix: 飞书 / Lark 扫码创建应用后，应用信息接口可能短暂不可读；重试后再回填 Bot 名称。
            await delay(retryDelayMs);
          }
          try {
            resolvedName = await adapter?.resolveName?.(bot);
            if (resolvedName?.trim()) {
              break;
            }
          } catch (error) {
            lastResolveNameError = error;
          }
        }
        if (resolvedName?.trim()) {
          bot = { ...bot, name: resolvedName.trim() };
        } else if (lastResolveNameError) {
          botsLogger.warn(
            undefined,
            `resolve bot name failed bot=${bot.id}: ${lastResolveNameError instanceof Error ? lastResolveNameError.message : String(lastResolveNameError)}`,
          );
        }
      }
      bot = normalizeBotConfig(bot);
      validateBotConfig(config, bot);
      const bots = config.bots.filter((item) => item.id !== bot.id);
      bots.push(bot);
      const savedConfig = await deps.writeBotConfig({ ...config, bots });
      deps.telegramRuntime.scheduleRefresh(savedConfig);
      deps.weixinRuntime.scheduleRefresh(savedConfig);
      deps.feishuRuntime.scheduleRefresh(savedConfig);
      return bot;
    },
    async removeBotSecret(botId: string) {
      const config = await state.repo.readConfig();
      const bot = findBot(config, botId);
      if (!bot) {
        throw new Error(`Bot not found: ${botId}`);
      }
      if (bot.provider === "telegram") {
        void deps.telegramRuntime.syncCommands({ ...bot, enabled: false });
      }
      if (isFeishuBotProvider(bot.provider)) {
        deps.feishuRuntime.stopWebSocket(bot.id);
      }
      if (bot.provider === "weixin") {
        deps.weixinRuntime.stopPolling(bot.id);
      }
      // Bugfix: 只移除密钥时如果保留旧绑定身份，UI 会显示“已连通”，但运行时已经没有 token 可用。
      // 这里同步清理绑定状态，让 Bot token 行回到可重新添加的状态。
      const nextBot = normalizeBotConfig({
        ...bot,
        credentialRef: undefined,
        webhookSecretRef: undefined,
        providerUserId: undefined,
        displayName: undefined,
        feishuAppId: isFeishuBotProvider(bot.provider) ? undefined : bot.feishuAppId,
      });
      const savedConfig = await deps.writeBotConfig({
        ...config,
        bots: config.bots.map((item) => (item.id === bot.id ? nextBot : item)),
      });
      await state.repo.updateContext(bot.id, () => undefined);
      deps.telegramRuntime.scheduleRefresh(savedConfig);
      deps.weixinRuntime.scheduleRefresh(savedConfig);
      deps.feishuRuntime.scheduleRefresh(savedConfig);
      if (bot.credentialRef) {
        await state.deps.credentialService.delete(bot.credentialRef);
      }
      if (bot.webhookSecretRef) {
        await state.deps.credentialService.delete(bot.webhookSecretRef);
      }
      return nextBot;
    },
    async deleteBot(botId: string) {
      const config = await state.repo.readConfig();
      const bot = findBot(config, botId);
      if (bot?.provider === "telegram") {
        void deps.telegramRuntime.syncCommands({ ...bot, enabled: false });
      }
      if (bot && isFeishuBotProvider(bot.provider)) {
        deps.feishuRuntime.stopWebSocket(bot.id);
      }
      if (bot?.provider === "weixin") {
        deps.weixinRuntime.stopPolling(bot.id);
      }
      await deps.writeBotConfig({
        ...config,
        bots: config.bots.filter((item) => item.id !== botId),
      });
      deps.telegramRuntime.scheduleRefresh();
      deps.weixinRuntime.scheduleRefresh();
      await state.repo.updateContext(botId, () => undefined);
      if (bot?.credentialRef) {
        await state.deps.credentialService.delete(bot.credentialRef);
      }
      if (bot?.webhookSecretRef) {
        await state.deps.credentialService.delete(bot.webhookSecretRef);
      }
    },
    async testBot(botId: string): Promise<BotTestResult> {
      const config = await state.repo.readConfig();
      const bot = findBot(config, botId);
      if (!bot) {
        return { ok: false, message: "Bot not found." };
      }
      const adapter = state.providers[bot.provider];
      if (!adapter) {
        return {
          ok: false,
          message: `${bot.provider} is reserved for a future version.`,
          provider: bot.provider,
        };
      }
      return { ...(await adapter.test(bot)), provider: bot.provider };
    },
    async createBindCode(params: BotCreateBindCodeParams): Promise<BotBindCodeResult> {
      const config = await state.repo.readConfig();
      const botId = params.botId;
      if (!botId) {
        throw new Error("Bot id is required.");
      }
      const bot = findBot(config, botId);
      if (!bot) {
        throw new Error(`Bot not found: ${botId}`);
      }
      const code = createCode();
      const expiresAt = Date.now() + (params.ttlMs ?? BOT_BIND_CODE_TTL_MS);
      const allowedWorkspaces = normalizeAllowedWorkspaces(
        params.allowedWorkspaces ?? [ALL_BOT_WORKSPACES],
      );
      state.bindCodes.set(code, {
        botId,
        code,
        allowedWorkspaces,
        expiresAt,
      });
      return { code, expiresAt };
    },
    async getGroupMemberNames(params: { botId: string; chatId: string }) {
      const key = getBotConversationKey({ ...params, chatType: "group" });
      const authorize = async () => {
        const bot = findBot(await state.repo.readConfig(), params.botId);
        const group = (await state.repo.readState()).bots[key]?.group;
        if (
          !bot?.enabled ||
          !bot.providerUserId ||
          !group?.enabled ||
          group.ownerId !== bot.providerUserId
        )
          throw new Error("Group member names are unavailable for this group");
        return { bot, group };
      };
      const before = await authorize();
      const names =
        (await state.providers[before.bot.provider]?.getGroupMemberNames?.(
          before.bot,
          params.chatId,
        )) ?? {};
      const after = await authorize();
      // 查询期间停用、重新授权或切换凭据后，旧请求不得将姓名带回新会话。
      if (
        before.group.authorizationId !== after.group.authorizationId ||
        before.bot.providerUserId !== after.bot.providerUserId ||
        before.bot.credentialRef !== after.bot.credentialRef ||
        before.bot.feishuAppId !== after.bot.feishuAppId ||
        before.bot.provider !== after.bot.provider
      )
        throw new Error("Group authorization changed while resolving names");
      return names;
    },
    async validateTopicResource(params) {
      await authorizeTopicResource(params, {
        readState: () => state.repo.readState(),
        readConfig: () => state.repo.readConfig(),
      });
    },
    async readTopicResource(params) {
      botsLogger.debug(
        `topic resource read task=${params.taskId} message=${params.messageId} trace=${params.trace?.traceId ?? "none"}`,
      );
      const result = await readAuthorizedTopicResource(params, {
        readState: () => state.repo.readState(),
        readConfig: () => state.repo.readConfig(),
        readMessage: async (bot, target, signal) => {
          const reader = state.providers[bot.provider]?.readTopicResourceMessage;
          if (!reader) throw new Error("Topic resource provider unavailable");
          return reader(bot, target, signal);
        },
        download: async (bot, attachment, target, signal) => {
          const downloaded = await state.providers[bot.provider]?.downloadAttachment?.(
            bot,
            attachment,
            {
              botId: bot.id,
              provider: bot.provider,
              chatType: "group",
              chatId: target.chatId,
              threadId: target.threadId,
              providerUserId: bot.providerUserId!,
              providerMessageId: target.messageId,
            },
            signal,
          );
          if (!downloaded) throw new Error("Topic resource download unavailable");
          return downloaded;
        },
      });
      if (result.attachment.kind !== "file" && result.attachment.kind !== "image")
        throw new Error("Topic resource format unsupported");
      return {
        kind: result.attachment.kind,
        filename: result.attachment.filename,
        mimeType: result.attachment.mimeType || "application/octet-stream",
        sizeBytes: result.data.byteLength,
        dataBase64: Buffer.from(result.data).toString("base64"),
      };
    },
    async getTopicDetails(params) {
      const storedState = await state.repo.readState();
      const context =
        storedState.bots[
          getBotConversationKey({
            botId: params.botId,
            chatId: params.chatId,
            chatType: "group",
            threadId: params.threadId,
          })
        ];
      const workspace = context?.group?.taskWorkspaces?.[params.taskId] ?? context;
      if (
        !context?.group?.taskIds.includes(params.taskId) ||
        !workspace ||
        (workspace.workspaceIdentity?.trim() || workspace.workspacePath) !==
          (params.workspaceIdentity?.trim() || params.workspacePath)
      )
        throw new Error("Topic task scope mismatch");
      const bot = findBot(await state.repo.readConfig(), params.botId);
      if (!bot || context.group.ownerId !== bot.providerUserId)
        throw new Error("Topic owner scope mismatch");
      const batches = Object.values(context.group.inputs ?? {})
        .filter((input) => input.taskId === params.taskId && input.admission === "accepted")
        .flatMap((input) => (input.source.topicContext ? [input.source.topicContext] : []));
      const parent =
        storedState.bots[
          getBotConversationKey({ botId: params.botId, chatId: params.chatId, chatType: "group" })
        ];
      const service = await deps.resolveNibiTaskServiceForContext({ ...context, ...workspace });
      const summaries =
        (await service.readBotTopicSummaries?.({
          taskId: params.taskId,
          workspacePath: params.workspacePath,
          workspaceIdentity: params.workspaceIdentity,
        })) ?? [];
      return {
        messageCount: new Set(batches.flatMap((batch) => batch.messages.map((record) => record.id)))
          .size,
        hasGap: batches.some((batch) => batch.hasGap),
        historyEnabled: parent?.group?.historyEnabled !== false,
        summaries,
      };
    },
    async retryTopicPreparation(params) {
      const key = getBotConversationKey({ ...params, chatType: "group" });
      const context = (await state.repo.readState()).bots[key];
      const bot = findBot(await state.repo.readConfig(), params.botId);
      if (!bot?.enabled || !context?.group?.enabled || context.group.ownerId !== bot.providerUserId)
        throw new Error("Topic preparation target is no longer authorized");
      if (context.activeTaskId !== params.taskId) throw new Error("Topic preparation task changed");
      if (
        getWorkspaceKey(context.workspacePath, context.workspaceIdentity) !==
        getWorkspaceKey(params.workspacePath, params.workspaceIdentity)
      )
        throw new Error("Topic preparation workspace changed");
      await state.topicContinuations.get(key)?.settled();
      // 已提交命令只能查询原接收结果；材料重试不能绕过去重，留下永久准备状态。
      const latest = (await state.repo.readState()).bots[key];
      if (
        Object.values(latest?.group?.inputs ?? {}).some(
          (input) =>
            input.source.messageId === params.messageId ||
            input.source.messages?.some((original) => original.messageId === params.messageId),
        )
      )
        throw new Error("Topic input was already submitted; preparation cannot be retried");
      const message = state.topicPreparation.retry(key, params.messageId);
      if (!message) throw new Error("Topic preparation is no longer retryable");
      state.topicPreparation.update(key, [params.messageId], "preparing");
      await state.publishTopicPreparation();
      const replies = await deps.handleInboundMessage(message);
      for (const reply of replies) await deps.sendOutbound(bot, reply);
    },
    async replyToChannel(request) {
      return replyToBotChannel(request, {
        readState: () => state.repo.readState(),
        readConfig: () => state.repo.readConfig(),
        listMembers: async (bot, chatId) => {
          const read = state.providers[bot.provider]?.getGroupMemberNames;
          if (!read) throw new Error("Channel member lookup unavailable");
          return read(bot, chatId);
        },
        deliver: (bot, chatId, threadId, result) =>
          deps.getGroupDeliverySender(bot, chatId, threadId)(result),
      });
    },
    async getBotStates() {
      return Object.entries((await state.repo.readState()).bots).map(([key, context]) => {
        if (context.group)
          context = {
            ...context,
            group: { ...context.group, preparation: state.topicPreparation.snapshot(key) },
          };
        const sender = state.groupDeliverySenders.get(key);
        if (!context.group || !sender) return context;
        return {
          ...context,
          group: {
            ...context.group,
            deliveries: Object.fromEntries(
              Object.entries(context.group.deliveries ?? {}).map(([id, result]) => [
                id,
                sender.project(result),
              ]),
            ),
          },
        };
      });
    },
    async reconcileGroupResult(params: {
      botId: string;
      chatId: string;
      deliveryId: string;
      threadId?: string;
      received: boolean;
    }) {
      const key = getBotConversationKey({
        botId: params.botId,
        chatType: "group",
        chatId: params.chatId,
        threadId: params.threadId,
      });
      let reconciled: BotGroupDelivery | undefined;
      await deps.serializeStateWrite(async () => {
        const bot = findBot(await state.repo.readConfig(), params.botId);
        const storedState = await state.repo.readState();
        const context = storedState.bots[key];
        const result = context?.group?.deliveries?.[params.deliveryId];
        if (
          !bot?.enabled ||
          !context?.group?.enabled ||
          context.group.ownerId !== bot.providerUserId ||
          !result ||
          result.taskId !== context.activeTaskId ||
          result.status !== "unknown" ||
          state.groupDeliverySenders.get(key)?.isInFlight(params.deliveryId)
        ) {
          throw new Error("Saved group result cannot be reconciled in the current state");
        }
        reconciled = {
          ...result,
          status: params.received ? "sent" : "failed",
          lastError: undefined,
          updatedAt: Date.now(),
        };
        context.group.deliveries = { ...context.group.deliveries, [result.id]: reconciled };
        await state.repo.writeState(storedState);
      });
      await state.deps.broadcastService
        ?.send({
          channel: "bots:group-state",
          payload: { botId: params.botId, chatId: params.chatId },
        })
        .catch(() => undefined);
      return reconciled!;
    },
    async resendGroupResult(params: {
      botId: string;
      chatId: string;
      threadId?: string;
      deliveryId: string;
    }) {
      const bot = findBot(await state.repo.readConfig(), params.botId);
      if (!bot || !isFeishuBotProvider(bot.provider)) throw new Error("Group bot unavailable");
      const key = getBotConversationKey({
        botId: params.botId,
        chatType: "group",
        chatId: params.chatId,
        threadId: params.threadId,
      });
      const result = (await state.repo.readState()).bots[key]?.group?.deliveries?.[
        params.deliveryId
      ];
      if (!result) throw new Error("Saved group result unavailable");
      await deps.getGroupDeliverySender(bot, params.chatId, params.threadId)(result, true);
      return (
        (await state.repo.readState()).bots[key]?.group?.deliveries?.[params.deliveryId] ?? result
      );
    },
    async setGroupEnabled(params: { botId: string; chatId: string; enabled: boolean }) {
      const bot = findBot(await state.repo.readConfig(), params.botId);
      if (!bot?.providerUserId) throw new Error("Bot owner unavailable");
      await deps.handleGroupActivation(
        {
          botId: bot.id,
          actor: {
            provider: bot.provider,
            botId: bot.id,
            chatType: "group",
            chatId: params.chatId,
            providerUserId: bot.providerUserId,
          },
          text: params.enabled ? "/enable" : "/disable",
        },
        params.enabled,
      );
    },
    async retryPrivateDelivery({ botId, deliveryId }) {
      const failed = state.failedPrivateDeliveries.get(botId);
      const bot = findBot(await state.repo.readConfig(), botId);
      const context = (await state.repo.readState()).bots[botId];
      const recipient =
        bot?.provider === "weixin" ? context?.privateRecipientId : bot?.providerUserId;
      if (
        !failed ||
        failed.id !== deliveryId ||
        failed.sending ||
        !bot?.enabled ||
        context?.privateBindingId !== failed.bindingId ||
        context?.activeTaskId !== failed.taskId ||
        recipient !== failed.message.providerUserId
      )
        throw new Error("Private delivery is no longer available");
      failed.sending = true;
      try {
        await deps.sendOutbound(bot, failed.message);
        if (state.failedPrivateDeliveries.get(botId) === failed) {
          state.failedPrivateDeliveries.delete(botId);
          const runtime = state.runtimeByBotId.get(botId);
          if (runtime)
            deps.setRuntimeStatus({
              ...runtime,
              deliveryRetryId: undefined,
              deliveryError: undefined,
            });
        }
      } finally {
        failed.sending = false;
      }
    },
    async resetBotState(contextKey: string) {
      await state.repo.updateContext(contextKey, () => undefined);
      await deps.reconcilePrivateSynchronization(contextKey);
    },
    watchAutomationRun: deps.watchAutomationRun,
  };
}
