import {
  isRemoteWorkspaceIdentity,
  resolveWorkspaceKey,
  type NibiSessionEvent,
  type NibiStateUpdatedNotification,
  type NibiWorkspaceRef,
  type ProcessResourceCliLane,
} from "@nibi/shared";
import type {
  NibiAgentAppRuntimePreferences,
  NibiAgentSavedWorkflowTarget,
  NibiAgentServiceEvent,
  NibiAgentWorkspaceTarget,
} from "../nibiAgent.js";
import type { NibiProtocolClient } from "../nibiProtocolClient.js";
import { createTopicResourceBridge } from "../topicResourceBridge.js";
import { uploadTopicResourceToClient } from "../topicResourceUpload.js";
import {
  buildWorkspaceRef,
  createProviderNotReadyError,
  createProviderReadinessSnapshotFromSelectionView,
  createRuntimeUnavailableError,
  ensurePluginManagementWorkspacePath,
  savedWorkflowTargetHasWorkspace,
} from "./helpers.js";
import type { ProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import {
  logger,
  type ActiveWorkspaceClient,
  type NibiAgentProviderReadinessSnapshot,
  type NibiAgentRuntimeState,
  type WaitingWorkspaceStartup,
} from "./types.js";
import { attachClientNotificationRouter } from "./wireNotifications.js";
import { attachClientRequestRouter } from "./wireRequests.js";

export interface ClientPoolOps {
  cancelWaitingWorkspaceStartup(workspaceKey: string): void;
  cancelAllWaitingWorkspaceStartups(): void;
  invalidateWorkspaceClient(workspaceKey: string, client: NibiProtocolClient): void;
  isReusableActiveClientEntry(
    params: NibiAgentWorkspaceTarget,
    active: ActiveWorkspaceClient | undefined,
  ): boolean;
  wireClient(
    client: NibiProtocolClient,
    workspace: NibiAgentWorkspaceTarget,
    lane: ProcessResourceCliLane,
  ): void;
  getClient(params: NibiAgentWorkspaceTarget): Promise<NibiProtocolClient>;
  getReadOnlyClient(
    params: NibiAgentWorkspaceTarget,
    runtimePolicy?: "start-if-needed" | "existing-only",
  ): Promise<NibiProtocolClient>;
  getPluginManagementClient(): Promise<NibiProtocolClient>;
  isLocalActiveWorkspaceClient(workspace: NibiAgentWorkspaceTarget): boolean;
  resolveGlobalSavedWorkflowCarrier(): Promise<{
    client: NibiProtocolClient;
    workspace: NibiWorkspaceRef;
  }>;
  resolveSavedWorkflowCarrier(
    params: NibiAgentSavedWorkflowTarget,
  ): Promise<{ client: NibiProtocolClient; workspace: NibiWorkspaceRef }>;
  getMcpStatusClient(): Promise<NibiProtocolClient>;
}

export function createClientPoolOps(
  state: NibiAgentRuntimeState,
  deps: {
    authOps: ProviderAuthAndPreferencesOps;
    enqueueDynamicWorkflowPolicySync: (entry: ActiveWorkspaceClient) => Promise<void>;
    handleSessionEvent: (workspace: NibiAgentWorkspaceTarget, event: NibiSessionEvent) => void;
    handleStateUpdated: (
      workspace: NibiAgentWorkspaceTarget,
      notification: NibiStateUpdatedNotification,
    ) => void;
    emitSessionEvent: (
      workspace: NibiAgentWorkspaceTarget,
      sessionId: string,
      event: NibiAgentServiceEvent,
    ) => void;
  },
): ClientPoolOps {
  function cancelWaitingWorkspaceStartup(workspaceKey: string): void {
    const waiting = state.waitingWorkspaceStartups.get(workspaceKey);
    if (waiting) {
      waiting.cancelled = true;
      state.waitingWorkspaceStartups.delete(workspaceKey);
    }
  }

  function cancelAllWaitingWorkspaceStartups(): void {
    for (const waiting of state.waitingWorkspaceStartups.values()) {
      waiting.cancelled = true;
    }
    state.waitingWorkspaceStartups.clear();
  }

  function invalidateWorkspaceClient(workspaceKey: string, client: NibiProtocolClient): void {
    for (const [key, pending] of state.pendingPermissions) {
      if (pending.client === client) {
        state.pendingPermissions.delete(key);
      }
    }
    for (const [key, pending] of state.pendingUserInputs) {
      if (pending.client === client) {
        state.pendingUserInputs.delete(key);
      }
    }
    for (const [key, pending] of state.pendingProviderRuntimeHeaders) {
      if (pending.client === client) {
        deps.authOps.cancelProviderRuntimeHeaders(key, pending);
      }
    }
    for (const [key, pending] of state.pendingSessionRuntimePreferences) {
      if (pending.client === client) {
        clearTimeout(pending.timeout);
        state.pendingSessionRuntimePreferences.delete(key);
      }
    }
    for (const disposable of state.clientDisposables.get(client) ?? []) {
      disposable.dispose();
    }
    state.clientDisposables.delete(client);
    const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
    if (active?.client !== client) {
      // Runtime lifecycle 事件可能与下一代启动交错；旧 client 的迟到清理只能释放
      // 自身绑定，绝不能删除同 workspace 已登记的新 client 与新 runtime 状态。
      return;
    }
    state.activeClientsByWorkspaceKey.delete(workspaceKey);
    // Interaction preference 是 CLI 进程内存态；runtime 换代后即使 app revision
    // 未变化也必须重新同步，不能沿用旧 client 的完成 Promise。
    state.interactionPreferenceSyncByWorkspaceKey.delete(workspaceKey);
  }

  function wireClient(
    client: NibiProtocolClient,
    workspace: NibiAgentWorkspaceTarget,
    /**
     * 该 client 所属的进程泳道。CLI 进程不知道自己被哪个进程管理器拉起，
     * 因此资源样本的 lane 只能在这里按调用方补齐。
     */
    lane: ProcessResourceCliLane,
  ): void {
    if (state.wiredClients.has(client)) {
      return;
    }
    state.wiredClients.add(client);
    const topicResources = createTopicResourceBridge(() => {
      // 预热可能没有 remoteSessionId；不能永久捕获 wireClient 首次参数。
      // 从同一个实际 CLI 的当前可信入口取路由，并在一次资源操作内保持不变。
      const active = state.activeClientsByWorkspaceKey.get(resolveWorkspaceKey(workspace));
      const resourceWorkspace =
        active?.client === client ? { ...active.workspace } : { ...workspace };
      return {
        validate: (request, signal, trace) => {
          if (!state.options?.topicResourceValidator)
            throw new Error("Topic resource authorization is unavailable");
          return state.options.topicResourceValidator(
            { ...request, ...resourceWorkspace, trace },
            signal,
          );
        },
        read: (request, signal, trace) => {
          if (!state.options?.topicResourceExecutor)
            throw new Error("Topic attachment retrieval is unavailable on this host");
          return state.options.topicResourceExecutor(
            { ...request, ...resourceWorkspace, trace },
            signal,
          );
        },
        upload: (request, attachment, signal, trace) =>
          uploadTopicResourceToClient(
            client,
            state.v4ConnectionId,
            { ...resourceWorkspace, sessionId: request.taskId },
            attachment,
            signal,
            trace,
          ),
      };
    });
    const disposables = [
      topicResources,
      attachClientNotificationRouter(
        state,
        {
          authOps: deps.authOps,
          handleSessionEvent: deps.handleSessionEvent,
          handleStateUpdated: deps.handleStateUpdated,
        },
        client,
        workspace,
        lane,
      ),
      attachClientRequestRouter(
        state,
        {
          authOps: deps.authOps,
          emitSessionEvent: deps.emitSessionEvent,
          topicResources,
        },
        client,
        workspace,
      ),
      client.onClose(() => {
        invalidateWorkspaceClient(resolveWorkspaceKey(workspace), client);
      }),
    ];
    state.clientDisposables.set(client, disposables);
  }

  async function resolveStartupReadiness(): Promise<
    NibiAgentProviderReadinessSnapshot | undefined
  > {
    if (state.modelSelectionReadinessSource) {
      return createProviderReadinessSnapshotFromSelectionView(
        await state.modelSelectionReadinessSource.getView(),
      );
    }
    return undefined;
  }

  /**
   * stop/取消 RPC 超时或 watchdog 会回收 client/进程，但进程异步退出，
   * client.onClose 尚未触发时 activeClientsByWorkspaceKey 仍指向已 disposed 的 client。
   * 所有复用 active entry 的路径必须先经过本检查；disposed 时清理 stale entry 并返回 false，
   * 让调用方重新拉起进程（start-if-needed）或按“无运行时”处理（existing-only）。
   */
  function isReusableActiveClientEntry(
    params: NibiAgentWorkspaceTarget,
    active: ActiveWorkspaceClient | undefined,
  ): boolean {
    if (!active) {
      return false;
    }
    if (!active.client.isDisposed) {
      return true;
    }
    const workspaceKey = resolveWorkspaceKey(params);
    state.activeClientsByWorkspaceKey.delete(workspaceKey);
    state.interactionPreferenceSyncByWorkspaceKey.delete(workspaceKey);
    logger.warn(undefined, "复用的 NIBI Protocol client 已 disposed，清理 stale entry", {
      workspaceKey,
      workspacePath: params.workspacePath,
    });
    return false;
  }

  async function getOrStartReadOnlyClient(
    params: NibiAgentWorkspaceTarget,
  ): Promise<ActiveWorkspaceClient> {
    const workspaceKey = resolveWorkspaceKey(params);
    const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
    if (active && isReusableActiveClientEntry(params, active)) {
      active.workspace = params;
      await active.interactionPreferencesReady;
      return active;
    }

    const client = await state.processManager.getClient(params);
    wireClient(client, params, "chat");

    // processManager 会按 workspaceKey 对并发启动 single-flight。await 期间若另一条
    // read/write 路径已登记同一 client，必须复用现有 entry，不能把已提升的写能力降回 false。
    const concurrent = state.activeClientsByWorkspaceKey.get(workspaceKey);
    if (concurrent && isReusableActiveClientEntry(params, concurrent)) {
      concurrent.workspace = params;
      await concurrent.interactionPreferencesReady;
      return concurrent;
    }

    const entry: ActiveWorkspaceClient = {
      client,
      modelExecutionEnabled: false,
      workspace: params,
      dynamicWorkflowPolicyMode: "disabled",
    };
    state.activeClientsByWorkspaceKey.set(workspaceKey, entry);
    const interactionPreferencesReady = (async () => {
      let appliedSnapshot: NibiAgentAppRuntimePreferences | undefined;
      while (
        state.latestAppRuntimePreferences &&
        state.latestAppRuntimePreferences !== appliedSnapshot
      ) {
        const snapshot = state.latestAppRuntimePreferences;
        await deps.authOps.enqueueInteractionPreferenceSync({
          client,
          preferences: { ...snapshot },
          workspace: params,
        });
        appliedSnapshot = snapshot;
      }
    })();
    // 动态工作流灰度门禁：workspace 级事实，在允许任何 session 工作前同步给 CLI，
    // v4 冷恢复也才拿得到工具面。
    // 生效模式为关闭时不发请求（CLI 缺省即关闭，对旧 CLI/测试假客户端零打扰）；之后用户改选择时
    // 经同一条 workspace 串行链重发（launch.md「The user's choice」）。
    const dynamicWorkflowPolicyReady = deps.enqueueDynamicWorkflowPolicySync(entry);
    entry.interactionPreferencesReady = Promise.all([
      interactionPreferencesReady,
      dynamicWorkflowPolicyReady,
    ]).then(() => undefined);
    try {
      // 新建或重启 runtime 在允许任何 session 工作前追平缓存；同步期间的新开关
      // 会因 entry 已登记而进入同一 workspace 串行队列，不会丢失提交顺序。
      await entry.interactionPreferencesReady;
    } catch (error) {
      if (state.activeClientsByWorkspaceKey.get(workspaceKey) === entry) {
        state.activeClientsByWorkspaceKey.delete(workspaceKey);
      }
      throw error;
    } finally {
      delete entry.interactionPreferencesReady;
    }
    logger.info(undefined, "为只读会话控制面启动 Nibi agent", {
      workspaceKey,
      workspacePath: params.workspacePath,
    });
    return entry;
  }

  async function startModelExecutionClient(
    params: NibiAgentWorkspaceTarget,
    waiting: WaitingWorkspaceStartup,
  ): Promise<NibiProtocolClient> {
    const workspaceKey = resolveWorkspaceKey(params);
    const active = state.activeClientsByWorkspaceKey.get(workspaceKey);

    const readinessSnapshot = await resolveStartupReadiness();
    // readiness 读取可能与 workspace release 交错；release 删除 waiting identity 后，
    // 旧 continuation 不能创建新进程。未来重新打开同一路径会获得新的 identity，互不误伤。
    if (waiting.cancelled || state.waitingWorkspaceStartups.get(workspaceKey) !== waiting) {
      throw createRuntimeUnavailableError(params);
    }
    const readiness = readinessSnapshot?.readiness;
    if (!readinessSnapshot || !readiness?.ready) {
      const revision = readinessSnapshot?.revision ?? "missing";
      if (waiting.lastLoggedRevision !== revision) {
        waiting.lastLoggedRevision = revision;
        logger.info(
          undefined,
          active
            ? "provider/model 尚未就绪，NIBI agent 保持只读"
            : "provider/model 尚未就绪，NIBI agent 保持未启动",
          {
            providerCount: readinessSnapshot?.providerCount ?? 0,
            revision: readinessSnapshot?.revision ?? null,
            workspaceKey,
            workspacePath: params.workspacePath,
          },
        );
      }
      throw createProviderNotReadyError({ snapshot: readinessSnapshot, workspace: params });
    }

    const entry = await getOrStartReadOnlyClient(params);
    if (waiting.cancelled) {
      throw createRuntimeUnavailableError(params);
    }
    entry.modelExecutionEnabled = true;
    state.processManager.markReady(params, entry.client);
    entry.workspace = params;
    state.waitingWorkspaceStartups.delete(workspaceKey);
    logger.info(undefined, "provider/model 就绪，允许 Nibi agent 模型执行", {
      modelId: readiness.modelId,
      providerId: readiness.providerId,
      revision: readinessSnapshot.revision,
      workspaceKey,
      workspacePath: params.workspacePath,
    });
    return entry.client;
  }

  async function getClient(params: NibiAgentWorkspaceTarget) {
    const workspaceKey = resolveWorkspaceKey(params);
    const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
    if (active?.modelExecutionEnabled && isReusableActiveClientEntry(params, active)) {
      active.workspace = params;
      return active.client;
    }

    const waiting: WaitingWorkspaceStartup = state.waitingWorkspaceStartups.get(workspaceKey) ?? {
      cancelled: false,
      workspace: params,
    };
    waiting.workspace = params;
    state.waitingWorkspaceStartups.set(workspaceKey, waiting);

    // Bug 根因：并发调用各自 await readiness，先成功的一条会删除等待记录，迟到调用
    // 因而把成功误判成 workspace 已释放。共享整个启动 Promise，取消仍由 waiting identity 控制。
    const starting = (waiting.starting ??= startModelExecutionClient(params, waiting));
    try {
      return await starting;
    } finally {
      if (waiting.starting === starting) delete waiting.starting;
    }
  }

  async function getReadOnlyClient(
    params: NibiAgentWorkspaceTarget,
    runtimePolicy: "start-if-needed" | "existing-only" = "start-if-needed",
  ) {
    if (runtimePolicy === "existing-only") {
      const workspaceKey = resolveWorkspaceKey(params);
      const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
      // 观察者路径同样要拒绝 disposed 的 stale entry；清理后按“无运行时”处理，
      // 绝不为观察者拉起新进程（保持 existing-only 语义）。
      if (active && isReusableActiveClientEntry(params, active)) {
        active.workspace = params;
        return active.client;
      }
      // runtime available 可能先于原启动调用的 await continuation 到达。这里允许把
      // process manager 已登记的 client 提升为 service active entry，但绝不创建新进程。
      const existingClient = state.processManager.getExistingClient(params);
      if (!existingClient) {
        throw createRuntimeUnavailableError(params);
      }
      wireClient(existingClient, params, "chat");
      state.activeClientsByWorkspaceKey.set(workspaceKey, {
        client: existingClient,
        modelExecutionEnabled: false,
        workspace: params,
        // 只提升已有 client，不重放就绪阶段的策略同步；按 CLI 缺省记为关闭，用户改选择时再补发。
        dynamicWorkflowPolicyMode: "disabled",
      });
      return existingClient;
    }
    return (await getOrStartReadOnlyClient(params)).client;
  }

  async function getPluginManagementClient(): Promise<NibiProtocolClient> {
    const workspace = { workspacePath: ensurePluginManagementWorkspacePath() };
    const client = await state.pluginProcessManager.getClient(workspace);
    wireClient(client, workspace, "plugin");
    return client;
  }

  // 全局工作流的载体运行时选择：
  // 调用方只给 `{ scope: "global" }` 不带 workspace 时，先复用任一已活跃的**本地** runtime
  // （existing-only 语义：只看 activeClientsByWorkspaceKey，绝不为此拉起新进程），否则回落到
  // 管理面 workspace——照 getPluginManagementClient 先例用专用 pluginProcessManager 拉一个控制面
  // runtime。选它而非 getOrStartReadOnlyClient 的理由：workflows/* 是无会话、不依赖 provider/model
  // 就绪的 workspace 级方法，管理面进程正是为这种「不寄居真实项目」的控制面能力准备的，且不会因
  // 真实 workspace 生命周期被 watchdog 回收；getOrStartReadOnlyClient 反而会把这个合成 workspace
  // 塞进 activeClientsByWorkspaceKey 并跑一遍交互偏好同步，污染会话 client map。两条路径都在本机，
  // homedir() 即用户家目录，全局根 `~/.nibi/workflows/` 因此解析到真实目录。
  // 远程 runtime（SSH/WSL identity 或带 remoteSessionId）的 home 不是本机，绝不选它当载体。
  function isLocalActiveWorkspaceClient(workspace: NibiAgentWorkspaceTarget): boolean {
    return (
      !workspace.remoteSessionId &&
      !(workspace.workspaceIdentity && isRemoteWorkspaceIdentity(workspace.workspaceIdentity))
    );
  }

  async function resolveGlobalSavedWorkflowCarrier(): Promise<{
    client: NibiProtocolClient;
    workspace: NibiWorkspaceRef;
  }> {
    for (const active of state.activeClientsByWorkspaceKey.values()) {
      if (!isLocalActiveWorkspaceClient(active.workspace)) {
        continue;
      }
      // disposed / stale entry 的清理语义与 getReadOnlyClient(existing-only) 一致：
      // isReusableActiveClientEntry 会顺手清掉已回收的 entry，然后我们跳过它继续找。
      if (!isReusableActiveClientEntry(active.workspace, active)) {
        continue;
      }
      return { client: active.client, workspace: buildWorkspaceRef(active.workspace) };
    }
    const managementWorkspace = { workspacePath: ensurePluginManagementWorkspacePath() };
    const client = await getPluginManagementClient();
    return { client, workspace: buildWorkspaceRef(managementWorkspace) };
  }

  // 五个 workflows/* 方法的载体：带 workspace 就直通（项目档，或 GUI 项目组里明说 scope 的动作），
  // 只给 `scope:"global"` 时交给 services 自选本机载体。
  async function resolveSavedWorkflowCarrier(
    params: NibiAgentSavedWorkflowTarget,
  ): Promise<{ client: NibiProtocolClient; workspace: NibiWorkspaceRef }> {
    if (savedWorkflowTargetHasWorkspace(params)) {
      return { client: await getReadOnlyClient(params), workspace: buildWorkspaceRef(params) };
    }
    return resolveGlobalSavedWorkflowCarrier();
  }

  // mcp/list 专用：与插件管理命令隔离进程，见 mcpStatusProcessManager 处的说明。
  async function getMcpStatusClient(): Promise<NibiProtocolClient> {
    const workspace = { workspacePath: ensurePluginManagementWorkspacePath() };
    const client = await state.mcpStatusProcessManager.getClient(workspace);
    wireClient(client, workspace, "mcp-status");
    return client;
  }

  return {
    cancelWaitingWorkspaceStartup,
    cancelAllWaitingWorkspaceStartups,
    invalidateWorkspaceClient,
    isReusableActiveClientEntry,
    wireClient,
    getClient,
    getReadOnlyClient,
    getPluginManagementClient,
    isLocalActiveWorkspaceClient,
    resolveGlobalSavedWorkflowCarrier,
    resolveSavedWorkflowCarrier,
    getMcpStatusClient,
  };
}
