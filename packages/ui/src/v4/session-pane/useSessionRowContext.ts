import { useMemo } from "react";
import type { ModelSelectionView } from "@nibi/provider";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import type { AssistantPreviewCardsAutoOpenRequest } from "@/lib/assistantPreviewCards.js";
import type { AssistantPreviewPptxAutoOpenTarget } from "@/v4/assistantPreviewPptxAutoOpen.js";
import {
  hasChatLoadingBlockingActiveWork,
  hasChatLoadingBlockingInteraction,
} from "@/v4/chatLoadingVisibility.js";
import type { ConversationRowRenderContext } from "@/v4/conversationRowContext.js";
import type { V4ConversationContextValue } from "@/v4/V4ConversationContext.js";
import { resolveWorkflowResumeHandler } from "@/v4/workflowResumeGate.js";
import type { SessionPaneProps } from "./types.js";
import type { useTimelineAndFileActions } from "./useTimelineAndFileActions.js";
import type { useWorkflowPaneModel } from "./useWorkflowPaneModel.js";

export interface UseSessionRowContextOptions {
  props: Pick<
    SessionPaneProps,
    | "workspacePath"
    | "workspaceIdentity"
    | "remoteSessionId"
    | "sessionId"
    | "rootSessionId"
    | "onOpenBrowserUrl"
    | "onOpenAutomationsMain"
    | "onOpenCodeViewer"
    | "onOpenFileLink"
    | "onOpenSubagentSession"
    | "onOpenPlanDetail"
    | "onOpenWorkflowRun"
    | "onOpenWorkflowActorSession"
    | "onOpenWorkflowWorkspace"
    | "onOpenWorkflowArtifact"
  >;
  readOnly: boolean;
  runtimeReady: boolean;
  compactForRemoteControl: boolean;
  workspaceHomePath: string | undefined;
  modelSelectionView: ModelSelectionView | null;
  snapshot: ConversationSnapshot | null;
  theme: ConversationRowRenderContext["theme"];
  codePreviewSettings: ConversationRowRenderContext["codePreviewSettings"];
  composerEditingUserQueryRowId: number | null;
  handleFocusComposerEdit: () => void;
  messageStreamShowReasoning: boolean;
  messageStreamShowTodos: boolean;
  toolGroupingExploreEnabled: boolean;
  toolGroupingTerminalEnabled: boolean;
  toolGroupingChangesEnabled: boolean;
  assistantPreviewPptxAutoOpenTarget: AssistantPreviewPptxAutoOpenTarget | null;
  handleAutoOpenAssistantPptx: (request: AssistantPreviewCardsAutoOpenRequest) => void;
  workspaceFileRewindEnabled: boolean;
  fileRewindLockedHint: boolean;
  attachmentRead: V4ConversationContextValue["attachmentRead"];
  attachmentReadRange: V4ConversationContextValue["attachmentReadRange"];
  workflowModel: ReturnType<typeof useWorkflowPaneModel>;
  timelineAndFileActions: ReturnType<typeof useTimelineAndFileActions>;
}

export function useSessionRowContext(
  options: UseSessionRowContextOptions,
): ConversationRowRenderContext {
  const {
    props,
    readOnly,
    runtimeReady,
    compactForRemoteControl,
    workspaceHomePath,
    modelSelectionView,
    snapshot,
    theme,
    codePreviewSettings,
    composerEditingUserQueryRowId,
    handleFocusComposerEdit,
    messageStreamShowReasoning,
    messageStreamShowTodos,
    toolGroupingExploreEnabled,
    toolGroupingTerminalEnabled,
    toolGroupingChangesEnabled,
    assistantPreviewPptxAutoOpenTarget,
    handleAutoOpenAssistantPptx,
    workspaceFileRewindEnabled,
    fileRewindLockedHint,
    attachmentRead,
    attachmentReadRange,
    workflowModel,
    timelineAndFileActions,
  } = options;

  const {
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    sessionId,
    rootSessionId,
    onOpenBrowserUrl,
    onOpenAutomationsMain,
    onOpenCodeViewer,
    onOpenFileLink,
    onOpenSubagentSession,
    onOpenPlanDetail,
    onOpenWorkflowRun,
    onOpenWorkflowActorSession,
    onOpenWorkflowWorkspace,
    onOpenWorkflowArtifact,
  } = props;

  const chatLoadingBlockedByInteraction = hasChatLoadingBlockingInteraction(
    snapshot?.pendingInteractions ?? [],
  );
  const chatLoadingBlockedByActiveWork = hasChatLoadingBlockingActiveWork(
    snapshot?.control.activeWorks ?? [],
  );

  const {
    handleCancelBackgroundWork,
    dynamicWorkflowEnabled,
    handleResumeWorkflowRun,
    handleAmendWorkflowRunSettings,
    handleSendWorkflowSaveRequest,
    workflowSaveCandidatesByRunId,
    workflowSessionModel,
    workflowRunByToolCallId,
    workflowRunByRunId,
    workflowRunPendingQuestionsByRunId,
    workflowGraphByToolCallId,
    workflowFillGraphByRunId,
    workflowDraftByToolCallId,
    handleOpenSubagentSession,
    handleOpenPlanDetail,
    handleOpenWorkflowRun,
    handleOpenWorkflowActorSession,
    handleOpenWorkflowWorkspace,
    handleOpenWorkflowArtifact,
  } = workflowModel;
  const {
    handleNavigateToRow,
    handleFetchFileChanges,
    handlePreviewFileRewind,
    handleApplyFileRewind,
  } = timelineAndFileActions;

  return useMemo<ConversationRowRenderContext>(
    () => ({
      workspacePath,
      workspaceHomePath,
      workspaceIdentity,
      workspaceRemoteSessionId: remoteSessionId ?? undefined,
      modelSelectionView,
      logEpoch: snapshot?.logEpoch,
      theme,
      codePreviewSettings,
      sessionId,
      rootSessionId: rootSessionId ?? sessionId,
      compactForRemoteControl,
      composerEditingRowId: composerEditingUserQueryRowId,
      onFocusComposerEdit: handleFocusComposerEdit,
      chatLoadingBlockedByActiveWork,
      chatLoadingBlockedByInteraction,
      messageStreamShowReasoning,
      messageStreamShowTodos,
      toolGroupingExploreEnabled,
      toolGroupingTerminalEnabled,
      toolGroupingChangesEnabled,
      onNavigateToRow: handleNavigateToRow,
      onOpenBrowserUrl,
      onOpenAutomationsMain,
      onOpenCodeViewer,
      onAutoOpenAssistantPptx: runtimeReady ? handleAutoOpenAssistantPptx : undefined,
      assistantPreviewPptxAutoOpenTarget,
      onOpenFileLink,
      onOpenSubagentSession:
        runtimeReady && onOpenSubagentSession ? handleOpenSubagentSession : undefined,
      onOpenPlanDetail: runtimeReady && onOpenPlanDetail ? handleOpenPlanDetail : undefined,
      onOpenWorkflowRun: runtimeReady && onOpenWorkflowRun ? handleOpenWorkflowRun : undefined,
      onOpenWorkflowActor:
        runtimeReady && onOpenWorkflowActorSession ? handleOpenWorkflowActorSession : undefined,
      onOpenWorkflowWorkspace:
        runtimeReady && onOpenWorkflowWorkspace ? handleOpenWorkflowWorkspace : undefined,
      onOpenWorkflowArtifact:
        runtimeReady && onOpenWorkflowArtifact ? handleOpenWorkflowArtifact : undefined,
      onCancelBackgroundWork: readOnly || !runtimeReady ? undefined : handleCancelBackgroundWork,
      // Resume 进入会话上下文的唯一供给点；灰度与只读两道门都在 resolveWorkflowResumeHandler 里，
      // 断在这里等于工具卡页脚与摘要卡的按钮一起消失。
      onResumeWorkflowRun: resolveWorkflowResumeHandler({
        readOnly: readOnly || !runtimeReady,
        dynamicWorkflowEnabled,
        handler: handleResumeWorkflowRun,
      }),
      onAmendWorkflowRunSettings:
        runtimeReady && sessionId
          ? resolveWorkflowResumeHandler({
              readOnly,
              dynamicWorkflowEnabled,
              handler: handleAmendWorkflowRunSettings,
            })
          : undefined,
      // 保存与 Resume 同一道门、同一个供给点：写文件与起引擎都属于「Resume 被收走的地方一并收走」
      // （docs/dynamic-workflow/launch.md「Gray release」）。芯片不经这道门，它只是一条事实。
      onSendWorkflowSaveRequest:
        runtimeReady && sessionId
          ? resolveWorkflowResumeHandler({
              readOnly,
              dynamicWorkflowEnabled,
              handler: handleSendWorkflowSaveRequest,
            })
          : undefined,
      workflowSaveCandidatesByRunId,
      ...(workflowSessionModel === undefined ? {} : { workflowSessionModel }),
      workflowRunByToolCallId,
      workflowRunByRunId,
      workflowRunPendingQuestionsByRunId,
      workflowGraphByToolCallId,
      workflowFillGraphByRunId,
      workflowDraftByToolCallId,
      fetchFileChanges: runtimeReady ? handleFetchFileChanges : undefined,
      previewFileRewind:
        runtimeReady && workspaceFileRewindEnabled ? handlePreviewFileRewind : undefined,
      applyFileRewind:
        runtimeReady && workspaceFileRewindEnabled ? handleApplyFileRewind : undefined,
      fileRewindLocked: fileRewindLockedHint,
      readAttachment: runtimeReady ? attachmentRead : undefined,
      readAttachmentRange: runtimeReady ? attachmentReadRange : undefined,
    }),
    [
      workspacePath,
      workspaceHomePath,
      workspaceIdentity,
      remoteSessionId,
      modelSelectionView,
      snapshot?.logEpoch,
      theme,
      codePreviewSettings,
      sessionId,
      rootSessionId,
      compactForRemoteControl,
      composerEditingUserQueryRowId,
      handleFocusComposerEdit,
      chatLoadingBlockedByActiveWork,
      chatLoadingBlockedByInteraction,
      messageStreamShowReasoning,
      messageStreamShowTodos,
      toolGroupingExploreEnabled,
      toolGroupingTerminalEnabled,
      toolGroupingChangesEnabled,
      handleNavigateToRow,
      onOpenBrowserUrl,
      onOpenAutomationsMain,
      onOpenCodeViewer,
      handleAutoOpenAssistantPptx,
      assistantPreviewPptxAutoOpenTarget,
      onOpenFileLink,
      onOpenSubagentSession,
      handleOpenSubagentSession,
      onOpenPlanDetail,
      handleOpenPlanDetail,
      onOpenWorkflowRun,
      handleOpenWorkflowRun,
      onOpenWorkflowActorSession,
      handleOpenWorkflowActorSession,
      onOpenWorkflowWorkspace,
      handleOpenWorkflowWorkspace,
      onOpenWorkflowArtifact,
      handleOpenWorkflowArtifact,
      readOnly,
      runtimeReady,
      handleCancelBackgroundWork,
      dynamicWorkflowEnabled,
      handleResumeWorkflowRun,
      handleAmendWorkflowRunSettings,
      handleSendWorkflowSaveRequest,
      workflowSaveCandidatesByRunId,
      workflowSessionModel,
      workflowRunByToolCallId,
      workflowRunByRunId,
      workflowRunPendingQuestionsByRunId,
      workflowGraphByToolCallId,
      workflowFillGraphByRunId,
      workflowDraftByToolCallId,
      workspaceFileRewindEnabled,
      fileRewindLockedHint,
      handleFetchFileChanges,
      handlePreviewFileRewind,
      handleApplyFileRewind,
      attachmentRead,
      attachmentReadRange,
    ],
  );
}
