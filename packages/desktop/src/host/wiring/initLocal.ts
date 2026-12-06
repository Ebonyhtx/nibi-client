import { randomUUID } from "node:crypto";
import { type IDisposable } from "@nibi/rpc";
import {
  ICredentialService,
  INibiAgentService,
  INibiTaskService,
  IProjectService,
  IRemoteProjectService,
  ISettingService,
  ISourceServerManagementService,
  type RemoteProjectHost,
  type ServiceCollection,
} from "@nibi/services";
import {
  bindRemoteProjectIdentities,
  createHostApiNetworkTransport,
  createLocalServices,
  createObservableSettingService,
  createRemoteIdentityRegistrationCache,
  createRemoteProjectConnectionAdmission,
  createSettingServiceWithMigrations,
  getNibiDataRootDir,
  remoteProjectHostIdForProfile,
  remoteProjectHostIdForTarget,
  type HostApiNetworkTransport,
} from "@nibi/services/node";
import {
  buildRemoteHostWorkspaceIdentity,
  buildServerRemoteWorkspaceIdentity,
  HostMessageTypes,
  HostResponseTypes,
  NIBI_PRODUCT_FLAVOR,
  parseRemoteWorkspaceIdentity,
  remoteHostIdFromWorkspaceIdentity,
  resolveNibiRuntimeEnv,
  type Locale,
  type SourceServerArtifactPolicy,
} from "@nibi/shared";
import {
  NIBI_PREINSTALLED_ENTRY_SHIM_ENV,
  resolvePreinstalledToolsBinDir,
  resolvePreinstalledToolsRelease,
} from "@nibi/shared/preinstalled-tools";
import { resolveBotRemoteWorkspace } from "../botRemoteWorkspaceResolver.js";
import { createHostDatabaseStartup } from "../database-startup/hostDatabaseStartup.js";
import { initializeHostApiNetworkTransportOwner } from "../hostInitialization.js";
import type { HostShutdownResult } from "../hostShutdownPhases.js";
import { createLocalPluginManagementBackend } from "../localPluginManagementService.js";
import { pushDynamicWorkflowUserModeToRemoteHosts } from "../remoteDynamicWorkflowUserMode.js";
import { resolveServerProjectService } from "../remoteWorkspaceServiceCollection.js";
import { SourceServerConnectionManager } from "../sourceServerConnectionManager.js";
import { SourceServerDirectory } from "../sourceServerDirectory.js";
import {
  createSourceServerManagementService,
  type SourceServerManagementService,
} from "../sourceServerManagementService.js";
import { resolveSourceServerReleaseAsset } from "../sourceServerReleaseResolver.js";
import { runStartupReconnectBatch } from "../sourceServerStartupReconnect.js";
import { shouldDetachSourceSettingsAttachment } from "../sourceSettingsServiceCollection.js";
import { createTaskRealtimeBridgeForHostInit } from "../taskRealtimeBridge.js";
import type {
  InitLocalRuntimeDeps,
  MediaAndLoggingExports,
  RemoteTaskReportingExports,
  TelemetryExports,
} from "./initLocalTypes.js";
import type {
  HostAttachmentRegistry,
  HostControllerRuntime,
  HostIncomingMessage,
  HostLogger,
  HostRemoteConnectionRegistry,
  ResolveBotProjectConnectionFn,
} from "./types.js";

// 项目树/发送前目录解析的远端身份登记，按物理连接去重（见 createRemoteIdentityRegistrationCache）。
// Registry 路径带 Host 目录的 legacy hint，Manager 路径不带；两者分开缓存，各自的首次登记请求保持不变。
// 工作区打开（prepareWorkspaceIdentity）不走这里，打开时仍按 R3 §9.2 惰性合并旧变体。
const registryProjectIdentityRegistrations = createRemoteIdentityRegistrationCache();
const managerProjectIdentityRegistrations = createRemoteIdentityRegistrationCache();

/** 当前 host 已注册的服务集合，进程退出时用于统一回收本地资源 */
let databaseStartup: ReturnType<typeof createHostDatabaseStartup> | undefined;
let activeServices: ServiceCollection | null = null;
/**
 * Main 推送的实时界面语言，供 Nibi endpoint 请求的 X-Client-Language。
 * 过去 Host 用进程 Intl locale（Dock 启动无 LANG 会回退 en-US）；setting.json 写入可能滞后或失败，
 * 也不能代表当前界面，所以只认 Main 的 InitLocal 初值与 application-locale-changed 变更。
 */
let applicationLocale: Locale | undefined;
/**
 * Main 推送的 Agent 回复语言（null = 未设置）：内核收集输入附件时的反向请求只应答这份内存，
 * 不读 setting.json。初值与变更都只认 Main 的 InitLocal / reply-language-changed。
 */
let replyLanguage: string | null = null;
let activeHostApiNetworkTransport: HostApiNetworkTransport | null = null;
let sourceServerDirectory: SourceServerDirectory | null = null;
let sourceServerConnectionManager: SourceServerConnectionManager | null = null;
let sourceServerManagementService: SourceServerManagementService | null = null;
let sourceServerArtifactPolicy: SourceServerArtifactPolicy = "release-versioned";
let sourceSettingsStateSubscription: IDisposable | null = null;
let activeSessionRealtimePort: ReturnType<typeof createTaskRealtimeBridgeForHostInit> = null;
let hasDisposedHostResources = false;
let disposeHostResourcesInFlight: Promise<HostShutdownResult> | null = null;

let parentPort!: Electron.ParentPort;
let logger: HostLogger = console;
let pendingStartupAttachments = new Map<string, () => void>();
let sourceServerDisplayNameById = new Map<string, string>();
let resolveBotProjectConnection!: ResolveBotProjectConnectionFn;
let authorizeLocalMediaPreviewPath!: MediaAndLoggingExports["authorizeLocalMediaPreviewPath"];
let runtimeProcessLifecycleReporter!: TelemetryExports["runtimeProcessLifecycleReporter"];
let runtimeTaskReporter!: TelemetryExports["runtimeTaskReporter"];
let quitBlockerReporter!: TelemetryExports["quitBlockerReporter"];
let createFullFeedbackLogArchiveViaMain!: MediaAndLoggingExports["createFullFeedbackLogArchiveViaMain"];
let dispatchManualAutomationRun!: InitLocalRuntimeDeps["dispatchManualAutomationRun"];
let browserControlMainBridge!: MediaAndLoggingExports["browserControlMainBridge"];
let cuaOperationStateReporter!: TelemetryExports["cuaOperationStateReporter"];
let cuaActivityReporter!: TelemetryExports["cuaActivityReporter"];
let pluginSandboxRegistrationBridge!: InitLocalRuntimeDeps["pluginSandboxRegistrationBridge"];
let notifyProjectChange!: () => void;
let wireLocalResourceTelemetry!: TelemetryExports["wireLocalResourceTelemetry"];
let windowHostAttachmentRegistry!: HostAttachmentRegistry;
let windowHostControllerRuntime!: HostControllerRuntime;
let windowRemoteConnectionRegistry!: HostRemoteConnectionRegistry;
let logWindowHostTopology!: (reason: string) => void;
let warmUpNibiAgent!: RemoteTaskReportingExports["warmUpNibiAgent"];
let createReportingRemoteNibiTaskService!: RemoteTaskReportingExports["createReportingRemoteNibiTaskService"];

function configureInitLocalRuntime(deps: InitLocalRuntimeDeps): void {
  parentPort = deps.parentPort;
  logger = deps.logger;
  pendingStartupAttachments = deps.pendingStartupAttachments;
  sourceServerDisplayNameById = deps.sourceServerDisplayNameById;
  resolveBotProjectConnection = deps.resolveBotProjectConnection;
  authorizeLocalMediaPreviewPath = deps.authorizeLocalMediaPreviewPath;
  runtimeProcessLifecycleReporter = deps.runtimeProcessLifecycleReporter;
  runtimeTaskReporter = deps.runtimeTaskReporter;
  quitBlockerReporter = deps.quitBlockerReporter;
  createFullFeedbackLogArchiveViaMain = deps.createFullFeedbackLogArchiveViaMain;
  dispatchManualAutomationRun = deps.dispatchManualAutomationRun;
  browserControlMainBridge = deps.browserControlMainBridge;
  cuaOperationStateReporter = deps.cuaOperationStateReporter;
  cuaActivityReporter = deps.cuaActivityReporter;
  pluginSandboxRegistrationBridge = deps.pluginSandboxRegistrationBridge;
  notifyProjectChange = deps.notifyProjectChange;
  wireLocalResourceTelemetry = deps.wireLocalResourceTelemetry;
  windowHostAttachmentRegistry = deps.windowHostAttachmentRegistry;
  windowHostControllerRuntime = deps.windowHostControllerRuntime;
  windowRemoteConnectionRegistry = deps.windowRemoteConnectionRegistry;
  logWindowHostTopology = deps.logWindowHostTopology;
  warmUpNibiAgent = deps.warmUpNibiAgent;
  createReportingRemoteNibiTaskService = deps.createReportingRemoteNibiTaskService;
}

const initLocalMutableBindings = {
  get databaseStartup() {
    return databaseStartup;
  },
  set databaseStartup(value) {
    databaseStartup = value;
  },
  get activeServices() {
    return activeServices;
  },
  set activeServices(value) {
    activeServices = value;
  },
  get applicationLocale() {
    return applicationLocale;
  },
  set applicationLocale(value) {
    applicationLocale = value;
  },
  get replyLanguage() {
    return replyLanguage;
  },
  set replyLanguage(value) {
    replyLanguage = value;
  },
  get activeHostApiNetworkTransport() {
    return activeHostApiNetworkTransport;
  },
  set activeHostApiNetworkTransport(value) {
    activeHostApiNetworkTransport = value;
  },
  get sourceServerDirectory() {
    return sourceServerDirectory;
  },
  set sourceServerDirectory(value) {
    sourceServerDirectory = value;
  },
  get sourceServerConnectionManager() {
    return sourceServerConnectionManager;
  },
  set sourceServerConnectionManager(value) {
    sourceServerConnectionManager = value;
  },
  get sourceServerManagementService() {
    return sourceServerManagementService;
  },
  set sourceServerManagementService(value) {
    sourceServerManagementService = value;
  },
  get sourceServerArtifactPolicy() {
    return sourceServerArtifactPolicy;
  },
  set sourceServerArtifactPolicy(value) {
    sourceServerArtifactPolicy = value;
  },
  get sourceSettingsStateSubscription() {
    return sourceSettingsStateSubscription;
  },
  set sourceSettingsStateSubscription(value) {
    sourceSettingsStateSubscription = value;
  },
  get activeSessionRealtimePort() {
    return activeSessionRealtimePort;
  },
  set activeSessionRealtimePort(value) {
    activeSessionRealtimePort = value;
  },
  get hasDisposedHostResources() {
    return hasDisposedHostResources;
  },
  set hasDisposedHostResources(value) {
    hasDisposedHostResources = value;
  },
  get disposeHostResourcesInFlight() {
    return disposeHostResourcesInFlight;
  },
  set disposeHostResourcesInFlight(value) {
    disposeHostResourcesInFlight = value;
  },
};

async function handleInitLocalMessage(
  msg: HostIncomingMessage,
  port: Electron.MessagePortMain | undefined,
): Promise<boolean> {
  if (msg.type !== HostMessageTypes.InitLocal) {
    return false;
  }
  // 在任何 await 之前同步赋值：InitLocal 与变更消息同端口按序到达，初值不会覆盖较新的变更。
  if (msg.locale) {
    applicationLocale = msg.locale;
  }
  if (msg.replyLanguage !== undefined) {
    replyLanguage = msg.replyLanguage;
  }

  if (msg.type === HostMessageTypes.InitLocal) {
    if (!port) {
      logger.error("init-local message missing MessagePort");
      return true;
    }
    if (databaseStartup) {
      port.close();
      databaseStartup.coordinator.publish();
      return true;
    }
    let basePortClosed = false;
    port.once("close", () => {
      basePortClosed = true;
    });
    databaseStartup = createHostDatabaseStartup({
      startupId: msg.databaseStartupId,
      cwd: msg.agentSpawnFallbackCwd ?? process.cwd(),
      workingDirectories:
        msg.agentWarmupTargets?.map((target) => target.workspacePath) ??
        (msg.workspacePath ? [msg.workspacePath] : []),
      env: msg.runtimeProcessEnvPatch,
      publish: (state) => {
        parentPort?.postMessage({ type: HostResponseTypes.DatabaseStartupState, state });
        if (state.phase === "ready") {
          for (const attach of pendingStartupAttachments.values()) {
            try {
              attach();
            } catch (error) {
              logger.warn("startup attachment failed", error);
            }
          }
          pendingStartupAttachments.clear();
        }
      },
      onFailure: (error) =>
        logger.error(
          `local database startup failed attempt=${databaseStartup?.coordinator.snapshot.attemptId}`,
          error,
        ),
      initializeServices: async () => {
        logger.info("initializing local services");
        activeSessionRealtimePort = createTaskRealtimeBridgeForHostInit(msg, parentPort);
        const { service: rawSettingService, setWorkspaceProjection } =
          createSettingServiceWithMigrations();
        const settingService = createObservableSettingService(rawSettingService);
        const hostApiNetworkTransport = createHostApiNetworkTransport(async () => {
          const settings = await settingService.get();
          return {
            httpProxy: settings.httpProxy,
            httpProxyMode: settings.httpProxyMode,
            noProxy: settings.httpProxyNoProxy,
            caCertPath: settings.httpProxyCaCertPath,
          };
        });
        const stopProxyInvalidationWatch = settingService.onDidUpdate((event) => {
          if (
            event.keys.includes("httpProxy") ||
            event.keys.includes("httpProxyMode") ||
            event.keys.includes("httpProxyNoProxy") ||
            event.keys.includes("httpProxyCaCertPath")
          ) {
            hostApiNetworkTransport.invalidate?.();
          }
        });
        const trackedHostApiNetworkTransport = {
          fetch: hostApiNetworkTransport.fetch,
          invalidate: () => hostApiNetworkTransport.invalidate?.(),
          dispose() {
            stopProxyInvalidationWatch();
            hostApiNetworkTransport.dispose();
          },
          disposeAndWait() {
            stopProxyInvalidationWatch();
            return hostApiNetworkTransport.disposeAndWait();
          },
        };
        const services = await initializeHostApiNetworkTransportOwner({
          transport: trackedHostApiNetworkTransport,
          log: (message, details) => logger.warn(message, details),
          establishOwner: () => {
            // 一键回退：NIBI_PLUGIN_ROUTING=agent 时恢复旧的 agent 代理路径（R30 缓解）。
            const useHostPluginManagement =
              process.env.NIBI_PLUGIN_ROUTING?.trim().toLowerCase() !== "agent";
            logger.info(
              `Plugin management backend: ${useHostPluginManagement ? "host-local" : "agent (NIBI_PLUGIN_ROUTING=agent)"}`,
            );
            const initializedServices = createLocalServices({
              // App 控制：发现本机/远端项目，组织写 tasks-index；打开只投 UI 事件。
              // window controller 在本函数返回后才注册，按需解析。
              appControl: {
                resolveWindowControllerService: () => windowHostControllerRuntime.service,
              },
              // 预装工具固定入口：目录与发布目标无关，资源准备完成前即可注入（空 bin 合法），
              // 既有会话下一条命令就能找到新入口。release 按 runtimeEnv + 安装包身份解析。
              preinstalledToolsBinDir: resolvePreinstalledToolsBinDir({
                dataRoot: getNibiDataRootDir(),
                release: resolvePreinstalledToolsRelease({
                  runtimeEnv: resolveNibiRuntimeEnv(process.env),
                  productFlavor: NIBI_PRODUCT_FLAVOR,
                }),
              }),
              // Windows 入口 shim 绝对路径：Main spawn Host 时已放进本进程 env
              // （NIBI_PREINSTALLED_ENTRY_SHIM）；未构建/未分发时为空，登记链回退 sh 脚本入口。
              ...(process.env[NIBI_PREINSTALLED_ENTRY_SHIM_ENV]?.trim()
                ? {
                    preinstalledEntryShimPath:
                      process.env[NIBI_PREINSTALLED_ENTRY_SHIM_ENV]!.trim(),
                  }
                : {}),
              // 插件管理下沉 Host：17 条工作区级方法直答，不再依赖 agent 内核；
              // 2 条会话权威 catalog 与 suggested 进度仍转发给持有 session 的内核。
              ...(useHostPluginManagement
                ? {
                    pluginManagementFactory: ({
                      nibiAgentService,
                    }: {
                      nibiAgentService: INibiAgentService;
                    }) =>
                      createLocalPluginManagementBackend({
                        fallback: nibiAgentService,
                        env: process.env,
                      }),
                  }
                : {}),
              reportPluginTelemetryEvent: (event) => {
                parentPort?.postMessage({
                  type: HostResponseTypes.PluginTelemetry,
                  event: {
                    ...event,
                    context: {
                      ...event.context,
                      screenResolution: event.context.screenResolution || "unknown",
                    },
                  },
                });
              },
              resolveBotProjectConnection,
              resolveBotRemoteWorkspace: (workspace) =>
                sourceServerDirectory
                  ? resolveBotRemoteWorkspace(workspace, "lookup", {
                      directory: sourceServerDirectory,
                      listSessions: () => windowRemoteConnectionRegistry.listSessions(),
                    })
                  : Promise.resolve(null),
              setWorkspaceProjection,
              remoteProjectConnection: {
                connectHost: async (host) => {
                  if (host.target?.kind === "server") {
                    const connected = await windowRemoteConnectionRegistry.connectSource({
                      target: host.target,
                      remoteAssets: msg.remoteAssets ?? {},
                      membershipIntent: "retain",
                    });
                    return remoteProjectHostIdForTarget(host.target, connected.sourceServerId);
                  }
                  if (!sourceServerManagementService)
                    throw new Error("remote-project.connector-unavailable");
                  const management = sourceServerManagementService;
                  const snapshot = await management.getSnapshot();
                  const profiles = snapshot.profiles.filter(
                    (profile) =>
                      profile.lifecycleState !== "retired" &&
                      remoteProjectHostIdForProfile(profile) === host.id,
                  );
                  const preferred = new Set(
                    snapshot.servers.map((server) => server.preferredProfileId),
                  );
                  const profile =
                    profiles.find((item) => preferred.has(item.profileId)) ?? profiles[0];
                  if (!profile) throw new Error("remote-project.profile-not-found");
                  const connected = await management.connectProfile(profile.profileId, {
                    retainedOnly: true,
                  });
                  const resolved = connected.profiles.find(
                    (item) => item.profileId === profile.profileId,
                  );
                  if (
                    !resolved ||
                    !connected.states.some(
                      (state) => state.profileId === resolved.profileId && state.state === "online",
                    )
                  )
                    throw new Error("project.host-offline");
                  return remoteProjectHostIdForProfile(resolved);
                },
                readConnectionStates: async () => {
                  const result = new Map<
                    string,
                    Pick<
                      RemoteProjectHost,
                      | "connectionStatus"
                      | "lastConnectionError"
                      | "lastConnectionStatus"
                      | "upgradeTarget"
                    >
                  >();
                  for (const state of windowRemoteConnectionRegistry.listConnections()) {
                    if (state.target.kind !== "server") continue;
                    result.set(remoteProjectHostIdForTarget(state.target, state.sourceServerId), {
                      connectionStatus:
                        state.state === "online"
                          ? "online"
                          : state.state === "connecting"
                            ? "connecting"
                            : "offline",
                    });
                  }
                  if (!sourceServerDirectory || !sourceServerConnectionManager) return result;
                  const snapshot = await sourceServerDirectory.snapshot();
                  for (const state of sourceServerConnectionManager.listStates()) {
                    const profile = snapshot.profiles.find(
                      (item) => item.profileId === state.profileId,
                    );
                    if (!profile) continue;
                    const id = remoteProjectHostIdForProfile(profile);
                    const value =
                      state.state === "online"
                        ? "online"
                        : ["bootstrapping", "retrying", "updating"].includes(state.state)
                          ? "connecting"
                          : "offline";
                    if (
                      result.get(id)?.connectionStatus !== "online" &&
                      (result.get(id)?.connectionStatus !== "connecting" || value === "online")
                    )
                      result.set(id, {
                        connectionStatus: value,
                        lastConnectionError: state.error,
                        lastConnectionStatus: state.state,
                        // 修复原因：投影曾丢掉 upgradeTarget，桌面端过旧时详情入口误显示“更新远端”。
                        upgradeTarget: state.upgradeTarget,
                      });
                  }
                  return result;
                },
              },
              resolveProjectHostService: async (hostId) => {
                const serverId = parseRemoteWorkspaceIdentity(
                  buildRemoteHostWorkspaceIdentity(hostId, "/"),
                )?.sourceServerId;
                const registered = serverId
                  ? windowRemoteConnectionRegistry.getOnlineSource(serverId)
                  : undefined;
                if (registered && serverId) {
                  // Registry handle 跨 Source 重连不换代；必须按物理连接去重，Core 重启后才会重新登记。
                  const physicalConnection =
                    registered.capabilities?.physicalOwner?.() ?? registered.services;
                  return bindRemoteProjectIdentities(
                    registered.services.get(IProjectService),
                    (workspacePath) =>
                      registryProjectIdentityRegistrations(
                        physicalConnection,
                        workspacePath,
                        async () => {
                          const workspaceIdentity = buildServerRemoteWorkspaceIdentity({
                            serverId,
                            workspacePath,
                          });
                          await registered.capabilities?.bindWorkspaceIdentity?.({
                            workspacePath,
                            stableWorkspaceIdentity: workspaceIdentity,
                          });
                          return workspaceIdentity;
                        },
                      ),
                  );
                }
                const source = sourceServerConnectionManager?.listStates().find(
                  (state) =>
                    state.sourceServerId &&
                    remoteHostIdFromWorkspaceIdentity(
                      buildServerRemoteWorkspaceIdentity({
                        serverId: state.sourceServerId,
                        workspacePath: "/",
                      }),
                    ) === hostId,
                );
                const connection = source?.sourceServerId
                  ? sourceServerConnectionManager?.getOnlineConnection(source.sourceServerId)
                  : undefined;
                if (!connection || !source?.sourceServerId) throw new Error("project.host-offline");
                const sourceServerId = source.sourceServerId;
                return bindRemoteProjectIdentities(
                  resolveServerProjectService({
                    connectionServices: connection.services,
                    serverId: sourceServerId,
                    virtualProjects: connection.serverInfo.capabilities.virtualProjects,
                    sourceServices: activeServices ?? undefined,
                  }),
                  (workspacePath) =>
                    managerProjectIdentityRegistrations(
                      connection.services,
                      workspacePath,
                      async () => {
                        await connection.services.sourceServerWorkspaceService.resolveWorkspace({
                          workspacePath,
                        });
                        return buildServerRemoteWorkspaceIdentity({
                          serverId: sourceServerId,
                          workspacePath,
                        });
                      },
                    ),
                );
              },
              parentPort,
              settingService,
              hostApiNetworkTransport: trackedHostApiNetworkTransport,
              resolveClientLanguage: () => applicationLocale,
              // 只有 Desktop 本机 Host 注入回复语言；远端/Web 宿主一律由服务层回答 null。
              resolveReplyLanguage: () => replyLanguage,
              authorizeLocalMediaPreviewPath,
              // launch.md「The user's choice」：本机用户选择变化后，推给本窗口所有在线的远程 Host。
              forwardDynamicWorkflowUserMode: (mode) => {
                void pushDynamicWorkflowUserModeToRemoteHosts(
                  windowRemoteConnectionRegistry
                    .listReadyConnections()
                    .map(({ target, services: remoteServices }) => ({
                      target,
                      nibiAgentService: remoteServices.get(INibiAgentService),
                    })),
                  mode,
                  (error) => logger.warn("remote dynamic workflow user mode forward failed", error),
                );
              },
              registerPluginSandbox: pluginSandboxRegistrationBridge.register,
              runtimeProcessEnvPatch: msg.runtimeProcessEnvPatch,
              agentTelemetry: {
                getDeviceMid: () => msg.deviceMid,
                runtimeSurface: "desktop_local_host",
              },
              serviceAuthorityMode: "desktop-local",
              nibiAgentSpawnFallbackCwd: msg.agentSpawnFallbackCwd,
              nibiBuiltinProviderConfigFilePath: msg.nibiBuiltinProviderConfigFilePath,
              processLifecycleReporter: runtimeProcessLifecycleReporter,
              taskRuntimeReporter: runtimeTaskReporter,
              quitBlockerReporter,
              feedback: {
                getDeviceMid: () => msg.deviceMid,
                apiBaseUrl: msg.feedbackApiBase,
                createFullLogArchive: createFullFeedbackLogArchiveViaMain,
              },
              forwardSessionMessageSendRequested: (request) => {
                parentPort?.postMessage({
                  type: HostResponseTypes.SessionMessageSendRequested,
                  request,
                });
              },
              onAutomationManualRunRequested: dispatchManualAutomationRun,
              onProviderProvisioningSourceChanged: (trigger) => {
                parentPort?.postMessage({
                  type: HostResponseTypes.ProviderProvisioningSourceChanged,
                  trigger,
                });
              },
              // browser-use：agent 的 interaction/browserExecute 经 nibiAgentService 转到这个 executor，
              // 再经 parentPort 到 main 的 WebContentsView+CDP 执行。
              browserControlExecutor: browserControlMainBridge,
              // CUA 顶部提示属于物理 Windows 桌面投影；非 Windows 和远端 authority 都不得上报。
              cuaOperationStateReporter:
                process.platform === "win32" ? cuaOperationStateReporter : undefined,
              // Helper 的真实输入活动（横幅 / 光标浮层）；同样只投影到本机 Windows 桌面。
              cuaActivityReporter: process.platform === "win32" ? cuaActivityReporter : undefined,
            });
            activeServices = initializedServices;
            activeHostApiNetworkTransport = hostApiNetworkTransport;
            return initializedServices;
          },
        });
        const nibiTaskService = services.getOptional(INibiTaskService);
        if (nibiTaskService) {
          const reportingNibiTaskService = createReportingRemoteNibiTaskService(nibiTaskService, {
            reportRunningPromptCount: false,
          });
          services.register(INibiTaskService, reportingNibiTaskService);
        }
        sourceServerDirectory = new SourceServerDirectory({
          settingService: services.get(ISettingService),
          credentialService: services.get(ICredentialService),
          // host 域无 debug 日志通道；按 debug 语义仅在非生产输出，生产 no-op 防止刷盘。
          logDebug: (message) => {
            if (process.env.NODE_ENV !== "production") logger.info(message);
          },
        });
        sourceServerArtifactPolicy =
          msg.remoteAssets?.sourceServerArtifactPolicy ?? "release-versioned";
        // Bug 原因：release resolver 过去只传给 updateSource；启动恢复和 connectProfile 直接调用
        // Manager，在 development-content-addressed 同版本校验处拿不到本地 archive，必然误报 unavailable。
        const resolveSourceServerRelease = async (
          probe: Parameters<typeof resolveSourceServerReleaseAsset>[0],
          target: Parameters<typeof resolveSourceServerReleaseAsset>[2],
          options?: { metadataOnly?: boolean },
        ) =>
          await resolveSourceServerReleaseAsset(
            probe,
            msg.remoteAssets ?? {},
            target,
            { fetch: hostApiNetworkTransport.fetch },
            options,
          );
        sourceServerConnectionManager = new SourceServerConnectionManager({
          directory: sourceServerDirectory,
          admitConnection: createRemoteProjectConnectionAdmission(
            services.get(IRemoteProjectService),
          ),
          onProjectChange: notifyProjectChange,
          logWarn: (message, error) => logger.warn(message, error),
          sourceServerArtifactPolicy,
          resolveRelease: resolveSourceServerRelease,
        });
        sourceServerManagementService = createSourceServerManagementService({
          directory: sourceServerDirectory,
          manager: sourceServerConnectionManager,
          resolveRelease: resolveSourceServerRelease,
          onDirectorySnapshot: (snapshot) => {
            sourceServerDisplayNameById.clear();
            for (const server of snapshot.servers) {
              sourceServerDisplayNameById.set(server.sourceServerId, server.displayName);
            }
          },
          onBeforeSourceServerRemoved: async (sourceServerId) => {
            const hostId = remoteHostIdFromWorkspaceIdentity(
              buildServerRemoteWorkspaceIdentity({ serverId: sourceServerId, workspacePath: "/" }),
            );
            if (!hostId) throw new Error("remote-project.invalid-host-identity");
            await services.get(IRemoteProjectService).removeHost(hostId);
            windowHostAttachmentRegistry.detachSourceSettingsAttachments(sourceServerId);
            sourceServerDisplayNameById.delete(sourceServerId);
          },
        });
        sourceSettingsStateSubscription = sourceServerConnectionManager.onDidChangeState(
          (state) => {
            notifyProjectChange();
            if (state.sourceServerId && shouldDetachSourceSettingsAttachment(state.state)) {
              windowHostAttachmentRegistry.detachSourceSettingsAttachments(state.sourceServerId);
            }
          },
        );
        services.register(ISourceServerManagementService, sourceServerManagementService);
        wireLocalResourceTelemetry(services);
        hasDisposedHostResources = false;
        disposeHostResourcesInFlight = null;
        const agentWarmupTargets =
          msg.agentWarmupTargets && msg.agentWarmupTargets.length > 0
            ? msg.agentWarmupTargets
            : msg.workspacePath
              ? [
                  {
                    workspacePath: msg.workspacePath,
                    ...(msg.workspaceIdentity ? { workspaceIdentity: msg.workspaceIdentity } : {}),
                  },
                ]
              : [];
        // Main 已把启动预热限制为 active workspace 1 个；Host 必须显式消费这份固定名单，
        // 不能让后续 task-list observer 再隐式扩大，也不能因失败扫描补位。
        agentWarmupTargets.forEach((target, index) => {
          warmUpNibiAgent(
            services,
            target,
            `local host init (${index + 1}/${agentWarmupTargets.length})`,
          );
        });
        logger.info("exposing services on ChannelServer...");
        if (!basePortClosed)
          windowHostAttachmentRegistry.attach({
            requestId: `init-local-${randomUUID()}`,
            attachmentId: `base-${randomUUID()}`,
            clientMode: "desktop-continuous",
            scope: { kind: "local" },
            port,
          });
        logWindowHostTopology("base-attachment-ready");
        logger.info("local services ready, all channels registered");
        // URL Host 复用相同启动开关与 Registry；项目发现不创建 logical workspace/Agent。
        void runStartupReconnectBatch({
          getSettings: () => services.get(ISettingService).get(),
          listCandidates: async () =>
            (await services.get(IRemoteProjectService).readDirectory()).hosts.filter(
              (host) => host.kind === "server",
            ),
          reconnect: (hosts) =>
            Promise.all(
              hosts.map(async (host) => {
                try {
                  await services.get(IRemoteProjectService).connectHost(host.id);
                } catch (error) {
                  logger.warn("URL Server startup reconnect failed", { hostId: host.id, error });
                }
              }),
            ),
        }).catch((error) => logger.warn("URL Server startup directory unavailable", error));

        // Bug 原因：Directory 迁移属于远程附加能力，等待它完成会把本地 base attachment 的
        // 首帧一起拖住。base ready 后再后台初始化；失败 flight 清空，用户显式连接仍可重试。
        void sourceServerDirectory
          .initialize()
          .then(async () =>
            runStartupReconnectBatch({
              getSettings: () => services.get(ISettingService).get(),
              listCandidates: async () => {
                const retained = new Set(
                  (await services.get(IRemoteProjectService).readDirectory()).hosts.map(
                    (host) => host.id,
                  ),
                );
                return (await sourceServerDirectory!.listStartupReconnectCandidates()).filter(
                  (candidate) => retained.has(remoteProjectHostIdForProfile(candidate.profile)),
                );
              },
              reconnect: (candidates) =>
                sourceServerConnectionManager!.reconnectOnStartup(candidates),
            }),
          )
          .then((results) => {
            const online = results.filter((result) => result.status === "online").length;
            // Bug 原因：过去只记录失败计数，真实 Profile/reason 被吞掉，导致冷启动失败只能靠
            // 手动重连再次触发。启动批次最多 3 个，逐项 warn 不会形成高频日志。
            for (const result of results) {
              if (result.status === "failed") {
                logger.warn("Source Server startup reconnect failed", {
                  profileId: result.profileId,
                  error: result.error,
                });
              }
            }
            logger.info(
              `Source Server startup reconnect finished, online=${online}, failed=${results.length - online}`,
            );
          })
          .catch((error) =>
            logger.warn(
              "Source Server directory initialization failed; local services remain available",
              error,
            ),
          );
      },
    });
    await databaseStartup.coordinator.start();
  }
  return true;
}

export { configureInitLocalRuntime, handleInitLocalMessage, initLocalMutableBindings };
