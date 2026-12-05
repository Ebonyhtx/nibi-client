import { createClientPoolOps, type ClientPoolOps } from "./clientPool.js";
import { supportsLegacyRemoteTaskAllowlist } from "./helpers.js";
import { createMcpUiAndResourceOps } from "./mcpUiAndResourceOps.js";
import { createPluginAdminAndWorkflowOps } from "./pluginAdminAndWorkflowOps.js";
import { createProviderAuthAndPreferencesOps } from "./providerAuthAndPreferences.js";
import { createNibiAgentRuntimeState, disposeNibiAgentLocalState } from "./runtimeBootstrap.js";
import { createSessionEventRouterOps } from "./sessionEventRouter.js";
import { createSessionLifecycleOps } from "./sessionLifecycleOps.js";
import { createSessionReadAndTurnOps } from "./sessionReadAndTurnOps.js";
import { createSessionSubscriptionsAndPrefOps } from "./sessionSubscriptionsAndPrefOps.js";
import type {
  CreateNibiAgentServiceOptions,
  NibiAgentRuntimeDeps,
  NibiAgentRuntimeState,
  NibiAgentServiceInstance,
} from "./types.js";
import { createV4AttachmentAndQueryOps } from "./v4AttachmentAndQueryOps.js";
import { createV4ConversationSessionOps } from "./v4ConversationSessionOps.js";
import {
  createV4RoutingAndWorkflowOps,
  type V4RoutingAndWorkflowOps,
} from "./v4RoutingAndWorkflow.js";

export { supportsLegacyRemoteTaskAllowlist };
export type { CreateNibiAgentServiceOptions, NibiAgentRuntimeDeps, NibiAgentServiceInstance };

export function createNibiAgentServiceInstance(
  options: CreateNibiAgentServiceOptions | undefined,
  runtimeDeps: NibiAgentRuntimeDeps,
): NibiAgentServiceInstance {
  let state!: NibiAgentRuntimeState;
  let clientPool!: ClientPoolOps;
  let v4Routing!: V4RoutingAndWorkflowOps;

  state = createNibiAgentRuntimeState(options, runtimeDeps, {
    onRuntimeRestarted(workspaceKey) {
      v4Routing.clearV4SubscriptionRoutes(workspaceKey);
      state.cuaOperationTurnTracker?.clearWorkspaceKey(workspaceKey);
    },
    onRuntimeUnavailable(workspaceKey) {
      // 协议关闭、进程崩溃或请求超时时，runtime 可能不会再发送 turn-failed/
      // session-closed，也不一定能成功启动下一代 runtime。必须在 unavailable 这个权威
      // 生命周期边界清掉 CUA tracker，否则 Windows 顶部提示和 Helper 恢复门控会永久残留。
      state.cuaOperationTurnTracker?.clearWorkspaceKey(workspaceKey);
      const active = state.activeClientsByWorkspaceKey.get(workspaceKey);
      if (!active) return;
      // Process manager 只会为当前 available runtime 发布 unavailable；这里再绑定当前
      // active client 做第二层 identity guard，避免旧 runtime 的迟到回收误伤换代结果。
      clientPool.invalidateWorkspaceClient(workspaceKey, active.client);
    },
  });

  const eventRouter = createSessionEventRouterOps(state);
  const authOps = createProviderAuthAndPreferencesOps(state, {
    getClient: (params) => clientPool.getClient(params),
  });
  authOps.attachAccountSyncListeners();

  v4Routing = createV4RoutingAndWorkflowOps(state, {
    getReadOnlyClient: (params, runtimePolicy) =>
      clientPool.getReadOnlyClient(params, runtimePolicy),
  });

  clientPool = createClientPoolOps(state, {
    authOps,
    enqueueDynamicWorkflowPolicySync: (entry) => v4Routing.enqueueDynamicWorkflowPolicySync(entry),
    handleSessionEvent: (workspace, event) => eventRouter.handleSessionEvent(workspace, event),
    handleStateUpdated: (workspace, notification) =>
      eventRouter.handleStateUpdated(workspace, notification),
    emitSessionEvent: (workspace, sessionId, event) =>
      eventRouter.emitSessionEvent(workspace, sessionId, event),
  });

  const lifecycleOps = createSessionLifecycleOps(state, {
    clientPool,
    authOps,
    v4Routing,
    rememberSessionTrace: (target, snapshot) => eventRouter.rememberSessionTrace(target, snapshot),
    getSessionTraceId: (target) => eventRouter.getSessionTraceId(target),
    disposeLocalState: () =>
      disposeNibiAgentLocalState(state, {
        cancelAllWaitingWorkspaceStartups: () => clientPool.cancelAllWaitingWorkspaceStartups(),
        clearV4SubscriptionRoutes: () => v4Routing.clearV4SubscriptionRoutes(),
      }),
  });

  const readAndTurnOps = createSessionReadAndTurnOps(state, {
    clientPool,
    authOps,
    rememberSessionTrace: (target, snapshot) => eventRouter.rememberSessionTrace(target, snapshot),
    getSessionTraceId: (target) => eventRouter.getSessionTraceId(target),
  });

  const subscriptionsAndPrefOps = createSessionSubscriptionsAndPrefOps(state, {
    clientPool,
    authOps,
    eventRouter,
  });

  const mcpUiOps = createMcpUiAndResourceOps(state, { clientPool });
  const pluginAndAutomationOps = createPluginAdminAndWorkflowOps(state, {
    clientPool,
    eventRouter,
  });
  const v4ConversationOps = createV4ConversationSessionOps(state, {
    clientPool,
    authOps,
    v4Routing,
  });
  const v4AttachmentAndQueryOps = createV4AttachmentAndQueryOps(state, { clientPool });

  const service: NibiAgentServiceInstance = {
    ...lifecycleOps,
    ...readAndTurnOps,
    ...subscriptionsAndPrefOps,
    ...mcpUiOps,
    ...pluginAndAutomationOps,
    ...v4ConversationOps,
    ...v4AttachmentAndQueryOps,
  };

  // 删除 worktree 期间拒绝其中会话的新命令与冷订阅，避免在正被删除的目录里启动 turn 或恢复会话。
  const runSessionOperation = options?.runSessionOperation;
  if (runSessionOperation) {
    const send = service.sendConversationCommandV4.bind(service);
    service.sendConversationCommandV4 = (params) => {
      const sessionId = params.envelope.sessionId;
      return sessionId
        ? runSessionOperation({ ...params, sessionId }, () => send(params))
        : send(params);
    };
    const subscribe = service.subscribeConversationV4.bind(service);
    service.subscribeConversationV4 = (params) =>
      runSessionOperation({ ...params, sessionId: params.sessionId }, () => subscribe(params));
  }

  return service;
}
