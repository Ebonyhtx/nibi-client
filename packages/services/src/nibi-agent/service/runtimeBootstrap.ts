import { randomUUID } from "node:crypto";
import { Emitter, type IDisposable } from "@nibi/rpc";
import type {
  AgentLaneResourceSample,
  LocalTtftFacts,
  NibiMcpResourceSample,
  NibiMcpTelemetryEvent,
  NibiPluginOperationProgressNotification,
  NibiProviderRuntimeHeadersCancelled,
  NibiProviderRuntimeHeadersRequestParams,
  NibiToolExecResource,
  TraceId,
} from "@nibi/shared";
import type { PluginUiToolResultNotification } from "@nibi/shared/mcp-apps";
import type {
  ConversationTelemetryFact,
  ConversationTopicWireCandidate,
  SessionsIndexTopicWireCandidate,
  WorkspaceConfigTopicWireCandidate,
} from "@nibi/shared/nibi-protocol-v4";
import { registerMemoryDiagnosticsProvider } from "#src/memoryDiagnostics.js";
import { createCuaOperationTurnTracker } from "../cuaOperationTurnTracker.js";
import type {
  NibiAgentCuaPermissionObservation,
  NibiAgentServiceEvent,
  NibiAgentSessionRuntimePreferencesRequest,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import { NibiAgentProcessManager } from "../nibiAgentProcessManager.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import {
  cuaOperationLogger,
  MCP_STATUS_LANE_IDLE_TIMEOUT_MS,
  type ActiveWorkspaceClient,
  type CreateNibiAgentServiceOptions,
  type NibiAgentRuntimeDeps,
  type NibiAgentRuntimeState,
  type PendingPermissionRequest,
  type PendingProviderRuntimeHeadersRequest,
  type PendingSessionRuntimePreferencesRequest,
  type SessionEventSequenceState,
  type V4SubscriptionRoute,
  type WaitingWorkspaceStartup,
} from "./types.js";

export interface RuntimeBootstrapHooks {
  onRuntimeRestarted: (workspaceKey: string) => void;
  onRuntimeUnavailable: (workspaceKey: string) => void;
}

export function createNibiAgentRuntimeState(
  options: CreateNibiAgentServiceOptions | undefined,
  runtimeDeps: NibiAgentRuntimeDeps,
  hooks: RuntimeBootstrapHooks,
): NibiAgentRuntimeState {
  const processManager = new NibiAgentProcessManager(options);
  // Windows indicator 与 macOS producer lifecycle client 共用已校验、去重的 sideband facts。
  const cuaOperationTurnTracker =
    options?.cuaOperationStateReporter || options?.onCuaPipSessionLifecycle
      ? createCuaOperationTurnTracker({
          ...(options?.cuaOperationStateReporter
            ? { reporter: options.cuaOperationStateReporter }
            : {}),
          ...(options?.onCuaPipSessionLifecycle
            ? { onPipSessionLifecycle: options.onCuaPipSessionLifecycle }
            : {}),
          ...(options?.onCuaTurnsIdle ? { onTurnsIdle: options.onCuaTurnsIdle } : {}),
          logger: {
            debug: (message) => cuaOperationLogger.debug(undefined, message),
            info: (message) => cuaOperationLogger.info(undefined, message),
            warn: (message) => cuaOperationLogger.warn(undefined, message),
          },
        })
      : undefined;

  const pluginProcessManager = new NibiAgentProcessManager({
    commandResolver: options?.commandResolver,
    presentationSurface: options?.presentationSurface,
    requestTimeoutMs: options?.requestTimeoutMs,
    resolveSpawnEnv: options?.resolveSpawnEnv,
    waitForSpawnAdmission: options?.waitForSpawnAdmission,
  });

  // 合并时误删了独立进程：mcp/list 的慢握手会堵住串行 stdio 队列，连带卡住插件卸载。
  // 恢复专用控制面进程及空闲回收；共享 workspace 路径，不共享请求队列或 watchdog。
  const mcpStatusProcessManager = new NibiAgentProcessManager({
    commandResolver: options?.commandResolver,
    presentationSurface: options?.presentationSurface,
    processLifecycleReporter: options?.processLifecycleReporter,
    requestTimeoutMs: options?.requestTimeoutMs,
    resolveSpawnEnv: options?.resolveSpawnEnv,
    waitForSpawnAdmission: options?.waitForSpawnAdmission,
    lane: "mcp-status",
    idleTimeoutMs: options?.mcpStatusIdleTimeoutMs ?? MCP_STATUS_LANE_IDLE_TIMEOUT_MS,
  });

  const sessionEmitters = new Map<string, Emitter<NibiAgentServiceEvent>>();
  const sessionEventSequenceStates = new Map<string, SessionEventSequenceState>();
  const pendingPermissions = new Map<string, PendingPermissionRequest>();
  const pendingUserInputs = new Map<string, PendingPermissionRequest>();
  // 内存诊断计数器：只读各 per-session 镜像表的 size。
  const memoryDiagnostics = registerMemoryDiagnosticsProvider("agent", () => ({
    sessionEmitters: sessionEmitters.size,
    seqStates: sessionEventSequenceStates.size,
    pendingPermissions: pendingPermissions.size,
    pendingUserInputs: pendingUserInputs.size,
  }));

  const v4RouteRuntimeRestartDisposable = processManager.onRuntimeRestarted(({ workspaceKey }) => {
    hooks.onRuntimeRestarted(workspaceKey);
  });

  const runtimeLifecycleDisposable = processManager.onRuntimeLifecycle((event) => {
    if (event.state !== "unavailable") return;
    hooks.onRuntimeUnavailable(event.workspaceKey);
  });

  return {
    options,
    processManager,
    pluginProcessManager,
    mcpStatusProcessManager,
    cuaOperationTurnTracker,
    automationRepo: runtimeDeps.automationRepo,
    automationService: runtimeDeps.automationService,
    automationTaskIndexRepo: runtimeDeps.automationTaskIndexRepo,
    sessionEmitters,
    providerRuntimeHeadersWorkspaceEmitters: new Map<
      string,
      Emitter<NibiProviderRuntimeHeadersRequestParams>
    >(),
    providerRuntimeHeadersCancelledEmitters: new Map<
      string,
      Emitter<NibiProviderRuntimeHeadersCancelled>
    >(),
    sessionRuntimePreferencesRequestEmitter:
      new Emitter<NibiAgentSessionRuntimePreferencesRequest>(),
    processResourceSampleEmitter: new Emitter<AgentLaneResourceSample>(),
    toolExecResourceEmitter: new Emitter<NibiToolExecResource>(),
    mcpResourceSamplesEmitter: new Emitter<NibiMcpResourceSample[]>(),
    mcpTelemetryEmitter: new Emitter<NibiMcpTelemetryEvent>(),
    pluginOperationProgressEmitters: new Map<
      string,
      Emitter<NibiPluginOperationProgressNotification>
    >(),
    conversationFrameEmitters: new Map<string, Emitter<ConversationTopicWireCandidate>>(),
    localTtftFactsEmitter: new Emitter<{ workspaceKey: string; facts: LocalTtftFacts }>(),
    conversationTelemetryFactEmitters: new Map<string, Emitter<ConversationTelemetryFact>>(),
    pluginUiToolResultEmitter: new Emitter<
      PluginUiToolResultNotification & NibiAgentWorkspaceTarget
    >(),
    cuaPermissionObservationEmitter: new Emitter<NibiAgentCuaPermissionObservation>(),
    sessionsIndexFrameEmitters: new Map<string, Emitter<SessionsIndexTopicWireCandidate>>(),
    workspaceConfigFrameEmitters: new Map<string, Emitter<WorkspaceConfigTopicWireCandidate>>(),
    v4ConnectionId: `host-${randomUUID()}`,
    v4SubscriptionRoutes: new Map<string, V4SubscriptionRoute>(),
    v4RouteKeyByOwnership: new Map<string, string>(),
    v4RouteRuntimeRestartDisposable,
    runtimeLifecycleDisposable,
    sessionEventSequenceStates,
    wiredClients: new WeakSet<NibiProtocolClient>(),
    clientDisposables: new WeakMap<NibiProtocolClient, IDisposable[]>(),
    pendingPermissions,
    pendingUserInputs,
    memoryDiagnostics,
    pendingProviderRuntimeHeaders: new Map<string, PendingProviderRuntimeHeadersRequest>(),
    pendingSessionRuntimePreferences: new Map<string, PendingSessionRuntimePreferencesRequest>(),
    activeClientsByWorkspaceKey: new Map<string, ActiveWorkspaceClient>(),
    interactionPreferenceSyncByWorkspaceKey: new Map<string, Promise<void>>(),
    conversationQuoteCommentChecks: new WeakMap<NibiProtocolClient, Promise<boolean>>(),
    worktreeCwdChecks: new WeakMap<NibiProtocolClient, Promise<boolean>>(),
    latestAppRuntimePreferences: undefined,
    dynamicWorkflowOffer: undefined,
    pushedDynamicWorkflowUserMode: undefined,
    dynamicWorkflowPolicySyncByWorkspaceKey: new Map<string, Promise<void>>(),
    waitingWorkspaceStartups: new Map<string, WaitingWorkspaceStartup>(),
    accountConfigSyncByClient: new WeakMap<NibiProtocolClient, Promise<void>>(),
    accountConfigReceivedRevisionByClient: new WeakMap<NibiProtocolClient, string>(),
    sessionTraceIdBySessionKey: new Map<string, TraceId>(),
    accountRequestAuthService: options?.accountRequestAuthService,
    accountProviderConfigSource: options?.accountProviderConfigSource,
    modelSelectionReadinessSource: options?.modelSelectionReadinessSource,
    sessionRuntimePreferencesAuthority: options?.sessionRuntimePreferencesAuthority ?? "local",
    resolveSessionRuntimePreferences: options?.resolveSessionRuntimePreferences,
    modelSelectionSubscription: undefined,
    accountProviderConfigUnsubscribe: undefined,
  };
}

export function disposeNibiAgentLocalState(
  state: NibiAgentRuntimeState,
  deps: {
    cancelAllWaitingWorkspaceStartups: () => void;
    clearV4SubscriptionRoutes: () => void;
  },
): void {
  state.accountProviderConfigUnsubscribe?.();
  state.accountProviderConfigUnsubscribe = undefined;
  state.modelSelectionSubscription?.dispose();
  state.modelSelectionSubscription = undefined;
  state.memoryDiagnostics.dispose();
  for (const emitter of state.sessionEmitters.values()) {
    emitter.dispose();
  }
  state.sessionEmitters.clear();
  for (const emitter of state.providerRuntimeHeadersWorkspaceEmitters.values()) {
    emitter.dispose();
  }
  state.providerRuntimeHeadersWorkspaceEmitters.clear();
  for (const emitter of state.providerRuntimeHeadersCancelledEmitters.values()) {
    emitter.dispose();
  }
  state.providerRuntimeHeadersCancelledEmitters.clear();
  state.sessionRuntimePreferencesRequestEmitter.dispose();
  state.processResourceSampleEmitter.dispose();
  state.mcpTelemetryEmitter.dispose();
  state.toolExecResourceEmitter.dispose();
  state.mcpResourceSamplesEmitter.dispose();
  for (const emitter of state.pluginOperationProgressEmitters.values()) {
    emitter.dispose();
  }
  state.pluginOperationProgressEmitters.clear();
  for (const emitter of state.conversationFrameEmitters.values()) {
    emitter.dispose();
  }
  state.conversationFrameEmitters.clear();
  for (const emitter of state.conversationTelemetryFactEmitters.values()) {
    emitter.dispose();
  }
  state.conversationTelemetryFactEmitters.clear();
  state.localTtftFactsEmitter.dispose();
  state.cuaPermissionObservationEmitter.dispose();
  state.pluginUiToolResultEmitter.dispose();
  for (const emitter of state.workspaceConfigFrameEmitters.values()) {
    emitter.dispose();
  }
  state.workspaceConfigFrameEmitters.clear();
  for (const emitter of state.sessionsIndexFrameEmitters.values()) {
    emitter.dispose();
  }
  state.sessionsIndexFrameEmitters.clear();
  state.sessionEventSequenceStates.clear();
  state.sessionTraceIdBySessionKey.clear();
  state.pendingPermissions.clear();
  state.pendingUserInputs.clear();
  state.pendingProviderRuntimeHeaders.clear();
  for (const pending of state.pendingSessionRuntimePreferences.values()) {
    clearTimeout(pending.timeout);
  }
  state.pendingSessionRuntimePreferences.clear();
  state.activeClientsByWorkspaceKey.clear();
  deps.cancelAllWaitingWorkspaceStartups();
  state.interactionPreferenceSyncByWorkspaceKey.clear();
  state.cuaOperationTurnTracker?.clearAll();
  deps.clearV4SubscriptionRoutes();
  state.v4RouteRuntimeRestartDisposable.dispose();
  state.runtimeLifecycleDisposable.dispose();
}
