import { nativeImage, webContents } from "electron";
import type {
  BrowserCommand,
  BrowserCommandResult,
  BrowserViewExportPageFormat,
  BrowserViewExportPageResult,
  BrowserViewportSize,
  CaptureBrowserGuestPageResult,
} from "@nibi/shared";
import { executeBrowserCommandOnView } from "../browserCommandExecutor.js";
import type { ControlledView } from "../browserCommandTypes.js";
import type { BrowserScreenshotSurfaceLease } from "../browserScreenshotSurfaceCoordinator.js";
import {
  startBrowserScreenshotTransparentWindowBootstrap,
  TRANSPARENT_WINDOW_PRESENTATION_GRACE_MS,
  type TransparentWindowBootstrap,
} from "../browserTransparentWindowBootstrap.js";
import {
  buildViewportMetricsOverride,
  readScreenshotSurfaceInvalidation,
  waitForDelay,
} from "./helpers.js";
import {
  BrowserPageExportTimeoutError,
  DEFAULT_PAGE_EXPORT_TIMEOUT_MS,
  HIDDEN_WINDOW_CAPTURE_DEADLINE_MS,
  MAX_BROWSER_ELEMENT_CAPTURE_BYTES,
  MAX_BROWSER_PAGE_EXPORT_BYTES,
  type BrowserGuestExecutionContext,
  type BrowserGuestState,
  type GuestWebContents,
  type InFlightScreenshot,
  type InternalExecutionContext,
  type ManagedTab,
  type RunningRequest,
} from "./types.js";

export interface PageExportAndCaptureOps {
  exportPage(payload: {
    tabId: string;
    webContentsId: number;
    format: BrowserViewExportPageFormat;
    windowId: number;
    senderWebContentsId: number;
  }): Promise<BrowserViewExportPageResult>;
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
  }): Promise<CaptureBrowserGuestPageResult>;
  isInFlightScreenshotAlive(tracked: InFlightScreenshot): boolean;
  executeScreenshotWithPreparedSurface(
    context: InternalExecutionContext,
    tab: ManagedTab,
    guest: GuestWebContents,
    command: BrowserCommand,
    running: RunningRequest,
    startedAt: number,
    assertCurrentGuest: () => void,
    sendCdpCommand: ControlledView["cdp"]["send"],
  ): Promise<BrowserCommandResult>;
}

type AuthorizedGuestResult =
  | { ok: true; tab: ManagedTab; guest: GuestWebContents }
  | {
      ok: false;
      error:
        | "tab_not_found"
        | "not_owner"
        | "guest_unavailable"
        | "not_webview"
        | "sender_mismatch"
        | "tab_suspended"
        | "tab_loading";
    };

export function createPageExportAndCaptureOps(
  state: BrowserGuestState,
  deps: {
    getTabOwnerByWebContentsId: (
      webContentsId: number,
    ) => (BrowserGuestExecutionContext & { tabId: string }) | null;
    readTabViewport: (tab: ManagedTab) => Promise<BrowserViewportSize>;
    enqueueViewportMutation: (tab: ManagedTab, mutation: () => Promise<void>) => Promise<void>;
    sendGuestCdpCommand: (
      tab: ManagedTab,
      guest: GuestWebContents,
      method: string,
      params?: unknown,
      sessionId?: string,
      assertCurrentGuest?: () => void,
    ) => Promise<unknown>;
    ensureGuestCdpAttached: (tab: ManagedTab, guest: GuestWebContents) => Promise<void>;
    toControlledView: (
      guest: GuestWebContents,
      normalizeScreenshotToCssPixels: boolean | undefined,
      captureViewportScreenshot: ControlledView["captureViewportScreenshot"] | undefined,
      assertCurrentGuest: () => void,
      sendCdpCommand: ControlledView["cdp"]["send"],
    ) => ControlledView;
  },
): PageExportAndCaptureOps {
  function authorizeGuestCaptureTarget(payload: {
    tabId: string;
    webContentsId: number;
    windowId: number;
    senderWebContentsId: number;
  }): AuthorizedGuestResult {
    const tab = state.tabs.get(payload.tabId);
    if (!tab || tab.lifecycle === "closed") return { ok: false, error: "tab_not_found" };
    if (tab.owner.windowId !== payload.windowId) return { ok: false, error: "not_owner" };

    // fromId 接受进程内任意 WebContents id；IAB 只允许真实 <webview> guest fail closed。
    const target = webContents.fromId(payload.webContentsId) as GuestWebContents | undefined;
    if (!target || target.isDestroyed()) return { ok: false, error: "guest_unavailable" };
    if (target.getType() !== "webview") return { ok: false, error: "not_webview" };

    const owner = deps.getTabOwnerByWebContentsId(payload.webContentsId);
    if (!owner || owner.tabId !== payload.tabId || owner.windowId !== payload.windowId) {
      return { ok: false, error: "not_owner" };
    }
    const guest = tab.guest;
    if (!guest || guest.id !== payload.webContentsId || guest.isDestroyed()) {
      return { ok: false, error: "guest_unavailable" };
    }
    if (guest.hostWebContents?.id !== payload.senderWebContentsId) {
      return { ok: false, error: "sender_mismatch" };
    }

    const residency = state.residencyCoordinator.get(tab.tabId);
    if (
      residency?.residency === "suspended" ||
      residency?.residency === "suspend-pending" ||
      residency?.residency === "restoring"
    ) {
      return { ok: false, error: "tab_suspended" };
    }
    if (tab.loading || residency?.loading === true) {
      return { ok: false, error: "tab_loading" };
    }
    return { ok: true, tab, guest };
  }

  async function withPageExportTimeout<T>(operation: Promise<T>, timeoutMs: number): Promise<T> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => reject(new BrowserPageExportTimeoutError()), timeoutMs);
    });
    // Electron 的 capturePage/printToPDF 无法取消；超时后消费底层迟到 rejection。
    void operation.catch(() => undefined);
    try {
      return await Promise.race([operation, timeout]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
  }

  async function captureGuestPng(guest: GuestWebContents): Promise<Buffer> {
    const image = await guest.capturePage();
    return image.toPNG();
  }

  /**
   * 用户导出：只允许导出当前 sender renderer 自己窗口托管的 guest。
   *
   * renderer 只能提供 tab key/webContentsId/format；sender window、guest 类型、
   * hostWebContents 归属和 tab owner 全部以 main 侧登记为准，绝不接受 raw CDP。
   */
  async function exportPage(payload: {
    tabId: string;
    webContentsId: number;
    format: BrowserViewExportPageFormat;
    windowId: number;
    senderWebContentsId: number;
  }): Promise<BrowserViewExportPageResult> {
    if (payload.format !== "png" && payload.format !== "pdf") {
      return { success: false, error: "invalid_format" };
    }
    const auth = authorizeGuestCaptureTarget(payload);
    if (!auth.ok) return { success: false, error: auth.error };
    if (state.pageExportsInFlight.has(payload.webContentsId)) {
      return { success: false, error: "export_in_progress" };
    }

    state.pageExportsInFlight.add(payload.webContentsId);
    try {
      const timeoutMs =
        state.residencyOptions.pageExportTimeoutMs ?? DEFAULT_PAGE_EXPORT_TIMEOUT_MS;
      const operation =
        payload.format === "png"
          ? captureGuestPng(auth.guest)
          : auth.guest.printToPDF({ printBackground: true, preferCSSPageSize: true });
      const buffer = await withPageExportTimeout(operation, timeoutMs);
      if (!buffer || typeof buffer.byteLength !== "number" || buffer.byteLength === 0) {
        return { success: false, error: "empty_export" };
      }
      const maxBytes = state.residencyOptions.pageExportMaxBytes ?? MAX_BROWSER_PAGE_EXPORT_BYTES;
      if (buffer.byteLength > maxBytes) {
        return { success: false, error: "export_too_large" };
      }
      // Buffer 可能是池化视图，切出独立 ArrayBuffer 再走 structured clone。
      return { success: true, data: Uint8Array.from(buffer).buffer };
    } catch (error) {
      return {
        success: false,
        error: error instanceof BrowserPageExportTimeoutError ? "export_timeout" : "export_failed",
      };
    } finally {
      state.pageExportsInFlight.delete(payload.webContentsId);
    }
  }

  /**
   * 设计模式元素截图：按 CSS 视口 rect 截取受控 guest 的一块 PNG。
   * 与 exportPage 使用同一套 sender / window / tab owner / webview 归属校验；clip 只接受有限正数，
   * 实际图像按「帧尺寸 / CSS 视口」比例换算并裁到图像边界内，输出字节有上限。
   */
  async function capturePage(payload: {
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
    const auth = authorizeGuestCaptureTarget(payload);
    if (!auth.ok) return { success: false, error: auth.error };
    if (state.elementCapturesInFlight.has(payload.webContentsId)) {
      return { success: false, error: "capture_in_progress" };
    }

    state.elementCapturesInFlight.add(payload.webContentsId);
    const timeoutMs = state.residencyOptions.pageExportTimeoutMs ?? DEFAULT_PAGE_EXPORT_TIMEOUT_MS;
    // Bugfix（对齐上游 BU-E2E-027）：capturePage 无法取消，超时只结束这次等待。
    // 底层取帧结束前继续占住这个 guest（否则第二次 capturePage 会叠加）；永不结束时从发起算起
    // 2× deadline 强制释放，避免该 guard 永久泄漏。
    let released = false;
    let timedOut = false;
    let forceTimer: ReturnType<typeof setTimeout> | undefined;
    const release = (): void => {
      if (released) return;
      released = true;
      if (forceTimer !== undefined) clearTimeout(forceTimer);
      state.elementCapturesInFlight.delete(payload.webContentsId);
    };
    forceTimer = setTimeout(release, timeoutMs * 2);
    forceTimer.unref?.();
    const capture = auth.guest.capturePage();
    void capture.then(release, release);
    try {
      const image = await withPageExportTimeout(capture, timeoutMs);
      const full = nativeImage.createFromBuffer(image.toPNG());
      let output = full;
      if (payload.clip) {
        const size = full.getSize();
        const scaleX = size.width / payload.clip.viewportWidth;
        const scaleY = size.height / payload.clip.viewportHeight;
        if (!(scaleX > 0) || !(scaleY > 0)) {
          return { success: false, error: "empty_capture" };
        }
        const clamp = (value: number, min: number, max: number) =>
          Math.max(min, Math.min(max, Math.round(value)));
        const left = clamp(payload.clip.x * scaleX, 0, Math.max(0, size.width - 1));
        const top = clamp(payload.clip.y * scaleY, 0, Math.max(0, size.height - 1));
        const right = clamp((payload.clip.x + payload.clip.width) * scaleX, left + 1, size.width);
        const bottom = clamp((payload.clip.y + payload.clip.height) * scaleY, top + 1, size.height);
        output = full.crop({ x: left, y: top, width: right - left, height: bottom - top });
      }
      const bytes = output.toPNG();
      if (!bytes || bytes.byteLength === 0) return { success: false, error: "empty_capture" };
      if (bytes.byteLength > MAX_BROWSER_ELEMENT_CAPTURE_BYTES) {
        return { success: false, error: "capture_too_large" };
      }
      return { success: true, data: Uint8Array.from(bytes).buffer };
    } catch (error) {
      timedOut = error instanceof BrowserPageExportTimeoutError;
      return { success: false, error: timedOut ? "capture_timeout" : "capture_failed" };
    } finally {
      // 超时后底层取帧可能还在跑：由 release（结算 / 强制上限）释放，不能在这里提前放开。
      if (!timedOut) release();
    }
  }

  function releaseAbandonedBackendCapture(tabId: string): void {
    const count = state.abandonedScreenshotCaptures.get(tabId);
    if (count === undefined) return;
    if (count <= 1) state.abandonedScreenshotCaptures.delete(tabId);
    else state.abandonedScreenshotCaptures.set(tabId, count - 1);
  }

  /** 记一笔“已放弃等待但底层仍在执行”的 capture；真实落定后名额自动回收。 */
  function abandonBackendCapture(tabId: string, execution: Promise<BrowserCommandResult>): void {
    state.abandonedScreenshotCaptures.set(
      tabId,
      (state.abandonedScreenshotCaptures.get(tabId) ?? 0) + 1,
    );
    execution.then(
      () => releaseAbandonedBackendCapture(tabId),
      () => releaseAbandonedBackendCapture(tabId),
    );
  }

  /** 窗口隐藏时为整幅 capture 建立一次性透明 presentation；窗口可见或能力未注入时为 no-op。 */
  function startHiddenWindowCapturePresentation(
    context: InternalExecutionContext,
    guest: GuestWebContents,
  ): TransparentWindowBootstrap | undefined {
    if (!state.resolveOwnerWindow) return undefined;
    const win = state.resolveOwnerWindow(context.windowId);
    if (!win) return undefined;
    return (
      startBrowserScreenshotTransparentWindowBootstrap({
        win,
        enabled: true,
        windowId: context.windowId,
        webContentsId: guest.id,
        requestId: context.requestId,
        hideTaskbarDuringBootstrap: process.platform === "win32",
        log: state.log,
      }) || undefined
    );
  }

  /**
   * capture 结算的统一出口：execution、请求 abort、可选的有界 deadline 三者先到先结算。
   * 隐藏窗口等帧、上游 30s cancelRequest 等场景下 execution 可能永不落定；不等它，
   * 保证 viewport mutation 队列和 in-flight 槽位随请求一起释放。abort/deadline 先胜时
   * 底层 CDP command 仍在 Chromium 内 pending，计入 abandonedScreenshotCaptures 硬上限。
   */
  async function settleScreenshotCapture(
    execution: Promise<BrowserCommandResult>,
    signal: AbortSignal,
    context: InternalExecutionContext,
    startedAt: number,
    tabId: string,
    deadlineMs?: number,
  ): Promise<BrowserCommandResult> {
    return await new Promise<BrowserCommandResult>((resolve) => {
      let settled = false;
      const finish = (result: BrowserCommandResult): boolean => {
        if (settled) return false;
        settled = true;
        if (timer !== undefined) clearTimeout(timer);
        signal.removeEventListener("abort", onAbort);
        resolve(result);
        return true;
      };
      const onAbort = () => {
        if (
          finish({
            ok: false,
            error: {
              code: "cancelled",
              message: "browser screenshot capture cancelled",
              sideEffect: "none",
            },
            elapsedMs: Date.now() - startedAt,
          })
        ) {
          abandonBackendCapture(tabId, execution);
        }
      };
      const timer =
        deadlineMs !== undefined
          ? setTimeout(() => {
              state.log?.(
                `[browser-use] hidden window capture deadline exceeded requestId=${context.requestId} windowId=${context.windowId} deadlineMs=${deadlineMs}`,
              );
              if (
                finish({
                  ok: false,
                  error: {
                    code: "timeout",
                    message: `browser screenshot capture timed out after ${deadlineMs}ms while the window was hidden`,
                    sideEffect: "none",
                  },
                  elapsedMs: Date.now() - startedAt,
                })
              ) {
                abandonBackendCapture(tabId, execution);
              }
            }, deadlineMs)
          : undefined;
      signal.addEventListener("abort", onAbort, { once: true });
      if (signal.aborted) {
        onAbort();
        return;
      }
      execution.then(finish, (error: unknown) =>
        finish({
          ok: false,
          error: {
            code: "execution_error",
            message: error instanceof Error ? error.message : String(error),
          },
          elapsedMs: Date.now() - startedAt,
        }),
      );
    });
  }

  /**
   * renderer 的 logical viewport ready 只能证明 CSS 坐标系正确；Windows 负缩放
   * 下 Fit 预览仍可能只有 800×450 raster，CDP 会把它平铺为 1280×720。main 直接读取
   * 已合成的 guest surface，再归一化到逻辑 viewport；这不走曾触发 V8 FATAL 的 renderer
   * `<webview>.capturePage()` 调用，也不改变页面布局、DPR 或交互态 metrics。
   */
  async function executeScreenshotWithPreparedSurface(
    context: InternalExecutionContext,
    tab: ManagedTab,
    guest: GuestWebContents,
    command: BrowserCommand,
    running: RunningRequest,
    startedAt: number,
    assertCurrentGuest: () => void,
    sendCdpCommand: ControlledView["cdp"]["send"],
  ): Promise<BrowserCommandResult> {
    let lease: BrowserScreenshotSurfaceLease | undefined;
    try {
      const screenshotSurfaceCoordinator = state.screenshotSurfaceCoordinator;
      if (!screenshotSurfaceCoordinator) {
        throw new Error("browser screenshot surface coordinator is unavailable");
      }
      const viewport = await deps.readTabViewport(tab);
      let result: BrowserCommandResult | undefined;

      // 不能先 acquire activity、再排队 viewport mutation：前序 resize/CDP 卡住时，
      // owner + guest 会在队列外背靠背 capture，最长烧满 35s。surface 准备必须在轮到本次
      // viewport 临界区之后才开始，确保 activity 只覆盖真实 prepare + raster 生命周期。
      await deps.enqueueViewportMutation(tab, async () => {
        lease = await screenshotSurfaceCoordinator.prepare({
          requestId: context.requestId,
          windowId: context.windowId,
          workspaceKey: context.workspaceKey,
          sessionId: context.sessionId,
          browserId: context.browserId,
          browserGeneration: context.browserGeneration,
          tabId: tab.tabId,
          webContentsId: guest.id,
          viewport,
          // 自然 viewport 未安装 metrics；不能让 renderer 的临时 Fit 扩张 guest 布局并触发网页重排。
          viewportMode:
            tab.viewportOverride || tab.backgroundViewportFallback ? "emulated" : "natural",
          signal: running.controller.signal,
        });
        if (
          running.controller.signal.aborted ||
          tab.guest !== guest ||
          guest.isDestroyed() ||
          lease.webContentsId !== guest.id
        ) {
          throw new Error("browser guest changed while preparing screenshot surface");
        }
        const invalidationError = readScreenshotSurfaceInvalidation(lease.invalidated);
        if (invalidationError) throw invalidationError;
        // 普通 fallback 也使用临时 responsive surface；idle detach 后先在同一 mutation 内重装 metrics。
        if (
          tab.backgroundViewportFallback &&
          (!guest.debugger.isAttached() || tab.guestCdpRestoreFlight)
        ) {
          await deps.sendGuestCdpCommand(
            tab,
            guest,
            "Emulation.setDeviceMetricsOverride",
            buildViewportMetricsOverride(tab.backgroundViewportFallback),
          );
        }
        const normalizedScreenshot = Boolean(
          tab.viewportOverride || tab.backgroundViewportFallback,
        );
        // Windows 125% 显示缩放 + Desktop 110% 时，renderer 即使上报
        // surfaceScale=1，CDP 仍会把较小的 native raster 周期平铺成目标尺寸。
        // Desktop 放大时的 viewport 截图也读取实际 surface，再统一归一为 CSS px。
        const captureViewportScreenshot =
          normalizedScreenshot &&
          (lease.surfaceScale < 0.999 || (guest.hostWebContents?.getZoomFactor() ?? 1) > 1)
            ? async (): Promise<string | undefined> => {
                if (!state.resizeScreenshotToCssPixels) {
                  throw new Error("browser screenshot CSS pixel normalizer is unavailable");
                }
                const surface = await guest.capturePage();
                const surfacePng = surface.toPNG();
                if (surfacePng.byteLength === 0) return undefined;
                return state.resizeScreenshotToCssPixels(surfacePng.toString("base64"), viewport);
              }
            : undefined;
        running.dispatched = true;
        // owner 窗口隐藏（关闭到托盘）后 Windows 合成器不再为 guest 合成任何
        // 帧；prepare 阶段的透明 bootstrap 又在 renderer ready 时提前释放，整幅 capture
        // 只能等用户重新打开窗口才拿得到帧（日志里仅在 tray-show 后约 140ms
        // 完成，其余全部 30s watchdog 判死）。capture 生命周期内临时持有透明 presentation
        // （showInactive + opacity 0，用户不可见）主动要帧；同时 capture 结算必须竞速
        // abort/有界 deadline——悬空的 execution 会把 viewport mutation 队列和 in-flight
        // 槽位一起拖死，mutation 绝不能比请求本身活得更久。
        const capturePresentation = startHiddenWindowCapturePresentation(context, guest);
        try {
          // 与 activity pump 同一约束：showInactive 后 Viz surface 建立前同 turn 读回会抛
          // UnknownVizError。先等统一的有界 presentation grace 再发起 capture——归一化
          // 路径（后台 tab）的 guest.capturePage() 对此同样敏感。
          if (
            capturePresentation &&
            !(await waitForDelay(
              TRANSPARENT_WINDOW_PRESENTATION_GRACE_MS,
              running.controller.signal,
            ))
          ) {
            throw new Error("browser screenshot capture cancelled during presentation grace");
          }
          // native capture 不经过 sendCdpCommand，也必须等待 idle detach 后的 metrics 恢复。
          if (!guest.debugger.isAttached() || tab.guestCdpRestoreFlight) {
            await deps.ensureGuestCdpAttached(tab, guest);
          }
          const captureExecution = executeBrowserCommandOnView(
            deps.toControlledView(
              guest,
              normalizedScreenshot,
              captureViewportScreenshot,
              assertCurrentGuest,
              sendCdpCommand,
            ),
            command,
            { signal: running.controller.signal },
          );
          result = await settleScreenshotCapture(
            captureExecution,
            running.controller.signal,
            context,
            startedAt,
            tab.tabId,
            capturePresentation ? HIDDEN_WINDOW_CAPTURE_DEADLINE_MS : undefined,
          );
        } finally {
          capturePresentation?.release();
        }
        const lateInvalidationError = readScreenshotSurfaceInvalidation(lease.invalidated);
        if (lateInvalidationError) throw lateInvalidationError;
      });
      if (!result) throw new Error("browser screenshot did not produce a result");
      return result;
    } catch (error) {
      const cancelled = running.controller.signal.aborted;
      return {
        ok: false,
        error: {
          code: cancelled ? "cancelled" : "backend_unavailable",
          message: cancelled
            ? "browser screenshot surface preparation cancelled"
            : error instanceof Error
              ? error.message
              : String(error),
          sideEffect: "none",
        },
        elapsedMs: Date.now() - startedAt,
      };
    } finally {
      lease?.release();
    }
  }

  /**
   * 挂起截图是否仍存活：对应命令还在执行中（runningRequests 里有未 abort 的条目）。
   * 条目已消失说明命令早已返回（典型为 30s watchdog 判死）而 execution 悬空——死槽位。
   */
  function isInFlightScreenshotAlive(tracked: InFlightScreenshot): boolean {
    const running = state.runningRequests.get(tracked.requestId);
    return running !== undefined && !running.controller.signal.aborted;
  }

  return {
    exportPage,
    capturePage,
    isInFlightScreenshotAlive,
    executeScreenshotWithPreparedSurface,
  };
}
