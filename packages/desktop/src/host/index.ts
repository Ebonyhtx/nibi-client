/**
 * Host Process 入口 —— 每个窗口对应一个独立的 host process
 *
 * 同一窗口的 Renderer 和手机 都 attachment 到这个 Host：
 *   Renderer / Mobile ←MessagePort→ Window Host
 *                                      ├─ local services
 *                                      └─ remote connection registry
 *
 * 启动流程：
 * 1. main 进程通过 Electron `utilityProcess.fork()` 创建本进程
 * 2. main 进程只发送一次 init-local 初始化窗口 Host
 * 3. 后续远端 connect / scoped attachment 都由同一 Host 处理
 */
import { disposeServiceResources, disposeServiceResourcesAndWait } from "@nibi/services/node";
import { formatNibiHostProcessName, formatZodError, HostResponseTypes } from "@nibi/shared";
import { flushHostE2ECoverage } from "./e2eCoverage.js";
import { parseHostIncomingMessageEvent } from "./hostMessagePortGuard.js";
import { createHostNetworkCapture } from "./hostNetworkCapture.js";
import { registerHostNetworkTelemetry, stopHostNetworkTelemetry } from "./hostNetworkTelemetry.js";
import { runHostShutdownPhases, type HostShutdownResult } from "./hostShutdownPhases.js";
import { createHostUncaughtExceptionHandler } from "./hostUncaughtExceptionGuard.js";
import { createHostWorkspaceTaskTracker } from "./hostWorkspaceTaskTracker.js";
import { createPluginSandboxRegistrationBridge } from "./pluginSandbox/index.js";
import {
  createAttachmentPortsWiring,
  createControllerRuntimeWiring,
  createCuaAndRuntimeTelemetry,
  createHostMediaAndLoggingController,
  createRemoteTaskReportingFactory,
  cronRunRuntime,
  handleHostControlMessage,
  handleRemoteSessionMessage,
  initLocalRuntime,
  remoteConnectionHandleRuntime,
  type HostMutableState,
  type HostRemoteConnection,
} from "./wiring/index.js";

const { parentPort } = process;
const hostNetworkCapture = createHostNetworkCapture(parentPort);

// 进程检索体验优化：host 由 utilityProcess 拉起时外壳仍是 Electron Helper，
// 这里根据 main 传入的窗口 label 补一层稳定的 nibi-* title，方便系统进程列表过滤。
process.title = formatNibiHostProcessName(process.env["NIBI_PROCESS_LABEL"]);

const initState = initLocalRuntime.state;

const pendingStartupAttachments = new Map<string, () => void>();
const sourceServerDisplayNameById = new Map<string, string>();
const activeWorkspaceBindRequestIds = new Set<string>();
const cancelledWorkspaceBindRequestIds = new Set<string>();
const workspaceBindAbortControllers = new Map<string, AbortController>();
const projectNavigationAbortControllers = new Map<string, AbortController>();

const hostState: HostMutableState = {
  get databaseStartup() {
    return initState.databaseStartup;
  },
  set databaseStartup(value) {
    initState.databaseStartup = value;
  },
  pendingStartupAttachments,
  get activeServices() {
    return initState.activeServices;
  },
  set activeServices(value) {
    initState.activeServices = value;
  },
  get applicationLocale() {
    return initState.applicationLocale;
  },
  set applicationLocale(value) {
    initState.applicationLocale = value;
  },
  get replyLanguage() {
    return initState.replyLanguage;
  },
  set replyLanguage(value) {
    initState.replyLanguage = value;
  },
  get activeHostApiNetworkTransport() {
    return initState.activeHostApiNetworkTransport;
  },
  set activeHostApiNetworkTransport(value) {
    initState.activeHostApiNetworkTransport = value;
  },
  get sourceServerDirectory() {
    return initState.sourceServerDirectory;
  },
  set sourceServerDirectory(value) {
    initState.sourceServerDirectory = value;
  },
  get sourceServerConnectionManager() {
    return initState.sourceServerConnectionManager;
  },
  set sourceServerConnectionManager(value) {
    initState.sourceServerConnectionManager = value;
  },
  get sourceServerManagementService() {
    return initState.sourceServerManagementService;
  },
  set sourceServerManagementService(value) {
    initState.sourceServerManagementService = value;
  },
  get sourceServerArtifactPolicy() {
    return initState.sourceServerArtifactPolicy;
  },
  set sourceServerArtifactPolicy(value) {
    initState.sourceServerArtifactPolicy = value;
  },
  sourceServerDisplayNameById,
  get sourceSettingsStateSubscription() {
    return initState.sourceSettingsStateSubscription;
  },
  set sourceSettingsStateSubscription(value) {
    initState.sourceSettingsStateSubscription = value;
  },
  activeWorkspaceBindRequestIds,
  cancelledWorkspaceBindRequestIds,
  workspaceBindAbortControllers,
  projectNavigationAbortControllers,
  get activeSessionRealtimePort() {
    return initState.activeSessionRealtimePort;
  },
  set activeSessionRealtimePort(value) {
    initState.activeSessionRealtimePort = value;
  },
  get hasDisposedHostResources() {
    return initState.hasDisposedHostResources;
  },
  set hasDisposedHostResources(value) {
    initState.hasDisposedHostResources = value;
  },
};

const mediaAndLogging = createHostMediaAndLoggingController({
  parentPort,
  resolveScopedCapabilities: (scope) =>
    windowRemoteConnectionRegistry.resolveScopedCapabilities(scope),
});
const {
  logger,
  logRpc,
  remoteConnectionProgressContext,
  hostRemoteMediaRequestLimiter,
  remoteMediaRangePreviewEnabled,
  disposePendingHostIpcRequests,
  authorizeLocalMediaPreviewPath,
  createFullFeedbackLogArchiveViaMain,
  browserControlMainBridge,
  installConsoleOverrides,
  handleFeedbackLogArchiveResult,
  handleLocalMediaPreviewPathAuthorizeResult,
} = mediaAndLogging;

installConsoleOverrides();
// Node warning 不是远端连接失败，改成结构化 warn，避免默认 stderr 被误染成 error。
process.on("warning", (warning) => logger.warn(`${warning.name}: ${warning.message}`));
registerHostNetworkTelemetry(parentPort);

const pluginSandboxRegistrationBridge = createPluginSandboxRegistrationBridge({
  send: (message) => {
    if (!parentPort) throw new Error("parentPort unavailable");
    parentPort.postMessage(message);
  },
});

let workspaceTaskTracker!: ReturnType<typeof createHostWorkspaceTaskTracker>;
const telemetry = createCuaAndRuntimeTelemetry({
  parentPort,
  logger,
  getHasDisposed: () => initState.hasDisposedHostResources,
  getActiveServices: () => initState.activeServices,
  getTotalRunningTaskCount: () => workspaceTaskTracker.getTotalRunningTaskCount(),
});
const {
  hostSelfResourceTelemetry,
  runtimeProcessLifecycleReporter,
  runtimeTaskReporter,
  quitBlockerReporter,
  cuaOperationStateReporter,
  cuaActivityReporter,
  stopCuaActivityPolling,
  wireLocalResourceTelemetry,
  disposeLocalResourceTelemetry,
  hostResourceUsageResponder,
  reportHostRunningTaskCount,
  incrementUntrackedPromptRpcCount,
  decrementUntrackedPromptRpcCount,
} = telemetry;

workspaceTaskTracker = createHostWorkspaceTaskTracker((event) => {
  parentPort?.postMessage({
    type: HostResponseTypes.WorkspaceRunningTaskCountChanged,
    ...event,
  });
  windowRemoteConnectionRegistry.setWorkspaceRunningTaskCount(event);
  reportHostRunningTaskCount();
});

const { createReportingRemoteNibiTaskService, warmUpNibiAgent } = createRemoteTaskReportingFactory({
  parentPort,
  logger,
  workspaceTaskTracker,
  incrementUntrackedPromptRpcCount,
  decrementUntrackedPromptRpcCount,
});

async function disposeHostRemoteConnection(connection: HostRemoteConnection): Promise<void> {
  connection.dispose();
}

let logWindowHostTopologyRef: (reason: string) => void = () => {};
let detachRemoteSessionAttachmentsRef: (remoteSessionId: string) => void = () => {};

const controllerWiring = createControllerRuntimeWiring({
  parentPort,
  logger,
  state: hostState,
  getSourceServerManager: () => initState.sourceServerConnectionManager,
  connect: (request) => remoteConnectionHandleRuntime.createWindowRemoteConnectionHandle(request),
  detachRemoteSessionAttachments: (remoteSessionId) =>
    detachRemoteSessionAttachmentsRef(remoteSessionId),
  logWindowHostTopology: (reason) => logWindowHostTopologyRef(reason),
});
const {
  notifyProjectChange,
  windowHostControllerRuntime,
  windowRemoteConnectionRegistry,
  createControllerRoutedTaskService,
  resolveBotProjectConnection,
} = controllerWiring;

const portsWiring = createAttachmentPortsWiring({
  logger,
  logRpc,
  state: hostState,
  getWindowHostControllerRuntime: () => windowHostControllerRuntime,
  getWindowRemoteConnectionRegistry: () => windowRemoteConnectionRegistry,
  createControllerRoutedTaskService,
});
const { windowHostAttachmentRegistry, logWindowHostTopology, disposeAttachedServicePorts } =
  portsWiring;
logWindowHostTopologyRef = logWindowHostTopology;
detachRemoteSessionAttachmentsRef = (remoteSessionId) =>
  windowHostAttachmentRegistry.detachRemoteSessionAttachments(remoteSessionId);

remoteConnectionHandleRuntime.configureRemoteConnectionHandleRuntime({
  parentPort,
  logger,
  sourceServerDisplayNameById,
  notifyProjectChange,
  remoteMediaRangePreviewEnabled,
  hostRemoteMediaRequestLimiter,
  remoteConnectionProgressContext,
  windowRemoteConnectionRegistry,
  windowHostAttachmentRegistry,
  disposeHostRemoteConnection,
  state: hostState,
});

cronRunRuntime.configureCronRunDispatch({
  parentPort,
  logger,
  findSessionForWorkspace: (request) =>
    windowRemoteConnectionRegistry.findSessionForWorkspace(request) ?? undefined,
  resolveScopedServices: (scope) => windowRemoteConnectionRegistry.resolveScopedServices(scope),
  getActiveServices: () => initState.activeServices,
});
const {
  cronAutomationRepo,
  dispatchCronRun,
  dispatchManualAutomationRun,
  disposeAllCronRunSubscriptions,
} = cronRunRuntime;

initLocalRuntime.configureInitLocalRuntime({
  parentPort,
  logger,
  pendingStartupAttachments,
  sourceServerDisplayNameById,
  resolveBotProjectConnection,
  authorizeLocalMediaPreviewPath,
  runtimeProcessLifecycleReporter,
  runtimeTaskReporter,
  quitBlockerReporter,
  createFullFeedbackLogArchiveViaMain,
  dispatchManualAutomationRun,
  browserControlMainBridge,
  cuaOperationStateReporter,
  cuaActivityReporter,
  pluginSandboxRegistrationBridge,
  notifyProjectChange,
  wireLocalResourceTelemetry,
  windowHostAttachmentRegistry,
  windowHostControllerRuntime,
  windowRemoteConnectionRegistry,
  logWindowHostTopology,
  warmUpNibiAgent,
  createReportingRemoteNibiTaskService,
});

async function disposeHostResources(reason: string): Promise<HostShutdownResult> {
  initState.databaseStartup?.dispose();
  pendingStartupAttachments.clear();
  if (initState.hasDisposedHostResources) {
    return (
      (await initState.disposeHostResourcesInFlight) ?? {
        exitCode: 0,
        failedPhases: [],
        timedOutPhases: [],
      }
    );
  }
  initState.hasDisposedHostResources = true;
  for (const controller of projectNavigationAbortControllers.values()) controller.abort();
  projectNavigationAbortControllers.clear();

  initState.disposeHostResourcesInFlight = (async () => {
    logger.info(`disposing host resources, reason=${reason}`);
    pluginSandboxRegistrationBridge.dispose();
    stopCuaActivityPolling();
    disposePendingHostIpcRequests(reason);
    stopHostNetworkTelemetry();
    hostNetworkCapture.setCaptureId(null);
    hostSelfResourceTelemetry.stop();
    disposeLocalResourceTelemetry();
    disposeAttachedServicePorts();
    windowHostControllerRuntime.dispose();
    disposeAllCronRunSubscriptions();
    cronAutomationRepo.close();
    if (initState.activeSessionRealtimePort) {
      initState.activeSessionRealtimePort.dispose();
      initState.activeSessionRealtimePort = null;
    }
    const servicesToDispose = initState.activeServices;
    initState.activeServices = null;
    // Registry 是全部远端 connection 的唯一 owner；释放失败不能阻塞本地服务继续收口。
    const shutdownResult = await runHostShutdownPhases(
      [
        {
          name: "remote-registry-dispose",
          run: () => windowRemoteConnectionRegistry.dispose(),
          timeoutMs: 6_000,
        },
        {
          name: "source-server-manager-dispose",
          run: async () => {
            initState.sourceServerConnectionManager?.dispose();
            initState.sourceServerManagementService?.dispose();
            initState.sourceSettingsStateSubscription?.dispose();
            initState.sourceServerConnectionManager = null;
            initState.sourceServerManagementService = null;
            initState.sourceSettingsStateSubscription = null;
            initState.sourceServerDirectory = null;
          },
          timeoutMs: 2_000,
        },
        ...(servicesToDispose
          ? [
              {
                name: "service-dispose",
                run: () => disposeServiceResourcesAndWait(servicesToDispose),
                timeoutMs: 3_500,
              },
            ]
          : []),
      ],
      { phaseTimeoutMs: 5_000, log: (message, details) => logger.warn(message, details) },
    );
    if (shutdownResult.exitCode !== 0) {
      logger.warn("host resource cleanup completed with errors", {
        failedPhases: shutdownResult.failedPhases,
        reason,
        timedOutPhases: shutdownResult.timedOutPhases,
      });
    }
    initState.activeHostApiNetworkTransport = null;
    return shutdownResult;
  })();

  const shutdownResult = await initState.disposeHostResourcesInFlight;
  flushHostE2ECoverage((error) => {
    logger.warn("[e2e-coverage] host coverage flush failed", error);
  });
  return shutdownResult;
}

function disposeHostResourcesBestEffort(reason: string): void {
  if (initState.hasDisposedHostResources) return;
  initState.hasDisposedHostResources = true;
  logger.info(`disposing host resources, reason=${reason}`);
  pluginSandboxRegistrationBridge.dispose();
  stopHostNetworkTelemetry();
  hostNetworkCapture.setCaptureId(null);
  disposeLocalResourceTelemetry();
  disposeAttachedServicePorts();
  windowHostControllerRuntime.dispose();
  disposeAllCronRunSubscriptions();
  cronAutomationRepo.close();
  void windowRemoteConnectionRegistry.dispose();
  if (initState.activeServices) {
    try {
      disposeServiceResources(initState.activeServices);
    } catch (error) {
      logger.error("failed to dispose local services:", error);
    } finally {
      initState.activeServices = null;
      initState.activeHostApiNetworkTransport = null;
    }
  }
  if (initState.activeSessionRealtimePort) {
    initState.activeSessionRealtimePort.dispose();
    initState.activeSessionRealtimePort = null;
  }
}

process.once("SIGTERM", () => {
  void disposeHostResources("SIGTERM").then(
    (result) => process.exit(result.exitCode),
    () => process.exit(1),
  );
});
process.once("SIGINT", () => {
  void disposeHostResources("SIGINT").then(
    (result) => process.exit(result.exitCode),
    () => process.exit(1),
  );
});
process.once("disconnect", () => {
  // parent IPC 消失后不会再有人发送 Dispose；有界清理结束后必须明确退出，避免 Host 常驻。
  void disposeHostResources("disconnect").finally(() => process.exit(1));
});
process.once("exit", () => {
  disposeHostResourcesBestEffort("exit");
});

let handlingFatalUncaughtException = false;
process.on(
  "uncaughtException",
  createHostUncaughtExceptionHandler({
    onRecovered: (error, origin) => {
      const memoryUsage = process.memoryUsage();
      logger.warn("contained host allocation failure from native TLS callback", {
        arrayBuffers: memoryUsage.arrayBuffers,
        external: memoryUsage.external,
        heapUsed: memoryUsage.heapUsed,
        message: error.message,
        origin,
        rss: memoryUsage.rss,
      });
    },
    onFatal: (error, origin) => {
      if (handlingFatalUncaughtException) process.exit(1);
      handlingFatalUncaughtException = true;
      logger.error(`uncaughtException origin=${origin}:`, error);
      void disposeHostResources(`uncaughtException:${origin}`).finally(() => process.exit(1));
    },
  }),
);

parentPort.on("message", async (e: Electron.MessageEvent) => {
  const result = parseHostIncomingMessageEvent(e);
  if (!result.success) {
    logger.error("invalid parentPort message:", formatZodError(result.error));
    return;
  }
  const msg = result.data;
  const port = e.ports[0];

  if (
    await handleHostControlMessage(msg, {
      parentPort,
      logger,
      state: hostState,
      hostNetworkCapture,
      resolveBotProjectConnection,
      windowRemoteConnectionRegistry,
      pluginSandboxRegistrationBridge,
      browserControlMainBridge,
      hostResourceUsageResponder,
      handleFeedbackLogArchiveResult,
      handleLocalMediaPreviewPathAuthorizeResult,
      dispatchCronRun,
      disposeHostResources,
    })
  ) {
    return;
  }

  if (
    await handleRemoteSessionMessage(msg, port, {
      parentPort,
      logger,
      state: hostState,
      remoteConnectionProgressContext,
      windowRemoteConnectionRegistry,
      windowHostControllerRuntime,
      windowHostAttachmentRegistry,
      logWindowHostTopology,
    })
  ) {
    return;
  }

  await initLocalRuntime.handleInitLocalMessage(msg, port);
});
