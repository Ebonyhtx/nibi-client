// Descriptors & collection (browser-safe)
export { type ServiceDescriptor, createServiceDescriptor } from "./descriptors.js";
// Project sync 的运行时实现依赖 node:crypto / node:fs，只能从 @nibi/services/node 引入。
// 根入口会被 renderer 以 value import 拉进浏览器包；这里只保留类型，避免 Vite
// 把 node:crypto 外部化后整个 renderer 白屏。
export type {
  IProjectSyncService,
  ProjectManifest,
  ProjectSummary,
  PullResult,
  UploadResult,
} from "./project-sync/projectSyncClient.js";
export { ServiceCollection, type ServiceExposurePolicy } from "./collection.js";
export {
  IModelSelectionService,
  IProviderSettingsService,
  type ModelSelectionView,
  type ModelSelectionViewInput,
  type ProviderSettingsProviderView,
  type ProviderSettingsView,
} from "./model-provider/providerFacadeServices.js";
export {
  createAccountRequestAuthService,
  type IAccountRequestAuthService,
  type AccountRequestAuthInput,
  type AccountRequestAuthMaterial,
  type AccountRequestAuthResolver,
} from "./model-provider/accountRequestAuthService.js";
export { IProviderProvisioningTargetService } from "./model-provider/providerProvisioning.js";
export {
  collectServiceMemoryDiagnostics,
  memoryDiagnosticsRegistry,
  registerMemoryDiagnosticsProvider,
} from "./memoryDiagnostics.js";

// Accessor
export type { IServiceAccessor } from "./accessor.js";
export {
  ConversationShareServiceError,
  createUnsupportedConversationShareService,
  IConversationShareService,
} from "./conversation-share/conversationShare.js";
export type {
  ConversationShareSelection,
  ConversationSharePublishProgress,
  ConversationShareImportProgress,
  ImportConversationShareInput,
  ImportConversationShareResult,
  ImportedConversationShare,
  ConversationShareServiceErrorKind,
  ConversationShareFailureIssue,
  ConversationShareFailureIssueCode,
  ConversationSharePreflightInput,
  ConversationSharePreflightResult,
  ConversationShareAllowedArtifact,
  ConversationShareTurnPreflightResult,
  PublishTextConversationInput,
} from "./conversation-share/conversationShare.js";
// Conversation share 的具体实现依赖 Node 文件系统，只能从 @nibi/services/node 引入；
// 根入口必须保持 browser-safe，避免 renderer 解析到 node:* 模块。
export {
  createConversationTelemetryService,
  type ConversationTelemetryWorkspaceTarget,
  type IConversationTelemetryService,
} from "./conversation-telemetry/conversationTelemetry.js";

// File service — IFileService is both a type (interface) and value (descriptor)
export { IFileService } from "./file/file.js";
export { IMediaPreviewService } from "./media-preview/mediaPreview.js";
export { ICloudContentService } from "#src/cloud-content/cloudContent.js";
export { IMarketingTouchService } from "#src/marketing-touch/marketingTouch.js";
export type { MediaPreviewPreparation } from "./media-preview/mediaPreview.js";

// Git service — IGitService is both a type (interface) and value (descriptor)
export { IGitService } from "./git/git.js";
export { IGitCheckpointService } from "./git/gitCheckpoint.js";
export {
  IManagedWorktreeService,
  type ManagedWorktreeGroup,
  type ManagedWorktreeWorkspace,
  type StartManagedWorktreeCreationResult,
} from "./managed-worktree-tasks/contract.js";

// System service — ISystemService is both a type (interface) and value (descriptor)
export { ISystemService } from "./system/system.js";

// Terminal service — ITerminalService is both a type (interface) and value (descriptor)
export { createConnectionScopedTerminalService, ITerminalService } from "./terminal/terminal.js";

// Setting service — ISettingService is both a type (interface) and value (descriptor)
export { ISettingService } from "./setting/setting.js";

// Credential service — ICredentialService is both a type (interface) and value (descriptor)
export { ICredentialService } from "./credential/credential.js";
export { ISourceServerWorkspaceService } from "./source-server-workspace/sourceServerWorkspace.js";
export {
  ISourceServerManagementService,
  type UpdateConnectionProfileInput,
} from "./source-server-management/sourceServerManagement.js";

// Broadcast service — IBroadcastService is both a type (interface) and value (descriptor)
export { IBroadcastService } from "./broadcast/broadcast.js";

// Onboarding 完成记录服务（本地持久化，后续上传服务器）
export { IOnboardingRecordService } from "./onboarding/onboardingRecord.js";
export type {
  CreateOnboardingRecordServiceOptions,
  OnboardingRecordServiceFactory,
} from "./onboarding/onboardingRecord.js";
// 这里只能导出 descriptor 和类型。根 index 会被 renderer 经 value import 拉进浏览器包，
// 若 value 导出 createOnboardingRecordService，会连带 fs/atomicFileUtils → @nibi/shared/node →
// node:timers/promises 整条 Node 链进浏览器，模块加载直接抛错导致整个应用黑屏。
// 工厂函数由 host 侧（node.ts）与测试从实现文件路径直接导入，与 createSettingService 同惯例。
export type {
  BroadcastClaimAcquireResult,
  BroadcastClaimLease,
  BroadcastMessage,
} from "./broadcast/broadcast.js";

// Nibi task wrapper service — task 列表/置顶/归档等 app 侧包装状态入口。
export { INibiTaskService } from "./session/nibiTaskService.js";
export type {
  NibiArchivedTaskDeletionOutcome,
  NibiArchivedTaskDeletionPreview,
  NibiArchivedTaskDeletionResult,
  NibiRetainedArtifactRef,
  NibiTaskDeletionBlockReason,
  NibiTitledSessionRef,
  NibiModelTrajectory,
  NibiModelTrajectoryCallSource,
  NibiModelTrajectoryCallSourceKind,
  NibiModelTrajectoryContentPart,
  NibiModelTrajectoryMessage,
  NibiModelTrajectoryRecord,
  NibiModelTrajectoryUsage,
  NibiTaskListKind,
  NibiTaskListQuery,
  NibiTaskListResult,
  NibiTaskListSortBy,
  NibiTaskListWorkspaceScope,
  NibiTaskReadyOutcome,
} from "./session/nibiTaskService.js";
export type { NibiTaskListItem } from "./session/nibiTaskListTypes.js";

export { IWindowControllerService } from "./window-controller/windowController.js";
export {
  AppControlError,
  IAppControlNavigationService,
  APP_CONTROL_METHODS,
  APP_CONTROL_METHOD_NAMES,
} from "./app-control/contract.js";
export type {
  AppControlErrorCode,
  AppControlHostReply,
  AppControlListProjectsResult,
  AppControlMutationResult,
  AppControlOpenSessionEvent,
  AppControlOpenSessionResult,
  AppControlOpenSessionSettlement,
  AppControlProjectEntry,
  AppControlProjectRef,
  AppControlRequestEnvelope,
  AppControlScope,
  AppControlSearchScope,
  AppControlUnavailableSource,
  IAppControlReverseRpc,
} from "./app-control/contract.js";
export {
  IWindowProjectService,
  IWindowRemoteProjectService,
  IWindowProjectChangesService,
  type WindowProjectDirectoryServices,
} from "#src/window-project-directory/contract.js";
export { createWindowProjectChangesService } from "#src/window-project-directory/index.js";
export type {
  WindowHostControllerFrame,
  WindowHostControllerMutation,
  WindowHostControllerTaskListItem,
  WindowHostControllerTaskListResult,
  WindowHostTaskUnreadSignal,
} from "./window-controller/windowController.js";

// Nibi agent service — INibiAgentService is both a type (interface) and value (descriptor)
export {
  INibiAgentService,
  type NibiAgentLocalRuntimeChildProcesses,
  NIBI_AGENT_RUNTIME_UNAVAILABLE_CODE,
} from "./nibi-agent/nibiAgent.js";
export {
  isNibiAgentMcpStatusModeUnsupportedError,
  isNibiAgentSessionDataUnsupportedError,
  NIBI_AGENT_MCP_STATUS_MODE_UNSUPPORTED_ERROR_CODE,
  NIBI_AGENT_SESSION_DATA_UNSUPPORTED_ERROR_CODE,
  NibiAgentMcpStatusModeUnsupportedError,
  NibiAgentSessionDataUnsupportedError,
} from "./nibi-agent/nibiAgentErrors.js";
export {
  createNibiAgentConnectionScope,
  readTrustedNibiAgentV4Connection,
} from "./nibi-agent/nibiAgentConnectionScope.js";
export type {
  NibiAgentConnectionScope,
  NibiAgentV4ClientMode,
  NibiAgentV4ConnectionContext,
} from "./nibi-agent/nibiAgentConnectionScope.js";
export type {
  NibiAgentAttachmentBeginParams,
  NibiAgentAttachmentChunkParams,
  NibiAgentAttachmentTerminalParams,
  NibiAgentCreateSessionParams,
  NibiAgentCuaPermissionObservation,
  NibiAgentInitializeResult,
  NibiAgentStorageStartupSnapshot,
  NibiAgentRuntimeExitedEvent,
  NibiAgentRuntimeLifecycleEvent,
  NibiAgentRuntimePolicy,
  NibiAgentReadSessionParams,
  NibiAgentRespondProviderRuntimeHeadersParams,
  NibiAgentResumeSessionParams,
  NibiAgentRunAutomationNowResult,
  NibiAgentSavedWorkflowTarget,
  NibiAgentSendPromptParams,
  NibiAgentServiceEvent,
  NibiAgentSessionDataParams,
  NibiAgentSessionDataPurgeParams,
  NibiAgentSessionSubscribeParams,
  NibiAgentSessionTarget,
  NibiAgentSetModeParams,
  NibiAgentSetModelParams,
  NibiAgentSetThoughtLevelParams,
  NibiAgentWorkspaceTarget,
} from "./nibi-agent/nibiAgent.js";

// Nibi session service — app-facing session facade without Nibi Agent naming.
export { INibiSessionService } from "./nibi-session/nibiSession.js";
export type {
  NibiSessionCreateParams,
  NibiSessionEventsParams,
  NibiSessionInitializeResult,
  NibiSessionListParams,
  NibiSessionMessagesParams,
  NibiSessionReadParams,
  NibiSessionResumeParams,
  NibiSessionServiceEvent,
  NibiSessionSetModeParams,
  NibiSessionSetModelParams,
  NibiSessionSetThoughtLevelParams,
  NibiSessionSubscribeParams,
  NibiTaskTarget,
  NibiSessionWorkspaceTarget,
} from "./nibi-session/nibiSession.js";

// Bots service — IBotsService is both a type (interface) and value (descriptor).
export { IBotsService } from "./bots/bots.js";
export type {
  BotRemoteWorkspaceResolver,
  BotRemoteWorkspaceResolution,
  BotBindCodeResult,
  BotCreateBindCodeParams,
  BotListWorkspaceRefsParams,
  BotSaveBotParams,
  BotStorageIssue,
  BotTestResult,
} from "./bots/bots.js";

// Hooks service — IHooksService is both a type (interface) and value (descriptor).
export { IHooksService } from "./hooks/hooks.js";

// Memory service — IMemoryService is both a type (interface) and value (descriptor).
export {
  IMemoryService,
  PROJECT_MEMORY_FILE_CHANGED_ERROR_CODE,
  PROJECT_MEMORY_PREVIEW_LIMIT_EXCEEDED_ERROR_CODE,
} from "./memory/memory.js";
export type { ProjectMemoryFileSummary, ProjectMemoryWorkspaceSummary } from "./memory/memory.js";

// OutputStyle service — IOutputStyleService is both a type (interface) and value (descriptor).
export { IOutputStyleService } from "./output-style/outputStyle.js";
export type { SessionRealtimePort } from "./session/sessionRealtimePort.js";

// FileWatcher service — IFileWatcherService is both a type (interface) and value (descriptor)
export {
  createConnectionScopedFileWatcherService,
  IFileWatcherService,
} from "./fileWatcher/fileWatcher.js";

// OAuth service — IOAuthService is both a type (interface) and value (descriptor)
export { IOAuthService, type NibiMembershipStatus } from "./oauth/oauth.js";
export {
  NIBI_AUTH_ORIGIN,
  NIBI_OIDC_CLIENT_ID,
  NIBI_OIDC_PROJECT_ID,
  NIBI_OIDC_SCOPE,
  NIBI_OAUTH_PROVIDER_CONFIG,
} from "./oauth/providers/nibiProviderConfig.js";

// Node-only 模块（NibiProviderAdapter / license 验签与刷新）刻意不从浏览器入口导出：
// renderer 会整体打包 `@nibi/services`，它们的 `node:crypto` 会在页面加载时炸掉白屏。
// Node 侧请从 `@nibi/services/node` 或具体模块路径引入。

// UsageStats service — IUsageStatsService is both a type (interface) and value (descriptor)
export { IUsageStatsService } from "./usage-stats/usageStats.js";

// Storage（资源管理器「存储」tab）：数据类型在 @nibi/shared；这里只导出服务接口与卷分组纯函数
// StorageRootSpec 随契约再导出：desktop 的 Worker 协议按 contract.ts 的口径只从 services 入口取类型。
export type { IStorageService, StorageRootSpec } from "./storage/contract.js";

export {
  IClientScenesService,
  type ClientSceneConfig,
  type ClientSceneItem,
  type ClientSceneOption,
  type ClientSceneResponseBody,
  type ClientScenesResponse,
} from "./client-scenes/clientScenes.js";
export { isValidCronExpr } from "./session/automationCronValidation.js";
// Skills service — ISkillsService is both a type (interface) and value (descriptor)
export { ISkillsService } from "./skills/skills.js";
export { ISkillSyncService } from "./skill-sync/skillSync.js";
// 数据同步分类服务形状（B1 技能单类试点）
export type { IDataSyncCategoryService, ISkillDataSyncMethods } from "./data-sync/contract.js";
// 旧远端 Agent 缺少数据同步方法时的统一能力门禁（浏览器安全）。
export {
  DATA_SYNC_REMOTE_AGENT_CAPABILITY_UNVERIFIED_ERROR_CODE,
  DATA_SYNC_REMOTE_AGENT_OUTDATED_ERROR_CODE,
  DataSyncRemoteAgentCapabilityUnverifiedError,
  DataSyncRemoteAgentOutdatedError,
  createDataSyncCapabilityGatedService,
  isDataSyncMethodMissingError,
  isDataSyncRemoteAgentCapabilityError,
  isDataSyncRemoteAgentOutdatedError,
} from "./data-sync/capabilityGate.js";
export { IMcpSyncService } from "./mcp-sync/mcpSync.js";
export { IPluginSyncService } from "./plugin-sync/pluginSync.js";
export {
  ICuaPermissionService,
  type CuaPermissionState,
  type CuaPermissionRestartOptions,
  type CuaPermissionStatus,
  type CuaPermissionStatusQueryOptions,
  type CuaPermissionStatusResult,
  type CuaPermissionStatusUnavailable,
  isCuaPermissionStatusAvailable,
} from "./cua-permission-broker/cuaPermissionService.js";
export {
  ICuaPipSessionService,
  type CuaPipSessionService,
} from "./cua-permission-broker/cuaPipSession.js";

// Plugins service — IPluginsService is both a type (interface) and value (descriptor)
export { IPluginsService } from "./plugins/plugins.js";
// 设置页插件管理薄服务（UI 平台能力面不再直触 nibiAgentService）
export {
  IPluginManagementService,
  withPluginTelemetry,
  type NibiPluginNotificationEvent,
  type NibiPluginUiOpenViewEvent,
} from "./plugins/pluginManagement.js";

// Subagents service — ISubagentsService is both a type (interface) and value (descriptor)
export { ISubagentsService } from "./subagents/subagents.js";

// Commands service — ICommandsService is both a type (interface) and value (descriptor)
export { ICommandsService } from "./commands/commands.js";

export {
  ISettingsSyncService,
  SETTINGS_SYNC_USER_AGENTS_FILE_MAX_BYTES,
  type SettingsSyncUserAgentsFile,
  type SettingsSyncUserAgentsFileWriteResult,
} from "./settings-sync/settingsSync.js";

export { IFeedbackService } from "./feedback/feedback.js";
export type { FeedbackUploadProgress } from "./feedback/feedback.js";
export { IPromptAttachmentTransferService } from "./prompt-attachment-transfer/promptAttachmentTransfer.js";
export type {
  PromptAttachmentStageParams,
  PromptAttachmentStageResult,
  PromptAttachmentTransferPhase,
  PromptAttachmentTransferProgress,
} from "./prompt-attachment-transfer/promptAttachmentTransfer.js";
export type {
  CreateFeedbackTicketInput,
  FeedbackAttachment,
  FeedbackAttachmentKind,
  FeedbackComment,
  FeedbackDeviceInfo,
  FeedbackListQuery,
  FeedbackListResult,
  FeedbackReporter,
  FeedbackTicketDetail,
  FeedbackTicketFramework,
  FeedbackTicketModule,
  FeedbackTicketSeverity,
  FeedbackTicketStatus,
  FeedbackTicketSummary,
  FeedbackTicketType,
} from "@nibi/shared";

export { IProjectService, LEGACY_SINGLE_ROOT_PROJECT_PREFIX } from "#src/project/contract.js";
export type {
  ProjectTree,
  ProjectTask,
  ProjectTaskRef,
  VirtualProject,
  ProjectRoot,
  SaveProjectInput,
  ProjectDirectories,
} from "#src/project/contract.js";
export type {
  ProjectDataMeasureDetail,
  ProjectDataPort,
  ProjectDataPurgeDetail,
  ProjectDataSession,
  ProjectDataSupport,
} from "#src/project/data/contract.js";

export { IRemoteProjectService } from "#src/remote-projects/contract.js";
export type {
  RemoteProjectHost,
  RemoteProjectEntry,
  RemoteProjectCache,
  RemoteProjectDirectory,
} from "#src/remote-projects/contract.js";

export { readProjectCatalog, projectSelectionId } from "#src/project-catalog/index.js";
export type { ProjectCatalogPort, ProjectCatalogSnapshot } from "#src/project-catalog/contract.js";

// 插件 UI 桥：描述符、参数类型与工厂；App-Provided Tools 另有独立描述符。
export {
  createPluginUiBridgeService,
  createPluginUiAppToolsService,
  createPluginUiSamplingService,
  IPluginUiSamplingService,
  type PluginUiSamplingParams,
  type PluginUiCancelSamplingParams,
  PluginUiBridgeError,
  IPluginUiAppToolsService,
  type PluginUiAppToolInstanceParams,
  type PluginUiAppToolCallParams,
  type PluginUiAppToolAcceptedResult,
  type PluginUiRegisterAppToolsParams,
  type PluginUiRegisterAppToolsResult,
  type PluginUiResolveAppToolCallParams,
} from "./plugin-ui-bridge/index.js";
export {
  IPluginUiBridgeService,
  type PluginUiCallToolParams,
  type PluginUiCallToolResult,
  type PluginUiPrepareSandboxParams,
  type PluginUiReadResourceParams,
  type PluginUiReadResourceResult,
  type PluginUiPluginScope,
  type PluginUiListResourcesParams,
  type PluginUiListResourcesResult,
  type PluginUiListResourceTemplatesResult,
  type PluginUiResourceSubscriptionParams,
  type PluginUiSurfaceEntry,
  type PluginUiWorkspaceTarget,
  type PluginProjectSyncRequest,
  type PluginUiProjectSyncParams,
  type PluginProjectSyncResult,
} from "./plugin-ui-bridge/contract.js";
export { IClientConfigService } from "./client-config/clientConfig.js";

export { IGenUiService } from "./gen-ui/contract.js";
export type { GenUiPrepareParams } from "./gen-ui/contract.js";

export { ITaskGroupService } from "#src/task-groups/contract.js";
export type {
  TaskGroup,
  TaskGroupColor,
  TaskGroupStructure,
  GroupTaskRef,
  GroupNode,
  MoveGroupNode,
} from "#src/task-groups/contract.js";
