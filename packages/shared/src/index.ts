export { cloudContentPayloadSchema, contentBundleSchema } from "./cloudContent.js";
export * from "./networkCapture.js";
export type {
  CloudContentPayload,
  CloudContentBundle,
  CloudContentHeroType,
} from "./cloudContent.js";
export type {
  FileBinaryPreview,
  FileEntry,
  FileMediaPreview,
  FileStat,
  FileTextSlice,
  FileWatchEvent,
  WorkspaceFileEntry,
  SystemInfo,
  AppSettings,
  ElectronReleaseChannel,
  IntegratedTerminalShellDialect,
  IntegratedTerminalShellOption,
  IntegratedTerminalShellSelection,
  Locale,
  LocalePreference,
  NibiInteractionBehavior,
  TabId,
  TabState,
  ResourceUsageCategory,
  ResourceUsageBaseGroupKey,
  ResourceUsageProcess,
  HostResourceUsageProcess,
  ResourceUsageSnapshot,
  RemoteTargetSnapshot,
  RemoteWorkspaceSessionEntry,
  PersistedWorkspaceSessionEntry,
} from "./protocol.js";
export type { WorkspacePurpose } from "./workspacePurpose.js";
export { DEFAULT_LOCALE, SUPPORTED_LOCALES } from "./protocol.js";
export {
  hasLegacyIncompatiblePersistedLocale,
  isLocale,
  isLocalePreference,
  LOCALE_NATIVE_NAMES,
  resolveLocaleFromLanguageTag,
  resolvePersistedUiLocale,
  resolvePersistedUiLocalePreference,
  toLegacyPersistedLocalePreference,
  toPersistedSettingsLocaleFields,
  toZhOrEnLocale,
} from "./locale.js";
export type {
  LegacyPersistedLocale,
  LegacyPersistedLocalePreference,
  PersistedSettingsLocaleFields,
} from "./locale.js";
export { NIBI_VERSION, NIBI_COMMIT, NIBI_BUILD_TIME } from "./version.js";
export type { HelloMessage, HelloAckMessage } from "./handshake.js";
export type { ArmsRumEnv, NibiEnv, NibiProductFlavor } from "./env.js";
export type { RemoteAssetInstallMode } from "./remoteAssetInstallMode.js";
export type {
  RemoteResourcePackageId,
  RemoteResourcePackageSelection,
} from "./remoteResourcePackages.js";
export type {
  DockerConnectOptions,
  RemoteTarget,
  ServerConnectOptions,
  SSHConnectOptions,
  WSLConnectOptions,
} from "./remoteTarget.js";
export { stripRemoteTargetSecrets } from "./remoteTarget.js";
export { buildSshRemoteHostKey } from "./remoteSshHostKey.js";
export { buildRemoteEnvironmentKey } from "./remoteEnvironmentKey.js";
export type {
  ShortcutChannel,
  ShortcutCommandEntry,
  ShortcutCommandId,
  ParsedShortcutBinding,
} from "./shortcutCommands.js";
export {
  SHORTCUT_COMMANDS,
  getDefaultShortcutBindings,
  isValidShortcutBinding,
  normalizeShortcutKey,
  parseShortcutBinding,
  serializeShortcutBinding,
} from "./shortcutCommands.js";
export {
  NIBI_ENV,
  NIBI_PRODUCT_FLAVOR,
  NIBI_APP_VERSION_ENV,
  NIBI_BUILD_COMMIT_ID_ENV,
  NIBI_WORKSPACE_IDENTITY_ENV,
  RUNTIME_NIBI_DEBUG,
  NIBI_ARMS_RUM_ENDPOINT,
  NIBI_TELEMETRY_REPORT_ENDPOINT,
  NIBI_AUTO_UPDATE_ENABLED,
  mapNibiEnvToArmsRumEnv,
  normalizeNibiEnv,
  normalizeNibiProductFlavor,
} from "./env.js";
export * from "./errors.js";
export * from "./rendererActionTrace.js";
export * from "./validation.js";
export * from "./api.js";
export * from "./nibi-protocol/index.js";
export * from "./account-provider-state.js";
// re-home：旧协议承重面的幸存文件（消费者继续走 barrel，零感知）
export * from "./nibi-protocol-legacy-types.js";
export * from "./nibi-task-types-core.js";
export * from "./task-realtime-core.js";
export * from "./remote-workspace-identity.js";
export * from "./nibi-api-retry-status.js";
export * from "./nibi-network-debug-status.js";
export * from "./nibi-session-visible-content.js";
export * from "./conversation-message-projection-policy.js";
export * from "./conversation-share.js";
export * from "./conversation-share-content.js";
export * from "./conversation-preview-artifacts.js";
export * from "./nibi-session-task-status.js";
export * from "./nibi-session-content-profile.js";
export * from "./nibi-tool-projection-memory.js";
export * from "./nibi-slash-command-help.js";
export * from "./nibiEndpoint.js";
export * from "./nibi-source-headers.js";
export * from "./nibi-agent-policy.js";
export * from "./nibi-media-policy.js";
export * from "./media-preview.js";
export * from "./plugin-display-name.js";
export * from "./nibi-agent-runtime.js";
export * from "./runtimeEnv.js";
// 修复原因：packages/shared 根出口会被 Vite dev / Web / Electron renderer 消费，
// 只直接导出 preinstalled-tools 的纯契约与 Zod 清单，Node 工具链保留在 @nibi/shared/preinstalled-tools，
// 避免经由 ./preinstalled-tools/index.js 间接触达 node:crypto 导致渲染进程启动崩溃；
// 同时避免在未受管 shared 模块内新增额外文件触发 architecture:check 违规。
export {
  NIBI_PREINSTALLED_TOOLS_AVAILABLE_ENV,
  NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL_ENV,
  NIBI_PREINSTALLED_ENTRY_SHIM_ENV,
  preinstalledToolsReleaseSchema,
} from "./preinstalled-tools/contract.js";
export type { PreinstalledToolsRelease } from "./preinstalled-tools/contract.js";
export {
  preinstalledToolEntryEnvActionSchema,
  preinstalledToolEntryEnvSchema,
  preinstalledToolCatalogEntrySchema,
  preinstalledToolArchiveSchema,
  preinstalledToolsCatalogToolSchema,
  preinstalledToolsCatalogFileSchema,
  preinstalledToolViewStateSchema,
  preinstalledToolsViewStateSchema,
  preinstalledToolRemovalResultSchema,
  preinstalledToolDownloadResultSchema,
  preinstalledToolRewriteSchema,
  preinstalledToolRuntimeCheckSchema,
  preinstalledToolResourceSchema,
  preinstalledToolsBuiltinCatalogToolSchema,
  preinstalledToolsBuiltinCatalogSchema,
  preinstalledToolInstallableViewStateSchema,
  preinstalledToolRuntimeCheckResultSchema,
  preinstalledToolInstallResultSchema,
  preinstalledToolInstallFailureSchema,
  preinstalledToolInstallOutcomeSchema,
  preinstalledToolInstallProgressSchema,
  preinstalledToolsCatalogSchemaVersion,
  preinstalledToolEntryFiles,
  preinstalledToolEntryRemovalFiles,
  PREINSTALLED_TOOLS_CATALOG_CHECKSUM_SUFFIX,
  PREINSTALLED_TOOLS_CATALOG_SIGNATURE_SUFFIX,
} from "./preinstalled-tools/catalog.js";
export type {
  PreinstalledToolEntryEnvAction,
  PreinstalledToolEntryEnv,
  PreinstalledToolCatalogEntry,
  PreinstalledToolArchive,
  PreinstalledToolsCatalogTool,
  PreinstalledToolsCatalogFile,
  PreinstalledToolViewState,
  PreinstalledToolsViewState,
  PreinstalledToolRemovalResult,
  PreinstalledToolDownloadResult,
  PreinstalledToolRewrite,
  PreinstalledToolRuntimeCheck,
  PreinstalledToolResource,
  PreinstalledToolsBuiltinCatalogTool,
  PreinstalledToolsBuiltinCatalog,
  PreinstalledToolInstallableViewState,
  PreinstalledToolRuntimeCheckResult,
  PreinstalledToolInstallResult,
  PreinstalledToolInstallFailure,
  PreinstalledToolInstallOutcome,
  PreinstalledToolInstallProgress,
} from "./preinstalled-tools/catalog.js";
export * from "./dynamic-workflow-feature.js";
export * from "./markdown-artifact-images.js";
export * from "./serviceAuthority.js";
export * from "./server-remote.js";
export * from "./source-server/index.js";

export interface ICredentialStore {
  get(key: string): Promise<string | null>;
  set(key: string, value: string): Promise<void>;
  delete(key: string): Promise<void>;
}

export * from "./test-ids-workflow.js";
export * from "./channels.js";
export * from "./storage.js";
export * from "./oauth.js";
export * from "./nibiAuth.js";
export * from "./nibiLicense.js";
export * from "./desktopMenu.js";
export * from "./feedback.js";
export * from "./e2e-test-bridge.js";
export * from "./remoteAppConfig.js";
export * from "./helpAppConfig.js";
export * from "./remoteAssetInstallMode.js";
export * from "./onboardingRecord.js";
export * from "./remoteResourcePackages.js";
export {
  BROWSER_LOCAL_PREVIEW_SCHEME,
  BROWSER_SCREENSHOT_SURFACE_PREPARE_TIMEOUT_MS,
  BROWSER_VIEW_RESTORE_BOOTSTRAP_URL,
  LOCAL_MEDIA_PREVIEW_SCHEME,
  DesktopCommandIds,
  buildLocalMediaPreviewUrl,
  createOpenInEditorRemoteTarget,
} from "./platform.js";
export type {
  ArmsCustomEventPayload,
  ConfigureFinalArmsCustomEventE2ERequest,
  FinalArmsCustomEventE2EEntry,
  FinalArmsCustomEventPayload,
  MobilePluginDiscoveryTelemetry,
  RendererTelemetryEventPayload,
  TelemetryEventPayload,
  TelemetryRendererContext,
} from "./telemetry.js";
export {
  PLUGIN_TELEMETRY_EVENTS,
  mobilePluginDiscoveryTelemetrySchema,
  sanitizePluginTelemetryDetail,
  collectTelemetryRendererContext,
  resolveSafeTelemetryHostname,
  sanitizeTelemetryErrorMessage,
  sanitizeTelemetrySkillName,
  sanitizeTelemetryEventDetail,
} from "./telemetry.js";
export type {
  RedactTelemetryTextOptions,
  TelemetryProviderIdentity,
  TelemetryProviderScope,
} from "./telemetryRedaction.js";
export {
  TELEMETRY_SAFE_BUILTIN_MODEL_IDS,
  TELEMETRY_TEXT_MAX_LENGTH,
  redactTelemetryText,
  redactTelemetryUrl,
  resolveTelemetryModelId,
  resolveTelemetryProviderScope,
  sanitizeTelemetryModelValue,
} from "./telemetryRedaction.js";
export * from "./remoteUsageTelemetry.js";
export * from "./sessionCreateTelemetry.js";
export type { LaunchMarks } from "./launchMarks.js";
export { LAUNCH_MARKS_QUERY_KEY, parseLaunchMarks, serializeLaunchMarks } from "./launchMarks.js";
export type {
  BrowserViewSurfaceScaleMode,
  CancelPendingRemoteConnectionRequest,
  BindRemoteWorkspaceSessionContextRequest,
  BindRemoteWorkspaceSessionContextIpcResult,
  BindRemoteWorkspaceSessionContextResult,
  BrowserTabResidencyState,
  BrowserViewCloseTabNotification,
  BrowserViewCloseTabRequest,
  BrowserViewOperationPayload,
  BrowserViewResidencyReportPayload,
  BrowserViewResidencyTransitionPayload,
  BrowserViewRestoredTabShell,
  BrowserViewRestoreTabsRequest,
  BrowserViewScreenshotSurfacePreparePayload,
  BrowserViewScreenshotSurfaceReadyPayload,
  BrowserViewScreenshotSurfaceReleasePayload,
  BrowserViewViewportChangedPayload,
  ChromeBrowserDataImportError,
  ChromeBrowserDataImportOptions,
  ChromeBrowserDataImportResult,
  ConnectRemoteRequest,
  CreateTempTextAttachmentRequest,
  CreateTempTextAttachmentResult,
  MaterializeWorkflowArtifactFileRequest,
  MaterializeWorkflowArtifactFileResult,
  SaveFileRequest,
  SaveFileResult,
  PrintPageToPdfResult,
  DesktopCloseToTrayCapability,
  DesktopCommandId,
  CuaOsSupport,
  DesktopWindowChromeState,
  DesktopTitleBarTheme,
  DockerContainerInfo,
  EditorInfo,
  ApplicationIconInfo,
  ApplicationIconLocator,
  ApplicationIconRequest,
  BrowserGuestAttachRejectReason,
  BrowserGuestAttachResult,
  BrowserLocalPreviewResolveResult,
  EmbeddedBrowserDataClearResult,
  EmbeddedBrowserOpenUrlRequest,
  EmbeddedBrowserPermissionDeviceOption,
  EmbeddedBrowserPermissionPromptEvent,
  EmbeddedBrowserPermissionResolution,
  EmbeddedBrowserPermissionResolveRequest,
  EmbeddedBrowserPermissionScreenOption,
  EmbeddedBrowserSitePermissionResetRequest,
  EmbeddedBrowserSitePermissionUpdateRequest,
  EmbeddedBrowserSitePermissionsSnapshot,
  IPlatformService,
  OpenInEditorRemoteTarget,
  OpenInEditorOptions,
  PostUpdateReleaseNotesPayload,
  RemoteConnectionRuntimeLog,
  RemoteSessionClosedEvent,
  RemoteSessionReconnectedEvent,
  RemoteServiceSession,
  SSHConfigAliasOption,
  TaskNotificationPayload,
  UpdateCheckResultPayload,
  UpdateStatePayload,
  WSLDistro,
  DesktopZoomState,
  WindowControlsOverlayMetrics,
  WindowControlsOverlayReadyPayload,
  NibiStdioTapDevState,
} from "./platform.js";
export type {
  CuaAccessibilitySettingsResult,
  CuaPermissionKind,
  OpenCuaPermissionOnboardingOptions,
  PrepareCuaHelperPermissionDragResult,
} from "./cuaAccessibilitySettings.js";
export type { NibiTaskCreateResult } from "./nibi-task-types.js";
export * from "./nibi-task-types.js";
export * from "./automation-types.js";
export * from "./background-task-control-merge.js";
export * from "./background-task-controls.js";
export * from "./background-task-notifications.js";
export * from "./background-bash-jobs.js";
export * from "./nibi-agent-model-state.js";
export * from "./task-realtime.js";
export { formatTimestamp, formatLogPrefix } from "./log-format.js";
export * from "./model-provider-types.js";
export * from "./model-provider-family.js";
export * from "./provider-family-connection-selection.js";
export * from "./provider-provisioning.js";
export * from "./custom-model-value.js";
export * from "./model-selection-types.js";
export * from "./model-selection-key.js";
export * from "./model-selection.js";
export * from "./legacy-model-provider-identity.js";
export * from "./official-glm-model-id.js";
export * from "./skills-types.js";
export * from "./skill-sync.js";
export * from "./mcp-sync.js";
export * from "./plugin-sync.js";
export * from "./remote-sync.js";
export * from "./plugin-types.js";
export * from "./subagents-types.js";
export * from "./settings-source.js";
export * from "./settings-errors.js";
export * from "./app-runtime-preferences.js";
export * from "./command-types.js";
export * from "./plugin-marketplaces.js";
export * from "./nibiContentHosts.js";
export * from "./lineChangeStat.js";
export * from "./process-names.js";
export * from "./mcp.js";
export * from "./runtime-tool-runtime.js";
export * from "./git.js";
export * from "./bots.js";
export * from "./assistant-message-parts.js";
export * from "./nibiPersistedMessageMerge.js";
export * from "./assistant-presentation.js";
export * from "./tool-call-summary.js";
export * from "./tool-identity.js";
export * from "./streaming-tool-input-preview.js";
export * from "./tool-plan-adapter.js";
export * from "./permission-request-preview.js";
export * from "./web-remote-control.js";
export * from "#src/web-remote-relay/index.js";

export * from "./web-remote-control-rpc-transport.js";
export * from "./settings-sync.js";
export * from "./uuid.js";
export * from "./usage-stats.js";
export * from "./forceUpdate.js";
export * from "./intranetProbe.js";
export * from "./intranetDefaults.js";
export * from "./hooks.js";
export * from "./memory.js";
export * from "./output-style.js";
export * from "./openrouter-attribution.js";
export * from "./workspaceSessionRestore.js";
export * from "./skill-scan-policy.js";
export * from "./browser-use/index.js";

export {
  parseSubagentMarkdownSelection,
  formatSubagentMarkdownModel,
} from "./subagent-markdown-selection.js";
export * from "./memoryDiagnostics.js";
export * from "./database-startup.js";
export * from "./processResourceTelemetry.js";
export * from "./execution-state.js";

export { bashOutputDisplaySchema } from "./bash-output-display.js";

export * from "./subagent-runtime-config.js";

export * from "./subagent-profile.js";
export { parseAgentProfileFromMarkdown } from "./subagent-profile-parser.js";

export * from "./localTtft.js";
export * from "./pluginStoreOrder.js";
export * from "./clientConfig.js";
export * from "./pluginStoreOrdering.js";
export * from "./marketingTouch.js";
export * from "./session-debug.js";
export {
  isTokenCountKeyName,
  redactDiagnosticLogText,
  redactFeedbackText,
  sanitizeSensitiveLogChunk,
} from "./feedback-privacy/index.js";

export * from "./conversationSelection.js";
export * from "./attachment-source.js";

export * from "./channel-mention.js";

export {
  requestSecuritySensitiveHeaders,
  isRequestSecurityFailure,
} from "./request-security-edition/policy.js";
export * from "./request-security-edition/verification-policy.js";

export * from "./conversation-share-tool-presentation.js";
