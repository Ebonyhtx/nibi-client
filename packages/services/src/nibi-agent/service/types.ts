import type { PipSessionEvent } from "@nibi/cua/pip-session";
import type {
  AccountProviderConfigSnapshot,
  ModelSelectionView,
  ProviderSource,
} from "@nibi/provider";
import type { Emitter, IDisposable } from "@nibi/rpc";
import type {
  ChannelReplyHostRequest,
  ChannelReplyResult,
  DynamicWorkflowClientConfig,
  DynamicWorkflowMode,
  LocalTtftFacts,
  NibiAutomation,
  NibiAutomationCreateParams,
  NibiAutomationRun,
  NibiAutomationUpdateParams,
  NibiPluginOperationProgressNotification,
  NibiPromptAttachment,
  NibiProtocolRequestId,
  NibiProtocolTrace,
  NibiProviderRuntimeHeadersCancelled,
  NibiProviderRuntimeHeadersRequestParams,
  NibiSessionRuntimePreferencesResult,
  NibiSessionRuntimePreferencesScope,
  NibiTopicResourceReadParams,
  ProjectExecutionSnapshot,
  SubagentRuntimeConfig,
  TraceId,
} from "@nibi/shared";
import type { PluginUiToolResultNotification } from "@nibi/shared/mcp-apps";
import type {
  ConversationTelemetryFact,
  ConversationTopicWireCandidate,
  SessionsIndexTopicWireCandidate,
  WorkspaceConfigTopicWireCandidate,
} from "@nibi/shared/nibi-protocol-v4";
import type { IAppControlReverseRpc } from "#src/app-control/contract.js";
import { createServiceLogger } from "#src/logger/serviceLogger.js";
import type { IAccountRequestAuthService } from "#src/model-provider/accountRequestAuthService.js";
import type { AutomationRepo } from "#src/session/automationRepo.js";
import type { TaskIndexRepo } from "#src/session/taskIndexRepo.js";
import type {
  AgentLaneResourceSample,
  NibiMcpResourceSample,
  NibiMcpTelemetryEvent,
  NibiToolExecResource,
} from "@nibi/shared";
import type {
  createCuaOperationTurnTracker,
  CuaOperationStateReporter,
  CuaOperationWorkspaceTarget,
} from "../cuaOperationTurnTracker.js";
import type {
  INibiAgentService,
  NibiAgentAppRuntimePreferences,
  NibiAgentCuaPermissionObservation,
  NibiAgentServiceEvent,
  NibiAgentSessionRuntimePreferencesRequest,
  NibiAgentSessionTarget,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import type { BrowserAmbientContextExecutor } from "../nibiAgentBrowserAmbientContext.js";
import type {
  NibiAgentProcessManager,
  NibiAgentProcessManagerOptions,
} from "../nibiAgentProcessManager.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";

export const logger = createServiceLogger("nibi-agent-service");
export const cuaOperationLogger = createServiceLogger("cua-operation-turn");
export const PLUGIN_MANAGEMENT_WORKSPACE_DIR_NAME = "plugin-workspace";
// 状态探测完成后释放闲置的 MCP 子进程；只作用于控制面，不回收会话进程。
export const MCP_STATUS_LANE_IDLE_TIMEOUT_MS = 5 * 60_000;
// 官方 Claude marketplace 首次接入需要 clone/copy GitHub 仓库，30s 默认协议超时会杀掉健康 agent。
// 插件市场管理属于低频网络 I/O 操作，单独放宽超时，不影响普通会话消息的实时失败边界。
export const PLUGIN_MANAGEMENT_REQUEST_TIMEOUT_MS = 5 * 60_000;
/** 资源管理器每秒刷新；子进程映射是纯内存请求，超时就当本轮无映射，不能拖慢采样节拍。 */
export const CHILD_PROCESSES_REQUEST_TIMEOUT_MS = 800;
export const PLUGIN_OPERATION_CANCEL_REQUEST_TIMEOUT_MS = 5_000;
export const SESSION_COMPACT_REQUEST_TIMEOUT_MS = 5 * 60_000;

// onDynamicSessionEvent 建立上游订阅时若 getClient / sessionSubscribe 瞬时失败
// （agent 进程刚启动、runtime 抛 "Session is not active" 竞态、transport 抖动），
// 直接 .catch(() => {}) 静默吞掉且不重试的话，调用方（含 syncer shadow 订阅）会把
// emitter.event 当作"订阅成功"缓存，永不重建——这条 session 的终态事件再也到不了，
// sqlite 停在旧状态、侧边栏 spinner 转不停。这里改为有限次指数退避重试，覆盖瞬时失败窗口。
export const SESSION_SUBSCRIBE_RETRY_BASE_DELAY_MS = 500;
export const SESSION_SUBSCRIBE_RETRY_MAX_DELAY_MS = 5_000;
export const SESSION_SUBSCRIBE_MAX_ATTEMPTS = 8;
export const MAX_TRACKED_SESSION_EVENT_IDS = 10_000;
export const MAX_SESSION_EVENT_SEQ_STATES = 256;
export const MAX_SESSION_TRACE_IDS = 512;

export type SessionCreateCompatField =
  | "persistence"
  | "thoughtLevel"
  | "mcpServers"
  | "toolAllowlist"
  | "toolDenylist"
  | "dynamicWorkflowEnabled"
  | "dynamicWorkflowMode";

export type SessionResumeCompatField =
  | "thoughtLevel"
  | "mcpServers"
  | "toolAllowlist"
  | "toolDenylist"
  | "dynamicWorkflowEnabled"
  | "dynamicWorkflowMode";

export type SessionSendCompatField =
  | "browserAmbientContext"
  | "automationId"
  | "botDeliveryTarget"
  | "toolDenylist";

export const SESSION_CREATE_OPTIONAL_COMPAT_FIELDS = new Set<SessionCreateCompatField>([
  "persistence",
  "thoughtLevel",
  "mcpServers",
  // CUA 工具隔离新增：buildSessionCreateParams 会带 toolAllowlist/toolDenylist。若旧 app-server
  // 的 .strict() schema 不认，需可降级重试而不是整个 createSession 硬失败。
  "toolAllowlist",
  "toolDenylist",
  // 动态工作流灰度 flag 同理：旧 CLI 不认时
  // 省略重试，工作流工具簇随之不注册，绝不让整个 create 硬失败。
  "dynamicWorkflowEnabled",
  // 灰度 mode（launch.md「On demand: activation」）：只认布尔的 CLI 省略它后按 alwaysOn 行事。
  "dynamicWorkflowMode",
]);

export const SESSION_RESUME_OPTIONAL_COMPAT_FIELDS = new Set<SessionResumeCompatField>([
  "thoughtLevel",
  "mcpServers",
  // 冷恢复也带工具面约束；旧 app-server 不认时降级重试而不是硬失败（与 create 一致）。
  "toolAllowlist",
  "toolDenylist",
  "dynamicWorkflowEnabled",
  "dynamicWorkflowMode",
]);

export const SESSION_SEND_OPTIONAL_COMPAT_FIELDS = new Set<SessionSendCompatField>([
  "browserAmbientContext",
  "automationId",
  "botDeliveryTarget",
  "toolDenylist",
]);

export interface PendingPermissionRequest {
  client: NibiProtocolClient;
  protocolRequestId: NibiProtocolRequestId;
}

export interface PendingProviderRuntimeHeadersRequest extends PendingPermissionRequest {
  request: NibiProviderRuntimeHeadersRequestParams;
  responding?: boolean;
}

export interface PendingSessionRuntimePreferencesRequest extends PendingPermissionRequest {
  workspace: NibiAgentWorkspaceTarget;
  request: NibiAgentSessionRuntimePreferencesRequest;
  timeout: ReturnType<typeof setTimeout>;
  workspaceKey: string;
}

export interface SessionEventSequenceState {
  assignedSeqByEventId: Map<string, number>;
  assignedSeqEventIds: string[];
  liveEventIds: Set<string>;
  liveEventIdOrder: string[];
  lastAssignedSeq: number;
}

/**
 * 进程级 Provider Registry 的只读选择投影。
 *
 * 本地 Worker 自己持有完整 Registry；Host 只用这份投影判断模型执行是否可以启动，
 * 不能再把它扩张成 runtimeModel 并覆盖 Worker 的执行事实源。
 */
export interface ModelSelectionReadinessSource {
  getView(): Promise<ModelSelectionView>;
  onDidChange?: (listener: (view: ModelSelectionView) => void) => IDisposable;
}

export interface NibiAgentProviderReadinessSnapshot {
  readonly providerCount: number;
  readonly revision: string;
  readonly readiness: {
    readonly ready: boolean;
    readonly providerId?: string;
    readonly modelId?: string;
  };
}

export interface WaitingWorkspaceStartup {
  cancelled: boolean;
  lastLoggedRevision?: string;
  starting?: Promise<NibiProtocolClient>;
  workspace: NibiAgentWorkspaceTarget;
}

export interface ActiveWorkspaceClient {
  client: NibiProtocolClient;
  interactionPreferencesReady?: Promise<void>;
  /**
   * 只记录该进程生命周期内是否曾通过 provider/model 启动门禁。
   * 只读 topic 可以先启动 CLI，但不能因此让后续 create/command 绕过门禁。
   */
  modelExecutionEnabled: boolean;
  workspace: NibiAgentWorkspaceTarget;
  /**
   * 该 CLI 进程当前持有的动态工作流策略（launch.md「The user's choice」）。CLI 启动时缺省关闭，
   * 只在 workspace/updateDynamicWorkflowPolicy 成功后更新；重同步据此跳过没有变化的请求。
   */
  dynamicWorkflowPolicyMode: DynamicWorkflowMode;
}

export interface V4SubscriptionRoute {
  workspaceKey: string;
  topic: string;
  subscriptionId: string;
  connectionId: string;
}

export interface CreateNibiAgentServiceOptions extends Omit<
  NibiAgentProcessManagerOptions,
  "idleTimeoutMs"
> {
  /** 仅供 MCP 状态探测进程使用，不能把空闲回收传给 chat。 */
  mcpStatusIdleTimeoutMs?: number;
  accountProviderConfigSource?: ProviderSource<AccountProviderConfigSnapshot>;
  accountRequestAuthService?: IAccountRequestAuthService;
  /** Desktop Host 请求 Main 登记 Agent 已授权的精确本地视频路径。 */
  authorizeLocalMediaPreviewPath?: (path: string) => Promise<string>;
  modelSelectionReadinessSource?: ModelSelectionReadinessSource;
  readSubagentRuntimeConfig?: (workspace: {
    workspacePath: string;
    workspaceIdentity?: string;
  }) => Promise<SubagentRuntimeConfig>;
  sessionRuntimePreferencesAuthority?: "local" | "external";
  prepareProjectExecution?: (projectId: string) => Promise<ProjectExecutionSnapshot>;
  prepareSessionCreation?: (
    target: NibiAgentSessionTarget & {
      projectId: string | null;
      additionalDirectories?: string[];
    },
  ) => Promise<string[]>;
  /**
   * 删除 createSession 预留、但从未落过 CLI facts 的索引行。
   *
   * 只在 createSession 被明确拒绝或 deleteSession 已确认回收时调用；实现必须是
   * “仅无 CLI 事实才删除”，不能借清理路径删真实会话。
   */
  discardPreparedSession?: (target: {
    workspacePath: string;
    workspaceIdentity?: string;
    taskId: string;
  }) => Promise<boolean>;
  resolveSessionDirectories?: (target: NibiAgentSessionTarget) => Promise<string[]>;
  /**
   * 受管 worktree 删除租约闸门：包裹会话命令与冷订阅。删除期间拒绝 cwd 位于 worktree 内的
   * 会话操作，并让删除方等待已通过闸门的操作结束。
   */
  runSessionOperation?: <T>(
    target: NibiAgentWorkspaceTarget & { sessionId: string },
    operation: () => Promise<T>,
  ) => Promise<T>;
  resolveSessionRuntimePreferences?: (
    scope: NibiSessionRuntimePreferencesScope,
  ) => Promise<NibiSessionRuntimePreferencesResult>;
  /** manual run 落库后由当前 host 直接派发；返回时 prompt 必须已被 session 接受。 */
  onAutomationManualRunRequested?: (params: {
    automation: NibiAutomation;
    run: NibiAutomationRun;
  }) => Promise<void>;
  /**
   * 动态工作流灰度快照。Host 是唯一裁决者：
   * 结果既作为 workspace 级事实下发给 CLI，也决定 session create/resume/v4 是否带
   * dynamicWorkflowEnabled。缺省不传（纯 CLI 装配）= 永远关闭，与 CLI 缺省一致。
   */
  resolveDynamicWorkflowClientConfig?: () => Promise<DynamicWorkflowClientConfig | undefined>;
  /**
   * 用户选择的读取点（launch.md「The user's choice」）：拥有设置权威的 Host 注入，每次使用时读取
   * 设置文件。desktop-attached remote Host 不注入，改用 desktop 推来的值（syncDynamicWorkflowUserMode）。
   */
  resolveDynamicWorkflowUserMode?: () => Promise<DynamicWorkflowMode | undefined>;
  /** 用户选择同步后交给装配层转发（Desktop Host 推给本窗口的远程 Host）；值取自本机设置。 */
  forwardDynamicWorkflowUserMode?: (mode: DynamicWorkflowMode | undefined) => void;
  /**
   * browser-use 执行桥：把 agent 的 interaction/browserExecute 反向请求转发到 main
   * （WebContentsView+CDP）。desktop host 装配时注入；缺省（纯 CLI/远控无 main）则
   * browser 命令返回 backend_unavailable，不影响其它功能。
   */
  browserControlExecutor?: BrowserAmbientContextExecutor;
  channelReplyExecutor?: (request: ChannelReplyHostRequest) => Promise<ChannelReplyResult>;
  topicResourceExecutor?: (
    request: NibiTopicResourceReadParams & NibiAgentWorkspaceTarget & { trace?: NibiProtocolTrace },
    signal: AbortSignal,
  ) => Promise<NibiPromptAttachment>;
  topicResourceValidator?: (
    request: NibiTopicResourceReadParams & NibiAgentWorkspaceTarget & { trace?: NibiProtocolTrace },
    signal: AbortSignal,
  ) => Promise<void>;
  /** desktop-local Host 注入；只消费已校验、已去重的 live session event。 */
  cuaOperationStateReporter?: CuaOperationStateReporter;
  /**
   * CUA turn 全部结束时回调（宿主的"这次操控结束了"权威信号）。
   * 用途：释放 Helper 的输入租约——否则上一会话的租约会让下一会话被 CONTROLLER_BUSY 挡住
   * （真机 2026-10-12 用户双会话实测）。
   */
  onCuaTurnsIdle?: () => void;
  onCuaPipSessionLifecycle?: (
    workspace: CuaOperationWorkspaceTarget,
    event: Exclude<PipSessionEvent, { kind: "focus-changed" }>,
  ) => void;
  /** App-exclusive 会话控制的反向请求处理器（Host 装配注入；缺席按 unavailable 回包）。 */
  appControlExecutor?: IAppControlReverseRpc;
  /**
   * Main 推送的实时回复语言（null = 未设置）：`session/readReplyLanguage` 只应答这份内存，
   * 不做 IO；不注入的宿主一律回答 null（docs/i18n/agent-reply-language.md 的 NIBI 对应语义）。
   */
  resolveReplyLanguage?: () => string | null;
}

export interface NibiAgentAutomationPort {
  list(workspace?: NibiAgentWorkspaceTarget): Promise<NibiAutomation[]>;
  create(params: NibiAutomationCreateParams): Promise<NibiAutomation>;
  hasTaskBinding(params: {
    workspacePath: string;
    workspaceIdentity?: string;
    targetTaskId: string;
  }): Promise<boolean>;
  update(
    automationId: string,
    patch: NibiAutomationUpdateParams,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<NibiAutomation | null>;
  delete(
    automationId: string,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<boolean>;
  setEnabled(
    automationId: string,
    enabled: boolean,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<void>;
  restart(
    automationId: string,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<void>;
  runNow(
    automationId: string,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<{ automation: NibiAutomation; run: NibiAutomationRun } | null>;
  listRuns(
    automationId: string,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<NibiAutomationRun[]>;
  deleteRun(
    runId: string,
    workspace?: { workspacePath: string; workspaceIdentity?: string },
  ): Promise<void>;
}

export interface NibiAgentRuntimeDeps {
  automationRepo: AutomationRepo;
  automationService: NibiAgentAutomationPort;
  automationTaskIndexRepo: TaskIndexRepo;
}

export type NibiAgentServiceInstance = INibiAgentService & {
  disposeAllAndWait(): Promise<void>;
};

export interface NibiAgentRuntimeState {
  readonly options: CreateNibiAgentServiceOptions | undefined;
  readonly processManager: NibiAgentProcessManager;
  readonly pluginProcessManager: NibiAgentProcessManager;
  readonly mcpStatusProcessManager: NibiAgentProcessManager;
  readonly cuaOperationTurnTracker: ReturnType<typeof createCuaOperationTurnTracker> | undefined;
  readonly automationRepo: AutomationRepo;
  readonly automationService: NibiAgentAutomationPort;
  readonly automationTaskIndexRepo: TaskIndexRepo;
  readonly sessionEmitters: Map<string, Emitter<NibiAgentServiceEvent>>;
  /**
   * 已经记过"首次发放官方身份头"审计日志的 (pluginId, mcpKey, workspaceKey)。
   *
   * 存在理由：成功路径不能只记 debug——生产构建的最低级别是 Info，事后无法回答
   * "凭据被哪个插件取走过"。但每次 initialize / tools\_list / tools\_call 都会触发一次发放，
   * 全量记 info 就是消息量级的日志膨胀。折中：每个三元组只在本进程内首次发放时记一条 info，
   * 之后仍走 debug。审计线索到"哪个插件、哪个 workspace、什么时候第一次拿"这个粒度。
   */
  readonly providerRuntimeHeadersWorkspaceEmitters: Map<
    string,
    Emitter<NibiProviderRuntimeHeadersRequestParams>
  >;
  readonly providerRuntimeHeadersCancelledEmitters: Map<
    string,
    Emitter<NibiProviderRuntimeHeadersCancelled>
  >;
  readonly sessionRuntimePreferencesRequestEmitter: Emitter<NibiAgentSessionRuntimePreferencesRequest>;
  readonly processResourceSampleEmitter: Emitter<AgentLaneResourceSample>;
  readonly toolExecResourceEmitter: Emitter<NibiToolExecResource>;
  readonly mcpResourceSamplesEmitter: Emitter<NibiMcpResourceSample[]>;
  readonly mcpTelemetryEmitter: Emitter<NibiMcpTelemetryEvent>;
  readonly pluginOperationProgressEmitters: Map<
    string,
    Emitter<NibiPluginOperationProgressNotification>
  >;
  // v4 conversation 帧 fan-out：workspace 级 emitter，renderer 侧按 topic 自行路由。
  readonly conversationFrameEmitters: Map<string, Emitter<ConversationTopicWireCandidate>>;
  readonly localTtftFactsEmitter: Emitter<{ workspaceKey: string; facts: LocalTtftFacts }>;
  readonly conversationTelemetryFactEmitters: Map<string, Emitter<ConversationTelemetryFact>>;
  readonly pluginUiToolResultEmitter: Emitter<
    PluginUiToolResultNotification & NibiAgentWorkspaceTarget
  >;
  readonly cuaPermissionObservationEmitter: Emitter<NibiAgentCuaPermissionObservation>;
  // sessions-index 帧 fan-out：与 conversation 同一 conversationFrame 通知，按 topic 前缀分流到此 emitter。
  readonly sessionsIndexFrameEmitters: Map<string, Emitter<SessionsIndexTopicWireCandidate>>;
  // workspace-config 帧 fan-out：配置目录活性（task-index syncer 消费），同一通知按前缀分流。
  readonly workspaceConfigFrameEmitters: Map<string, Emitter<WorkspaceConfigTopicWireCandidate>>;
  // v4 订阅替换按 (connectionId, topic) 判定；每个 host process 服务一个
  // renderer 窗口，一个稳定 connectionId 即可让重订阅天然替换旧订阅。
  readonly v4ConnectionId: string;
  readonly v4SubscriptionRoutes: Map<string, V4SubscriptionRoute>;
  readonly v4RouteKeyByOwnership: Map<string, string>;
  readonly v4RouteRuntimeRestartDisposable: IDisposable;
  readonly runtimeLifecycleDisposable: IDisposable;
  readonly sessionEventSequenceStates: Map<string, SessionEventSequenceState>;
  readonly wiredClients: WeakSet<NibiProtocolClient>;
  readonly clientDisposables: WeakMap<NibiProtocolClient, IDisposable[]>;
  readonly pendingPermissions: Map<string, PendingPermissionRequest>;
  readonly pendingUserInputs: Map<string, PendingPermissionRequest>;
  readonly memoryDiagnostics: IDisposable;
  readonly pendingProviderRuntimeHeaders: Map<string, PendingProviderRuntimeHeadersRequest>;
  readonly pendingSessionRuntimePreferences: Map<string, PendingSessionRuntimePreferencesRequest>;
  readonly activeClientsByWorkspaceKey: Map<string, ActiveWorkspaceClient>;
  readonly interactionPreferenceSyncByWorkspaceKey: Map<string, Promise<void>>;
  /** runtime/capabilities 探测按物理连接缓存：同一连接的换代重连会拿到新 client 重新探测。 */
  readonly conversationQuoteCommentChecks: WeakMap<NibiProtocolClient, Promise<boolean>>;
  /** 受管 worktree 的 cwd 能力同样按物理连接缓存。 */
  readonly worktreeCwdChecks: WeakMap<NibiProtocolClient, Promise<boolean>>;
  latestAppRuntimePreferences: NibiAgentAppRuntimePreferences | undefined;
  /** 服务端「提供」的进程内单次读取；见 resolveDynamicWorkflowGate 的注释。 */
  dynamicWorkflowOffer: Promise<DynamicWorkflowClientConfig | undefined> | undefined;
  /** desktop 推来的用户选择；只在没有本机设置权威（未注入 resolveDynamicWorkflowUserMode）时使用。 */
  pushedDynamicWorkflowUserMode: DynamicWorkflowMode | undefined;
  /** 每个 workspace 的策略同步链：后入队的步骤在前一步落地后才读取生效模式并发送。 */
  readonly dynamicWorkflowPolicySyncByWorkspaceKey: Map<string, Promise<void>>;
  readonly waitingWorkspaceStartups: Map<string, WaitingWorkspaceStartup>;
  readonly accountConfigSyncByClient: WeakMap<NibiProtocolClient, Promise<void>>;
  // 此缓存只去重已交付的账号快照，不表示 Worker 的 Registry 已应用该版本。
  readonly accountConfigReceivedRevisionByClient: WeakMap<NibiProtocolClient, string>;
  readonly sessionTraceIdBySessionKey: Map<string, TraceId>;
  readonly accountRequestAuthService: IAccountRequestAuthService | undefined;
  readonly accountProviderConfigSource: ProviderSource<AccountProviderConfigSnapshot> | undefined;
  readonly modelSelectionReadinessSource: ModelSelectionReadinessSource | undefined;
  readonly sessionRuntimePreferencesAuthority: "local" | "external";
  readonly resolveSessionRuntimePreferences:
    | CreateNibiAgentServiceOptions["resolveSessionRuntimePreferences"]
    | undefined;
  modelSelectionSubscription: IDisposable | undefined;
  accountProviderConfigUnsubscribe: (() => void) | undefined;
}
