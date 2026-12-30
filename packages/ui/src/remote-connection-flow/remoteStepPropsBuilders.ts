import {
  DEFAULT_REMOTE_ASSET_INSTALL_MODE,
  NIBI_VERSION,
  type ConnectionProfile,
  type RemoteTarget,
  type SourceServerRunningTask,
} from "@nibi/shared";
import type { ComponentProps } from "react";
import type { RemoteConnectionOpenPreference } from "@/app-shell/types.js";
import type { useRemoteConnectionForm } from "@/hooks/useRemoteConnectionForm.js";
import type { useRemoteConnectionLogs } from "@/hooks/useRemoteConnectionLogs.js";
import type { useSourceServerOperationLogs } from "@/hooks/useSourceServerOperationLogs.js";
import {
  collectRemoteFormFieldErrors,
  formatRemoteDraftPreview,
  getRemoteWizardStepCopy,
} from "@/lib/remoteConnectionWizard.js";
import { classifyRemoteConnectionError } from "@/lib/remoteConnectionPresentation.js";
import {
  RemoteConnectionConnectingStep,
  RemoteConnectionDirectoryStep,
  RemoteConnectionSettingsStep,
} from "@/RemoteConnectionDialogContent.js";
import { RemoteConnectionWizardHeader } from "@/RemoteConnectionWizardChrome.js";
import { RemoteConnectionSelection } from "@/remote-connection/RemoteConnectionSelection.js";
import { formatRemoteLinkRailTarget } from "@/remote-connection/RemoteLinkRail.js";
import {
  runRemoteConnectionAttempt,
  runResumeBackgroundAction,
  type RemoteConnectionActionContext,
} from "@/remote-connection-flow/remoteConnectionActions.js";
import {
  runIdentityChangeRetry,
  runSelectRemoteProfileAction,
  runWithConfirmedDiscardAction,
  runCloseRequestAction,
  runHandleOpenChangeAction,
} from "@/remote-connection-flow/remoteProfileIntentActions.js";
import {
  buildQuickOpenDirectoryData,
  buildVisibleConnectionLogs,
  computeReinstallAvailability,
  findCurrentRemoteConnectionState,
  findMatchingRemoteProfileId,
  toDisplayRemoteTarget,
} from "@/remote-connection-flow/remoteConnectionHelpers.js";
import { formatDeviceCardMeta } from "@/RemoteConnectionDialogContent.js";

export interface BuildRemoteConnectionFlowResultParams {
  actionCtx: RemoteConnectionActionContext;
  open: boolean;
  cancelled: boolean;
  error: string;
  errorCode?: string;
  rawError?: string;
  validationAttempt: number;
  focusCredentials: boolean;
  backgroundReady: boolean;
  aliasCredentialsPending: boolean;
  pendingInstallConfirmation: RemoteTarget | null;
  pendingForceUpdate: { tasks?: SourceServerRunningTask[] } | null;
  preferredKind?: RemoteTarget["kind"];
  preferredWslDistro?: string;
  preferredSourceServerId?: string;
  preferredTarget: RemoteTarget | undefined;
  recognizedSourceServerId: string | undefined;
  availableKinds: RemoteTarget["kind"][];
  directoryPath: string;
  selectingDirectory: boolean;
  remoteConversationWorkspaceBySourceServerId: ComponentProps<
    typeof RemoteConnectionSelection
  >["remoteConversationWorkspaceBySourceServerId"];
  discoveryLoading: boolean;
  discoveryError: string;
  remoteWorkspaceSessions: ComponentProps<
    typeof RemoteConnectionSettingsStep
  >["remoteWorkspaceSessions"];
  initialFailure?: RemoteConnectionOpenPreference["initialFailure"];
  updateProfileId: string | null;
  connectionLogs: ReturnType<typeof useRemoteConnectionLogs>["connectionLogs"];
  sourceOperationLogs: ReturnType<typeof useSourceServerOperationLogs>["logsByProfileId"];
  locale: string;
  form: Pick<
    ReturnType<typeof useRemoteConnectionForm>,
    | "wslDistros"
    | "dockerContainers"
    | "dockerAvailable"
    | "sshConfigAliases"
    | "sshConfigAliasesLoading"
    | "sshConfigAliasesError"
    | "currentRuntimeOptionsLoading"
    | "currentRuntimeOptionsError"
    | "refreshDockerContainers"
    | "applySshConfigAlias"
    | "clearSelectedSshConfigAlias"
  >;
  directoryBrowserServices: ComponentProps<typeof RemoteConnectionDirectoryStep>["services"];
  handleConnect: () => Promise<void>;
  handleConfirmInstall: () => void;
  handleCancelInstall: () => void;
  handleCancelConnection: () => void;
  handleStartPendingRemoteConnection: (automaticServerUpdateAttempted?: boolean) => void;
  handleUpgradeRequiredServer: () => Promise<void>;
  handleReinstallServer: () => Promise<void>;
  handleBackToConnection: () => Promise<void>;
  handleSelectDirectory: (path: string) => Promise<void>;
}

export function buildRemoteConnectionFlowResult(params: BuildRemoteConnectionFlowResultParams) {
  const {
    actionCtx,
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
    availableKinds,
    directoryPath,
    selectingDirectory,
    remoteConversationWorkspaceBySourceServerId,
    discoveryLoading,
    discoveryError,
    remoteWorkspaceSessions,
    initialFailure,
    updateProfileId,
    connectionLogs,
    sourceOperationLogs,
    locale,
    form: discoveryForm,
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
  } = params;
  const {
    intl,
    openIntentId,
    currentStep,
    addingDevice,
    completion,
    loading,
    upgradeLoading,
    connectedSessionId,
    pendingRemoteTarget,
    upgradeProfileId,
    preferredProfileId,
    recognizedDeviceName,
    activeProfileName,
    sourceManagementSnapshot,
    reinstallProfile,
    resetDraft,
  } = actionCtx;
  const directoryEpoch = actionCtx.entryEpochRef.current;
  const displayTarget = toDisplayRemoteTarget(pendingRemoteTarget);
  const reinstallAvailable = computeReinstallAvailability({
    reinstallProfile,
    sourceManagementSnapshot,
  });
  const recognizedServer = recognizedSourceServerId
    ? (sourceManagementSnapshot?.servers.find(
        (server) => server.sourceServerId === recognizedSourceServerId,
      ) ?? null)
    : null;
  const visibleConnectionLogs = buildVisibleConnectionLogs({
    connectingRequestId: actionCtx.connectingRequestId,
    connectionLogs,
    initialFailure,
    rawError,
    updateProfileId,
    sourceOperationLogs,
    locale,
  });
  const quickOpenDirectoryData = buildQuickOpenDirectoryData({
    recognizedSourceServerId,
    sourceManagementSnapshot,
    remoteConversationWorkspaceBySourceServerId,
    intl,
  });
  const handleOpenChange = (nextOpen: boolean) => runHandleOpenChangeAction(actionCtx, nextOpen);
  const handleCloseRequest = () => runCloseRequestAction(actionCtx);
  const resumeBackground = () => runResumeBackgroundAction(actionCtx);
  const withConfirmedDiscard = (discard: () => void | Promise<void>) =>
    runWithConfirmedDiscardAction(actionCtx, discard);
  const form = {
    ...actionCtx.formSnapshot,
    ...actionCtx.formSetters,
    ...discoveryForm,
    resetDraft,
  };

  const stepCopy = getRemoteWizardStepCopy(intl, currentStep, form.kind, {
    lineName:
      activeProfileName ??
      (pendingRemoteTarget ? formatRemoteLinkRailTarget(pendingRemoteTarget) : undefined),
    deviceName: recognizedDeviceName,
    connectionReady: Boolean(connectedSessionId) && !error,
    hasError: Boolean(error),
    updating: upgradeLoading,
    cancelled,
  });

  const credentialCategory = classifyRemoteConnectionError({
    errorCode,
    error: rawError ?? error,
  }).category;
  const needsCredentials =
    aliasCredentialsPending ||
    credentialCategory === "credentials" ||
    credentialCategory === "authentication";
  const passphraseRequired =
    pendingRemoteTarget?.kind === "ssh" && Boolean(pendingRemoteTarget.privateKeyPath);
  const currentConnectionState = findCurrentRemoteConnectionState({
    snapshot: sourceManagementSnapshot,
    upgradeProfileId,
    pendingRemoteTarget,
  });

  return {
    open,
    currentStep,
    error,
    handleOpenChange,
    header: {
      currentStep,
      deviceManagement: completion === "device-management",
      hideHeading: currentStep === "connecting" && !cancelled,
      title: stepCopy.title,
      description: stepCopy.description,
      // 表单屏头部的实时目标预览，与连接页头部的「类型 + 等宽目标」同构（RDUX-27）。
      settingsPreview:
        currentStep === "settings"
          ? { kind: form.kind, target: formatRemoteDraftPreview(actionCtx.formSnapshot) }
          : undefined,
      onMinimize: () => {
        // Bug 原因：收起按钮过去被 loading/connectedSessionId 门禁，填写配置和连接失败
        // 等 idle 步骤会看起来像功能被删除。收起始终只改 visibility；状态清理由关闭负责。
        actionCtx.minimizedRef.current = true;
        actionCtx.applyOpenState(false);
      },
      onClose: () => {
        // Bugfix: 关闭和收起的语义不同。关闭仍走确认和取消逻辑，避免已连接但未选目录的 session 泄漏。
        void handleCloseRequest();
      },
    } satisfies ComponentProps<typeof RemoteConnectionWizardHeader>,
    minimizedProgress:
      !open && actionCtx.minimizedRef.current
        ? {
            operationId: `${openIntentId ?? 0}:${directoryEpoch}`,
            view: currentStep,
            cancelled,
            target: displayTarget,
            name: recognizedDeviceName ?? activeProfileName,
            logs: visibleConnectionLogs,
            error: errorCode === "credentials-required" ? "" : error,
            reason: error
              ? intl.formatMessage({
                  id: classifyRemoteConnectionError({
                    errorCode,
                    target: pendingRemoteTarget ?? undefined,
                  }).reasonId,
                })
              : "",
            waiting:
              aliasCredentialsPending ||
              Boolean(pendingInstallConfirmation) ||
              Boolean(pendingForceUpdate) ||
              errorCode === "credentials-required",
            ready: backgroundReady,
            sourceServerId: recognizedSourceServerId ?? preferredSourceServerId,
            profileId: findMatchingRemoteProfileId({
              snapshot: sourceManagementSnapshot,
              preferredProfileId,
              pendingRemoteTarget,
            }),
            onCancel: () => {
              if (actionCtx.entryEpochRef.current === directoryEpoch) void handleCloseRequest();
            },
            onResume: () => {
              if (
                actionCtx.entryEpochRef.current !== directoryEpoch ||
                (backgroundReady && !actionCtx.pendingBackgroundCompletion.current)
              )
                return;
              resumeBackground();
            },
          }
        : null,
    aliasCredentials: aliasCredentialsPending
      ? {
          password: form.password,
          onPasswordChange: form.setPassword,
          onSubmit: () => {
            void handleConnect();
          },
        }
      : null,
    selectionStep: {
      snapshot: sourceManagementSnapshot,
      aliases: form.sshConfigAliases,
      distros: form.wslDistros,
      containers: form.dockerContainers,
      availableKinds,
      dockerAvailable: form.dockerAvailable,
      loading: discoveryLoading,
      discoveryError,
      remoteConversationWorkspaceBySourceServerId,
      onSelectProfile: (profile: ConnectionProfile, path?: string) => {
        actionCtx.onProjectIntentCleared?.();
        runSelectRemoteProfileAction(actionCtx, profile, path, { directToDirectory: true });
      },
      onNewConnection: (nextKind) => {
        actionCtx.entryEpochRef.current += 1;
        actionCtx.pendingCompletionIntentRef.current = {
          options: { announceReusedConnection: true },
        };
        actionCtx.updatePendingRemoteTarget(null);
        form.resetDraft();
        actionCtx.setDirectoryPath("");
        actionCtx.setRecognizedDeviceName(undefined);
        actionCtx.setRecognizedSourceServerId(undefined);
        form.setKind(nextKind);
        actionCtx.setActiveProfileName(undefined);
        actionCtx.setAliasCredentialsPending(false);
        actionCtx.setFocusCredentials(false);
        actionCtx.onProjectIntentCleared?.();
        actionCtx.resetFeedback();
        actionCtx.setCurrentStep("settings");
      },
      onSelectTarget: (target) => {
        form.resetDraft();
        actionCtx.setDirectoryPath("");
        actionCtx.setRecognizedDeviceName(undefined);
        actionCtx.setRecognizedSourceServerId(undefined);
        form.setKind(target.kind);
        if (target.kind === "wsl") form.setWslDistro(target.distro ?? "");
        if (target.kind === "docker") form.setDockerContainer(target.container);
        actionCtx.setActiveProfileName(undefined);
        actionCtx.onProjectIntentCleared?.();
        void runRemoteConnectionAttempt(actionCtx, target);
      },
      onSelectAlias: (alias) => {
        form.resetDraft();
        actionCtx.setDirectoryPath("");
        actionCtx.setRecognizedDeviceName(undefined);
        actionCtx.setRecognizedSourceServerId(undefined);
        form.setKind("ssh");
        form.applySshConfigAlias(alias);
        actionCtx.setActiveProfileName(alias.alias);
        actionCtx.pendingCompletionIntentRef.current = {};
        actionCtx.onProjectIntentCleared?.();
        actionCtx.resetFeedback();
        const target: RemoteTarget = {
          kind: "ssh",
          host: alias.host?.trim() || alias.alias,
          username: alias.username?.trim() ?? "",
          port: alias.port,
          sshConfigAlias: alias.alias,
          privateKeyPath: alias.privateKeyPath,
          assetInstallMode: DEFAULT_REMOTE_ASSET_INSTALL_MODE,
        };
        actionCtx.updatePendingRemoteTarget(target);
        if (!target.username) {
          actionCtx.setCurrentStep("settings");
          return;
        }
        if (!target.privateKeyPath) {
          actionCtx.setAliasCredentialsPending(true);
          actionCtx.setCurrentStep("connecting");
          return;
        }
        void runRemoteConnectionAttempt(actionCtx, target);
      },
    } satisfies ComponentProps<typeof RemoteConnectionSelection>,
    settingsStep: {
      availableKinds: addingDevice ? availableKinds : undefined,
      onKindChange: addingDevice
        ? (nextKind: RemoteTarget["kind"]) => {
            if (nextKind === form.kind) return;
            actionCtx.entryEpochRef.current += 1;
            form.resetDraft();
            form.setKind(nextKind);
            actionCtx.updatePendingRemoteTarget(null);
            actionCtx.setActiveProfileName(undefined);
            actionCtx.setRecognizedSourceServerId(undefined);
            actionCtx.setRecognizedDeviceName(undefined);
            actionCtx.resetFeedback();
          }
        : undefined,
      connectLabel:
        completion === "device-management"
          ? intl.formatMessage({ id: "remote.addAndConnect" })
          : undefined,
      kind: form.kind,
      host: form.host,
      port: form.port,
      username: form.username,
      sshAuthMethod: form.sshAuthMethod,
      assetInstallMode: form.assetInstallMode,
      password: form.password,
      privateKeyPath: form.privateKeyPath,
      privateKeyPassphrase: form.privateKeyPassphrase,
      wslDistro: form.wslDistro,
      wslUser: form.wslUser,
      wslDistros: form.wslDistros,
      dockerContainer: form.dockerContainer,
      manualDockerContainer: form.manualDockerContainer,
      serverUrl: form.serverUrl,
      serverName: form.serverName,
      serverToken: form.serverToken,
      serverWorkspacePath: form.serverWorkspacePath,
      dockerContainers: form.dockerContainers,
      dockerAvailable: form.dockerAvailable,
      sshConfigAliases: form.sshConfigAliases,
      sshConfigAliasesLoading: form.sshConfigAliasesLoading,
      sshConfigAliasesError: form.sshConfigAliasesError,
      selectedSshConfigAlias: form.selectedSshConfigAlias,
      currentRuntimeOptionsLoading: form.currentRuntimeOptionsLoading,
      currentRuntimeOptionsError: form.currentRuntimeOptionsError,
      remoteWorkspaceSessions: remoteWorkspaceSessions,
      // 错误由当前字段值实时计算，字段改为有效即消失；唯一规则来源为 collectRemoteFormFieldErrors。
      fieldErrors:
        validationAttempt > 0 ? collectRemoteFormFieldErrors(intl, actionCtx.formSnapshot) : [],
      validationAttempt,
      focusCredentials,
      loading,
      onBack: () => {
        if (addingDevice) {
          void handleCloseRequest();
          return;
        }
        actionCtx.resetFeedback();
        actionCtx.setCurrentStep("device");
      },
      onHostChange: form.setHost,
      onPortChange: form.setPort,
      onUsernameChange: form.setUsername,
      onSshAuthMethodChange: form.setSshAuthMethod,
      onAssetInstallModeChange: form.setAssetInstallMode,
      onPasswordChange: form.setPassword,
      onPrivateKeyPathChange: form.setPrivateKeyPath,
      onPrivateKeyPassphraseChange: form.setPrivateKeyPassphrase,
      onWslDistroChange: form.setWslDistro,
      onWslUserChange: form.setWslUser,
      onDockerContainerChange: form.setDockerContainer,
      onManualDockerContainerChange: form.setManualDockerContainer,
      onServerUrlChange: form.setServerUrl,
      onServerNameChange: form.setServerName,
      onServerTokenChange: form.setServerToken,
      onServerWorkspacePathChange: form.setServerWorkspacePath,
      onDockerContainersRefresh: form.refreshDockerContainers,
      onApplySshConfigAlias: form.applySshConfigAlias,
      onClearSelectedSshConfigAlias: form.clearSelectedSshConfigAlias,
      onConnect: () => {
        void handleConnect();
      },
    } satisfies ComponentProps<typeof RemoteConnectionSettingsStep>,
    connectingStep: {
      backToDevicesLabel: addingDevice
        ? intl.formatMessage({ id: "settings.source.newConnection" })
        : undefined,
      onClose: () => {
        void handleCloseRequest();
      },
      onBackToDevices: () => {
        actionCtx.closeDialog({ keepOpen: true });
        // 返回列表不是重开同一外部入口，不能立即再次消费仍在 props 中的偏好。
        actionCtx.consumedKindPreferenceRef.current = preferredKind
          ? `${preferredKind}:${preferredWslDistro ?? ""}`
          : null;
        actionCtx.consumedPreferredSourceServerIdRef.current = preferredSourceServerId ?? null;
        actionCtx.consumedPreferredProfileIdRef.current = preferredProfileId ?? null;
        actionCtx.consumedPreferredTargetRef.current = preferredTarget ?? null;
        actionCtx.onProjectIntentCleared?.();
      },
      forceUpdate: pendingForceUpdate
        ? {
            ...pendingForceUpdate,
            onConfirm: () => actionCtx.settleForceUpdate(true),
            onCancel: handleCancelConnection,
          }
        : undefined,
      credentials: needsCredentials
        ? {
            passphrase: passphraseRequired,
            value: passphraseRequired ? form.privateKeyPassphrase : form.password,
            onChange: passphraseRequired ? form.setPrivateKeyPassphrase : form.setPassword,
            onSubmit: () => {
              if (pendingRemoteTarget?.kind !== "ssh") return;
              const value = passphraseRequired ? form.privateKeyPassphrase : form.password;
              if (!value) return;
              const target = {
                ...pendingRemoteTarget,
                ...(passphraseRequired ? { privateKeyPassphrase: value } : { password: value }),
              };
              const intent = actionCtx.pendingCompletionIntentRef.current;
              actionCtx.setAliasCredentialsPending(false);
              void runRemoteConnectionAttempt(
                actionCtx,
                target,
                false,
                intent.preferredDirectoryPath,
                intent.options,
              );
            },
          }
        : undefined,
      onMinimize: () => {
        actionCtx.minimizedRef.current = true;
        actionCtx.applyOpenState(false);
      },
      kind: form.kind,
      logs: visibleConnectionLogs,
      errorMessage: error,
      errorCode: errorCode,
      rawError: rawError,
      upgradeTarget: currentConnectionState?.upgradeTarget,
      cancelled: cancelled,
      onCancelConnection: handleCancelConnection,
      loading: loading || upgradeLoading,
      upgradeRequired: Boolean(upgradeProfileId),
      upgradeLoading: upgradeLoading && !pendingForceUpdate,
      onUpgrade: () => {
        void handleUpgradeRequiredServer();
      },
      onReinstall: reinstallAvailable
        ? () => {
            void handleReinstallServer();
          }
        : undefined,
      connectionReady: Boolean(connectedSessionId) && !error,
      onContinueToDirectory: () => actionCtx.setCurrentStep("directory"),
      target: pendingRemoteTarget,
      recognizedDeviceName: recognizedDeviceName,
      profileName: activeProfileName,
      recognizedDeviceMeta: recognizedServer ? formatDeviceCardMeta(recognizedServer) : undefined,
      localVersion: NIBI_VERSION,
      onUseRemoteDownload:
        pendingRemoteTarget?.kind === "ssh"
          ? () => {
              const target = {
                ...pendingRemoteTarget,
                assetInstallMode: "remote-download" as const,
              };
              const intent = actionCtx.pendingCompletionIntentRef.current;
              actionCtx.updatePendingRemoteTarget(target);
              void runRemoteConnectionAttempt(
                actionCtx,
                target,
                false,
                intent.preferredDirectoryPath,
                intent.options,
              );
            }
          : undefined,
      installConfirmation: pendingInstallConfirmation
        ? {
            target: pendingInstallConfirmation,
            preview: currentConnectionState?.installPreview,
            onConfirm: () => {
              if (actionCtx.entryEpochRef.current !== directoryEpoch) return;
              handleConfirmInstall();
            },
            onCancel: handleCancelInstall,
          }
        : undefined,
      onBack: () => {
        void withConfirmedDiscard(async () => {
          actionCtx.cancelActiveTrace();
          const epoch = ++actionCtx.entryEpochRef.current;
          actionCtx.setBlockedCompletion(null);
          actionCtx.setCompletionRunning(false);
          const sessionId = actionCtx.connectedSessionIdRef.current;
          if (sessionId && actionCtx.ownsConnectedSessionRef.current)
            void actionCtx.handleCancelSession(sessionId);
          actionCtx.setConnectedSessionId(null);
          actionCtx.activeRequestIdRef.current = null;
          if (loading) {
            await actionCtx.cancelPendingRemoteConnection(
              actionCtx.connectingRequestId ?? undefined,
            );
            if (actionCtx.entryEpochRef.current !== epoch) return;
            actionCtx.setLoading(false);
          }
          actionCtx.setFocusCredentials(errorCode === "credentials-required");
          actionCtx.setPendingInstallConfirmation(null);
          actionCtx.resetFeedback();
          actionCtx.updateConnectingRequestId(null);
          actionCtx.setCurrentStep("settings");
        });
      },
      onRetry: () => {
        if (errorCode !== "source-server-identity-change-pending") {
          handleStartPendingRemoteConnection();
          return;
        }
        runIdentityChangeRetry(actionCtx);
      },
    } satisfies ComponentProps<typeof RemoteConnectionConnectingStep>,
    directoryStep: {
      directoryPath,
      onDirectoryPathChange: (path) => {
        if (actionCtx.entryEpochRef.current === directoryEpoch) actionCtx.setDirectoryPath(path);
      },
      services: directoryBrowserServices,
      remoteTarget: pendingRemoteTarget,
      selecting: selectingDirectory,
      onSelect: (path) => {
        void handleSelectDirectory(path);
      },
      onBack: () => {
        void withConfirmedDiscard(handleBackToConnection);
      },
      onCancel: () => {
        void handleCloseRequest();
      },
      onChooseLater: () => {
        // 只释放未绑定项目的临时 attachment；Host 的设备连接独立保留。
        if (!actionCtx.selectingDirectoryRef.current) actionCtx.closeDialog();
      },
      deviceName: recognizedDeviceName,
      profileName: activeProfileName,
      deviceVersion: recognizedServer?.lastSeenVersion,
      onRenameDevice: (() => {
        const management = actionCtx.sourceManagement;
        return recognizedSourceServerId && management
          ? async (name: string) => {
              const snapshot = await management.renameSource(recognizedSourceServerId, name);
              if (actionCtx.entryEpochRef.current !== directoryEpoch) return;
              actionCtx.applySourceManagementSnapshot(snapshot);
              actionCtx.setRecognizedDeviceName(name);
            }
          : undefined;
      })(),
      quickOpenPaths: quickOpenDirectoryData.paths,
      quickOpenEntries: quickOpenDirectoryData.entries,
    } satisfies ComponentProps<typeof RemoteConnectionDirectoryStep>,
  };
}
