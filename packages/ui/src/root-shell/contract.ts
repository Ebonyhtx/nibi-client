/**
 * ui-root-shell 对外契约：Root 根组件的遥测绑定、跨窗口同步、启动门禁/登录流、远控连接与全局弹窗宿主。
 */
export type {
  RemoteProjectSelectionState,
  RemoteWorkspaceConnectionDeps,
  UseRootRuntimeSyncEffectsParams,
  UseRootStartupAndAuthFlowParams,
  UseRootTelemetryAndBridgeEffectsParams,
  WelcomeScreenOpenReason,
} from "./index.js";
export {
  RootDirectoryBrowserDialog,
  RootModelSelectionErrorBanner,
  RootRemoteConnectionDialogHost,
  restoreComposerDraftIntentsForTabs,
  useRootFallbackWorkspaceEffect,
  useRootRemoteConnectionController,
  useRootRuntimeSyncEffects,
  useRootStartupAndAuthFlow,
  useRootTelemetryAndBridgeEffects,
} from "./index.js";
