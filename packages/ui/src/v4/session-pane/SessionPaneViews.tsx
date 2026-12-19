import { lazy, Suspense, useEffect, useMemo, useState, type ReactNode } from "react";
import type { ModelSelectionView } from "@nibi/provider";
import type { NibiProvider } from "@nibi/shared";
import type { Locale } from "@nibi/shared";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { TID_CHAT_EMPTY } from "@nibi/shared/test-ids";
const ConversationSharePopover = lazy(() =>
  import("@/conversation-share-interaction/ConversationSharePopover.js").then((module) => ({
    default: module.ConversationSharePopover,
  })),
);
const ConversationSharePreflightStatus = lazy(() =>
  import("@/conversation-share-interaction/ConversationSharePreflightStatus.js").then((module) => ({
    default: module.ConversationSharePreflightStatus,
  })),
);
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import type { CodePreviewSettings } from "@/lib/codePreviewSettings.js";
import type { Theme } from "@/useTheme.js";
import type { IntlInstance } from "@/i18n/IntlProvider.js";
import { ManagedWorktreeHandoffNotice } from "@/managed-worktrees/index.js";
import { DEFAULT_CONVERSATION_SHARE_ACCESS_MODE } from "@/store/conversationShareSelectionStore.js";
import {
  AgentRuntimeExitBanner,
  type useAgentRuntimeExitNotice,
} from "@/v4/AgentRuntimeExitBanner.js";
import { composerScopeKey, type V4ComposerDraft } from "@/v4/composer/composerDraftStore.js";
import type { ComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import type { ConversationDropTargetController } from "@/v4/composer/conversationDropTarget.js";
import type { DraftConfigControl, DraftConfigState } from "@/v4/composer/useDraftConfigControl.js";
import { ConversationBottomDockTransition } from "@/v4/ConversationBottomDockTransition.js";
import { ConversationComposer } from "@/v4/ConversationComposer.js";
import { ConversationDraftEmptyState } from "@/v4/ConversationDraftEmptyState.js";
import { ConversationDraftSuggestedPromptsContainer } from "@/v4/ConversationDraftSuggestedPromptsContainer.js";
import { ConversationQueuePanel } from "@/v4/ConversationQueuePanel.js";
const ConversationShareConfirmationDock = lazy(() =>
  import("@/v4/ConversationShareConfirmationDock.js").then((module) => ({
    default: module.ConversationShareConfirmationDock,
  })),
);
const ConversationShareImportNotice = lazy(() =>
  import("@/v4/ConversationShareImportNotice.js").then((module) => ({
    default: module.ConversationShareImportNotice,
  })),
);
const ConversationShareSelectionPanel = lazy(() =>
  import("@/v4/ConversationShareSelectionPanel.js").then((module) => ({
    default: module.ConversationShareSelectionPanel,
  })),
);
const ConversationShareSuccessDock = lazy(() =>
  import("@/v4/ConversationShareSuccessDock.js").then((module) => ({
    default: module.ConversationShareSuccessDock,
  })),
);
import { ComposerStatusRow, ConversationStatusPanel } from "@/v4/ConversationStatusPanel.js";
import type { ConversationLatestTurnSummary } from "@/v4/conversationTimelineLiveTail.js";
import { getV4EditorId } from "@/v4/editorIdentity.js";
import { PendingCommandRecoveryBanner } from "@/v4/PendingCommandRecoveryBanner.js";
import { projectPendingGuideQueue } from "@/v4/pendingGuideProjection.js";
import { V4InteractionDialogs } from "@/v4/V4InteractionDialogs.js";
import type { ConversationRowRenderContext } from "@/v4/conversationRowContext.js";
import type { V4ConversationContextValue } from "@/v4/V4ConversationContext.js";
import { WorkspaceHookPendingBanner } from "@/v4/WorkspaceHookPendingBanner.js";
import {
  ENABLE_COMPOSER_EDIT_MODE,
  EMPTY_BACKGROUND_WORKS,
  EMPTY_WORKFLOW_RUNS,
  type SessionPaneProps,
} from "./types.js";
import type { useComposerEditController } from "./useComposerEditController.js";
import type { useConversationSharePreflight } from "./useConversationSharePreflight.js";
import type { useConversationSharePublish } from "./useConversationSharePublish.js";
import type { useDraftAndModelLifecycle } from "./useDraftAndModelLifecycle.js";
import type { useQueueItemOperations } from "./useQueueItemOperations.js";
import type { useSelectionSideAndSlashCommands } from "./useSelectionSideAndSlashCommands.js";
import type { useSendAndSlashFlow } from "./useSendAndSlashFlow.js";
import type { useTimelineAndFileActions } from "./useTimelineAndFileActions.js";
import type { useWorkflowPaneModel } from "./useWorkflowPaneModel.js";

export interface SessionStatusCapsulesProps {
  isDraft: boolean;
  selectionSideChat: boolean;
  readOnly: boolean;
  compactForRemoteControl: boolean;
  workspacePath: string;
  workspaceIdentity?: string;
  remoteSessionId?: string | null;
  sessionId: string | null;
  rootSessionId?: string;
  snapshot: ConversationSnapshot | null;
  fileChangesContext: ConversationRowRenderContext;
  subagents: NonNullable<ConversationSnapshot["subagents"]>;
  gitSummary?: SessionPaneProps["gitSummary"];
  gitDirtyFileCount?: number;
  gitWorktreeReviewSourceId?: SessionPaneProps["gitWorktreeReviewSourceId"];
  gitWorktreeChangeSummary?: SessionPaneProps["gitWorktreeChangeSummary"];
  activeTaskChangeSummary?: SessionPaneProps["activeTaskChangeSummary"];
  onRefreshGit?: SessionPaneProps["onRefreshGit"];
  onOpenGitReview?: SessionPaneProps["onOpenGitReview"];
  onOpenBackgroundBash?: SessionPaneProps["onOpenBackgroundBash"];
  onOpenSubagentSession?: SessionPaneProps["onOpenSubagentSession"];
  onOpenSubagentDirectory?: SessionPaneProps["onOpenSubagentDirectory"];
  onOpenWorkflowRun?: SessionPaneProps["onOpenWorkflowRun"];
  onOpenWorkflowRunDirectory?: SessionPaneProps["onOpenWorkflowRunDirectory"];
  composerEditCtrl: ReturnType<typeof useComposerEditController>;
  timelineAndFileActions: ReturnType<typeof useTimelineAndFileActions>;
  workflowModel: ReturnType<typeof useWorkflowPaneModel>;
}

export function buildSessionStatusCapsules(props: SessionStatusCapsulesProps): ReactNode {
  const {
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
    fileChangesContext,
    subagents,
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
  } = props;

  if (isDraft || selectionSideChat) return null;
  return (
    <ConversationStatusPanel
      workspacePath={workspacePath}
      workspaceIdentity={workspaceIdentity}
      latestFileChanges={snapshot?.latestFileChanges}
      fileChangesContext={fileChangesContext}
      gitSummary={gitSummary}
      gitDirtyFileCount={gitDirtyFileCount}
      gitWorktreeReviewSourceId={gitWorktreeReviewSourceId}
      gitWorktreeChangeSummary={gitWorktreeChangeSummary}
      activeTaskChangeSummary={activeTaskChangeSummary}
      goal={snapshot?.goal ?? null}
      plan={snapshot?.plan ?? null}
      backgroundWorks={snapshot?.backgroundWorks ?? EMPTY_BACKGROUND_WORKS}
      completedActivityCount={snapshot?.completedActivityCount}
      activitySummaryDismissed={snapshot?.activitySummaryDismissed}
      runningSubagents={subagents.running}
      workflowRuns={snapshot?.workflowRuns?.runs ?? EMPTY_WORKFLOW_RUNS}
      endedSubagentCount={subagents.endedTotal}
      rootSessionId={rootSessionId ?? sessionId ?? undefined}
      parentSessionId={sessionId ?? undefined}
      onRefreshGit={onRefreshGit}
      onOpenGitReview={onOpenGitReview}
      onEditGoal={
        ENABLE_COMPOSER_EDIT_MODE && !readOnly && !selectionSideChat
          ? composerEditCtrl.handleBeginGoalEdit
          : undefined
      }
      onPauseGoal={
        !readOnly && snapshot?.availability.pauseGoal.allowed
          ? timelineAndFileActions.handlePauseGoal
          : undefined
      }
      onResumeGoal={
        !readOnly && snapshot?.availability.resumeGoal.allowed
          ? timelineAndFileActions.handleResumeGoal
          : undefined
      }
      onOpenBackgroundBash={
        onOpenBackgroundBash && sessionId
          ? (work) =>
              onOpenBackgroundBash({
                workspacePath,
                workspaceIdentity: workspaceIdentity ?? undefined,
                remoteSessionId: remoteSessionId ?? undefined,
                rootSessionId: rootSessionId ?? sessionId,
                sessionId,
                workId: work.workId,
                title: work.title,
              })
          : undefined
      }
      onCancelBackgroundWork={readOnly ? undefined : workflowModel.handleCancelBackgroundWork}
      onOpenSubagentSession={
        onOpenSubagentSession ? workflowModel.handleOpenSubagentSession : undefined
      }
      onOpenSubagentDirectory={
        onOpenSubagentDirectory && !compactForRemoteControl
          ? workflowModel.handleOpenSubagentDirectory
          : undefined
      }
      onOpenWorkflowRun={
        onOpenWorkflowRun && sessionId ? workflowModel.handleOpenWorkflowRunFromPanel : undefined
      }
      endedWorkflowRunCount={workflowModel.endedWorkflowRunCount}
      onOpenWorkflowRunDirectory={
        onOpenWorkflowRunDirectory && !compactForRemoteControl
          ? workflowModel.handleOpenWorkflowRunDirectoryFromPanel
          : undefined
      }
    />
  );
}

export interface SessionShareViewsProps {
  sessionId: string | null;
  readOnly: boolean;
  compactForRemoteControl: boolean;
  intl: ReturnType<typeof useNibiIntl>["intl"];
  sharePreflightState: ReturnType<typeof useConversationSharePreflight>;
  sharePublishState: ReturnType<typeof useConversationSharePublish>;
}

export function SessionShareControls({
  sessionId,
  readOnly,
  compactForRemoteControl,
  intl,
  sharePreflightState,
  sharePublishState,
}: SessionShareViewsProps) {
  const shareControlsActive =
    sharePreflightState.shareActive || sharePreflightState.shareSelectionPanelVisible;
  const [shareControlsMounted, setShareControlsMounted] = useState(shareControlsActive);
  useEffect(() => {
    if (shareControlsActive) setShareControlsMounted(true);
  }, [shareControlsActive]);

  const shareDock = sharePreflightState.shareDock;
  const sharePreflightContent = useMemo(
    () => (
      <ConversationSharePreflightStatus
        preflight={sharePreflightState.sharePreflight}
        onDeselectTurn={sharePublishState.handleDeselectShareTurn}
        onRetryPreflight={sharePreflightState.retrySharePreflight}
      />
    ),
    [
      sharePreflightState.retrySharePreflight,
      sharePreflightState.sharePreflight,
      sharePublishState.handleDeselectShareTurn,
    ],
  );

  const sharePopoverContent =
    readOnly || !sessionId ? null : shareDock.publishedShareUrl ? (
      <ConversationShareSuccessDock
        url={shareDock.publishedShareUrl}
        expiresAt={shareDock.publishedShareExpiresAt}
        title={sharePreflightState.shareTitle}
        warnings={shareDock.warnings}
        onOpen={sharePublishState.handleOpenPublishedShare}
        onCopy={sharePublishState.handleCopyPublishedShare}
        onDismiss={sharePublishState.handleShareCancel}
      />
    ) : (
      <ConversationShareConfirmationDock
        preflightChecking={
          sharePreflightState.sharePreflight.status === "checking" ||
          sharePreflightState.sharePreflight.status === "stale" ||
          (sharePreflightState.sharePreflight.status === "idle" &&
            sharePreflightState.preflightShareProductTurnIds.length > 0)
        }
        selectionEditing={sharePreflightState.shareSelectionPanelVisible}
        publishDisabled={
          sharePreflightState.sharePreflight.status !== "ready" ||
          sharePreflightState.sharePreflight.blockingIssues.length > 0
        }
        preflightContent={sharePreflightContent}
        selectedCount={sharePreflightState.selectedShareProductTurnIds.length}
        totalCount={sharePreflightState.eligibleShareProductTurnIds.length}
        title={sharePreflightState.shareTitle}
        accessMode={
          sharePreflightState.shareDraft?.accessMode ?? DEFAULT_CONVERSATION_SHARE_ACCESS_MODE
        }
        progressLabel={intl.formatMessage({
          id:
            shareDock.progress === "uploading"
              ? "conversationShare.progress.uploading"
              : shareDock.progress === "checking"
                ? "conversationShare.progress.checking"
                : "conversationShare.progress.collecting",
        })}
        progressPhase={shareDock.progress}
        completedArtifacts={shareDock.completedArtifacts}
        totalArtifacts={shareDock.totalArtifacts}
        pending={shareDock.publishing}
        error={shareDock.error}
        onDismissError={sharePublishState.handleDismissShareError}
        onCopyRequestId={sharePublishState.handleCopyShareRequestId}
        onDeselectTurn={sharePublishState.handleDeselectShareTurn}
        onTitleChange={sharePublishState.handleShareTitleChange}
        onAccessModeChange={sharePublishState.handleShareAccessModeChange}
        disclosureAccepted={shareDock.disclosureAccepted}
        onDisclosureAcceptedChange={sharePublishState.handleShareDisclosureAcceptedChange}
        onCancel={sharePublishState.handleShareCancel}
        onEditSelection={sharePublishState.handleEditShareSelection}
        onConfirm={sharePublishState.handleShareConfirm}
      />
    );

  if (!shareControlsActive && !shareControlsMounted) return null;

  return (
    <Suspense fallback={null}>
      {sessionId && !compactForRemoteControl ? (
        <ConversationSharePopover
          key={sessionId}
          sessionId={sessionId}
          open={sharePreflightState.shareActive}
          publishing={shareDock.publishing}
          selecting={sharePreflightState.shareSelectionPanelVisible}
          onClose={sharePublishState.handleShareCancel}
          onCancelSelection={sharePreflightState.dismissShareSelectionPanel}
        >
          {sharePopoverContent}
        </ConversationSharePopover>
      ) : null}
      <ConversationShareSelectionPanel
        visible={sharePreflightState.shareSelectionPanelVisible}
        items={sharePreflightState.shareItems}
        selectedRowIds={sharePreflightState.pendingShareRowIds}
        selectedCount={sharePreflightState.pendingShareTurnCount}
        preflight={sharePreflightState.sharePreflight}
        onSelectAllChange={sharePublishState.handleSelectAllShareRows}
        onToggle={sharePublishState.handleShareSelectionToggle}
        onInspect={sharePublishState.handleShareSelectionInspect}
        onConfirm={sharePublishState.handleConfirmShareSelection}
        onCancel={sharePreflightState.dismissShareSelectionPanel}
      />
    </Suspense>
  );
}

export interface BuildSessionBottomDockOptions {
  readOnly: boolean;
  isDraft: boolean;
  isDesktop: boolean;
  isOfficeMode: boolean;
  proactiveSuggestionsEnabled: boolean;
  compactForRemoteControl: boolean;
  isFloatingPresentation: boolean;
  focused: boolean;
  connecting: boolean;
  runtimeReady: boolean;
  composerSubmissionReady: boolean;
  queueEditComposerDisabled: boolean;
  queueEditActiveForCurrentComposer: boolean;
  selectionSideChat: boolean;
  selectionCommentSupported: boolean;
  conversationTelemetryForegroundEnabled: boolean;
  telemetryVisible: boolean;
  sessionId: string | null;
  effectiveSessionId: string | null;
  workspacePath: string;
  workspaceIdentity?: string;
  remoteSessionId?: string | null;
  provider?: NibiProvider;
  snapshot: ConversationSnapshot | null;
  draftConfig: DraftConfigState;
  composerDraft: V4ComposerDraft;
  newTaskComposerScope: Parameters<typeof composerScopeKey>[0];
  replaceComposerDraft: DraftConfigControl["replaceComposerDraft"];
  updateComposerContent: DraftConfigControl["updateComposerContent"];
  createSubmissionFromComposer: () => ComposerSubmissionConfig | null;
  draftComposerHeader?: ReactNode;
  floatingTurnRunning: boolean;
  floatingLatestTurnSummary: ConversationLatestTurnSummary | null;
  blockingInteractionId: string | null;
  composerTextInsertRequest: ReturnType<
    typeof import("@/store/nibiSessionStore.js").useNibiSessionStore.getState
  >["workspaces"][string]["composerTextInsertRequest"];
  handleExternalTextInsertApplied: (requestId: number) => void;
  modelSelectionView: ModelSelectionView | null;
  modelSelectionRead: DraftConfigControl["modelSelectionRead"];
  attachmentPut: V4ConversationContextValue["attachmentPut"];
  onRuntimeRestart: V4ConversationContextValue["onRuntimeRestart"];
  onRuntimeLifecycle: V4ConversationContextValue["onRuntimeLifecycle"];
  handleDropTargetControllerChange: (controller: ConversationDropTargetController | null) => void;
  onOpenCodeViewer?: SessionPaneProps["onOpenCodeViewer"];
  onOpenAutomationsMain?: SessionPaneProps["onOpenAutomationsMain"];
  handleMobilePlanInteractionAccepted: (interactionId: string) => void;
  runtimeExitNotice: ReturnType<typeof useAgentRuntimeExitNotice>;
  draftLifecycle: ReturnType<typeof useDraftAndModelLifecycle>;
  composerEditCtrl: ReturnType<typeof useComposerEditController>;
  queueOps: ReturnType<typeof useQueueItemOperations>;
  sendAndSlash: ReturnType<typeof useSendAndSlashFlow>;
  timelineAndFileActions: ReturnType<typeof useTimelineAndFileActions>;
  selectionSideAndSlash: ReturnType<typeof useSelectionSideAndSlashCommands>;
  statusCapsules: ReactNode;
  mcpTrustBanner: ReactNode;
}

export function buildSessionBottomDock(options: BuildSessionBottomDockOptions): ReactNode {
  const {
    readOnly,
    isDraft,
    isDesktop,
    isOfficeMode,
    proactiveSuggestionsEnabled,
    compactForRemoteControl,
    isFloatingPresentation,
    focused,
    connecting,
    runtimeReady,
    composerSubmissionReady,
    queueEditComposerDisabled,
    queueEditActiveForCurrentComposer,
    selectionSideChat,
    selectionCommentSupported,
    conversationTelemetryForegroundEnabled,
    telemetryVisible,
    sessionId,
    effectiveSessionId,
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
    floatingTurnRunning,
    floatingLatestTurnSummary,
    blockingInteractionId,
    composerTextInsertRequest,
    handleExternalTextInsertApplied,
    modelSelectionView,
    modelSelectionRead,
    attachmentPut,
    onRuntimeRestart,
    onRuntimeLifecycle,
    handleDropTargetControllerChange,
    onOpenCodeViewer,
    onOpenAutomationsMain,
    handleMobilePlanInteractionAccepted,
    runtimeExitNotice,
    draftLifecycle,
    composerEditCtrl,
    queueOps,
    sendAndSlash,
    timelineAndFileActions,
    selectionSideAndSlash,
    statusCapsules,
    mcpTrustBanner,
  } = options;

  const pendingGuideProjection = snapshot ? projectPendingGuideQueue(snapshot.queue) : null;
  const composerNode = readOnly ? null : (
    <ConversationComposer
      key="conversation-composer"
      // Snapshot 仍服务用量、路由与运行态；工具栏的 mode/model 只读下方 Composer Draft。
      snapshot={snapshot}
      sessionId={sessionId}
      selectionCommentEnabled={selectionCommentSupported}
      // 草稿 taskId 仍为 null，但 prewarm 已经拥有独立 AgentRuntime。
      // 只给 Skill catalog 下发 effective id，避免 UI 扫到 prewarm runtime 尚未加载的新 Skill。
      skillCatalogSessionId={effectiveSessionId}
      draftMode={isDraft}
      draftConfig={
        composerEditCtrl.composerEditActive ? composerEditCtrl.composerEditDraftConfig : draftConfig
      }
      composerDraft={
        composerEditCtrl.composerEditActive ? composerEditCtrl.activeComposerDraft : composerDraft
      }
      draftScopeId={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.composerEditMode.draftScopeId
          : undefined
      }
      rootDraftScopeKey={composerScopeKey(newTaskComposerScope)}
      replaceComposerDraft={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditReplaceDraft
          : replaceComposerDraft
      }
      submissionReady={
        composerEditCtrl.composerEditActive
          ? !composerEditCtrl.composerEditMode.isInvalid
          : composerSubmissionReady && runtimeReady && !draftLifecycle.recoveringDraft
      }
      updateComposerContent={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditContentChange
          : updateComposerContent
      }
      createSubmissionFromComposer={
        composerEditCtrl.composerEditActive ? undefined : createSubmissionFromComposer
      }
      telemetryDraftConfig={draftConfig}
      editBar={composerEditCtrl.composerEditBar}
      editFocusRequest={composerEditCtrl.composerEditMode.focusRequest}
      editSubmitRequest={composerEditCtrl.composerEditMode.submitRequest}
      onSubmissionSettled={composerEditCtrl.composerEditMode.onComposerSubmissionSettled}
      // 完整视图浮窗默认是一条输入框：草稿项目栏不进入浮窗，切到对话 tab 再选择项目。
      contextHeader={isDraft && !isFloatingPresentation ? draftComposerHeader : undefined}
      centered={isDraft}
      layout={isFloatingPresentation ? "inline" : "stacked"}
      workingDurationMs={
        floatingTurnRunning ? floatingLatestTurnSummary?.workDurationMs : undefined
      }
      blockingRequestId={blockingInteractionId}
      listenAddToChatEvents={focused}
      externalTextInsertRequest={
        composerEditCtrl.composerEditActive
          ? null
          : focused && sessionId === null
            ? composerTextInsertRequest
            : null
      }
      onExternalTextInsertApplied={handleExternalTextInsertApplied}
      autoFocusEnabled={focused}
      disabled={connecting || draftLifecycle.draftRuntimeRebuilding || queueEditComposerDisabled}
      isWebRemoteControl={compactForRemoteControl}
      workspacePath={workspacePath}
      workspaceIdentity={workspaceIdentity}
      remoteSessionId={remoteSessionId ?? undefined}
      modelSelectionView={
        modelSelectionView ??
        (modelSelectionRead.state.status === "loading" ? modelSelectionRead.state.catalog : null)
      }
      modelSelectionState={modelSelectionRead.state}
      modelSelectionReload={modelSelectionRead.reload}
      modelSelectionRefresh={modelSelectionRead.refresh}
      attachmentSessionId={effectiveSessionId}
      attachmentPut={attachmentPut}
      onRuntimeRestart={onRuntimeRestart}
      onRuntimeLifecycle={onRuntimeLifecycle}
      provider={provider}
      telemetryVisible={telemetryVisible && conversationTelemetryForegroundEnabled}
      onSendText={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditSend
          : sendAndSlash.handleSendText
      }
      onTextChange={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.composerEditMode.updateText
          : undefined
      }
      onDraftStateChange={queueOps.handleComposerDraftStateChange}
      composerRestoreRequest={
        composerEditCtrl.composerEditActive ? null : queueOps.composerRestoreRequest
      }
      onComposerRestoreApplied={queueOps.handleComposerRestoreApplied}
      onStop={timelineAndFileActions.handleStopFromButton}
      onSelectModel={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditSelectModel
          : draftLifecycle.handleSelectModel
      }
      onSelectThought={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditSelectThought
          : draftLifecycle.handleSelectThought
      }
      onSwitchMode={
        composerEditCtrl.composerEditActive
          ? composerEditCtrl.handleComposerEditSwitchMode
          : draftLifecycle.handleSwitchMode
      }
      onRecoverCustomModelSelection={draftLifecycle.handleRecoverCustomModelSelection}
      onSendCompressionCommand={sendAndSlash.handleSendCompressionCommand}
      error={sendAndSlash.composerError}
      onDismissError={sendAndSlash.handleDismissComposerError}
      onRetryInitialization={timelineAndFileActions.handleRetrySubscribe}
      onOpenModelSettings={sendAndSlash.handleOpenModelSettings}
      modelConfigTarget={sendAndSlash.modelConfigTarget}
      onOpenCodeViewer={onOpenCodeViewer}
      suppressGoalCommands={selectionSideChat}
      appSlashCommands={selectionSideAndSlash.appSlashCommands}
      onDropTargetControllerChange={handleDropTargetControllerChange}
      statusContent={statusCapsules}
    />
  );

  // 目录失效仍禁止输入；只读态没有输入区，状态胶囊行是这块 pane 唯一的状态入口。
  const content = readOnly ? (
    sessionId && statusCapsules ? (
      <ComposerStatusRow key={sessionId} compactBottom>
        {statusCapsules}
      </ComposerStatusRow>
    ) : null
  ) : (
    <>
      {runtimeExitNotice.exit ? (
        <AgentRuntimeExitBanner
          exit={runtimeExitNotice.exit}
          recovery={runtimeExitNotice.recovery}
          onDismiss={runtimeExitNotice.dismiss}
        />
      ) : null}
      {draftLifecycle.recoverableCommand ? (
        <PendingCommandRecoveryBanner
          entry={draftLifecycle.recoverableCommand}
          onResend={
            draftLifecycle.recoverableCommand.replay.kind === "input"
              ? draftLifecycle.handleResendPendingCommand
              : undefined
          }
          onDismiss={draftLifecycle.handleDismissPendingRecovery}
        />
      ) : null}
      {sessionId && snapshot?.workspaceHookAdmission ? (
        <WorkspaceHookPendingBanner
          sessionId={sessionId}
          workspacePath={workspacePath}
          workspaceIdentity={workspaceIdentity}
          admission={snapshot.workspaceHookAdmission}
        />
      ) : null}
      {mcpTrustBanner}
      {sessionId && snapshot ? (
        <ConversationQueuePanel
          key="conversation-queue"
          queue={pendingGuideProjection?.visibleQueue ?? snapshot.queue}
          onDeleteItem={queueOps.handleDeleteQueueItem}
          onEditItem={queueOps.handleEditQueueItem}
          pendingEditQueueItemId={
            queueOps.queueEditOperation &&
            queueEditActiveForCurrentComposer &&
            queueOps.queueEditOperation.mode === "restore"
              ? queueOps.queueEditOperation.queueItemId
              : null
          }
          onSendNow={queueOps.handleSendQueuedNow}
          onMoveItem={queueOps.handleReorderQueueItem}
          onResume={queueOps.handleResumeQueue}
          editorId={getV4EditorId()}
          localEditLockQueueItemIds={
            queueOps.localQueueEditLock ? [queueOps.localQueueEditLock.queueItemId] : []
          }
          onReleaseEditLock={queueOps.handleReleaseQueueEditLock}
        />
      ) : null}
      {/* Bugfix: v4 权限/问答等待态只是 runtime 的阻塞交互，必须和 composer
      共享 timeline bottom dock；渲染在 SessionPane 外层会脱离主列宽度并挤占下半屏。 */}
      {sessionId && snapshot ? (
        <V4InteractionDialogs
          key="conversation-interactions"
          sessionId={sessionId}
          workspacePath={workspacePath}
          workspaceIdentity={workspaceIdentity}
          remoteSessionId={remoteSessionId ?? undefined}
          isWebRemoteControl={compactForRemoteControl}
          provider={provider}
          snapshot={snapshot}
          onPlanInteractionAccepted={
            compactForRemoteControl ? handleMobilePlanInteractionAccepted : undefined
          }
        />
      ) : null}
      {composerNode}
      {/* 办公模式显示主动任务推荐；编程模式保留原有小型场景入口。 */}
      {/* 完整视图浮窗只露出输入框，草稿推荐提示不进入浮窗。 */}
      {isDraft && !isFloatingPresentation && (!isOfficeMode || proactiveSuggestionsEnabled) ? (
        <ConversationDraftSuggestedPromptsContainer
          className={isOfficeMode ? "mt-4" : "mt-6"}
          proactive={isOfficeMode}
          onOpenAutomations={
            onOpenAutomationsMain && !compactForRemoteControl
              ? (automationTab) => onOpenAutomationsMain(undefined, automationTab)
              : undefined
          }
          workspacePath={workspacePath}
          workspaceIdentity={workspaceIdentity}
          remoteSessionId={remoteSessionId ?? undefined}
          isWebRemoteControl={compactForRemoteControl}
          isDesktop={isDesktop}
        />
      ) : null}
    </>
  );

  // 分享浮窗不再替换输入区，保持 Composer 与对话滚动位置稳定。
  return content ? (
    <ConversationBottomDockTransition mode="chat">{content}</ConversationBottomDockTransition>
  ) : null;
}

export function useTimelineEmptyState(options: {
  remoteAvailable: boolean;
  isDraft: boolean;
  worktreeHandoffPending: boolean;
  compactForRemoteControl: boolean;
  intl: IntlInstance;
}): ReactNode {
  const { remoteAvailable, isDraft, worktreeHandoffPending, compactForRemoteControl, intl } =
    options;
  return useMemo(
    () =>
      !remoteAvailable ? (
        <div className="p-6 text-center text-ui-base text-foreground-subtle">
          {intl.formatMessage({ id: "remote.conversation.placeholder" })}
        </div>
      ) : isDraft ? (
        <div data-testid={TID_CHAT_EMPTY} className="w-full">
          <ConversationDraftEmptyState compactForRemoteControl={compactForRemoteControl} />
        </div>
      ) : worktreeHandoffPending ? (
        <ManagedWorktreeHandoffNotice />
      ) : null,
    [compactForRemoteControl, intl, isDraft, remoteAvailable, worktreeHandoffPending],
  );
}

export function useTimelineHeaderSlot(options: {
  importedShare: ReturnType<typeof useConversationSharePublish>["importedShare"];
  importedShareArtifactNames: ReturnType<
    typeof useConversationSharePublish
  >["importedShareArtifactNames"];
  importedShareArtifactWorkspaceRelativePaths: ReturnType<
    typeof useConversationSharePublish
  >["importedShareArtifactWorkspaceRelativePaths"];
  workspacePath: string;
  workspaceIdentity?: string;
  remoteSessionId?: string | null;
  locale: Locale;
  theme: Theme;
  codePreviewSettings: CodePreviewSettings;
  onOpenBrowserUrl?: SessionPaneProps["onOpenBrowserUrl"];
  onOpenImportedShareUrl: () => void;
  onOpenFileLink?: SessionPaneProps["onOpenFileLink"];
  onOpenCodeViewer?: SessionPaneProps["onOpenCodeViewer"];
}): ReactNode {
  const {
    importedShare,
    importedShareArtifactNames,
    importedShareArtifactWorkspaceRelativePaths,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    locale,
    theme,
    codePreviewSettings,
    onOpenBrowserUrl,
    onOpenImportedShareUrl,
    onOpenFileLink,
    onOpenCodeViewer,
  } = options;
  return useMemo(
    () =>
      // unsupportedRowCount 也要开这个门：整份副本的行都被本 build 跳过时
      // rows 为空，但只读块必须留下来显示「需要更新 Nibi」，不能整块消失。
      importedShare && (importedShare.rows.length > 0 || importedShare.unsupportedRowCount > 0) ? (
        <Suspense fallback={null}>
          <ConversationShareImportNotice
            rows={importedShare.rows}
            contentBlocks={importedShare.contentBlocks}
            unsupportedRowCount={importedShare.unsupportedRowCount}
            artifactNames={importedShareArtifactNames}
            artifactWorkspaceRelativePaths={importedShareArtifactWorkspaceRelativePaths}
            workspacePath={workspacePath}
            {...(workspaceIdentity ? { workspaceIdentity } : {})}
            {...(remoteSessionId ? { workspaceRemoteSessionId: remoteSessionId } : {})}
            locale={locale}
            theme={theme}
            codePreviewSettings={codePreviewSettings}
            onOpenShareUrl={onOpenBrowserUrl ? onOpenImportedShareUrl : undefined}
            onOpenFileLink={onOpenFileLink}
            onOpenCodeViewer={onOpenCodeViewer}
          />
        </Suspense>
      ) : null,
    [
      codePreviewSettings,
      onOpenImportedShareUrl,
      importedShare,
      importedShareArtifactNames,
      importedShareArtifactWorkspaceRelativePaths,
      locale,
      onOpenBrowserUrl,
      onOpenCodeViewer,
      onOpenFileLink,
      remoteSessionId,
      theme,
      workspaceIdentity,
      workspacePath,
    ],
  );
}
