/**
 * host-wiring 对外契约：Host 进程的日志媒体桥、Cron 调度、遥测、远端连接与 IPC 分发器。
 */
export type {
  CronRunDispatchRequest,
  ExposedServicePortHandle,
  HostLogLevel,
  HostLogger,
  HostMutableState,
  HostRemoteConnection,
  HostRemoteConnectionCapabilities,
  RemoteAssetDirs,
} from "./types.js";
export {
  createHostMediaAndLoggingController,
  cronRunRuntime,
  formatRemoteTargetForLog,
  initLocalRuntime,
  remoteConnectionHandleRuntime,
} from "./index.js";
