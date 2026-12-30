import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { resolveConversationWorkspaceTarget } from "@/conversation-workspace-target/index.js";
import { ScopedErrorBoundary } from "@/ErrorBoundary.js";
import {
  useDynamicWorkflowAvailabilityLoader,
  useDynamicWorkflowUserModeSync,
} from "@/hooks/useDynamicWorkflowAvailability.js";
import { useModelSelectionServiceView } from "@/hooks/useModelSelectionView.js";
import { useComposerClientNamespace } from "@/hooks/useServices.js";
import { useSettings } from "@/hooks/useSettingService.js";
import { useTokenRefresh } from "@/hooks/useTokenRefresh.js";
import { useWebRemoteControlStatus } from "@/hooks/useWebRemoteControlStatus.js";
import { useWorkspaceServices } from "@/hooks/useWorkspaceServices.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import { shouldShowRootStartupLoading } from "@/lib/rootStartupGate.js";
import { logger } from "@/logger.js";
import { OccupationOnboarding } from "@/onboarding/OccupationOnboarding.js";
import { RemoteProjectPicker } from "@/project-sidebar/RemoteProjectPicker.js";
import { RemoteProjectPresentationProvider } from "@/hooks/RemoteProjectPresentationContext.js";
import { RemoteWorkspaceControllerProvider } from "@/remote/useRemoteWorkspaceController.js";
import { RequestSecurityWorkspaceBridge } from "@/request-security-edition/index.js";
import { RootShell } from "@/root/RootShell.js";
import { RootStartupLoading } from "@/root/RootStartupLoading.js";
import { resolveRootWorkspaceShellTarget } from "@/root/rootWorkspaceShellTarget.js";
import { useSourceServerUpdateNotifications } from "@/root/sourceServerUpdateNotifications.js";
import type { RootProps } from "@/root/types.js";
import { useBotBroadcastEffects } from "@/root/useBotBroadcastEffects.js";
import { useDesktopNativeThemeSync } from "@/root/useDesktopNativeThemeSync.js";
import { useRemoteWorkspaceHistory } from "@/root/useRemoteWorkspaceHistory.js";
import { useRemoteWorkspaceTabLifecycle } from "@/root/useRemoteWorkspaceTabLifecycle.js";
import { useRootOAuthEffects } from "@/root/useRootOAuthEffects.js";
import { useRootPlatformEffects } from "@/root/useRootPlatformEffects.js";
import { useRootProviderSettingsSnapshot } from "@/root/useRootProviderSettingsSnapshot.js";
import { useRootProviderStateRefresh } from "@/root/useRootProviderStateRefresh.js";
import { useRootWorkspaceActions } from "@/root/useRootWorkspaceActions.js";
import {
  RootDirectoryBrowserDialog,
  RootModelSelectionErrorBanner,
  RootProviders,
  RootRemoteConnectionDialogHost,
  restoreComposerDraftIntentsForTabs,
  useRootFallbackWorkspaceEffect,
  useRootRemoteConnectionController,
  useRootRuntimeSyncEffects,
  useRootStartupAndAuthFlow,
  useRootTelemetryAndBridgeEffects,
  type RemoteWorkspaceConnectionDeps,
} from "@/root-shell/index.js";
import { applyTheme, type Theme } from "@/useTheme.js";
import { setPendingSettingsSectionIntent } from "@/lib/settingsNavigation.js";
import { useNibiSessionStore } from "@/store/nibiSessionStore.js";
import { registerBaseWorkspaceServices } from "@/store/remoteWorkspaceSessionStore.js";
import { useNibiStore } from "@/store/StoreProvider.js";
import { useTabStore, useTabStoreApi } from "@/store/TabStoreProvider.js";
import { isSettingsTab, isWorkspaceTab } from "@/store/tabStore.js";
import { useTabPersistence } from "@/hooks/useTabPersistence.js";
import { useWebRemoteControlAuthSync } from "@/web-remote-control/app/useWebRemoteControlAuthSync.js";
import { useWebRemoteControlFeatureEnabled } from "@/WebRemoteControlFeatureProvider.js";

const SettingsPage = lazy(() =>
  import("@/SettingsPage.js").then((module) => ({ default: module.SettingsPage })),
);
const WelcomeScreen = lazy(() =>
  import("@/WelcomeScreen.js").then((module) => ({ default: module.WelcomeScreen })),
);
const RootWorkspaceContent = lazy(() =>
  import("@/root/RootWorkspaceContent.js").then((module) => ({
    default: module.RootWorkspaceContent,
  })),
);
const OnboardingDialog = lazy(() =>
  import("@/onboarding/OnboardingDialog.js").then((module) => ({
    default: module.OnboardingDialog,
  })),
);

/**
 * Root —— 应用根组件
 *
 * 外层挂载 StoreProvider（连接广播服务）+ TabStoreProvider，内层处理认证和路由。
 */
export function Root(props: RootProps) {
  return (
    <RootProviders props={props}>
      <RootInner {...props} />
    </RootProviders>
  );
}

function RootInner({
  services,
  platform,
  initialWorkspaceAbsPath,
  unavailableWorkspacePath,
  initialWorkspaceIdentity,
  initialWorkspacePurpose,
  initialTaskId,
  initialTaskDraft,
  isDesktop,
  isMacDesktop,
  isWindowsDesktop,
  restoreSession = true,
  supportsSettings = true,
  allowOpenWorkspace = true,
  preferDirectoryBrowser,
  supportsEmbeddedBrowser: explicitSupportsEmbeddedBrowser,
  allowRemoteWorkspace = true,
  webRemoteControlWorkspaceSwitcher,
  initialSidebarFileTreeOpen,
  initialWebRemoteControlMobileNavigationIntent,
  webRemoteControlTerminalTransportState,
  initialWorkspaceLoadingFallback,
}: RootProps) {
  // 动态工作流默认快照的唯一发布点（NIBI 自有默认，不再依赖上游套餐灰度）。
  useDynamicWorkflowAvailabilityLoader();

  const { intl, locale } = useNibiIntl();
  const handleRemoteConnectionTargetChange = useSourceServerUpdateNotifications({
    enabled: isDesktop === true,
    management: services.sourceServerManagementService,
  });
  const theme = useNibiStore((state) => state.theme);
  const setTheme = useNibiStore((state) => state.setTheme);
  const user = useNibiStore((state) => state.user);
  const isRestoringOAuthSession = useNibiStore((state) => state.isRestoringOAuthSession);
  useWebRemoteControlAuthSync(platform, services.oauthService, user?.id, isRestoringOAuthSession);
  const setUser = useNibiStore((state) => state.setUser);
  const setIsRestoringOAuthSession = useNibiStore((state) => state.setIsRestoringOAuthSession);
  const setOAuthError = useNibiStore((state) => state.setOAuthError);
  const oauthPollingActive = useNibiStore((state) => state.oauthPollingActive);
  const setOAuthPollingActive = useNibiStore((state) => state.setOAuthPollingActive);
  const markOAuthSuccess = useNibiStore((state) => state.markOAuthSuccess);
  const {
    settings: appSettings,
    loading: appSettingsLoading,
    refresh: refreshAppSettings,
  } = useSettings();
  // docs/dynamic-workflow/launch.md「The user's choice」：设置里的动态工作流选择变化后，通知本窗口
  // 的 Host 重发 CLI 策略（并转发给远程 Host），再重读灰度快照。
  useDynamicWorkflowUserModeSync({
    settingsLoaded: Boolean(appSettings),
    userMode: appSettings?.dynamicWorkflowMode,
    nibiAgentService: services.nibiAgentService,
  });
  const rootModelSelectionRead = useModelSelectionServiceView(services.modelSelectionService);
  const readRootModelSelectionView = useCallback(
    () => services.modelSelectionService.getView(),
    [services.modelSelectionService],
  );
  const [isCreatingFallbackWorkspace, setIsCreatingFallbackWorkspace] = useState(false);
  const [isBootstrappingInitialWorkspace, setIsBootstrappingInitialWorkspace] = useState(
    Boolean(initialWorkspaceAbsPath),
  );
  const [hasEnteredNativeThemeSyncSurface, setHasEnteredNativeThemeSyncSurface] = useState(false);

  const tabs = useTabStore((state) => state.tabs);
  const windowWorkspaceTabs = useMemo(() => tabs.filter(isWorkspaceTab), [tabs]);
  const activeTabId = useTabStore((state) => state.activeTabId);
  const activeWorkspacePath = useTabStore((state) => state.activeWorkspacePath);
  const activeWorkspaceIdentity = useTabStore((state) => state.activeWorkspaceIdentity);
  const activeTab = activeTabId ? (tabs.find((tab) => tab.id === activeTabId) ?? null) : null;
  const activeWorkspaceTab = activeTab && isWorkspaceTab(activeTab) ? activeTab : null;
  const isSettingsTabActive = activeTab ? isSettingsTab(activeTab) : false;
  const {
    workspaceShellPath,
    workspaceIdentity: workspaceShellIdentity,
    workspaceRemoteSessionId: workspaceShellRemoteSessionId,
  } = resolveRootWorkspaceShellTarget({
    activeWorkspaceTab,
    activeWorkspacePath,
    activeWorkspaceIdentity,
    // Settings 覆盖时仍使用被覆盖 tab 的完整远程身份，避免通知与侧栏建立重复订阅。
    workspaceTabs: windowWorkspaceTabs,
  });
  const workspaceScopedServices = useWorkspaceServices(
    workspaceShellPath,
    workspaceShellRemoteSessionId,
    workspaceShellIdentity,
  );
  const localWorkspacePathForRemoteConnection = useTabStore((state) => {
    const current = state.activeTabId
      ? state.tabs.find((tab) => tab.id === state.activeTabId)
      : null;
    if (
      !current ||
      !isWorkspaceTab(current) ||
      current.remoteSessionId ||
      current.remoteTarget ||
      current.workspaceIdentity ||
      current.workspacePurpose === "conversation"
    ) {
      return undefined;
    }
    return current.workspacePath;
  });
  const addTab = useTabStore((state) => state.addTab);
  const activateTabByPath = useTabStore((state) => state.activateTabByPath);
  const tabStoreApi = useTabStoreApi();
  const webRemoteControlFeatureEnabled = useWebRemoteControlFeatureEnabled();
  // Bugfix: WebRemoteControlDialog 只是可开关的展示入口，不能由它的本地 state 决定全局远控状态。
  // Root 直接轮询 main 进程状态，让远控会话 running/active 成为唯一真值来源。
  useWebRemoteControlStatus({
    enabled: Boolean(webRemoteControlFeatureEnabled && isDesktop),
  });
  const refreshProviderState = useRootProviderStateRefresh(services);
  useRootProviderSettingsSnapshot(services);

  const shouldPreferDirectoryBrowser = Boolean(preferDirectoryBrowser);
  const supportsEmbeddedBrowser = explicitSupportsEmbeddedBrowser ?? Boolean(isDesktop);
  const isWebRemoteControlRoot = Boolean(webRemoteControlWorkspaceSwitcher);

  const startupAuthFlow = useRootStartupAndAuthFlow({
    intl,
    isDesktop,
    isWebRemoteControlRoot,
    user,
    isRestoringOAuthSession,
    appSettings,
    appSettingsLoaded: !appSettingsLoading,
    refreshAppSettings,
    refreshProviderState,
    rootModelSelectionState: rootModelSelectionRead.state,
    readRootModelSelectionView,
  });

  useEffect(() => {
    registerBaseWorkspaceServices(services);
    if (typeof window !== "undefined") {
      (window as Window & { __NIBI_SNAPSHOT_READY__?: boolean }).__NIBI_SNAPSHOT_READY__ = true;
    }
  }, [services]);

  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }
    const onSnapshotScene = (event: Event) => {
      const detail = (event as CustomEvent<{ scene?: string; theme?: Theme }>).detail;
      if (!detail) return;
      if (detail.theme) {
        setTheme(detail.theme);
        applyTheme(detail.theme);
      }
      if (detail.scene === "settings-theme-gallery") {
        setPendingSettingsSectionIntent("appearance");
        tabStoreApi.getState().openSettingsTab();
        return;
      }
      const state = tabStoreApi.getState();
      const firstWorkspace = state.tabs.find(isWorkspaceTab);
      if (firstWorkspace) {
        state.activateTab(firstWorkspace.id);
      } else if (initialWorkspaceAbsPath) {
        state.addTab(initialWorkspaceAbsPath);
      }
    };
    window.addEventListener("nibi:snapshot-scene", onSnapshotScene);
    return () => window.removeEventListener("nibi:snapshot-scene", onSnapshotScene);
  }, [initialWorkspaceAbsPath, setTheme, tabStoreApi]);
  useBotBroadcastEffects(services, tabStoreApi);

  const remoteHistoryDepsRef = useRef<RemoteWorkspaceConnectionDeps | null>(null);
  const remoteController = useRootRemoteConnectionController({
    services,
    depsRef: remoteHistoryDepsRef,
  });
  const handleOpenDirectoryBrowser = useCallback(() => {
    remoteController.setDirectoryBrowserOpen(true);
  }, [remoteController.setDirectoryBrowserOpen]);

  const {
    setWorkspaceActionError,
    startDraftInWorkspace,
    startNewTaskFromActiveWorkspace,
    handleLogout,
    handleSelectProject,
    handleSelectConversationWorkspace,
    handleResolveConversationWorkspace,
    handleEnsureConversationWorkspace,
    handleCreateConversationTask,
    handleOpenWorkspace,
    handleOpenFolderFromWorkspaceMenu,
    handleCreateTask,
    handleBackFromSettings,
  } = useRootWorkspaceActions({
    intl,
    platform,
    services,
    tabStoreApi,
    addTab,
    activeWorkspacePath,
    activeWorkspaceIdentity,
    supportsSettings,
    allowOpenWorkspace,
    preferDirectoryBrowser: shouldPreferDirectoryBrowser,
    openDirectoryBrowser: handleOpenDirectoryBrowser,
    refreshProviderState,
    setOAuthError,
    setUser,
    userId: user?.id,
    onOpenRemoteConnection: allowRemoteWorkspace
      ? remoteController.handleOpenRemoteConnection
      : undefined,
    openRemoteProjectWorkspace: remoteController.openPreparedRemoteProjectWorkspace,
    openMobileProjectDraft: webRemoteControlWorkspaceSwitcher?.openProjectDraft,
    workbenchGroupClientMode: isWebRemoteControlRoot
      ? "web-remote-replayable"
      : "desktop-continuous",
  });

  const handleRemoteWorkspaceActivated = useCallback(
    ({
      workspacePath,
      workspaceIdentity,
      restoreSelection,
      projectId,
    }: {
      workspacePath: string;
      workspaceIdentity: string;
      restoreSelection?: boolean;
      projectId?: string | null;
    }) => {
      // 桌面重连只恢复连接，不得把已选会话覆盖成草稿；手机仍沿用 replayable 入口。
      const selectedTask = useNibiSessionStore
        .getState()
        .getWorkspaceState(workspacePath, workspaceIdentity).activeTaskId;
      if (!isDesktop || !restoreSelection || !selectedTask) {
        if (projectId !== undefined) {
          logger.info("[Root] 按原项目初始化远程草稿", { workspaceIdentity, projectId });
        }
        startDraftInWorkspace(workspacePath, workspaceIdentity, { projectId });
      }
    },
    [isDesktop, startDraftInWorkspace],
  );

  const {
    remoteWorkspaceSessions,
    reconnectingRemoteWorkspaceKeys,
    remoteWorkspaceRecoveryByWorkspaceKey,
    remoteWorkspaceErrorByWorkspaceKey,
    buildPersistedTabPatch,
    restorePersistedSession: restoreWorkspaceTabs,
    handleCancelRemoteProject,
    handleSelectRemoteProject,
    handleConnectRemote,
    handleReconnectRemoteWorkspace,
    remoteWorkspaceController,
  } = useRemoteWorkspaceHistory({
    intl,
    services,
    platform,
    supportsSettings,
    isDesktop,
    allowRemoteWorkspace,
    // conversation backing workspace 只属于本地桌面主恢复链路；远程窗口和手机
    // shared-host attachment 不能因此创建独立本地 runtime 或改变 replayable 边界。
    ensureConversationWorkspaceOnRestore: isDesktop && restoreSession && !initialWorkspaceIdentity,
    deferInactiveWorkspaceRestore: isDesktop && restoreSession && !initialWorkspaceIdentity,
    unavailableWorkspacePath,
    tabStoreApi,
    activateTabByPath,
    addTab,
    persistenceGate: startupAuthFlow.workspacePersistenceGate,
    onWorkspaceActivated: handleRemoteWorkspaceActivated,
    onOpenRemoteConnection: remoteController.handleOpenRemoteConnection,
    manuallyOpeningWorkspaceTabId:
      remoteController.remoteConnectionDialogOpen || remoteController.remoteConnectionInProgress
        ? remoteController.remoteConnectionOpenPreference?.preferredWorkspaceTabId
        : undefined,
  });

  remoteHistoryDepsRef.current = {
    handleConnectRemote:
      handleConnectRemote as RemoteWorkspaceConnectionDeps["handleConnectRemote"],
    handleCancelRemoteProject,
    dispatchWorkspaceCommand: (action) =>
      remoteWorkspaceController.dispatch(
        action as Parameters<typeof remoteWorkspaceController.dispatch>[0],
      ),
  };

  useRootRuntimeSyncEffects({
    platform,
    services,
    appSettings,
    refreshAppSettings,
    activeWorkspacePath,
    workspaceShellPath,
    isSettingsTabActive,
    setWorkspaceActionError,
    handleReconnectRemoteWorkspace,
  });

  const handleResolveConversationWorkspaceForShell = useCallback(
    async () =>
      // Bug 原因：此前只回传 workspacePath，Shell 再按路径反查 identity；多设备 conversation 路径
      // 相同时会归到错误 Source。改为在这里按 Source 归属一次性解析 path + identity。
      await resolveConversationWorkspaceTarget({
        getTabs: () => tabStoreApi.getState().tabs,
        activeWorkspacePath,
        activeWorkspaceIdentity,
        resolveLocalConversationWorkspacePath: handleResolveConversationWorkspace,
      }),
    [activeWorkspacePath, activeWorkspaceIdentity, handleResolveConversationWorkspace, tabStoreApi],
  );

  const composerClientNamespace = useComposerClientNamespace();
  const restorePersistedSession = useCallback(
    async (...args: Parameters<typeof restoreWorkspaceTabs>) => {
      const restored = await restoreWorkspaceTabs(...args);
      restoreComposerDraftIntentsForTabs(composerClientNamespace, tabStoreApi);
      return {
        ...restored,
        ...(restored.deferredRestore
          ? {
              deferredRestore: () => {
                restored.deferredRestore!();
                restoreComposerDraftIntentsForTabs(composerClientNamespace, tabStoreApi);
              },
            }
          : {}),
      };
    },
    [restoreWorkspaceTabs, composerClientNamespace, tabStoreApi],
  );

  const { isRestoring, hasCompletedInitialRestore, hasCompletedFullRestore } = useTabPersistence({
    settingService: supportsSettings ? services.settingService : undefined,
    // 首次安装未连接账号时，provider 登录入口判定会晚于 workspace 恢复。
    // 如果这里先恢复 workspace，ChatView mount 会触发草稿 session 预热并在登录页背后报错。
    restoreSession: restoreSession && startupAuthFlow.canRestoreWorkspaceSession,
    persistSession: restoreSession && startupAuthFlow.canRestoreWorkspaceSession,
    persistenceGate: startupAuthFlow.workspacePersistenceGate,
    restorePersistedSession,
    buildPersistPatch: buildPersistedTabPatch,
  });

  const { tryRefresh, clearCredentials } = useTokenRefresh();
  void tryRefresh;
  void clearCredentials;

  // 启动阻塞是桌面窗口保护期，手机 Web 远控在进入 Root 前已有配对/加载页。
  // Web 端继续使用该 gate 会在 workspace tab 注入前渲染空 RootShell，露出浏览器白底。
  const isStartupRenderBlocked = shouldShowRootStartupLoading({
    isDesktop,
    welcomeScreenOpen: Boolean(startupAuthFlow.welcomeScreenOpenReason),
    isResolvingStartupAuthState: startupAuthFlow.isResolvingStartupAuthState,
    isResolvingProviderStartupState: startupAuthFlow.isResolvingProviderStartupState,
    isRestoring,
    isBootstrappingInitialWorkspace: isBootstrappingInitialWorkspace || isCreatingFallbackWorkspace,
  });

  useRootTelemetryAndBridgeEffects({
    platform,
    isDesktop,
    hasCompletedFullRestore,
    windowWorkspaceTabs,
    isStartupRenderBlocked,
    welcomeScreenOpen: Boolean(startupAuthFlow.welcomeScreenOpenReason),
  });

  useRootPlatformEffects({
    clientMode: isWebRemoteControlRoot ? "web-remote-replayable" : "desktop-continuous",
    initialWorkspaceAbsPath,
    initialWorkspaceIdentity,
    initialWorkspacePurpose,
    initialTaskId,
    initialTaskDraft,
    // Bugfix: 系统右键/Service 冷启动传入 initialWorkspacePath 时，必须先恢复历史 tabs，
    // 再把目标 workspace 合并并激活。否则先 addTab 会被 restoreTabs 整体替换掉；
    // 直接禁用 restoreSession 又会让其他 workspace 全部消失。
    canBootstrapInitialWorkspace:
      startupAuthFlow.canRestoreWorkspaceSession && hasCompletedInitialRestore,
    addTab,
    setIsBootstrappingInitialWorkspace,
    platform,
    activateTabByPath,
    startDraftInWorkspace,
    startNewTaskFromActiveWorkspace,
    openWorkspace: handleOpenWorkspace,
    openWorkspacePath: (path) => {
      void handleSelectProject(path);
    },
    setWorkspaceActionError,
    allowOpenWorkspace,
    isDesktop,
    locale,
    tabs,
    activeWorkspacePath,
    activeWorkspaceIdentity,
    reconnectingRemoteWorkspaceKeys,
    remoteWorkspaceErrorByWorkspaceKey,
    webRemoteControlFeatureEnabled,
    hasCompletedFullTabRestore: hasCompletedFullRestore,
    intl,
    isRestoringOAuthSession:
      startupAuthFlow.isResolvingStartupAuthState || startupAuthFlow.providerStartupSyncPending,
  });

  useRootOAuthEffects({
    platform,
    services,
    refreshProviderState,
    setUser,
    setIsRestoringOAuthSession,
    setOAuthError,
    oauthPollingActive,
    setOAuthPollingActive,
    markOAuthSuccess,
    onReauthenticationRequired: startupAuthFlow.handleReauthenticationRequired,
  });

  const canEnterNativeThemeSyncSurface = Boolean(
    !isStartupRenderBlocked &&
    !startupAuthFlow.welcomeScreenOpenReason &&
    (workspaceShellPath || isSettingsTabActive),
  );
  useEffect(() => {
    if (canEnterNativeThemeSyncSurface) {
      // macOS nativeTheme 会影响窗口 vibrancy。这里等 RootStartupLoading
      // 真正退出并进入主界面/设置页后一轮再允许同步，避免启动壳背景被应用主题提前改写。
      setHasEnteredNativeThemeSyncSurface(true);
    }
  }, [canEnterNativeThemeSyncSurface]);
  useDesktopNativeThemeSync({
    enabled: hasEnteredNativeThemeSyncSurface,
    isDesktop,
    platform,
    theme,
  });

  const handleRemoteWorkspaceUserClose = useCallback(
    (workspaceKeys: string[]) => {
      for (const workspaceKey of workspaceKeys) {
        void remoteWorkspaceController.dispatch({
          type: "close-workspace",
          workspaceKey,
          origin: "user-close",
        });
      }
    },
    [remoteWorkspaceController],
  );
  useRemoteWorkspaceTabLifecycle({
    tabs,
    activeWorkspaceTab,
    platform,
    tabStoreApi,
    onRemoteWorkspaceTabsClosed: handleRemoteWorkspaceUserClose,
  });

  useRootFallbackWorkspaceEffect({
    services,
    isResolvingStartupAuthState: startupAuthFlow.isResolvingStartupAuthState,
    isResolvingProviderStartupState: startupAuthFlow.isResolvingProviderStartupState,
    isRestoring,
    isBootstrappingInitialWorkspace,
    isStartupProviderLoginEntryOpen: startupAuthFlow.isStartupProviderLoginEntryOpen,
    workspaceShellPath,
    isSettingsTabActive,
    allowOpenWorkspace,
    handleSelectConversationWorkspace,
    setWorkspaceActionError,
    setIsCreatingFallbackWorkspace,
  });

  const handleWelcomeScreenComplete = startupAuthFlow.createWelcomeScreenCompleteHandler(
    workspaceShellPath,
    allowOpenWorkspace,
    handleEnsureConversationWorkspace,
  );

  // Bug 原因（2026-08-16 web 远控卡死）：官方版本请求安全校验应答方曾只随桌面正在展示的
  // session pane 挂载，web 远控新建会话时桌面没有对应 pane、web 端无应答方，
  // headers 请求永远滞留 pending，任务永久「工作中」。应答方必须常驻桌面窗口、
  // 覆盖每个打开的 workspace tab，与展示状态解耦；Web 端保持零订阅，桌面仍是唯一权威。
  const requestSecurityBridgeNode = isDesktop ? (
    <RequestSecurityWorkspaceBridge workspaceTabs={windowWorkspaceTabs} />
  ) : null;
  const rootModelSelectionErrorNode = (
    <RootModelSelectionErrorBanner
      intl={intl}
      state={rootModelSelectionRead.state}
      onReload={rootModelSelectionRead.reload}
    />
  );
  const remoteProjectPickerNode =
    remoteController.remoteProjectSelection &&
    services.projectService &&
    services.remoteProjectService ? (
      <RemoteProjectPicker
        key={remoteController.remoteProjectSelection.host.membershipId}
        host={remoteController.remoteProjectSelection.host}
        initialRoots={[remoteController.remoteProjectSelection.path]}
        service={services.projectService}
        remoteService={services.remoteProjectService}
        onClose={remoteController.handleCancelSelectedRemoteProject}
        onSaved={async () => {}}
      />
    ) : null;
  const remoteConnectionDialog = (
    <RootRemoteConnectionDialogHost
      allowRemoteWorkspace={allowRemoteWorkspace}
      remoteProjectSelection={remoteController.remoteProjectSelection}
      remoteProjectPickerNode={remoteProjectPickerNode}
      remoteConnectionDialogOpen={remoteController.remoteConnectionDialogOpen}
      remoteConnectionInProgress={remoteController.remoteConnectionInProgress}
      remoteConnectionOpenPreference={remoteController.remoteConnectionOpenPreference}
      remoteConnectionOpenIntentId={remoteController.remoteConnectionOpenIntentId}
      localWorkspacePathForRemoteConnection={localWorkspacePathForRemoteConnection}
      isWindowsDesktop={isWindowsDesktop}
      remoteWorkspaceSessions={remoteWorkspaceSessions}
      finishDeviceAddition={remoteController.finishDeviceAddition}
      onConnect={handleConnectRemote}
      onSelectProject={remoteController.selectDirectoryForRemoteProject}
      onCancelSession={handleCancelRemoteProject}
      onOpenChange={remoteController.handleRemoteConnectionDialogOpenChange}
      onProjectIntentCleared={remoteController.handleRemoteProjectIntentCleared}
      onFlowActiveChange={remoteController.setRemoteConnectionInProgress}
      onFlowRequestIdChange={remoteController.setRemoteConnectionRequestId}
      onFlowTargetChange={handleRemoteConnectionTargetChange}
    />
  );
  const directoryBrowserDialog = (
    <RootDirectoryBrowserDialog
      open={remoteController.directoryBrowserOpen}
      services={services}
      onClose={() => remoteController.setDirectoryBrowserOpen(false)}
      onSelectProject={handleSelectProject}
    />
  );

  const settingsLayerProps = {
    isDesktop,
    isMacDesktop,
    isWindowsDesktop,
    isWebRemoteControl: Boolean(webRemoteControlWorkspaceSwitcher),
    captionWorkspacePath: activeWorkspacePath,
    onBack: activeWorkspacePath ? handleBackFromSettings : undefined,
    onCreateTask: handleCreateTask,
    onOpenWorkspace: handleOpenWorkspace,
    allowOpenWorkspace,
    onLogin: !user ? startupAuthFlow.handleOpenLoginEntry : undefined,
    onLogout: user ? handleLogout : undefined,
    user,
  };

  if (isStartupRenderBlocked) {
    const loadingLabel = intl.formatMessage({ id: "common.loading" });
    return (
      <RootShell>
        {rootModelSelectionErrorNode}
        {requestSecurityBridgeNode}
        {remoteConnectionDialog}
        {directoryBrowserDialog}
        {/* 修复原因：HTML 启动壳已经展示 Nibi SVG，但 React 接管 root 后旧壳会被整棵替换。
            之前阻塞恢复 tab / 初始 workspace 注入时重新渲染纯文字“加载中...”，所以启动被拆成两套 loading。
            这里复用同一套 SVG 启动画面，只把文案保留到 aria-label，保证视觉始终连续且不牺牲可访问性。 */}
        <RootStartupLoading label={loadingLabel} />
      </RootShell>
    );
  }

  if (startupAuthFlow.welcomeScreenOpenReason) {
    return (
      <RootShell>
        {rootModelSelectionErrorNode}
        {requestSecurityBridgeNode}
        {remoteConnectionDialog}
        {directoryBrowserDialog}
        <Suspense fallback={null}>
          <WelcomeScreen
            onComplete={handleWelcomeScreenComplete}
            onOpenModelSettings={startupAuthFlow.handleOpenApiKeySettings}
            onDismiss={
              startupAuthFlow.welcomeScreenOpenReason === "manual-login" ||
              startupAuthFlow.welcomeScreenOpenReason === "startup-provider-required"
                ? startupAuthFlow.handleWelcomeScreenDismiss
                : undefined
            }
          />
        </Suspense>
      </RootShell>
    );
  }

  if (!workspaceShellPath && isSettingsTabActive) {
    return (
      <RootShell>
        {rootModelSelectionErrorNode}
        {remoteConnectionDialog}
        {directoryBrowserDialog}
        <ScopedErrorBoundary
          scope="settings-page"
          resetKeys={["settings-root"]}
          variant="panel"
          className="h-full"
        >
          <Suspense fallback={null}>
            <SettingsPage {...settingsLayerProps} />
          </Suspense>
        </ScopedErrorBoundary>
      </RootShell>
    );
  }

  if (
    !workspaceShellPath &&
    !isDesktop &&
    initialWorkspaceAbsPath &&
    initialWorkspaceLoadingFallback
  ) {
    // 非桌面入口的 workspace tab 由 effect 注入，首帧不能返回 null。
    // 这里延续入口 loading，等任务列表有 workspaceShellPath 后再切换，避免露出浏览器白底。
    return (
      <RootShell>
        {rootModelSelectionErrorNode}
        {requestSecurityBridgeNode}
        {initialWorkspaceLoadingFallback}
        {directoryBrowserDialog}
      </RootShell>
    );
  }

  if (!workspaceShellPath) {
    return remoteController.remoteConnectionDialogOpen ||
      remoteController.directoryBrowserOpen ||
      rootModelSelectionRead.state.status === "error" ? (
      <RootShell>
        {rootModelSelectionErrorNode}
        {remoteController.remoteConnectionDialogOpen ? remoteConnectionDialog : null}
        {directoryBrowserDialog}
      </RootShell>
    ) : null;
  }

  return (
    <RootShell>
      {rootModelSelectionErrorNode}
      {requestSecurityBridgeNode}
      {remoteConnectionDialog}
      {directoryBrowserDialog}
      <OccupationOnboarding
        showWindowControls={Boolean(isWindowsDesktop || (isDesktop && !isMacDesktop))}
        showChildrenWhileLoading={!workspaceShellPath && isSettingsTabActive}
        isMacDesktop={isMacDesktop}
        isWindowsDesktop={isWindowsDesktop}
      >
        {/* 新引导属于应用级偏好；无项目时也要挂载，才能响应设置页的手动打开请求。 */}
        {!workspaceShellPath ? (
          isSettingsTabActive ? (
            <ScopedErrorBoundary
              scope="settings-page"
              resetKeys={["settings-root"]}
              variant="panel"
              className="h-full"
            >
              <Suspense fallback={null}>
                <SettingsPage {...settingsLayerProps} />
              </Suspense>
            </ScopedErrorBoundary>
          ) : null
        ) : (
          <RemoteWorkspaceControllerProvider controller={remoteWorkspaceController}>
            <RemoteProjectPresentationProvider
              reconnectingKeys={reconnectingRemoteWorkspaceKeys}
              errors={remoteWorkspaceErrorByWorkspaceKey}
              recovery={remoteWorkspaceRecoveryByWorkspaceKey}
              onReconnect={
                webRemoteControlWorkspaceSwitcher?.reconnectWorkspace ??
                handleReconnectRemoteWorkspace
              }
            >
              <Suspense fallback={initialWorkspaceLoadingFallback ?? null}>
                <RootWorkspaceContent
                  workspaceScopedServices={workspaceScopedServices}
                  baseFeedbackService={services.feedbackService}
                  workspaceShellPath={workspaceShellPath}
                  workspaceIdentity={workspaceShellIdentity}
                  workspaceRemoteSessionId={workspaceShellRemoteSessionId}
                  activeWorkspacePath={activeWorkspacePath}
                  isSettingsTabActive={isSettingsTabActive}
                  handleConnectRemote={handleConnectRemote}
                  handleSelectRemoteProject={handleSelectRemoteProject}
                  handleCancelRemoteProject={handleCancelRemoteProject}
                  handleReconnectRemoteWorkspace={handleReconnectRemoteWorkspace}
                  handleCreateTask={handleCreateTask}
                  handleCreateConversationTask={handleCreateConversationTask}
                  handleResolveConversationWorkspace={handleResolveConversationWorkspaceForShell}
                  handleOpenWorkspace={handleOpenWorkspace}
                  handleOpenFolderFromWorkspaceMenu={handleOpenFolderFromWorkspaceMenu}
                  handleOpenRemoteWorkspace={
                    allowRemoteWorkspace ? remoteController.handleOpenRemoteConnection : undefined
                  }
                  remoteConnectionInProgress={remoteController.remoteConnectionInProgress}
                  remoteWorkspaceSessions={remoteWorkspaceSessions}
                  allowRemoteWorkspace={allowRemoteWorkspace}
                  handleBackFromSettings={handleBackFromSettings}
                  handleLogout={user ? handleLogout : undefined}
                  onLogin={!user ? startupAuthFlow.handleOpenLoginEntry : undefined}
                  user={user}
                  reconnectingRemoteWorkspaceKeys={reconnectingRemoteWorkspaceKeys}
                  remoteWorkspaceRecoveryByWorkspaceKey={remoteWorkspaceRecoveryByWorkspaceKey}
                  remoteWorkspaceErrorByWorkspaceKey={remoteWorkspaceErrorByWorkspaceKey}
                  remoteConnectionLogs={remoteController.remoteConnectionLogs}
                  allowOpenWorkspace={allowOpenWorkspace}
                  webRemoteControlWorkspaceSwitcher={webRemoteControlWorkspaceSwitcher}
                  initialSidebarFileTreeOpen={initialSidebarFileTreeOpen}
                  initialWebRemoteControlMobileNavigationIntent={
                    initialWebRemoteControlMobileNavigationIntent
                  }
                  webRemoteControlTerminalTransportState={webRemoteControlTerminalTransportState}
                  isDesktop={isDesktop}
                  isMacDesktop={isMacDesktop}
                  isWindowsDesktop={isWindowsDesktop}
                  supportsEmbeddedBrowser={supportsEmbeddedBrowser}
                />
              </Suspense>
            </RemoteProjectPresentationProvider>
          </RemoteWorkspaceControllerProvider>
        )}
        <ScopedErrorBoundary
          scope="onboarding-dialog"
          resetKeys={[workspaceShellIdentity?.trim() || workspaceShellPath]}
          variant="silent"
        >
          <Suspense fallback={null}>
            <OnboardingDialog
              workspacePath={workspaceShellPath || undefined}
              workspaceIdentity={workspaceShellIdentity}
              isDesktop={isDesktop}
            />
          </Suspense>
        </ScopedErrorBoundary>
      </OccupationOnboarding>
    </RootShell>
  );
}
