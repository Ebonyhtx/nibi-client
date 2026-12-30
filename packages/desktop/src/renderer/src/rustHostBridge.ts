/**
 * Pure-Browser Rust Host Bridge (Route B — tao + wry WebView2 / webkit2gtk)
 *
 * Imported at the very top of `main.tsx` before `createDesktopPlatform`.
 * Replaces Electron preload + IPC with a single local WebSocket JSON-RPC 2.0 channel
 * to the pure-Rust `rpc_bridge.rs` host, bridging:
 *   1. `window.nibi` platform APIs & event subscriptions (`domain: "platform"`)
 *   2. `@nibi/rpc` `ChannelServer` over `MessageChannel` for all 57 `ServiceChannels` (`domain: "service"`)
 *   3. Frameless window drag & double-click maximize for `[app-region:drag]`
 *   4. `window.__NIBI_CONSOLE_ERRORS__` & `window.__NIBI_APPLY_SNAPSHOT_SCENE__(scene, theme)` for Module 4.1
 */
import {
  ChannelServer,
  Emitter,
  MessagePortProtocol,
  ProxyChannel,
  type Event,
  type MessagePortLike,
} from "@nibi/rpc";
import {
  DesktopCommandIds,
  InternalChannels,
  ServiceChannels,
  type DatabaseStartupState,
  type DesktopWindowChromeState,
  type Locale,
  type UpdateStatePayload,
  type WebRemoteControlStatus,
} from "@nibi/shared";
import { applyTheme, type Theme } from "@nibi/ui/useTheme";

export interface NibiRustHostBootstrap {
  wsUrl: string;
  mediaOrigin?: string;
  token?: string;
  platform: "win32" | "windows" | "linux";
  appVersion?: string;
  initialWorkspacePath?: string | null;
  snapshotScene?: string | null;
}

export interface SnapshotSceneResult {
  ok: boolean;
  scene: string;
  theme: string;
  cssVars?: Record<string, string>;
  error?: string;
}

declare global {
  interface Window {
    __NIBI_DEVICE_ID__?: string;
    __NIBI_RUST_HOST__?: NibiRustHostBootstrap;
    __NIBI_CONSOLE_ERRORS__?: string[];
    __NIBI_SNAPSHOT_READY__?: boolean;
    __NIBI_APPLY_SNAPSHOT_SCENE__?: (
      scene: string,
      theme?: string,
    ) => Promise<SnapshotSceneResult>;
  }
}

interface WsRequestFrame {
  id: number;
  domain: "service" | "platform";
  service: string;
  method: string;
  args: unknown[];
}

interface WsResponseFrame {
  id: number;
  ok: boolean;
  result?: unknown;
  error?: {
    code?: string;
    message: string;
  };
}

interface WsEventFrame {
  event: true;
  domain: "service" | "platform";
  service: string;
  name: string;
  payload: unknown;
  subId?: string;
  key?: string;
}

type WsIncomingFrame = WsResponseFrame | WsEventFrame;

interface PendingRpcCall {
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
  timer: number;
}

interface DynamicServiceSubscription {
  subId: string;
  service: string;
  eventName: string;
  arg: unknown;
  emitter: Emitter<unknown>;
}

type PlatformBridgeReturn<K extends keyof Window["nibi"]> =
  NonNullable<Window["nibi"][K]> extends (...args: never[]) => infer R ? R : Promise<unknown>;

const ALL_SERVICE_CHANNEL_NAMES: readonly string[] = [
  ...new Set([...Object.values(ServiceChannels), "gen-ui"]),
];

const RPC_CALL_TIMEOUT_MS = 120_000;
const SNAPSHOT_VALID_THEMES = new Set<Theme>([
  "nibi-light",
  "nibi-mist",
  "nibi-dark",
  "nibi-obsidian",
]);

function installConsoleErrorCollector(): void {
  if (Array.isArray(window.__NIBI_CONSOLE_ERRORS__)) {
    return;
  }
  const errors: string[] = [];
  window.__NIBI_CONSOLE_ERRORS__ = errors;

  const pushError = (entry: string) => {
    if (errors.length < 200) {
      errors.push(entry);
    }
  };

  const originalConsoleError = console.error.bind(console);
  console.error = (...args: unknown[]) => {
    try {
      const rendered = args
        .map((arg) => {
          if (arg instanceof Error) return arg.stack ?? arg.message;
          if (typeof arg === "string") return arg;
          try {
            return JSON.stringify(arg);
          } catch {
            return String(arg);
          }
        })
        .join(" ");
      pushError(`console.error: ${rendered}`);
    } catch {
      pushError("console.error: <unserializable>");
    }
    originalConsoleError(...args);
  };

  window.addEventListener("error", (event) => {
    const detail = event.error instanceof Error ? event.error.message : event.message;
    pushError(`window.error: ${detail || "unknown"}`);
  });

  window.addEventListener("unhandledrejection", (event) => {
    const reason = event.reason;
    const detail = reason instanceof Error ? reason.message : String(reason ?? "unknown");
    pushError(`unhandledrejection: ${detail}`);
  });
}

function buildAuthenticatedWsUrl(bootstrap: NibiRustHostBootstrap): string {
  const raw = bootstrap.wsUrl?.trim();
  if (!raw) return "";
  try {
    const url = new URL(raw);
    if (bootstrap.token && !url.searchParams.has("token")) {
      url.searchParams.set("token", bootstrap.token);
    }
    return url.toString();
  } catch {
    return raw;
  }
}

function createRpcError(error: { code?: string; message: string } | undefined): Error {
  const err = new Error(error?.message || "Rust host RPC call failed") as Error & {
    code?: string;
  };
  if (error?.code) {
    err.code = error.code;
  }
  return err;
}

function isInteractiveTarget(el: HTMLElement): boolean {
  const tag = el.tagName;
  if (
    tag === "BUTTON" ||
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    tag === "OPTION" ||
    tag === "A"
  ) {
    return true;
  }
  if (el.isContentEditable) return true;
  const role = el.getAttribute("role");
  if (
    role === "button" ||
    role === "menuitem" ||
    role === "menuitemcheckbox" ||
    role === "menuitemradio" ||
    role === "tab" ||
    role === "link" ||
    role === "textbox" ||
    role === "combobox" ||
    role === "switch" ||
    role === "checkbox" ||
    role === "slider"
  ) {
    return true;
  }
  const slot = el.getAttribute("data-slot");
  if (
    slot === "button" ||
    slot === "input" ||
    slot === "select-trigger" ||
    slot === "dropdown-menu-trigger" ||
    slot === "popover-trigger" ||
    slot === "tabs-trigger" ||
    slot === "switch" ||
    slot === "checkbox" ||
    slot === "dialog-close"
  ) {
    return true;
  }
  return false;
}

function isInFramelessDragRegion(target: EventTarget | null): boolean {
  let node: HTMLElement | null = target instanceof HTMLElement ? target : null;
  while (node) {
    if (isInteractiveTarget(node)) return false;
    if (
      node.classList.contains("[app-region:no-drag]") ||
      node.getAttribute("data-app-region") === "no-drag"
    ) {
      return false;
    }
    const style = window.getComputedStyle(node);
    const webkitRegion = style.getPropertyValue("-webkit-app-region").trim();
    const stdRegion = style.getPropertyValue("app-region").trim();
    if (webkitRegion === "no-drag" || stdRegion === "no-drag") {
      return false;
    }
    if (
      node.classList.contains("[app-region:drag]") ||
      node.getAttribute("data-app-region") === "drag" ||
      webkitRegion === "drag" ||
      stdRegion === "drag"
    ) {
      return true;
    }
    node = node.parentElement;
  }
  return false;
}

function waitAnimationFrames(count: number): Promise<void> {
  return new Promise((resolve) => {
    let remaining = Math.max(1, count);
    const step = () => {
      remaining -= 1;
      if (remaining <= 0) resolve();
      else requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
}

function sleepMs(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

function sceneLandmarkSelector(scene: string): string | null {
  switch (scene) {
    case "settings-theme-gallery":
      return '[data-testid="settings-page"]';
    case "plugin-marketplace-clean":
      return '[data-testid="plugin-store-list"], [data-testid="plugin-store-add-custom-source"]';
    case "byo-relay-pairing":
      return '[data-testid="web-remote-control-qr-image"], [data-testid="byo-relay-url-input"]';
    case "inspector-git-graph":
      return '[data-testid="git-pane"]';
    case "workspace-filetree-terminal":
      return '[data-testid="workspace-file-tree-panel"], [data-testid="terminal"]';
    case "conversation-rich":
    case "responsive-960px":
      return '[data-testid="v4-timeline"], [data-testid="v4-composer"]';
    case "welcome-desk":
      return '[data-testid="v4-composer"], [data-testid="chat-empty"]';
    default:
      return null;
  }
}

async function waitForLandmark(selector: string | null, timeoutMs: number): Promise<void> {
  if (!selector) return;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (document.querySelector(selector)) {
      return;
    }
    await sleepMs(60);
  }
}

function persistThemePreferenceForSnapshot(theme: Theme): void {
  try {
    const raw = localStorage.getItem("nibi:prefs");
    const parsed = raw ? (JSON.parse(raw) as Record<string, unknown>) : {};
    const next = parsed && typeof parsed === "object" && !Array.isArray(parsed) ? parsed : {};
    next.theme = theme;
    localStorage.setItem("nibi:prefs", JSON.stringify(next));
  } catch {
    // ignore storage errors
  }
}

function installSnapshotSceneDriver(): void {
  window.__NIBI_APPLY_SNAPSHOT_SCENE__ = async (
    scene: string,
    theme?: string,
  ): Promise<SnapshotSceneResult> => {
    const resolvedTheme: Theme =
      theme && SNAPSHOT_VALID_THEMES.has(theme as Theme) ? (theme as Theme) : "nibi-light";
    try {
      persistThemePreferenceForSnapshot(resolvedTheme);
      applyTheme(resolvedTheme);

      // Disable CSS transitions so screenshots never capture mid-fade frames.
      document.documentElement.dataset.nibiMotion = "off";

      window.dispatchEvent(
        new CustomEvent("nibi:snapshot-scene", {
          detail: { scene, theme: resolvedTheme },
        }),
      );

      if (document.fonts && typeof document.fonts.ready?.then === "function") {
        await document.fonts.ready;
      }

      const landmark = sceneLandmarkSelector(scene);
      await waitForLandmark(landmark, 2500);
      await waitAnimationFrames(3);
      await sleepMs(180);

      const computed = window.getComputedStyle(document.documentElement);
      const cssVars = {
        "--nibi-paper-wash": computed.getPropertyValue("--nibi-paper-wash").trim(),
        "--color-popover": computed.getPropertyValue("--color-popover").trim(),
        "--color-background": computed.getPropertyValue("--color-background").trim(),
      };

      return {
        ok: true,
        scene,
        theme: resolvedTheme,
        cssVars,
      };
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      return {
        ok: false,
        scene,
        theme: resolvedTheme,
        error: message,
      };
    }
  };
}

function installRustHostBridge(): void {
  installConsoleErrorCollector();
  installSnapshotSceneDriver();

  const bootstrap = window.__NIBI_RUST_HOST__;
  if (!bootstrap) {
    return;
  }

  if (!window.__NIBI_DEVICE_ID__) {
    window.__NIBI_DEVICE_ID__ = "nibi-rust-host";
  }

  const wsUrl = buildAuthenticatedWsUrl(bootstrap);
  const startupId = `rust-host-${Date.now().toString(36)}`;
  const startedAt = Date.now();
  let startupSequence = 0;

  let socket: WebSocket | null = null;
  let nextRequestId = 1;
  let nextSubId = 1;
  let reconnectAttempt = 0;
  let servicePortTransferred = false;
  let startupReady = false;

  const pendingCalls = new Map<number, PendingRpcCall>();
  const outboundQueue: string[] = [];

  const platformListeners = new Map<string, Set<(payload: unknown) => void>>();
  const staticServiceEmitters = new Map<string, Emitter<unknown>>();
  const dynamicServiceSubs = new Map<string, DynamicServiceSubscription>();

  function sendFrame(frame: WsRequestFrame): void {
    const serialized = JSON.stringify(frame);
    if (socket && socket.readyState === WebSocket.OPEN) {
      socket.send(serialized);
    } else {
      outboundQueue.push(serialized);
    }
  }

  function invokeWs<T = unknown>(
    domain: "service" | "platform",
    service: string,
    method: string,
    args: unknown[] = [],
  ): Promise<T> {
    const id = nextRequestId++;
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        pendingCalls.delete(id);
        reject(new Error(`RPC timeout calling ${domain}:${service}.${method}`));
      }, RPC_CALL_TIMEOUT_MS);
      pendingCalls.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
        timer,
      });
      sendFrame({ id, domain, service, method, args });
    });
  }

  function invokePlatform<K extends keyof Window["nibi"]>(
    method: K,
    args: unknown[] = [],
  ): PlatformBridgeReturn<K> {
    return invokeWs("platform", "platform", String(method), args) as PlatformBridgeReturn<K>;
  }

  function invokePlatformWithFallback<K extends keyof Window["nibi"]>(
    method: K,
    args: unknown[],
    fallback: Awaited<PlatformBridgeReturn<K>>,
  ): PlatformBridgeReturn<K> {
    return invokeWs("platform", "platform", String(method), args).catch(
      () => fallback,
    ) as PlatformBridgeReturn<K>;
  }

  function notifyWs(
    domain: "service" | "platform",
    service: string,
    method: string,
    args: unknown[] = [],
  ): void {
    void invokeWs(domain, service, method, args).catch(() => {
      // Fire-and-forget notifications ignore transport errors cleanly.
    });
  }

  function normalizePlatformEventName(rawName: string): string {
    if (rawName.length > 2 && rawName.startsWith("on") && /^[A-Z]/.test(rawName[2] ?? "")) {
      return `${rawName[2]!.toLowerCase()}${rawName.slice(3)}`;
    }
    return rawName;
  }

  function subscribePlatformEvent<T>(eventName: string, handler: (payload: T) => void): () => void {
    const key = normalizePlatformEventName(eventName);
    let set = platformListeners.get(key);
    if (!set) {
      set = new Set();
      platformListeners.set(key, set);
    }
    const wrapped = handler as (payload: unknown) => void;
    set.add(wrapped);
    return () => {
      set?.delete(wrapped);
      if (set && set.size === 0) {
        platformListeners.delete(key);
      }
    };
  }

  function dispatchPlatformEvent(name: string, payload: unknown): void {
    const key = normalizePlatformEventName(name);
    const listeners = platformListeners.get(key);
    if (!listeners || listeners.size === 0) return;
    for (const listener of Array.from(listeners)) {
      try {
        listener(payload);
      } catch (err) {
        console.error(`[rustHostBridge] platform event handler error (${key}):`, err);
      }
    }
  }

  function dispatchServiceEvent(frame: WsEventFrame): void {
    const { service, name, payload, subId, key } = frame;

    if (subId && dynamicServiceSubs.has(subId)) {
      dynamicServiceSubs.get(subId)?.emitter.fire(payload);
      return;
    }

    let matchedDynamic = false;
    for (const sub of dynamicServiceSubs.values()) {
      if (sub.service !== service || sub.eventName !== name) continue;
      if (key !== undefined) {
        const argMatches =
          sub.arg === key ||
          (typeof sub.arg === "object" &&
            sub.arg !== null &&
            ((sub.arg as Record<string, unknown>).sessionId === key ||
              (sub.arg as Record<string, unknown>).workspacePath === key ||
              (sub.arg as Record<string, unknown>).id === key ||
              (sub.arg as Record<string, unknown>).watchId === key));
        if (!argMatches) continue;
      }
      sub.emitter.fire(payload);
      matchedDynamic = true;
    }

    const staticKey = `${service}:${name}`;
    const staticEmitter = staticServiceEmitters.get(staticKey);
    if (staticEmitter) {
      staticEmitter.fire(payload);
    } else if (!matchedDynamic && name.startsWith("on") && !name.startsWith("onDynamic")) {
      const created = new Emitter<unknown>();
      staticServiceEmitters.set(staticKey, created);
      created.fire(payload);
    }
  }

  // Create MessageChannel + @nibi/rpc ChannelServer wrapping all 57 ServiceChannels
  const { port1, port2 } = new MessageChannel();
  const channelServer = new ChannelServer(
    new MessagePortProtocol(port2 as unknown as MessagePortLike),
    "rust-host",
    5000,
    true,
  );

  function createServiceProxyTarget(channelName: string): object {
    return new Proxy(
      {},
      {
        get(_target, propKey) {
          if (typeof propKey !== "string") return undefined;

          if (
            propKey.length >= 10 &&
            propKey.startsWith("onDynamic") &&
            propKey.charCodeAt(9) >= 65 &&
            propKey.charCodeAt(9) <= 90
          ) {
            return (arg: unknown): Event<unknown> => {
              const subId = `sub-${nextSubId++}`;
              const emitter = new Emitter<unknown>({
                onWillAddFirstListener: () => {
                  dynamicServiceSubs.set(subId, {
                    subId,
                    service: channelName,
                    eventName: propKey,
                    arg,
                    emitter,
                  });
                  notifyWs("service", channelName, "__listen__", [propKey, arg, subId]);
                },
                onDidRemoveLastListener: () => {
                  dynamicServiceSubs.delete(subId);
                  notifyWs("service", channelName, "__unlisten__", [propKey, subId]);
                  emitter.dispose();
                },
              });
              return emitter.event;
            };
          }

          if (
            propKey.length >= 3 &&
            propKey[0] === "o" &&
            propKey[1] === "n" &&
            propKey.charCodeAt(2) >= 65 &&
            propKey.charCodeAt(2) <= 90
          ) {
            const staticKey = `${channelName}:${propKey}`;
            let emitter = staticServiceEmitters.get(staticKey);
            if (!emitter) {
              emitter = new Emitter<unknown>({
                onWillAddFirstListener: () => {
                  notifyWs("service", channelName, "__listen__", [propKey]);
                },
              });
              staticServiceEmitters.set(staticKey, emitter);
            }
            return emitter.event;
          }

          return (...args: unknown[]) => invokeWs("service", channelName, propKey, args);
        },
      },
    );
  }

  for (const channelName of ALL_SERVICE_CHANNEL_NAMES) {
    channelServer.registerChannel(
      channelName,
      ProxyChannel.fromService(createServiceProxyTarget(channelName)),
    );
  }
  channelServer.ready();

  function postReadyStartupState(): void {
    startupSequence += 1;
    const readyState: DatabaseStartupState = {
      schemaVersion: 1,
      startupId,
      attemptId: `${startupId}-attempt-1`,
      sequence: startupSequence,
      startedAt,
      updatedAt: Date.now(),
      phase: "ready",
      databasePhase: "ready",
      disk: [],
    };
    window.postMessage(
      {
        type: InternalChannels.DatabaseStartupState,
        state: readyState,
      },
      "*",
    );
    if (!servicePortTransferred) {
      servicePortTransferred = true;
      window.postMessage(
        {
          type: InternalChannels.ServicePort,
          databaseStartupId: startupId,
        },
        "*",
        [port1],
      );
    }
  }

  window.addEventListener("message", (event: MessageEvent) => {
    if (
      event.source === window &&
      event.data?.type === InternalChannels.DatabaseStartupControl &&
      event.data?.control?.action === "snapshot" &&
      startupReady
    ) {
      postReadyStartupState();
    }
  });

  function connectWebSocket(): void {
    if (!wsUrl) return;
    const ws = new WebSocket(wsUrl);
    socket = ws;

    ws.addEventListener("open", () => {
      reconnectAttempt = 0;
      while (outboundQueue.length > 0 && ws.readyState === WebSocket.OPEN) {
        const next = outboundQueue.shift();
        if (next) ws.send(next);
      }

      if (!startupReady) {
        startupReady = true;
        postReadyStartupState();
      } else {
        for (const sub of dynamicServiceSubs.values()) {
          notifyWs("service", sub.service, "__listen__", [sub.eventName, sub.arg, sub.subId]);
        }
      }
    });

    ws.addEventListener("message", (event: MessageEvent) => {
      if (typeof event.data !== "string") return;
      let frame: WsIncomingFrame;
      try {
        frame = JSON.parse(event.data) as WsIncomingFrame;
      } catch {
        return;
      }

      if ("event" in frame && frame.event === true) {
        if (frame.domain === "platform") {
          dispatchPlatformEvent(frame.name, frame.payload);
        } else if (frame.domain === "service") {
          dispatchServiceEvent(frame);
        }
        return;
      }

      if ("id" in frame && typeof frame.id === "number") {
        const pending = pendingCalls.get(frame.id);
        if (!pending) return;
        pendingCalls.delete(frame.id);
        window.clearTimeout(pending.timer);
        if (frame.ok) {
          pending.resolve(frame.result);
        } else {
          pending.reject(createRpcError(frame.error));
        }
      }
    });

    ws.addEventListener("close", () => {
      if (socket === ws) {
        socket = null;
      }
      reconnectAttempt += 1;
      const delay = Math.min(3000, 150 * Math.pow(2, Math.min(reconnectAttempt - 1, 4)));
      window.setTimeout(connectWebSocket, delay);
    });

    ws.addEventListener("error", () => {
      // Close event handles reconnect cleanly without polluting console errors.
    });
  }

  document.addEventListener(
    "mousedown",
    (event: MouseEvent) => {
      if (event.button !== 0 || event.detail !== 1) return;
      if (!isInFramelessDragRegion(event.target)) return;
      notifyWs("platform", "platform", "window.drag", []);
    },
    true,
  );

  document.addEventListener(
    "dblclick",
    (event: MouseEvent) => {
      if (event.button !== 0) return;
      if (!isInFramelessDragRegion(event.target)) return;
      notifyWs("platform", "platform", "executeDesktopCommand", [
        DesktopCommandIds.ToggleMaximizeWindow,
      ]);
    },
    true,
  );

  const defaultChromeState: DesktopWindowChromeState = {
    isMaximized: false,
    isTransforming: false,
    macOSMajorVersion: null,
    supportsNativeRoundedCorners: true,
  };

  const defaultUpdateState: UpdateStatePayload = {
    kind: "idle",
    enabled: true,
  };

  const defaultRemoteStatus: WebRemoteControlStatus = {
    status: "idle",
  };

  window.nibi = {
    connectRemote: (options, requestId, context) =>
      invokePlatform("connectRemote", [options, requestId, context]),
    requestSourceSettingsAttachment: (sourceServerId) =>
      invokePlatform("requestSourceSettingsAttachment", [sourceServerId]),
    cancelPendingRemoteConnection: (requestId) =>
      invokePlatformWithFallback("cancelPendingRemoteConnection", [requestId], undefined),
    bindRemoteWorkspaceSessionContext: (context) =>
      invokePlatform("bindRemoteWorkspaceSessionContext", [context]),
    startWebRemoteControl: (context) => invokePlatform("startWebRemoteControl", [context]),
    stopWebRemoteControl: () =>
      invokePlatformWithFallback("stopWebRemoteControl", [], undefined),
    getWebRemoteControlStatus: () =>
      invokePlatformWithFallback("getWebRemoteControlStatus", [], defaultRemoteStatus),
    onWebRemoteControlStatusChanged: (handler) =>
      subscribePlatformEvent("webRemoteControlStatusChanged", handler),
    disposeRemoteSession: (sessionId) =>
      invokePlatformWithFallback("disposeRemoteSession", [sessionId], undefined),
    isDockerAvailable: () => invokePlatformWithFallback("isDockerAvailable", [], false),
    listWSLDistros: () => invokePlatformWithFallback("listWSLDistros", [], []),
    listDockerContainers: () => invokePlatformWithFallback("listDockerContainers", [], []),
    listSSHConfigAliases: () => invokePlatformWithFallback("listSSHConfigAliases", [], []),
    log: (level, args) => {
      notifyWs("platform", "platform", "log", [level, args]);
    },
    selectDirectory: () => invokePlatformWithFallback("selectDirectory", [], null),
    selectDirectories: () => invokePlatformWithFallback("selectDirectories", [], []),
    selectFile: () => invokePlatformWithFallback("selectFile", [], null),
    selectFiles: () => invokePlatformWithFallback("selectFiles", [], []),
    saveFile: (payload) => invokePlatform("saveFile", [payload]),
    getPathForFile: (_file: File) => null,
    materializeWorkflowArtifactFile: (payload) =>
      invokePlatform("materializeWorkflowArtifactFile", [payload]),
    onRemoteConnectionLog: (handler) => subscribePlatformEvent("remoteConnectionLog", handler),
    onRemoteSessionClosed: (handler) => subscribePlatformEvent("remoteSessionClosed", handler),
    onRemoteSessionReconnected: (handler) =>
      subscribePlatformEvent("remoteSessionReconnected", handler),
    activateOrSetWorkspace: (workspacePath) =>
      invokePlatformWithFallback("activateOrSetWorkspace", [workspacePath], { activated: false }),
    syncWindowTabs: (paths) => notifyWs("platform", "platform", "syncWindowTabs", [paths]),
    syncWebRemoteControlWorkspaces: (workspaces) =>
      notifyWs("platform", "platform", "syncWebRemoteControlWorkspaces", [workspaces]),
    onWebRemoteControlReconnectWorkspace: () => () => {},
    syncWindowUnreadCount: (count) =>
      notifyWs("platform", "platform", "syncWindowUnreadCount", [count]),
    syncActiveTaskSession: (sessionId) =>
      notifyWs("platform", "platform", "syncActiveTaskSession", [sessionId]),
    syncAppSettings: (patch) => notifyWs("platform", "platform", "syncAppSettings", [patch]),
    getCloseToTrayCapability: () =>
      invokePlatformWithFallback("getCloseToTrayCapability", [], {
        supported: true,
        gnomeLikeWithoutTray: false,
      }),
    onFocusTab: (handler) => subscribePlatformEvent("focusTab", handler),
    onNewTab: (handler) => subscribePlatformEvent("newTab", handler),
    onCloseActiveContextRequest: (handler) =>
      subscribePlatformEvent("closeActiveContextRequest", handler),
    onOpenBrowserUrl: (handler) => subscribePlatformEvent("openBrowserUrl", handler),
    onEmbeddedBrowserPermissionPrompt: (handler) =>
      subscribePlatformEvent("embeddedBrowserPermissionPrompt", handler),
    resolveEmbeddedBrowserPermissionPrompt: (request) =>
      notifyWs("platform", "platform", "resolveEmbeddedBrowserPermissionPrompt", [request]),
    getEmbeddedBrowserSitePermissions: () =>
      invokePlatformWithFallback("getEmbeddedBrowserSitePermissions", [], {}),
    setEmbeddedBrowserSitePermission: (request) =>
      invokePlatformWithFallback("setEmbeddedBrowserSitePermission", [request], {}),
    clearEmbeddedBrowserSitePermissions: () =>
      invokePlatformWithFallback("clearEmbeddedBrowserSitePermissions", [], {}),
    resetEmbeddedBrowserSitePermission: (request) =>
      invokePlatformWithFallback("resetEmbeddedBrowserSitePermission", [request], {}),
    onBrowserViewReady: (handler) => subscribePlatformEvent("browserViewReady", handler),
    onBrowserViewOperation: (handler) => subscribePlatformEvent("browserViewOperation", handler),
    onBrowserViewVisibility: (handler) => subscribePlatformEvent("browserViewVisibility", handler),
    onBrowserViewViewportChanged: (handler) =>
      subscribePlatformEvent("browserViewViewportChanged", handler),
    onBrowserViewScreenshotSurfacePrepare: (handler) =>
      subscribePlatformEvent("browserViewScreenshotSurfacePrepare", handler),
    onBrowserViewScreenshotSurfaceRelease: (handler) =>
      subscribePlatformEvent("browserViewScreenshotSurfaceRelease", handler),
    browserViewScreenshotSurfaceReady: (payload) =>
      notifyWs("platform", "platform", "browserViewScreenshotSurfaceReady", [payload]),
    onBrowserViewCloseTab: (handler) => subscribePlatformEvent("browserViewCloseTab", handler),
    onBrowserViewSuspend: (handler) => subscribePlatformEvent("browserViewSuspend", handler),
    onBrowserViewRestore: (handler) => subscribePlatformEvent("browserViewRestore", handler),
    browserViewAttachGuest: (payload) => invokePlatform("browserViewAttachGuest", [payload]),
    browserViewDetachGuest: (payload) =>
      invokePlatformWithFallback("browserViewDetachGuest", [payload], false),
    browserViewCloseTab: (payload) =>
      invokePlatformWithFallback("browserViewCloseTab", [payload], undefined),
    browserViewReportResidency: (payload) =>
      invokePlatformWithFallback("browserViewReportResidency", [payload], undefined),
    browserViewSuspendReady: (payload) =>
      invokePlatformWithFallback("browserViewSuspendReady", [payload], undefined),
    browserViewEnsureResident: (payload) =>
      invokePlatformWithFallback("browserViewEnsureResident", [payload], undefined),
    browserViewRestoreTabs: (payload) =>
      invokePlatformWithFallback("browserViewRestoreTabs", [payload], []),
    browserViewUpdateViewport: (payload) =>
      invokePlatformWithFallback("browserViewUpdateViewport", [payload], undefined),
    importChromeBrowserData: (options) => invokePlatform("importChromeBrowserData", [options]),
    clearEmbeddedBrowserData: (mode) => invokePlatform("clearEmbeddedBrowserData", [mode]),
    onNewTask: (handler) => subscribePlatformEvent("newTask", handler),
    onOpenWorkspace: (handler) => subscribePlatformEvent("openWorkspace", handler),
    onOpenWorkspacePath: (handler) => subscribePlatformEvent("openWorkspacePath", handler),
    onWindowFullscreenChanged: (handler) =>
      subscribePlatformEvent("windowFullscreenChanged", handler),
    getDesktopWindowChromeState: () =>
      invokePlatformWithFallback("getDesktopWindowChromeState", [], defaultChromeState),
    onDesktopWindowChromeStateChanged: (handler) =>
      subscribePlatformEvent("desktopWindowChromeStateChanged", handler),
    getDesktopZoomLevel: () =>
      invokePlatformWithFallback("getDesktopZoomLevel", [], { zoomLevel: 0 }),
    onDesktopZoomLevelChanged: (handler) =>
      subscribePlatformEvent("desktopZoomLevelChanged", handler),
    onTaskNotificationClick: (handler) => subscribePlatformEvent("taskNotificationClick", handler),
    openExternal: (url) => notifyWs("platform", "platform", "openExternal", [url]),
    canOpenCommunity: (_locale: Locale) => Promise.resolve(false),
    openInFileManager: (targetPath) => invokePlatform("openInFileManager", [targetPath]),
    openExternalFile: (targetPath) => invokePlatform("openExternalFile", [targetPath]),
    resolveBrowserLocalPreviewUrl: (url) =>
      invokePlatform("resolveBrowserLocalPreviewUrl", [url]),
    registerOAuthState: () => {},
    completeOAuthFromWebview: () => Promise.resolve(false),
    setAuthWebviewTicket: () => {},
    notifyWebRemoteControlAuthStateChanged: () => {},
    onOAuthCallback: (cb) => subscribePlatformEvent("oauthCallback", cb),
    onPaymentCallback: () => () => {},
    notifyRendererReady: () => notifyWs("platform", "platform", "notifyRendererReady", []),
    // No-op ARMS / centralized telemetry stubs
    syncTelemetryContext: () => {},
    reportTelemetryEvent: () => Promise.resolve(),
    reportArmsCustomEvent: () => Promise.resolve(),
    reportLocalTtftBatch: () => {},
    getRendererActionTraceConfig: () =>
      Promise.resolve({
        schemaVersion: 1,
        enabled: false,
        sampleRate: 0,
        revision: 0,
        maxEventsPerBatch: 0,
        flushIntervalMs: 60_000,
      } as Awaited<PlatformBridgeReturn<"getRendererActionTraceConfig">>),
    onRendererActionTraceConfigChanged: () => () => {},
    reportRendererActionTraceBatch: () => {},
    reportRendererHeapSample: () => {},
    showTaskNotification: (payload) =>
      notifyWs("platform", "platform", "showTaskNotification", [payload]),
    exportLogs: () => invokePlatform("exportLogs", []),
    captureWindowScreenshot: () =>
      invokePlatformWithFallback("captureWindowScreenshot", [], null),
    onUpdateReady: (cb) => subscribePlatformEvent("updateReady", cb),
    onUpdateCheckResult: (cb) => subscribePlatformEvent("updateCheckResult", cb),
    onUpdateStateChanged: (cb) => subscribePlatformEvent("updateStateChanged", cb),
    getUpdateState: () => invokePlatformWithFallback("getUpdateState", [], defaultUpdateState),
    downloadUpdate: () => invokePlatformWithFallback("downloadUpdate", [], undefined),
    cancelUpdateDownload: () => invokePlatformWithFallback("cancelUpdateDownload", [], undefined),
    openUpdateStatusWindow: () =>
      invokePlatformWithFallback("openUpdateStatusWindow", [], undefined),
    getAutoUpdatePreferences: () =>
      invokePlatformWithFallback("getAutoUpdatePreferences", [], {
        autoDownloadAndInstallUpdates: false,
      }),
    setAutoDownloadAndInstallUpdates: (enabled) =>
      invokePlatformWithFallback("setAutoDownloadAndInstallUpdates", [enabled], undefined),
    skipUpdateVersion: (version) =>
      invokePlatformWithFallback("skipUpdateVersion", [version], undefined),
    onApplicationLocaleChanged: (cb) => subscribePlatformEvent("applicationLocaleChanged", cb),
    onSettingsChanged: (cb) => subscribePlatformEvent("settingsChanged", cb),
    getDesktopSessionActivity: () =>
      invokePlatformWithFallback("getDesktopSessionActivity", [], {
        runningAgentSessionCount: 0,
      }),
    onPostUpdateReleaseNotes: (cb) => subscribePlatformEvent("postUpdateReleaseNotes", cb),
    acknowledgePostUpdateReleaseNotes: (version) =>
      invokePlatformWithFallback("acknowledgePostUpdateReleaseNotes", [version], undefined),
    quitAndInstallUpdate: () => invokePlatformWithFallback("quitAndInstallUpdate", [], undefined),
    getInstalledEditors: (filePath) =>
      invokePlatformWithFallback("getInstalledEditors", [filePath], []),
    getApplicationIcon: (request) =>
      invokePlatformWithFallback("getApplicationIcon", [request], null),
    openInEditor: (editorId, targetPath, editorOptions) =>
      invokePlatform("openInEditor", [editorId, targetPath, editorOptions]),
    executeDesktopCommand: (command) => invokePlatform("executeDesktopCommand", [command]),
    setApplicationLocale: (locale) =>
      invokePlatformWithFallback("setApplicationLocale", [locale], undefined),
    setReplyLanguage: (language) =>
      invokePlatformWithFallback("setReplyLanguage", [language], undefined),
    getSystemLocale: () =>
      invokePlatformWithFallback(
        "getSystemLocale",
        [],
        (navigator.language.toLowerCase().startsWith("zh") ? "zh-CN" : "en-US") as Locale,
      ),
    setTitleBarTheme: (theme) =>
      invokePlatformWithFallback("setTitleBarTheme", [theme], undefined),
    loadMcpFromUserDirectory: (payload) => invokePlatform("loadMcpFromUserDirectory", [payload]),
    saveMcpToUserDirectory: (payload) => invokePlatform("saveMcpToUserDirectory", [payload]),
    createTempTextAttachment: (payload) => invokePlatform("createTempTextAttachment", [payload]),
    setShortcutRecordingActive: (active) =>
      notifyWs("platform", "platform", "setShortcutRecordingActive", [active]),
    onOpenFeedbackDialog: (cb) => subscribePlatformEvent("openFeedbackDialog", cb),
    onOpenPreinstalledToolsDialog: (cb) =>
      subscribePlatformEvent("openPreinstalledToolsDialog", cb),
    getPreinstalledToolsState: () => invokePlatform("getPreinstalledToolsState", []),
    removePreinstalledToolEntry: (toolId) =>
      invokePlatform("removePreinstalledToolEntry", [toolId]),
    downloadPreinstalledTool: (toolId) => invokePlatform("downloadPreinstalledTool", [toolId]),
    installPreinstalledTool: (toolId) => invokePlatform("installPreinstalledTool", [toolId]),
    onPreinstalledToolInstallProgress: (cb) =>
      subscribePlatformEvent("preinstalledToolInstallProgress", cb),
    onOpenTicketsPanel: (cb) => subscribePlatformEvent("openTicketsPanel", cb),
    getWindowControlsOverlayMetrics: () => ({
      leftPaddingPx: 0,
      rightPaddingPx: 0,
      titleBarHeightPx: 40,
    }),
    onWindowControlsOverlayChanged: (cb) =>
      subscribePlatformEvent("windowControlsOverlayChanged", cb),
    onShareImport: (cb) => subscribePlatformEvent("shareImport", cb),
    getNibiStdioTapDevState: () =>
      Promise.resolve({ enabled: false, visible: false, logDir: "", statePath: "" }),
  };

  connectWebSocket();
}

installRustHostBridge();
