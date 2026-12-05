import type { IDisposable } from "@nibi/rpc";
// remote backend 相关模块延迟加载：ssh2 的 CJS 依赖链（asn1 等）在 asar 打包后路径断裂，
// 静态 import 会导致 local 模式的 host process 也崩溃。
// 改为动态 import，仅 remote 模式时才加载。
import type { IRemoteBackend } from "@nibi/server/remote";
import type { ServiceCollection } from "@nibi/services";
import type { BotProjectConnection, HostApiNetworkTransport } from "@nibi/services/node";
import type {
  hostIncomingMessageSchema,
  Locale,
  ModelSelection,
  NibiTaskMode,
  SourceServerArtifactPolicy,
  WindowHostAttachmentScope,
} from "@nibi/shared";
import type { createHostDatabaseStartup } from "../database-startup/hostDatabaseStartup.js";
import type { createHostRemoteWorkspaceProxyState } from "../hostRemoteWorkspaceProxyState.js";
import type { RemotePromptAttachmentTransferService } from "../promptAttachmentTransferService.js";
import type { RemoteMediaPreviewProxy } from "../remoteMediaPreviewProxy.js";
import type { ServerRemoteConnection } from "../serverRemoteConnection.js";
import type { SourceServerConnectionManager } from "../sourceServerConnectionManager.js";
import type { SourceServerDirectory } from "../sourceServerDirectory.js";
import type { SourceServerManagementService } from "../sourceServerManagementService.js";
import type { createTaskRealtimeBridgeForHostInit } from "../taskRealtimeBridge.js";
import type { createWindowHostAttachmentRegistry } from "../windowHostAttachmentRegistry.js";
import type { createWindowHostControllerRuntime } from "../windowHostControllerService.js";
import type { createWindowRemoteConnectionRegistry } from "../windowRemoteConnectionRegistry.js";

export type HostIncomingMessage = NonNullable<
  ReturnType<typeof hostIncomingMessageSchema.safeParse>["data"]
>;

export type HostRemoteConnection = ServerRemoteConnection;

export interface HostRemoteConnectionCapabilities {
  promptAttachmentTransferFactory?: (
    scope: Extract<WindowHostAttachmentScope, { kind: "remote" }>,
  ) => RemotePromptAttachmentTransferService;
  browserRecordingUploader?: Pick<IRemoteBackend, "upload">;
  remoteMediaPreviewFactory?: (
    scope: Extract<WindowHostAttachmentScope, { kind: "remote" }>,
  ) => RemoteMediaPreviewProxy;
  sourceServerId?: string;
  persistentSourceConnection?: boolean;
  /** underlying 服务实例标识，创建 logical wrapper 不代表物理连接换代。 */
  physicalOwner?: () => object;
  profileId?: string;
  recordWorkspaceOpen?: (input: {
    workspacePath: string;
    workspaceIdentity: string;
    workspacePurpose?: import("@nibi/shared").WorkspacePurpose;
    legacyWorkspaceIdentity?: string;
    signal?: AbortSignal;
  }) => Promise<void>;
  bindWorkspaceIdentity?: (input: {
    workspacePath: string;
    stableWorkspaceIdentity: string;
    legacyRouteHint?: string;
    signal?: AbortSignal;
  }) => Promise<void>;
}

export type RemoteAssetDirs = import("../windowRemoteConnectionRegistry.js").WindowRemoteAssetDirs;
export type HostLogLevel = "info" | "warn" | "error";

export type HostRemoteConnectionRegistry = ReturnType<
  typeof createWindowRemoteConnectionRegistry<ServiceCollection, HostRemoteConnectionCapabilities>
>;
export type HostAttachmentRegistry = ReturnType<
  typeof createWindowHostAttachmentRegistry<
    ServiceCollection,
    Electron.MessagePortMain,
    HostRemoteConnectionCapabilities
  >
>;
export type HostControllerRuntime = ReturnType<typeof createWindowHostControllerRuntime>;

export interface CronRunDispatchRequest {
  automationId: string;
  runId: string;
  prompt: string;
  targetTaskId?: string;
  modelSelection?: ModelSelection;
  mode?: NibiTaskMode;
  workspacePath: string;
  workspaceIdentity?: string;
  projectId?: string | null;
  hostId?: string;
  additionalDirectories?: string[];
}

export type ExposedServicePortHandle = {
  server: import("@nibi/rpc").IChannelServer & { ready(): void };
  dispose(): void;
};

export interface HostLogger {
  info(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
}

export interface HostMutableState {
  databaseStartup: ReturnType<typeof createHostDatabaseStartup> | undefined;
  readonly pendingStartupAttachments: Map<string, () => void>;
  activeServices: ServiceCollection | null;
  applicationLocale: Locale | undefined;
  replyLanguage: string | null;
  activeHostApiNetworkTransport: HostApiNetworkTransport | null;
  sourceServerDirectory: SourceServerDirectory | null;
  sourceServerConnectionManager: SourceServerConnectionManager | null;
  sourceServerManagementService: SourceServerManagementService | null;
  sourceServerArtifactPolicy: SourceServerArtifactPolicy;
  readonly sourceServerDisplayNameById: Map<string, string>;
  sourceSettingsStateSubscription: IDisposable | null;
  readonly activeWorkspaceBindRequestIds: Set<string>;
  readonly cancelledWorkspaceBindRequestIds: Set<string>;
  readonly workspaceBindAbortControllers: Map<string, AbortController>;
  readonly projectNavigationAbortControllers: Map<string, AbortController>;
  activeSessionRealtimePort: ReturnType<typeof createTaskRealtimeBridgeForHostInit>;
  hasDisposedHostResources: boolean;
}

export type ResolveBotProjectConnectionFn = (hostId: string) => BotProjectConnection | undefined;
export type RemoteWorkspaceProxyState = ReturnType<typeof createHostRemoteWorkspaceProxyState>;
