import { rm } from "node:fs/promises";
import { emitBrowserWarn, safeBool, safeStr, sameScope, scopeKey } from "./helpers.js";
import {
  DEFAULT_GUEST_CDP_TEARDOWN_TIMEOUT_MS,
  type BrowserGuestState,
  type BrowserRecordingEntry,
  type DownloadWaiter,
  type GuestWebContents,
  type InternalExecutionContext,
  type ManagedTab,
} from "./types.js";

export interface GuestTeardownAndSessionOps {
  detachAndCloseGuest(tab: ManagedTab): void;
  detachGuest(tab: ManagedTab): void;
  detach(key: string): void;
  detachGuestBeforeReplacement(
    tabId: string,
    webContentsId: number,
    windowId: number,
  ): Promise<boolean>;
  hasGuest(key: string): boolean;
  endTurn(context: InternalExecutionContext, turnId?: string): void;
  closeSession(context: InternalExecutionContext): void;
  closeWindow(windowId: number): void;
  collectMemoryDiagnostics(): Record<string, number>;
  disposeAll(): void;
}

export function createGuestTeardownAndSessionOps(
  state: BrowserGuestState,
  deps: {
    abortRecordings: (predicate: (entry: BrowserRecordingEntry) => boolean, reason: string) => void;
    releaseToUser: (tab: ManagedTab) => void;
    releaseGuestCdpAfterIdle: (tab: ManagedTab, reason: string) => void;
    clearGuestCdpIdleRelease: (tab: ManagedTab) => void;
    waitForGuestCdpIdle: (tab: ManagedTab, timeoutMs: number) => Promise<boolean>;
    closeGuestWebContents: (tab: ManagedTab, guest?: GuestWebContents) => void;
    releaseTabResources: (tab: ManagedTab) => void;
    closeTab: (tab: ManagedTab, notifyRenderer?: boolean) => void;
    resolveWaiters: (tabId: string, guest: GuestWebContents | null) => void;
    finishDownloadWaiter: (
      tabId: string,
      waiter: DownloadWaiter,
      downloadId: string | null,
    ) => void;
    refreshRuntimeProtection: (tabId: string) => void;
  },
): GuestTeardownAndSessionOps {
  function detachGuest(tab: ManagedTab): void {
    const guest = tab.guest;
    const guestDestroyed = guest ? safeBool(() => guest.isDestroyed(), true) : true;
    if (guest && !state.guestRecoveryFlights.has(tab.tabId)) {
      tab.cachedUrl = safeStr(() => guest.getURL(), tab.cachedUrl);
      tab.cachedTitle = safeStr(() => guest.getTitle(), tab.cachedTitle);
    }
    state.pendingDialogs.delete(tab.tabId);
    try {
      // Electron 会在 renderer 卸载 <webview> 时先销毁 guest；此时 listener 已随对象释放，
      // 再调用 session.removeListener 只会产生无意义的 "Object has been destroyed" 日志。
      if (!guestDestroyed) tab.downloadCleanup?.();
    } catch (error) {
      // guest renderer 被 Chromium 杀死后，旧 session 的 removeListener 也会抛
      // "Object has been destroyed"；清理失败不能阻断替代 guest 的 CDP 重新绑定。
      state.log?.(
        `[browser-use] detachGuest download cleanup failed tabId=${tab.tabId} error=${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    } finally {
      tab.downloadCleanup = undefined;
    }
    try {
      if (!guestDestroyed) tab.activityCleanup?.();
    } catch {
      // guest 已销毁时 listener cleanup 可能失败；residency 状态仍需继续收口。
    } finally {
      tab.activityCleanup = undefined;
      tab.loading = false;
      tab.mediaActive = false;
    }
    // 崩溃守卫的注销不能受 guestDestroyed 约束：removeListener 是纯 JS 侧操作，
    // 而这里的 guest 引用在换代场景下往往还活着，漏掉就会让监听随代际累积。
    try {
      tab.crashGuardCleanup?.();
    } catch {
      // guest 已销毁时 removeListener 可能抛 "Object has been destroyed"，不影响收口。
    } finally {
      tab.crashGuardCleanup = undefined;
    }
    // JS 层监听清理：guest 换代/销毁后旧 "message" 监听不该继续挂着。这一步与 native 侧的
    // CDP 断开无关（DevToolsSession 派发不查 JS 监听），纯粹是防止监听随 guest 代际累积。
    const cdpWasAttached = tab.cdpAttached;
    try {
      tab.cdpMessageCleanup?.();
    } catch (error) {
      state.log?.(
        `[browser-use] detachGuest cdp message cleanup failed tabId=${tab.tabId} error=${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    } finally {
      tab.cdpMessageCleanup = undefined;
    }
    if (guest) {
      const guestId = safeStr(() => String(guest.id), "?");
      if (guestDestroyed) {
        // guest 先于 detach 被销毁（destroyed 回调 / renderer 卸载 webview）。此时 detach()
        // 必抛且无意义：native DevToolsAgentHost 已随 WebContents 一起收口，主进程只能被动
        // 接受这个结果。而崩溃现场（DevToolsSession::DispatchProtocolNotification 里 client_
        // vptr=0）正落在「CDP 未经主动 detach 就走隐式析构」之后，所以这条路径必须留痕 ——
        // 否则日志里完全看不到它发生过，无法把崩溃与具体 tab 生命周期对上。
        if (cdpWasAttached) {
          state.log?.(
            `[browser-use] detachGuest cdp still attached on destroyed guest ` +
              `tabId=${tab.tabId} guestId=${guestId}`,
          );
        }
      } else {
        try {
          if (guest.debugger.isAttached()) guest.debugger.detach();
        } catch (error) {
          // 这里不能静默吞掉：detach 失败与成功在日志上无法区分 —— 而「本该能主动 detach
          // 却失败了」正是需要与崩溃关联的信号。
          emitBrowserWarn(
            state,
            `browser guest cdp detach failed tabId=${tab.tabId} guestId=${guestId}`,
            error,
          );
        }
      }
    }
    deps.clearGuestCdpIdleRelease(tab);
    tab.guest = undefined;
    tab.cdpAttached = false;
    tab.guestLifecycle = guestDestroyed ? "destroyed" : "detached";
    tab.backgroundViewportFallback = undefined;
    tab.viewportMutation = undefined;
    state.residencyCoordinator.markDetached(tab.tabId);
    deps.refreshRuntimeProtection(tab.tabId);
  }

  function detachAndCloseGuest(tab: ManagedTab): void {
    const guest = tab.guest;
    // 先 close 会让 destroyed 事件与后续 listener cleanup 都落在已销毁对象上，
    // Electron 会持续打印 "Object has been destroyed"。先拆 CDP/session/listener，再关闭保存的
    // WebContents 引用，既释放真实 renderer，也不会改变 logical tab 的生命周期。
    detachGuest(tab);
    deps.closeGuestWebContents(tab, guest);
  }

  function detach(key: string): void {
    const tab = state.tabs.get(key);
    if (tab) detachGuest(tab);
  }

  async function runGuestTeardown(
    tab: ManagedTab,
    guest: GuestWebContents,
    reason: string,
  ): Promise<boolean> {
    if (tab.guest !== guest) return !tab.cdpAttached;
    tab.guestLifecycle = "detaching";

    // 先停止新的 request/recording 进入 CDP；已经下发的请求仍由 pendingCdpCommands
    // 计数保护，直到真实 Promise settle。这样外层取消不会把 native command 误判成已结束。
    for (const request of state.runningRequests.values()) {
      if (request.tabId !== tab.tabId) continue;
      request.controller.abort(new DOMException(`browser guest ${reason}`, "AbortError"));
    }
    deps.abortRecordings((entry) => entry.tabId === tab.tabId, `browser guest ${reason}`);

    const pendingAtStart = tab.pendingCdpCommands;
    const settled = await deps.waitForGuestCdpIdle(tab, DEFAULT_GUEST_CDP_TEARDOWN_TIMEOUT_MS);
    if (!settled) {
      emitBrowserWarn(
        state,
        `browser guest teardown cdp pending timeout tabId=${tab.tabId} ` +
          `pending=${tab.pendingCdpCommands} started=${pendingAtStart} reason=${reason}`,
      );
    }

    // destroyed 事件可能在等待期间先到达；此时 detachGuest 已经完成了 JS 侧收口，但 native
    // detach 只有在 cdpAttached=false 时才可认为安全。
    if (tab.guest !== guest) return !tab.cdpAttached;
    if (safeBool(() => guest.isDestroyed(), true)) {
      if (tab.cdpAttached) {
        state.log?.(
          `[browser-use] guest teardown rejected on destroyed guest tabId=${tab.tabId} ` +
            `guestId=${safeStr(() => String(guest.id), "?")}`,
        );
        return false;
      }
      detachGuest(tab);
      return true;
    }

    try {
      if (guest.debugger.isAttached()) guest.debugger.detach();
      if (guest.debugger.isAttached()) {
        emitBrowserWarn(
          state,
          `browser guest replacement cdp detach not confirmed tabId=${tab.tabId} ` +
            `guestId=${safeStr(() => String(guest.id), "?")}`,
        );
        return false;
      }
    } catch (error) {
      // fail closed：detach 失败时保留旧节点，不能用“继续重建”重新打开已知的 native UAF 窗口。
      emitBrowserWarn(
        state,
        `browser guest replacement cdp detach failed tabId=${tab.tabId} ` +
          `guestId=${safeStr(() => String(guest.id), "?")}`,
        error,
      );
      if (tab.guest === guest && !safeBool(() => guest.isDestroyed(), true)) {
        tab.guestLifecycle = "attached";
      }
      return false;
    }

    state.log?.(
      `[browser-use] cdp detached before guest replacement tabId=${tab.tabId} ` +
        `guestId=${safeStr(() => String(guest.id), "?")}`,
    );
    tab.cdpAttached = false;
    tab.guestLifecycle = "detached";
    detachGuest(tab);
    return true;
  }

  function beginGuestTeardown(
    tab: ManagedTab,
    guest: GuestWebContents,
    reason: string,
  ): Promise<boolean> {
    const existing = tab.guestTeardownFlight;
    if (existing) return existing;
    const flight = runGuestTeardown(tab, guest, reason);
    tab.guestTeardownFlight = flight;
    const clearFlight = () => {
      if (tab.guestTeardownFlight === flight) tab.guestTeardownFlight = undefined;
    };
    void flight.then(clearFlight, clearFlight);
    return flight;
  }

  /**
   * renderer 即将用 React key 替换 `<webview>` 时，先关闭旧 guest 的 native CDP 通路。
   *
   * Electron 的 `render-process-gone` 并非每次都会先到达 main 的 WebContents
   * 监听；renderer 若直接卸载节点，`destroyed` 才到达时已无法调用 debugger.detach()，
   * DevToolsSession 仍可能向已析构 client 派发在途通知并触发主进程 UAF。这里把 DOM 销毁
   * 变成 main ACK 之后的第二阶段，并用 sender window + 当前 guest id 双重校验，避免迟到
   * 的旧代事件断开刚接管 tab 的新 guest。
   */
  async function detachGuestBeforeReplacement(
    tabId: string,
    webContentsId: number,
    windowId: number,
  ): Promise<boolean> {
    const tab = state.tabs.get(tabId);
    if (!tab) return true;
    if (tab.owner.windowId !== windowId) {
      state.log?.(
        `[browser-use] detachGuestBeforeReplacement rejected tabId=${tabId} ` +
          `guestId=${webContentsId} reason=window-mismatch`,
      );
      return false;
    }

    const guest = tab.guest;
    if (!guest) return true;
    const guestIdMatches = safeBool(() => guest.id === webContentsId, false);
    if (!guestIdMatches) {
      state.log?.(
        `[browser-use] detachGuestBeforeReplacement rejected tabId=${tabId} ` +
          `guestId=${webContentsId} reason=guest-mismatch`,
      );
      return false;
    }
    if (safeBool(() => guest.isDestroyed(), true)) {
      // destroyed 后 native detach 已经没有安全窗口；只有先前确认过 CDP 已断开才允许换代。
      if (tab.cdpAttached) {
        state.log?.(
          `[browser-use] detachGuestBeforeReplacement rejected tabId=${tabId} ` +
            `guestId=${webContentsId} reason=destroyed-with-cdp`,
        );
        return false;
      }
      detachGuest(tab);
      return true;
    }

    return beginGuestTeardown(tab, guest, "renderer replacement");
  }

  function endTurn(context: InternalExecutionContext, turnId?: string): void {
    deps.abortRecordings(
      (entry) =>
        sameScope(entry.context, context) &&
        (turnId === undefined || entry.context.turnId === turnId),
      "turn ended",
    );
    for (const request of state.runningRequests.values()) {
      if (
        sameScope(request.context, context) &&
        (turnId === undefined || request.context.turnId === turnId)
      ) {
        request.controller.abort(new DOMException("turn ended", "AbortError"));
      }
    }
    // turn end 只结束请求，不结束 tab。旧的“只保留最终活动页”兜底会在已有 handoff 时
    // 自动关闭后续新 tab，使页面存活依赖模型记得写 finalize JS。active/handoff tab 现在原样保留；
    // deliverable 和 claimed user tab 仍按显式生命周期约定释放控制权，但 view 不关闭。
    for (const tab of state.tabs.values()) {
      if (!sameScope(tab.owner, context)) continue;
      if (tab.lifecycle === "handoff") continue;
      if (tab.lifecycle === "deliverable" || tab.origin === "user") deps.releaseToUser(tab);
    }
    // guest WebContents 在 CDP 仍 attached 时被销毁（destroyed 直达，
    // 触发路径不可枚举：React 卸载 webview / 系统行为均可达）会让 DevToolsSession 隐式析构后在途
    // 通知 UAF 掉主进程。turn 结束即 agent 不再操作，此刻主动 detach 把 CDP 暴露窗口从「tab 整个
    // 生命周期」收窄到「turn 内命令在途」；下次命令经 sendGuestCdpCommand lazy re-attach。
    for (const tab of state.tabs.values()) {
      if (!sameScope(tab.owner, context)) continue;
      deps.releaseGuestCdpAfterIdle(tab, "turn ended");
    }
  }

  function closeSession(context: InternalExecutionContext): void {
    deps.abortRecordings((entry) => sameScope(entry.context, context), "session closed");
    for (const request of state.runningRequests.values()) {
      if (sameScope(request.context, context)) {
        request.controller.abort(new DOMException("session closed", "AbortError"));
      }
    }
    for (const tab of state.tabs.values()) {
      if (!sameScope(tab.owner, context)) continue;
      // session 是控制权边界，不是可见 tab 的生命边界。view 继续保留，但释放后仍绑定
      // 原 session；不能再写成全局 unclaimed，否则其它对话会通过 user.openTabs() 看到并接管。
      deps.releaseToUser(tab);
      // 同 endTurn：会话结束释放 CDP，消除 guest 后续任意销毁路径上的主进程 UAF 窗口。
      deps.releaseGuestCdpAfterIdle(tab, "session closed");
    }
    state.activeTabByScope.delete(scopeKey(context));
    state.defaultTabByScope.delete(scopeKey(context));
    state.sessionNames.delete(scopeKey(context));
    state.visibilityByScope.delete(scopeKey(context));
  }

  function closeWindow(windowId: number): void {
    deps.abortRecordings((entry) => entry.context.windowId === windowId, "window closed");
    for (const request of state.runningRequests.values()) {
      if (request.context.windowId === windowId) {
        request.controller.abort(new DOMException("window closed", "AbortError"));
      }
    }
    for (const tab of Array.from(state.tabs.values())) {
      if (tab.owner.windowId !== windowId) continue;
      tab.lifecycle = "closed";
      // closeWindow 走快速路径不经过 closeTab（不加 closedTabIds tombstone，以便复用 tabId），
      // 仍需清理 waiters/downloads/scope 指针和截图状态，避免残留回调污染复用新 tab。
      deps.releaseTabResources(tab);
    }
    state.naturalViewportByWindow.delete(windowId);
  }

  function collectMemoryDiagnostics(): Record<string, number> {
    return { tabs: state.tabs.size, closedTabIds: state.closedTabIds.size };
  }

  function hasGuest(key: string): boolean {
    const tab = state.tabs.get(key);
    return Boolean(tab?.guest && tab.lifecycle !== "closed");
  }

  function disposeAll(): void {
    for (const request of state.runningRequests.values()) {
      request.controller.abort(new DOMException("browser manager disposed", "AbortError"));
    }
    for (const tab of state.tabs.values()) deps.closeTab(tab, false);
    for (const key of state.waiters.keys()) deps.resolveWaiters(key, null);
    state.tabs.clear();
    state.closedTabIds.clear();
    state.activeTabByScope.clear();
    state.defaultTabByScope.clear();
    state.sessionNames.clear();
    state.naturalViewportByWindow.clear();
    for (const [tabId, waiters] of state.downloadWaiters) {
      let waiter = waiters[0];
      while (waiter) {
        deps.finishDownloadWaiter(tabId, waiter, null);
        waiter = waiters[0];
      }
    }
    state.downloads.clear();
    state.queuedDownloads.clear();
    state.inFlightScreenshots.clear();
    state.abandonedScreenshotCaptures.clear();
    for (const entry of state.recordings.values()) {
      entry.controller.abort(new DOMException("browser manager disposed", "AbortError"));
      if (entry.cleanupTimer) clearTimeout(entry.cleanupTimer);
      if (entry.artifact?.path) {
        void rm(entry.artifact.path, { force: true }).catch(() => undefined);
      }
    }
    state.recordings.clear();
    state.residencyCoordinator.dispose();
    state.restoredTabClaims.clear();
    for (const resolve of state.suspendAckWaiters.values()) resolve();
    state.suspendAckWaiters.clear();
    state.suspendFlights.clear();
    state.restoreFlights.clear();
    state.guestRecoveryFlights.clear();
    state.guestAttachFlights.clear();
  }

  return {
    detachAndCloseGuest,
    detachGuest,
    detach,
    detachGuestBeforeReplacement,
    hasGuest,
    endTurn,
    closeSession,
    closeWindow,
    collectMemoryDiagnostics,
    disposeAll,
  };
}
