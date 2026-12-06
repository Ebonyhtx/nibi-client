import type { RemoteConnectionFlowOptions } from "@/remote-connection-flow/contract.js";
import {
  isSameSourceServerUpdateTarget,
  NIBI_VERSION,
  type ConnectionProfile,
  type RemoteTarget,
} from "@nibi/shared";
import type { RemoteConnectionOpenPreference } from "@/app-shell/types.js";
import { getErrorMessage } from "@/lib/errorMessage.js";
import { getRemoteConnectionDirectoryFailureState } from "@/lib/remoteConnectionDialogState.js";
import { formatRemoteConnectionError } from "@/lib/remoteConnectionPresentation.js";
import { buildRemoteTarget, buildRemoteTargetFromProfile } from "@/lib/remoteConnectionWizard.js";
import { getSourceServerReinstallConfirmation } from "@/lib/sourceServerUpdateAction.js";
import { logger } from "@/logger.js";
import { formatRemoteLinkRailTarget } from "@/remote-connection/RemoteLinkRail.js";
import { loadConnectionProfileCredentials } from "@/root/reconnectRemoteWorkspaceHistoryEntry.js";
import { useRemoteWorkspaceSessionStore } from "@/store/remoteWorkspaceSessionStore.js";
import {
  runRemoteConnectionAttempt,
  runRequiredServerUpdate,
  runResumeRequiredServerUpdate,
  type RemoteConnectionActionContext,
} from "@/remote-connection-flow/remoteConnectionActions.js";
import {
  applyRemoteTargetToForm,
  confirmRemoteFlowDiscardDialog,
  findMatchingRemoteProfileId,
} from "@/remote-connection-flow/remoteConnectionHelpers.js";

export async function runConnectAction(ctx: RemoteConnectionActionContext): Promise<void> {
  if (ctx.loading) {
    // Bugfix: React 还没来得及把按钮置 disabled 时，快速重复点击会启动多个 SSH host process。
    // 这里在事件入口再做一次并发保护，避免同一个 dialog 产生多条部署流并把上传进度混在一起。
    return;
  }

  const { target: nextTarget } = buildRemoteTarget(ctx.intl, ctx.formSnapshot);
  if (!nextTarget) {
    // Bugfix: 必填项缺失属于表单校验，不应该和真实连接失败共用顶部错误条。
    // 错误改为显示在对应字段下方（RDUX-27），这里只记录一次失败提交。
    ctx.setValidationAttempt((attempt) => attempt + 1);
    return;
  }

  ctx.resetFeedback();
  ctx.setAliasCredentialsPending(false);
  ctx.updatePendingRemoteTarget(nextTarget);
  ctx.setActiveProfileName(ctx.selectedSshConfigAlias?.trim() || undefined);
  // 手动设备连接完成后统一选目录；已有项目保持原来的明确目录意图。
  await runRemoteConnectionAttempt(
    ctx,
    nextTarget,
    false,
    // 外部偏好只在入口初始化；重新读取 props 会让「新建连接」复活旧设备目录。
    ctx.pendingCompletionIntentRef.current.preferredDirectoryPath,
    {
      ...ctx.pendingCompletionIntentRef.current.options,
      directToDirectory: true,
    },
  );
}

export function runCancelConnectionAction(ctx: RemoteConnectionActionContext): void {
  if (ctx.completion === "device-management" && ctx.onCancelled) {
    const background = ctx.minimizedRef.current;
    ctx.closeDialog();
    ctx.onCancelled(background);
    return;
  }
  ctx.settleForceUpdate(false);
  ctx.cancelActiveTrace();
  const requestId = ctx.activeRequestIdRef.current;
  ctx.entryEpochRef.current += 1;
  ctx.setBlockedCompletion(null);
  ctx.setCompletionRunning(false);
  const sessionId = ctx.connectedSessionIdRef.current;
  if (sessionId && ctx.ownsConnectedSessionRef.current) void ctx.handleCancelSession(sessionId);
  ctx.setConnectedSessionId(null);
  ctx.updateConnectingRequestId(null);
  ctx.setLoading(false);
  // 取消先撤销 epoch，旧更新的 finally 不再有权清理 busy；在 owner 的取消入口同步收口。
  ctx.setUpgradeLoading(false);
  ctx.setPendingInstallConfirmation(null);
  ctx.setAliasCredentialsPending(false);
  ctx.resetFeedback();
  ctx.setCancelled(true);
  if (requestId) void ctx.cancelPendingRemoteConnection(requestId);
}

export function runStartPendingRemoteConnectionAction(
  ctx: RemoteConnectionActionContext,
  automaticServerUpdateAttempted = false,
): void {
  if (!ctx.pendingRemoteTarget) {
    void runConnectAction(ctx);
    return;
  }

  if (
    ctx.pendingRemoteTarget.kind === "ssh" &&
    !ctx.pendingRemoteTarget.password &&
    !ctx.pendingRemoteTarget.privateKeyPath
  ) {
    ctx.resetFeedback();
    ctx.setAliasCredentialsPending(true);
    return;
  }
  const intent = ctx.pendingCompletionIntentRef.current;
  void runRemoteConnectionAttempt(
    ctx,
    ctx.pendingRemoteTarget,
    false,
    intent.preferredDirectoryPath,
    intent.options,
    automaticServerUpdateAttempted,
  );
}

export async function runReinstallServerAction(ctx: RemoteConnectionActionContext): Promise<void> {
  if (
    !ctx.reinstallProfile ||
    !ctx.pendingRemoteTarget ||
    ctx.pendingRemoteTarget.kind === "server"
  )
    return;
  const epoch = ctx.entryEpochRef.current;
  const confirmed = await ctx.confirmDialog(
    getSourceServerReinstallConfirmation({
      source:
        ctx.recognizedDeviceName ??
        ctx.activeProfileName ??
        formatRemoteLinkRailTarget(ctx.pendingRemoteTarget),
      version: NIBI_VERSION,
      formatMessage: ctx.intl.formatMessage,
    }),
  );
  // 确认框打开期间用户可能已取消或改选目标，旧确认不能再发起重装。
  if (!confirmed || ctx.entryEpochRef.current !== epoch) return;
  // 复用更新链：运行中任务守卫与强制确认沿用更新；成功后按更新后的规则继续原连接。
  if (await runRequiredServerUpdate(ctx, ctx.reinstallProfile.profileId, ctx.pendingRemoteTarget)) {
    runStartPendingRemoteConnectionAction(ctx, true);
  }
}

export async function runBackToConnectionAction(ctx: RemoteConnectionActionContext): Promise<void> {
  if (!ctx.connectedSessionId) {
    return;
  }

  ctx.resetFeedback();
  try {
    await ctx.onCancelSession(ctx.connectedSessionId);
    ctx.setConnectedSessionId(null);
    ctx.updateConnectingRequestId(null);
    ctx.resetConnectionLogs();
    ctx.setCurrentStep("settings");
  } catch (sessionError) {
    ctx.setError(getErrorMessage(sessionError));
  }
}

export async function runSelectDirectoryAction(
  ctx: RemoteConnectionActionContext,
  path: string,
): Promise<void> {
  if (!ctx.connectedSessionId || ctx.selectingDirectoryRef.current) {
    return;
  }

  // Bugfix: 选中远程目录后还要做 realpath、provider 同步、session 持久化和任务列表刷新。
  // 这些异步步骤之前没有独立的提交中状态，用户会看到按钮无响应；这里在入口设置状态并用 ref 防重复提交。
  const epoch = ctx.entryEpochRef.current;
  ctx.selectingDirectoryRef.current = true;
  ctx.setSelectingDirectory(true);
  ctx.resetFeedback();
  try {
    await ctx.onSelectProject(ctx.connectedSessionId, path, ctx.localWorkspacePath);
    if (ctx.entryEpochRef.current !== epoch) return;
    ctx.pendingCompletionIntentRef.current = {};
    ctx.minimizedRef.current = false;
    ctx.setDirectoryPath("");
    ctx.resetConnectionLogs();
    ctx.setCurrentStep("device");
    ctx.setConnectedSessionId(null);
    ctx.updatePendingRemoteTarget(null);
    ctx.updateConnectingRequestId(null);
    ctx.applyOpenState(false);
  } catch (selectionError) {
    if (ctx.entryEpochRef.current !== epoch) return;
    const failureState = getRemoteConnectionDirectoryFailureState({
      connectedSessionId: ctx.connectedSessionId,
      // 事件处理器只在失败时读取一次最新 snapshot，避免为了回调判断新增重复 Zustand 订阅。
      sessionStillRegistered: Boolean(
        useRemoteWorkspaceSessionStore.getState().sessionsById[ctx.connectedSessionId],
      ),
    });
    if (!failureState.connectedSessionId) {
      ctx.setConnectedSessionId(null);
      ctx.setCurrentStep(failureState.step);
      ctx.updateConnectingRequestId(null);
    }
    ctx.setError(getErrorMessage(selectionError));
  } finally {
    if (ctx.entryEpochRef.current === epoch) ctx.resetDirectorySelectionState();
  }
}

export function applyInitialRemoteFailure(
  ctx: RemoteConnectionActionContext,
  target: RemoteTarget,
  initialFailure?: RemoteConnectionOpenPreference["initialFailure"],
): boolean {
  if (!initialFailure) return false;
  if (initialFailure.code === "source-server-upgrade-required" && initialFailure.failedTarget) {
    target = { ...target, ...initialFailure.failedTarget };
  }
  if (
    (initialFailure.code === "source-server-install-required" ||
      initialFailure.code === "source-server-upgrade-required") &&
    target.kind === "wsl"
  ) {
    target = initialFailure.resolvedWslTarget ?? target;
  }
  ctx.updatePendingRemoteTarget(target);
  applyRemoteTargetToForm(target, ctx.formSetters, { includeServerToken: true });
  ctx.setCurrentStep("connecting");
  ctx.setErrorCode(initialFailure.code);
  ctx.setRawError(initialFailure.message);
  ctx.setError(
    formatRemoteConnectionError({
      fallback: initialFailure.message,
      reasonCode: initialFailure.code,
      formatMessage: ctx.intl.formatMessage,
    }),
  );
  if (initialFailure.code === "source-server-install-required")
    ctx.setPendingInstallConfirmation(target);
  if (initialFailure.code === "source-server-upgrade-required" && target.kind !== "server") {
    void runResumeRequiredServerUpdate(
      ctx,
      target,
      ctx.pendingCompletionIntentRef.current,
      ctx.entryEpochRef.current,
      false,
      initialFailure.profileId,
    );
  }
  return true;
}

export function runSelectRemoteProfileAction(
  ctx: RemoteConnectionActionContext,
  profile: ConnectionProfile,
  preferredDirectoryPath?: string,
  selectOptions?: {
    initialFailure?: RemoteConnectionOpenPreference["initialFailure"];
    directToDirectory?: boolean;
    localWorkspacePath?: string;
  },
): void {
  const entryEpoch = ++ctx.entryEpochRef.current;
  ctx.resetFeedback();
  ctx.setPendingInstallConfirmation(null);
  ctx.setUpgradeProfileId(null);
  // 凭据缺失时也保留目录意图，不能等真正拨号才记录。
  ctx.pendingCompletionIntentRef.current = { preferredDirectoryPath, options: selectOptions };
  ctx.setDirectoryPath("");
  ctx.setActiveProfileName(profile.displayName);
  ctx.setRecognizedSourceServerId(profile.sourceServerId);
  ctx.setRecognizedDeviceName(
    ctx.sourceManagementSnapshot?.servers.find(
      (server) => server.sourceServerId === profile.sourceServerId,
    )?.displayName,
  );
  // Bug 原因：外部连接入口过去先在原界面直接执行 connectProfile，导致 toast、静默连接和
  // 弹窗进度三套反馈并存。精确 Profile intent 在加载凭据前就进入连接屏，后续安装/升级/
  // 失败/重试全部由同一个连接步骤承接。
  ctx.setCurrentStep("connecting");
  void (async () => {
    try {
      const target = buildRemoteTargetFromProfile(profile);
      const failure = selectOptions?.initialFailure;
      if (
        failure?.code === "source-server-upgrade-required" &&
        failure.failedTarget &&
        !isSameSourceServerUpdateTarget(target, failure.failedTarget)
      ) {
        // 新 Profile 的凭据也不能混入旧失败目标；先交回原身份，让恢复校验提供显式重试。
        applyInitialRemoteFailure(ctx, failure.failedTarget, failure);
        return;
      }
      ctx.formSetters.setKind(target.kind);
      // Bug 原因：设备首屏之前只把 Profile 的非敏感 metadata 传给 Host，
      // Host manager.connect 不会替 UI 解析 credential refs，密码线路因此必然认证失败。
      const credentials = await loadConnectionProfileCredentials({
        profile,
        loadCredential: ctx.loadCredential,
      });
      if (ctx.entryEpochRef.current !== entryEpoch) return;
      if (target.kind === "ssh") {
        const hasPasswordAuth = Boolean(credentials?.password);
        const expectsPrivateKeyPassphrase =
          profile.target.kind === "ssh" &&
          Boolean(profile.target.privateKeyPassphraseCredentialKey);
        const hasPrivateKeyAuth = Boolean(
          target.privateKeyPath &&
          (!expectsPrivateKeyPassphrase || credentials?.privateKeyPassphrase),
        );
        if (!hasPasswordAuth && !hasPrivateKeyAuth) {
          // Bug 原因：Profile ref 存在但 value 缺失时，旧路径仍以空认证 target 发起 SSH，
          // 把“需要交互凭据”误报成服务端认证失败。认证链不完整必须在网络调用前 fail closed。
          ctx.updatePendingRemoteTarget(target);
          // 自动换目标不能混用常驻表单中上一设备的凭据，缺凭据只能重新输入。
          ctx.formSetters.setServerToken("");
          applyRemoteTargetToForm(
            { ...target, password: "", privateKeyPassphrase: "" },
            ctx.formSetters,
          );
          ctx.setErrorCode("credentials-required");
          ctx.setError(ctx.intl.formatMessage({ id: "remote.error.credentialsRequired" }));
          return;
        }
      }
      const targetWithCredentials =
        target.kind === "ssh" && credentials
          ? {
              ...target,
              ...(credentials.password ? { password: credentials.password } : {}),
              ...(credentials.privateKeyPassphrase
                ? {
                    privateKeyPassphrase: credentials.privateKeyPassphrase,
                  }
                : {}),
            }
          : target;
      // 已保存线路可能直接进入连接屏；返回修改用户名/密钥时必须编辑这条线路，而非旧表单草稿。
      if (targetWithCredentials.kind === "ssh") {
        applyRemoteTargetToForm(targetWithCredentials, ctx.formSetters);
      }
      ctx.updatePendingRemoteTarget(targetWithCredentials);
      if (applyInitialRemoteFailure(ctx, targetWithCredentials, selectOptions?.initialFailure))
        return;
      await runRemoteConnectionAttempt(
        ctx,
        targetWithCredentials,
        false,
        preferredDirectoryPath,
        selectOptions,
      );
    } catch (cause) {
      if (ctx.entryEpochRef.current !== entryEpoch) return;
      ctx.setError(getErrorMessage(cause));
      ctx.setCurrentStep("connecting");
    }
  })();
}

export function runAcceptOpenIntentAction(ctx: RemoteConnectionActionContext): void {
  // 新入口先撤销旧 epoch/等待点，再由下面的偏好 effect 消费；恢复卡片不走这里。
  const wasBackground = ctx.minimizedRef.current;
  ctx.closeDialog({ keepOpen: true });
  if (wasBackground && ctx.sourceManagement) {
    const epoch = ctx.entryEpochRef.current;
    ctx.refreshingIntentRef.current = epoch;
    ctx.setRefreshingIntent(true);
    // 后台订阅保持存活，新入口仍须先读最新 Profile，不能消费旧快照的已编辑线路。
    void ctx.sourceManagement
      .getSnapshot()
      .then((snapshot) => {
        if (ctx.entryEpochRef.current === epoch) ctx.applySourceManagementSnapshot(snapshot);
      })
      .catch((cause) => {
        if (ctx.entryEpochRef.current === epoch) ctx.setError(getErrorMessage(cause));
      })
      .finally(() => {
        if (ctx.refreshingIntentRef.current !== epoch) return;
        ctx.refreshingIntentRef.current = null;
        ctx.setRefreshingIntent(false);
      });
  }
}

export async function runCancelSessionAction(
  onCancelSession: RemoteConnectionFlowOptions["onCancelSession"],
  sessionId: string,
): Promise<void> {
  try {
    await onCancelSession(sessionId);
  } catch (sessionError) {
    logger.warn("[SSHDialog] 释放未确认的远程 session 失败:", {
      sessionId,
      error: sessionError,
    });
  }
}

export function runConfirmInstallAction(ctx: RemoteConnectionActionContext): void {
  logger.lifecycle.info("[remote-connection] 用户确认安装", {
    hasTarget: Boolean(ctx.pendingInstallConfirmation),
    activeRequestId: ctx.activeRequestIdRef.current,
    loading: ctx.loading,
  });
  if (!ctx.pendingInstallConfirmation) return;
  const target = ctx.pendingInstallConfirmation;
  const intent = ctx.pendingCompletionIntentRef.current;
  ctx.setPendingInstallConfirmation(null);
  void runRemoteConnectionAttempt(ctx, target, true, intent.preferredDirectoryPath, intent.options);
}

export function runCancelInstallAction(ctx: RemoteConnectionActionContext): void {
  if (ctx.completion === "device-management" && ctx.onCancelled) {
    const background = ctx.minimizedRef.current;
    ctx.closeDialog();
    ctx.onCancelled(background);
    return;
  }
  // 安装确认可能已排入事件队列；取消先撤销归属，旧确认不能重新发起连接。
  ctx.entryEpochRef.current += 1;
  ctx.setPendingInstallConfirmation(null);
  ctx.resetFeedback();
  ctx.setCancelled(true);
}

export async function runUpgradeRequiredServerAction(
  ctx: RemoteConnectionActionContext,
  handleStartPendingRemoteConnection: (automaticServerUpdateAttempted?: boolean) => void,
): Promise<void> {
  if (
    !ctx.upgradeProfileId ||
    !ctx.pendingRemoteTarget ||
    ctx.pendingRemoteTarget.kind === "server"
  )
    return;
  if (await runRequiredServerUpdate(ctx, ctx.upgradeProfileId, ctx.pendingRemoteTarget)) {
    handleStartPendingRemoteConnection(true);
  }
}

export function runApplyKindPreferenceAction(
  ctx: RemoteConnectionActionContext,
  options: {
    preferredKind?: RemoteTarget["kind"];
    preferredWslDistro?: string;
    availableKinds: readonly RemoteTarget["kind"][];
  },
): void {
  const { preferredKind, preferredWslDistro, availableKinds } = options;
  if (!preferredKind || !availableKinds.includes(preferredKind)) return;
  // 外部 WSL/UNC 意图只在新入口消费一次；恢复收起的表单不能覆盖用户草稿。
  ctx.resetDraft();
  ctx.formSetters.setKind(preferredKind);
  if (preferredKind === "wsl") ctx.formSetters.setWslDistro(preferredWslDistro ?? "");
  ctx.setCurrentStep("settings");
}

export function runApplyPreferredTargetAction(
  ctx: RemoteConnectionActionContext,
  options: {
    target: RemoteTarget;
    preferredDirectoryPath?: string;
    initialFailure?: RemoteConnectionOpenPreference["initialFailure"];
  },
): void {
  const { target, preferredDirectoryPath, initialFailure } = options;
  ctx.entryEpochRef.current += 1;
  ctx.setFocusCredentials(false);
  // 只替换地址会把上一目标的密码/token 带进新请求；清理发生在换目标而非收起时。
  ctx.formSetters.setPassword("");
  ctx.formSetters.setPrivateKeyPassphrase("");
  ctx.formSetters.setServerToken("");
  ctx.updatePendingRemoteTarget(target);
  ctx.pendingCompletionIntentRef.current = {
    preferredDirectoryPath,
    options: { directToDirectory: true },
  };
  applyRemoteTargetToForm(target, ctx.formSetters, { includeServerToken: false });
  if (!applyInitialRemoteFailure(ctx, target, initialFailure)) ctx.setCurrentStep("settings");
}

export async function runWithConfirmedDiscardAction(
  ctx: RemoteConnectionActionContext,
  discard: () => void | Promise<void>,
): Promise<void> {
  const epoch = ctx.entryEpochRef.current;
  ctx.setDiscardPending(true);
  try {
    const confirmed = await confirmRemoteFlowDiscardDialog({
      confirmDialog: ctx.confirmDialog,
      intl: ctx.intl,
      currentStep: ctx.currentStep,
      loading: ctx.loading,
      connectedSessionId: ctx.connectedSessionId,
    });
    if (confirmed && ctx.entryEpochRef.current === epoch) await discard();
  } finally {
    ctx.setDiscardPending(false);
  }
}

export function runCloseRequestAction(ctx: RemoteConnectionActionContext): Promise<void> {
  return runWithConfirmedDiscardAction(ctx, () => {
    const background = ctx.minimizedRef.current;
    ctx.closeDialog();
    ctx.onCancelled?.(background);
  });
}

export function runHandleOpenChangeAction(
  ctx: RemoteConnectionActionContext,
  nextOpen: boolean,
): void {
  if (nextOpen) {
    ctx.minimizedRef.current = false;
    ctx.applyOpenState(true);
    return;
  }
  void runCloseRequestAction(ctx);
}

export function runIdentityChangeRetry(ctx: RemoteConnectionActionContext): void {
  const management = ctx.sourceManagement;
  const profileId = findMatchingRemoteProfileId({
    snapshot: ctx.sourceManagementSnapshot,
    preferredProfileId: ctx.preferredProfileId,
    pendingRemoteTarget: ctx.pendingRemoteTarget,
  });
  if (!profileId || !management) return;
  const epoch = ctx.entryEpochRef.current;
  void (async () => {
    if (ctx.entryEpochRef.current !== epoch) return;
    ctx.setUpgradeLoading(true);
    try {
      const snapshot = await management.confirmIdentityChange(profileId);
      if (ctx.entryEpochRef.current !== epoch) return;
      ctx.applySourceManagementSnapshot(snapshot);
      ctx.setUpgradeLoading(false);
      runStartPendingRemoteConnectionAction(ctx);
    } catch (cause) {
      if (ctx.entryEpochRef.current === epoch) ctx.setError(getErrorMessage(cause));
    } finally {
      if (ctx.entryEpochRef.current === epoch) ctx.setUpgradeLoading(false);
    }
  })();
}
