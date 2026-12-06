import { runStartupReconnectBatch } from "../src/host/sourceServerStartupReconnect.js";
import { connectSourceServerTarget } from "../src/host/connectSourceServerTarget.js";
import { readFile } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { describe, expect, it, vi } from "vitest";

/** Host 入口依赖 Electron utilityProcess；执行真实函数体，平台与连接端口在本边界注入。 */
async function loadHostSource(relativePath = "../src/host/index.ts") {
  const file = new URL(relativePath, import.meta.url);
  return ts.createSourceFile(
    file.pathname,
    await readFile(file, "utf8"),
    ts.ScriptTarget.Latest,
    true,
  );
}

function compile(source: string) {
  return ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022 } })
    .outputText;
}

interface RemoteServices {
  generation: number;
  clientConfig?: object;
}
interface ReconnectEvent {
  sourceServerId: string;
  serverInfo: { serverId: string; capabilities: { processResourceTelemetry?: boolean } };
  services: RemoteServices;
}
interface RemoteHandle {
  services: RemoteServices;
  onDidReconnect(listener: () => void): void;
  dispose(): Promise<void>;
}

describe("Window Host 的 Source 重连与数据库启动整合", () => {
  it.each([true, false, undefined])(
    "Source 遥测初始声明为 %s 时按能力门控，重连换代刷新能力并释放旧订阅",
    async (initialTelemetryCapability) => {
      const source = await loadHostSource("../src/host/wiring/remoteConnectionHandle.ts");
      const node = source.statements.find(
        (item): item is ts.FunctionDeclaration =>
          ts.isFunctionDeclaration(item) &&
          item.name?.text === "createWindowRemoteConnectionHandle",
      );
      if (!node) throw new Error("Host connection factory is missing");
      const registrations: {
        generation: number;
        disposed: boolean;
        config?: object;
        telemetrySupported: boolean;
      }[] = [];
      let reconnect: ((event: ReconnectEvent) => void) | undefined;
      const info = {
        serverId: "source-1",
        capabilities: { processResourceTelemetry: initialTelemetryCapability },
      };
      const reconnectedInfo = {
        serverId: "source-1",
        capabilities: { processResourceTelemetry: true },
      };
      const clientConfig = { config: "host" };
      const manager = {
        connect: async () => ({
          services: { generation: 1 },
          serverInfo: info,
          sourceServerId: "source-1",
        }),
        onDidChangeState: () => ({ dispose() {} }),
        onDidInvalidateConnection: () => ({ dispose() {} }),
        onDidReconnect: (listener: (event: ReconnectEvent) => void) => {
          reconnect = listener;
          return { dispose() {} };
        },
      };
      const createHandle = runInNewContext(
        `${compile(node.getText(source))};createWindowRemoteConnectionHandle;`,
        {
          connectSourceServerTarget,
          // 拆分后 wiring 文件经 configureRemoteConnectionHandleRuntime 注入的 Host 可变状态，
          // 这里只提供连接工厂真正读取的三个字段。
          hostMutableState: {
            activeServices: { get: () => clientConfig },
            sourceServerDirectory: {
              ensureProfile: async () => ({ profileId: "profile-1" }),
              snapshot: async () => ({ servers: [] }),
            },
          },
          IClientConfigService: {},
          ensureSourceServerConnectionManager: async () => manager,
          sourceServerDisplayNameById: new Map(),
          parentPort: {},
          logger: { warn() {} },
          remoteMediaRangePreviewEnabled: false,
          createServerRemoteWorkspaceServiceCollection: (params: {
            connectionServices: RemoteServices;
            clientConfigService: object;
          }) => ({
            generation: params.connectionServices.generation,
            clientConfig: params.clientConfigService,
          }),
          resolveResourceTelemetryEnvironmentKey: () => "environment",
          registerHostServiceResourceTelemetry: (params: {
            services: RemoteServices;
            telemetrySupported: boolean;
          }) => {
            const registration = {
              generation: params.services.generation,
              disposed: false,
              config: params.services.clientConfig,
              telemetrySupported: params.telemetrySupported,
            };
            registrations.push(registration);
            return {
              dispose() {
                registration.disposed = true;
              },
            };
          },
          disposeHostRemoteConnection: async (connection: { dispose(): void }) =>
            connection.dispose(),
        },
      ) as (params: {
        target: { kind: "ssh" };
        signal: AbortSignal;
        remoteAssets: object;
      }) => Promise<RemoteHandle>;
      const handle = await createHandle({
        target: { kind: "ssh" },
        signal: new AbortController().signal,
        remoteAssets: {},
      });
      const generations: number[] = [];
      handle.onDidReconnect(() => generations.push(handle.services.generation));
      reconnect?.({
        sourceServerId: "source-1",
        serverInfo: reconnectedInfo,
        services: { generation: 2 },
      });

      expect(generations).toEqual([2]);
      expect(registrations).toEqual([
        {
          generation: 1,
          disposed: true,
          config: clientConfig,
          telemetrySupported: initialTelemetryCapability === true,
        },
        { generation: 2, disposed: false, config: clientConfig, telemetrySupported: true },
      ]);
      await handle.dispose();
      expect(registrations.every((registration) => registration.disposed)).toBe(true);
      reconnect?.({
        sourceServerId: "source-1",
        serverInfo: reconnectedInfo,
        services: { generation: 3 },
      });
      expect(handle.services.generation).toBe(2);
      expect(registrations).toHaveLength(2);
    },
  );

  it("数据库准备前不创建业务服务；Source 初始化保留但后台迁移不阻塞 base attachment 和 ready", async () => {
    const source = await loadHostSource("../src/host/wiring/initLocal.ts");
    let initNode: ts.IfStatement | undefined;
    function findInit(node: ts.Node): void {
      if (
        ts.isIfStatement(node) &&
        node.expression.getText(source) === "msg.type === HostMessageTypes.InitLocal"
      ) {
        initNode = node;
      } else {
        ts.forEachChild(node, findInit);
      }
    }
    findInit(source);
    if (!initNode) throw new Error("Host InitLocal handler is missing");
    const events: string[] = [];
    const { promise: prepared, resolve: finishPreparation } = Promise.withResolvers<void>();
    const services = {
      getOptional: () => undefined,
      get: () => ({ get: async () => ({ remoteStartupAutoReconnectEnabled: false }) }),
      register() {
        return this;
      },
    };
    const createLocalServices = vi.fn((params: { resolveBotProjectConnection: unknown }) => {
      events.push("local-services");
      expect(params.resolveBotProjectConnection).toBeTypeOf("function");
      return services;
    });
    const run = runInNewContext(
      `${compile(`async function run() { ${initNode.getText(source)} }`)};run;`,
      {
        databaseStartup: undefined,
        activeSessionRealtimePort: null,
        activeServices: null,
        activeHostApiNetworkTransport: null,
        sourceServerDirectory: null,
        sourceServerArtifactPolicy: null,
        sourceServerConnectionManager: null,
        sourceServerManagementService: null,
        sourceSettingsStateSubscription: null,
        hasDisposedHostResources: false,
        disposeHostResourcesInFlight: null,
        msg: { type: "init-local", remoteAssets: {} },
        HostMessageTypes: { InitLocal: "init-local" },
        HostResponseTypes: { DatabaseStartupState: "db-state" },
        port: { once() {}, close() {} },
        logger: { info() {}, warn() {}, error() {} },
        pendingStartupAttachments: new Map(),
        parentPort: {
          postMessage: (message: { state: { phase: string } }) => events.push(message.state.phase),
        },
        process,
        createHostDatabaseStartup: (options: {
          initializeServices(): Promise<void>;
          publish(state: { phase: string }): void;
        }) => ({
          coordinator: {
            start: async () => {
              events.push("prepare");
              await prepared;
              await options.initializeServices();
              options.publish({ phase: "ready" });
            },
          },
        }),
        createTaskRealtimeBridgeForHostInit: () => null,
        createE2ERepoWikiGenerationFixtureFromEnv: () => undefined,
        createSettingServiceWithMigrations: () => ({
          service: {},
        }),
        createObservableSettingService: (service: Record<string, unknown>) => ({
          ...service,
          onDidUpdate: () => () => {},
        }),
        createHostApiNetworkTransport: () => ({ fetch() {} }),
        initializeHostApiNetworkTransportOwner: async (params: { establishOwner(): unknown }) =>
          params.establishOwner(),
        createLocalServices,
        // 69e0573d 起 establishOwner 的 createLocalServices 参数要解析预装工具固定 bin 目录
        //（纯路径计算，无副作用）。VM 沙箱没有模块导入，按同语义注入桩；漏注入会以
        // ReferenceError 炸掉整段 InitLocal 流程（实测），不能依赖"参数求值惰性"。
        resolvePreinstalledToolsBinDir: () => "C:\\nibi-preinstalled-bin-stub",
        resolvePreinstalledToolsRelease: () => "development",
        // Windows 入口 shim 路径的 env 键名常量（establishOwner 里读 process.env[它]）；
        // 同理必须注入，否则 ReferenceError 炸掉 InitLocal。沙箱 env 未设该变量 → 不注入 shim。
        NIBI_PREINSTALLED_ENTRY_SHIM_ENV: "NIBI_PREINSTALLED_ENTRY_SHIM",
        getNibiDataRootDir: () => "C:\\nibi-data-root-stub",
        resolveNibiRuntimeEnv: () => "production",
        NIBI_PRODUCT_FLAVOR: "production",
        resolveBotProjectConnection() {},
        authorizeLocalMediaPreviewPath() {},
        runtimeProcessLifecycleReporter: {},
        runtimeTaskReporter: {},
        quitBlockerReporter: {},
        repoWikiTaskReporter: {},
        createFullFeedbackLogArchiveViaMain() {},
        dispatchManualAutomationRun() {},
        browserControlMainBridge: {},
        cuaOperationStateReporter: {},
        cuaActivityReporter: {},
        pluginSandboxRegistrationBridge: { register() {} },
        INibiTaskService: {},
        ISettingService: {},
        ICredentialService: {},
        ISourceServerManagementService: {},
        IRemoteProjectService: {},
        createRemoteProjectConnectionAdmission: () => async () => {},
        notifyProjectChange() {},
        runStartupReconnectBatch,
        SourceServerDirectory: class {
          constructor() {
            events.push("source-directory");
          }
          initialize() {
            events.push("source-background");
            return new Promise(() => {});
          }
        },
        SourceServerConnectionManager: class {
          constructor() {
            events.push("source-manager");
          }
          onDidChangeState() {
            return { dispose() {} };
          }
        },
        createSourceServerManagementService: () => ({}),
        wireLocalResourceTelemetry() {
          events.push("local-telemetry");
        },
        windowHostAttachmentRegistry: {
          attach() {
            events.push("base-attachment");
          },
        },
        randomUUID: () => "id",
        logWindowHostTopology() {},
      },
    ) as () => Promise<void>;
    const complete = run();
    expect(createLocalServices).not.toHaveBeenCalled();
    expect(events).toEqual(["prepare"]);
    finishPreparation();
    await complete;
    expect(createLocalServices).toHaveBeenCalledOnce();
    expect(events).toEqual([
      "prepare",
      "local-services",
      "source-directory",
      "source-manager",
      "local-telemetry",
      "base-attachment",
      "source-background",
      "ready",
    ]);
  });
});
