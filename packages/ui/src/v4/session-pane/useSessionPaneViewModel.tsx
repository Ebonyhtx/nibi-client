import type { ModelSelectionView } from "@nibi/provider";
import type { Locale } from "@nibi/shared";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { useIsOfficeMode } from "@/hooks/useInterfaceMode.js";
import type { useSettings } from "@/hooks/useSettingService.js";
import type { IntlInstance } from "@/i18n/IntlProvider.js";
import { DEFAULT_CODE_PREVIEW_SETTINGS } from "@/lib/codePreviewSettings.js";
import { useSelectionCommentSupport } from "@/selection-comment/index.js";
import { WorkspaceMcpTrustPendingBanner } from "@/settings/workspaceMcpTrust/index.js";
import { useNibiStoreWithDefault } from "@/store/StoreProvider.js";
import type { useAgentRuntimeExitNotice } from "@/v4/AgentRuntimeExitBanner.js";
import type { ComposerScope, V4ComposerDraft } from "@/v4/composer/composerDraftStore.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import type { DraftConfigControl, DraftConfigState } from "@/v4/composer/useDraftConfigControl.js";
import { projectPendingGuideQueue } from "@/v4/pendingGuideProjection.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import type { useConversationProjection } from "@/v4/useConversationProjection.js";
import type { V4ConversationContextValue } from "@/v4/V4ConversationContext.js";
import {
  buildSessionBottomDock,
  buildSessionStatusCapsules,
  useTimelineEmptyState,
  useTimelineHeaderSlot,
} from "./SessionPaneViews.js";
import {
  EMPTY_TIMELINE_PENDING_GUIDES,
  EMPTY_TIMELINE_ROWS,
  type SessionPaneProps,
} from "./types.js";
import type { useComposerEditController } from "./useComposerEditController.js";
import type { useConversationSharePublish } from "./useConversationSharePublish.js";
import type { useDraftAndModelLifecycle } from "./useDraftAndModelLifecycle.js";
import type { useQueueItemOperations } from "./useQueueItemOperations.js";
import type { useSelectionSideAndSlashCommands } from "./useSelectionSideAndSlashCommands.js";
import type { useSendAndSlashFlow } from "./useSendAndSlashFlow.js";
import type { useSessionPaneEffects } from "./useSessionPaneEffects.js";
import { useSessionRowContext } from "./useSessionRowContext.js";
import type { useTimelineAndFileActions } from "./useTimelineAndFileActions.js";
import type { useWorkflowPaneModel } from "./useWorkflowPaneModel.js";

export interface UseSessionPaneViewModelOptions {
  props: SessionPaneProps;
  workspaceKey: string;
  readOnly: boolean;
  runtimeReady: boolean;
  selectionSideChat: boolean;
  isMobileTextInputViewport: boolean;
  lease: SessionLease | null;
  sessionLeaseReady: boolean;
  state: ReturnType<typeof useConversationProjection>;
  snapshot: ConversationSnapshot | null;
  composerSubmissionReady: boolean;
  sharedSettings: ReturnType<typeof useSettings>["settings"];
  intl: IntlInstance;
  locale: Locale;
  remoteAvailable: boolean;
  effects: ReturnType<typeof useSessionPaneEffects>;
  draftLifecycle: ReturnType<typeof useDraftAndModelLifecycle>;
  composerEditCtrl: ReturnType<typeof useComposerEditController>;
  queueOps: ReturnType<typeof useQueueItemOperations>;
  sendAndSlash: ReturnType<typeof useSendAndSlashFlow>;
  timelineAndFileActions: ReturnType<typeof useTimelineAndFileActions>;
  selectionSideAndSlash: ReturnType<typeof useSelectionSideAndSlashCommands>;
  workflowModel: ReturnType<typeof useWorkflowPaneModel>;
  sharePublishState: ReturnType<typeof useConversationSharePublish>;
  draftConfig: DraftConfigState;
  composerDraft: V4ComposerDraft;
  newTaskComposerScope: ComposerScope;
  replaceComposerDraft: DraftConfigControl["replaceComposerDraft"];
  updateComposerContent: DraftConfigControl["updateComposerContent"];
  createSubmissionFromComposer: () => ComposerSubmissionConfig | null;
  resolveInitialDraftConfig: DraftConfigControl["resolveInitialDraftConfig"];
  modelSelectionView: ModelSelectionView | null;
  modelSelectionRead: DraftConfigControl["modelSelectionRead"];
  workspaceHomePath: string | undefined;
  attachmentPut: V4ConversationContextValue["attachmentPut"];
  attachmentRead: V4ConversationContextValue["attachmentRead"];
  attachmentReadRange: V4ConversationContextValue["attachmentReadRange"];
  onRuntimeRestart: V4ConversationContextValue["onRuntimeRestart"];
  onRuntimeLifecycle: V4ConversationContextValue["onRuntimeLifecycle"];
  runtimeExitNotice: ReturnType<typeof useAgentRuntimeExitNotice>;
}

/**
 * 会话窗口的视图模型：由各编排 hook 的结果派生行渲染上下文、状态胶囊、底部 dock
 * 与时间线 slot。只做派生与装配，不持有自己的业务状态。
 */
export function useSessionPaneViewModel(options: UseSessionPaneViewModelOptions) {
  const {
    props,
    workspaceKey,
    readOnly,
    runtimeReady,
    selectionSideChat,
    isMobileTextInputViewport,
    lease,
    sessionLeaseReady,
    state,
    snapshot,
    composerSubmissionReady,
    sharedSettings,
    intl,
    locale,
    remoteAvailable,
    effects,
    draftLifecycle,
    composerEditCtrl,
    queueOps,
    sendAndSlash,
    timelineAndFileActions,
    selectionSideAndSlash,
    workflowModel,
    sharePublishState,
    draftConfig,
    composerDraft,
    newTaskComposerScope,
    replaceComposerDraft,
    updateComposerContent,
    createSubmissionFromComposer,
    resolveInitialDraftConfig,
    modelSelectionView,
    modelSelectionRead,
    workspaceHomePath,
    attachmentPut,
    attachmentRead,
    attachmentReadRange,
    onRuntimeRestart,
    onRuntimeLifecycle,
    runtimeExitNotice,
  } = options;
  const {
    sessionId,
    rootSessionId,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    isDesktop = false,
    compactForRemoteControl = false,
    focused = true,
    provider,
    allowWorkspaceFileRewind = false,
    telemetryVisible = true,
    draftComposerHeader,
    gitSummary,
    gitDirtyFileCount,
    gitWorktreeReviewSourceId,
    gitWorktreeChangeSummary,
    activeTaskChangeSummary,
    onRefreshGit,
    onOpenGitReview,
    onOpenBrowserUrl,
    onOpenAutomationsMain,
    onOpenCodeViewer,
    onOpenFileLink,
    onOpenBackgroundBash,
    onOpenSubagentSession,
    onOpenSubagentDirectory,
    onOpenWorkflowRun,
    onOpenWorkflowRunDirectory,
  } = props;

  // 注入模式对齐 PermissionDialog：theme/codePreviewSettings 在宿主取 store，
  // 经稳定引用的 rowContext 下发给 memo 行组件（MessageResponse/ToolCallBlocks）。
  const theme = useNibiStoreWithDefault((s) => s.theme, "system");
  const codePreviewSettings = useNibiStoreWithDefault(
    (s) => s.codePreviewSettings,
    DEFAULT_CODE_PREVIEW_SETTINGS,
  );
  // 子智能体详情的会话内容仍只读；文件撤销恢复的是 workspace，必须作为独立能力判断。
  // 内核在回合运行中或有待答交互时撤掉 `canRewindFiles`，与 lock 的触发条件一致；
  // NIBI 协议没有上游 `availability.rewindFiles`，这里从同一份投影事实派生。
  const fileRewindLocked =
    snapshot?.control.phase === "running" || (snapshot?.pendingInteractions.length ?? 0) > 0;
  const fileRewindAllowedByPane = !readOnly || allowWorkspaceFileRewind;
  const workspaceFileRewindEnabled = fileRewindAllowedByPane && !fileRewindLocked;
  // 锁定提示只给“锁一解除就能撤销”的场景；只读 pane、运行时未就绪时不提示
  // （docs/ui/task-file-change-summary.md）。
  const fileRewindLockedHint = runtimeReady && fileRewindAllowedByPane && fileRewindLocked;
  // editUserQuery 已由 command 层防御 latest real user query，并在 running
  // 提交时先 stop barrier 再 rewind/rerun；UI 不应再用 completed gate 把入口整轮隐藏。
  const editActionsEnabled = runtimeReady && !readOnly && !selectionSideChat && Boolean(sessionId);
  // retry 的产品裁决属于行级权威投影。这里仅提供命令能力，入口是否展示
  // 完全读取 row.actions.canRetry，禁止再用 pane phase 形成第二套 guard。
  const retryActionsEnabled = runtimeReady && !readOnly && !selectionSideChat && Boolean(sessionId);

  const rowContext = useSessionRowContext({
    props,
    readOnly,
    runtimeReady,
    compactForRemoteControl,
    workspaceHomePath,
    modelSelectionView,
    snapshot,
    theme,
    codePreviewSettings,
    composerEditingUserQueryRowId: composerEditCtrl.composerEditingUserQueryRowId,
    handleFocusComposerEdit: composerEditCtrl.handleFocusComposerEdit,
    messageStreamShowReasoning: sharedSettings?.messageStreamShowReasoning ?? true,
    messageStreamShowTodos: sharedSettings?.messageStreamShowTodos ?? false,
    toolGroupingExploreEnabled: sharedSettings?.toolGroupingExploreEnabled ?? true,
    toolGroupingTerminalEnabled: sharedSettings?.toolGroupingTerminalEnabled ?? true,
    toolGroupingChangesEnabled: sharedSettings?.toolGroupingChangesEnabled ?? false,
    assistantPreviewPptxAutoOpenTarget: effects.assistantPreviewPptxAutoOpenTarget,
    handleAutoOpenAssistantPptx: effects.handleAutoOpenAssistantPptx,
    workspaceFileRewindEnabled,
    fileRewindLockedHint,
    attachmentRead,
    attachmentReadRange,
    workflowModel,
    timelineAndFileActions,
  });

  const isDraft = sessionId === null;
  // subscribe ACK 会先把 store 置 live，initial snapshot 稍后才到；只看
  // status 会在无投影窗口提前启用编辑器。正式 session 必须等首个 snapshot 才可输入。
  const connecting =
    sessionId !== null &&
    (snapshot === null || (state.status === "connecting" && !snapshot.runtimeInitialization));
  const queueEditActiveForCurrentComposer =
    queueOps.queueEditOperation?.sessionId === sessionId &&
    queueOps.queueEditOperation.workspaceKey === workspaceKey;
  // 旧路径在 delete/restore 期间禁用 composer；新路径的 composer 正是编辑主体，必须可用。
  const queueEditComposerDisabled =
    queueEditActiveForCurrentComposer && queueOps.queueEditOperation?.mode === "restore";
  // 滚动恢复必须使用与 sessionId 匹配的 lease projection。切换 session 的 render 与
  // passive effect 不在同一时刻，旧 lease 的 rows 若提前交给 timeline，会让新记忆按旧
  // 内容高度 clamp，后续目标 rows 到达时也无法区分这次临时落点。
  const timelineSnapshot =
    !isDraft && (lease === null || sessionLeaseReady) && snapshot?.sessionId === sessionId
      ? snapshot
      : null;
  const initialDraftConfigForDiagnostics = isDraft ? resolveInitialDraftConfig() : undefined;
  // 状态区已改为输入框上方的胶囊行；旧的右上角面板变体（panel/mini/auto）与其专属
  // 布局裁决（inline 偏移、分区折叠状态）一并退役，胶囊行自身管理展开身份。
  const isOfficeMode = useIsOfficeMode();
  const selectionCommentSupported = useSelectionCommentSupport(
    workspacePath,
    workspaceIdentity,
    Boolean(sessionId) && !readOnly && !selectionSideChat && !isMobileTextInputViewport,
  );
  // 四类状态胶囊（Goal → Todo → Git → Activity）：随输入框上方状态行挂载；只读会话没有
  // 输入区，仍单独挂一条状态行，goal/target 不因输入边界而消失。
  const statusCapsules = buildSessionStatusCapsules({
    isDraft,
    selectionSideChat,
    readOnly,
    compactForRemoteControl,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    sessionId,
    rootSessionId,
    snapshot,
    fileChangesContext: rowContext,
    subagents: effects.subagents,
    gitSummary,
    gitDirtyFileCount,
    gitWorktreeReviewSourceId,
    gitWorktreeChangeSummary,
    activeTaskChangeSummary,
    onRefreshGit,
    onOpenGitReview,
    onOpenBackgroundBash,
    onOpenSubagentSession,
    onOpenSubagentDirectory,
    onOpenWorkflowRun,
    onOpenWorkflowRunDirectory,
    composerEditCtrl,
    timelineAndFileActions,
    workflowModel,
  });
  const conversationBottomDock = buildSessionBottomDock({
    readOnly,
    isDraft,
    isDesktop,
    isOfficeMode,
    proactiveSuggestionsEnabled: sharedSettings?.proactiveSuggestionsEnabled === true,
    compactForRemoteControl,
    isFloatingPresentation: effects.isFloatingPresentation,
    focused,
    connecting,
    runtimeReady,
    composerSubmissionReady,
    queueEditComposerDisabled,
    queueEditActiveForCurrentComposer,
    selectionSideChat,
    selectionCommentSupported,
    conversationTelemetryForegroundEnabled: effects.conversationTelemetryForegroundEnabled,
    telemetryVisible,
    sessionId,
    effectiveSessionId: draftLifecycle.effectiveSessionId,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    provider,
    snapshot,
    draftConfig,
    composerDraft,
    newTaskComposerScope,
    replaceComposerDraft,
    updateComposerContent,
    createSubmissionFromComposer,
    draftComposerHeader,
    floatingTurnRunning: effects.floatingTurnRunning,
    floatingLatestTurnSummary: effects.floatingLatestTurnSummary,
    blockingInteractionId: effects.blockingInteractionId,
    composerTextInsertRequest: effects.composerTextInsertRequest,
    handleExternalTextInsertApplied: effects.handleExternalTextInsertApplied,
    modelSelectionView,
    modelSelectionRead,
    attachmentPut,
    onRuntimeRestart,
    onRuntimeLifecycle,
    handleDropTargetControllerChange: effects.handleDropTargetControllerChange,
    onOpenCodeViewer,
    onOpenAutomationsMain,
    handleMobilePlanInteractionAccepted: effects.handleMobilePlanInteractionAccepted,
    runtimeExitNotice,
    draftLifecycle,
    composerEditCtrl,
    queueOps,
    sendAndSlash,
    timelineAndFileActions,
    selectionSideAndSlash,
    statusCapsules,
    mcpTrustBanner: (
      <WorkspaceMcpTrustPendingBanner
        workspacePath={workspacePath}
        workspaceIdentity={workspaceIdentity}
      />
    ),
  });
  // 导入的分享对话：读取落盘的公开 rows 用于会话顶部的只读块。
  // 分享页可能过期或未上线，所以只读本地副本，不回源。
  // 只读块是增强，读不到就不渲染，不打断会话。
  // normalizeConversationShareMarkdown 在 artifactNames 里找不到匹配名字时，会把正文里的
  // 文件引用替换成空字符串（直接删掉）。不接这份映射，只读块里的文件引用会静默消失。
  // 分享块是异步挂载的；请求保留到目标 task 与本地副本都就绪，再在布局稳定后消费。
  // 持久化的是规范 /cn/share/ 路径；展示/打开时才按界面语言本地化。
  const timelineHeaderSlot = useTimelineHeaderSlot({
    importedShare: sharePublishState.importedShare,
    importedShareArtifactNames: sharePublishState.importedShareArtifactNames,
    importedShareArtifactWorkspaceRelativePaths:
      sharePublishState.importedShareArtifactWorkspaceRelativePaths,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    locale,
    theme,
    codePreviewSettings,
    onOpenBrowserUrl,
    onOpenImportedShareUrl: sharePublishState.handleOpenImportedShareUrl,
    onOpenFileLink,
    onOpenCodeViewer,
  });
  const timelineEmptyState = useTimelineEmptyState({
    remoteAvailable,
    isDraft,
    worktreeHandoffPending: effects.worktreeHandoffPending,
    compactForRemoteControl,
    intl,
  });
  const pendingGuideProjection = snapshot ? projectPendingGuideQueue(snapshot.queue) : null;
  const timelineRows = timelineSnapshot?.rows.window ?? EMPTY_TIMELINE_ROWS;
  const timelinePendingGuides =
    (timelineSnapshot ? pendingGuideProjection?.pendingGuides : undefined) ??
    EMPTY_TIMELINE_PENDING_GUIDES;

  return {
    rowContext,
    isDraft,
    editActionsEnabled,
    retryActionsEnabled,
    initialDraftConfigForDiagnostics,
    selectionCommentSupported,
    timelineSnapshot,
    statusCapsules,
    conversationBottomDock,
    timelineHeaderSlot,
    timelineEmptyState,
    timelineRows,
    timelinePendingGuides,
  };
}
