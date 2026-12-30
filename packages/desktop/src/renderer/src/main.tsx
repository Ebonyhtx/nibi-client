/* eslint-disable max-lines -- Desktop renderer bridge 聚合平台、远端 attachment 与启动编排契约。 */
import "./rustHostBridge.js";
import { DatabaseStartupAdmission } from "./databaseStartupAdmission.js";
import { initializeDesktopLocalTtft } from "./localTtftBootstrap.js";
import { createRoot } from "react-dom/client";
import { lazy, Suspense, useEffect } from "react";
import { AppErrorBoundary } from "@nibi/ui/error-boundary";
import { NibiIntlProvider } from "@nibi/ui/intl";
import {
  registerBaseWorkspaceServices,
  registerRemoteWorkspaceSession,
} from "@nibi/ui/remote-workspace-session-store";
import { createRemoteWorkspaceDisconnectedError } from "@nibi/ui/remote-workspace-service-error";
import { installDocumentHiddenMotionPause } from "@nibi/ui/document-hidden-motion-pause";
import { playTaskNotificationSound } from "@nibi/ui/task-notification-sound";
import { setStreamClientId } from "@nibi/ui/stream-client-id";
import { setReactErrorArmsReporter } from "@nibi/ui/react-error-arms-telemetry";
import "@nibi/ui/styles.css";
import { applyTheme, loadThemePreference } from "@nibi/ui/useTheme";
import { connectViaMessagePort, createMessagePortServiceConnection } from "@nibi/client";
import {
  InternalChannels,
  DesktopCommandIds,
  databaseStartupStateSchema,
  type DatabaseStartupControl,
  collectTelemetryRendererContext,
  parseLaunchMarks,
  LAUNCH_MARKS_QUERY_KEY,
  type LaunchMarks,
  DEFAULT_LOCALE,
  isLocale,
} from "@nibi/shared";
import type { Locale } from "@nibi/shared";
import type { IServiceAccessor } from "@nibi/services";
import { syncAppTelemetryContext } from "../appTelemetryBridge.js";
import { createDesktopPlatform } from "./desktopPlatform.js";
import { startPerformanceTimelineCleanup } from "./performanceTimelineCleanup.js";
import { initializeDesktopUserActionTrace } from "./userActionTraceBootstrap.js";
import { buildRemoteWorkspaceSessionServicesForRegistration } from "./remoteWorkspaceSessionServices.js";
import { handleSourceSettingsServicePortMessage } from "./sourceSettingsServicePortBridge.js";
import {
  notifyRemoteWorkspaceServicePortReady,
  parseRemoteWorkspaceServicePortMessage,
  type RemoteWorkspaceServicePortRegistration,
} from "./remoteWorkspaceServicePortBridge.js";

type DesktopRendererImportMetaEnv = {
  VITE_NIBI_E2E_STORE_BRIDGE?: string;
};

startPerformanceTimelineCleanup();

// T4:renderer bundle 开始执行。同时从 loadURL query 解析 main 注入的 T0-T3。
const rendererStartedAt = Date.now();
const launchMarks: LaunchMarks | null = parseLaunchMarks(
  new URLSearchParams(window.location.search).get(LAUNCH_MARKS_QUERY_KEY),
);
(
  window as Window & {
    __NIBI_RENDERER_START__?: number;
    __NIBI_LAUNCH_MARKS__?: LaunchMarks | null;
  }
).__NIBI_RENDERER_START__ = rendererStartedAt;
(window as Window & { __NIBI_LAUNCH_MARKS__?: LaunchMarks | null }).__NIBI_LAUNCH_MARKS__ =
  launchMarks;
registerE2EStoreBridgesIfEnabled();

function registerE2EStoreBridgesIfEnabled() {
  const env = ((import.meta as ImportMeta & { env?: DesktopRendererImportMetaEnv }).env ??
    {}) as DesktopRendererImportMetaEnv;
  if (env.VITE_NIBI_E2E_STORE_BRIDGE !== "1") {
    return;
  }

  void import("@nibi/ui/e2e-store-bridge").then(({ registerE2EStoreBridges }) => {
    registerE2EStoreBridges();
  });
}

// 初始化主题：默认取 @nibi/ui 的 DEFAULT_THEME，已保存的偏好优先。
// 必须在 React 挂载前落地，否则首帧会按 html 上的旧 class 画一次底色（深↔浅切换会闪）。
applyTheme(loadThemePreference());

const rustHostPlatform = window.__NIBI_RUST_HOST__?.platform;
const isMacDesktop = !rustHostPlatform && navigator.userAgent.includes("Mac");
const isWindowsDesktop =
  rustHostPlatform === "win32" ||
  rustHostPlatform === "windows" ||
  (!rustHostPlatform && navigator.userAgent.includes("Windows"));
const isLinuxDesktop =
  rustHostPlatform === "linux" || (!isMacDesktop && !isWindowsDesktop);
// macOS hidden 原生标题栏仍参与鼠标拖拽命中，深层浮层需要平台标记避开其高度。
document.documentElement.classList.toggle("platform-mac-desktop", isMacDesktop);
// Windows 的原生 titleBarOverlay 与 renderer 共用右上角，深层浮层拿不到
// Root 的 isWindowsDesktop prop 时会把关闭按钮放进原生窗控命中区。根节点平台标记只描述
// Desktop chrome，不会让普通 Windows Web 误用标题栏安全区。
document.documentElement.classList.toggle("platform-windows-desktop", isWindowsDesktop);
// Linux 的窗口标题栏由 renderer 自绘，应用内 Dialog overlay 如果覆盖整个 webContents，
// 会把标题栏点击区一起拦截。给桌面 Linux 根节点打平台标记，让 UI overlay 能只在 Linux 避开标题栏。
document.documentElement.classList.toggle("platform-linux-desktop", isLinuxDesktop);
const isLocalDevelopmentRuntime =
  (
    globalThis as typeof globalThis & {
      __NIBI_LOCAL_DEVELOPMENT_RUNTIME__?: boolean;
    }
  ).__NIBI_LOCAL_DEVELOPMENT_RUNTIME__ === true;

function readBooleanFlag(name: string, defaultValue: boolean): boolean {
  const value = new URLSearchParams(window.location.search).get(name);
  if (value == null) return defaultValue;
  return value !== "false" && value !== "0";
}

function readStringFlag(name: string): string | undefined {
  const value = new URLSearchParams(window.location.search).get(name);
  return value == null || value.trim() === "" ? undefined : value;
}

const isUpdateStatusWindow = readStringFlag("windowKind") === "update-status";
const rootModulePromise = isUpdateStatusWindow
  ? null
  : import("@nibi/ui/root").then((module) => ({ default: module.Root }));
const LazyRoot = lazy(
  () => rootModulePromise ?? import("@nibi/ui/root").then((m) => ({ default: m.Root })),
);
const LazyGlobalDatabaseStartupLoading = lazy(() =>
  import("@nibi/ui/global-database-startup-loading").then((module) => ({
    default: module.GlobalDatabaseStartupLoading,
  })),
);
const LazyUpdateStatusWindowRoot = lazy(() =>
  import("@nibi/ui/update-status-window").then((module) => ({
    default: module.UpdateStatusWindowRoot,
  })),
);

const restoreSession = readBooleanFlag("restoreSession", true);
const supportsSettings = readBooleanFlag("supportsSettings", true);
const initialWorkspaceAbsPath =
  readStringFlag("initialWorkspacePath") ??
  (window.__NIBI_RUST_HOST__?.initialWorkspacePath?.trim() || undefined);
const initialWorkspacePurpose = readStringFlag("initialWorkspacePurpose");
const unavailableWorkspacePath = readStringFlag("unavailableWorkspacePath");
const windowKind = readStringFlag("windowKind");
const initialLocaleFlag = readStringFlag("locale");
const initialLocale: Locale = isLocale(initialLocaleFlag) ? initialLocaleFlag : DEFAULT_LOCALE;
let baseServicesForRemoteSessions: IServiceAccessor | null = null;
const pendingRemoteWorkspaceServicePorts: RemoteWorkspaceServicePortRegistration[] = [];

const desktopPlatform = createDesktopPlatform({ isLocalDevelopmentRuntime });
// 崩溃恢复：根级错误页的「重启应用」走既有桌面命令 IPC；web/手机宿主不注入，
// 沿用刷新页面回退。
const restartAfterCrash = () =>
  desktopPlatform.executeDesktopCommand(DesktopCommandIds.RestartAfterCrash);
initializeDesktopLocalTtft(desktopPlatform);
initializeDesktopUserActionTrace({
  platform: desktopPlatform,
  isLocalDevelopmentRuntime,
});

/**
 * 等待 preload 通过 window.postMessage 转发 MessagePort。
 *
 * MessagePort 不能经过 contextBridge（会丢失原生方法），
 * 所以 preload 用 window.postMessage + transfer 把 port 原样传递到 renderer。
 * 本地窗口的 port 来自 utilityProcess，远程窗口也一样，renderer 无需区分。
 */
// 之前用匿名函数注册 addEventListener("message")，reload/HMR 时会重复注册，
// 导致多次 createRoot 在同一 DOM 节点上挂载。用 flag 防止重复初始化。
// 窗口 hidden 时禁用 CSS 动画，避免 DocumentTimeline 持有已卸载的 DOM 子树。
installDocumentHiddenMotionPause();
let appInitialized = false;
const databaseStartupAdmission = new DatabaseStartupAdmission();
const appRoot =
  windowKind === "update-status" ? null : createRoot(document.getElementById("root")!);
const sendStartupControl = (control: DatabaseStartupControl) =>
  window.postMessage({ type: InternalChannels.DatabaseStartupControl, control }, "/");
function renderDatabaseStartup(): void {
  appRoot?.render(
    <AppErrorBoundary
      isDesktop
      isMacDesktop={isMacDesktop}
      isWindowsDesktop={isWindowsDesktop}
      onRestart={restartAfterCrash}
    >
      <NibiIntlProvider
        initialLocale={initialLocaleFlag ? initialLocale : undefined}
        resolveSystemLocale={desktopPlatform.getSystemLocale}
      >
        <Suspense fallback={null}>
          <LazyGlobalDatabaseStartupLoading
            state={databaseStartupAdmission.state}
            onRetry={() => {
              if (databaseStartupAdmission.state)
                sendStartupControl({
                  action: "retry",
                  attemptId: databaseStartupAdmission.state.attemptId,
                });
            }}
            onCopy={(details) => navigator.clipboard.writeText(details)}
            onExit={() => sendStartupControl({ action: "exit" })}
          />
          <StartupReadyNotifier />
        </Suspense>
      </NibiIntlProvider>
    </AppErrorBoundary>,
  );
}
function enterAppIfPrepared(): void {
  if (appInitialized) return;
  const port = databaseStartupAdmission.takeReadyPort();
  if (port) initializeBusinessRoot(port);
}
const firstStartupStateTimer =
  windowKind === "update-status"
    ? undefined
    : setTimeout(() => {
        if (databaseStartupAdmission.state) return;
        const now = Date.now();
        databaseStartupAdmission.state = {
          schemaVersion: 1,
          startupId: "unavailable",
          attemptId: "startup-channel-unavailable",
          sequence: 0,
          startedAt: rendererStartedAt,
          updatedAt: now,
          phase: "failed",
          errorCode: "startup_status_timeout",
          disk: [],
        };
        renderDatabaseStartup();
      }, 30_000);

function registerRemoteWorkspaceServicePort(params: RemoteWorkspaceServicePortRegistration) {
  if (!baseServicesForRemoteSessions) {
    return;
  }

  const remoteConnection = createMessagePortServiceConnection(params.port);
  const remoteServices = remoteConnection.services;
  const services = buildRemoteWorkspaceSessionServicesForRegistration({
    baseServices: baseServicesForRemoteSessions,
    remoteServices,
    targetKind: params.target.kind,
    sourceServerId: params.sourceServerId,
  });
  registerRemoteWorkspaceSession({
    sessionId: params.sessionId,
    ...(params.sourceServerId ? { sourceServerId: params.sourceServerId } : {}),
    ...(params.workspacePath ? { workspacePath: params.workspacePath } : {}),
    ...(params.workspaceIdentity ? { workspaceIdentity: params.workspaceIdentity } : {}),
    ...(params.workspacePurpose ? { workspacePurpose: params.workspacePurpose } : {}),
    target: params.target,
    services,
    dispose: (reason) =>
      remoteConnection.dispose(reason ?? createRemoteWorkspaceDisconnectedError()),
  });
  // canonical workspace bind 会换代 remote-scoped port。
  // 只有 store 已注册新 services 后才能确认 ready，bind IPC 返回后的调用方才可重新读取并使用新代 services。
  notifyRemoteWorkspaceServicePortReady(params);
}

function flushPendingRemoteWorkspaceServicePorts(): void {
  if (!baseServicesForRemoteSessions || pendingRemoteWorkspaceServicePorts.length === 0) {
    return;
  }

  const pending = pendingRemoteWorkspaceServicePorts.splice(0);
  for (const entry of pending) {
    registerRemoteWorkspaceServicePort(entry);
  }
}

function StartupReadyNotifier() {
  useEffect(() => {
    // T5:React 首次 commit。供启动分阶段耗时计算 react_commit 段。
    (window as Window & { __NIBI_REACT_COMMIT_AT__?: number }).__NIBI_REACT_COMMIT_AT__ =
      Date.now();
    // HTML 启动壳的弹出动画结束时，React 首屏可能还没 commit，直接移除壳会露出空白。
    // 这里在 React commit 后通知 index.html，再由启动壳统一判断动画和 React ready 两个条件后退场。
    window.dispatchEvent(new Event("nibi-react-startup-ready"));
  }, []);

  return null;
}

function handleServicePortMessage(event: MessageEvent): void {
  if (event.source === window && event.data?.type === InternalChannels.DatabaseStartupState) {
    const result = databaseStartupStateSchema.safeParse(event.data.state);
    if (!result.success || appInitialized) return;
    const next = result.data;
    if (!databaseStartupAdmission.acceptState(next)) return;
    if (firstStartupStateTimer) clearTimeout(firstStartupStateTimer);
    renderDatabaseStartup();
    enterAppIfPrepared();
    return;
  }

  if (event.source === window && event.data?.type === InternalChannels.TaskNotificationSound) {
    void playTaskNotificationSound(event.data.status);
    return;
  }

  if (handleSourceSettingsServicePortMessage(event)) return;

  const remoteWorkspacePort = parseRemoteWorkspaceServicePortMessage(event);
  if (remoteWorkspacePort) {
    if (!baseServicesForRemoteSessions) {
      // renderer reload 时 main 可能先补投 remote port，再投本地 ServicePort。
      // 早到的 remote port 不能直接丢弃，否则 SSH host 仍存活但 UI 会进入断连代理。
      pendingRemoteWorkspaceServicePorts.push(remoteWorkspacePort);
      return;
    }

    registerRemoteWorkspaceServicePort(remoteWorkspacePort);
    return;
  }

  if (
    event.source !== window ||
    event.data?.type !== InternalChannels.ServicePort ||
    appInitialized
  )
    return;
  const port = event.ports[0];
  if (!port) return;
  databaseStartupAdmission.acceptPort({ databaseStartupId: event.data.databaseStartupId }, port);
  enterAppIfPrepared();
}

function initializeBusinessRoot(port: MessagePort): void {
  appInitialized = true;
  const services = connectViaMessagePort(port, {
    sourceServerManagementService: true,
    // 受管 worktree 与营销/插件 UI/应用控制导流只属于本机桌面 Host；remote scoped port 不传此能力。
    managedWorktreeService: true,
    appControlNavigationService: true,
    marketingTouchService: true,
    pluginUiBridgeService: true,
  });
  baseServicesForRemoteSessions = services;
  registerBaseWorkspaceServices(services);
  flushPendingRemoteWorkspaceServicePorts();
  const settingService = supportsSettings ? services.settingService : undefined;

  syncAppTelemetryContext({
    bridge: {
      syncTelemetryContext: (context) => window.nibi.syncTelemetryContext(context),
    },
    createRendererContext: collectTelemetryRendererContext,
  });

  // 初始化稳定的设备 ID，确保所有 hook 在首次渲染前就使用正确的值
  setStreamClientId(desktopPlatform.getDeviceId());

  // React 错误边界捕获的异常不会冒泡到 window.onerror，RUM Browser SDK 默认收不到。
  // 必须在 createRoot 之前注入 reporter：根级 AppErrorBoundary 的职责正是兜住 Root 自身
  // 渲染崩溃，若依赖 Root 的 effect 注入，则 Root 首帧就崩时上报会丢失。
  setReactErrorArmsReporter(desktopPlatform);

  appRoot?.render(
    <AppErrorBoundary
      isDesktop
      isMacDesktop={isMacDesktop}
      isWindowsDesktop={isWindowsDesktop}
      onRestart={restartAfterCrash}
    >
      <NibiIntlProvider
        settingService={settingService}
        broadcastService={services.broadcastService}
        resolveSystemLocale={desktopPlatform.getSystemLocale}
      >
        <Suspense fallback={null}>
          <LazyRoot
            services={services}
            platform={desktopPlatform}
            isDesktop
            assistantCodeCommentCardsEnabled
            isMacDesktop={isMacDesktop}
            isWindowsDesktop={isWindowsDesktop}
            restoreSession={restoreSession}
            supportsSettings={supportsSettings}
            initialWorkspaceAbsPath={initialWorkspaceAbsPath}
            initialWorkspacePurpose={
              initialWorkspacePurpose === "conversation" ? "conversation" : "project"
            }
            unavailableWorkspacePath={unavailableWorkspacePath}
          />
          <StartupReadyNotifier />
        </Suspense>
      </NibiIntlProvider>
    </AppErrorBoundary>,
  );
}

window.addEventListener("message", handleServicePortMessage);
if (windowKind !== "update-status") {
  renderDatabaseStartup();
  sendStartupControl({ action: "snapshot" });
}

if (windowKind === "update-status") {
  createRoot(document.getElementById("root")!).render(
    <AppErrorBoundary
      isDesktop
      isMacDesktop={isMacDesktop}
      isWindowsDesktop={isWindowsDesktop}
      onRestart={restartAfterCrash}
    >
      <Suspense fallback={null}>
        <LazyUpdateStatusWindowRoot
          platform={desktopPlatform}
          initialLocale={initialLocale}
          onRequestClose={() => window.close()}
        />
        <StartupReadyNotifier />
      </Suspense>
    </AppErrorBoundary>,
  );
}
