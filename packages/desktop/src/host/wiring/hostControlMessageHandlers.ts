import {
  ICuaPipSessionService,
  INibiTaskService,
  IProjectService,
  IRemoteProjectService,
} from "@nibi/services";
import { createProjectWorkspaceNavigation } from "@nibi/services/node";
import {
  buildRemoteEnvironmentKey,
  buildRemoteHostWorkspaceIdentity,
  HostMessageTypes,
  HostResponseTypes,
  parseRemoteWorkspaceIdentity,
  type Locale,
  type NibiTaskMode,
} from "@nibi/shared";
import { getRemoteProviderProvisioningExecutor } from "../remoteProviderProvisioningService.js";
import type { HostShutdownResult } from "../hostShutdownPhases.js";
import type {
  CronRunDispatchRequest,
  HostIncomingMessage,
  HostLogger,
  HostMutableState,
  HostRemoteConnectionRegistry,
  ResolveBotProjectConnectionFn,
} from "./types.js";

export interface HostControlMessageHandlerDeps {
  parentPort: Electron.ParentPort;
  logger: HostLogger;
  state: HostMutableState;
  hostNetworkCapture: { setCaptureId(captureId: string | null): void };
  resolveBotProjectConnection: ResolveBotProjectConnectionFn;
  windowRemoteConnectionRegistry: HostRemoteConnectionRegistry;
  pluginSandboxRegistrationBridge: { accept(msg: unknown): void };
  browserControlMainBridge: { handleResult(input: { requestId: string; result: unknown }): void };
  hostResourceUsageResponder: {
    handleRequest(msg: unknown): Promise<void>;
    cancelRequest(requestId: string): void;
  };
  handleFeedbackLogArchiveResult: (msg: {
    requestId: string;
    ok: boolean;
    path?: string;
    size?: number;
    error?: string;
  }) => void;
  handleLocalMediaPreviewPathAuthorizeResult: (msg: {
    requestId: string;
    ok: boolean;
    path?: string;
    error?: string;
  }) => void;
  dispatchCronRun: (
    request: CronRunDispatchRequest,
  ) => Promise<{ taskId: string; sessionId: string }>;
  disposeHostResources: (reason: string) => Promise<HostShutdownResult>;
  onReplyLanguageChanged?: (value: string | null) => void;
  onApplicationLocaleChanged?: (value: Locale) => void;
}

export async function handleHostControlMessage(
  msg: HostIncomingMessage,
  deps: HostControlMessageHandlerDeps,
): Promise<boolean> {
  const { parentPort, logger, state } = deps;

  // 在任何 await 之前同步赋值：InitLocal 与变更消息同端口按序到达，初值不会覆盖较新的变更。
  if (msg.type === HostMessageTypes.ReplyLanguageChanged) {
    state.replyLanguage = msg.replyLanguage;
    deps.onReplyLanguageChanged?.(msg.replyLanguage);
    return true;
  }
  if (msg.type === HostMessageTypes.ApplicationLocaleChanged) {
    state.applicationLocale = msg.locale;
    deps.onApplicationLocaleChanged?.(msg.locale);
    return true;
  }
  if (msg.type === HostMessageTypes.NetworkCapture) {
    deps.hostNetworkCapture.setCaptureId(msg.control.captureId);
    return true;
  }
  if (msg.type === HostMessageTypes.DatabaseStartupControl) {
    if (msg.control.action === "snapshot") state.databaseStartup?.coordinator.publish();
    else if (msg.control.action === "retry")
      void state.databaseStartup?.coordinator.retry(msg.control.attemptId);
    return true;
  }

  if (msg.type === HostMessageTypes.PrepareProjectWorkspace) {
    const controller = new AbortController();
    if (state.projectNavigationAbortControllers.has(msg.requestId)) {
      parentPort.postMessage({
        type: HostResponseTypes.ProjectWorkspacePrepared,
        requestId: msg.requestId,
        result: { ok: false, error: "项目导航 requestId 重复" },
      });
      return true;
    }
    state.projectNavigationAbortControllers.set(msg.requestId, controller);
    try {
      const services = state.activeServices;
      if (!services || state.hasDisposedHostResources)
        throw new Error("Window Host is unavailable");
      const assertHost = () => {
        controller.signal.throwIfAborted();
        if (state.activeServices !== services || state.hasDisposedHostResources)
          throw new Error("Window Host changed during project navigation");
      };
      const navigation = createProjectWorkspaceNavigation({
        projectService: services.get(IProjectService),
        remoteProjectService: services.get(IRemoteProjectService),
        readConnectionOwner: (hostId) => deps.resolveBotProjectConnection(hostId)?.owner,
        openRemoteWorkspace: async ({ host, directories, owner, assertCurrent }) => {
          assertHost();
          const serverId = parseRemoteWorkspaceIdentity(
            buildRemoteHostWorkspaceIdentity(host.id, directories.workspacePath),
          )?.sourceServerId;
          if (!serverId || !host.target) throw new Error("project.host-offline");
          // 对 Manager-only Source 仅登记现有连接的 wrapper；URL Source 必须已经在 Registry 在线。
          const registered = await deps.windowRemoteConnectionRegistry.connectSource({
            target: host.target,
            remoteAssets: {},
            membershipIntent: "retain",
            existingSourceServerId: serverId,
          });
          assertHost();
          if (
            (registered.handle.capabilities?.physicalOwner?.() ?? registered.handle.services) !==
            owner
          )
            throw new Error("project.navigation-stale");
          return deps.windowRemoteConnectionRegistry.openWorkspaceOnSource({
            requestId: msg.requestId,
            sourceServerId: serverId,
            workspacePath: directories.workspacePath,
            workspaceIdentity: directories.workspaceIdentity,
            workspacePurpose: directories.projectId ? "project" : "conversation",
            assertCurrent: async () => {
              assertHost();
              await assertCurrent();
              assertHost();
            },
          });
        },
      });
      const value = await navigation.prepare({
        projectId: msg.projectId,
        hostId: msg.hostId,
        draftId: msg.draftId,
        reuseDraft: msg.reuseDraft,
        ...(msg.task ? { task: msg.task } : {}),
      });
      assertHost();
      parentPort.postMessage({
        type: HostResponseTypes.ProjectWorkspacePrepared,
        requestId: msg.requestId,
        result: { ok: true, value },
      });
    } catch (error) {
      parentPort.postMessage({
        type: HostResponseTypes.ProjectWorkspacePrepared,
        requestId: msg.requestId,
        result: { ok: false, error: error instanceof Error ? error.message : String(error) },
      });
    } finally {
      if (state.projectNavigationAbortControllers.get(msg.requestId) === controller)
        state.projectNavigationAbortControllers.delete(msg.requestId);
    }
    return true;
  }

  if (msg.type === HostMessageTypes.CuaPipFocusChanged) {
    const service = state.activeServices?.getOptional(ICuaPipSessionService);
    if (service) {
      void service.publishFocus(msg.event);
    } else {
      // 取不到服务时过去静默丢弃，focus-changed 于是从链路上凭空消失
      // （dev 实测 0 条，正式包同期 92 条）。补这条才能把「main 没发」与
      // 「host 收到了但服务没注册」分开。
      logger.warn("[cua-pip-session] focus event dropped: service unavailable");
    }
    return true;
  }

  if (msg.type === HostMessageTypes.ResourceUsageSnapshotRequest) {
    void deps.hostResourceUsageResponder.handleRequest(msg);
    return true;
  }
  if (msg.type === HostMessageTypes.ResourceUsageSnapshotCancel) {
    deps.hostResourceUsageResponder.cancelRequest(msg.requestId);
    return true;
  }

  if (msg.type === HostMessageTypes.FeedbackLogArchiveResult) {
    deps.handleFeedbackLogArchiveResult(msg);
    return true;
  }

  if (msg.type === HostMessageTypes.LocalMediaPreviewPathAuthorizeResult) {
    deps.handleLocalMediaPreviewPathAuthorizeResult(msg);
    return true;
  }

  if (msg.type === HostMessageTypes.PluginSandboxRegisterResult) {
    deps.pluginSandboxRegistrationBridge.accept(msg);
    return true;
  }

  if (msg.type === HostMessageTypes.CronRun) {
    if (state.databaseStartup?.coordinator.snapshot.phase !== "ready") {
      parentPort.postMessage({
        type: HostResponseTypes.CronRunResult,
        runId: msg.runId,
        ok: false,
        error: "Local database startup is not ready",
        failureKind: "transient",
      });
      return true;
    }
    void (async () => {
      try {
        const dispatchResult = await deps.dispatchCronRun({
          ...msg,
          mode: msg.mode as NibiTaskMode | undefined,
        });
        parentPort.postMessage({
          type: HostResponseTypes.CronRunResult,
          runId: msg.runId,
          ok: true,
          ...dispatchResult,
        });
      } catch (error) {
        parentPort.postMessage({
          type: HostResponseTypes.CronRunResult,
          runId: msg.runId,
          ok: false,
          error: error instanceof Error ? error.message : String(error),
          failureKind: "transient",
        });
      }
    })();
    return true;
  }

  if (msg.type === HostMessageTypes.BrowserExecuteResult) {
    // main 的 WebContentsView+CDP 执行完 browser 命令，按 requestId 关联回 bridge 的 pending。
    void deps.browserControlMainBridge.handleResult({
      requestId: msg.requestId,
      result: msg.result,
    });
    return true;
  }

  if (msg.type === HostMessageTypes.Dispose) {
    // main 进程通知清理（窗口关闭 / app 退出时）
    // 这里必须等待统一资源清理完成（含异步收尾写回），再让进程退出；main 侧仍有强杀 timer 兜底。
    const result = await deps.disposeHostResources("parent dispose");
    process.exit(result.exitCode);
    return true;
  }

  if (msg.type === HostMessageTypes.Broadcast) {
    return true;
  }

  if (msg.type === HostMessageTypes.SessionMessageDeliver) {
    const nibiTaskService = state.activeServices?.getOptional(INibiTaskService);
    if (!nibiTaskService) {
      parentPort.postMessage({
        type: HostResponseTypes.SessionMessageDeliverResult,
        result: {
          error: "NIBI task service is not initialized.",
          messageId: msg.request.messageId,
          requestId: msg.request.requestId,
          sessionId: msg.request.fromSessionId,
          status: "failed",
        },
      });
      return true;
    }

    void nibiTaskService
      .deliverSessionMessage(msg.request)
      .then((deliveryResult) => {
        parentPort.postMessage({
          type: HostResponseTypes.SessionMessageDeliverResult,
          result: deliveryResult,
        });
      })
      .catch((error: unknown) => {
        parentPort.postMessage({
          type: HostResponseTypes.SessionMessageDeliverResult,
          result: {
            error: error instanceof Error ? error.message : String(error),
            messageId: msg.request.messageId,
            requestId: msg.request.requestId,
            sessionId: msg.request.fromSessionId,
            status: "failed",
          },
        });
      });
    return true;
  }

  if (msg.type === HostMessageTypes.SessionMessageDeliveryResult) {
    const nibiTaskService = state.activeServices?.getOptional(INibiTaskService);
    if (!nibiTaskService) {
      logger.warn("session message delivery result received before Nibi task service initialized");
      return true;
    }
    void nibiTaskService.sendSessionMessageDeliveryResult(msg.result).catch((error: unknown) => {
      logger.warn("failed to forward session message delivery result:", error);
    });
    return true;
  }

  if (msg.type === HostMessageTypes.ProviderProvisioningExecute) {
    const session = deps.windowRemoteConnectionRegistry.getSession(msg.remoteSessionId);
    if (
      !session ||
      !session.workspaceIdentity ||
      buildRemoteEnvironmentKey(session.target) !== msg.environmentKey
    ) {
      parentPort.postMessage({
        type: HostResponseTypes.ProviderProvisioningExecutionResult,
        requestId: msg.requestId,
        environmentKey: msg.environmentKey,
        status: "failed",
        error: "Remote Environment registration 已失效",
        errorCode: "session-unavailable",
      });
      return true;
    }
    const scope = {
      kind: "remote",
      remoteSessionId: session.remoteSessionId,
      workspacePath: session.workspacePath ?? "/",
      workspaceIdentity: session.workspaceIdentity,
    } as const;
    void Promise.resolve()
      .then(() =>
        (() => {
          const provisioningService = getRemoteProviderProvisioningExecutor(
            deps.windowRemoteConnectionRegistry.resolveScopedServices(scope),
          );
          if (!provisioningService) {
            throw new Error("Remote Environment 不支持 Provider Provisioning");
          }
          return provisioningService.syncLocalToRemote();
        })(),
      )
      .then((result) => {
        parentPort.postMessage({
          type: HostResponseTypes.ProviderProvisioningExecutionResult,
          requestId: msg.requestId,
          environmentKey: msg.environmentKey,
          status: result.status,
          ...(result.errorMessage ? { error: result.errorMessage } : {}),
          ...(result.errorCode ? { errorCode: result.errorCode } : {}),
        });
      })
      .catch((error: unknown) => {
        parentPort.postMessage({
          type: HostResponseTypes.ProviderProvisioningExecutionResult,
          requestId: msg.requestId,
          environmentKey: msg.environmentKey,
          status: "failed",
          error: error instanceof Error ? error.message : String(error),
          errorCode: "host-execution-failed",
        });
      });
    return true;
  }

  return false;
}
