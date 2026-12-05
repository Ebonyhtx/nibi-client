import { randomUUID } from "node:crypto";
import type { BrowserDialog, BrowserViewportSize } from "@nibi/shared";
import type { ControlledView } from "../browserCommandTypes.js";
import {
  assertViewportOverride,
  buildViewportMetricsOverride,
  emitBrowserWarn,
  isBrowserViewportSize,
  normalizeDialogType,
  safeBool,
  safeStr,
} from "./helpers.js";
import {
  DEFAULT_GUEST_CDP_TEARDOWN_TIMEOUT_MS,
  type BrowserGuestState,
  type DownloadRecord,
  type DownloadWaiter,
  type GuestWebContents,
  type ManagedTab,
} from "./types.js";

export interface CdpAndViewportOps {
  setupCdpCrashGuard(tab: ManagedTab, guest: GuestWebContents): void;
  setupDialogTracking(tab: ManagedTab, guest: GuestWebContents): void;
  applyViewportOverride(tab: ManagedTab): void;
  setTabViewport(tab: ManagedTab, viewport: BrowserViewportSize): Promise<void>;
  resetTabViewport(tab: ManagedTab): Promise<void>;
  applyBackgroundViewportFallback(tab: ManagedTab, viewport: BrowserViewportSize): Promise<void>;
  maybeRestoreBackgroundViewport(tab: ManagedTab): void;
  enqueueViewportMutation(tab: ManagedTab, mutation: () => Promise<void>): Promise<void>;
  setupDownloadTracking(tab: ManagedTab, guest: GuestWebContents): void;
  waitForDownload(tabId: string, timeoutMs: number, signal: AbortSignal): Promise<string | null>;
  finishDownloadWaiter(tabId: string, waiter: DownloadWaiter, downloadId: string | null): void;
  ensureGuestCdpAttached(tab: ManagedTab, guest: GuestWebContents): Promise<void>;
  sendGuestCdpCommand(
    tab: ManagedTab,
    guest: GuestWebContents,
    method: string,
    params?: unknown,
    sessionId?: string,
    assertCurrentGuest?: () => void,
  ): Promise<unknown>;
  releaseGuestCdpAfterIdle(tab: ManagedTab, reason: string): void;
  scheduleGuestCdpIdleRelease(tab: ManagedTab): void;
  clearGuestCdpIdleRelease(tab: ManagedTab): void;
  waitForGuestCdpIdle(tab: ManagedTab, timeoutMs: number): Promise<boolean>;
  toControlledView(
    guest: GuestWebContents,
    normalizeScreenshotToCssPixels: boolean | undefined,
    captureViewportScreenshot: ControlledView["captureViewportScreenshot"] | undefined,
    assertCurrentGuest: () => void,
    sendCdpCommand: ControlledView["cdp"]["send"],
  ): ControlledView;
}

export function createCdpAndViewportOps(
  state: BrowserGuestState,
  deps: { refreshRuntimeProtection: (tabId: string) => void },
): CdpAndViewportOps {
  /**
   * guest renderer 崩溃/被杀时立即断开 CDP。
   *
   * 崩溃链条（主进程 UAF，minidump 落在 DevToolsSession::DispatchProtocolNotification，
   * client_ 的 vptr 为 0）：
   *   Chromium 在内存压力下杀掉 guest renderer
   *     → render-process-gone：WebContents 仍存活，CDP 仍 attached
   *     → renderer 侧递增 webviewGeneration，React 卸载旧 <webview>
   *     → 旧 WebContents 此刻才销毁，api::Debugger 走隐式析构
   *     → DevToolsSession 仍持 client_ 派发在途通知 → UAF → 主进程崩溃 → 整个 app 退出
   *
   * 实测（Electron 41.0.3 / forcefullyCrashRenderer，带毫秒时间戳的对照实验）：
   *   - render-process-gone 时 isDestroyed()=false、isCrashed()=true、isAttached()=true，
   *     detach() 成功且随后 isAttached()=false；
   *   - destroyed 时 isCrashed()/isAttached() 全抛 "Object has been destroyed"，
   *     那里已经不可能 detach —— 所以 destroyed 兜底修不了这个 UAF；
   *   - 崩溃后若不卸载 <webview>，WebContents 无限期停在 crashed 态（10s destroyed 未到）；
   *     一旦 renderer 卸载 <webview>，destroyed 在 ~5ms 内到达。即销毁时机由 renderer 决定，
   *     native detach 的安全窗口只存在于 WebContents 销毁之前。
   * main 的 render-process-gone 是第一道守卫；renderer 重建前的显式 detach ACK 是第二道屏障，
   * 用来覆盖 main 事件未到达的现场。两者都不改变销毁时机，只保证销毁时 CDP 已经断开。
   */
  function setupCdpCrashGuard(tab: ManagedTab, guest: GuestWebContents): void {
    tab.crashGuardCleanup?.();
    if (!guest.on || !guest.removeListener) return;
    const tabId = tab.tabId;
    const onRenderProcessGone = (...args: unknown[]): void => {
      const reason = safeStr(
        () => String((args[1] as { reason?: string } | undefined)?.reason ?? "unknown"),
        "unknown",
      );
      const guestId = safeStr(() => String(guest.id), "?");
      // 不校验 tab.guest === guest：断开一个已换代 guest 的 CDP 同样正确且必要，
      // 而漏掉它就等于把 UAF 窗口留着。
      try {
        if (state.tabs.get(tabId)?.guest === guest) tab.guestLifecycle = "detaching";
        if (!guest.debugger.isAttached()) return;
        guest.debugger.detach();
        state.log?.(
          `[browser-use] cdp detached on render-process-gone tabId=${tabId} ` +
            `guestId=${guestId} reason=${reason}`,
        );
      } catch (error) {
        // 这里失败意味着 UAF 窗口没能关上，必须留痕以便与后续崩溃关联。
        emitBrowserWarn(
          state,
          `browser guest cdp detach on render-process-gone failed tabId=${tabId} ` +
            `guestId=${guestId} reason=${reason}`,
          error,
        );
      } finally {
        if (state.tabs.get(tabId)?.guest === guest) tab.cdpAttached = false;
      }
    };
    guest.on("render-process-gone", onRenderProcessGone);
    tab.crashGuardCleanup = () => {
      guest.removeListener?.("render-process-gone", onRenderProcessGone);
    };
  }

  function setupDialogTracking(tab: ManagedTab, guest: GuestWebContents): void {
    const tabId = tab.tabId;
    void sendGuestCdpCommand(tab, guest, "Page.enable").catch((error: unknown) => {
      state.log?.(`[browser-use] Page.enable failed tabId=${tabId}: ${String(error)}`);
    });
    const onMessage = (_event: unknown, method: string, params: unknown): void => {
      const current = state.tabs.get(tabId);
      if (!current || current.guest !== guest || current.lifecycle === "closed") return;
      if (method === "Page.javascriptDialogOpening") {
        // 打点：dialog 事件到达 main 的时刻，用于区分「事件黑洞」与「dialog 已被 detach
        // 清理」两种 getDialog=null 成因。
        state.log?.(`[browser-use] dialog opening event received tabId=${tabId}`);
        const data = (params ?? {}) as {
          type?: string;
          message?: string;
          defaultPrompt?: string;
        };
        const dialog: BrowserDialog = {
          type: normalizeDialogType(data.type),
          message: typeof data.message === "string" ? data.message : "",
          ...(typeof data.defaultPrompt === "string" ? { defaultPrompt: data.defaultPrompt } : {}),
        };
        state.pendingDialogs.set(tabId, dialog);
      } else if (method === "Page.javascriptDialogClosed") {
        state.pendingDialogs.delete(tabId);
      }
    };
    guest.debugger.on("message", onMessage);
    tab.cdpMessageCleanup = () => {
      guest.debugger.removeListener("message", onMessage);
    };
  }

  function enqueueViewportMutation(tab: ManagedTab, mutation: () => Promise<void>): Promise<void> {
    const previous = tab.viewportMutation ?? Promise.resolve();
    const current = previous
      .catch(() => undefined)
      .then(async () => {
        // CDP 恢复据此在当前临界区直接重放，避免二次入队后等待自己。
        tab.insideViewportMutation = true;
        try {
          await mutation();
        } finally {
          tab.insideViewportMutation = false;
        }
      });
    tab.viewportMutation = current;
    current.then(
      () => {
        if (tab.viewportMutation === current) tab.viewportMutation = undefined;
      },
      () => {
        if (tab.viewportMutation === current) tab.viewportMutation = undefined;
      },
    );
    return current;
  }

  async function setTabViewport(tab: ManagedTab, viewport: BrowserViewportSize): Promise<void> {
    assertViewportOverride(viewport);
    if (tab.lifecycle === "closed") return;
    tab.backgroundViewportFallback = undefined;
    tab.viewportOverride = { ...viewport };
    if (!tab.guest) return;
    const guest = tab.guest;
    await enqueueViewportMutation(tab, async () => {
      if (tab.guest !== guest || tab.lifecycle === "closed") return;
      await sendGuestCdpCommand(
        tab,
        guest,
        "Emulation.setDeviceMetricsOverride",
        buildViewportMetricsOverride(viewport),
      );
    });
  }

  function applyViewportOverride(tab: ManagedTab): void {
    const viewport = tab.viewportOverride;
    if (!viewport) return;
    void setTabViewport(tab, viewport).catch((error: unknown) => {
      state.log?.(`[browser-use] viewport apply failed tabId=${tab.tabId}: ${String(error)}`);
    });
  }

  async function resetTabViewport(tab: ManagedTab): Promise<void> {
    if (tab.lifecycle === "closed") return;
    tab.viewportOverride = undefined;
    tab.backgroundViewportFallback = undefined;
    if (!tab.guest) return;
    const guest = tab.guest;
    await enqueueViewportMutation(tab, async () => {
      if (tab.guest !== guest || tab.lifecycle === "closed") return;
      await sendGuestCdpCommand(tab, guest, "Emulation.clearDeviceMetricsOverride");
    });
  }

  async function applyBackgroundViewportFallback(
    tab: ManagedTab,
    viewport: BrowserViewportSize,
  ): Promise<void> {
    const guest = tab.guest;
    if (!guest || tab.lifecycle === "closed") {
      throw new Error(`browser tab '${tab.tabId}' has no readable viewport`);
    }
    const fallback = { ...viewport };
    tab.backgroundViewportFallback = fallback;
    try {
      await enqueueViewportMutation(tab, async () => {
        if (
          tab.guest !== guest ||
          tab.lifecycle === "closed" ||
          tab.backgroundViewportFallback !== fallback ||
          tab.viewportOverride
        ) {
          return;
        }
        await sendGuestCdpCommand(
          tab,
          guest,
          "Emulation.setDeviceMetricsOverride",
          buildViewportMetricsOverride(fallback),
        );
      });
    } catch (error) {
      if (tab.backgroundViewportFallback === fallback) {
        tab.backgroundViewportFallback = undefined;
      }
      throw error;
    }
  }

  function restoreNaturalViewportAfterBackground(tab: ManagedTab): void {
    const fallback = tab.backgroundViewportFallback;
    const guest = tab.guest;
    if (!fallback || tab.viewportOverride || !guest) return;
    void enqueueViewportMutation(tab, async () => {
      if (
        tab.guest !== guest ||
        tab.lifecycle === "closed" ||
        tab.backgroundViewportFallback !== fallback ||
        tab.viewportOverride
      ) {
        return;
      }
      await sendGuestCdpCommand(tab, guest, "Emulation.clearDeviceMetricsOverride");
      if (tab.backgroundViewportFallback !== fallback || tab.viewportOverride) return;
      const value = await guest.executeJavaScript(
        "({ width: window.innerWidth, height: window.innerHeight })",
      );
      if (tab.backgroundViewportFallback !== fallback || tab.viewportOverride) return;
      if (isBrowserViewportSize(value)) {
        state.naturalViewportByWindow.set(tab.owner.windowId, { ...value });
        tab.backgroundViewportFallback = undefined;
        return;
      }
      // active=true 已到达但 Chromium 尚未完成可见布局时，继续保留 transient；下一次
      // renderer 可见 attach 或 viewport 读取仍可恢复，不能短暂退回 0×0。
      await sendGuestCdpCommand(
        tab,
        guest,
        "Emulation.setDeviceMetricsOverride",
        buildViewportMetricsOverride(fallback),
      );
    }).catch((error: unknown) => {
      state.log?.(
        `[browser-use] background viewport restore failed tabId=${tab.tabId}: ${String(error)}`,
      );
    });
  }

  /**
   * 前台激活路径的统一收口：后台 fallback viewport 不能在 tab 回到前台后残留。
   * 仅在 attachGuest({active:true}) 时清除是不够的：guest 存活期间的前台切换
   * （activateTab / claim / renderer residency 上报）不会重新 attach，页面就永久钉死在
   * 后台尺寸。restoreNaturalViewportAfterBackground 自带幂等守卫与串行 mutation 队列，
   * 多个前台信号重复触发是安全的。
   */
  function maybeRestoreBackgroundViewport(tab: ManagedTab): void {
    if (tab.lifecycle === "closed" || !tab.backgroundViewportFallback) return;
    restoreNaturalViewportAfterBackground(tab);
  }

  function finishDownloadWaiter(
    tabId: string,
    waiter: DownloadWaiter,
    downloadId: string | null,
  ): void {
    clearTimeout(waiter.timer);
    waiter.signal.removeEventListener("abort", waiter.onAbort);
    const waiters = state.downloadWaiters.get(tabId);
    if (waiters) {
      const index = waiters.indexOf(waiter);
      if (index >= 0) waiters.splice(index, 1);
      if (waiters.length === 0) state.downloadWaiters.delete(tabId);
    }
    waiter.resolve(downloadId);
  }

  function setupDownloadTracking(tab: ManagedTab, guest: GuestWebContents): void {
    tab.downloadCleanup?.();
    if (!guest.session) return;
    const listener = (
      _event: unknown,
      item: import("./types.js").GuestDownloadItem,
      contents: GuestWebContents,
    ) => {
      if (contents !== guest || tab.guest !== guest || tab.lifecycle === "closed") return;
      const downloadId = `iab-download:${randomUUID()}`;
      const record: DownloadRecord = {
        tabId: tab.tabId,
        path: safeStr(() => item.getSavePath(), "") || null,
        state: "pending",
      };
      state.downloads.set(downloadId, record);
      deps.refreshRuntimeProtection(tab.tabId);
      item.once("done", (_event, downloadState) => {
        record.path = safeStr(() => item.getSavePath(), "") || record.path;
        record.state =
          downloadState === "completed"
            ? "completed"
            : downloadState === "cancelled"
              ? "cancelled"
              : "interrupted";
        deps.refreshRuntimeProtection(tab.tabId);
      });
      const waiters = state.downloadWaiters.get(tab.tabId);
      const waiter = waiters?.shift();
      if (waiter) {
        finishDownloadWaiter(tab.tabId, waiter, downloadId);
      } else {
        const queued = state.queuedDownloads.get(tab.tabId) ?? [];
        queued.push(downloadId);
        state.queuedDownloads.set(tab.tabId, queued);
      }
    };
    guest.session.on("will-download", listener);
    tab.downloadCleanup = () => guest.session?.removeListener("will-download", listener);
  }

  function waitForDownload(
    tabId: string,
    timeoutMs: number,
    signal: AbortSignal,
  ): Promise<string | null> {
    const queued = state.queuedDownloads.get(tabId);
    const existing = queued?.shift();
    if (existing) return Promise.resolve(existing);
    if (signal.aborted) return Promise.resolve(null);
    return new Promise((resolve) => {
      const waiter = {} as DownloadWaiter;
      waiter.resolve = resolve;
      waiter.signal = signal;
      waiter.timer = setTimeout(() => finishDownloadWaiter(tabId, waiter, null), timeoutMs);
      waiter.onAbort = () => finishDownloadWaiter(tabId, waiter, null);
      signal.addEventListener("abort", waiter.onAbort, { once: true });
      const waiters = state.downloadWaiters.get(tabId) ?? [];
      waiters.push(waiter);
      state.downloadWaiters.set(tabId, waiters);
    });
  }

  async function waitForGuestCdpIdle(tab: ManagedTab, timeoutMs: number): Promise<boolean> {
    const deadline = Date.now() + timeoutMs;
    while (tab.pendingCdpCommands > 0 && Date.now() < deadline) {
      await new Promise<void>((resolve) =>
        setTimeout(resolve, Math.min(10, deadline - Date.now())),
      );
    }
    return tab.pendingCdpCommands === 0;
  }

  function clearGuestCdpIdleRelease(tab: ManagedTab): void {
    if (tab.guestCdpIdleTimer) {
      clearTimeout(tab.guestCdpIdleTimer);
      tab.guestCdpIdleTimer = undefined;
    }
  }

  function releaseGuestCdpAfterIdle(tab: ManagedTab, reason: string): void {
    const guest = tab.guest;
    if (!guest || tab.guestLifecycle !== "attached") return;
    void (async () => {
      // 在途 CDP 命令（playwright cdp.send / viewport override / dialog 处理）结束后再断开，
      // 避免中途拆掉正在使用的管线；超时兜底与 runGuestTeardown 共用同一预算。
      const settled = await waitForGuestCdpIdle(tab, DEFAULT_GUEST_CDP_TEARDOWN_TIMEOUT_MS);
      if (!settled) {
        emitBrowserWarn(
          state,
          `browser guest cdp release pending timeout tabId=${tab.tabId} ` +
            `pending=${tab.pendingCdpCommands} reason=${reason}`,
        );
      }
      // 等待期间 tab 可能已换代/关闭/再次进入命令期，此时放弃本轮释放。
      if (state.tabs.get(tab.tabId) !== tab || tab.guest !== guest) return;
      if (tab.guestLifecycle !== "attached") return;
      if (tab.pendingCdpCommands > 0) return;
      if (safeBool(() => guest.isDestroyed(), true)) return;
      try {
        if (!guest.debugger.isAttached()) {
          tab.cdpAttached = false;
          return;
        }
        guest.debugger.detach();
        tab.cdpAttached = false;
        state.log?.(`[browser-use] cdp released after ${reason} tabId=${tab.tabId}`);
      } catch (error) {
        emitBrowserWarn(
          state,
          `browser guest cdp release failed tabId=${tab.tabId} reason=${reason}`,
          error,
        );
      }
    })();
  }

  /**
   * 命令级空闲释放：每次 CDP 命令完成后重置计时，超过 cdpIdleReleaseMs 无新命令即主动
   * detach。guest renderer 被 Chromium 杀且 render-process-gone 丢失（Electron 已知缺口，
   * 实测 destroyed 直达 + CDP attached → 主进程 UAF）的崩溃窗口集中在 turn 内命令间隙，
   * turnEnded 级释放覆盖不到；密集命令流间隔远小于阈值，不会被误打断。
   */
  function scheduleGuestCdpIdleRelease(tab: ManagedTab): void {
    if (tab.guestCdpIdleTimer) clearTimeout(tab.guestCdpIdleTimer);
    tab.guestCdpIdleTimer = setTimeout(() => {
      tab.guestCdpIdleTimer = undefined;
      releaseGuestCdpAfterIdle(tab, "cdp idle");
    }, state.cdpIdleReleaseMs);
  }

  /** 恢复失败时把半途 session 还原为释放态；rollback 自身的失败不得掩盖原始错误。 */
  function rollbackGuestCdpRestore(tab: ManagedTab, guest: GuestWebContents): void {
    try {
      if (guest.debugger.isAttached()) guest.debugger.detach();
    } catch {
      // session 可能已销毁；cdpAttached 复位仍需完成。
    }
    tab.cdpAttached = false;
  }

  /** 恢复命令专用发送：只做 pending 计数与下发，不触发 ensure（避免自等待死锁）。 */
  async function sendGuestCdpCommandRaw(
    tab: ManagedTab,
    guest: GuestWebContents,
    method: string,
    params?: unknown,
    sessionId?: string,
  ): Promise<unknown> {
    tab.pendingCdpCommands += 1;
    try {
      const result = await guest.debugger.sendCommand(method, params, sessionId);
      if (!sessionId && tab.guest === guest) {
        // renderer 的归一化回调可能被 Electron 后续 page zoom 传播覆盖。
        // 固定 viewport 的设置和 CDP 重连都必须在同一执行边界恢复 guest zoom。
        if (method === "Emulation.setDeviceMetricsOverride" && guest.getZoomFactor() !== 1) {
          guest.setZoomFactor(1);
        }
      }
      return result;
    } finally {
      tab.pendingCdpCommands = Math.max(0, tab.pendingCdpCommands - 1);
      scheduleGuestCdpIdleRelease(tab);
    }
  }

  async function runGuestCdpSessionRestore(
    tab: ManagedTab,
    guest: GuestWebContents,
  ): Promise<void> {
    if (!safeBool(() => guest.debugger.isAttached(), false)) {
      guest.debugger.attach("1.3");
      tab.cdpAttached = safeBool(() => guest.debugger.isAttached(), false);
      if (!tab.cdpAttached) {
        throw new Error(`browser guest cdp restore attach failed tabId=${tab.tabId}`);
      }
    }
    // 恢复失败必须上抛：屏障契约是「Page.enable 与 viewport 状态就绪后才
    // 允许业务命令派发」。吞掉异常会让后续命令见 attached 即跳过恢复——Page.enable
    // 丢失把 dialog 事件黑洞延长到整个 attach 期，且 "replayed" 日志误导排障。异常上抛
    // 前先 rollback 到 detached：半途 session 不可用，还原释放态后下一次命令才会重建
    // 恢复 flight（否则 attached=true 会让 lazy attach 跳过恢复，失败被永久固化）。
    try {
      await sendGuestCdpCommandRaw(tab, guest, "Page.enable");
    } catch (error) {
      emitBrowserWarn(state, `browser guest Page.enable replay failed tabId=${tab.tabId}`, error);
      rollbackGuestCdpRestore(tab, guest);
      throw error;
    }
    const viewport = tab.viewportOverride ?? tab.backgroundViewportFallback;
    if (viewport) {
      try {
        const replayViewport = async () => {
          if (tab.guest !== guest || tab.lifecycle === "closed") return;
          await sendGuestCdpCommandRaw(
            tab,
            guest,
            "Emulation.setDeviceMetricsOverride",
            buildViewportMetricsOverride(viewport),
          );
        };
        // 截图也占用 viewport 队列，但并不重设 metrics。若把队列内 re-attach
        // 一律当作等效恢复而跳过，首张图会读到宿主缩放后的自然尺寸。
        // 已在临界区时直接重放；再次入队并等待自己会死锁。
        if (tab.insideViewportMutation) await replayViewport();
        else await enqueueViewportMutation(tab, replayViewport);
      } catch (error) {
        emitBrowserWarn(state, `browser guest viewport replay failed tabId=${tab.tabId}`, error);
        rollbackGuestCdpRestore(tab, guest);
        throw error;
      }
    }
    state.log?.(`[browser-use] cdp session state replayed tabId=${tab.tabId} pageEnable=1`);
  }

  /**
   * CDP session 态恢复式 attach：idle/turn 结束释放后再次进入命令期时调用，
   * 返回可等待的 flight——Page.enable 与 viewport override 重放完成后业务命令才允许派发。
   *
   * Page 域 enable 与 Emulation.setDeviceMetricsOverride 都是 per-session 的，
   * detach 时已被 Chromium 清空；
   * 裸 attach("1.3") 得到的是干净 session——dialog 事件黑洞（getDialog 恒 null、evaluate
   * 遇 JS dialog 挂到超时实测 62s）、viewport 仿真与 manager 缓存分叉。且 fire-and-forget
   * 重放没有等待屏障：业务命令（截图/evaluate）可能在恢复完成前执行，重放在首命令场景
   * 失效。恢复命令经 raw 发送（不走 ensure，避免自等待）；viewport 重放走既有串行队列，
   * 队列内触发恢复时直接重放，避免二次入队与当前 flight 互相等待死锁。
   */
  async function ensureGuestCdpAttached(tab: ManagedTab, guest: GuestWebContents): Promise<void> {
    if (!tab.guestCdpRestoreFlight) {
      const flight = runGuestCdpSessionRestore(tab, guest).finally(() => {
        if (tab.guestCdpRestoreFlight === flight) tab.guestCdpRestoreFlight = undefined;
      });
      tab.guestCdpRestoreFlight = flight;
    }
    await tab.guestCdpRestoreFlight;
  }

  async function sendGuestCdpCommand(
    tab: ManagedTab,
    guest: GuestWebContents,
    method: string,
    params?: unknown,
    sessionId?: string,
    assertCurrentGuest?: () => void,
  ): Promise<unknown> {
    assertCurrentGuest?.();
    if (tab.guest !== guest || tab.guestLifecycle !== "attached") {
      throw new Error("browser guest is detaching");
    }
    // turnEnded/closeSession/命令空闲后 CDP 已主动释放（防 guest
    // 销毁时的主进程 UAF），命令路径在此恢复式 re-attach 并 await 会话态重放完成（显式
    // 串行屏障：Page.enable / viewport override 先于本命令被 Chromium 处理）。
    if (!safeBool(() => guest.debugger.isAttached(), false) || tab.guestCdpRestoreFlight) {
      await ensureGuestCdpAttached(tab, guest);
    }
    return sendGuestCdpCommandRaw(tab, guest, method, params, sessionId);
  }

  function toControlledView(
    guest: GuestWebContents,
    normalizeScreenshotToCssPixels = false,
    captureViewportScreenshot: ControlledView["captureViewportScreenshot"] | undefined,
    assertCurrentGuest: () => void,
    sendCdpCommand: ControlledView["cdp"]["send"],
  ): ControlledView {
    const assertCurrent = () => assertCurrentGuest();
    return {
      webContents: {
        loadURL: (url) => {
          assertCurrent();
          return guest.loadURL(url);
        },
        getURL: () => {
          assertCurrent();
          return guest.getURL();
        },
        getTitle: () => {
          assertCurrent();
          return guest.getTitle();
        },
        canGoBack: () => {
          assertCurrent();
          return guest.navigationHistory.canGoBack();
        },
        canGoForward: () => {
          assertCurrent();
          return guest.navigationHistory.canGoForward();
        },
        goBack: () => {
          assertCurrent();
          return guest.navigationHistory.goBack();
        },
        goForward: () => {
          assertCurrent();
          return guest.navigationHistory.goForward();
        },
        reload: () => {
          assertCurrent();
          return guest.reload();
        },
        executeJavaScript: (script) => {
          assertCurrent();
          return guest.executeJavaScript(script, true);
        },
      },
      cdp: {
        send: (method, params, sessionId) => {
          try {
            assertCurrent();
            return sendCdpCommand(method, params, sessionId);
          } catch (error) {
            // CDP consumer 会在 abort/terminate 路径上直接调用 .catch；生命周期守卫必须
            // 返回 rejected Promise，不能同步 throw 破坏该清理链路。
            return Promise.reject(error);
          }
        },
      },
      captureViewportScreenshot,
      normalizeScreenshotToCssPixels,
      resizeScreenshotToCssPixels: state.resizeScreenshotToCssPixels,
      // guest 在 tab 生命周期内稳定；跨命令比较导航序号不能依赖每次新建的 ControlledView。
      navigationGenerationKey: guest,
    };
  }

  return {
    setupCdpCrashGuard,
    setupDialogTracking,
    applyViewportOverride,
    setTabViewport,
    resetTabViewport,
    applyBackgroundViewportFallback,
    maybeRestoreBackgroundViewport,
    enqueueViewportMutation,
    setupDownloadTracking,
    waitForDownload,
    finishDownloadWaiter,
    ensureGuestCdpAttached,
    sendGuestCdpCommand,
    releaseGuestCdpAfterIdle,
    scheduleGuestCdpIdleRelease,
    clearGuestCdpIdleRelease,
    waitForGuestCdpIdle,
    toControlledView,
  };
}
