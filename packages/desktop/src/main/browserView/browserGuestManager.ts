import type {
  BrowserCommand,
  BrowserCommandResult,
  BrowserGuestAttachResult,
  BrowserViewCloseTabRequest,
  BrowserViewExportPageFormat,
  BrowserViewExportPageResult,
  BrowserViewResidencyReportPayload,
  BrowserViewRestoredTabShell,
  BrowserViewportSize,
  CaptureBrowserGuestPageResult,
} from "@nibi/shared";
import type { ControlledView } from "./browserCommandTypes.js";
import type { BrowserScreenshotSurfaceCoordinator } from "./browserScreenshotSurfaceCoordinator.js";
import type { BrowserTabResidencyCoordinator } from "./browserTabResidencyCoordinator.js";
import type { BrowserWindowForTransparentBootstrap } from "./browserTransparentWindowBootstrap.js";
import {
  createBrowserGuestRuntime,
  DEFAULT_ATTACH_TIMEOUT_MS,
  DEFAULT_GUEST_CDP_IDLE_RELEASE_MS,
  sanitizeBrowserMetaUrl,
  type BrowserGuestExecutionContext,
  type BrowserGuestManagerResidencyOptions,
  type BrowserGuestRuntime,
} from "./guest/index.js";

export type { BrowserGuestExecutionContext, BrowserGuestManagerResidencyOptions };
export { sanitizeBrowserMetaUrl };

/**
 * IAB guest registry 门面：对外保持稳定方法签名，内部状态机委托给 `./guest/` 协作模块。
 */
export class BrowserGuestManager {
  private readonly runtime: BrowserGuestRuntime;

  private get residencyCoordinator(): BrowserTabResidencyCoordinator {
    return this.runtime.residencyCoordinator;
  }

  constructor(
    log?: (msg: string) => void,
    attachTimeoutMs: number = DEFAULT_ATTACH_TIMEOUT_MS,
    onCloseTabRequested?: (tabId: string, owner?: BrowserGuestExecutionContext) => void,
    onOpenTabRequested?: (tabId: string, owner: BrowserGuestExecutionContext) => void,
    onVisibilityChanged?: (
      visible: boolean,
      owner: BrowserGuestExecutionContext,
      tabId?: string,
    ) => void,
    onViewportChanged?: (
      viewport: BrowserViewportSize | null,
      owner: BrowserGuestExecutionContext,
      tabId: string,
    ) => void,
    // 第七位已被 screenshot CSS 像素归一化使用；新门禁依赖只能追加，避免打破已有 main/test 调用。
    resizeScreenshotToCssPixels?: ControlledView["resizeScreenshotToCssPixels"],
    screenshotSurfaceCoordinator?: BrowserScreenshotSurfaceCoordinator,
    residencyOptions: BrowserGuestManagerResidencyOptions = {},
    // 隐藏窗口截图的透明 presentation 依赖 owner BrowserWindow；测试注入替身，生产由
    // index.ts 接 BrowserWindow.fromId。不注入时该能力整体禁用，行为与旧版一致。
    resolveOwnerWindow?: (windowId: number) => BrowserWindowForTransparentBootstrap | null,
    // CDP 命令流空闲多久后主动释放（detach）。guest renderer 被
    // Chromium 杀且 render-process-gone 未送达 main 时，destroyed 直达 + CDP attached 即
    // 主进程 UAF；turn 内命令间隙（0.4~9s）是实测崩溃窗口，命令级 idle 释放将其收窄。
    cdpIdleReleaseMs: number = DEFAULT_GUEST_CDP_IDLE_RELEASE_MS,
  ) {
    this.runtime = createBrowserGuestRuntime({
      log,
      attachTimeoutMs,
      onCloseTabRequested,
      onOpenTabRequested,
      onVisibilityChanged,
      onViewportChanged,
      resizeScreenshotToCssPixels,
      screenshotSurfaceCoordinator,
      residencyOptions,
      resolveOwnerWindow,
      cdpIdleReleaseMs,
    });
  }

  listGuestWebContentsIds(): number[] {
    return this.runtime.listGuestWebContentsIds();
  }

  attachGuest(
    tabId: string,
    webContentsId: number,
    options?: {
      active?: boolean;
      windowId?: number;
      workspaceKey?: string;
      remoteSessionId?: string;
      sessionId?: string;
      residencyGeneration?: number;
    },
  ): BrowserGuestAttachResult {
    return this.runtime.attachGuest(tabId, webContentsId, options);
  }

  updateViewportFromRenderer(
    tabId: string,
    viewport: BrowserViewportSize | null,
    windowId: number,
  ): Promise<void> {
    return this.runtime.updateViewportFromRenderer(tabId, viewport, windowId);
  }

  getTabOwner(tabId: string): BrowserGuestExecutionContext | null {
    return this.runtime.getTabOwner(tabId);
  }

  getTabOwnerByWebContentsId(
    webContentsId: number,
  ): (BrowserGuestExecutionContext & { tabId: string }) | null {
    return this.runtime.getTabOwnerByWebContentsId(webContentsId);
  }

  exportPage(payload: {
    tabId: string;
    webContentsId: number;
    format: BrowserViewExportPageFormat;
    windowId: number;
    senderWebContentsId: number;
  }): Promise<BrowserViewExportPageResult> {
    return this.runtime.exportPage(payload);
  }

  capturePage(payload: {
    tabId: string;
    webContentsId: number;
    clip?: {
      x: number;
      y: number;
      width: number;
      height: number;
      viewportWidth: number;
      viewportHeight: number;
    };
    windowId: number;
    senderWebContentsId: number;
  }): Promise<CaptureBrowserGuestPageResult> {
    return this.runtime.capturePage(payload);
  }

  reportResidency(
    payload: BrowserViewResidencyReportPayload & { windowId: number },
  ): Promise<void> {
    return this.runtime.reportResidency(payload);
  }

  acknowledgeSuspend(payload: { tabId: string; generation: number; windowId: number }): void {
    this.runtime.acknowledgeSuspend(payload);
  }

  closeTabFromRenderer(payload: BrowserViewCloseTabRequest & { windowId: number }): Promise<void> {
    return this.runtime.closeTabFromRenderer(payload);
  }

  whenRecoveryIdle(): Promise<void> {
    return this.runtime.whenRecoveryIdle();
  }

  ensureResidentFromRenderer(
    payload: BrowserViewCloseTabRequest & { windowId: number },
  ): Promise<void> {
    return this.runtime.ensureResidentFromRenderer(payload);
  }

  restoreTabs(payload: {
    windowId: number;
    workspaceKey: string;
    remoteSessionId?: string;
    sessionId?: string;
  }): Promise<BrowserViewRestoredTabShell[]> {
    return this.runtime.restoreTabs(payload);
  }

  execute(
    contextOrKey: BrowserGuestExecutionContext | string,
    command: BrowserCommand,
    signal?: AbortSignal,
  ): Promise<BrowserCommandResult> {
    return this.runtime.execute(contextOrKey, command, signal);
  }

  endTurn(context: BrowserGuestExecutionContext, turnId?: string): void {
    this.runtime.endTurn(context, turnId);
  }

  closeSession(context: BrowserGuestExecutionContext): void {
    this.runtime.closeSession(context);
  }

  closeWindow(windowId: number): void {
    this.runtime.closeWindow(windowId);
  }

  detach(key: string): void {
    this.runtime.detach(key);
  }

  detachGuestBeforeReplacement(
    tabId: string,
    webContentsId: number,
    windowId: number,
  ): Promise<boolean> {
    return this.runtime.detachGuestBeforeReplacement(tabId, webContentsId, windowId);
  }

  /** 内存诊断计数器；只读 size。 */
  collectMemoryDiagnostics(): Record<string, number> {
    return this.runtime.collectMemoryDiagnostics();
  }

  hasGuest(key: string): boolean {
    return this.runtime.hasGuest(key);
  }

  disposeAll(): void {
    this.runtime.disposeAll();
  }
}
