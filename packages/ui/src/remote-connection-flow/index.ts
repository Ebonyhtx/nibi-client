import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import {
  type ConnectionProfile,
  type RemoteTarget,
  type SourceServerRunningTask,
} from "@nibi/shared";
import { useCancelPendingRemoteConnection } from "@/hooks/useCancelPendingRemoteConnection.js";
import { useConfirmDialogStore } from "@/store/confirmDialogStore.js";
import { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import { useRemoteConnectionForm } from "@/hooks/useRemoteConnectionForm.js";
import { useRemoteConnectionLogs } from "@/hooks/useRemoteConnectionLogs.js";
import { useSourceServerManagementSnapshot } from "@/hooks/useSourceServerManagementSnapshot.js";
import { useSourceServerOperationLogs } from "@/hooks/useSourceServerOperationLogs.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { getErrorMessage } from "@/lib/errorMessage.js";
import {
  findPreferredSourceConnectionProfile,
  profileMatchesRemoteTarget,
} from "@/lib/remoteConnectionWizard.js";
import { isRemoteConnectionFlowActive } from "@/lib/remoteConnectionDialogState.js";
import { type UserActionHandle } from "@/lib/userActionTelemetry.js";
import { useRemoteBoundaryAcknowledgement } from "@/RemoteConnectionDialogContent.js";
import { type RemoteWizardStep } from "@/RemoteConnectionWizardChrome.js";
import { useRemoteWorkspaceSessionStore } from "@/store/remoteWorkspaceSessionStore.js";
import { useBaseWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import {
  normalizeRemoteConnectionOptions,
  type RemoteConnectionFlowOptions,
} from "@/remote-connection-flow/contract.js";
import {
  pickRemoteFormSetters,
  pickRemoteFormSnapshot,
  type RemoteConnectionCompletionIntent,
} from "@/remote-connection-flow/remoteConnectionHelpers.js";
import {
  executeCloseDialog,
  runRequiredServerUpdate,
  runResumeBackgroundAction,
  type RemoteConnectionActionContext,
} from "@/remote-connection-flow/remoteConnectionActions.js";
import {
  runAcceptOpenIntentAction,
  runApplyKindPreferenceAction,
  runApplyPreferredTargetAction,
  runBackToConnectionAction,
  runCancelConnectionAction,
  runCancelInstallAction,
  runCancelSessionAction,
  runConfirmInstallAction,
  runConnectAction,
  runReinstallServerAction,
  runSelectDirectoryAction,
  runSelectRemoteProfileAction,
  runStartPendingRemoteConnectionAction,
  runUpgradeRequiredServerAction,
} from "@/remote-connection-flow/remoteProfileIntentActions.js";
import { buildRemoteConnectionFlowResult } from "@/remote-connection-flow/remoteStepPropsBuilders.js";
export type { RemoteConnectionFlowOptions } from "@/remote-connection-flow/contract.js";

export function useRemoteConnectionFlow(options: RemoteConnectionFlowOptions) {
  const {
    openIntentId,
    completion,
    onDeviceConnected,
    onCancelled,
    onConnect,
    onConnectionReady,
    onSelectProject,
    onCancelSession,
    localWorkspacePath,
    controlledOpen,
    onOpenChange,
    isWindowsDesktop,
    remoteWorkspaceSessions,
    onFlowActiveChange,
    onFlowRequestIdChange,
    onFlowTargetChange,
    preferredKind,
    preferredWslDistro,
    preferredSourceServerId,
    preferredProfileId,
    preferredDirectoryPath,
    preferredTarget,
    onProjectIntentCleared,
    initialFailure,
  } = normalizeRemoteConnectionOptions(options);
  const addingDevice =
    completion === "device-management" &&
    !preferredSourceServerId &&
    !preferredProfileId &&
    !preferredTarget;
  const { intl, locale } = useNibiIntl();
  const confirmDialog = useConfirmDialog();
  const acknowledgeBoundary = useRemoteBoundaryAcknowledgement();
  const cancelPendingRemoteConnection = useCancelPendingRemoteConnection();
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const minimizedRef = useRef(false);
  const confirmationPending = useConfirmDialogStore((state) => Boolean(state.pendingRequest));
  const [discardPending, setDiscardPending] = useState(false);
  const [completionRunning, setCompletionRunning] = useState(false);
  const [blockedCompletion, setBlockedCompletion] = useState<(() => Promise<void>) | null>(null);
  useEffect(() => {
    if (confirmationPending || discardPending || !blockedCompletion) return;
    // 在关闭确认的 owner 处理完选择后重入，避免确认关闭与完成回调抢跑。
    setBlockedCompletion(null);
    const epoch = entryEpochRef.current;
    setCompletionRunning(true);
    void blockedCompletion()
      .catch((cause) => {
        if (entryEpochRef.current !== epoch) return;
        setError(getErrorMessage(cause));
        setCurrentStep("connecting");
        applyOpenState(true);
      })
      .finally(() => {
        if (entryEpochRef.current === epoch) setCompletionRunning(false);
      });
  }, [confirmationPending, discardPending, blockedCompletion]);
  const pendingBackgroundCompletion = useRef<(() => Promise<void>) | null>(null);
  const [backgroundReady, setBackgroundReady] = useState(false);
  const [aliasCredentialsPending, setAliasCredentialsPending] = useState(false);
  const activeRequestIdRef = useRef<string | null>(null);
  const entryEpochRef = useRef(0);
  const refreshingIntentRef = useRef<number | null>(null);
  const [refreshingIntent, setRefreshingIntent] = useState(false);
  const consumedOpenIntentIdRef = useRef<number | undefined>(undefined);
  const activeTraceRef = useRef<{ requestId: string; trace: UserActionHandle } | null>(null);
  const cancelActiveTrace = useCallback(() => {
    const active = activeTraceRef.current;
    activeTraceRef.current = null;
    active?.trace.cancel();
  }, []);
  useEffect(() => cancelActiveTrace, [cancelActiveTrace]);
  const [cancelled, setCancelled] = useState(false);
  const [error, setError] = useState("");
  const [errorCode, setErrorCode] = useState<string>();
  const [rawError, setRawError] = useState<string>();
  // 0 表示尚未提交；每次提交校验失败递增，表单据此显示内联错误并聚焦第一个出错字段（RDUX-27）。
  const [validationAttempt, setValidationAttempt] = useState(0);
  const [focusCredentials, setFocusCredentials] = useState(false);
  const [directoryPath, setDirectoryPath] = useState("");
  const consumedKindPreferenceRef = useRef<string | null>(null);
  const [step, setCurrentStep] = useState<RemoteWizardStep>("device");
  // Root 常驻挂载，设置入口的首帧也直接展示分类表单，不等待 effect 隐藏旧选择屏。
  const currentStep = addingDevice && step === "device" ? "settings" : step;
  const ownsConnectedSessionRef = useRef(false);
  const [connectedSessionId, setConnectedSessionIdState] = useState<string | null>(null);
  const connectedSessionIdRef = useRef<string | null>(null);
  const setConnectedSessionId = useCallback((sessionId: string | null) => {
    connectedSessionIdRef.current = sessionId;
    setConnectedSessionIdState(sessionId);
  }, []);
  const [connectingRequestId, setConnectingRequestId] = useState<string | null>(null);
  const [pendingRemoteTarget, setPendingRemoteTarget] = useState<RemoteTarget | null>(null);
  const [pendingInstallConfirmation, setPendingInstallConfirmation] = useState<RemoteTarget | null>(
    null,
  );
  const [upgradeProfileId, setUpgradeProfileId] = useState<string | null>(null);
  const [upgradeLoading, setUpgradeLoading] = useState(false);
  const [pendingForceUpdate, setPendingForceUpdate] = useState<{
    tasks?: SourceServerRunningTask[];
  } | null>(null);
  const forceDecisionRef = useRef<((confirmed: boolean) => void) | null>(null);
  const settleForceUpdate = (confirmed: boolean) => {
    const resolve = forceDecisionRef.current;
    forceDecisionRef.current = null;
    setPendingForceUpdate(null);
    resolve?.(confirmed);
  };
  useEffect(
    () => () => {
      forceDecisionRef.current?.(false);
      forceDecisionRef.current = null;
    },
    [],
  );
  const [recognizedDeviceName, setRecognizedDeviceName] = useState<string | undefined>();
  const [recognizedSourceServerId, setRecognizedSourceServerId] = useState<string | undefined>();
  const [
    remoteConversationWorkspaceBySourceServerId,
    setRemoteConversationWorkspaceBySourceServerId,
  ] = useState<Record<string, { workspacePath: string; lastResolvedAt: number }>>({});
  /** 当前连接使用的线路名（SSH alias / 线路 displayName）；无名线路由消费方回退 user@host:port。 */
  const [activeProfileName, setActiveProfileName] = useState<string | undefined>();
  const consumedPreferredSourceServerIdRef = useRef<string | null>(null);
  const consumedPreferredProfileIdRef = useRef<string | null>(null);
  const consumedPreferredTargetRef = useRef<RemoteTarget | null>(null);
  const pendingCompletionIntentRef = useRef<RemoteConnectionCompletionIntent>({});
  const [selectingDirectory, setSelectingDirectory] = useState(false);
  const selectingDirectoryRef = useRef(false);
  const { connectionLogs, resetConnectionLogs } = useRemoteConnectionLogs(connectingRequestId);
  const open = controlledOpen ?? uncontrolledOpen;
  const form = useRemoteConnectionForm({
    open,
    isWindowsDesktop,
    preferredKind,
    preferredWslDistro,
    preserveDraftOnOpen: true,
    discoverAll: !addingDevice,
  });
  const directoryBrowserServices = useRemoteWorkspaceSessionStore((state) =>
    connectedSessionId ? (state.sessionsById[connectedSessionId]?.services ?? null) : null,
  );
  const baseServices = useBaseWorkspaceServices();
  const sourceManagement = baseServices.sourceServerManagementService;
  // 合同层：管理快照统一走 useSourceServerManagementSnapshot（双事件订阅 + in-flight/queued 队列 + generation 判序），
  // 不再各自手写订阅（§8.1.4 全部消费方收敛为统一 hook）。
  const { snapshot: sourceManagementSnapshot, applySnapshot: applySourceManagementSnapshot } =
    useSourceServerManagementSnapshot(sourceManagement, { enabled: open || minimizedRef.current });
  // RDRI-01：重新安装按“重试”的同一规则定位线路。更新日志只在 Host 报告该线路正在更新时并入，
  // 不新增需要在各重置点清空的向导状态。
  const reinstallProfile = useMemo(() => {
    if (!pendingRemoteTarget || pendingRemoteTarget.kind === "server") return undefined;
    const profiles = (sourceManagementSnapshot?.profiles ?? []).filter(
      (profile) => profile.lifecycleState !== "retired",
    );
    return (
      profiles.find((profile) => profile.profileId === preferredProfileId) ??
      profiles.find((profile) => profileMatchesRemoteTarget(profile, pendingRemoteTarget))
    );
  }, [pendingRemoteTarget, preferredProfileId, sourceManagementSnapshot]);
  const reinstallUpdating = Boolean(
    reinstallProfile &&
    sourceManagementSnapshot?.states.some(
      (state) => state.profileId === reinstallProfile.profileId && state.state === "updating",
    ),
  );
  // 升级与切换远端互斥，二者都走 Host 更新链，向导展示同一线路的操作日志。
  const updateProfileId =
    upgradeProfileId ?? (reinstallUpdating ? (reinstallProfile?.profileId ?? null) : null);
  const { logsByProfileId: sourceOperationLogs } = useSourceServerOperationLogs(
    sourceManagement,
    updateProfileId ? [updateProfileId] : [],
  );
  useEffect(() => {
    if (
      !open &&
      currentStep === "device" &&
      !pendingRemoteTarget &&
      !connectedSessionId &&
      !loading
    ) {
      consumedKindPreferenceRef.current = null;
      consumedPreferredSourceServerIdRef.current = null;
      consumedPreferredProfileIdRef.current = null;
    }
  }, [open, currentStep, pendingRemoteTarget, connectedSessionId, loading]);
  useEffect(() => {
    if (!open) return;
    let disposed = false;
    void baseServices.settingService
      .get()
      .then((settings) => {
        if (!disposed) {
          setRemoteConversationWorkspaceBySourceServerId(
            settings.remoteConversationWorkspaceBySourceServerId ?? {},
          );
        }
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
    };
  }, [baseServices.settingService, open]);
  const flowSnapshot = useMemo(
    () => ({
      currentStep,
      loading,
      connectedSessionId,
    }),
    [connectedSessionId, currentStep, loading],
  );
  const flowActive =
    isRemoteConnectionFlowActive(flowSnapshot) ||
    upgradeLoading ||
    Boolean(blockedCompletion) ||
    completionRunning;

  const backgroundActive = minimizedRef.current;
  useEffect(() => {
    // 后台完成消费后即使 loading/open 都未改变，也必须释放 Root 的入口门禁。
    onFlowActiveChange?.(flowActive || backgroundActive);
  }, [flowActive, backgroundActive, onFlowActiveChange]);

  const updateConnectingRequestId = useCallback(
    (requestId: string | null) => {
      activeRequestIdRef.current = requestId;
      setConnectingRequestId(requestId);
      onFlowRequestIdChange?.(requestId);
    },
    [onFlowRequestIdChange],
  );

  const updatePendingRemoteTarget = useCallback(
    (target: RemoteTarget | null) => {
      setPendingRemoteTarget(target);
      // 已保存 WSL 线路曾只更新连接目标，返回配置却使用空值或上一线路的表单。
      // 在接受目标的同一入口回填两项，省略参数也必须清空旧输入。
      if (target?.kind === "wsl") {
        form.setWslDistro(target.distro ?? "");
        form.setWslUser(target.user ?? "");
      }
      // 在 onConnect 前同步告知通知层；最小化不清空目标，退出或改选沿用同一清理入口。
      onFlowTargetChange?.(target);
    },
    [onFlowTargetChange, form.setWslDistro, form.setWslUser],
  );
  useEffect(() => () => onFlowTargetChange?.(null), [onFlowTargetChange]);

  const applyOpenState = (nextOpen: boolean) => {
    onOpenChange?.(nextOpen);
    if (controlledOpen === undefined) {
      setUncontrolledOpen(nextOpen);
    }
  };

  const resetFeedback = () => {
    setCancelled(false);
    setError("");
    setErrorCode(undefined);
    setRawError(undefined);
    setValidationAttempt(0);
  };

  const resetDirectorySelectionState = useCallback(() => {
    selectingDirectoryRef.current = false;
    setSelectingDirectory(false);
  }, []);

  const handleCancelSession = useCallback(
    (sessionId: string) => runCancelSessionAction(onCancelSession, sessionId),
    [onCancelSession],
  );

  const formSnapshot = pickRemoteFormSnapshot(form);
  const formSetters = pickRemoteFormSetters(form);

  const getActionContext = (): RemoteConnectionActionContext => ({
    intl,
    openIntentId,
    completion,
    localWorkspacePath,
    addingDevice,
    preferredProfileId,
    onConnect,
    onCancelSession,
    onSelectProject,
    onConnectionReady,
    onDeviceConnected,
    onCancelled,
    onProjectIntentCleared,
    sourceManagement,
    sourceManagementSnapshot,
    applySourceManagementSnapshot,
    loadCredential: baseServices.credentialService.load,
    confirmDialog,
    acknowledgeBoundary,
    cancelPendingRemoteConnection,
    minimizedRef,
    pendingBackgroundCompletion,
    activeRequestIdRef,
    entryEpochRef,
    refreshingIntentRef,
    activeTraceRef,
    ownsConnectedSessionRef,
    connectedSessionIdRef,
    forceDecisionRef,
    consumedKindPreferenceRef,
    consumedPreferredSourceServerIdRef,
    consumedPreferredProfileIdRef,
    consumedPreferredTargetRef,
    pendingCompletionIntentRef,
    selectingDirectoryRef,
    loading,
    upgradeLoading,
    currentStep,
    connectedSessionId,
    connectingRequestId,
    pendingRemoteTarget,
    pendingInstallConfirmation,
    upgradeProfileId,
    recognizedDeviceName,
    activeProfileName,
    reinstallProfile,
    selectedSshConfigAlias: form.selectedSshConfigAlias,
    formSnapshot,
    formSetters,
    resetDraft: form.resetDraft,
    setLoading,
    setCompletionRunning,
    setBlockedCompletion,
    setBackgroundReady,
    setAliasCredentialsPending,
    setRefreshingIntent,
    setCancelled,
    setError,
    setErrorCode,
    setRawError,
    setValidationAttempt,
    setFocusCredentials,
    setDirectoryPath,
    setCurrentStep,
    setConnectedSessionId,
    setPendingInstallConfirmation,
    setUpgradeProfileId,
    setUpgradeLoading,
    setPendingForceUpdate,
    setRecognizedDeviceName,
    setRecognizedSourceServerId,
    setActiveProfileName,
    settleForceUpdate,
    cancelActiveTrace,
    updateConnectingRequestId,
    updatePendingRemoteTarget,
    applyOpenState,
    resetFeedback,
    resetDirectorySelectionState,
    setSelectingDirectory,
    setDiscardPending,
    resetConnectionLogs,
    handleCancelSession,
    closeDialog: (closeOptions) => executeCloseDialog(getActionContext(), closeOptions),
    onOpenChangeToTrue: () => {
      minimizedRef.current = false;
      applyOpenState(true);
    },
  });

  const closeDialog = useCallback(
    (closeOptions?: { preserveSession?: boolean; keepOpen?: boolean }) =>
      executeCloseDialog(getActionContext(), closeOptions),
    [
      addingDevice,
      cancelActiveTrace,
      cancelPendingRemoteConnection,
      connectedSessionId,
      connectingRequestId,
      currentStep,
      handleCancelSession,
      loading,
      resetDirectorySelectionState,
      updateConnectingRequestId,
      updatePendingRemoteTarget,
    ],
  );

  const updateRequiredServer = useCallback(
    (profileId: string, target: Exclude<RemoteTarget, { kind: "server" }>) =>
      runRequiredServerUpdate(getActionContext(), profileId, target),
    [applySourceManagementSnapshot, confirmDialog, intl, sourceManagement, upgradeLoading],
  );

  const handleConnect = () => runConnectAction(getActionContext());

  const handleConfirmInstall = useCallback(
    () => runConfirmInstallAction(getActionContext()),
    [pendingInstallConfirmation, loading],
  );

  const handleCancelInstall = useCallback(
    () => runCancelInstallAction(getActionContext()),
    [closeDialog, completion, onCancelled],
  );

  const handleCancelConnection = useCallback(
    () => runCancelConnectionAction(getActionContext()),
    [
      cancelActiveTrace,
      cancelPendingRemoteConnection,
      closeDialog,
      completion,
      onCancelled,
      updateConnectingRequestId,
    ],
  );

  const handleStartPendingRemoteConnection = useCallback(
    (automaticServerUpdateAttempted = false) =>
      runStartPendingRemoteConnectionAction(getActionContext(), automaticServerUpdateAttempted),
    [handleConnect, pendingRemoteTarget],
  );

  const handleUpgradeRequiredServer = useCallback(
    () => runUpgradeRequiredServerAction(getActionContext(), handleStartPendingRemoteConnection),
    [
      handleStartPendingRemoteConnection,
      pendingRemoteTarget,
      upgradeProfileId,
      updateRequiredServer,
    ],
  );

  const handleReinstallServer = useCallback(
    () => runReinstallServerAction(getActionContext()),
    [
      activeProfileName,
      confirmDialog,
      handleStartPendingRemoteConnection,
      intl,
      pendingRemoteTarget,
      recognizedDeviceName,
      reinstallProfile,
      updateRequiredServer,
    ],
  );

  const handleBackToConnection = useCallback(
    () => runBackToConnectionAction(getActionContext()),
    [connectedSessionId, onCancelSession, updateConnectingRequestId],
  );

  const handleSelectDirectory = useCallback(
    (path: string) => runSelectDirectoryAction(getActionContext(), path),
    [
      connectedSessionId,
      localWorkspacePath,
      onSelectProject,
      resetDirectorySelectionState,
      updateConnectingRequestId,
      updatePendingRemoteTarget,
    ],
  );

  const acceptOpenIntent = useEffectEvent(() => runAcceptOpenIntentAction(getActionContext()));
  useEffect(() => {
    if (!open || openIntentId === undefined || consumedOpenIntentIdRef.current === openIntentId)
      return;
    consumedOpenIntentIdRef.current = openIntentId;
    // Root 用 flowActive 拒绝新增意图；显式替换已有 openIntentId 仍需撤销等待中的完成动作。
    if (isRemoteConnectionFlowActive(flowSnapshot) || upgradeLoading) return;
    acceptOpenIntent();
  }, [open, openIntentId, flowActive]);

  const applyKindPreference = useEffectEvent(() =>
    runApplyKindPreferenceAction(getActionContext(), {
      preferredKind,
      preferredWslDistro,
      availableKinds: form.availableKinds,
    }),
  );
  useEffect(() => {
    if (!open || !preferredKind || preferredTarget || preferredProfileId || preferredSourceServerId)
      return;
    const key = `${preferredKind}:${preferredWslDistro ?? ""}`;
    if (consumedKindPreferenceRef.current === key) return;
    consumedKindPreferenceRef.current = key;
    applyKindPreference();
  }, [
    open,
    preferredKind,
    preferredWslDistro,
    preferredTarget,
    preferredProfileId,
    preferredSourceServerId,
    openIntentId,
  ]);

  const applyPreferredTarget = useEffectEvent((target: RemoteTarget) =>
    runApplyPreferredTargetAction(getActionContext(), {
      target,
      preferredDirectoryPath,
      initialFailure,
    }),
  );
  useEffect(() => {
    if (
      !open &&
      currentStep === "device" &&
      !pendingRemoteTarget &&
      !connectedSessionId &&
      !loading
    )
      consumedPreferredTargetRef.current = null;
    if (
      !open ||
      !preferredTarget ||
      preferredProfileId ||
      loading ||
      connectedSessionId ||
      consumedPreferredTargetRef.current === preferredTarget
    )
      return;
    consumedPreferredTargetRef.current = preferredTarget;
    applyPreferredTarget(preferredTarget);
  }, [
    open,
    preferredTarget,
    preferredProfileId,
    loading,
    connectedSessionId,
    currentStep,
    pendingRemoteTarget,
    openIntentId,
  ]);

  const openPreferredSourceDirectory = useEffectEvent((profile: ConnectionProfile) => {
    runSelectRemoteProfileAction(getActionContext(), profile, undefined, {
      directToDirectory: true,
    });
  });
  const openPreferredProfile = useEffectEvent((profile: ConnectionProfile) => {
    runSelectRemoteProfileAction(getActionContext(), profile, preferredDirectoryPath, {
      directToDirectory: true,
      initialFailure,
    });
  });

  useEffect(() => {
    if (
      !open ||
      !preferredProfileId ||
      refreshingIntentRef.current !== null ||
      loading ||
      connectedSessionId ||
      consumedPreferredProfileIdRef.current === preferredProfileId ||
      !sourceManagementSnapshot
    ) {
      return;
    }
    const profile = sourceManagementSnapshot.profiles.find(
      (candidate) =>
        candidate.profileId === preferredProfileId && candidate.lifecycleState !== "retired",
    );
    if (!profile) return;

    consumedPreferredProfileIdRef.current = preferredProfileId;
    openPreferredProfile(profile);
  }, [
    connectedSessionId,
    loading,
    open,
    openIntentId,
    preferredProfileId,
    refreshingIntent,
    sourceManagementSnapshot,
  ]);

  useEffect(() => {
    if (
      !open ||
      !preferredSourceServerId ||
      refreshingIntentRef.current !== null ||
      loading ||
      connectedSessionId ||
      consumedPreferredSourceServerIdRef.current === preferredSourceServerId ||
      !sourceManagementSnapshot
    ) {
      return;
    }
    const profile = findPreferredSourceConnectionProfile(
      sourceManagementSnapshot,
      preferredSourceServerId,
    );
    if (!profile) return;

    // Bug 原因：侧栏设备组虽然已知 sourceServerId，弹窗入口过去只接受连接类型，
    // 打开后只能重置到设备首屏。这里一次性消费设备意图，并复用设备卡既有直达目录链路。
    consumedPreferredSourceServerIdRef.current = preferredSourceServerId;
    openPreferredSourceDirectory(profile);
  }, [
    connectedSessionId,
    loading,
    open,
    openIntentId,
    preferredSourceServerId,
    refreshingIntent,
    sourceManagementSnapshot,
  ]);

  const resumeOpenedBackground = useEffectEvent(() => {
    // 普通入口只更新受控 open，曾绕过后台恢复，导致已完成结果挂在没有继续入口的连接页。
    // 复用同一恢复动作：在途时解除后台标记，完成后一次消费结果，保留取消与代际保护。
    if (minimizedRef.current) runResumeBackgroundAction(getActionContext());
  });
  useEffect(() => {
    if (open) resumeOpenedBackground();
  }, [open]);
  return buildRemoteConnectionFlowResult({
    actionCtx: getActionContext(),
    open,
    cancelled,
    error,
    errorCode,
    rawError,
    validationAttempt,
    focusCredentials,
    backgroundReady,
    aliasCredentialsPending,
    pendingInstallConfirmation,
    pendingForceUpdate,
    preferredKind,
    preferredWslDistro,
    preferredSourceServerId,
    preferredTarget,
    recognizedSourceServerId,
    availableKinds: form.availableKinds,
    directoryPath,
    selectingDirectory,
    remoteConversationWorkspaceBySourceServerId,
    discoveryLoading: form.discoveryLoading,
    discoveryError: form.discoveryError,
    remoteWorkspaceSessions,
    initialFailure,
    updateProfileId,
    connectionLogs,
    sourceOperationLogs,
    locale,
    form,
    directoryBrowserServices,
    handleConnect,
    handleConfirmInstall,
    handleCancelInstall,
    handleCancelConnection,
    handleStartPendingRemoteConnection,
    handleUpgradeRequiredServer,
    handleReinstallServer,
    handleBackToConnection,
    handleSelectDirectory,
  });
}
