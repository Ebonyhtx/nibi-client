import { useCallback, useMemo, useRef } from "react";
import type { ConversationSnapshot } from "@nibi/shared/nibi-protocol-v4";
import { useSessionRuntimeRestart } from "@/app-shell/useWorkspaceSessionReload.js";
import { useOptionalPlatform } from "@/hooks/usePlatform.js";
import { useComposerClientNamespace, useServices } from "@/hooks/useServices.js";
import { useSettings } from "@/hooks/useSettingService.js";
import { useSlashCommands } from "@/hooks/useSlashCommands.js";
import { useWorkspaceHomePath } from "@/hooks/useWorkspaceHomePath.js";
import { useBaseWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { useIsMobileTextInputViewport } from "@/lib/mobileTextInput.js";
import { useTaskWorktreePlacement } from "@/managed-worktrees/index.js";
import { useOptionalProjectDirectory } from "@/project-sidebar/index.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { useOptionalTabStore } from "@/store/TabStoreProvider.js";
import { useAgentRuntimeExitNotice } from "@/v4/AgentRuntimeExitBanner.js";
import { resolveComposerScope } from "@/v4/composer/composerDraftStore.js";
import { createComposerSubmissionConfig } from "@/v4/composer/composerSubmissionConfig.js";
import { resolveAppFollowupMode } from "@/v4/composer/followupModeSettings.js";
import { useDraftConfigControl } from "@/v4/composer/useDraftConfigControl.js";
import { useDraftModelReadinessGate } from "@/v4/composer/useDraftModelReadinessGate.js";
import type { ConversationComposerSendResult } from "@/v4/ConversationComposer.js";
import { useFullAccessModeConfirmation } from "@/v4/FullAccessModeConfirmDialog.js";
import { useRemoteConversationAvailable } from "@/v4/RemoteConversationAvailability.js";
import { useConversationProjection } from "@/v4/useConversationProjection.js";
import { useV4Conversation } from "@/v4/V4ConversationContext.js";
import {
  ENABLE_COMPOSER_EDIT_MODE,
  ENABLE_QUEUE_EDIT_LOCK,
  SessionPaneView,
  resolveQueuedComposerRestore,
  shouldRestoreQueuedComposerFromAck,
  useComposerEditController,
  useConversationSharePreflight,
  useConversationSharePublish,
  useDraftAndModelLifecycle,
  useQueueItemOperations,
  useSelectionSideAndSlashCommands,
  useSendAndSlashFlow,
  useSessionLeaseBinding,
  useSessionPaneEffects,
  useSessionPaneLease,
  useSessionPaneViewModel,
  useTimelineAndFileActions,
  useV4CommandDispatcher,
  useWorkflowPaneModel,
  type QueuedComposerRestoreTarget,
  type SessionPaneProps,
} from "./session-pane/index.js";

export {
  ENABLE_COMPOSER_EDIT_MODE,
  ENABLE_QUEUE_EDIT_LOCK,
  resolveQueuedComposerRestore,
  shouldRestoreQueuedComposerFromAck,
  useSessionPaneLease,
  type QueuedComposerRestoreTarget,
  type SessionPaneProps,
};

/**
 * 单 pane 竖切：订阅 → 渲染 rows → composer 发送 / stop（06-ui §SessionPane）。
 *
 * React 性能（vercel-react-best-practices）：
 * - 叶子组件（Header/Timeline/QueuePanel/InputControls/Composer/GoalBanner）均 memo；
 * - 所有回调用 useCallback 且**不依赖高频变化的 snapshot**——snapshot/composer 文本经 ref 读取，
 *   使回调在流式增量期间保持稳定引用，避免把新函数灌进 memo 子组件触发无谓重渲染；
 * - 模型表单的本地输入 state 下沉到对应子组件，输入时不牵动整个 pane。
 *
 * 编排 hook 拆在 ./session-pane/；本文件只负责按依赖顺序把它们接起来，再交给 SessionPaneView。
 */
export function SessionPane(props: SessionPaneProps) {
  const {
    paneId,
    sessionId,
    openTrigger,
    rootSessionId,
    readOnly: workspaceReadOnly = false,
    selectionSideChat = false,
    activeSelectionSideChatSessionId = null,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    isDesktop = false,
    compactForRemoteControl = false,
    provider,
    onSessionCreated,
    onSelectionSideChatUnavailable,
    focused = true,
    allowEscapeStopOutsidePane = false,
    telemetryVisible = true,
    onDropTargetControllerChange,
    onOpenBrowserUrl,
    onAutoOpenAssistantPptx,
    onOpenSubagentSession,
    onOpenSubagentDirectory,
    onSyncSubagentSessionTabs,
    onOpenSelectionSideChat,
    onOpenPlanDetail,
    onOpenWorkflowRun,
    onOpenWorkflowArtifact,
    onOpenWorkflowRunDirectory,
    onOpenWorkflowActorSession,
    onOpenWorkflowWorkspace,
  } = props;

  const paneRef = useRef<HTMLDivElement>(null);
  const conversationLayoutContainerRef = useRef<HTMLDivElement>(null);
  const remoteAvailable = useRemoteConversationAvailable();
  const {
    layer,
    sendCommand,
    attachmentPut,
    attachmentRead,
    attachmentReadRange,
    onRuntimeRestart,
    onRuntimeLifecycle,
    onRuntimeExited,
    fileChanges,
    fileRewindPreview,
  } = useV4Conversation();
  const platform = useOptionalPlatform();
  const { conversationShareService, modelSelectionService, nibiSessionService, nibiTaskService } =
    useServices();
  const { intl, locale } = useNibiIntl();
  const runtimeExitNotice = useAgentRuntimeExitNotice({ onRuntimeExited, onRuntimeRestart });
  const taskRestart = useSessionRuntimeRestart(
    workspacePath,
    sessionId,
    remoteSessionId,
    workspaceIdentity,
  );
  const slashCommands = useSlashCommands(workspacePath, workspaceIdentity);
  const baseWorkspaceServices = useBaseWorkspaceServices();
  const composerClientNamespace = useComposerClientNamespace();
  const composerProjectId = useNibiSessionStore(
    (store) => store.getWorkspaceState(workspacePath, workspaceIdentity).draftProjectId,
  );
  const draftWorktreeEnabled = useNibiSessionStore((store) =>
    Boolean(store.getWorkspaceState(workspacePath, workspaceIdentity).draftWorktree),
  );
  const viewWorktreeCreation = useNibiSessionStore((store) => store.viewWorktreeCreation);
  // worktree 被删除后任务按"工作区目录失效"规则只读；判断依据是任务的 worktree，不是 workspace。
  const { worktreeRoot: sessionWorktreeRoot, worktreeAvailable } = useTaskWorktreePlacement({
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    sessionId,
  });
  const readOnly = workspaceReadOnly || !worktreeAvailable;
  const workspaceKey = workspaceIdentity?.trim() || workspacePath;
  // pane 每次重新绑定 Task / 工作区时递增代次：A → B → A 后 sessionId 相同但代次不同。
  // 与 sessionIdRef 一样在渲染期同步，供跨 await 的发送回调读取最新绑定。
  const paneBindingKey = `${workspaceKey}\u0000${sessionId ?? ""}`;
  const paneBindingRef = useRef({ key: paneBindingKey, generation: 0 });
  if (paneBindingRef.current.key !== paneBindingKey) {
    paneBindingRef.current = {
      key: paneBindingKey,
      generation: paneBindingRef.current.generation + 1,
    };
  }
  const newTaskComposerScope = useMemo(
    () => resolveComposerScope(composerProjectId, workspaceIdentity, composerClientNamespace),
    [composerProjectId, workspaceIdentity, composerClientNamespace],
  );
  const composerDraftGeneration = useNibiSessionStore(
    (store) => store.getWorkspaceState(workspacePath, workspaceIdentity).draftFocusVersion,
  );
  const workspaceHomePath = useWorkspaceHomePath({
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
  });

  const [lease, setLease] = useSessionPaneLease(sessionId, layer);
  const state = useConversationProjection(lease);
  const snapshot = state.snapshot;
  // 稳定回调读取的最新值经 ref 透传，避免回调依赖高频变化的 snapshot/文本。
  const snapshotRef = useRef<ConversationSnapshot | null>(snapshot);
  snapshotRef.current = snapshot;
  const newlyCreatedSessionIdRef = useRef<string | null>(null);
  const sessionLeaseReady = lease?.sessionId === sessionId;
  const runtimeReady =
    sessionId === null ||
    (snapshot?.sessionId === sessionId &&
      (!snapshot.runtimeInitialization || snapshot.runtimeInitialization.status === "ready"));
  /**
   * 「让 Nibi 帮我提炼保存」那条用户消息的发送口（docs/dynamic-workflow/transcript-and-notifications.md
   * 「The message the lead sends」）：与中枢的「提升为全局」同一条先例——GUI 写、自动发、用户不再确认。
   *
   * 经 ref 转一手而不是直接引 `handleSendText`：后者定义在本组件更下面（useSendAndSlashFlow），
   * 而 rowContext 的 memo 工厂在**同一次渲染里**就会跑到，直接引会落进 TDZ。ref 在渲染中赋值，点击总在挂载之后。
   */
  const sendTextRef = useRef<((text: string) => Promise<ConversationComposerSendResult>) | null>(
    null,
  );
  const prewarmSessionIdRef = useRef<string | null>(null);
  const timelineScrollToBottomRef = useRef<(() => void) | null>(null);
  const timelineScrollToQueryRef = useRef<
    ((target: { unitIndex: number; rowId: number }) => void) | null
  >(null);
  const focusTimelineToLatest = useCallback(() => {
    timelineScrollToBottomRef.current?.();
  }, []);
  const composerBindingRef = useRef({ sessionId, workspaceKey });
  composerBindingRef.current = { sessionId, workspaceKey };
  const isMobileTextInputViewport = useIsMobileTextInputViewport();

  const effects = useSessionPaneEffects({
    paneId,
    sessionId,
    rootSessionId,
    openTrigger,
    readOnly,
    selectionSideChat,
    activeSelectionSideChatSessionId,
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    remoteSessionId,
    compactForRemoteControl,
    focused,
    telemetryVisible,
    lease,
    sessionLeaseReady,
    state,
    snapshot,
    newlyCreatedSessionIdRef,
    platform,
    attachmentPut,
    onDropTargetControllerChange,
    onAutoOpenAssistantPptx,
    onSyncSubagentSessionTabs,
  });

  const {
    agentStartupAllowed: providerAgentStartupAllowed,
    error: draftModelReadinessError,
    dismissError: dismissDraftModelReadinessError,
    ensureReadyForSend: ensureDraftModelReadyForSend,
    markProviderNotReady: markDraftProviderNotReady,
  } = useDraftModelReadinessGate({
    workspacePath,
    workspaceIdentity,
    provider,
    sessionId,
    modelSelectionService,
  });
  const draftAgentStartupAllowed = providerAgentStartupAllowed && remoteAvailable;

  // Composer 保存下一次 Submission 的 renderer intent；prewarm session 仅承载草稿预热。
  const {
    composerDraft,
    modelSelectionRead,
    draftConfig,
    draftConfigRef,
    resolveInitialDraftConfig,
    handleDraftSelectModel,
    handleDraftSelectThought,
    handleDraftSwitchMode,
    promoteComposerDraft,
    captureAcceptedModelSelection,
    replaceComposerDraft,
    updateComposerContent,
  } = useDraftConfigControl({
    workspacePath,
    workspaceIdentity,
    provider,
    sessionId,
    sessionConfig: runtimeReady && snapshot?.sessionId === sessionId ? snapshot.config : null,
    agentStartupAllowed: draftAgentStartupAllowed,
    modelSelectionService,
  });
  // 根因：完全访问会绕过逐次确认直接读写文件/执行命令/联网外发，菜单误点即可造成不可逆
  // 损失。所有 Composer 模式入口统一在这里拦截，普通模式与离开完全访问仍一步到位。
  const {
    requestModeSwitch: requestModeSwitchWithConfirmation,
    confirmDialog: fullAccessModeConfirmDialog,
  } = useFullAccessModeConfirmation({
    // 读 ref 而不是本次渲染的 draftConfig：确认发生在点击时，必须拿最新模式做同值判断，
    // 也避免外部把 draftConfig 置空时让弹窗接线崩溃。
    currentMode: draftConfigRef.current.mode,
    onApplyModeSwitch: handleDraftSwitchMode,
  });

  const { settings: sharedSettings } = useSettings();
  const appFollowupMode = resolveAppFollowupMode(sharedSettings);
  const openSettingsTab = useOptionalTabStore((stateValue) => stateValue.openSettingsTab);
  const projectDirectory = useOptionalProjectDirectory();
  // 发送时同步读取目录事实，不能把目录对象塞进 dispatchCommand 依赖：侧栏每轮刷新都会换引用，
  // 会让所有依赖 dispatchCommand 的回调跟着重建。ref 只读最新已接收的权威组织态。
  const projectDirectoryRef = useRef(projectDirectory);
  projectDirectoryRef.current = projectDirectory;

  const { configCommandBarrier, dispatchCommand, dispatchConfigCas } = useV4CommandDispatcher({
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    rootSessionId,
    selectionSideChat,
    provider,
    remoteAvailable,
    lease,
    snapshotRef,
    prewarmSessionIdRef,
    newTaskComposerScope,
    projectDirectoryRef,
    baseWorkspaceServices,
    conversationTelemetry: effects.conversationTelemetry,
    sendCommand,
    captureAcceptedModelSelection,
  });

  const draftLifecycle = useDraftAndModelLifecycle({
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    remoteSessionId,
    isDesktop,
    compactForRemoteControl,
    provider,
    sessionId,
    paneId,
    remoteAvailable,
    draftAgentStartupAllowed,
    draftWorktreeEnabled,
    appFollowupMode,
    newTaskComposerScope,
    composerDraftGeneration,
    layer,
    onRuntimeRestart,
    onRuntimeLifecycle,
    state,
    snapshot,
    snapshotRef,
    newlyCreatedSessionIdRef,
    platform,
    intl,
    baseWorkspaceServices,
    nibiSessionService,
    nibiTaskService,
    projectDirectory,
    dispatchCommand,
    dispatchConfigCas,
    configCommandBarrier,
    draftControl: {
      draftConfigRef,
      modelSelectionRead,
      resolveInitialDraftConfig,
      handleDraftSelectModel,
      handleDraftSelectThought,
      promoteComposerDraft,
      requestModeSwitchWithConfirmation,
    },
    onSessionCreated,
    prewarmSessionIdRef,
  });

  const { modelSelectionView } = draftLifecycle;
  const createSubmissionFromComposer = useCallback(
    () => createComposerSubmissionConfig(draftConfigRef.current, modelSelectionView),
    [draftConfigRef, modelSelectionView],
  );
  const composerSubmissionReady = useMemo(
    () => createComposerSubmissionConfig(draftConfig, modelSelectionView) !== null,
    [draftConfig, modelSelectionView],
  );

  useSessionLeaseBinding({
    sessionId,
    layer,
    setLease,
    effectiveSessionId: draftLifecycle.effectiveSessionId,
    focused,
    showModelChangeNotice: draftLifecycle.showModelChangeNotice,
    lease,
    snapshot,
    state,
    prewarmBinding: draftLifecycle.prewarmBinding,
    selectionSideChat,
    onSelectionSideChatUnavailable,
  });

  const sharePreflightState = useConversationSharePreflight({
    sessionId,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    compactForRemoteControl,
    snapshot,
    intl,
    conversationShareService,
  });
  const sharePublishState = useConversationSharePublish({
    sessionId,
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    compactForRemoteControl,
    snapshot,
    locale,
    intl,
    conversationShareService,
    shareState: sharePreflightState,
    timelineScrollToBottomRef,
    timelineScrollToQueryRef,
    onOpenBrowserUrl,
  });

  const selectionSideAndSlash = useSelectionSideAndSlashCommands({
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    remoteSessionId,
    sessionId,
    readOnly,
    selectionSideChat,
    activeSelectionSideChatSessionId,
    isMobileTextInputViewport,
    focused,
    blockingInteractionId: effects.blockingInteractionId,
    selectionSideActionBlocked: effects.selectionSideActionBlocked,
    slashCommands,
    modelSelectionView,
    snapshotRef,
    intl,
    nibiSessionService,
    taskRestart: taskRestart.restart,
    handleDraftSwitchMode,
    dispatchCommand,
    onOpenSelectionSideChat,
  });

  const workflowModel = useWorkflowPaneModel({
    workspacePath,
    workspaceIdentity,
    remoteSessionId,
    sessionId,
    rootSessionId,
    readOnly,
    runtimeReady,
    compactForRemoteControl,
    stateStatus: state.status,
    snapshot,
    sendTextRef,
    dispatchCommand,
    onOpenSubagentSession,
    onOpenSubagentDirectory,
    onOpenPlanDetail,
    onOpenWorkflowRun,
    onOpenWorkflowActorSession,
    onOpenWorkflowWorkspace,
    onOpenWorkflowArtifact,
    onOpenWorkflowRunDirectory,
  });

  const composerEditModeIsActiveRef = useRef(false);
  const beginQueueItemEditRef =
    useRef<Parameters<typeof useQueueItemOperations>[0]["beginQueueItemEditRef"]["current"]>(null);
  const queueOps = useQueueItemOperations({
    sessionId,
    workspaceKey,
    snapshotRef,
    composerBindingRef,
    intl,
    dispatchCommand,
    focusTimelineToLatest,
    composerEditModeIsActiveRef,
    beginQueueItemEditRef,
  });

  const composerEditCtrl = useComposerEditController({
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    readOnly,
    selectionSideChat,
    snapshot,
    snapshotRef,
    draftConfig,
    composerDraft,
    modelSelectionView,
    intl,
    dispatchCommand,
    createSubmissionFromComposer,
    clearQueueEditOperation: queueOps.clearQueueEditOperation,
    composerEditLockQueueItem: queueOps.composerEditLockQueueItem,
    composerEditReleaseQueueItem: queueOps.composerEditReleaseQueueItem,
  });
  composerEditModeIsActiveRef.current = composerEditCtrl.composerEditModeIsActiveRef.current;
  beginQueueItemEditRef.current = composerEditCtrl.beginQueueItemEditRef.current;

  const sendAndSlash = useSendAndSlashFlow({
    workspacePath,
    workspaceIdentity,
    workspaceKey,
    sessionId,
    composerProjectId,
    snapshot,
    snapshotRef,
    prewarmBindingRef: draftLifecycle.prewarmBindingRef,
    ensureDraftPrewarmConfigBeforeSendRef: draftLifecycle.ensureDraftPrewarmConfigBeforeSendRef,
    queueEditOperationRef: queueOps.queueEditOperationRef,
    intl,
    baseWorkspaceServices,
    configCommandBarrier,
    dispatchCommand,
    waitForDraftSession: draftLifecycle.waitForDraftSession,
    handleDraftSessionCreated: draftLifecycle.handleDraftSessionCreated,
    reportDraftCreated: draftLifecycle.reportDraftCreated,
    ensureDraftModelReadyForSend,
    markDraftProviderNotReady,
    draftModelReadinessError,
    dismissDraftModelReadinessError,
    captureAcceptedModelSelection,
    createSubmissionFromComposer,
    appSlashCommands: selectionSideAndSlash.appSlashCommands,
    availableSelectionSideSlashCommandNames:
      selectionSideAndSlash.availableSelectionSideSlashCommandNames,
    handleOpenSelectionSideConversationWithPrompt:
      selectionSideAndSlash.handleOpenSelectionSideConversationWithPrompt,
    clearQueueEditOperation: queueOps.clearQueueEditOperation,
    focusTimelineToLatest,
    viewWorktreeCreation,
    openSettingsTab,
  });
  // 上面那个 ref 的唯一赋值点（见 handleSendWorkflowSaveRequest 的说明）。
  sendTextRef.current = sendAndSlash.handleSendText;

  const timelineAndFileActions = useTimelineAndFileActions({
    workspacePath,
    workspaceIdentity,
    sessionId,
    readOnly,
    runtimeReady,
    selectionSideChat,
    compactForRemoteControl,
    focused,
    allowEscapeStopOutsidePane,
    shareActive: sharePreflightState.shareActive,
    sessionWorktreeRoot,
    paneRef,
    lease,
    state,
    snapshot,
    snapshotRef,
    fileChanges,
    fileRewindPreview,
    baseWorkspaceServices,
    intl,
    dispatchCommand,
    onSessionCreated,
    viewWorktreeCreation,
    shareHydratedSessionRef: sharePublishState.shareHydratedSessionRef,
  });

  const viewModel = useSessionPaneViewModel({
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
  });

  return (
    <SessionPaneView
      pane={props}
      state={state}
      snapshot={snapshot}
      lease={lease}
      sessionLeaseReady={sessionLeaseReady}
      runtimeReady={runtimeReady}
      readOnly={readOnly}
      selectionSideChat={selectionSideChat}
      workspaceKey={workspaceKey}
      remoteAvailable={remoteAvailable}
      isMobileTextInputViewport={isMobileTextInputViewport}
      intl={intl}
      fullAccessModeConfirmDialog={fullAccessModeConfirmDialog}
      paneRef={paneRef}
      conversationLayoutContainerRef={conversationLayoutContainerRef}
      timelineScrollToBottomRef={timelineScrollToBottomRef}
      timelineScrollToQueryRef={timelineScrollToQueryRef}
      effects={effects}
      composerEditCtrl={composerEditCtrl}
      sendAndSlash={sendAndSlash}
      timelineAndFileActions={timelineAndFileActions}
      selectionSideAndSlash={selectionSideAndSlash}
      sharePreflightState={sharePreflightState}
      sharePublishState={sharePublishState}
      viewModel={viewModel}
    />
  );
}
