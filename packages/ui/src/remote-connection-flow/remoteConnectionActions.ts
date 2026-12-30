import type { Dispatch, MutableRefObject, SetStateAction } from "react";
import {
  createUuid,
  getSourceServerUpdateTarget,
  isSameSourceServerUpdateTarget,
  type ConnectionProfile,
  type RemoteTarget,
  type SourceServerRunningTask,
} from "@nibi/shared";
import { toast } from "@/components/ui/toast.js";
import type { useConfirmDialog } from "@/hooks/useConfirmDialog.js";
import type { useRemoteConnectionForm } from "@/hooks/useRemoteConnectionForm.js";
import type { useSourceServerManagementSnapshot } from "@/hooks/useSourceServerManagementSnapshot.js";
import type { useBaseWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import type { useNibiIntl } from "@/i18n/IntlProvider.js";
import { getErrorMessage } from "@/lib/errorMessage.js";
import { getRemoteConnectionCompletionDialogState } from "@/lib/remoteConnectionDialogState.js";
import { formatRemoteConnectionError } from "@/lib/remoteConnectionPresentation.js";
import {
  findSourceServerUpgradeProfileId,
  profileMatchesRemoteTarget,
  withDefaultRemoteResourcePackages,
} from "@/lib/remoteConnectionWizard.js";
import { runSourceServerUpdate } from "@/lib/sourceServerUpdateAction.js";
import { startUserAction, type UserActionHandle } from "@/lib/userActionTelemetry.js";
import { logger } from "@/logger.js";
import { useRemoteBoundaryAcknowledgement } from "@/RemoteConnectionDialogContent.js";
import type { RemoteWizardStep } from "@/RemoteConnectionWizardChrome.js";
import { useRemoteWorkspaceSessionStore } from "@/store/remoteWorkspaceSessionStore.js";
import type { RemoteConnectionFlowOptions } from "@/remote-connection-flow/contract.js";
import {
  pickRemoteFormSetters,
  pickRemoteFormSnapshot,
  type RemoteConnectionCompletionIntent,
  type RemoteTargetFormSetters,
} from "@/remote-connection-flow/remoteConnectionHelpers.js";

type ManagementService = ReturnType<
  typeof useBaseWorkspaceServices
>["sourceServerManagementService"];
type ManagementSnapshot = ReturnType<typeof useSourceServerManagementSnapshot>["snapshot"];
type ApplyManagementSnapshot = ReturnType<
  typeof useSourceServerManagementSnapshot
>["applySnapshot"];
type RemoteForm = ReturnType<typeof useRemoteConnectionForm>;

export interface RemoteConnectionActionContext {
  intl: ReturnType<typeof useNibiIntl>["intl"];
  openIntentId?: number;
  completion?: RemoteConnectionFlowOptions["completion"];
  localWorkspacePath?: string;
  addingDevice: boolean;
  preferredProfileId?: string;
  onConnect: RemoteConnectionFlowOptions["onConnect"];
  onCancelSession: RemoteConnectionFlowOptions["onCancelSession"];
  onSelectProject: RemoteConnectionFlowOptions["onSelectProject"];
  onConnectionReady?: RemoteConnectionFlowOptions["onConnectionReady"];
  onDeviceConnected?: RemoteConnectionFlowOptions["onDeviceConnected"];
  onCancelled?: RemoteConnectionFlowOptions["onCancelled"];
  onProjectIntentCleared?: RemoteConnectionFlowOptions["onProjectIntentCleared"];
  sourceManagement: ManagementService;
  sourceManagementSnapshot: ManagementSnapshot;
  applySourceManagementSnapshot: ApplyManagementSnapshot;
  loadCredential: ReturnType<typeof useBaseWorkspaceServices>["credentialService"]["load"];
  confirmDialog: ReturnType<typeof useConfirmDialog>;
  acknowledgeBoundary: ReturnType<typeof useRemoteBoundaryAcknowledgement>;
  cancelPendingRemoteConnection: (requestId?: string) => Promise<void>;
  minimizedRef: MutableRefObject<boolean>;
  pendingBackgroundCompletion: MutableRefObject<(() => Promise<void>) | null>;
  activeRequestIdRef: MutableRefObject<string | null>;
  entryEpochRef: MutableRefObject<number>;
  refreshingIntentRef: MutableRefObject<number | null>;
  activeTraceRef: MutableRefObject<{ requestId: string; trace: UserActionHandle } | null>;
  ownsConnectedSessionRef: MutableRefObject<boolean>;
  connectedSessionIdRef: MutableRefObject<string | null>;
  forceDecisionRef: MutableRefObject<((confirmed: boolean) => void) | null>;
  consumedKindPreferenceRef: MutableRefObject<string | null>;
  consumedPreferredSourceServerIdRef: MutableRefObject<string | null>;
  consumedPreferredProfileIdRef: MutableRefObject<string | null>;
  consumedPreferredTargetRef: MutableRefObject<RemoteTarget | null>;
  pendingCompletionIntentRef: MutableRefObject<RemoteConnectionCompletionIntent>;
  selectingDirectoryRef: MutableRefObject<boolean>;
  loading: boolean;
  upgradeLoading: boolean;
  currentStep: RemoteWizardStep;
  connectedSessionId: string | null;
  connectingRequestId: string | null;
  pendingRemoteTarget: RemoteTarget | null;
  pendingInstallConfirmation: RemoteTarget | null;
  upgradeProfileId: string | null;
  recognizedDeviceName?: string;
  activeProfileName?: string;
  reinstallProfile?: ConnectionProfile;
  selectedSshConfigAlias?: string | null;
  formSnapshot: Pick<
    RemoteForm,
    | "kind"
    | "host"
    | "port"
    | "username"
    | "sshAuthMethod"
    | "assetInstallMode"
    | "password"
    | "privateKeyPath"
    | "privateKeyPassphrase"
    | "selectedSshConfigAlias"
    | "wslDistro"
    | "wslUser"
    | "dockerContainer"
    | "manualDockerContainer"
    | "serverUrl"
    | "serverName"
    | "serverToken"
    | "serverWorkspacePath"
  >;
  formSetters: RemoteTargetFormSetters;
  resetDraft: RemoteForm["resetDraft"];
  setLoading: Dispatch<SetStateAction<boolean>>;
  setCompletionRunning: Dispatch<SetStateAction<boolean>>;
  setBlockedCompletion: Dispatch<SetStateAction<(() => Promise<void>) | null>>;
  setBackgroundReady: Dispatch<SetStateAction<boolean>>;
  setAliasCredentialsPending: Dispatch<SetStateAction<boolean>>;
  setRefreshingIntent: Dispatch<SetStateAction<boolean>>;
  setCancelled: Dispatch<SetStateAction<boolean>>;
  setError: Dispatch<SetStateAction<string>>;
  setErrorCode: Dispatch<SetStateAction<string | undefined>>;
  setRawError: Dispatch<SetStateAction<string | undefined>>;
  setValidationAttempt: Dispatch<SetStateAction<number>>;
  setFocusCredentials: Dispatch<SetStateAction<boolean>>;
  setDirectoryPath: Dispatch<SetStateAction<string>>;
  setCurrentStep: Dispatch<SetStateAction<RemoteWizardStep>>;
  setConnectedSessionId: (sessionId: string | null) => void;
  setPendingInstallConfirmation: Dispatch<SetStateAction<RemoteTarget | null>>;
  setUpgradeProfileId: Dispatch<SetStateAction<string | null>>;
  setUpgradeLoading: Dispatch<SetStateAction<boolean>>;
  setPendingForceUpdate: Dispatch<SetStateAction<{ tasks?: SourceServerRunningTask[] } | null>>;
  setRecognizedDeviceName: Dispatch<SetStateAction<string | undefined>>;
  setRecognizedSourceServerId: Dispatch<SetStateAction<string | undefined>>;
  setActiveProfileName: Dispatch<SetStateAction<string | undefined>>;
  settleForceUpdate: (confirmed: boolean) => void;
  cancelActiveTrace: () => void;
  updateConnectingRequestId: (requestId: string | null) => void;
  updatePendingRemoteTarget: (target: RemoteTarget | null) => void;
  applyOpenState: (nextOpen: boolean) => void;
  resetFeedback: () => void;
  resetDirectorySelectionState: () => void;
  setSelectingDirectory: Dispatch<SetStateAction<boolean>>;
  setDiscardPending: Dispatch<SetStateAction<boolean>>;
  resetConnectionLogs: () => void;
  handleCancelSession: (sessionId: string) => Promise<void>;
  closeDialog: (options?: { preserveSession?: boolean; keepOpen?: boolean }) => void;
  onOpenChangeToTrue: () => void;
}

export { pickRemoteFormSetters, pickRemoteFormSnapshot };

export function executeCloseDialog(
  ctx: RemoteConnectionActionContext,
  options?: { preserveSession?: boolean; keepOpen?: boolean },
): void {
  ctx.settleForceUpdate(false);
  ctx.cancelActiveTrace();
  ctx.entryEpochRef.current += 1;
  ctx.setBlockedCompletion(null);
  ctx.setCompletionRunning(false);
  ctx.minimizedRef.current = false;
  ctx.pendingBackgroundCompletion.current = null;
  ctx.setBackgroundReady(false);
  ctx.refreshingIntentRef.current = null;
  ctx.setRefreshingIntent(false);
  ctx.resetDraft();
  ctx.setDirectoryPath("");
  ctx.consumedKindPreferenceRef.current = null;
  ctx.consumedPreferredSourceServerIdRef.current = null;
  ctx.consumedPreferredProfileIdRef.current = null;
  ctx.consumedPreferredTargetRef.current = null;
  ctx.setAliasCredentialsPending(false);
  ctx.setFocusCredentials(false);
  // 关闭确认可能早于连接完成，异步确认后必须释放当前 attachment，不能读旧闭包。
  const sessionId = ctx.connectedSessionIdRef.current;
  if (!options?.preserveSession && sessionId && ctx.ownsConnectedSessionRef.current) {
    void ctx.handleCancelSession(sessionId);
  } else if (!options?.preserveSession && ctx.loading && ctx.currentStep === "connecting") {
    // Bugfix: 连接过程里 sessionId 尚未返回时，关闭弹窗会只重置 UI；这里补上显式取消，确保后台下载同步停止。
    void ctx.cancelPendingRemoteConnection(ctx.connectingRequestId ?? undefined);
  }
  ctx.resetFeedback();
  ctx.setLoading(false);
  ctx.resetDirectorySelectionState();
  ctx.resetConnectionLogs();
  ctx.setCurrentStep(ctx.addingDevice ? "settings" : "device");
  ctx.setConnectedSessionId(null);
  ctx.ownsConnectedSessionRef.current = false;
  ctx.updatePendingRemoteTarget(null);
  ctx.setPendingInstallConfirmation(null);
  ctx.setUpgradeProfileId(null);
  ctx.setUpgradeLoading(false);
  ctx.setRecognizedDeviceName(undefined);
  ctx.setRecognizedSourceServerId(undefined);
  ctx.setActiveProfileName(undefined);
  ctx.pendingCompletionIntentRef.current = {};
  ctx.updateConnectingRequestId(null);
  if (!options?.keepOpen) ctx.applyOpenState(false);
}

export async function runRequiredServerUpdate(
  ctx: RemoteConnectionActionContext,
  profileId: string,
  target: Exclude<RemoteTarget, { kind: "server" }>,
): Promise<boolean> {
  if (!ctx.sourceManagement || ctx.upgradeLoading) return false;
  const epoch = ctx.entryEpochRef.current;
  const isCurrent = () => ctx.entryEpochRef.current === epoch;
  ctx.setUpgradeLoading(true);
  try {
    const next = await runSourceServerUpdate({
      management: ctx.sourceManagement,
      profileId,
      expectedTarget: getSourceServerUpdateTarget(target),
      confirmForce: async () => {
        if (!isCurrent()) return false;
        // 清单只是确认的附加信息，读取失败不能绕过或替换 force=false 守卫。
        const snapshot = await ctx.sourceManagement?.getSnapshot().catch(() => undefined);
        if (!isCurrent()) return false;
        if (snapshot) ctx.applySourceManagementSnapshot(snapshot);
        const tasks = snapshot?.states.find((state) => state.profileId === profileId)?.runningTasks;
        ctx.setPendingForceUpdate({ tasks });
        return await new Promise<boolean>((resolve) => {
          ctx.forceDecisionRef.current = resolve;
        });
      },
    });
    if (!isCurrent() || !next) return false;
    ctx.applySourceManagementSnapshot(next);
    ctx.setError("");
    ctx.setErrorCode(undefined);
    ctx.setRawError(undefined);
    return true;
  } catch (updateError) {
    if (!isCurrent()) return false;
    const failure = updateError as {
      code?: unknown;
      retryable?: unknown;
    };
    if (failure.code === "remote-target-changed") {
      ctx.setUpgradeProfileId(null);
      ctx.setErrorCode(undefined);
      ctx.setRawError(undefined);
      ctx.setError(ctx.intl.formatMessage({ id: "project.connectionUnavailable" }));
      return false;
    }
    ctx.setErrorCode(typeof failure.code === "string" ? failure.code : undefined);
    ctx.setRawError(getErrorMessage(updateError));
    ctx.setError(
      formatRemoteConnectionError({
        fallback: getErrorMessage(updateError),
        reasonCode: typeof failure.code === "string" ? failure.code : undefined,
        retryable: typeof failure.retryable === "boolean" ? failure.retryable : undefined,
        formatMessage: ctx.intl.formatMessage,
      }),
    );
    return false;
  } finally {
    if (isCurrent()) ctx.setUpgradeLoading(false);
  }
}

export async function runResumeRequiredServerUpdate(
  ctx: RemoteConnectionActionContext,
  target: Exclude<RemoteTarget, { kind: "server" }>,
  intent: RemoteConnectionCompletionIntent,
  epoch: number,
  automaticServerUpdateAttempted = false,
  failedProfileId?: string,
): Promise<void> {
  if (!ctx.sourceManagement) return;
  const isCurrent = () => ctx.entryEpochRef.current === epoch;
  try {
    const snapshot = await ctx.sourceManagement.getSnapshot();
    if (!isCurrent()) return;
    ctx.applySourceManagementSnapshot(snapshot);
    // Profile ID 标识可编辑记录，不能先覆盖失败目标再匹配；WSL 使用失败响应的实际身份。
    if (target.kind === "wsl" && (!target.distro?.trim() || !target.user?.trim())) {
      throw new Error(ctx.intl.formatMessage({ id: "project.connectionUnavailable" }));
    }
    const failedProfile = failedProfileId
      ? snapshot.profiles.find(
          (profile) =>
            profile.profileId === failedProfileId && profile.lifecycleState !== "retired",
        )
      : undefined;
    if (
      failedProfileId &&
      (!failedProfile || !isSameSourceServerUpdateTarget(failedProfile.target, target))
    ) {
      throw new Error(ctx.intl.formatMessage({ id: "project.connectionUnavailable" }));
    }
    const profileId = findSourceServerUpgradeProfileId(snapshot, target, failedProfileId);
    ctx.setUpgradeProfileId(profileId);
    if (!profileId) {
      const controllerUpdate = snapshot.states.some(
        (state) =>
          state.state === "needs-upgrade" &&
          state.upgradeTarget === "controller" &&
          snapshot.profiles.some(
            (profile) =>
              profile.profileId === state.profileId &&
              (!failedProfileId || profile.profileId === failedProfileId) &&
              profileMatchesRemoteTarget(profile, target),
          ),
      );
      if (controllerUpdate) return;
      throw new Error(ctx.intl.formatMessage({ id: "project.connectionUnavailable" }));
    }
    if (automaticServerUpdateAttempted) return;
    // 原项目交接曾只展示 initialFailure，绕过普通连接的自动更新。两种入口共用同一受保护
    // 更新链与意图 epoch：取消后不得恢复旧项目，更新后的连接也不得形成自动更新循环。
    if (!(await runRequiredServerUpdate(ctx, profileId, target)) || !isCurrent()) return;
    ctx.updateConnectingRequestId(null);
    await runRemoteConnectionAttempt(
      ctx,
      target,
      false,
      intent.preferredDirectoryPath,
      intent.options,
      true,
    );
  } catch (cause) {
    if (!isCurrent()) return;
    // 快照失败后只清空 Profile 会留下无效的“更新远端”按钮；清除旧升级错误，
    // 展示真实失败并沿用显式重试，重新连接后再由 Host 快照确认是否需要更新。
    ctx.setUpgradeProfileId(null);
    ctx.setErrorCode(undefined);
    ctx.setRawError(getErrorMessage(cause));
    ctx.setError(getErrorMessage(cause));
    logger.warn("[SSHDialog] 读取或核验升级目标失败", cause);
  }
}

export function runResumeBackgroundAction(ctx: RemoteConnectionActionContext): void {
  const finish = ctx.pendingBackgroundCompletion.current;
  if (!finish) {
    ctx.onOpenChangeToTrue();
    return;
  }
  const operationEpoch = ctx.entryEpochRef.current;
  // 先消费再运行，重复按钮和旧 toast 不能重复恢复。
  ctx.pendingBackgroundCompletion.current = null;
  ctx.minimizedRef.current = false;
  // 通知继续曾跳过前台通知，资格查询期间原草稿仍可发送；先由原 owner 恢复禁发，再等待 IO。
  ctx.applyOpenState(true);
  ctx.setBackgroundReady(false);
  ctx.setCompletionRunning(true);
  void finish()
    .catch((cause) => {
      // 快照读取也可能延迟失败；取消或换入口后不能用旧错误重新打开弹窗。
      if (ctx.entryEpochRef.current !== operationEpoch) return;
      ctx.setError(getErrorMessage(cause));
      ctx.setCurrentStep("connecting");
      // 显式继续也会等待资格 IO；用户再次收起后，迟到错误只能更新原后台操作。
      if (!ctx.minimizedRef.current) ctx.applyOpenState(true);
    })
    .finally(() => {
      if (ctx.entryEpochRef.current === operationEpoch) ctx.setCompletionRunning(false);
    });
}

export async function runRemoteConnectionAttempt(
  ctx: RemoteConnectionActionContext,
  target: RemoteTarget,
  confirmSourceServerInstall = false,
  preferredDirectoryPath?: string,
  options?: RemoteConnectionCompletionIntent["options"],
  automaticServerUpdateAttempted = false,
): Promise<void> {
  const nextTarget = withDefaultRemoteResourcePackages(target);

  if (ctx.activeRequestIdRef.current) {
    // Bugfix: React 还没来得及把按钮置 disabled 时，快速重复点击会启动多个 SSH host process。
    // 这里在事件入口再做一次并发保护，避免同一个 dialog 产生多条部署流并把上传进度混在一起。
    return;
  }

  const operationEpoch = ++ctx.entryEpochRef.current;
  ctx.setDirectoryPath("");
  ctx.pendingCompletionIntentRef.current = {
    preferredDirectoryPath,
    options,
  };

  ctx.updatePendingRemoteTarget(nextTarget);
  ctx.setLoading(true);
  const sessionsAtStart = new Set(
    Object.keys(useRemoteWorkspaceSessionStore.getState().sessionsById),
  );
  const requestId = createUuid();
  ctx.updateConnectingRequestId(requestId);
  ctx.resetFeedback();
  ctx.resetConnectionLogs();
  ctx.setUpgradeProfileId(null);
  ctx.setCurrentStep("connecting");
  const trace = startUserAction({
    featureId: "workspace.remote.lifecycle",
    action: "connect",
    trigger: "button",
    workspaceKind: "remote",
    remoteKind: nextTarget.kind,
  });
  ctx.activeTraceRef.current = { requestId, trace };
  const finishTrace = (finish: (action: UserActionHandle) => void) => {
    if (ctx.activeTraceRef.current?.requestId !== requestId) return;
    ctx.activeTraceRef.current = null;
    finish(trace);
  };
  try {
    let sessionId: string;
    try {
      const context = confirmSourceServerInstall ? { confirmSourceServerInstall: true } : undefined;
      sessionId = options?.announceReusedConnection
        ? await ctx.onConnect(nextTarget, requestId, context, { announceReusedConnection: true })
        : await ctx.onConnect(nextTarget, requestId, context);
    } catch (error) {
      if (ctx.activeRequestIdRef.current !== requestId) return;
      const reasonCode =
        error && typeof error === "object" && "code" in error ? String(error.code) : "";
      if (reasonCode !== "source-server-install-required") throw error;
      if (!confirmSourceServerInstall) {
        // 安装确认内联在连接阶段，避免在远程弹窗里再套一个确认弹窗，且能让用户看到真实目标。
        const snapshot = await ctx.sourceManagement?.getSnapshot().catch(() => undefined);
        if (ctx.activeRequestIdRef.current !== requestId) return;
        if (snapshot) ctx.applySourceManagementSnapshot(snapshot);
        const failure = error as {
          resolvedWslTarget?: Required<Extract<RemoteTarget, { kind: "wsl" }>>;
        };
        const installTarget =
          nextTarget.kind === "wsl" ? (failure.resolvedWslTarget ?? nextTarget) : nextTarget;
        ctx.updatePendingRemoteTarget(installTarget);
        ctx.setPendingInstallConfirmation(installTarget);
        finishTrace((action) => action.cancel());
        return;
      }
      throw error;
    }
    // 取消/关闭先撤销请求归属；迟到结果只释放临时 session，不能复活旧流程。
    const discardStaleResult = () => {
      if (ctx.activeRequestIdRef.current === requestId) return false;
      if (!sessionsAtStart.has(sessionId)) void ctx.handleCancelSession(sessionId);
      return true;
    };
    if (discardStaleResult()) return;
    const connectedSourceServerId =
      useRemoteWorkspaceSessionStore.getState().sessionsById[sessionId]?.sourceServerId;
    // 识别时刻由连接结果驱动：directory-record 完成后 session 才携带 sourceServerId，
    // 此时展示「已识别为现有设备」并刷新快照，确保新识别设备的名称与目录历史立即可用。
    if (connectedSourceServerId) {
      ctx.setRecognizedSourceServerId(connectedSourceServerId);
      try {
        const nextSnapshot = await ctx.sourceManagement?.getSnapshot();
        if (discardStaleResult()) return;
        if (nextSnapshot) {
          // 经统一 hook 的 generation 判序入口写入，防止旧快照后至覆盖新内容。
          ctx.applySourceManagementSnapshot(nextSnapshot);
          ctx.setRecognizedDeviceName(
            nextSnapshot.servers.find((server) => server.sourceServerId === connectedSourceServerId)
              ?.displayName,
          );
        }
      } catch {
        // 设备名仅用于展示；快照读取失败时保留连接结果，不打断流程。
      }
    }
    if (discardStaleResult()) return;
    // 后台只保留本次意图的完成动作；不能在网络结果到达时恢复旧页面。
    // 设备管理只需 Source 身份，立即释放本次独占 attachment。
    ctx.ownsConnectedSessionRef.current =
      ctx.completion !== "device-management" && !sessionsAtStart.has(sessionId);
    if (ctx.completion === "device-management" && !sessionsAtStart.has(sessionId)) {
      await ctx.handleCancelSession(sessionId);
      if (discardStaleResult()) return;
    }
    ctx.setConnectedSessionId(ctx.completion === "device-management" ? null : sessionId);
    const finishConnection = async () => {
      const isCurrent = () => ctx.entryEpochRef.current === operationEpoch;
      if (!isCurrent()) return;
      if (ctx.minimizedRef.current) {
        deferCompletion();
        return;
      }
      // 读取/保存介绍也会跨过收起事件；前台权限必须与 epoch 一起在 await 后重验。
      const acknowledged =
        !connectedSourceServerId ||
        (await ctx.acknowledgeBoundary(
          () => isCurrent() && !ctx.minimizedRef.current,
          () => ctx.setBlockedCompletion(() => finishConnection),
        ));
      if (!isCurrent()) return;
      if (ctx.minimizedRef.current) {
        deferCompletion();
        return;
      }
      if (!acknowledged) return;
      if (ctx.completion === "device-management") {
        // 设备管理没有目录/项目副作用；只回收本次独占的临时 attachment，物理连接仍由 Source owner 保持。
        // 聊天返回仍需校验成员资格；必须等完成方确认，失败沿用本 flow 的错误和重试边界。
        await ctx.onDeviceConnected?.(
          connectedSourceServerId,
          () => isCurrent() && !ctx.minimizedRef.current,
        );
        if (!isCurrent()) return;
        if (ctx.minimizedRef.current) {
          deferCompletion();
          return;
        }
        finishTrace((action) => action.complete({ resultSource: "platform_result" }));
        ctx.closeDialog({ preserveSession: true });
        return;
      }
      if (ctx.onConnectionReady) {
        await ctx.onConnectionReady(sessionId);
        if (ctx.entryEpochRef.current !== operationEpoch) return;
        finishTrace((action) => action.complete({ resultSource: "platform_result" }));
        return;
      }
      if (preferredDirectoryPath?.trim()) {
        // 目录提交开始后由项目 owner 接管 attachment；取消 UI 不能回收可能已提交成功的会话。
        // 失败仍由下面的 catch 回收或恢复目录选择，介绍等待阶段的取消则由 flow 负责。
        ctx.setConnectedSessionId(null);
        try {
          await ctx.onSelectProject(
            sessionId,
            preferredDirectoryPath,
            options?.localWorkspacePath ?? ctx.localWorkspacePath,
          );
          if (ctx.entryEpochRef.current !== operationEpoch) return;
          ctx.pendingCompletionIntentRef.current = {};
          ctx.minimizedRef.current = false;
          ctx.setDirectoryPath("");
          ctx.resetConnectionLogs();
          ctx.setCurrentStep("device");
          ctx.setConnectedSessionId(null);
          ctx.updatePendingRemoteTarget(null);
          ctx.setRecognizedDeviceName(undefined);
          ctx.updateConnectingRequestId(null);
          ctx.applyOpenState(false);
          finishTrace((action) => action.complete({ resultSource: "platform_result" }));
          return;
        } catch (selectionError) {
          if (ctx.entryEpochRef.current !== operationEpoch) {
            if (!sessionsAtStart.has(sessionId)) void ctx.handleCancelSession(sessionId);
            return;
          }
          if (
            selectionError &&
            typeof selectionError === "object" &&
            "code" in selectionError &&
            selectionError.code === "remote-connection-canceled"
          ) {
            // 成员移除属于意图取消，不是可改目录的 IO 错误；只回收本次新建的 attachment。
            if (!sessionsAtStart.has(sessionId)) await ctx.handleCancelSession(sessionId);
            if (ctx.entryEpochRef.current !== operationEpoch) return;
            ctx.pendingCompletionIntentRef.current = {};
            ctx.onProjectIntentCleared?.();
            ctx.resetFeedback();
            ctx.setCancelled(true);
            finishTrace((action) => action.cancel());
            return;
          }
          // 历史目录可能已被删除或权限变化；保留连接并回退目录浏览器，不能把快速入口变成死路。
          ctx.setError(getErrorMessage(selectionError));
        }
      }
      const completionState = getRemoteConnectionCompletionDialogState("success", {
        directToDirectory: true,
      });
      ctx.setConnectedSessionId(sessionId);
      ctx.setCurrentStep(completionState.step);
      ctx.minimizedRef.current = false;
      ctx.applyOpenState(completionState.open);
      finishTrace((action) => action.complete({ resultSource: "platform_result" }));
    };
    const deferCompletion = () => {
      ctx.setConnectedSessionId(ctx.completion === "device-management" ? null : sessionId);
      const continueConnection = async () => {
        if (connectedSourceServerId && ctx.sourceManagement) {
          const latest = await ctx.sourceManagement.getSnapshot();
          if (ctx.entryEpochRef.current !== operationEpoch) return;
          ctx.applySourceManagementSnapshot(latest);
          if (
            !latest.servers.some((server) => server.sourceServerId === connectedSourceServerId) ||
            !latest.states.some(
              (state) =>
                state.sourceServerId === connectedSourceServerId && state.state === "online",
            )
          ) {
            if (ctx.completion !== "device-management" && !sessionsAtStart.has(sessionId))
              await ctx.handleCancelSession(sessionId);
            if (ctx.entryEpochRef.current !== operationEpoch) return;
            ctx.setConnectedSessionId(null);
            ctx.minimizedRef.current = true;
            ctx.setError(ctx.intl.formatMessage({ id: "project.connectionUnavailable" }));
            return;
          }
        }
        await finishConnection();
      };
      ctx.pendingBackgroundCompletion.current = continueConnection;
      ctx.setBackgroundReady(true);
      toast(ctx.intl.formatMessage({ id: "remote.background.ready" }), {
        variant: "info",
        dismissible: true,
        dismissLabel: ctx.intl.formatMessage({ id: "common.close" }),
        dedupeKey: `remote-connection:${ctx.openIntentId ?? 0}:${operationEpoch}`,
        actionLabel: ctx.intl.formatMessage({ id: "remote.background.continue" }),
        onAction: () => {
          if (
            ctx.entryEpochRef.current !== operationEpoch ||
            ctx.pendingBackgroundCompletion.current !== continueConnection
          )
            return;
          runResumeBackgroundAction(ctx);
        },
      });
      finishTrace((action) => action.complete({ resultSource: "platform_result" }));
    };
    await finishConnection();
  } catch (connectError) {
    if (ctx.activeRequestIdRef.current !== requestId) return;
    if (
      connectError &&
      typeof connectError === "object" &&
      "code" in connectError &&
      connectError.code === "remote-connection-canceled"
    ) {
      ctx.resetFeedback();
      ctx.setCancelled(true);
      finishTrace((action) => action.cancel());
      return;
    }
    const completionState = getRemoteConnectionCompletionDialogState("error");
    const failure = connectError as {
      code?: unknown;
      retryable?: unknown;
      profileId?: unknown;
      resolvedWslTarget?: Required<Extract<RemoteTarget, { kind: "wsl" }>>;
    };
    const reasonCode = typeof failure.code === "string" ? failure.code : undefined;
    const errorMessage = formatRemoteConnectionError({
      fallback: getErrorMessage(connectError),
      reasonCode,
      retryable: typeof failure.retryable === "boolean" ? failure.retryable : undefined,
      formatMessage: ctx.intl.formatMessage,
    });
    ctx.setErrorCode(reasonCode);
    ctx.setRawError(getErrorMessage(connectError));
    ctx.setError(errorMessage);
    ctx.setCurrentStep(completionState.step);
    if (!ctx.minimizedRef.current) ctx.applyOpenState(completionState.open);
    finishTrace((action) => action.fail({ failureStage: "remote_connect" }));
    if (reasonCode === "source-server-upgrade-required" && nextTarget.kind !== "server") {
      const failedTarget =
        nextTarget.kind === "wsl" ? (failure.resolvedWslTarget ?? nextTarget) : nextTarget;
      ctx.updatePendingRemoteTarget(failedTarget);
      await runResumeRequiredServerUpdate(
        ctx,
        failedTarget,
        { preferredDirectoryPath, options },
        operationEpoch,
        automaticServerUpdateAttempted,
        typeof failure.profileId === "string" ? failure.profileId : undefined,
      );
    }
  } finally {
    // 所有失去归属的返回都结束旁路遥测；显式取消已在撤销请求前同步结算。
    finishTrace((action) => action.cancel());
    // 成功恢复原目录会先清空 requestId；仍属同一流程时必须结束 busy，取消/重试则由新 epoch 接管。
    if (ctx.entryEpochRef.current === operationEpoch) {
      ctx.activeRequestIdRef.current = null;
      ctx.setLoading(false);
    }
  }
}
