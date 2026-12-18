import type {
  BotConfig,
  BotGroupInputProgress,
  BotGroupInputStatus,
  BotOutboundMessage,
  BotProvider,
  BotProviderCallbackResult,
  BotRuntimeInfo,
  Locale,
  NibiStreamEvent,
  SelectionPrompt,
  TaskStreamMirrorableEvent,
} from "@nibi/shared";
import { registerMemoryDiagnosticsProvider } from "#src/memoryDiagnostics.js";
import { createGroupAdminAttention } from "../groupAdminAttention.js";
import { createGroupQueueCardSync } from "../groupQueueCard.js";
import { createFeishuBotProvider } from "../providers/feishuProvider.js";
import { createTelegramBotProvider } from "../providers/telegramProvider.js";
import type { BotProviderAdapter } from "../providers/types.js";
import { createWebhookBotProvider } from "../providers/webhookProvider.js";
import { createWeixinBotProvider } from "../providers/weixinProvider.js";
import { BotsRepo } from "../repo.js";
import { createBotTaskStreamHub } from "../taskStreamHub.js";
import { createTopicPreparationState } from "../topicPreparationState.js";
import { createFeishuChannelRuntime } from "../feishuChannelRuntime.js";
import { createTelegramChannelRuntime } from "../telegramChannelRuntime.js";
import { createWeixinChannelRuntime } from "../weixinChannelRuntime.js";
import type { ContextPersistenceOps } from "./contextPersistence.js";
import { summarizeCallbackPayload } from "./helpers.js";
import {
  botsLogger,
  type BotsRuntimeState,
  type BotsServiceDeps,
  type PreparedTopicMessage,
} from "./types.js";

export function createInitialBotsRuntimeState(
  deps: BotsServiceDeps,
  onDeliveryResult: (bot: BotConfig, deliveryError: string | undefined) => void,
): BotsRuntimeState {
  const streamSubscriptions: BotsRuntimeState["streamSubscriptions"] = new Map();
  const typingIntervals: BotsRuntimeState["typingIntervals"] = new Map();
  const runningTasks = new Set<string>();
  const liveStatusProgressByTaskId: BotsRuntimeState["liveStatusProgressByTaskId"] = new Map();

  const providers: Record<BotProvider, BotProviderAdapter | null> = {
    telegram: createTelegramBotProvider({
      loadCredential: (key) => deps.credentialService.load(key),
    }),
    webhook: createWebhookBotProvider({
      loadCredential: (key) => deps.credentialService.load(key),
    }),
    feishu: createFeishuBotProvider({
      onDeliveryResult,
      loadCredential: (key) => deps.credentialService.load(key),
    }),
    lark: createFeishuBotProvider({
      onDeliveryResult,
      loadCredential: (key) => deps.credentialService.load(key),
    }),
    weixin: createWeixinBotProvider({
      loadCredential: (key) => deps.credentialService.load(key),
    }),
    discord: null,
    wecom: null,
  };

  // 只读取任务订阅和运行状态的数量，不暴露消息内容。
  const memoryDiagnostics = registerMemoryDiagnosticsProvider("bots", () => ({
    streamSubs: streamSubscriptions.size,
    runningTasks: runningTasks.size,
    typingIntervals: typingIntervals.size,
    liveStatusProgress: liveStatusProgressByTaskId.size,
  }));

  return {
    deps,
    runStartupBackgroundTasks: deps.runStartupBackgroundTasks !== false,
    repo: deps.repo ?? new BotsRepo(),
    providers,
    adminAttention: createGroupAdminAttention(),
    bindCodes: new Map(),
    automationDeliveryWarningAtByKey: new Map(),
    streamSubscriptions,
    taskStreamHub: createBotTaskStreamHub<NibiStreamEvent | TaskStreamMirrorableEvent>(),
    failedPrivateDeliveries: new Map(),
    privateReconciliations: new Map(),
    privateImTraces: new Set(),
    watchStarts: new Map(),
    privateWatches: new Map(),
    forwardedTaskEvents: new WeakSet(),
    privateRecoveryTimer: undefined,
    privateRecoveryPending: false,
    streamingCardRequestControllers: new Set(),
    transientInteractionCards: new Map(),
    typingIntervals,
    typingTargets: new Map(),
    runningTasks,
    topicContinuations: new Map(),
    topicHistoryReady: new Map(),
    botHistoryEpoch: new Map(),
    groupHistoryEpoch: new Map(),
    topicStops: new Map(),
    topicPreparation: createTopicPreparationState(),
    publishTopicPreparation: () =>
      deps.broadcastService?.send({ channel: "bots:group-state", payload: {} }),
    topicGenerations: new Map<string, number>(),
    topicReplies: new Map<string, Map<string, (replies: BotOutboundMessage[]) => void>>(),
    liveStatusProgressByTaskId,
    runtimeByBotId: new Map<string, BotRuntimeInfo>(),
    pendingSelectionsByContext: new Map<string, SelectionPrompt>(),
    memoryDiagnostics,
    pendingTaskSelectionsByContext: new Map(),
    pendingWorkspaceSelectionsByContext: new Map(),
    pendingRemoteReconnectsByKey: new Map(),
    recentRemoteReconnectAtByKey: new Map(),
    recentRemoteReconnectDeliveryAtByKey: new Map(),
    recentInboundDeliveryAtByKey: new Map(),
    inboundProcessingQueuesByContext: new Map(),
    groupDeliverySenders: new Map(),
    queueCards: undefined as unknown as BotsRuntimeState["queueCards"],
    stateWriteTail: Promise.resolve(),
    botStorageMigrationPromise: null,
    storageRecoveryPromise: null,
    storageGeneration: 0,
    cachedLocale: undefined,
    shutdownPromise: null,
    service: undefined,
  };
}

export function attachQueueCardSync(
  state: BotsRuntimeState,
  hooks: {
    readQueueCardScope: ContextPersistenceOps["readQueueCardScope"];
    serializeStateWrite: ContextPersistenceOps["serializeStateWrite"];
    readMessageLocale: () => Promise<Locale | undefined>;
  },
): void {
  state.queueCards = createGroupQueueCardSync({
    read: async (key) => (await hooks.readQueueCardScope(key))?.input.progress ?? undefined,
    mutate: async (key, update) => {
      let result: BotGroupInputProgress | undefined;
      await hooks.serializeStateWrite(async () => {
        const scope = await hooks.readQueueCardScope(key);
        if (!scope) return;
        result = update(scope.input.progress ?? { status: "waiting" });
        scope.input.progress = result;
        await state.repo.writeState(scope.state);
      });
      return result;
    },
    render: async (key, providerMessageId, status) => {
      const scope = await hooks.readQueueCardScope(key);
      // 话题复用单向状态记录，但不渲染或更新历史遗留排队卡。
      if (!scope || scope.context.group?.threadId) return;
      const english = (await hooks.readMessageLocale()) === "en-US";
      const text: Record<BotGroupInputStatus, string> = english
        ? {
            waiting: "Waiting to run",
            working: "Running",
            done: "Completed",
            failed: "Failed",
            stopped: "Stopped",
            cancelled: "Cancelled",
            discarded: "Not executed",
          }
        : {
            waiting: "等待执行",
            working: "正在执行",
            done: "已完成",
            failed: "执行失败",
            stopped: "已停止",
            cancelled: "已取消",
            discarded: "未执行",
          };
      const adapter = state.providers[scope.bot.provider];
      if (!adapter?.updateTransientInteractionCard)
        throw new Error("Queue card update unavailable");
      await adapter.updateTransientInteractionCard(
        scope.bot,
        { providerMessageId },
        {
          botId: scope.bot.id,
          provider: scope.bot.provider,
          providerUserId: scope.context.group!.chatId,
          text: text[status],
        },
      );
    },
  });
}

export function createChannelRuntimes(
  state: BotsRuntimeState,
  hooks: {
    contextPersistence: Pick<
      ContextPersistenceOps,
      | "setRuntimeStatus"
      | "ensureBotStorageMigrated"
      | "readTelegramOffset"
      | "writeTelegramOffset"
      | "readWeixinGetUpdatesBuf"
      | "writeWeixinGetUpdatesBuf"
    >;
    processProviderCallback: (
      provider: BotProvider,
      payload: unknown,
    ) => Promise<BotProviderCallbackResult>;
  },
) {
  const statusSink = {
    getRuntimeStatus(botId: string) {
      return state.runtimeByBotId.get(botId);
    },
    setRuntimeStatus: hooks.contextPersistence.setRuntimeStatus,
  };

  const telegramRuntime = createTelegramChannelRuntime({
    runBackgroundTasks: state.runStartupBackgroundTasks,
    credentialService: state.deps.credentialService,
    telegramProvider: state.providers.telegram,
    logger: botsLogger,
    statusSink,
    ensureBotStorageMigrated: hooks.contextPersistence.ensureBotStorageMigrated,
    readConfig: () => state.repo.readConfig(),
    readTelegramOffset: hooks.contextPersistence.readTelegramOffset,
    writeTelegramOffset: hooks.contextPersistence.writeTelegramOffset,
    processProviderCallback: hooks.processProviderCallback,
  });

  const weixinRuntime = createWeixinChannelRuntime({
    runBackgroundTasks: state.runStartupBackgroundTasks,
    credentialService: state.deps.credentialService,
    logger: botsLogger,
    statusSink,
    ensureBotStorageMigrated: hooks.contextPersistence.ensureBotStorageMigrated,
    readConfig: () => state.repo.readConfig(),
    readWeixinGetUpdatesBuf: hooks.contextPersistence.readWeixinGetUpdatesBuf,
    writeWeixinGetUpdatesBuf: hooks.contextPersistence.writeWeixinGetUpdatesBuf,
    processProviderCallback: hooks.processProviderCallback,
  });

  const feishuRuntime = createFeishuChannelRuntime({
    runBackgroundTasks: state.runStartupBackgroundTasks,
    credentialService: state.deps.credentialService,
    logger: botsLogger,
    statusSink,
    ensureBotStorageMigrated: hooks.contextPersistence.ensureBotStorageMigrated,
    readConfig: () => state.repo.readConfig(),
    summarizeCallbackPayload,
    onConnectionInvalidated: (botId) =>
      state.botHistoryEpoch.set(botId, (state.botHistoryEpoch.get(botId) ?? 0) + 1),
    processProviderCallback: hooks.processProviderCallback,
  });

  return { telegramRuntime, weixinRuntime, feishuRuntime };
}

export type { PreparedTopicMessage };
