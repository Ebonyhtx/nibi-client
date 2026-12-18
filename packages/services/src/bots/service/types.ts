import type { IDisposable } from "@nibi/rpc";
import type {
  BotConfig,
  BotContextState,
  BotOutboundMessage,
  BotProvider,
  BotRuntimeInfo,
  BotWorkspaceRef,
  Locale,
  NibiConfigOption,
  NibiProvider,
  NibiPromptAttachment,
  NibiStreamEvent,
  NibiTaskMeta,
  SelectionPrompt,
  TaskStreamMirrorableEvent,
} from "@nibi/shared";
import type { BotRemoteRuntimeService } from "#src/bot-project-runtime/contract.js";
import type { IBroadcastService } from "#src/broadcast/broadcast.js";
import type { ICredentialService } from "#src/credential/credential.js";
import { createServiceLogger } from "#src/logger/serviceLogger.js";
import type { IModelSelectionService } from "#src/model-provider/providerFacadeServices.js";
import type { IProjectService } from "#src/project/contract.js";
import type { IRemoteProjectService } from "#src/remote-projects/contract.js";
import type { INibiTaskService } from "#src/session/nibiTaskService.js";
import type { ISettingService } from "#src/setting/setting.js";
import type { IBotsService } from "../bots.js";
import { createGroupAdminAttention } from "../groupAdminAttention.js";
import type { createGroupQueueCardSync } from "../groupQueueCard.js";
import type { createGroupResultDelivery } from "../groupResultDelivery.js";
import type { BotMessageId, BotMessageLocale } from "../messages.js";
import type {
  BotProviderAdapter,
  BotTransientInteractionCardHandle,
  BotTypingTarget,
} from "../providers/types.js";
import type { BotsRepo } from "../repo.js";
import type { createBotTaskStreamHub } from "../taskStreamHub.js";
import type { createTopicContinuation } from "../topicContinuation.js";
import type { createTopicPreparationState } from "../topicPreparationState.js";

export const botsLogger = createServiceLogger("bots");

export const BOT_EXCLUSIVE_CREDENTIAL_PROVIDERS = new Set<BotProvider>([
  "telegram",
  "feishu",
  "lark",
]);
export const FEISHU_STREAMING_CARD_MIN_UPDATE_INTERVAL_MS = 1_000;
export const FEISHU_STREAMING_CARD_REQUEST_TIMEOUT_MS = 15_000;
export const FEISHU_STREAMING_CARD_FAILURE_BACKOFF_BASE_MS = 1_000;
export const FEISHU_STREAMING_CARD_FAILURE_CIRCUIT_THRESHOLD = 3;
export const BOT_ELICITATION_PROGRESS_BROADCAST_TIMEOUT_MS = 1_000;
export const BOT_PROVIDER_CALLBACK_ACK_TIMEOUT_MS = 3_000;

export const DEFAULT_BOT_NIBI_PROVIDER = "nibi-agent" as const;
// Bot 模式硬锁 yolo：所有 bot task 一律免交互权限，且禁止通过 /mode 切换运行模式。
export const BOT_FORCED_MODE = "yolo";
export const BOT_TYPING_INTERVAL_MS = 4_000;
export const BOT_TASK_META_RETRY_DELAYS_MS = [80, 160, 320] as const;
export const BOT_MAX_ATTACHMENTS_PER_MESSAGE = 4;
export const BOT_MAX_ATTACHMENT_SIZE_BYTES = 5 * 1024 * 1024;
export const BOT_ATTACHMENT_DOWNLOAD_TIMEOUT_MS = 30_000;
export const REMOTE_RECONNECT_DEDUPE_TTL_MS = 3_000;
export const REMOTE_RECONNECT_DELIVERY_DEDUPE_TTL_MS = 2 * 60_000;
export const BOT_INBOUND_DELIVERY_DEDUPE_TTL_MS = 2 * 60_000;
export const BOT_AUTOMATION_DELIVERY_WARNING_TTL_MS = 5 * 60_000;
export const BOT_ELICITATION_CUSTOM_OPTION_ID = "__custom__";
export const BOT_ELICITATION_SUBMIT_OPTION_ID = "__submit__";
export const BOT_ELICITATION_SKIP_OPTION_ID = "__skip__";
export const BOT_ELICITATION_FORM_VALUE_PREFIX = "__form__:";

export type StreamingCardTimelineBlock =
  | { type: "message"; text: string }
  | { type: "tools"; toolIds: string[] };

export type BotRemoteWorkspaceReconnectResult = Awaited<
  ReturnType<BotRemoteRuntimeService["ensureConnected"]>
>;

export type BotRemoteWorkspaceService = Pick<
  BotRemoteRuntimeService,
  "isConnected" | "ensureConnected"
> &
  Partial<Omit<BotRemoteRuntimeService, "isConnected" | "ensureConnected">> & {
    resolveWorkspace?: (target: {
      workspacePath: string;
      workspaceIdentity: string;
    }) => Promise<{ workspacePath: string; workspaceIdentity: string } | null>;
  };

export interface BotsServiceRuntimeHelpers {
  resolveProviderModeIdFromConfigOptions: (params: {
    configOptions: readonly NibiConfigOption[];
    modeId: string;
    provider: NibiProvider;
  }) => string | undefined;
  deriveSessionTitle: (content: string, attachments: readonly NibiPromptAttachment[]) => string;
}

export interface BotsServiceDeps {
  credentialService: ICredentialService;
  nibiTaskService: INibiTaskService;
  projectService: Pick<IProjectService, "readProjects" | "readTree" | "prepareSession">;
  remoteProjectService?: Pick<IRemoteProjectService, "readDirectory">;
  ownerHostId?: string;
  broadcastService?: IBroadcastService;
  settingService?: ISettingService;
  modelSelectionService: Pick<IModelSelectionService, "getView">;
  remoteWorkspaceService?: BotRemoteWorkspaceService;
  repo?: BotsRepo;
  // 修复原因：desktop-attached 远端启动阶段不应抢跑 bot 轮询、runtime lock 和模型候选缓存；
  // 这些后台任务属于本地桌面 host，不属于 SSH/Docker 远端首屏连接路径。
  runStartupBackgroundTasks?: boolean;
}

export interface PreparedBotMessageContent {
  content: string;
  nibiAttachments: NibiPromptAttachment[];
}

export interface PreparedTopicMessage {
  generation: number;
  message: import("@nibi/shared").BotInboundMessage;
  prepared: PreparedBotMessageContent;
}

export type BotAuthorizedCommand =
  | "help"
  | "status"
  | "new"
  | "reconnect"
  | "workspace"
  | "model"
  | "mode"
  | "thoughtLevel"
  | "task"
  | "reply"
  | "stop"
  | "message"
  | "approve";

export interface BindCodeRecord {
  botId: string;
  code: string;
  allowedWorkspaces: string[];
  expiresAt: number;
}

export interface BotModelOption {
  id: string;
  label: string;
  description?: string;
}

export interface BotModelProviderOption {
  id: string;
  label: string;
  description?: string;
  models: BotModelOption[];
}

export interface BotTaskSelectionEntry {
  task: NibiTaskMeta;
  workspacePath: string;
  workspaceIdentity?: string;
}

export interface BotWorkspaceSelectionEntry {
  workspace: BotWorkspaceRef;
}

export interface BotContextAuthSuccess {
  ok: true;
  config: import("@nibi/shared").BotsConfigFile;
  bot: BotConfig;
  user: BotConfig;
  context: BotContextState;
  locale: Locale | undefined;
}

export type BotContextAuthResult =
  | BotContextAuthSuccess
  | { ok: false; reply: BotOutboundMessage[] };

export type BotsServiceInstance = IBotsService & {
  disposeAll(): void;
  disposeAllAndWait(): Promise<void>;
};

export interface BotsRuntimeState {
  readonly deps: BotsServiceDeps;
  readonly runStartupBackgroundTasks: boolean;
  readonly repo: BotsRepo;
  readonly providers: Record<BotProvider, BotProviderAdapter | null>;
  readonly adminAttention: ReturnType<typeof createGroupAdminAttention>;
  readonly bindCodes: Map<string, BindCodeRecord>;
  readonly automationDeliveryWarningAtByKey: Map<string, number>;
  readonly streamSubscriptions: Map<
    string,
    IDisposable & { automation(runId?: string): void; imInput(): void }
  >;
  readonly taskStreamHub: ReturnType<
    typeof createBotTaskStreamHub<NibiStreamEvent | TaskStreamMirrorableEvent>
  >;
  readonly failedPrivateDeliveries: Map<
    string,
    {
      id: string;
      message: BotOutboundMessage;
      bindingId: string | undefined;
      taskId: string;
      sending: boolean;
    }
  >;
  readonly privateReconciliations: Map<string, Promise<void>>;
  readonly privateImTraces: Set<string>;
  readonly watchStarts: Map<string, Promise<void>>;
  readonly privateWatches: Map<string, { signature: string; key: string }>;
  readonly forwardedTaskEvents: WeakSet<object>;
  privateRecoveryTimer: ReturnType<typeof setInterval> | undefined;
  privateRecoveryPending: boolean;
  readonly streamingCardRequestControllers: Set<AbortController>;
  readonly transientInteractionCards: Map<
    string,
    { bot: BotConfig; taskId: string; handle: BotTransientInteractionCardHandle }
  >;
  readonly typingIntervals: Map<string, ReturnType<typeof setInterval>>;
  readonly typingTargets: Map<string, { bot: BotConfig; target: BotTypingTarget }>;
  readonly runningTasks: Set<string>;
  readonly topicContinuations: Map<
    string,
    ReturnType<typeof createTopicContinuation<PreparedTopicMessage>>
  >;
  readonly topicHistoryReady: Map<string, string>;
  readonly botHistoryEpoch: Map<string, number>;
  readonly groupHistoryEpoch: Map<string, number>;
  readonly topicStops: Map<string, Promise<void>>;
  readonly topicPreparation: ReturnType<typeof createTopicPreparationState>;
  readonly publishTopicPreparation: () => void;
  readonly topicGenerations: Map<string, number>;
  readonly topicReplies: Map<string, Map<string, (replies: BotOutboundMessage[]) => void>>;
  readonly liveStatusProgressByTaskId: Map<
    string,
    { kind: "message" | "thought" | "tool"; text: string }
  >;
  readonly runtimeByBotId: Map<string, BotRuntimeInfo>;
  readonly pendingSelectionsByContext: Map<string, SelectionPrompt>;
  readonly memoryDiagnostics: IDisposable;
  readonly pendingTaskSelectionsByContext: Map<string, Map<string, BotTaskSelectionEntry>>;
  readonly pendingWorkspaceSelectionsByContext: Map<
    string,
    Map<string, BotWorkspaceSelectionEntry>
  >;
  readonly pendingRemoteReconnectsByKey: Map<string, Promise<BotOutboundMessage[]>>;
  readonly recentRemoteReconnectAtByKey: Map<string, number>;
  readonly recentRemoteReconnectDeliveryAtByKey: Map<string, number>;
  readonly recentInboundDeliveryAtByKey: Map<string, number>;
  readonly inboundProcessingQueuesByContext: Map<string, Promise<void>>;
  readonly groupDeliverySenders: Map<string, ReturnType<typeof createGroupResultDelivery>>;
  queueCards: ReturnType<typeof createGroupQueueCardSync>;
  stateWriteTail: Promise<void>;
  botStorageMigrationPromise: Promise<void> | null;
  storageRecoveryPromise: Promise<void> | null;
  storageGeneration: number;
  cachedLocale: BotMessageLocale | undefined;
  shutdownPromise: Promise<void> | null;
  service?: BotsServiceInstance;
}

export type HelpMessageIdMap = Record<string, BotMessageId>;
