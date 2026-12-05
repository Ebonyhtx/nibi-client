export type {
  CronRunDispatchRequest,
  ExposedServicePortHandle,
  HostLogLevel,
  HostLogger,
  HostMutableState,
  HostRemoteConnection,
  HostRemoteConnectionCapabilities,
  RemoteAssetDirs,
  ResolveBotProjectConnectionFn,
} from "./types.js";
import {
  configureCronRunDispatch,
  cronAutomationRepo,
  cronRunSubscriptions,
  dispatchCronRun,
  dispatchManualAutomationRun,
  disposeAllCronRunSubscriptions,
} from "./cronRunDispatch.js";
import {
  configureRemoteConnectionHandleRuntime,
  createWindowRemoteConnectionHandle,
} from "./remoteConnectionHandle.js";

import {
  configureInitLocalRuntime,
  handleInitLocalMessage,
  initLocalMutableBindings,
} from "./initLocal.js";

export {
  createHostMediaAndLoggingController,
  formatRemoteTargetForLog,
} from "./hostMediaAndLogging.js";
export { createCuaAndRuntimeTelemetry } from "./cuaAndRuntimeTelemetry.js";
export { createRemoteTaskReportingFactory } from "./remoteTaskReportingProxy.js";
export { createControllerRuntimeWiring } from "./controllerRuntimeWiring.js";
export { createAttachmentPortsWiring } from "./attachmentPortsWiring.js";
export { handleHostControlMessage } from "./hostControlMessageHandlers.js";
export { handleRemoteSessionMessage } from "./remoteSessionMessageHandlers.js";

export const cronRunRuntime = {
  configureCronRunDispatch,
  cronAutomationRepo,
  cronRunSubscriptions,
  dispatchCronRun,
  dispatchManualAutomationRun,
  disposeAllCronRunSubscriptions,
} as const;

export const remoteConnectionHandleRuntime = {
  configureRemoteConnectionHandleRuntime,
  createWindowRemoteConnectionHandle,
} as const;

export const initLocalRuntime = {
  configureInitLocalRuntime,
  handleInitLocalMessage,
  state: initLocalMutableBindings,
} as const;
