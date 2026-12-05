import { randomUUID } from "node:crypto";
import {
  NIBI_AGENT_PROVIDER_NOT_READY_REASON,
  NIBI_PROTOCOL_NAME,
  NIBI_PROTOCOL_VERSION,
  nibiProtocolMethods,
  nibiRuntimeCapabilitiesSchema,
  nibiSessionListResultSchema,
  nibiSessionStateSnapshotSchema,
  nibiSessionSubagentsResultSchema,
  normalizeDynamicWorkflowMode,
  resolveWorkspaceKey,
  type DynamicWorkflowMode,
  type NibiSessionStateSnapshot,
  type TraceId,
} from "@nibi/shared";
import {
  V4_METHODS,
  v4ConversationUsageResultSchema,
  v4UsageStatsResultSchema,
} from "@nibi/shared/nibi-protocol-v4";
import { isNibiAgentSessionDataUnsupportedError } from "../nibiAgentErrors.js";
import type {
  INibiAgentService,
  NibiAgentAppRuntimePreferences,
  NibiAgentAppUsageParams,
  NibiAgentCreateSessionParams,
  NibiAgentInitializeResult,
  NibiAgentListSessionSubagentsParams,
  NibiAgentListSessionsParams,
  NibiAgentResumeSessionParams,
  NibiAgentSessionDataParams,
  NibiAgentSessionDataPurgeParams,
  NibiAgentSessionDeletionExecuteParams,
  NibiAgentSessionDeletionParams,
  NibiAgentSessionTarget,
  NibiAgentTaskTokenUsageParams,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import {
  requestSessionDataMeasure,
  requestSessionDataPurge,
  requestSessionDeletionExecute,
  requestSessionDeletionPreview,
} from "../sessionDataRequest.js";
import type { ClientPoolOps } from "./clientPool.js";
import {
  buildSessionCreateParams,
  buildSessionResumeParams,
  buildWorkspaceRef,
  formatModelSelectionForLog,
  getMcpServerCount,
  getMcpServerNames,
  getSessionCreateCompatFields,
  getSessionResumeCompatFields,
  isProviderNotReadyError,
  sessionEventKey,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { logger, type NibiAgentRuntimeState } from "./types.js";
import type { V4RoutingAndWorkflowOps } from "./v4RoutingAndWorkflow.js";

export type SessionLifecyclePublicOps = Pick<
  INibiAgentService,
  | "prepareStorage"
  | "getStorageStartupState"
  | "onDynamicStorageStartupState"
  | "hasActiveCuaOperationTurn"
  | "initialize"
  | "syncDynamicWorkflowUserMode"
  | "syncAppRuntimePreferences"
  | "getWorkspaceRuntimeIdentity"
  | "supportsConversationQuoteComment"
  | "supportsWorktreeCwd"
  | "restartSessionRuntime"
  | "createSession"
  | "resumeSession"
  | "listSessions"
  | "listSessionSubagents"
  | "getAppUsageStats"
  | "getTaskTokenUsage"
  | "measureSessionData"
  | "purgeSessionData"
  | "supportsSessionData"
  | "previewSessionDeletion"
  | "executeSessionDeletion"
  | "disposeWorkspace"
  | "disposeAll"
> & {
  disposeAllAndWait(): Promise<void>;
};

export function createSessionLifecycleOps(
  state: NibiAgentRuntimeState,
  deps: {
    clientPool: ClientPoolOps;
    authOps: ProviderAuthAndPreferencesOps;
    v4Routing: V4RoutingAndWorkflowOps;
    rememberSessionTrace: (
      target: NibiAgentSessionTarget,
      snapshot: NibiSessionStateSnapshot,
    ) => TraceId | undefined;
    getSessionTraceId: (target: NibiAgentSessionTarget) => TraceId | undefined;
    disposeLocalState: () => void;
  },
): SessionLifecyclePublicOps {
  return {
    async prepareStorage(params) {
      const client = await state.processManager.getClient(params);
      deps.clientPool.wireClient(client, params, "chat");
      await client.storageStartup.wait();
    },

    async getStorageStartupState(params) {
      return state.processManager.getStorageStartupState(params);
    },

    onDynamicStorageStartupState(params) {
      const workspaceKey = resolveWorkspaceKey(params);
      return (listener) =>
        state.processManager.onStorageStartupChanged((event) => {
          if (event.workspaceKey === workspaceKey) listener(event.snapshot);
        });
    },

    hasActiveCuaOperationTurn(): boolean {
      return state.cuaOperationTurnTracker?.hasActiveTurn() ?? false;
    },

    async initialize(params: NibiAgentWorkspaceTarget): Promise<NibiAgentInitializeResult> {
      const workspaceKey = resolveWorkspaceKey(params);
      const startedAt = Date.now();
      logger.info(undefined, "开始初始化 Nibi agent", {
        workspaceKey,
        workspacePath: params.workspacePath,
      });
      try {
        const client = await deps.clientPool.getClient(params);
        logger.info(undefined, "Nibi agent 初始化完成", {
          durationMs: Date.now() - startedAt,
          transportKind: client.transportKind === "websocket" ? "websocket" : "stdio",
          workspaceKey,
          workspacePath: params.workspacePath,
        });
        return {
          available: true,
          workspaceKey,
          protocolName: NIBI_PROTOCOL_NAME,
          protocolVersion: NIBI_PROTOCOL_VERSION,
          transportKind: client.transportKind === "websocket" ? "websocket" : "stdio",
        };
      } catch (error) {
        const providerNotReady = isProviderNotReadyError(error);
        logger[providerNotReady ? "info" : "warn"](
          undefined,
          providerNotReady ? "NIBI agent 等待 provider/model 就绪" : "NIBI agent 初始化失败",
          {
            durationMs: Date.now() - startedAt,
            message: error instanceof Error ? error.message : String(error),
            workspaceKey,
            workspacePath: params.workspacePath,
          },
        );
        // initialize 现在承担 host 启动预热职责，但首屏不能因为 agent 缺失直接崩溃。
        // 保留 available=false 结果，让 UI/调用方沿用既有的可恢复错误路径。
        return {
          available: false,
          workspaceKey,
          protocolName: NIBI_PROTOCOL_NAME,
          protocolVersion: NIBI_PROTOCOL_VERSION,
          reason: error instanceof Error ? error.message : String(error),
          ...(providerNotReady ? { reasonCode: NIBI_AGENT_PROVIDER_NOT_READY_REASON } : {}),
        };
      }
    },

    async syncDynamicWorkflowUserMode(params: { mode?: DynamicWorkflowMode }): Promise<void> {
      // launch.md「The user's choice」：本机有设置权威时传入值只是变更信号，以设置文件为准；
      // desktop-attached remote Host 没有本机设置，推来的值就是选择。
      state.pushedDynamicWorkflowUserMode = normalizeDynamicWorkflowMode(params.mode);
      state.options?.forwardDynamicWorkflowUserMode?.(
        await deps.v4Routing.resolveDynamicWorkflowUserMode(),
      );
      await Promise.all(
        [...state.activeClientsByWorkspaceKey.values()].map((entry) =>
          deps.v4Routing.enqueueDynamicWorkflowPolicySync(entry),
        ),
      );
    },

    async syncAppRuntimePreferences(preferences: NibiAgentAppRuntimePreferences): Promise<void> {
      const normalizedPreferences: NibiAgentAppRuntimePreferences = {
        ...preferences,
        modelIoFullRetentionEnabled: preferences.modelIoFullRetentionEnabled === true,
      };
      state.latestAppRuntimePreferences = normalizedPreferences;
      const activeClients = [...state.activeClientsByWorkspaceKey.values()];
      await Promise.all(
        activeClients.map((entry) =>
          deps.authOps.enqueueInteractionPreferenceSync({
            client: entry.client,
            preferences: { ...normalizedPreferences },
            workspace: entry.workspace,
          }),
        ),
      );
    },

    async getWorkspaceRuntimeIdentity(params: NibiAgentWorkspaceTarget) {
      // 查询 runtime identity 只能观察现有进程，不能把 dormant workspace 变成活动进程。
      await deps.clientPool.getReadOnlyClient(params, "existing-only");
      return await state.processManager.getRuntimeIdentity(params);
    },

    async supportsConversationQuoteComment(target: NibiAgentWorkspaceTarget) {
      // 旧 CLI 会静默剥掉引用上的 comment/agent，入口必须在发送前确认执行端真的支持。
      // 与 identity 探测不同，这里允许启动只读 runtime：会话打开后本就会为其建立连接。
      const client = await deps.clientPool.getReadOnlyClient(target);
      const existing = state.conversationQuoteCommentChecks.get(client);
      if (existing) return existing;
      const check = client
        .request(nibiProtocolMethods.runtimeCapabilities, {}, nibiRuntimeCapabilitiesSchema)
        .then((result) => result.conversationQuoteComment === true)
        .catch(() => false);
      state.conversationQuoteCommentChecks.set(client, check);
      return check;
    },

    async supportsWorktreeCwd(target: NibiAgentWorkspaceTarget) {
      // 旧 CLI 会静默丢弃 cwd / targetCwd，把会话建在 workspace 目录；Host 必须在发送前确认。
      const client = await deps.clientPool.getReadOnlyClient(target);
      const existing = state.worktreeCwdChecks.get(client);
      if (existing) return existing;
      const check = client
        .request(nibiProtocolMethods.runtimeCapabilities, {}, nibiRuntimeCapabilitiesSchema)
        .then((result) => result.worktreeCwd === true)
        .catch(() => false);
      state.worktreeCwdChecks.set(client, check);
      return check;
    },

    async restartSessionRuntime(params: NibiAgentSessionTarget) {
      // 与 workspace reload 不同：只重启目标会话的运行实例，不重建整个 workspace 进程。
      // 内核按会话持久记录定位 workspace（sessionLifecycleWorkspace=false），故不随请求带 workspace。
      const client = await deps.clientPool.getClient(params);
      await client.sessionLifecycle.restart(params.sessionId);
    },

    async createSession(params: NibiAgentCreateSessionParams) {
      if (state.options?.prepareSessionCreation) {
        const sessionId = params.sessionId ?? `session_${randomUUID()}`;
        const directories = await state.options.prepareSessionCreation({
          ...params,
          sessionId,
          projectId: params.projectId ?? null,
        });
        params = {
          ...params,
          sessionId,
          additionalDirectories: params.additionalDirectories ?? directories,
        };
      } else if (params.projectId !== undefined) {
        throw new Error("project.creation-unavailable");
      }
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      await deps.authOps.ensureAccountProviderConfigSynced({
        client,
        reason: "session_create",
        workspace: params,
        refreshRegistry: true,
      });
      const sessionTraceId = params.sessionTraceId;
      logger.info(sessionTraceId, "开始请求 NIBI Protocol session/create", {
        hasInitialModel: params.model !== undefined,
        hasInitialThoughtLevel: params.thoughtLevel !== undefined,
        initialModel: formatModelSelectionForLog(params.model),
        mcpServerCount: getMcpServerCount(params),
        mcpServerNames: getMcpServerNames(params),
        persistence: params.persistence,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      // 灰度在 client 就绪时已判定，这里是进程内已解析 promise 的再次 await（不打远端）。
      const dynamicWorkflowFlags = await deps.v4Routing.resolveDynamicWorkflowSessionFlags();
      try {
        const snapshot = await client.request(
          nibiProtocolMethods.sessionCreate,
          buildSessionCreateParams({ ...params, ...dynamicWorkflowFlags }),
          nibiSessionStateSnapshotSchema,
          sessionTraceId ? { trace: { traceId: sessionTraceId } } : undefined,
        );
        deps.rememberSessionTrace({ ...params, sessionId: snapshot.session.sessionId }, snapshot);
        logger.info(sessionTraceId, "NIBI Protocol session/create 完成", {
          durationMs: Date.now() - startedAt,
          messageCount: snapshot.messages.length,
          modelCurrent: formatModelSelectionForLog(snapshot.settings.model.current),
          mcpServerCount: getMcpServerCount(params),
          persistence: params.persistence,
          sessionId: snapshot.session.sessionId,
          snapshotTraceId: snapshot.session.traceId ?? null,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return snapshot;
      } catch (error) {
        const compatFields = getSessionCreateCompatFields(error);
        if (compatFields.length === 0) {
          logger.warn(sessionTraceId, "NIBI Protocol session/create 失败", {
            durationMs: Date.now() - startedAt,
            message: error instanceof Error ? error.message : String(error),
            persistence: params.persistence,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          throw error;
        }
        logger.warn(sessionTraceId, "NIBI Protocol session/create 命中新旧协议兼容重试", {
          compatFields,
          durationMs: Date.now() - startedAt,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        // host/UI 可能已经发送新版 session/create 可选字段，但本地打包、
        // 远端部署或仍存活的旧 app-server 还在使用旧 strict schema。只对已知
        // 可选字段降级重试，避免 thoughtLevel/persistence 版本差阻塞首发创建。
        const snapshot = await client.request(
          nibiProtocolMethods.sessionCreate,
          buildSessionCreateParams({ ...params, ...dynamicWorkflowFlags }, new Set(compatFields)),
          nibiSessionStateSnapshotSchema,
          sessionTraceId ? { trace: { traceId: sessionTraceId } } : undefined,
        );
        deps.rememberSessionTrace({ ...params, sessionId: snapshot.session.sessionId }, snapshot);
        if (!compatFields.includes("thoughtLevel") || !params.thoughtLevel) {
          logger.info(sessionTraceId, "NIBI Protocol session/create 兼容重试完成", {
            durationMs: Date.now() - startedAt,
            sessionId: snapshot.session.sessionId,
            snapshotTraceId: snapshot.session.traceId ?? null,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          return snapshot;
        }
        // 旧 create schema 不认识 thoughtLevel 时，创建后再走旧协议已有的
        // session/setThoughtLevel，保证首轮 prompt 仍使用用户在工具栏选择的推理强度。
        const snapshotWithThoughtLevel = await client.request(
          nibiProtocolMethods.sessionSetThoughtLevel,
          {
            sessionId: snapshot.session.sessionId,
            thoughtLevel: params.thoughtLevel,
            persistAsWorkspaceLastUsed: true,
          },
          nibiSessionStateSnapshotSchema,
          sessionTraceId ? { trace: { traceId: sessionTraceId } } : undefined,
        );
        deps.rememberSessionTrace(
          { ...params, sessionId: snapshotWithThoughtLevel.session.sessionId },
          snapshotWithThoughtLevel,
        );
        logger.info(
          sessionTraceId,
          "NIBI Protocol session/create 兼容重试后设置 thoughtLevel 完成",
          {
            durationMs: Date.now() - startedAt,
            sessionId: snapshot.session.sessionId,
            snapshotTraceId: snapshotWithThoughtLevel.session.traceId ?? null,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          },
        );
        return snapshotWithThoughtLevel;
      }
    },

    async resumeSession(params: NibiAgentResumeSessionParams) {
      params = {
        ...params,
        additionalDirectories:
          params.additionalDirectories ??
          (await state.options?.resolveSessionDirectories?.(params)),
      };
      const startedAt = Date.now();
      const client = await deps.clientPool.getClient(params);
      await deps.authOps.ensureAccountProviderConfigSynced({
        client,
        reason: "session_resume",
        workspace: params,
        refreshRegistry: true,
      });
      const cachedTraceId = deps.getSessionTraceId(params);
      // 冷恢复同样按 Host 的灰度判定下发，否则恢复出来的会话会丢掉工作流工具簇。
      const dynamicWorkflowFlags = await deps.v4Routing.resolveDynamicWorkflowSessionFlags();
      logger.info(cachedTraceId, "开始请求 NIBI Protocol session/resume", {
        mcpServerCount: getMcpServerCount(params),
        mcpServerNames: getMcpServerNames(params),
        modelHint: params.model ?? null,
        sessionId: params.sessionId,
        workspaceKey: resolveWorkspaceKey(params),
        workspacePath: params.workspacePath,
      });
      try {
        const snapshot = await client.request(
          nibiProtocolMethods.sessionResume,
          buildSessionResumeParams({ ...params, ...dynamicWorkflowFlags }),
          nibiSessionStateSnapshotSchema,
        );
        const sessionTraceId = deps.rememberSessionTrace(params, snapshot) ?? cachedTraceId;
        logger.info(sessionTraceId, "NIBI Protocol session/resume 完成", {
          durationMs: Date.now() - startedAt,
          messageCount: snapshot.messages.length,
          modelCurrent: formatModelSelectionForLog(snapshot.settings.model.current),
          mcpServerCount: getMcpServerCount(params),
          sessionId: params.sessionId,
          snapshotTraceId: snapshot.session.traceId ?? null,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return snapshot;
      } catch (error) {
        const compatFields = getSessionResumeCompatFields(error);
        if (compatFields.length === 0) {
          logger.warn(cachedTraceId, "NIBI Protocol session/resume 失败", {
            durationMs: Date.now() - startedAt,
            message: error instanceof Error ? error.message : String(error),
            sessionId: params.sessionId,
            workspaceKey: resolveWorkspaceKey(params),
            workspacePath: params.workspacePath,
          });
          throw error;
        }
        logger.warn(cachedTraceId, "NIBI Protocol session/resume 命中新旧协议兼容重试", {
          compatFields,
          durationMs: Date.now() - startedAt,
          sessionId: params.sessionId,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        const snapshot = await client.request(
          nibiProtocolMethods.sessionResume,
          buildSessionResumeParams({ ...params, ...dynamicWorkflowFlags }, new Set(compatFields)),
          nibiSessionStateSnapshotSchema,
        );
        const sessionTraceId = deps.rememberSessionTrace(params, snapshot) ?? cachedTraceId;
        logger.info(sessionTraceId, "NIBI Protocol session/resume 兼容重试完成", {
          durationMs: Date.now() - startedAt,
          sessionId: params.sessionId,
          snapshotTraceId: snapshot.session.traceId ?? null,
          workspaceKey: resolveWorkspaceKey(params),
          workspacePath: params.workspacePath,
        });
        return snapshot;
      }
    },

    async listSessions(params: NibiAgentListSessionsParams) {
      const client = await deps.clientPool.getReadOnlyClient(params, params.runtimePolicy);
      const result = await client.request(
        nibiProtocolMethods.sessionList,
        {
          workspace: buildWorkspaceRef(params),
          limit: params.limit,
          ...(params.sessionIds ? { sessionIds: params.sessionIds } : {}),
        },
        nibiSessionListResultSchema,
      );
      for (const session of result.sessions) {
        if (session.traceId) {
          state.sessionTraceIdBySessionKey.set(
            sessionEventKey({ ...params, sessionId: session.sessionId }),
            session.traceId as TraceId,
          );
        }
      }
      return result.sessions;
    },

    async listSessionSubagents(params: NibiAgentListSessionSubagentsParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      return client.request(
        nibiProtocolMethods.sessionSubagents,
        {
          sessionId: params.sessionId,
          endedCursor: params.endedCursor,
          endedLimit: params.endedLimit ?? 20,
        },
        nibiSessionSubagentsResultSchema,
      );
    },

    async getAppUsageStats(params: NibiAgentAppUsageParams) {
      // usage 表位于全局 session 库；复用任意已连接的 workspace client 即可拿到全应用范围数据。
      const active = state.activeClientsByWorkspaceKey.values().next().value;
      if (!active) {
        throw new Error("no_active_workspace");
      }
      // usage/stats → v4/usage/stats（additive query，事实源在 CLI usage store，
      // 载荷同形；旧词消费清零，CLI 旧 case 留到旧词删除之时）。
      return active.client.request(
        V4_METHODS.usageStats,
        { range: params.range, timeZone: params.timeZone },
        v4UsageStatsResultSchema,
      );
    },

    async getTaskTokenUsage(params: NibiAgentTaskTokenUsageParams) {
      const client = await deps.clientPool.getReadOnlyClient(params);
      // session/usage → v4/conversation/usage（同上；task 是 UI 投影概念，
      // v4 名字空间落位 conversation）。
      return client.request(
        V4_METHODS.conversationUsage,
        { sessionId: params.sessionId },
        v4ConversationUsageResultSchema,
      );
    },

    async measureSessionData(params: NibiAgentSessionDataParams) {
      // 只读测量：和全局工作流同一载体选择（本机已活跃 runtime，否则管理面进程）。
      // 会话库是全局的，不需要逐个项目拉起 Agent。
      const { client } = await deps.clientPool.resolveGlobalSavedWorkflowCarrier();
      return requestSessionDataMeasure(client, {
        sessionIds: params.sessionIds,
        directories: params.directories,
      });
    },

    async purgeSessionData({ workspace, ...params }: NibiAgentSessionDataPurgeParams) {
      if (!deps.clientPool.isLocalActiveWorkspaceClient(workspace))
        throw new Error("project.data-local-only");
      // 会话可能已加载在该 cwd 的 Agent 进程里：必须由那个进程删除，它才能判断运行中并释放会话；
      // 绝不为删除拉起该项目的 Agent（文件夹可能已不存在），没有进程时交给管理面进程。
      const client = await deps.clientPool
        .getReadOnlyClient(workspace, "existing-only")
        .catch(() => deps.clientPool.getPluginManagementClient());
      return requestSessionDataPurge(client, params);
    },

    async supportsSessionData() {
      // 不启动空闲 Agent：只在已有本机 runtime 上发一次空的只读测量。
      // 旧内核返回 -32601，映射成确定的不支持；没有可用运行时则维持未知，由首次打开清理入口时判定。
      for (const active of state.activeClientsByWorkspaceKey.values()) {
        if (!deps.clientPool.isLocalActiveWorkspaceClient(active.workspace)) continue;
        if (!deps.clientPool.isReusableActiveClientEntry(active.workspace, active)) continue;
        try {
          await requestSessionDataMeasure(active.client, { sessionIds: [], directories: [] });
          return true;
        } catch (error) {
          if (isNibiAgentSessionDataUnsupportedError(error)) return false;
          throw error;
        }
      }
      return undefined;
    },

    async previewSessionDeletion({ sessionId, workspace }: NibiAgentSessionDeletionParams) {
      // 预检只读：已加载该 cwd 的进程能报告运行时占用；没有进程时交给管理面进程读库。
      // 绝不为了预检拉起项目 Agent（文件夹可能已经不存在）。
      // 远程 workspace 由 Controller 路由到拥有它的 Host；在拥有者上 identity 可能就是远程
      // 形态，所以这里不能按 identity 形态拒绝。
      const client = await deps.clientPool
        .getReadOnlyClient(workspace, "existing-only")
        .catch(() => deps.clientPool.getPluginManagementClient());
      return requestSessionDeletionPreview(client, {
        sessionId,
        workspace: {
          workspacePath: workspace.workspacePath,
          ...(workspace.workspaceIdentity
            ? { workspaceIdentity: workspace.workspaceIdentity }
            : {}),
        },
      });
    },

    async executeSessionDeletion({
      sessionId,
      workspace,
      revision,
      operationId,
    }: NibiAgentSessionDeletionExecuteParams) {
      // 与 purge 同一载体选择：会话可能已加载在该 cwd 的 Agent 进程里，必须由那个进程
      // 删除才能判断运行中并释放会话；没有进程时交给管理面进程完成文件与行删除。
      const client = await deps.clientPool
        .getReadOnlyClient(workspace, "existing-only")
        .catch(() => deps.clientPool.getPluginManagementClient());
      const outcome = await requestSessionDeletionExecute(client, {
        sessionId,
        workspace: {
          workspacePath: workspace.workspacePath,
          ...(workspace.workspaceIdentity
            ? { workspaceIdentity: workspace.workspaceIdentity }
            : {}),
        },
        revision,
        operationId,
      });
      if (outcome.status === "deleted") {
        for (const deletedId of new Set([sessionId, ...outcome.sessionIds])) {
          const deletedKey = sessionEventKey({ ...workspace, sessionId: deletedId });
          state.sessionEventSequenceStates.delete(deletedKey);
          state.sessionTraceIdBySessionKey.delete(deletedKey);
        }
      }
      return outcome;
    },

    async disposeWorkspace(params): Promise<void> {
      const workspaceKey = resolveWorkspaceKey(params);
      // 释放不仅要终止当前进程，还要让已排队的 provider-ready continuation 失效；
      // 否则它会在 dispose 完成后把同一个 workspace 的 Agent 再次启动。
      deps.clientPool.cancelWaitingWorkspaceStartup(workspaceKey);
      deps.v4Routing.clearV4SubscriptionRoutes(workspaceKey);
      state.cuaOperationTurnTracker?.clearWorkspaceKey(workspaceKey);
      const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
      if (active) {
        deps.clientPool.invalidateWorkspaceClient(workspaceKey, active.client);
      } else {
        state.interactionPreferenceSyncByWorkspaceKey.delete(workspaceKey);
      }
      // 该入口被 restartWorkspaceProcess 用作 runtime invalidation，并非
      // workspace/service 真 teardown。销毁 workspace emitter 会让既有 UI/task-index
      // listener 永久绑在死对象上；emitters 只由 disposeLocalState/disposeAll 释放。
      await state.processManager.disposeWorkspace(params);
    },

    disposeAll(): void {
      state.processManager.disposeAll();
      state.pluginProcessManager.disposeAll();
      state.mcpStatusProcessManager.disposeAll();
      // automation 专用的 AutomationRepo / TaskIndexRepo 各持 tasks-index.sqlite
      // 连接句柄，dispose 后必须收口，否则 Windows 上句柄悬着（临时目录清理撞 EBUSY）
      state.automationRepo.close();
      state.automationTaskIndexRepo.close();
      deps.disposeLocalState();
    },

    async disposeAllAndWait(): Promise<void> {
      await Promise.all([
        state.processManager.disposeAllAndWait(),
        state.pluginProcessManager.disposeAllAndWait(),
        state.mcpStatusProcessManager.disposeAllAndWait(),
      ]);
      state.automationRepo.close();
      state.automationTaskIndexRepo.close();
      deps.disposeLocalState();
    },
  };
}
