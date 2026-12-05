import { randomUUID } from "node:crypto";
import {
  ChannelServer,
  LoggingChannelServer,
  MessagePortProtocol,
  NetworkTelemetryChannelServer,
} from "@nibi/rpc";
import {
  IConversationShareService,
  IFileWatcherService,
  IMediaPreviewService,
  INibiAgentService,
  INibiTaskService,
  IProjectService,
  IPromptAttachmentTransferService,
  IRemoteProjectService,
  ITaskGroupService,
  ITerminalService,
  IWindowControllerService,
  createConnectionScopedFileWatcherService,
  createConnectionScopedTerminalService,
  createNibiAgentConnectionScope,
  type NibiAgentV4ClientMode,
  type ServiceCollection,
} from "@nibi/services";
import type { WindowHostAttachmentScope } from "@nibi/shared";
import { scopeConversationShareServiceForAttachment } from "../conversationShareAttachmentService.js";
import { wrapElectronPort } from "../electronPort.js";
import { createSourceSettingsServiceCollection } from "../sourceSettingsServiceCollection.js";
import { createWindowHostAttachmentRegistry } from "../windowHostAttachmentRegistry.js";
import { exposeWindowHostAttachmentServices } from "../windowHostAttachmentRpcPolicy.js";
import type {
  ExposedServicePortHandle,
  HostControllerRuntime,
  HostLogger,
  HostMutableState,
  HostRemoteConnectionCapabilities,
  HostRemoteConnectionRegistry,
} from "./types.js";

export function createAttachmentPortsWiring(deps: {
  logger: HostLogger;
  logRpc: (message: string, ...args: unknown[]) => void;
  state: HostMutableState;
  getWindowHostControllerRuntime: () => HostControllerRuntime;
  getWindowRemoteConnectionRegistry: () => HostRemoteConnectionRegistry;
  createControllerRoutedTaskService: (
    base: INibiTaskService,
    attachmentScope: WindowHostAttachmentScope,
  ) => INibiTaskService;
}) {
  const { logger, state } = deps;

  function exposeServicesOnMessagePort(
    port: Electron.MessagePortMain,
    services: ServiceCollection,
    deferInit: boolean,
    clientMode: NibiAgentV4ClientMode = "desktop-continuous",
    attachmentScope: WindowHostAttachmentScope = { kind: "local" },
    capabilities?: HostRemoteConnectionCapabilities,
  ): ExposedServicePortHandle {
    const wrappedPort = wrapElectronPort(port);
    const protocol = new MessagePortProtocol(wrappedPort);
    // remote 模式延迟发送 Initialize：远程建连需要时间，如果构造时就发 Initialize，
    // renderer 会立即发请求但 channel 还没注册，导致 "Unknown channel" 超时错误。
    // attach 模式复用已就绪服务，必须立即初始化新的 RPC MessagePort。
    logger.info(`creating ChannelServer (deferInit=${deferInit})`);
    const rawServer = new ChannelServer(protocol, "host", 1000, deferInit);
    const loggedServer = new LoggingChannelServer(rawServer, deps.logRpc);
    const server = new NetworkTelemetryChannelServer(loggedServer);
    const agentService = services.getOptional(INibiAgentService);
    const connectionContext = { connectionId: `host-rpc-${randomUUID()}`, clientMode };
    const connectionScope = agentService
      ? createNibiAgentConnectionScope(agentService, connectionContext)
      : undefined;
    const controllerRuntime = deps.getWindowHostControllerRuntime();
    services.register(IWindowControllerService, controllerRuntime.service);
    // 未读自动写入只归窗口 base renderer；手机和 remote facade 不能重复消费同一完成信号。
    const controllerAttachment = controllerRuntime.createAttachmentService(
      clientMode === "desktop-continuous" && attachmentScope.kind === "local",
    );
    const overrides = new Map<string, unknown>([
      [IWindowControllerService.channelName, controllerAttachment],
    ]);
    // 手机可从任意远端 workspace 重建 Root；侧栏组织服务仍归控制端，不能随当前执行 attachment 换库。
    if (
      clientMode === "web-remote-replayable" &&
      attachmentScope.kind === "remote" &&
      state.activeServices
    ) {
      overrides.set(IProjectService.channelName, state.activeServices.get(IProjectService));
      overrides.set(
        IRemoteProjectService.channelName,
        state.activeServices.get(IRemoteProjectService),
      );
      services.register(ITaskGroupService, state.activeServices.get(ITaskGroupService));
    }
    // 远端媒体必须按 attachment 的 clientMode 选择数据面：桌面使用 Host loopback Range，手机保持 inline。
    const remoteMediaPreviewProxy =
      attachmentScope.kind === "remote" && clientMode === "desktop-continuous"
        ? capabilities?.remoteMediaPreviewFactory?.(attachmentScope)
        : undefined;
    if (remoteMediaPreviewProxy) {
      overrides.set(IMediaPreviewService.channelName, remoteMediaPreviewProxy.service);
    }
    // R3 的 Source 本地 transfer 无法读取 Desktop localPath；跨机 staging 必须在 owning
    // Window Host attachment 注入，复用当前 transport。桌面/手机不另建 runtime 或业务队列。
    const remotePromptAttachmentTransfer =
      attachmentScope.kind === "remote"
        ? capabilities?.promptAttachmentTransferFactory?.(attachmentScope)
        : undefined;
    const { dispose: disposePromptAttachmentTransfer, ...promptAttachmentService } =
      remotePromptAttachmentTransfer ?? {};
    if (remotePromptAttachmentTransfer) {
      // dispose 只属于 Host attachment 生命周期，不暴露为 Renderer RPC。
      overrides.set(IPromptAttachmentTransferService.channelName, promptAttachmentService);
    }
    const taskService = services.getOptional(INibiTaskService);
    if (taskService) {
      overrides.set(
        INibiTaskService.channelName,
        deps.createControllerRoutedTaskService(taskService, attachmentScope),
      );
    }
    if (connectionScope) {
      overrides.set(INibiAgentService.channelName, connectionScope.service);
    }
    const fileWatcherService = services.getOptional(IFileWatcherService);
    const scopedFileWatcher = fileWatcherService
      ? createConnectionScopedFileWatcherService(fileWatcherService)
      : undefined;
    if (scopedFileWatcher) {
      overrides.set(IFileWatcherService.channelName, scopedFileWatcher.service);
    }
    const terminalService =
      attachmentScope.kind === "local" ? services.getOptional(ITerminalService) : undefined;
    const scopedTerminal = terminalService
      ? createConnectionScopedTerminalService(terminalService)
      : undefined;
    if (scopedTerminal) {
      overrides.set(ITerminalService.channelName, scopedTerminal.service);
    }
    const conversationShareService = services.getOptional(IConversationShareService);
    if (conversationShareService) {
      // Share service 若继续持有 raw Agent，会绕过当前 MessagePort 已握手的 trusted carrier，
      // rowsRange 会以 connection untrusted 拒绝。必须复用同一 attachment connection scope。
      overrides.set(
        IConversationShareService.channelName,
        scopeConversationShareServiceForAttachment(
          conversationShareService,
          clientMode,
          connectionScope?.service,
          connectionContext,
        ),
      );
    }
    exposeWindowHostAttachmentServices({
      server,
      services,
      overrides,
      clientMode,
      attachmentScope,
      windowServices: state.activeServices ?? undefined,
    });
    let disposed = false;
    let flowUpdateChain = Promise.resolve();
    const forwardFlowState = (stateName: "saturated" | "drained" | "closed") => {
      if (!connectionScope) return Promise.resolve();
      const update = flowUpdateChain.then(() => connectionScope.setTransportFlowState(stateName));
      flowUpdateChain = update.catch((error) => {
        logger.warn("failed to forward attachment connection flow state", {
          state: stateName,
          message: error instanceof Error ? error.message : String(error),
        });
      });
      return update;
    };
    const flowStateDisposable = protocol.onFlowState((stateName) => {
      if (disposed) return;
      // MessagePort sideband 已在 protocol 层与 Uint8Array 分流；这里只把 owning scope
      // 的 edge 串行送往 CLI，不能由 control object 指定 connectionId。
      void forwardFlowState(stateName).catch(() => {});
    });
    const handle: ExposedServicePortHandle = {
      server,
      dispose() {
        if (disposed) return;
        disposed = true;
        flowStateDisposable.dispose();
        controllerAttachment.dispose();
        void disposePromptAttachmentTransfer?.().catch((error: unknown) => {
          logger.warn("failed to dispose remote attachment transfer", error);
        });
        void remoteMediaPreviewProxy?.dispose().catch((error: unknown) => {
          logger.warn("failed to dispose remote media preview proxy", error);
        });
        void scopedFileWatcher?.disposeScope().catch(() => {});
        void scopedTerminal?.disposeScope().catch(() => {});
        // close 排在所有已接收 SAT/DRN 之后；scope.dispose 自身会再次幂等确保 closed，
        // 但绝不让迟到 saturated 在 close 后复活 CLI pause state。
        void forwardFlowState("closed")
          .catch(() => {})
          .then(() => connectionScope?.dispose());
        rawServer.dispose();
        protocol.disconnect();
      },
    };
    port.once("close", () => handle.dispose());
    logger.info(`service connection ready mode=${clientMode}`);
    return handle;
  }

  const windowHostAttachmentRegistry = createWindowHostAttachmentRegistry<
    ServiceCollection,
    Electron.MessagePortMain,
    HostRemoteConnectionCapabilities
  >({
    resolveScope: (scope: WindowHostAttachmentScope) => {
      if (scope.kind === "local") {
        if (!state.activeServices) {
          throw new Error("local services 尚未初始化");
        }
        return { services: state.activeServices, generation: 1 };
      }
      const registry = deps.getWindowRemoteConnectionRegistry();
      if (scope.kind === "source-settings") {
        const connection = state.sourceServerConnectionManager?.getOnlineConnection(
          scope.sourceServerId,
        );
        const registered = registry.getOnlineSource(scope.sourceServerId);
        const configServices = connection?.services ?? registered?.services;
        if (!configServices) {
          throw new Error(`Source Server is offline: ${scope.sourceServerId}`);
        }
        return {
          services: createSourceSettingsServiceCollection(configServices),
          generation:
            state.sourceServerConnectionManager
              ?.listStates()
              .find((s) => s.sourceServerId === scope.sourceServerId)?.updatedAt ?? 1,
        };
      }
      const session = registry.getSession(scope.remoteSessionId);
      if (!session) {
        throw new Error(`未找到远程 logical session，remoteSessionId=${scope.remoteSessionId}`);
      }
      return {
        services: registry.resolveScopedServices(scope),
        generation: session.generation,
        capabilities: registry.resolveScopedCapabilities(scope),
      };
    },
    expose: ({ port, services, clientMode, scope, capabilities }) =>
      exposeServicesOnMessagePort(port, services, false, clientMode, scope, capabilities),
  });

  function logWindowHostTopology(reason: string): void {
    const stats = deps.getWindowRemoteConnectionRegistry().getStats();
    logger.info(
      `window Host topology, reason=${reason}, pid=${process.pid}, connections=${stats.connectionCount}, logicalSessions=${stats.logicalSessionCount}, attachments=${windowHostAttachmentRegistry.size()}`,
    );
  }

  function disposeAttachedServicePorts(): void {
    windowHostAttachmentRegistry.dispose();
  }

  return {
    exposeServicesOnMessagePort,
    windowHostAttachmentRegistry,
    logWindowHostTopology,
    disposeAttachedServicePorts,
  };
}
