import { useCallback, useEffect, useId, useRef, type CSSProperties, type RefObject } from "react";
import { BROWSER_VIEW_RESTORE_BOOTSTRAP_URL, type BrowserViewportSize } from "@nibi/shared";
import { TID_BROWSER_WEBVIEW } from "@nibi/shared/test-ids";
import { ExternalLink, Globe, TriangleAlertIcon } from "lucide-react";
import { ResponsiveBrowserViewport } from "@/browser-use/ResponsiveBrowserViewport.js";
import {
  resolveResponsiveBrowserGuestLayout,
  type BrowserViewportZoom,
} from "@/browser-use/browserViewportZoom.js";
import { cn } from "@/components/lib/utils.js";
import { Button } from "@/components/ui/button.js";
import {
  BrowserEmptyState,
  BrowserGuestFailureState,
  BrowserLoadErrorState,
} from "@/EmbeddedBrowserPaneParts.js";
import {
  DEFAULT_BROWSER_URL,
  displayBrowserUrl,
  isCertificateBrowserLoadErrorCode,
  isDefaultBrowserOpenableUrl,
  type BrowserState,
} from "@/embeddedBrowserHelpers.js";

interface RustHostBootstrapLike {
  platform?: "win32" | "windows" | "linux";
  wsUrl?: string;
}

export interface RustBrowserSurfaceSyncPayload {
  tabId: string;
  url?: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scaleFactor: number;
  visible: boolean;
}

export type RustBrowserHostRenderProcessGoneReason =
  | "clean-exit"
  | "abnormal-exit"
  | "killed"
  | "crashed"
  | "oom"
  | "launch-failed"
  | "integrity-failure"
  | "memory-eviction";

export type RustBrowserHostEvent =
  | {
      tabId: string;
      type: "dom-ready";
      url?: string;
      title?: string;
      canGoBack?: boolean;
      canGoForward?: boolean;
    }
  | {
      tabId: string;
      type: "did-start-loading";
      url?: string;
    }
  | {
      tabId: string;
      type: "did-stop-loading";
      url?: string;
      title?: string;
      canGoBack?: boolean;
      canGoForward?: boolean;
    }
  | {
      tabId: string;
      type: "did-navigate" | "did-navigate-in-page";
      url: string;
      isMainFrame?: boolean;
      canGoBack?: boolean;
      canGoForward?: boolean;
    }
  | {
      tabId: string;
      type: "page-title-updated";
      title: string;
      explicitSet?: boolean;
    }
  | {
      tabId: string;
      type: "page-favicon-updated";
      favicons: string[];
    }
  | {
      tabId: string;
      type: "did-fail-load";
      errorCode: number;
      errorDescription: string;
      validatedURL: string;
      isMainFrame?: boolean;
    }
  | {
      tabId: string;
      type: "render-process-gone";
      reason: RustBrowserHostRenderProcessGoneReason;
      exitCode?: number;
    }
  | {
      tabId: string;
      type: "ipc-message";
      channel: string;
      args: unknown[];
    };

export interface RustBrowserHostBridge {
  syncSurface(payload: RustBrowserSurfaceSyncPayload): void | Promise<void>;
  navigate(tabId: string, url: string): Promise<void>;
  loadURL?(tabId: string, url: string): Promise<void>;
  reload(tabId: string): void | Promise<void>;
  goBack(tabId: string): void | Promise<void>;
  goForward(tabId: string): void | Promise<void>;
  stop(tabId: string): void | Promise<void>;
  closeTab(tabId: string): void | Promise<void>;
  disposeSurface?(tabId: string): void | Promise<void>;
  setZoom(tabId: string, scale: number): void | Promise<void>;
  setZoomFactor?(tabId: string, factor: number): void | Promise<void>;
  openDevTools?(tabId: string): void | Promise<void>;
  executeJavaScript?(tabId: string, code: string, userGesture?: boolean): Promise<unknown>;
  getWebContentsId?(tabId: string): number;
  onEvent(listener: (event: RustBrowserHostEvent) => void): () => void;
}

type RustHostWindow = Window & {
  __NIBI_RUST_HOST__?: RustHostBootstrapLike;
  __NIBI_RUST_BROWSER_HOST__?: RustBrowserHostBridge;
  nibi?: {
    openExternal?: (url: string) => void;
  };
};

type RustBrowserHostMode = "legacy-webview" | "windows-webview2" | "external-fallback";

type VirtualElectronWebviewAdapter = HTMLDivElement &
  ElectronWebviewTag & {
    stop(): void;
  };

interface VirtualWebviewAdapterState {
  url: string;
  title: string;
  canGoBack: boolean;
  canGoForward: boolean;
}

function readRustHostWindow(): RustHostWindow | undefined {
  if (typeof window === "undefined") return undefined;
  return window as RustHostWindow;
}

function resolveRustBrowserHostMode(): RustBrowserHostMode {
  const host = readRustHostWindow()?.__NIBI_RUST_HOST__;
  if (!host) return "legacy-webview";
  return host.platform === "win32" || host.platform === "windows"
    ? "windows-webview2"
    : "external-fallback";
}

function readRustBrowserHostBridge(): RustBrowserHostBridge | undefined {
  return readRustHostWindow()?.__NIBI_RUST_BROWSER_HOST__;
}

function computeVirtualWebContentsId(tabId: string, generation: number): number {
  let hash = 0x811c9dc5;
  const input = `${tabId}#${generation}`;
  for (let index = 0; index < input.length; index += 1) {
    hash ^= input.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash & 0x3fffffff) + 10_000;
}

function finiteOrZero(value: number): number {
  return Number.isFinite(value) ? value : 0;
}

function isSameSurfaceSyncPayload(
  previous: RustBrowserSurfaceSyncPayload | null,
  next: RustBrowserSurfaceSyncPayload,
): boolean {
  if (!previous) return false;
  return (
    previous.tabId === next.tabId &&
    previous.visible === next.visible &&
    previous.url === next.url &&
    previous.x === next.x &&
    previous.y === next.y &&
    previous.width === next.width &&
    previous.height === next.height &&
    previous.scaleFactor === next.scaleFactor
  );
}

function invokeBridgeFireAndForget(fn: () => void | Promise<void>): void {
  try {
    const result = fn();
    if (result && typeof (result as Promise<void>).catch === "function") {
      void (result as Promise<void>).catch(() => undefined);
    }
  } catch {
    // 宿主桥重连或尚未挂载时静默兜底，避免产生未捕获异常。
  }
}

function dispatchRustBrowserHostEvent(
  node: HTMLDivElement,
  state: VirtualWebviewAdapterState,
  event: RustBrowserHostEvent,
): void {
  switch (event.type) {
    case "dom-ready": {
      if (typeof event.url === "string" && event.url) state.url = event.url;
      if (typeof event.title === "string") state.title = event.title;
      if (typeof event.canGoBack === "boolean") state.canGoBack = event.canGoBack;
      if (typeof event.canGoForward === "boolean") state.canGoForward = event.canGoForward;
      node.dispatchEvent(new Event("dom-ready"));
      return;
    }
    case "did-start-loading": {
      if (typeof event.url === "string" && event.url) state.url = event.url;
      node.dispatchEvent(new Event("did-start-loading"));
      return;
    }
    case "did-stop-loading": {
      if (typeof event.url === "string" && event.url) state.url = event.url;
      if (typeof event.title === "string") state.title = event.title;
      if (typeof event.canGoBack === "boolean") state.canGoBack = event.canGoBack;
      if (typeof event.canGoForward === "boolean") state.canGoForward = event.canGoForward;
      node.dispatchEvent(new Event("did-stop-loading"));
      return;
    }
    case "did-navigate":
    case "did-navigate-in-page": {
      if (event.url) state.url = event.url;
      if (typeof event.canGoBack === "boolean") state.canGoBack = event.canGoBack;
      if (typeof event.canGoForward === "boolean") state.canGoForward = event.canGoForward;
      const navEvent = new Event(event.type);
      Object.assign(navEvent, {
        url: event.url,
        isMainFrame: event.isMainFrame ?? true,
      });
      node.dispatchEvent(navEvent);
      return;
    }
    case "page-title-updated": {
      state.title = event.title;
      const titleEvent = new Event("page-title-updated");
      Object.assign(titleEvent, {
        title: event.title,
        explicitSet: event.explicitSet ?? true,
      });
      node.dispatchEvent(titleEvent);
      return;
    }
    case "page-favicon-updated": {
      const faviconEvent = new Event("page-favicon-updated");
      Object.assign(faviconEvent, {
        favicons: event.favicons,
      });
      node.dispatchEvent(faviconEvent);
      return;
    }
    case "did-fail-load": {
      if (event.validatedURL) state.url = event.validatedURL;
      const failEvent = new Event("did-fail-load");
      Object.assign(failEvent, {
        errorCode: event.errorCode,
        errorDescription: event.errorDescription,
        validatedURL: event.validatedURL,
        isMainFrame: event.isMainFrame ?? true,
      });
      node.dispatchEvent(failEvent);
      return;
    }
    case "render-process-gone": {
      const goneEvent = new Event("render-process-gone");
      Object.assign(goneEvent, {
        details: {
          reason: event.reason,
          exitCode: event.exitCode ?? 1,
        },
      });
      node.dispatchEvent(goneEvent);
      return;
    }
    case "ipc-message": {
      const ipcEvent = new Event("ipc-message");
      Object.assign(ipcEvent, {
        channel: event.channel,
        args: event.args,
      });
      node.dispatchEvent(ipcEvent);
      return;
    }
  }
}

function attachVirtualWebviewAdapter({
  node,
  tabId,
  generation,
  initialUrl,
  mode,
}: {
  node: HTMLDivElement;
  tabId: string;
  generation: number;
  initialUrl: string;
  mode: "windows-webview2" | "external-fallback";
}): {
  adapter: VirtualElectronWebviewAdapter;
  dispose: () => void;
} {
  const virtualWebContentsId = computeVirtualWebContentsId(tabId, generation);
  const state: VirtualWebviewAdapterState = {
    url: initialUrl,
    title: "",
    canGoBack: false,
    canGoForward: false,
  };
  const fallbackHistory: string[] = [initialUrl];
  let fallbackHistoryIndex = 0;

  let disposed = false;
  let initialReadyDispatched = false;
  let initialReadyScheduled = false;

  const scheduleInitialReady = () => {
    if (disposed || initialReadyDispatched || initialReadyScheduled) return;
    initialReadyScheduled = true;
    queueMicrotask(() => {
      initialReadyScheduled = false;
      if (disposed || initialReadyDispatched) return;
      initialReadyDispatched = true;
      node.dispatchEvent(new Event("did-attach"));
      node.dispatchEvent(new Event("dom-ready"));
    });
  };

  const nativeAddEventListener = EventTarget.prototype.addEventListener;
  const nativeRemoveEventListener = EventTarget.prototype.removeEventListener;

  const emitSyntheticNavigation = (url: string) => {
    if (disposed) return;
    state.url = url;
    const navEvent = new Event("did-navigate");
    Object.assign(navEvent, { url, isMainFrame: true });
    node.dispatchEvent(navEvent);
    node.dispatchEvent(new Event("did-stop-loading"));
  };

  const updateFallbackHistoryFlags = () => {
    state.canGoBack = fallbackHistoryIndex > 0;
    state.canGoForward = fallbackHistoryIndex < fallbackHistory.length - 1;
  };

  const readBridge = () =>
    mode === "windows-webview2" ? readRustBrowserHostBridge() : undefined;

  Object.defineProperties(node, {
    src: {
      configurable: true,
      get: () => state.url,
      set: (value: string) => {
        state.url = String(value);
      },
    },
    getURL: {
      configurable: true,
      value: (): string => state.url,
    },
    getTitle: {
      configurable: true,
      value: (): string => state.title,
    },
    loadURL: {
      configurable: true,
      value: async (url: string): Promise<void> => {
        if (disposed) return;
        state.url = url;
        if (mode === "windows-webview2") {
          const bridge = readBridge();
          if (bridge && typeof bridge.navigate === "function") {
            await bridge.navigate(tabId, url);
            return;
          }
          if (bridge && typeof bridge.loadURL === "function") {
            await bridge.loadURL(tabId, url);
            return;
          }
          emitSyntheticNavigation(url);
          return;
        }
        if (fallbackHistory[fallbackHistoryIndex] !== url) {
          fallbackHistory.splice(fallbackHistoryIndex + 1);
          fallbackHistory.push(url);
          fallbackHistoryIndex = fallbackHistory.length - 1;
        }
        updateFallbackHistoryFlags();
        emitSyntheticNavigation(url);
      },
    },
    executeJavaScript: {
      configurable: true,
      value: (code: string, userGesture?: boolean): Promise<unknown> => {
        if (disposed) return Promise.resolve(undefined);
        const bridge = readBridge();
        if (bridge && typeof bridge.executeJavaScript === "function") {
          return bridge.executeJavaScript(tabId, code, userGesture);
        }
        return Promise.resolve(undefined);
      },
    },
    getWebContentsId: {
      configurable: true,
      value: (): number => {
        const hostId = readBridge()?.getWebContentsId?.(tabId);
        return typeof hostId === "number" && Number.isFinite(hostId) && hostId > 0
          ? Math.trunc(hostId)
          : virtualWebContentsId;
      },
    },
    canGoBack: {
      configurable: true,
      value: (): boolean => state.canGoBack,
    },
    canGoForward: {
      configurable: true,
      value: (): boolean => state.canGoForward,
    },
    goBack: {
      configurable: true,
      value: (): void => {
        if (disposed) return;
        if (mode === "windows-webview2") {
          const bridge = readBridge();
          if (bridge && typeof bridge.goBack === "function") {
            invokeBridgeFireAndForget(() => bridge.goBack(tabId));
          }
          return;
        }
        if (fallbackHistoryIndex > 0) {
          fallbackHistoryIndex -= 1;
          updateFallbackHistoryFlags();
          const target = fallbackHistory[fallbackHistoryIndex];
          if (target) emitSyntheticNavigation(target);
        }
      },
    },
    goForward: {
      configurable: true,
      value: (): void => {
        if (disposed) return;
        if (mode === "windows-webview2") {
          const bridge = readBridge();
          if (bridge && typeof bridge.goForward === "function") {
            invokeBridgeFireAndForget(() => bridge.goForward(tabId));
          }
          return;
        }
        if (fallbackHistoryIndex < fallbackHistory.length - 1) {
          fallbackHistoryIndex += 1;
          updateFallbackHistoryFlags();
          const target = fallbackHistory[fallbackHistoryIndex];
          if (target) emitSyntheticNavigation(target);
        }
      },
    },
    reload: {
      configurable: true,
      value: (): void => {
        if (disposed) return;
        const bridge = readBridge();
        if (bridge && typeof bridge.reload === "function") {
          invokeBridgeFireAndForget(() => bridge.reload(tabId));
        }
      },
    },
    stop: {
      configurable: true,
      value: (): void => {
        if (disposed) return;
        const bridge = readBridge();
        if (bridge && typeof bridge.stop === "function") {
          invokeBridgeFireAndForget(() => bridge.stop?.(tabId));
        }
      },
    },
    openDevTools: {
      configurable: true,
      value: (): void => {
        if (disposed) return;
        const bridge = readBridge();
        if (bridge && typeof bridge.openDevTools === "function") {
          invokeBridgeFireAndForget(() => bridge.openDevTools?.(tabId));
        }
      },
    },
    setZoomFactor: {
      configurable: true,
      value: (factor: number): void => {
        if (disposed) return;
        const bridge = readBridge();
        if (bridge && typeof bridge.setZoom === "function") {
          invokeBridgeFireAndForget(() => bridge.setZoom(tabId, factor));
          return;
        }
        if (bridge && typeof bridge.setZoomFactor === "function") {
          invokeBridgeFireAndForget(() => bridge.setZoomFactor?.(tabId, factor));
        }
      },
    },
    addEventListener: {
      configurable: true,
      value: (
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: boolean | AddEventListenerOptions,
      ): void => {
        nativeAddEventListener.call(node, type, listener, options);
        if (type === "did-attach" || type === "dom-ready") {
          scheduleInitialReady();
        }
      },
    },
    removeEventListener: {
      configurable: true,
      value: (
        type: string,
        listener: EventListenerOrEventListenerObject | null,
        options?: boolean | EventListenerOptions,
      ): void => {
        nativeRemoveEventListener.call(node, type, listener, options);
      },
    },
  });

  const bridge = readBridge();
  const unsubscribeHostEvents =
    bridge && typeof bridge.onEvent === "function"
      ? bridge.onEvent((event) => {
          if (disposed || event.tabId !== tabId) return;
          dispatchRustBrowserHostEvent(node, state, event);
        })
      : null;

  return {
    adapter: node as unknown as VirtualElectronWebviewAdapter,
    dispose: () => {
      disposed = true;
      unsubscribeHostEvents?.();
    },
  };
}

function RustWindowsWebviewSurface({
  browserRegionRef,
  currentUrl,
  desktopZoomFactor,
  isEmptyBrowserState,
  isResidencyRestore,
  isResponsiveMode,
  isSurfaceHidden,
  isSurfaceVisible,
  onWebviewRef,
  responsiveGuestLayoutScale,
  responsiveGuestTransformScale,
  showResizeWarning,
  surfaceStyle,
  tabId,
  viewportSize,
  viewportZoom,
  webviewGeneration,
}: {
  browserRegionRef: RefObject<HTMLDivElement | null>;
  currentUrl: string;
  desktopZoomFactor: number;
  isEmptyBrowserState: boolean;
  isResidencyRestore: boolean;
  isResponsiveMode: boolean;
  isSurfaceHidden: boolean;
  isSurfaceVisible: boolean;
  onWebviewRef: (node: ElectronWebviewTag | null) => void;
  responsiveGuestLayoutScale: number;
  responsiveGuestTransformScale: number;
  showResizeWarning: boolean;
  surfaceStyle: CSSProperties;
  tabId: string;
  viewportSize: BrowserViewportSize;
  viewportZoom: BrowserViewportZoom;
  webviewGeneration: number;
}): React.JSX.Element {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const onWebviewRefRef = useRef(onWebviewRef);
  onWebviewRefRef.current = onWebviewRef;
  const lastSyncedRef = useRef<RustBrowserSurfaceSyncPayload | null>(null);
  const latestSyncStateRef = useRef({
    currentUrl,
    desktopZoomFactor,
    isResponsiveMode,
    isSurfaceVisible,
    viewportHeight: viewportSize.height,
    viewportWidth: viewportSize.width,
    viewportZoom,
  });
  latestSyncStateRef.current = {
    currentUrl,
    desktopZoomFactor,
    isResponsiveMode,
    isSurfaceVisible,
    viewportHeight: viewportSize.height,
    viewportWidth: viewportSize.width,
    viewportZoom,
  };

  const syncGeometry = useCallback(() => {
    const node = containerRef.current;
    const bridge = readRustBrowserHostBridge();
    if (!node || !bridge || typeof bridge.syncSurface !== "function") return;
    const rect = node.getBoundingClientRect();
    const scaleFactor =
      typeof window !== "undefined" &&
      Number.isFinite(window.devicePixelRatio) &&
      window.devicePixelRatio > 0
        ? window.devicePixelRatio
        : 1;
    const visible = latestSyncStateRef.current.isSurfaceVisible;
    const activeUrl = latestSyncStateRef.current.currentUrl;
    const nextPayload: RustBrowserSurfaceSyncPayload = {
      tabId,
      x: finiteOrZero(rect.left),
      y: finiteOrZero(rect.top),
      width: Math.max(0, finiteOrZero(rect.width)),
      height: Math.max(0, finiteOrZero(rect.height)),
      scaleFactor,
      visible,
      ...(activeUrl && activeUrl !== DEFAULT_BROWSER_URL ? { url: activeUrl } : {}),
    };
    if (isSameSurfaceSyncPayload(lastSyncedRef.current, nextPayload)) {
      return;
    }
    lastSyncedRef.current = nextPayload;
    invokeBridgeFireAndForget(() => bridge.syncSurface(nextPayload));
  }, [tabId]);

  useEffect(() => {
    const node = containerRef.current;
    if (!node) return;
    const { adapter, dispose } = attachVirtualWebviewAdapter({
      node,
      tabId,
      generation: webviewGeneration,
      initialUrl: isResidencyRestore ? BROWSER_VIEW_RESTORE_BOOTSTRAP_URL : DEFAULT_BROWSER_URL,
      mode: "windows-webview2",
    });
    onWebviewRefRef.current(adapter);
    return () => {
      onWebviewRefRef.current(null);
      dispose();
      const bridge = readRustBrowserHostBridge();
      const previous = lastSyncedRef.current;
      lastSyncedRef.current = null;
      if (bridge && typeof bridge.syncSurface === "function" && previous?.visible) {
        invokeBridgeFireAndForget(() =>
          bridge.syncSurface({
            ...previous,
            visible: false,
          }),
        );
      }
      if (bridge && typeof bridge.closeTab === "function") {
        invokeBridgeFireAndForget(() => bridge.closeTab(tabId));
      } else if (bridge && typeof bridge.disposeSurface === "function") {
        invokeBridgeFireAndForget(() => bridge.disposeSurface?.(tabId));
      }
    };
  }, [isResidencyRestore, tabId, webviewGeneration]);

  useEffect(() => {
    const node = containerRef.current;
    if (!node) return;
    const handleGeometryChange = () => {
      syncGeometry();
    };
    syncGeometry();

    const observer =
      typeof ResizeObserver !== "undefined" ? new ResizeObserver(handleGeometryChange) : null;
    observer?.observe(node);
    const region = browserRegionRef.current;
    if (region && region !== node) {
      observer?.observe(region);
    }
    window.addEventListener("resize", handleGeometryChange);
    window.addEventListener("scroll", handleGeometryChange, { capture: true, passive: true });

    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", handleGeometryChange);
      window.removeEventListener("scroll", handleGeometryChange, true);
    };
  }, [browserRegionRef, syncGeometry]);

  useEffect(() => {
    latestSyncStateRef.current = {
      currentUrl,
      desktopZoomFactor,
      isResponsiveMode,
      isSurfaceVisible,
      viewportHeight: viewportSize.height,
      viewportWidth: viewportSize.width,
      viewportZoom,
    };
    syncGeometry();
  }, [
    currentUrl,
    desktopZoomFactor,
    isResponsiveMode,
    isSurfaceVisible,
    syncGeometry,
    viewportSize.height,
    viewportSize.width,
    viewportZoom,
  ]);

  return (
    <div
      ref={containerRef}
      data-browser-compositor-scale={isResponsiveMode ? desktopZoomFactor : undefined}
      data-browser-layout-scale={isResponsiveMode ? responsiveGuestLayoutScale : undefined}
      data-browser-transform-scale={isResponsiveMode ? responsiveGuestTransformScale : undefined}
      data-testid={TID_BROWSER_WEBVIEW}
      data-nibi-browser-host="windows-webview2"
      data-browser-resize-dimmed={showResizeWarning ? "true" : undefined}
      className={cn(
        "browser-use-viewport h-full min-h-0 w-full bg-background",
        isSurfaceHidden || isEmptyBrowserState ? "hidden" : "inline-flex",
      )}
      style={surfaceStyle}
    />
  );
}

function RustFallbackBrowserSurface({
  browserState,
  desktopZoomFactor,
  isEmptyBrowserState,
  isResidencyRestore,
  isResponsiveMode,
  isSurfaceHidden,
  onWebviewRef,
  responsiveGuestLayoutScale,
  responsiveGuestTransformScale,
  showResizeWarning,
  tabId,
  webviewGeneration,
}: {
  browserState: BrowserState;
  desktopZoomFactor: number;
  isEmptyBrowserState: boolean;
  isResidencyRestore: boolean;
  isResponsiveMode: boolean;
  isSurfaceHidden: boolean;
  onWebviewRef: (node: ElectronWebviewTag | null) => void;
  responsiveGuestLayoutScale: number;
  responsiveGuestTransformScale: number;
  showResizeWarning: boolean;
  tabId: string;
  webviewGeneration: number;
}): React.JSX.Element {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const onWebviewRefRef = useRef(onWebviewRef);
  onWebviewRefRef.current = onWebviewRef;
  const initialUrlRef = useRef(
    browserState.currentUrl && browserState.currentUrl !== DEFAULT_BROWSER_URL
      ? browserState.currentUrl
      : isResidencyRestore
        ? BROWSER_VIEW_RESTORE_BOOTSTRAP_URL
        : DEFAULT_BROWSER_URL,
  );

  useEffect(() => {
    const node = containerRef.current;
    if (!node) return;
    const { adapter, dispose } = attachVirtualWebviewAdapter({
      node,
      tabId,
      generation: webviewGeneration,
      initialUrl: initialUrlRef.current,
      mode: "external-fallback",
    });
    onWebviewRefRef.current(adapter);
    return () => {
      onWebviewRefRef.current(null);
      dispose();
    };
  }, [tabId, webviewGeneration]);

  const displayUrl = displayBrowserUrl(browserState.currentUrl);
  const externalTargetUrl = isDefaultBrowserOpenableUrl(displayUrl) ? displayUrl : null;
  const handleOpenExternal = useCallback(() => {
    if (!externalTargetUrl) return;
    readRustHostWindow()?.nibi?.openExternal?.(externalTargetUrl);
  }, [externalTargetUrl]);

  return (
    <div
      ref={containerRef}
      data-browser-compositor-scale={isResponsiveMode ? desktopZoomFactor : undefined}
      data-browser-layout-scale={isResponsiveMode ? responsiveGuestLayoutScale : undefined}
      data-browser-transform-scale={isResponsiveMode ? responsiveGuestTransformScale : undefined}
      data-testid={TID_BROWSER_WEBVIEW}
      data-nibi-browser-host="external-fallback"
      data-browser-resize-dimmed={showResizeWarning ? "true" : undefined}
      className={cn(
        "browser-use-viewport h-full min-h-0 w-full items-center justify-center bg-background px-6",
        isSurfaceHidden || isEmptyBrowserState ? "hidden" : "flex",
      )}
    >
      <div className="flex w-full max-w-md flex-col items-center rounded-2xl border border-border bg-card p-6 text-center shadow-xs">
        <div className="mb-4 flex size-12 items-center justify-center rounded-xl bg-surface text-foreground-subtle">
          <Globe aria-hidden="true" className="size-6" />
        </div>
        <h3 className="text-ui-base font-medium text-foreground">
          Embedded browser requires Windows WebView2
        </h3>
        <p className="mt-2 text-ui-base text-foreground-subtle">
          Embedded child WebView rendering requires Windows WebView2 and is unavailable on this
          platform. Open the page in your system browser instead.
        </p>
        {displayUrl ? (
          <p className="mt-3 max-w-full truncate rounded-md bg-surface px-2.5 py-1 font-mono text-ui-sm text-foreground-subtle">
            {displayUrl}
          </p>
        ) : null}
        <Button
          type="button"
          variant="outline"
          className="mt-5"
          disabled={!externalTargetUrl}
          onClick={handleOpenExternal}
        >
          <ExternalLink aria-hidden="true" className="size-4" />
          Open in External Browser
        </Button>
      </div>
    </div>
  );
}

export function BrowserViewportSurface({
  browserRegionRef,
  browserState,
  desktopZoomFactor,
  isResidencyRestore = false,
  formatMessage,
  isEmptyBrowserState,
  isComposed,
  isTabVisible = isComposed,
  isResponsiveMode,
  isViewportEmulated = isResponsiveMode,
  enableRecentVisits = false,
  onOpenRecentVisit,
  onRetryGuest,
  onRetryLoad,
  onViewportResize,
  onViewportSizeChange,
  onWebviewRef,
  shouldMountWebview = true,
  showResizeWarning,
  tabId,
  webviewGeneration,
  viewportSize,
  viewportZoom,
}: {
  browserRegionRef: RefObject<HTMLDivElement | null>;
  browserState: BrowserState;
  desktopZoomFactor: number;
  isResidencyRestore?: boolean;
  formatMessage: (descriptor: { id: string }, values?: Record<string, number | string>) => string;
  isEmptyBrowserState: boolean;
  isComposed: boolean;
  isTabVisible?: boolean;
  isResponsiveMode: boolean;
  isViewportEmulated?: boolean;
  /** 仅 human tab 展示最近访问；agent Browser Use 不共享用户浏览历史。 */
  enableRecentVisits?: boolean;
  onOpenRecentVisit?: (url: string) => void;
  onRetryGuest: () => void;
  onRetryLoad: () => void;
  onViewportResize: () => void;
  onViewportSizeChange: (viewportSize: BrowserViewportSize) => void;
  onWebviewRef: (node: ElectronWebviewTag | null) => void;
  shouldMountWebview?: boolean;
  showResizeWarning: boolean;
  tabId?: string;
  webviewGeneration: number;
  viewportSize: BrowserViewportSize;
  viewportZoom: BrowserViewportZoom;
}): React.JSX.Element {
  const fallbackTabId = useId();
  const resolvedTabId = tabId ?? `rust-browser-tab:${fallbackTabId}`;
  const hostMode = resolveRustBrowserHostMode();
  const { guestFailure } = browserState;
  // guest 进程级失败优先于 load error：前者连画面都没有，后者只是这次导航被拒。
  const loadError = !guestFailure && browserState.errorMessage ? browserState.errorMessage : null;
  const isSurfaceHidden = Boolean(guestFailure || loadError);
  const isSurfaceVisible =
    isTabVisible && shouldMountWebview && !isEmptyBrowserState && !guestFailure && !loadError;
  // 自然 viewport 没有 metrics 固定逻辑尺寸，临时 responsive frame 不代表 guest 可以扩张。
  const responsiveGuestLayout = resolveResponsiveBrowserGuestLayout(desktopZoomFactor);
  const responsiveGuestLayoutScale = isViewportEmulated ? responsiveGuestLayout.layoutScale : 1;
  const responsiveGuestTransformScale = isViewportEmulated
    ? responsiveGuestLayout.transformScale
    : 1;
  const needsResponsiveGuestLayout = isResponsiveMode && responsiveGuestLayoutScale !== 1;
  const responsiveGuestLayoutSize = `calc(100% * ${responsiveGuestLayoutScale})`;
  const handleWebviewRef = useCallback(
    (node: ElectronWebviewTag | null) => {
      onWebviewRef(node);
    },
    [onWebviewRef],
  );
  const responsiveSurfaceStyle: CSSProperties = {
    ...(isEmptyBrowserState ? { visibility: "hidden" as const } : {}),
    ...(isResponsiveMode
      ? {
          ...(needsResponsiveGuestLayout
            ? {
                height: responsiveGuestLayoutSize,
                left: 0,
                position: "absolute" as const,
                top: 0,
                width: responsiveGuestLayoutSize,
              }
            : {}),
          ...(responsiveGuestTransformScale !== 1
            ? {
                transform: `scale(${responsiveGuestTransformScale})`,
                transformOrigin: "top left",
              }
            : {}),
        }
      : {}),
  };

  return (
    <div
      ref={browserRegionRef}
      className="relative min-h-0 min-w-0 flex-1 overflow-hidden bg-background"
    >
      {showResizeWarning ? (
        <div
          role="status"
          aria-live="polite"
          data-browser-resize-warning="visible"
          className="pointer-events-none absolute top-2 right-2 left-2 z-20 mx-auto flex w-fit max-w-full items-center gap-2 rounded-xl border border-popover-border bg-popover px-3 py-2 text-ui-base font-medium text-foreground shadow-md"
        >
          <span
            aria-hidden="true"
            data-browser-resize-warning-accent="visible"
            className="h-5 w-0.5 shrink-0 rounded-full bg-warning"
          />
          <TriangleAlertIcon aria-hidden="true" className="size-4 shrink-0 text-warning" />
          <span>{formatMessage({ id: "browser.resizeDuringOperationWarning" })}</span>
        </div>
      ) : null}
      <ResponsiveBrowserViewport
        active={isResponsiveMode}
        desktopZoomFactor={desktopZoomFactor}
        isComposed={isComposed}
        onResize={onViewportResize}
        onViewportSizeChange={onViewportSizeChange}
        viewportSize={viewportSize}
        zoom={viewportZoom}
      >
        {guestFailure ? (
          <BrowserGuestFailureState
            formatMessage={formatMessage}
            guestFailure={guestFailure}
            onRetry={onRetryGuest}
          />
        ) : loadError ? (
          <BrowserLoadErrorState
            errorMessage={loadError}
            formatMessage={formatMessage}
            isCertificateError={isCertificateBrowserLoadErrorCode(browserState.loadErrorCode)}
            onRetry={onRetryLoad}
          />
        ) : isEmptyBrowserState ? (
          <BrowserEmptyState
            key="empty-state"
            browserState={browserState}
            formatMessage={formatMessage}
            isGuestStarting={shouldMountWebview && !browserState.isReady}
            enableRecentVisits={enableRecentVisits}
            onOpenRecentVisit={onOpenRecentVisit}
          />
        ) : null}
        {/* 自由尺寸开关只改变稳定 frame 的 CSS 宽高，不能条件替换 webview 的父层级；
            否则 Electron guest 会被重建并丢失网页历史。空白页仍直接隐藏 webview，确保空置态可见。
            Electron 41 还要求 nodeintegrationinsubframes 随 guest 创建声明，供发生真实导航的子 frame 加载固定 preload。
            allowpopups 若等 ref 回调再 setAttribute，guest 已完成 attach，target=_blank 会在
            Chromium 权限边界被静默吞掉。必须让 React 在插入节点前输出字符串 attribute；类型断言只用于
            绕过 @types/react 把 Electron boolean attribute 建模为 boolean 所引发的 React DOM 告警。
            generation 只在 guest renderer 已异常退出时递增；普通切换/resize 必须继续复用原节点。
            新建 human tab 与 about:blank guest 同帧挂载时，Electron 的独立合成面
            可能先于宿主隐藏样式绘制白色首帧。因此只在确认导航后创建 human guest；
            已创建的 guest 仍保持稳定挂载。 */}
        {shouldMountWebview ? (
          hostMode === "windows-webview2" ? (
            <RustWindowsWebviewSurface
              key={`webview:${webviewGeneration}`}
              browserRegionRef={browserRegionRef}
              currentUrl={browserState.currentUrl}
              desktopZoomFactor={desktopZoomFactor}
              isEmptyBrowserState={isEmptyBrowserState}
              isResidencyRestore={isResidencyRestore}
              isResponsiveMode={isResponsiveMode}
              isSurfaceHidden={isSurfaceHidden}
              isSurfaceVisible={isSurfaceVisible}
              onWebviewRef={handleWebviewRef}
              responsiveGuestLayoutScale={responsiveGuestLayoutScale}
              responsiveGuestTransformScale={responsiveGuestTransformScale}
              showResizeWarning={showResizeWarning}
              surfaceStyle={responsiveSurfaceStyle}
              tabId={resolvedTabId}
              viewportSize={viewportSize}
              viewportZoom={viewportZoom}
              webviewGeneration={webviewGeneration}
            />
          ) : hostMode === "external-fallback" ? (
            <RustFallbackBrowserSurface
              key={`webview:${webviewGeneration}`}
              browserState={browserState}
              desktopZoomFactor={desktopZoomFactor}
              isEmptyBrowserState={isEmptyBrowserState}
              isResidencyRestore={isResidencyRestore}
              isResponsiveMode={isResponsiveMode}
              isSurfaceHidden={isSurfaceHidden}
              onWebviewRef={handleWebviewRef}
              responsiveGuestLayoutScale={responsiveGuestLayoutScale}
              responsiveGuestTransformScale={responsiveGuestTransformScale}
              showResizeWarning={showResizeWarning}
              tabId={resolvedTabId}
              webviewGeneration={webviewGeneration}
            />
          ) : (
            <webview
              key={`webview:${webviewGeneration}`}
              ref={handleWebviewRef}
              allowpopups={"" as unknown as boolean}
              src={isResidencyRestore ? BROWSER_VIEW_RESTORE_BOOTSTRAP_URL : DEFAULT_BROWSER_URL}
              partition="persist:nibi-embedded-browser"
              nodeintegrationinsubframes="true"
              data-browser-compositor-scale={isResponsiveMode ? desktopZoomFactor : undefined}
              data-browser-layout-scale={isResponsiveMode ? responsiveGuestLayoutScale : undefined}
              data-browser-transform-scale={
                isResponsiveMode ? responsiveGuestTransformScale : undefined
              }
              data-testid={TID_BROWSER_WEBVIEW}
              data-browser-resize-dimmed={showResizeWarning ? "true" : undefined}
              className={cn(
                "browser-use-viewport h-full min-h-0 w-full",
                isEmptyBrowserState || guestFailure || loadError ? "hidden" : "inline-flex",
              )}
              // Electron 的 `<webview>` 独立 guest surface 按布局尺寸分配 raster：放大和缩小都先按
              // 1 / zoom 布局，再 transform 回 frame，guest 自然 viewport 即等于目标 viewport。
              // absolute 避免补偿布局污染 Fit 的 scroll extent。
              // 这里只改变宿主布局/合成；guest zoom、CSS viewport、DPR 与 Browser Use 回读保持不变。
              style={{
                // 网页画布默认按浏览器语义使用白色；这里只设置 webview 节点底色，
                // 不增加覆盖层，也不向 guest 页面注入或覆盖任何样式。
                backgroundColor: "#fff",
                ...responsiveSurfaceStyle,
              }}
            />
          )
        ) : null}
      </ResponsiveBrowserViewport>
    </div>
  );
}
