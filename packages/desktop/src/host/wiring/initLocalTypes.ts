// InitLocal 运行时依赖的类型声明。单独成文件：types.ts 若反向引用各工厂文件会形成
// 循环依赖（工厂文件都从 types.js 取 HostLogger），而 initLocal.ts 已贴近 800 行上限。
import type { createLocalServices } from "@nibi/services/node";
import type { createCuaAndRuntimeTelemetry } from "./cuaAndRuntimeTelemetry.js";
import type { createHostMediaAndLoggingController } from "./hostMediaAndLogging.js";
import type { createRemoteTaskReportingFactory } from "./remoteTaskReportingProxy.js";
import type {
  HostAttachmentRegistry,
  HostControllerRuntime,
  HostLogger,
  HostRemoteConnectionRegistry,
  ResolveBotProjectConnectionFn,
} from "./types.js";

export type TelemetryExports = ReturnType<typeof createCuaAndRuntimeTelemetry>;
export type MediaAndLoggingExports = ReturnType<typeof createHostMediaAndLoggingController>;
export type RemoteTaskReportingExports = ReturnType<typeof createRemoteTaskReportingFactory>;

export interface InitLocalRuntimeDeps {
  parentPort: Electron.ParentPort;
  logger: HostLogger;
  pendingStartupAttachments: Map<string, () => void>;
  sourceServerDisplayNameById: Map<string, string>;
  resolveBotProjectConnection: ResolveBotProjectConnectionFn;
  authorizeLocalMediaPreviewPath: MediaAndLoggingExports["authorizeLocalMediaPreviewPath"];
  runtimeProcessLifecycleReporter: TelemetryExports["runtimeProcessLifecycleReporter"];
  runtimeTaskReporter: TelemetryExports["runtimeTaskReporter"];
  quitBlockerReporter: TelemetryExports["quitBlockerReporter"];
  createFullFeedbackLogArchiveViaMain: MediaAndLoggingExports["createFullFeedbackLogArchiveViaMain"];
  dispatchManualAutomationRun: NonNullable<
    Parameters<typeof createLocalServices>[0]["onAutomationManualRunRequested"]
  >;
  browserControlMainBridge: MediaAndLoggingExports["browserControlMainBridge"];
  cuaOperationStateReporter: TelemetryExports["cuaOperationStateReporter"];
  cuaActivityReporter: TelemetryExports["cuaActivityReporter"];
  pluginSandboxRegistrationBridge: {
    register: Parameters<typeof createLocalServices>[0]["registerPluginSandbox"];
  };
  notifyProjectChange: () => void;
  wireLocalResourceTelemetry: TelemetryExports["wireLocalResourceTelemetry"];
  windowHostAttachmentRegistry: HostAttachmentRegistry;
  windowHostControllerRuntime: HostControllerRuntime;
  windowRemoteConnectionRegistry: HostRemoteConnectionRegistry;
  logWindowHostTopology: (reason: string) => void;
  warmUpNibiAgent: RemoteTaskReportingExports["warmUpNibiAgent"];
  createReportingRemoteNibiTaskService: RemoteTaskReportingExports["createReportingRemoteNibiTaskService"];
}
