import type { ReactNode, RefObject } from "react";
import { Hand } from "lucide-react";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { TID_V4_SESSION_PANE, testId } from "@nibi/shared/test-ids";
import { cn } from "@/components/lib/utils.js";
import type { IntlInstance } from "@/i18n/IntlProvider.js";
import { ForkDestinationContext } from "@/managed-worktrees/index.js";
import { PluginUiSessionProvider } from "@/plugin-ui/index.js";
import { BotGroupDeliveryProvider } from "@/v4/BotGroupDeliveryAction.js";
import { ConversationHeader } from "@/v4/ConversationHeader.js";
import {
  formatConversationSubscriptionError,
  hasOlderRows,
} from "@/v4/conversationProjectionStore.js";
import { resolveConversationSelectionTooltipEnabled } from "@/v4/conversationShareModePolicy.js";
import { ConversationTimeline } from "@/v4/ConversationTimeline.js";
import type { SessionLease } from "@/v4/sessionDataLayer.js";
import { SessionPluginReferenceIconBoundary } from "@/v4/SessionPluginReferenceIconProvider.js";
import { SessionSubscriptionErrorPanel } from "@/v4/SessionSubscriptionErrorPanel.js";
import type { useConversationProjection } from "@/v4/useConversationProjection.js";
import { ENABLE_COMPOSER_EDIT_MODE, type SessionPaneProps } from "./types.js";
import { SessionShareControls } from "./SessionPaneViews.js";
import type { useComposerEditController } from "./useComposerEditController.js";
import type { useConversationSharePreflight } from "./useConversationSharePreflight.js";
import type { useConversationSharePublish } from "./useConversationSharePublish.js";
import type { useSelectionSideAndSlashCommands } from "./useSelectionSideAndSlashCommands.js";
import type { useSendAndSlashFlow } from "./useSendAndSlashFlow.js";
import type { useSessionPaneEffects } from "./useSessionPaneEffects.js";
import type { useSessionPaneViewModel } from "./useSessionPaneViewModel.js";
import type { useTimelineAndFileActions } from "./useTimelineAndFileActions.js";

export interface SessionPaneViewProps {
  pane: SessionPaneProps;
  state: ReturnType<typeof useConversationProjection>;
  snapshot: ConversationSnapshot | null;
  lease: SessionLease | null;
  sessionLeaseReady: boolean;
  runtimeReady: boolean;
  readOnly: boolean;
  selectionSideChat: boolean;
  workspaceKey: string;
  remoteAvailable: boolean;
  isMobileTextInputViewport: boolean;
  intl: IntlInstance;
  fullAccessModeConfirmDialog: ReactNode;
  paneRef: RefObject<HTMLDivElement | null>;
  conversationLayoutContainerRef: RefObject<HTMLDivElement | null>;
  timelineScrollToBottomRef: RefObject<(() => void) | null>;
  timelineScrollToQueryRef: RefObject<
    ((target: { unitIndex: number; rowId: number }) => void) | null
  >;
  effects: ReturnType<typeof useSessionPaneEffects>;
  composerEditCtrl: ReturnType<typeof useComposerEditController>;
  sendAndSlash: ReturnType<typeof useSendAndSlashFlow>;
  timelineAndFileActions: ReturnType<typeof useTimelineAndFileActions>;
  selectionSideAndSlash: ReturnType<typeof useSelectionSideAndSlashCommands>;
  sharePreflightState: ReturnType<typeof useConversationSharePreflight>;
  sharePublishState: ReturnType<typeof useConversationSharePublish>;
  viewModel: ReturnType<typeof useSessionPaneViewModel>;
}

/**
 * SessionPane 的视图装配：插件 UI 会话边界 → 拖放遮罩与头部 → 分享控件 → 订阅错误面板
 * 或时间线 → 完全访问确认弹窗。全部输入由 SessionPane 的编排 hook 提供，这里不取数。
 */
export function SessionPaneView({
  pane,
  state,
  snapshot,
  lease,
  sessionLeaseReady,
  runtimeReady,
  readOnly,
  selectionSideChat,
  workspaceKey,
  remoteAvailable,
  isMobileTextInputViewport,
  intl,
  fullAccessModeConfirmDialog,
  paneRef,
  conversationLayoutContainerRef,
  timelineScrollToBottomRef,
  timelineScrollToQueryRef,
  effects,
  composerEditCtrl,
  sendAndSlash,
  timelineAndFileActions,
  selectionSideAndSlash,
  sharePreflightState,
  sharePublishState,
  viewModel,
}: SessionPaneViewProps) {
  const {
    paneId,
    sessionId,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    compactForRemoteControl = false,
    focused = true,
    onClosePane,
    workspaceBadge,
    conversationFindQuery,
    conversationFindActiveIndex,
    conversationFindNavigationRequestId,
    onConversationFindMatchStateChange,
    searchResultHighlightRequest,
    onSearchResultHighlightDone,
  } = pane;
  const {
    rowContext,
    isDraft,
    editActionsEnabled,
    retryActionsEnabled,
    initialDraftConfigForDiagnostics,
    selectionCommentSupported,
    timelineSnapshot,
    conversationBottomDock,
    timelineHeaderSlot,
    timelineEmptyState,
    timelineRows,
    timelinePendingGuides,
  } = viewModel;
  // errored 只在已绑定会话时为真（见 useSessionPaneEffects）。它现在是对象属性，
  // TS 的别名收窄不再生效，这里显式还原出非空会话 id 再交给错误面板。
  const erroredSessionId = effects.errored ? sessionId : null;

  return (
    <PluginUiSessionProvider
      workspacePath={workspacePath}
      workspaceIdentity={workspaceIdentity}
      remoteSessionId={remoteSessionId}
      sessionId={runtimeReady ? sessionId : null}
      readOnly={readOnly || !runtimeReady}
      sendText={sendAndSlash.dispatchSendText}
      uploadAttachment={effects.pluginUiUploadAttachment}
      projectionStore={sessionLeaseReady ? lease?.store : null}
    >
      <div
        ref={paneRef}
        data-testid={testId(TID_V4_SESSION_PANE, paneId)}
        data-session-id={sessionId ?? "draft"}
        data-initial-draft-provider={initialDraftConfigForDiagnostics?.provider ?? ""}
        data-initial-draft-model={initialDraftConfigForDiagnostics?.model ?? ""}
        data-projection-seq={snapshot?.seq ?? ""}
        data-running-subagent-ids={effects.subagents.running
          .map((item) => item.childSessionId)
          .join(",")}
        data-running-subagent-work-ids={(snapshot?.backgroundWorks ?? [])
          .filter((work) => work.kind === "subagent" && work.status === "running")
          .map((work) => work.childSessionId ?? work.workId)
          .join(",")}
        data-v4-conversation-drop-target="true"
        onDragOver={effects.effectiveDropTargetController?.onDragOver}
        onDragLeave={effects.effectiveDropTargetController?.onDragLeave}
        onDrop={effects.effectiveDropTargetController?.onDrop}
        className={cn(
          "relative flex h-full min-h-0 flex-col",
          compactForRemoteControl && "min-w-0",
        )}
      >
        {effects.effectiveDropTargetController?.active ? (
          <div className="pointer-events-none absolute inset-0 z-50 flex items-center justify-center bg-accent/55 backdrop-blur-sm">
            <div className="flex items-center gap-2 rounded-full border border-border bg-accent px-4 py-2 text-ui-base text-foreground shadow-sm">
              <Hand className="size-4 text-foreground" />
              <span>
                {intl.formatMessage({
                  id:
                    effects.effectiveDropTargetController.kind === "workspace"
                      ? "chat.composer.workspaceFileDragHint"
                      : "chat.attachments.dragHint",
                })}
              </span>
            </div>
          </div>
        ) : null}
        <ConversationHeader
          title={snapshot?.meta.title ?? ""}
          onClosePane={onClosePane}
          workspaceBadge={workspaceBadge}
        />
        <div
          ref={conversationLayoutContainerRef}
          className={cn(
            "@container/conversation relative flex min-h-0 flex-1 flex-col",
            compactForRemoteControl && "min-w-0",
          )}
        >
          <SessionShareControls
            sessionId={sessionId}
            readOnly={readOnly}
            compactForRemoteControl={compactForRemoteControl}
            intl={intl}
            sharePreflightState={sharePreflightState}
            sharePublishState={sharePublishState}
          />
          {readOnly && sendAndSlash.controlLastError ? (
            <div
              role="alert"
              data-testid="v4-subagent-readonly-error"
              className="mx-4 mt-3 rounded-lg border border-border bg-surface-hover px-3 py-2 text-ui-base text-destructive"
            >
              {sendAndSlash.controlLastError.message}
            </div>
          ) : null}
          {erroredSessionId && remoteAvailable ? (
            <SessionSubscriptionErrorPanel
              error={
                state.lastError
                  ? formatConversationSubscriptionError(intl, state.lastError)
                  : intl.formatMessage({ id: "chat.error.connectionLost" })
              }
              sessionId={erroredSessionId}
              workspacePath={workspacePath}
              onReconnect={timelineAndFileActions.handleRetrySubscribe}
            />
          ) : (
            <SessionPluginReferenceIconBoundary
              enabled={effects.pluginReferenceIconsEnabled}
              remoteSessionId={remoteSessionId}
              sessionId={sessionId}
              workspaceIdentity={workspaceIdentity}
              workspacePath={workspacePath}
            >
              <BotGroupDeliveryProvider
                taskId={sessionId}
                workspacePath={workspacePath}
                workspaceIdentity={workspaceIdentity}
              >
                <ForkDestinationContext.Provider
                  value={timelineAndFileActions.forkDestinationValue}
                >
                  <ConversationTimeline
                    compactForRemoteControl={compactForRemoteControl}
                    scrollToBottomActionRef={timelineScrollToBottomRef}
                    scrollToQueryActionRef={timelineScrollToQueryRef}
                    selectionPanelLayoutContainerRef={conversationLayoutContainerRef}
                    rows={timelineRows}
                    pendingGuides={timelinePendingGuides}
                    apiRetry={timelineSnapshot?.control.apiRetry ?? null}
                    totalCount={timelineSnapshot?.rows.totalCount ?? 0}
                    sessionKey={sessionId ?? "draft"}
                    scrollMemoryKey={effects.timelineScrollMemoryKey}
                    rowContext={rowContext}
                    onFork={
                      timelineAndFileActions.forkActionsEnabled
                        ? timelineAndFileActions.handleFork
                        : undefined
                    }
                    onRetry={retryActionsEnabled ? timelineAndFileActions.handleRetry : undefined}
                    onFeedbackChange={
                      !readOnly && !selectionSideChat && sessionId
                        ? timelineAndFileActions.handleAssistantFeedback
                        : undefined
                    }
                    onEdit={
                      editActionsEnabled && ENABLE_COMPOSER_EDIT_MODE
                        ? composerEditCtrl.handleBeginComposerEdit
                        : undefined
                    }
                    onInlineEdit={
                      editActionsEnabled && !ENABLE_COMPOSER_EDIT_MODE
                        ? timelineAndFileActions.handleEdit
                        : undefined
                    }
                    canLoadOlder={timelineSnapshot ? hasOlderRows(timelineSnapshot) : false}
                    loadingOlder={timelineSnapshot ? state.loadingOlder : false}
                    onLoadOlder={timelineAndFileActions.handleLoadOlder}
                    onLoadAllOlder={timelineAndFileActions.handleLoadAllOlder}
                    turnNavigatorDirectoryRevision={state.turnNavigatorDirectoryRevision}
                    bottomDock={conversationBottomDock}
                    hideTurnNavigator={
                      sharePreflightState.shareSelectionPanelVisible && !compactForRemoteControl
                    }
                    backgroundScrollLocked={false}
                    headerSlot={timelineHeaderSlot}
                    emptyState={timelineEmptyState}
                    // 浮窗形态只露出底部输入区，空会话也必须贴底，不能居中。
                    centerEmptyStateWithDock={isDraft && !effects.isFloatingPresentation}
                    floatingComposerDock={effects.isFloatingPresentation}
                    onComposerDockHeightChange={
                      effects.isFloatingPresentation && focused
                        ? effects.panePresentation.reportComposerDockHeight
                        : undefined
                    }
                    onLatestTurnSummaryChange={
                      effects.isFloatingPresentation && focused
                        ? effects.handleFloatingLatestTurnSummaryChange
                        : undefined
                    }
                    compactEmptyStateWithDock={compactForRemoteControl}
                    conversationFindQuery={!isDraft && focused ? conversationFindQuery : ""}
                    conversationFindActiveIndex={
                      !isDraft && focused ? conversationFindActiveIndex : -1
                    }
                    conversationFindNavigationRequestId={
                      !isDraft && focused ? conversationFindNavigationRequestId : 0
                    }
                    onConversationFindMatchStateChange={
                      !isDraft && focused ? onConversationFindMatchStateChange : undefined
                    }
                    searchResultHighlightRequest={isDraft ? null : searchResultHighlightRequest}
                    onSearchResultHighlightDone={onSearchResultHighlightDone}
                    sessionPhase={isDraft ? undefined : snapshot?.control.phase}
                    selectionActions={
                      !isDraft &&
                      sessionId &&
                      !readOnly &&
                      !selectionSideChat &&
                      !isMobileTextInputViewport
                        ? {
                            enabled: resolveConversationSelectionTooltipEnabled({
                              selectionActionsEnabled: focused && !effects.blockingInteractionId,
                              partialShareActive: sharePreflightState.shareActive,
                            }),
                            sideActionDisabled: effects.selectionSideActionBlocked,
                            commentEnabled: selectionCommentSupported,
                            annotationWorkspaceKey: workspaceKey,
                            onAddToCurrentTask:
                              selectionSideAndSlash.handleAddSelectionToCurrentTask,
                            onAskInSideChat:
                              selectionSideAndSlash.handleOpenSelectionSideConversation,
                          }
                        : undefined
                    }
                  />
                </ForkDestinationContext.Provider>
              </BotGroupDeliveryProvider>
            </SessionPluginReferenceIconBoundary>
          )}
        </div>
        {fullAccessModeConfirmDialog}
      </div>
    </PluginUiSessionProvider>
  );
}
