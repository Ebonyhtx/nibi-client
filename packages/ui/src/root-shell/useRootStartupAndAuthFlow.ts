import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "@/components/ui/toast.js";
import type { ModelSelectionState } from "@/hooks/useModelSelectionView.js";
import { useOAuth } from "@/hooks/useOAuth.js";
import type { WorkspacePersistenceGate } from "@/hooks/useTabPersistence.js";
import type { IntlInstance } from "@/i18n/IntlProvider.js";
import { resolveProviderAvailabilityState } from "@/lib/modelProviderAvailability.js";
import {
  isProviderStartupSyncPending,
  shouldBlockRootRender,
  shouldEnableProviderAvailabilityLoginEntryGuard,
  shouldOpenFallbackWorkspaceAfterCreate,
  shouldResolveProviderStartupState,
} from "@/lib/rootStartupGate.js";
import { setPendingSettingsSectionIntent } from "@/lib/settingsNavigation.js";
import { logger } from "@/logger.js";
import { consumeNibiJwtInvalidRestartMarker } from "@/root/nibiJwtInvalidRestartMarker.js";
import { useProviderAvailabilityLoginEntryGuard } from "@/root/useProviderAvailabilityLoginEntryGuard.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { useNibiStore } from "@/store/StoreProvider.js";
import { useTabStoreApi } from "@/store/TabStoreProvider.js";
import { isWorkspaceTab } from "@/store/tabStore.js";
import {
  readComposerWorkspaceScope,
  readV4ComposerDraft,
  V4_DRAFT_SCOPE_ROOT,
} from "@/v4/composer/composerDraftStore.js";
import type { LoginCompleteReason } from "@/WelcomeScreen.js";
import type { IServiceAccessor } from "@nibi/services";
import type { AppSettings, UserInfo } from "@nibi/shared";

/**
 * Decentralized Route B: no startup hosted account login gate.
 * Users enter the workspace directly and configure any provider/local model in Settings.
 */
const NIBI_ACCOUNT_GATE_ENABLED = false;
const ACCOUNT_GATE_DISMISSED_STORAGE_KEY = "nibi:account-gate:dismissed";

function isAccountGateDismissed(): boolean {
  try {
    return globalThis.localStorage?.getItem(ACCOUNT_GATE_DISMISSED_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

function persistAccountGateDismissed(): void {
  try {
    globalThis.localStorage?.setItem(ACCOUNT_GATE_DISMISSED_STORAGE_KEY, "1");
  } catch {
    // 存储不可用时退化为每次启动提示（不影响功能）。
  }
}

export type WelcomeScreenOpenReason =
  | "startup-provider-required"
  | "manual-login"
  | "provider-request"
  | "logout-provider-required"
  | "session-expired";

export interface UseRootStartupAndAuthFlowParams {
  intl: IntlInstance;
  isDesktop?: boolean;
  isWebRemoteControlRoot: boolean;
  user: UserInfo | null;
  isRestoringOAuthSession: boolean;
  appSettings: AppSettings | null | undefined;
  /** 应用设置的首次读取是否已结束（成功或失败都算结束）。 */
  appSettingsLoaded: boolean;
  refreshAppSettings: () => Promise<unknown>;
  refreshProviderState: () => Promise<void>;
  rootModelSelectionState: ModelSelectionState;
  readRootModelSelectionView: () => ReturnType<
    IServiceAccessor["modelSelectionService"]["getView"]
  >;
}

export function useRootStartupAndAuthFlow({
  intl,
  isDesktop,
  isWebRemoteControlRoot,
  user,
  isRestoringOAuthSession,
  appSettings,
  appSettingsLoaded,
  refreshAppSettings,
  refreshProviderState,
  rootModelSelectionState,
  readRootModelSelectionView,
}: UseRootStartupAndAuthFlowParams) {
  const tabStoreApi = useTabStoreApi();
  const [welcomeScreenOpenReason, setWelcomeScreenOpenReason] =
    useState<WelcomeScreenOpenReason | null>(() =>
      consumeNibiJwtInvalidRestartMarker() ? "session-expired" : null,
    );
  // 上游 provider family / 套餐域迁移已随 Coding Plan 业务线移除；启动门禁直接视为完成。
  const providerFamilyDomainMigrationComplete = true;
  const loginEntryRequest = useNibiStore((state) => state.loginEntryRequest);
  const rootModelSelectionView =
    rootModelSelectionState.status === "ready" ? rootModelSelectionState.view : null;
  const isResolvingStartupAuthState = isRestoringOAuthSession;
  const rootProviderAvailability = resolveProviderAvailabilityState({
    modelSelectionView: rootModelSelectionView,
  });
  const providerStartupSyncPending = isProviderStartupSyncPending({
    providerFamilyDomainMigrationComplete,
    modelSelectionViewHydrated:
      rootProviderAvailability.hydrated || rootModelSelectionState.status === "error",
  });
  const providerAvailabilityLoginEntryGuardEnabled =
    shouldEnableProviderAvailabilityLoginEntryGuard({
      isWebRemoteControlRoot,
    });
  const { startupCheckCompleted: providerAvailabilityStartupCheckCompleted } =
    useProviderAvailabilityLoginEntryGuard({
      enabled: providerAvailabilityLoginEntryGuardEnabled,
      user,
      isRestoringOAuthSession: isResolvingStartupAuthState || providerStartupSyncPending,
      settingsLoaded: appSettingsLoaded,
      providerFamilyDomain: appSettings?.providerFamilyDomain,
      modelSelectionView: rootModelSelectionView,
      modelSelectionError:
        rootModelSelectionState.status === "error" ? rootModelSelectionState.error : undefined,
      refreshProviderState,
      readModelSelectionView: readRootModelSelectionView,
      setLoginEntryOpen: (open) => {
        setWelcomeScreenOpenReason((currentReason) => {
          if (open) {
            // NIBI 没有账号体系：启动时的 provider 门禁不再弹登录卡片，缺 provider 走空状态提示
            // 与「设置 → 模型服务」。这条是首启那张"使用 API key"卡片的真实来源。
            return NIBI_ACCOUNT_GATE_ENABLED && !isAccountGateDismissed()
              ? "startup-provider-required"
              : null;
          }
          // JWT 过期提示确认后会先写入 session-expired，随后 provider
          // 启动门禁以 open=false 收尾。这里若无条件清空，会覆盖重新登录页并回到工作区。
          // 门禁只能关闭自己拥有的启动登录态，不能清理其它交互来源的 reason。
          return currentReason === "startup-provider-required" ? null : currentReason;
        });
      },
    });
  const isResolvingProviderStartupState = shouldResolveProviderStartupState({
    isWebRemoteControlRoot,
    providerStartupSyncPending,
    providerAvailabilityStartupCheckCompleted,
  });
  const isStartupProviderLoginEntryOpen = welcomeScreenOpenReason === "startup-provider-required";
  // 首次安装时 provider 登录入口判定晚于 workspace 注入，ChatView 会先 mount 并触发草稿预热。
  // 这里把 provider 启动检查纳入 workspace 恢复门禁，避免未连接账号前启动 Nibi session。
  const canRestoreWorkspaceSession =
    !isResolvingStartupAuthState &&
    !isResolvingProviderStartupState &&
    !isStartupProviderLoginEntryOpen;
  const workspacePersistenceGate = useMemo<WorkspacePersistenceGate>(
    () => ({ canPersist: false, restoreFailed: false }),
    [],
  );

  // 左下角账号入口（页脚头像菜单里的「登录 NIBI」）：打开应用内登录 Hero（manual-login）。
  // Hero 是可关闭的登录页：登录/取消/失败都有可见状态，「稍后」随时回到工作区。
  // 实际的 startLogin 由 Hero 的 LoginPanel 发起；关闭时取消 pending，避免迟到回调换号。
  const nibiLogin = useOAuth();
  const handleOpenLoginEntry = useCallback(() => {
    if (!isDesktop) {
      // nibi:// 回调只在桌面端注册；网页端发起登录会停在浏览器里，不如直接说清。
      toast(intl.formatMessage({ id: "nibi.login.desktopOnly" }));
      return;
    }
    // 已打开的登录/过期页保持原 reason：各 reason 的关闭语义不同（session-expired 不允许「稍后」），
    // 不能被后到的统一登录请求降级成可关闭的 manual-login。
    setWelcomeScreenOpenReason((current) => current ?? "manual-login");
  }, [intl, isDesktop]);

  const handleReauthenticationRequired = useCallback(() => {
    if (NIBI_ACCOUNT_GATE_ENABLED) {
      setWelcomeScreenOpenReason("session-expired");
      return;
    }
    // 无欢迎页门禁时"重新登录"也不能是空操作：用户刚在过期弹窗点了确认，
    // 直接发起 NIBI OAuth（与左下角登录入口同一条流程）。
    handleOpenLoginEntry();
  }, [handleOpenLoginEntry]);

  useEffect(() => {
    if (!loginEntryRequest) {
      return;
    }
    // 远控弹层的「登录」、市场活动的登录 CTA 都只往 store 里写请求，真正的入口在 Root。
    // 这里曾经只做了 `void loginEntryRequest`，没有任何组件消费，导致点击后完全没反应。
    // 统一走左下角同一入口：Hero 打开后由 LoginPanel 按请求里的 providerId 自动发起登录。
    handleOpenLoginEntry();
  }, [handleOpenLoginEntry, loginEntryRequest]);

  // Hero 的「使用 API key」：关闭登录页并跳到 设置 → 模型配置，不再在登录页里
  // 引导用户去上游（Z.ai/BigModel）选套餐——分家后那些不是 NIBI 的服务。
  const handleOpenApiKeySettings = useCallback(() => {
    void nibiLogin.cancel("nibi");
    setWelcomeScreenOpenReason(null);
    setPendingSettingsSectionIntent("modelProvider");
    tabStoreApi.getState().openSettingsTab();
  }, [nibiLogin, tabStoreApi]);

  const handleWelcomeScreenDismiss = useCallback(() => {
    // 首启门禁的「稍后再说」要持久化：跳过用户不该每次启动都被再拦一次。
    if (welcomeScreenOpenReason === "startup-provider-required") {
      persistAccountGateDismissed();
    }
    void nibiLogin.cancel("nibi");
    setWelcomeScreenOpenReason(null);
  }, [nibiLogin, welcomeScreenOpenReason]);

  const createWelcomeScreenCompleteHandler = useCallback(
    (
      workspaceShellPath: string | null,
      allowOpenWorkspace: boolean,
      handleEnsureConversationWorkspace: () => Promise<unknown>,
    ) =>
      async (reason: LoginCompleteReason) => {
        if (reason === "oauth") {
          // 登录成功需要可见确认：Hero 会立刻关闭，光靠左下角头像变化太隐蔽。
          toast(intl.formatMessage({ id: "login.success" }));
        }
        await refreshAppSettings();
        if (
          welcomeScreenOpenReason !== "startup-provider-required" ||
          workspaceShellPath ||
          !allowOpenWorkspace
        ) {
          setWelcomeScreenOpenReason(null);
          return;
        }

        try {
          await handleEnsureConversationWorkspace();
        } catch (error) {
          logger.error("[Root] 登录后创建默认 workspace 失败", {
            error,
            reason,
          });
        } finally {
          setWelcomeScreenOpenReason(null);
        }
      },
    [intl, refreshAppSettings, welcomeScreenOpenReason],
  );

  return {
    welcomeScreenOpenReason,
    isResolvingStartupAuthState,
    providerStartupSyncPending,
    isResolvingProviderStartupState,
    isStartupProviderLoginEntryOpen,
    canRestoreWorkspaceSession,
    workspacePersistenceGate,
    handleReauthenticationRequired,
    handleOpenLoginEntry,
    handleOpenApiKeySettings,
    handleWelcomeScreenDismiss,
    createWelcomeScreenCompleteHandler,
  };
}

export function useRootFallbackWorkspaceEffect(params: {
  services: IServiceAccessor;
  isResolvingStartupAuthState: boolean;
  isResolvingProviderStartupState: boolean;
  isRestoring: boolean;
  isBootstrappingInitialWorkspace: boolean;
  isStartupProviderLoginEntryOpen: boolean;
  workspaceShellPath: string | null;
  isSettingsTabActive: boolean;
  allowOpenWorkspace: boolean;
  handleSelectConversationWorkspace: (path: string) => void;
  setWorkspaceActionError: (error: string | null) => void;
  setIsCreatingFallbackWorkspace: (creating: boolean) => void;
}): void {
  const tabStoreApi = useTabStoreApi();
  const didRequestFallbackWorkspaceRef = useRef(false);
  const rootInnerMountedRef = useRef(true);

  useEffect(() => {
    return () => {
      rootInnerMountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (
      shouldBlockRootRender({
        isResolvingStartupAuthState: params.isResolvingStartupAuthState,
        isResolvingProviderStartupState: params.isResolvingProviderStartupState,
        isRestoring: params.isRestoring,
        isBootstrappingInitialWorkspace: params.isBootstrappingInitialWorkspace,
      }) ||
      params.isStartupProviderLoginEntryOpen ||
      params.workspaceShellPath ||
      params.isSettingsTabActive ||
      !params.allowOpenWorkspace ||
      didRequestFallbackWorkspaceRef.current
    ) {
      return;
    }

    didRequestFallbackWorkspaceRef.current = true;
    params.setIsCreatingFallbackWorkspace(true);
    // 以前 tab store 的默认空态会把 Root 带到打开工作区中间页。
    // 删除整页流程后，启动恢复为空或入口没有传 initialWorkspacePath 时必须在 Root
    // 兜底落到默认 workspace，避免用户先看到一张“打开工作区”中间页或空白页。
    // 这里不能用当前 effect 的 cleanup 作为异步取消标记：setIsCreatingFallbackWorkspace
    // 或 addTab 后的 workspaceShellPath 变化都会让 React 先跑 cleanup，若因此跳过 finally，
    // 启动 loading gate 会永远保持 true。
    params.services.fileService
      .ensureConversationWorkspace()
      .then((result) => {
        // 启动兜底创建目录可能早于会话恢复发起、晚于恢复完成返回。
        // 返回后必须按 tab store 最新 active workspace 再判一次，避免迟到的默认项目抢走上次恢复的 tab。
        if (
          !shouldOpenFallbackWorkspaceAfterCreate({
            isMounted: rootInnerMountedRef.current,
            activeWorkspacePath: tabStoreApi.getState().activeWorkspacePath,
          })
        ) {
          return;
        }
        params.handleSelectConversationWorkspace(result.path);
      })
      .catch((error) => {
        if (!rootInnerMountedRef.current) {
          return;
        }
        logger.error("[Root] 启动兜底创建默认 workspace 失败", { error });
        params.setWorkspaceActionError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (rootInnerMountedRef.current) {
          params.setIsCreatingFallbackWorkspace(false);
        }
      });
  }, [
    params.allowOpenWorkspace,
    params.handleSelectConversationWorkspace,
    params.isBootstrappingInitialWorkspace,
    params.isResolvingProviderStartupState,
    params.isResolvingStartupAuthState,
    params.isRestoring,
    params.isSettingsTabActive,
    params.isStartupProviderLoginEntryOpen,
    params.services.fileService,
    params.setIsCreatingFallbackWorkspace,
    params.setWorkspaceActionError,
    params.workspaceShellPath,
    tabStoreApi,
  ]);
}

export function restoreComposerDraftIntentsForTabs(
  composerClientNamespace: string,
  tabStoreApi: ReturnType<typeof useTabStoreApi>,
): void {
  // 桌面刷新通过历史 tab 恢复，不经过 initialWorkspace 入口。先恢复项目意图，
  // 再打开首屏门禁，避免 Composer 按未归类范围读取并预热同目录的项目草稿。
  for (const tab of tabStoreApi.getState().tabs) {
    if (!isWorkspaceTab(tab)) continue;
    const workspace = useNibiSessionStore
      .getState()
      .getWorkspaceState(tab.workspacePath, tab.workspaceIdentity);
    if (workspace.activeTaskId || workspace.draftProjectId !== undefined) continue;
    const scope = readComposerWorkspaceScope(
      tab.workspacePath,
      tab.workspaceIdentity,
      composerClientNamespace,
    );
    if (!scope) continue;
    const draft = readV4ComposerDraft(
      tab.workspacePath,
      tab.workspaceIdentity,
      V4_DRAFT_SCOPE_ROOT,
      scope,
    );
    useNibiSessionStore.getState().startDraft(tab.workspacePath, undefined, tab.workspaceIdentity, {
      projectId: scope.projectId,
      taskGroupId: draft?.taskGroupId,
    });
    logger.info("[Root] 已恢复新建草稿归属", {
      workspacePath: tab.workspacePath,
      workspaceIdentity: tab.workspaceIdentity,
      projectId: scope.projectId,
    });
  }
}
