import { randomUUID } from "node:crypto";
import {
  DEFAULT_AGENT_BROWSER_VIEWPORT,
  type BrowserCommandResult,
  type BrowserResponseMeta,
  type BrowserTabSummary,
  type BrowserUserTabInfo,
  type BrowserViewportSize,
} from "@nibi/shared";
import {
  isBrowserViewportSize,
  normalizeBackgroundViewport,
  ownedBySession,
  safeBool,
  safeStr,
  sameScope,
  sanitizeBrowserMetaUrl,
  scopeKey,
} from "./helpers.js";
import {
  DEFAULT_BACKGROUND_BROWSER_VIEWPORT,
  TAB_CONTEXT_RECOVERY_HINT,
  type BrowserGuestState,
  type InternalExecutionContext,
  type ManagedTab,
  type RunningRequest,
} from "./types.js";

export interface TabOwnershipOps {
  markClosedTabId(tabId: string): void;
  now(): number;
  resolveTab(context: InternalExecutionContext, explicitTabId?: string): ManagedTab | undefined;
  createTab(
    context: InternalExecutionContext,
    preferredTabId?: string,
    makeDefault?: boolean,
  ): ManagedTab;
  ownedTabs(context: InternalExecutionContext): ManagedTab[];
  canClaimUserTab(tab: ManagedTab, context: InternalExecutionContext): boolean;
  openUserTabs(context: InternalExecutionContext): ManagedTab[];
  claimTab(tab: ManagedTab, context: InternalExecutionContext): ManagedTab;
  selectTab(tab: ManagedTab, notifyRenderer: boolean): void;
  releaseToUser(tab: ManagedTab): void;
  finalizeTabs(
    context: InternalExecutionContext,
    keep: Map<string, "handoff" | "deliverable">,
  ): void;
  summary(tab: ManagedTab): Promise<BrowserTabSummary>;
  readTabViewport(tab: ManagedTab): Promise<BrowserViewportSize>;
  userTabInfo(tab: ManagedTab): BrowserUserTabInfo;
  withMeta(
    result: BrowserCommandResult,
    context: InternalExecutionContext,
    tab?: ManagedTab,
    lifecycleOverride?: BrowserResponseMeta["lifecycle"],
  ): BrowserCommandResult;
  cancelledOrUnavailable(
    context: InternalExecutionContext,
    running: RunningRequest,
    startedAt: number,
    tab: ManagedTab,
  ): BrowserCommandResult;
  unavailableTabResult(
    context: InternalExecutionContext,
    tabId: string | undefined,
    startedAt: number,
  ): BrowserCommandResult;
  cancelledResult(
    context: InternalExecutionContext,
    dispatched: boolean,
    startedAt: number,
  ): BrowserCommandResult;
  abortRequest(requestId: string, context: InternalExecutionContext): boolean;
}

export function createTabOwnershipOps(
  state: BrowserGuestState,
  deps: {
    registerTabResidency: (tab: ManagedTab, visible: boolean) => void;
    persistShell: (tab: ManagedTab) => Promise<void>;
    maybeRestoreBackgroundViewport: (tab: ManagedTab) => void;
    applyBackgroundViewportFallback: (
      tab: ManagedTab,
      viewport: BrowserViewportSize,
    ) => Promise<void>;
  },
): TabOwnershipOps {
  function now(): number {
    return state.residencyOptions.now?.() ?? Date.now();
  }

  function markClosedTabId(tabId: string): void {
    const MAX_CLOSED_TAB_IDS = 2_000;
    if (state.closedTabIds.has(tabId)) {
      state.closedTabIds.delete(tabId);
    } else if (state.closedTabIds.size >= MAX_CLOSED_TAB_IDS) {
      const oldest = state.closedTabIds.values().next();
      if (!oldest.done) state.closedTabIds.delete(oldest.value);
    }
    state.closedTabIds.add(tabId);
  }

  function ownedTabs(context: InternalExecutionContext): ManagedTab[] {
    return [...state.tabs.values()].filter(
      (tab) => tab.lifecycle !== "closed" && sameScope(tab.owner, context),
    );
  }

  function canClaimUserTab(tab: ManagedTab, context: InternalExecutionContext): boolean {
    return (
      tab.origin === "user" &&
      tab.claimable &&
      tab.lifecycle !== "closed" &&
      ownedBySession(tab.owner, context)
    );
  }

  function hasDiscoverableUserPage(tab: ManagedTab): boolean {
    const url = tab.guest
      ? safeStr(() => tab.guest!.getURL(), tab.cachedUrl).trim()
      : tab.cachedUrl.trim();
    // 已 mount 的 human webview 在首次导航前会以 about:blank/空 URL ready。
    // 这只是 UI 占位态，不是可供 agent 认领的用户页面；受控 tabs.list() 不受此过滤影响。
    return url.length > 0 && url !== "about:blank";
  }

  function openUserTabs(context: InternalExecutionContext): ManagedTab[] {
    return [...state.tabs.values()]
      .filter((tab) => canClaimUserTab(tab, context) && hasDiscoverableUserPage(tab))
      .sort((left, right) => Number(right.active) - Number(left.active));
  }

  function selectTab(tab: ManagedTab, notifyRenderer: boolean): void {
    const key = scopeKey(tab.owner);
    // 同一 browser scope 最多只能有一个 active tab；旧 attach 路径只把新 tab 设为 active，
    // 没有清掉旧 tab.active，导致 tabs.list() 可能同时返回多个 active=true。
    for (const candidate of state.tabs.values()) {
      if (!sameScope(candidate.owner, tab.owner)) continue;
      candidate.active = candidate.tabId === tab.tabId;
      state.residencyCoordinator.report(candidate.tabId, {
        selected: candidate.tabId === tab.tabId,
      });
    }
    state.activeTabByScope.set(key, tab.tabId);
    if (!notifyRenderer) return;
    state.visibilityByScope.set(key, true);
    state.onVisibilityChanged?.(true, tab.owner, tab.tabId);
    // activateTab / claim 都以 selectTab(tab, true) 收口；attach 路径走 notifyRenderer=false
    // 且已自行调用恢复，不会重复。
    deps.maybeRestoreBackgroundViewport(tab);
  }

  function claimTab(tab: ManagedTab, context: InternalExecutionContext): ManagedTab {
    if (!canClaimUserTab(tab, context)) return tab;
    tab.owner = { ...context };
    tab.claimable = false;
    // claim 只接管所有权，不改激活态；未激活的
    // human tab webview 不产帧，被 claim 后截图的 prepare 握手 3s 超时（renderer ready
    // 永不到来）。claim 即激活：与 activateTab 相同的 selectTab(tab, true) 语义——前台
    // scope 展开对应 view，后台 scope 只记录激活态，不抢用户当前会话焦点。
    selectTab(tab, true);
    state.log?.(
      `[browser-use] claim human tab tabId=${tab.tabId} windowId=${context.windowId} sessionId=${context.sessionId}`,
    );
    return tab;
  }

  function releaseToUser(tab: ManagedTab): void {
    if (tab.claimable) return;
    if (!tab.userOwner) {
      tab.userOwner = {
        ...tab.owner,
        requestId: `unclaimed:${randomUUID()}`,
        // 释放后必须脱离原 controlled browser scope，否则同 session 的 tabs.list() 仍会把
        // user tab 当作受控 tab；sessionId/workspaceKey 保留，供 owner session 显式重新 claim。
        browserId: "unclaimed-iab",
        browserGeneration: 0,
        turnId: undefined,
      };
    }
    const claimedScope = scopeKey(tab.owner);
    if (state.activeTabByScope.get(claimedScope) === tab.tabId) {
      state.activeTabByScope.delete(claimedScope);
    }
    if (state.defaultTabByScope.get(claimedScope) === tab.tabId) {
      state.defaultTabByScope.delete(claimedScope);
    }
    tab.owner = { ...tab.userOwner };
    tab.origin = "user";
    tab.claimable = true;
    tab.lifecycle = "active";
  }

  function finalizeTabs(
    context: InternalExecutionContext,
    keep: Map<string, "handoff" | "deliverable">,
  ): void {
    // 产品语义：IAB tab 在当前 Nibi 进程内默认持久。keep 是状态标记集合，不是清理白名单；
    // 遗漏的 tab 不能当成临时页关闭：模型未显式 close 时用户页面会在 turn end 消失。
    for (const tab of state.tabs.values()) {
      if (!sameScope(tab.owner, context)) continue;
      const status = keep.get(tab.tabId);
      if (status === "handoff") tab.lifecycle = status;
      else if (status === "deliverable") {
        tab.lifecycle = status;
        releaseToUser(tab);
      }
    }
  }

  function createTab(
    context: InternalExecutionContext,
    preferredTabId?: string,
    makeDefault = false,
  ): ManagedTab {
    const tabId = preferredTabId ?? `iab-tab:${randomUUID()}`;
    const existing = state.tabs.get(tabId);
    if (existing && existing.lifecycle !== "closed" && sameScope(existing.owner, context)) {
      return existing;
    }
    const tab: ManagedTab = {
      tabId,
      owner: { ...context },
      cdpAttached: false,
      guestLifecycle: "detached",
      pendingCdpCommands: 0,
      guestGeneration: 0,
      hasAttachedGuest: false,
      rebindRequested: false,
      lifecycle: "active",
      origin: "agent",
      claimable: false,
      active: false,
      loading: false,
      mediaActive: false,
      cachedUrl: "",
      cachedTitle: "",
      cachedFaviconUrl: null,
      openedAt: now(),
      // 模型创建路径（显式 newTab 与无 tab 时的隐式创建）默认使用桌面自由尺寸。
      // viewport 属于 tab 创建事实；claim、activate、navigate 只复用已有 tab，不能再次套默认值。
      viewportOverride: { ...DEFAULT_AGENT_BROWSER_VIEWPORT },
    };
    state.tabs.set(tabId, tab);
    deps.registerTabResidency(tab, false);
    void deps.persistShell(tab);
    if (makeDefault) state.defaultTabByScope.set(scopeKey(context), tabId);
    return tab;
  }

  function resolveTab(
    context: InternalExecutionContext,
    explicitTabId?: string,
  ): ManagedTab | undefined {
    if (explicitTabId) {
      const explicit = state.tabs.get(explicitTabId);
      if (!explicit || explicit.lifecycle === "closed" || !sameScope(explicit.owner, context)) {
        return undefined;
      }
      return explicit;
    }
    const key = scopeKey(context);
    const activeId = state.activeTabByScope.get(key);
    const active = activeId ? state.tabs.get(activeId) : undefined;
    if (active && active.lifecycle !== "closed" && sameScope(active.owner, context)) return active;
    const defaultId = state.defaultTabByScope.get(key);
    const existingDefault = defaultId ? state.tabs.get(defaultId) : undefined;
    if (
      existingDefault &&
      existingDefault.lifecycle !== "closed" &&
      sameScope(existingDefault.owner, context)
    ) {
      return existingDefault;
    }
    // 后台会话（renderer 只上报 active:false）且 tab 由显式 newTab 创建时，activeTabByScope 与
    // defaultTabByScope 都是空的。这里必须复用该 scope 最近存活的 tab，否则不带 tabId 的命令会
    // 凭空再开一个空 tab，也会让 tabs.list() 报的 active 与实际落点不一致。
    const recent = ownedTabs(context).at(-1);
    if (recent) return recent;
    return createTab(context, context.legacy ? context.sessionId : undefined, true);
  }

  /**
   * tabs.list() 里 active 的唯一判定。语义是「不带 tabId 的命令会落到哪个 tab」，与 resolveTab
   * 对齐，而不是「UI 当前是否可见」——可见性有独立的 browserVisibilitySet/Get 通道。
   *
   * 必须带回退：会话在后台跑时 renderer 的 isVisible 恒为 false，只会上报
   * attachGuest({active:false})，scope 内没有任何 tab 自报 active，activeTabByScope 也是空的。
   * CLI 的 turn-end 自动截图用 tabs.find(t => t.active === true) 寻址且没有回退，于是静默跳过，
   * 用户侧表现为后台会话结束时没有截图。回退到该 scope 最近存活的 tab（与 browserVisibilitySet
   * 和 CLI 侧 tabs.selected() 的 at(-1) 回退一致）后，list 报的 active 与命令落点重新一致。
   */
  function effectiveActiveTabId(owner: InternalExecutionContext): string | undefined {
    const key = scopeKey(owner);
    const activeId = state.activeTabByScope.get(key);
    const activeTab = activeId ? state.tabs.get(activeId) : undefined;
    if (activeTab && activeTab.lifecycle !== "closed") return activeId;
    // human tab 在 claim 前只置 tab.active、不进 activeTabByScope；这种自报 active 优先于回退，
    // 且一旦命中就不再往下走，保证同 scope 只有一个 active=true。
    for (const tab of state.tabs.values()) {
      if (tab.active && tab.lifecycle !== "closed" && sameScope(tab.owner, owner)) return tab.tabId;
    }
    return ownedTabs(owner).at(-1)?.tabId;
  }

  async function readTabViewport(tab: ManagedTab): Promise<BrowserViewportSize> {
    if (tab.viewportOverride) return { ...tab.viewportOverride };
    if (tab.backgroundViewportFallback) {
      // 前台 tab 不应停留在外台 fallback 尺寸：readTabViewport 的「fallback 存在即短路」
      // 会让残留自我强化（页面钉死在后台尺寸，窗口 resize/全屏
      // 都不跟随）。即使两个前台信号（selectTab / reportResidency）都丢失，前台 tab 的
      // 下一次 viewport 读取也必须自愈；本次仍返回 fallback，恢复在 mutation 队列中随后完成。
      if (tab.active) {
        deps.maybeRestoreBackgroundViewport(tab);
      }
      return { ...tab.backgroundViewportFallback };
    }
    if (!tab.guest || safeBool(() => tab.guest!.isDestroyed(), true)) {
      return { ...DEFAULT_BACKGROUND_BROWSER_VIEWPORT };
    }
    const value = await tab.guest.executeJavaScript(
      "({ width: window.innerWidth, height: window.innerHeight })",
    );
    if (isBrowserViewportSize(value)) {
      state.naturalViewportByWindow.set(tab.owner.windowId, { ...value });
      return value;
    }
    // 后台 session 的 Browser pane 会保留 guest 但通过 display:none 隐藏，首次
    // tabs.new() 仍能 dom-ready/attach，却只得到 0×0 viewport。隐藏是展示状态，不能阻断
    // 后台 Browser 执行；临时复用同窗口最近自然尺寸，重新前台后再清除 CDP override。
    const fallback = normalizeBackgroundViewport(
      state.naturalViewportByWindow.get(tab.owner.windowId) ?? DEFAULT_BACKGROUND_BROWSER_VIEWPORT,
    );
    await deps.applyBackgroundViewportFallback(tab, fallback);
    state.log?.(
      `[browser-use] applied background viewport fallback tabId=${tab.tabId} width=${fallback.width} height=${fallback.height}`,
    );
    return { ...fallback };
  }

  async function summary(tab: ManagedTab): Promise<BrowserTabSummary> {
    // guest 重绑恢复尚未完成时，替代 guest 仍可能报告 about:blank；各状态读取点
    // 都必须保留 logical cache，不能让临时 guest URL 覆盖后续恢复事实。
    if (tab.guest && !state.guestRecoveryFlights.has(tab.tabId)) {
      tab.cachedUrl = safeStr(() => tab.guest!.getURL(), tab.cachedUrl);
      tab.cachedTitle = safeStr(() => tab.guest!.getTitle(), tab.cachedTitle);
    }
    return {
      tabId: tab.tabId,
      url: tab.cachedUrl,
      title: tab.cachedTitle,
      viewport: await readTabViewport(tab),
      ...(effectiveActiveTabId(tab.owner) === tab.tabId ? { active: true } : {}),
      ...(tab.lifecycle === "deliverable" || tab.lifecycle === "handoff"
        ? { lifecycle: tab.lifecycle }
        : {}),
    };
  }

  function userTabInfo(tab: ManagedTab): BrowserUserTabInfo {
    if (tab.guest && !state.guestRecoveryFlights.has(tab.tabId)) {
      tab.cachedUrl = safeStr(() => tab.guest!.getURL(), tab.cachedUrl);
      tab.cachedTitle = safeStr(() => tab.guest!.getTitle(), tab.cachedTitle);
    }
    return {
      id: tab.tabId,
      ...(tab.cachedUrl ? { url: tab.cachedUrl } : {}),
      ...(tab.cachedTitle ? { title: tab.cachedTitle } : {}),
    };
  }

  function withMeta(
    result: BrowserCommandResult,
    context: InternalExecutionContext,
    tab?: ManagedTab,
    lifecycleOverride?: BrowserResponseMeta["lifecycle"],
  ): BrowserCommandResult {
    const openTabs = ownedTabs(context);
    const currentUrl = tab
      ? sanitizeBrowserMetaUrl(
          tab.guest ? safeStr(() => tab.guest!.getURL(), tab.cachedUrl) : tab.cachedUrl,
        )
      : undefined;
    const meta: BrowserResponseMeta = {
      browserUse: true,
      backendType: "iab",
      browserId: context.browserId,
      browserGeneration: context.browserGeneration,
      openTabIds: openTabs.map((candidate) => candidate.tabId),
      ...(tab ? { tabId: tab.tabId } : {}),
      ...(currentUrl ? { currentUrl } : {}),
      ...(lifecycleOverride
        ? { lifecycle: lifecycleOverride }
        : tab
          ? { lifecycle: tab.lifecycle }
          : {}),
    };
    return { ...result, meta };
  }

  function cancelledResult(
    _context: InternalExecutionContext,
    dispatched: boolean,
    startedAt: number,
  ): BrowserCommandResult {
    return {
      ok: false,
      error: {
        code: "cancelled",
        message: dispatched
          ? "browser request cancelled after backend dispatch; side effects may have occurred"
          : "browser request cancelled before backend dispatch",
        sideEffect: dispatched ? "uncertain" : "none",
      },
      elapsedMs: Date.now() - startedAt,
    };
  }

  function cancelledOrUnavailable(
    context: InternalExecutionContext,
    running: RunningRequest,
    startedAt: number,
    tab: ManagedTab,
  ): BrowserCommandResult {
    if (running.controller.signal.aborted) {
      return withMeta(cancelledResult(context, running.dispatched, startedAt), context, tab);
    }
    return withMeta(
      {
        ok: false,
        error: {
          code: "backend_unavailable",
          message: "browser guest not attached (webview not ready)",
        },
        elapsedMs: Date.now() - startedAt,
      },
      context,
      tab,
    );
  }

  function unavailableTabResult(
    context: InternalExecutionContext,
    tabId: string | undefined,
    startedAt: number,
  ): BrowserCommandResult {
    return withMeta(
      {
        ok: false,
        error: {
          code: "backend_unavailable",
          message: tabId
            ? `browser tab '${tabId}' is not visible in the current context. ${TAB_CONTEXT_RECOVERY_HINT}`
            : "browser tab is unavailable",
        },
        elapsedMs: Date.now() - startedAt,
      },
      context,
    );
  }

  function abortRequest(requestId: string, context: InternalExecutionContext): boolean {
    const request = state.runningRequests.get(requestId);
    // requestId 是 correlation id，不是授权凭证；取消也必须服从完整 IAB scope。
    if (!request || !sameScope(request.context, context)) return false;
    request.controller.abort(new DOMException("aborted", "AbortError"));
    return true;
  }

  return {
    markClosedTabId,
    now,
    resolveTab,
    createTab,
    ownedTabs,
    canClaimUserTab,
    openUserTabs,
    claimTab,
    selectTab,
    releaseToUser,
    finalizeTabs,
    summary,
    readTabViewport,
    userTabInfo,
    withMeta,
    cancelledOrUnavailable,
    unavailableTabResult,
    cancelledResult,
    abortRequest,
  };
}
