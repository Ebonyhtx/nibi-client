import { randomUUID } from "node:crypto";
import { webContents } from "electron";
import type {
  BrowserGuestAttachRejectReason,
  BrowserGuestAttachResult,
  BrowserViewportSize,
} from "@nibi/shared";
import {
  assertViewportOverride,
  emitBrowserWarn,
  normalizeLegacyContext,
  safeBool,
  safeNumber,
  safeStr,
  scopeKey,
  waitForPromiseWithSignal,
} from "./helpers.js";
import type {
  BrowserGuestExecutionContext,
  BrowserGuestState,
  GuestRecoveryReason,
  GuestWebContents,
  ManagedTab,
  PendingWaiter,
} from "./types.js";

export interface GuestAttachOps {
  listGuestWebContentsIds(): number[];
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
  ): BrowserGuestAttachResult;
  updateViewportFromRenderer(
    tabId: string,
    viewport: BrowserViewportSize | null,
    windowId: number,
  ): Promise<void>;
  getTabOwner(tabId: string): BrowserGuestExecutionContext | null;
  getTabOwnerByWebContentsId(
    webContentsId: number,
  ): (BrowserGuestExecutionContext & { tabId: string }) | null;
  ensureGuest(tab: ManagedTab, signal: AbortSignal): Promise<GuestWebContents | null>;
  waitForGuest(tabId: string, signal?: AbortSignal): Promise<GuestWebContents | null>;
  resolveWaiters(tabId: string, guest: GuestWebContents | null): void;
  closeGuestWebContents(tab: ManagedTab, guest?: GuestWebContents): void;
}

export function createGuestAttachOps(
  state: BrowserGuestState,
  deps: {
    now: () => number;
    registerTabResidency: (tab: ManagedTab, visible: boolean) => void;
    selectTab: (tab: ManagedTab, notifyRenderer: boolean) => void;
    maybeRestoreBackgroundViewport: (tab: ManagedTab) => void;
    detachGuest: (tab: ManagedTab) => void;
    scheduleGuestCdpIdleRelease: (tab: ManagedTab) => void;
    setupCdpCrashGuard: (tab: ManagedTab, guest: GuestWebContents) => void;
    setupDialogTracking: (tab: ManagedTab, guest: GuestWebContents) => void;
    setupDownloadTracking: (tab: ManagedTab, guest: GuestWebContents) => void;
    setupActivityTracking: (tab: ManagedTab, guest: GuestWebContents) => void;
    applyViewportOverride: (tab: ManagedTab) => void;
    setTabViewport: (tab: ManagedTab, viewport: BrowserViewportSize) => Promise<void>;
    resetTabViewport: (tab: ManagedTab) => Promise<void>;
    persistShell: (tab: ManagedTab) => Promise<void>;
    restoreReboundGuest: (
      tab: ManagedTab,
      guest: GuestWebContents,
    ) => Promise<GuestWebContents | null>;
    restoreSuspendedGuest: (
      tab: ManagedTab,
      signal: AbortSignal,
    ) => Promise<GuestWebContents | null>;
  },
): GuestAttachOps {
  /** 资源管理器：当前仍活着的浏览器 guest webContents id，用于把其 renderer 归到内置插件 browser-use */
  function listGuestWebContentsIds(): number[] {
    const ids: number[] = [];
    for (const tab of state.tabs.values()) {
      if (tab.lifecycle === "closed" || !tab.guest) continue;
      const id = safeNumber(() => tab.guest?.id);
      if (id !== undefined) ids.push(id);
    }
    return ids;
  }

  function closeGuestWebContents(tab: ManagedTab, guest = tab.guest): void {
    if (!guest || safeBool(() => guest.isDestroyed(), true)) return;
    try {
      guest.close({ waitForBeforeUnload: false });
    } catch (error) {
      emitBrowserWarn(state, `browser guest close failed tabId=${tab.tabId}`, error);
    }
  }

  function requestGuestRebind(tab: ManagedTab, reason: GuestRecoveryReason): boolean {
    tab.attachFailure = reason;
    if (tab.lifecycle === "closed" || tab.rebindRequested || !state.onOpenTabRequested) {
      return false;
    }
    tab.rebindRequested = true;
    state.log?.(`[browser-use] request guest rebind tabId=${tab.tabId} reason=${reason}`);
    state.onOpenTabRequested?.(tab.tabId, tab.owner);
    return true;
  }

  function rejectGuestAttach(
    tab: ManagedTab,
    guest: GuestWebContents,
    reason: BrowserGuestAttachRejectReason,
  ): BrowserGuestAttachResult {
    // scope/session 不匹配过去只 return，renderer 不知道拒绝原因，waitForGuest
    // 只能等满 timeout；同时被拒绝的 incoming guest 没有统一清理，可能留下 orphan WebContents。
    const recoveryRequested = requestGuestRebind(tab, reason);
    if (tab.guest !== guest) closeGuestWebContents(tab, guest);
    return { ok: false, reason, recoveryRequested };
  }

  function removeWaiter(tabId: string, waiter: PendingWaiter): void {
    clearTimeout(waiter.timer);
    if (waiter.onAbort) waiter.signal?.removeEventListener("abort", waiter.onAbort);
    const list = state.waiters.get(tabId);
    if (!list) return;
    const index = list.indexOf(waiter);
    if (index >= 0) list.splice(index, 1);
    if (list.length === 0) state.waiters.delete(tabId);
  }

  function resolveWaiters(tabId: string, guest: GuestWebContents | null): void {
    const list = state.waiters.get(tabId);
    if (!list) return;
    state.waiters.delete(tabId);
    for (const waiter of list) {
      clearTimeout(waiter.timer);
      if (waiter.onAbort) waiter.signal?.removeEventListener("abort", waiter.onAbort);
      waiter.resolve(guest);
    }
  }

  function waitForGuest(tabId: string, signal?: AbortSignal): Promise<GuestWebContents | null> {
    if (signal?.aborted) return Promise.resolve(null);
    return new Promise<GuestWebContents | null>((resolve) => {
      const waiter: PendingWaiter = {
        resolve,
        timer: setTimeout(() => {
          removeWaiter(tabId, waiter);
          state.log?.(`[browser-use] waitForGuest timeout tabId=${tabId}`);
          resolve(null);
        }, state.attachTimeoutMs),
        signal,
      };
      waiter.onAbort = () => {
        removeWaiter(tabId, waiter);
        resolve(null);
      };
      signal?.addEventListener("abort", waiter.onAbort, { once: true });
      const list = state.waiters.get(tabId) ?? [];
      list.push(waiter);
      state.waiters.set(tabId, list);
    });
  }

  async function waitForGuestRecovery(
    tab: ManagedTab,
    guest: GuestWebContents,
    signal: AbortSignal,
  ): Promise<GuestWebContents | null> {
    const flight = state.guestRecoveryFlights.get(tab.tabId);
    if (!flight) return guest;
    const settled = await waitForPromiseWithSignal(flight, signal);
    return settled.completed && settled.value === guest ? guest : null;
  }

  async function runGuestAttachFlight(tab: ManagedTab): Promise<GuestWebContents | null> {
    // 新 tab 的首次 ready 仍只等待一次；已有 guest 或已明确收到拒绝时允许一次有界重放。
    for (let attempt = 0; attempt < 2; attempt += 1) {
      if (tab.lifecycle === "closed") return null;
      // create/ready 是可重放状态；事件丢失或 guest 崩溃后发起一次有界重放。
      // 如果 destroyed/mismatch 已经发起过重绑，沿用该请求，避免同一 tab 重复创建 webview。
      if (!tab.rebindRequested) state.onOpenTabRequested?.(tab.tabId, tab.owner);
      // 某些测试/旧 renderer 会在 Ready 回调内同步 attach；不能在 attach 已成功后再注册 waiter。
      // Bug 原因：guest 是可变字段，进入回调后 TypeScript 会撤销属性收窄；固定本轮引用，
      // 同时保证销毁检查与返回的是同一个 guest。
      const attachedGuest = tab.guest;
      if (attachedGuest && !safeBool(() => attachedGuest.isDestroyed(), true)) {
        return attachedGuest;
      }
      const guest = await waitForGuest(tab.tabId);
      if (guest && !safeBool(() => guest.isDestroyed(), true)) return guest;
      if (attempt === 0 && !tab.hasAttachedGuest && !tab.attachFailure) return null;
      if (attempt === 1) return null;
      requestGuestRebind(tab, tab.attachFailure ?? "attach-timeout");
    }
    return null;
  }

  async function ensureGuest(
    tab: ManagedTab,
    signal: AbortSignal,
  ): Promise<GuestWebContents | null> {
    if (signal.aborted) return null;
    const suspendFlight = state.suspendFlights.get(tab.tabId);
    if (suspendFlight) {
      // 保护状态只能取消 coordinator generation，不能立刻证明 renderer 未卸载。
      // Browser command 必须等待 snapshot/ack/必要恢复收敛，不能复用即将销毁的旧 guest。
      const settled = await waitForPromiseWithSignal(suspendFlight, signal);
      if (!settled.completed) return null;
    }
    const residency = state.residencyCoordinator.get(tab.tabId);
    if (residency?.residency === "suspended" || residency?.residency === "restoring") {
      return await deps.restoreSuspendedGuest(tab, signal);
    }
    if (tab.guest && !safeBool(() => tab.guest!.isDestroyed(), true)) {
      return await waitForGuestRecovery(tab, tab.guest, signal);
    }
    if (tab.guest) {
      deps.detachGuest(tab);
    }

    const existingFlight = state.guestAttachFlights.get(tab.tabId);
    let flight = existingFlight;
    if (!flight) {
      flight = runGuestAttachFlight(tab);
      state.guestAttachFlights.set(tab.tabId, flight);
      const clearFlight = () => {
        if (state.guestAttachFlights.get(tab.tabId) === flight) {
          state.guestAttachFlights.delete(tab.tabId);
        }
      };
      void flight.then(clearFlight, clearFlight);
    }
    const settled = await waitForPromiseWithSignal(flight, signal);
    if (!settled.completed || !settled.value) return null;
    return await waitForGuestRecovery(tab, settled.value, signal);
  }

  function attachGuest(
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
    let tab = state.tabs.get(tabId);
    const guest = webContents.fromId(webContentsId) as GuestWebContents | undefined;
    if (!guest || guest.isDestroyed()) {
      const recoveryRequested =
        tab && tab.lifecycle !== "closed"
          ? requestGuestRebind(tab, guest ? "destroyed" : "not-found")
          : false;
      state.log?.(
        `[browser-use] attachGuest skip tabId=${tabId} id=${webContentsId} reason=${guest ? "destroyed" : "not-found"}`,
      );
      return {
        ok: false,
        reason: guest ? "destroyed" : "not-found",
        recoveryRequested,
      };
    }
    if (guest.getType() !== "webview") {
      // fromId 接受进程内任意 WebContents id；若 renderer 误传主窗口 id，后续
      // CDP/Runtime 输入会直接操作 Nibi composer。IAB 只允许真实 <webview> guest fail closed。
      state.log?.(
        `[browser-use] attachGuest rejected tabId=${tabId} id=${webContentsId} reason=not-webview type=${guest.getType()}`,
      );
      return { ok: false, reason: "not-webview", recoveryRequested: false };
    }

    if (state.closedTabIds.has(tabId)) {
      state.log?.(`[browser-use] attachGuest rejected tabId=${tabId} reason=closed`);
      // Bug 根因：别的 workspace 里残留的同 tabId 壳重新挂载时，<webview> 会新建 guest 并按恢复 URL 加载。
      // 旧实现只拒绝不清理，这个 guest 不受 main 管理（不静音、不关闭），页面会一直在后台播放。
      // 与 rejectGuestAttach 相同，被拒绝的 incoming guest 必须关闭。
      try {
        guest.close({ waitForBeforeUnload: false });
      } catch (error) {
        emitBrowserWarn(state, `browser guest close failed tabId=${tabId}`, error);
      }
      return { ok: false, reason: "closed", recoveryRequested: false };
    }

    // 兼容旧 renderer：未经历 create request 的 key 只进入 legacy scope。
    if (!tab) {
      const owner = options?.workspaceKey
        ? {
            requestId: `unclaimed:${randomUUID()}`,
            browserId: "unclaimed-iab",
            browserGeneration: 0,
            windowId: options.windowId ?? 0,
            workspaceKey: options.workspaceKey,
            // human tab 原来只按 workspace 登记为全局 unclaimed，任意新对话都能
            // 从 user.openTabs() 枚举并接管。ownerTaskId 现在随 attach 冻结；旧 renderer
            // 未传 sessionId 时保留不可认领哨兵，宁可隐藏也不能跨对话泄漏。
            sessionId: options.sessionId?.trim() || "unscoped",
            ...(options.remoteSessionId ? { remoteSessionId: options.remoteSessionId } : {}),
            clientMode: "desktop-continuous" as const,
          }
        : normalizeLegacyContext(tabId);
      if (options?.windowId !== undefined) owner.windowId = options.windowId;
      tab = {
        tabId,
        owner,
        cdpAttached: false,
        guestLifecycle: "detached",
        pendingCdpCommands: 0,
        guestGeneration: 0,
        hasAttachedGuest: false,
        rebindRequested: false,
        lifecycle: "active",
        origin: options?.workspaceKey ? "user" : "agent",
        claimable: Boolean(options?.workspaceKey && options.sessionId?.trim()),
        ...(options?.workspaceKey ? { userOwner: { ...owner } } : {}),
        active: false,
        loading: false,
        mediaActive: false,
        cachedUrl: "",
        cachedTitle: "",
        cachedFaviconUrl: null,
        openedAt: deps.now(),
      };
      state.tabs.set(tabId, tab);
      deps.registerTabResidency(tab, options?.active === true);
    }
    if (tab.lifecycle === "closed") {
      state.log?.(`[browser-use] attachGuest rejected tabId=${tabId} reason=closed`);
      return { ok: false, reason: "closed", recoveryRequested: false };
    }
    if (options?.windowId !== undefined && tab.owner.windowId !== options.windowId) {
      state.log?.(
        `[browser-use] attachGuest rejected tabId=${tabId} reason=window-mismatch expected=${tab.owner.windowId} actual=${options.windowId}`,
      );
      return { ok: false, reason: "window-mismatch", recoveryRequested: false };
    }
    if (options?.workspaceKey && tab.owner.workspaceKey !== options.workspaceKey) {
      state.log?.(`[browser-use] attachGuest rejected tabId=${tabId} reason=workspace-mismatch`);
      return rejectGuestAttach(tab, guest, "workspace-mismatch");
    }
    if (options?.sessionId && tab.owner.sessionId !== options.sessionId) {
      // renderer 的迟到 dom-ready 不能用另一个对话的 ownership 复用既有 tabId。
      // window/workspace 相同也必须拒绝，避免 guest 被跨对话替换后绕过 openTabs 隔离。
      state.log?.(`[browser-use] attachGuest rejected tabId=${tabId} reason=session-mismatch`);
      return rejectGuestAttach(tab, guest, "session-mismatch");
    }
    if ((tab.owner.remoteSessionId ?? "") !== (options?.remoteSessionId ?? "")) {
      // remote owner 过去只在 renderer 主动提供 remoteSessionId 时校验，缺失值会
      // fail-open；远程重连后的旧 tab 因而可能被新 runtime attach。
      state.log?.(
        `[browser-use] attachGuest rejected tabId=${tabId} reason=remote-session-mismatch`,
      );
      return rejectGuestAttach(tab, guest, "remote-session-mismatch");
    }

    const residency = state.residencyCoordinator.get(tabId);
    const rejectsNewGuest =
      tab.guest !== guest &&
      (residency?.residency === "suspended" || residency?.residency === "suspend-pending");
    if (rejectsNewGuest) {
      // 恢复 timeout 已回滚后，旧 generation 的迟到 guest 原来仍会绕过 restoring
      // 校验并重新占用 tab。suspended/pending 只允许当前旧 guest 重复上报，不接受新 attach。
      state.log?.(
        `[browser-use] attachGuest rejected tabId=${tabId} reason=residency-${residency.residency}`,
      );
      closeGuestWebContents(tab, guest);
      return { ok: false, reason: "residency-suspended", recoveryRequested: false };
    }
    if (
      residency?.residency === "restoring" &&
      !state.residencyCoordinator.markAttached(
        tabId,
        options?.active === true,
        options?.residencyGeneration,
      )
    ) {
      state.log?.(
        `[browser-use] attachGuest rejected tabId=${tabId} reason=residency-generation-mismatch expected=${residency.generation} actual=${options?.residencyGeneration ?? "missing"}`,
      );
      closeGuestWebContents(tab, guest);
      return { ok: false, reason: "residency-generation-mismatch", recoveryRequested: false };
    }
    const isSameGuest = tab.guest === guest;
    if (residency?.residency === "restoring") {
      // 恢复态 src 使用不会提交 document 的延迟 protocol；scope/generation 校验通过后
      // 终止 provisional request，确保 restoreGuestState 创建唯一首次有效导航。
      try {
        guest.stop();
      } catch (error) {
        emitBrowserWarn(
          state,
          `browser tab provisional navigation stop failed tabId=${tabId}`,
          error,
        );
      }
    }
    if (tab.guest && !isSameGuest) deps.detachGuest(tab);
    if (!isSameGuest) state.guestRecoveryFlights.delete(tab.tabId);

    // detachGuest 会从仍存活的旧 guest 读取最后 URL；恢复判定必须放在它之后，避免 renderer
    // 尚未来得及上报 residency 时，把刚刚发生过的导航误判成没有可恢复事实。
    const rebindReason = tab.attachFailure;
    const shouldRestoreAfterRebind =
      tab.hasAttachedGuest &&
      !isSameGuest &&
      rebindReason !== undefined &&
      rebindReason !== "residency-suspended" &&
      rebindReason !== "residency-generation-mismatch" &&
      tab.cachedUrl.trim() !== "" &&
      tab.cachedUrl !== "about:blank";

    let cdpAttached = false;
    try {
      if (!guest.debugger.isAttached()) guest.debugger.attach("1.3");
      cdpAttached = guest.debugger.isAttached();
    } catch {
      cdpAttached = safeBool(() => guest.debugger.isAttached(), false);
    }
    tab.guest = guest;
    tab.cdpAttached = cdpAttached;
    tab.guestLifecycle = "attached";
    tab.guestTeardownFlight = undefined;
    if (!isSameGuest) tab.guestGeneration += 1;
    tab.hasAttachedGuest = true;
    tab.attachFailure = undefined;
    tab.rebindRequested = false;
    if (cdpAttached) deps.scheduleGuestCdpIdleRelease(tab);
    // 恢复期新 guest 的初始 URL 是 about:blank。若在 pageState/restoreUrl 消费前
    // 覆盖 logical cache，损坏快照会错误降级到空白页，三类事实全缺失的 orphan 也无法识别。
    if (residency?.residency !== "restoring" && !shouldRestoreAfterRebind) {
      tab.cachedUrl = safeStr(() => guest.getURL(), tab.cachedUrl);
      tab.cachedTitle = safeStr(() => guest.getTitle(), tab.cachedTitle);
    }
    if (options?.active === true) {
      tab.active = true;
      if (!tab.claimable) deps.selectTab(tab, false);
      deps.maybeRestoreBackgroundViewport(tab);
    } else if (options?.active === false) {
      tab.active = false;
      state.residencyCoordinator.report(tab.tabId, { selected: false, visible: false });
      if (state.activeTabByScope.get(scopeKey(tab.owner)) === tabId) {
        state.activeTabByScope.delete(scopeKey(tab.owner));
      }
    }
    state.log?.(
      `[browser-use] attachGuest tabId=${tabId} windowId=${tab.owner.windowId} cdp=${cdpAttached}`,
    );

    guest.once("destroyed", () => {
      const current = state.tabs.get(tabId);
      if (current?.guest === guest) {
        deps.detachGuest(current);
        requestGuestRebind(current, "guest-destroyed");
      }
    });
    // 放在其余接线之前：后面几个 setup 在 guest 已销毁时可能同步抛错并跳过剩余接线，
    // 而这是唯一能关闭 UAF 窗口的监听，不该被别的接线牵连。
    if (!isSameGuest) deps.setupCdpCrashGuard(tab, guest);
    if (!isSameGuest) deps.setupDialogTracking(tab, guest);
    if (!isSameGuest) deps.setupDownloadTracking(tab, guest);
    if (!isSameGuest) deps.setupActivityTracking(tab, guest);
    if (!isSameGuest) deps.applyViewportOverride(tab);
    if (tab.viewportOverride) {
      // Agent 可能在 renderer 完成自动打开前就发出 viewport 事件；guest attach 后重放一次，
      // 保证刚挂载的自由尺寸 UI 不会漏掉 main → renderer 的一次性同步。
      state.onViewportChanged?.({ ...tab.viewportOverride }, tab.owner, tab.tabId);
    }
    if (options?.active !== false && state.visibilityByScope.get(scopeKey(tab.owner)) === true) {
      // visibilityByScope 表示整个 browser scope 可见，不表示本次 attach 的 tab
      // 被选中。把 inactive guest 也回放为 visible=true 会让 renderer 在用户切换后
      // 又激活旧 tab；关闭后迟到的同类事件还会复活 tab shell。只有非 inactive attach 才能
      // 沿用 scope 可见性，显式选中仍由 selectTab/browserVisibilitySet 通知。
      state.onVisibilityChanged?.(true, tab.owner, tab.tabId);
    }
    if (shouldRestoreAfterRebind) {
      // guest-destroyed 只重放 Ready 时，新 guest 的初始 URL 是 about:blank；若直接
      // 将它标记为可用，renderer 又不会重新消费已应用过的 initialUrl，右侧面板就永久停在空白页。
      // 这里沿用已有 pageState → restoreUrl 恢复逻辑，并以 tab 级 flight 串住后续命令。
      const recoveryFlight = deps.restoreReboundGuest(tab, guest);
      state.guestRecoveryFlights.set(tab.tabId, recoveryFlight);
      const clearRecoveryFlight = () => {
        if (state.guestRecoveryFlights.get(tab.tabId) === recoveryFlight) {
          state.guestRecoveryFlights.delete(tab.tabId);
        }
      };
      void recoveryFlight.then(clearRecoveryFlight, clearRecoveryFlight);
    }
    resolveWaiters(tabId, guest);
    if (residency?.residency !== "restoring") {
      state.residencyCoordinator.markAttached(tabId, options?.active === true);
    }
    void deps.persistShell(tab);
    return { ok: true, guestGeneration: tab.guestGeneration };
  }

  /** Renderer 自由尺寸交互回写；发送方窗口由 IPC 层绑定，不能跨窗口修改其它 tab。 */
  async function updateViewportFromRenderer(
    tabId: string,
    viewport: BrowserViewportSize | null,
    windowId: number,
  ): Promise<void> {
    const tab = state.tabs.get(tabId);
    if (!tab || tab.lifecycle === "closed" || tab.owner.windowId !== windowId) {
      throw new Error(`browser tab '${tabId}' is unavailable for viewport update`);
    }
    if (viewport) {
      assertViewportOverride(viewport);
      await deps.setTabViewport(tab, viewport);
      return;
    }
    await deps.resetTabViewport(tab);
  }

  function getTabOwner(tabId: string): BrowserGuestExecutionContext | null {
    const owner = state.tabs.get(tabId)?.owner;
    return owner ? { ...owner } : null;
  }

  /** 根据 guest WebContents 反查受控 tab，供 webview popup 事件保留原始 session scope。 */
  function getTabOwnerByWebContentsId(
    webContentsId: number,
  ): (BrowserGuestExecutionContext & { tabId: string }) | null {
    for (const tab of state.tabs.values()) {
      if (tab.guest?.id === webContentsId && tab.lifecycle !== "closed") {
        return { ...tab.owner, tabId: tab.tabId };
      }
    }
    return null;
  }

  return {
    listGuestWebContentsIds,
    attachGuest,
    updateViewportFromRenderer,
    getTabOwner,
    getTabOwnerByWebContentsId,
    ensureGuest,
    waitForGuest,
    resolveWaiters,
    closeGuestWebContents,
  };
}
