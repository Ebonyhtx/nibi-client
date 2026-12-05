import { randomUUID } from "node:crypto";
import type {
  BrowserViewCloseTabRequest,
  BrowserViewResidencyReportPayload,
  BrowserViewResidencyTransitionPayload,
  BrowserViewRestoredTabShell,
} from "@nibi/shared";
import { resolveBrowserLocalPreviewNavigation } from "../../browserLocalPreview/index.js";
import type { BrowserTabShellRecord } from "../browserTabRecoveryStore.js";
import type { BrowserTabResidencyRecord } from "../browserTabResidencyCoordinator.js";
import {
  emitBrowserWarn,
  ownedBySession,
  safeBool,
  safeStr,
  scopeKey,
  suspendAckKey,
  toRestoredShell,
  waitForPromiseWithSignal,
} from "./helpers.js";
import type {
  BrowserGuestState,
  GuestWebContents,
  InternalExecutionContext,
  ManagedTab,
  TabLifecycle,
} from "./types.js";

export interface ResidencyAndRecoveryOps {
  registerTabResidency(
    tab: ManagedTab,
    visible: boolean,
    residency?: BrowserTabResidencyRecord["residency"],
    lastSelectedAt?: number | null,
  ): void;
  closeTabForLimit(record: BrowserTabResidencyRecord): Promise<boolean>;
  reportResidency(payload: BrowserViewResidencyReportPayload & { windowId: number }): Promise<void>;
  acknowledgeSuspend(payload: { tabId: string; generation: number; windowId: number }): void;
  closeTabFromRenderer(payload: BrowserViewCloseTabRequest & { windowId: number }): Promise<void>;
  whenRecoveryIdle(): Promise<void>;
  ensureResidentFromRenderer(
    payload: BrowserViewCloseTabRequest & { windowId: number },
  ): Promise<void>;
  restoreTabs(payload: {
    windowId: number;
    workspaceKey: string;
    remoteSessionId?: string;
    sessionId?: string;
  }): Promise<BrowserViewRestoredTabShell[]>;
  restoreSuspendedGuest(tab: ManagedTab, signal: AbortSignal): Promise<GuestWebContents | null>;
  restoreReboundGuest(tab: ManagedTab, guest: GuestWebContents): Promise<GuestWebContents | null>;
  persistShell(tab: ManagedTab): Promise<void>;
  closeTabDurably(tab: ManagedTab, notifyRenderer?: boolean): Promise<void>;
  closeSessionTabs(context: InternalExecutionContext): Promise<void>;
  releaseTabResources(tab: ManagedTab): void;
  closeTab(tab: ManagedTab, notifyRenderer?: boolean): void;
  setupActivityTracking(tab: ManagedTab, guest: GuestWebContents): void;
  refreshRuntimeProtection(tabId: string): void;
}

export function createResidencyAndRecoveryOps(
  state: BrowserGuestState,
  deps: {
    now: () => number;
    markClosedTabId: (tabId: string) => void;
    selectTab: (tab: ManagedTab, notifyRenderer: boolean) => void;
    maybeRestoreBackgroundViewport: (tab: ManagedTab) => void;
    abortRecordings: (
      predicate: (entry: import("./types.js").BrowserRecordingEntry) => boolean,
      reason: string,
    ) => void;
    resolveWaiters: (tabId: string, guest: GuestWebContents | null) => void;
    detachAndCloseGuest: (tab: ManagedTab) => void;
    finishDownloadWaiter: (
      tabId: string,
      waiter: import("./types.js").DownloadWaiter,
      downloadId: string | null,
    ) => void;
    waitForGuest: (tabId: string, signal?: AbortSignal) => Promise<GuestWebContents | null>;
    ensureGuest: (tab: ManagedTab, signal: AbortSignal) => Promise<GuestWebContents | null>;
  },
): ResidencyAndRecoveryOps {
  function hasRunningRequestForTab(tabId: string): boolean {
    return [...state.runningRequests.values()].some((request) => request.tabId === tabId);
  }

  function isTabCaptureActive(tab: ManagedTab): boolean {
    return (
      state.inFlightScreenshots.has(tab.tabId) ||
      [...state.recordings.values()].some(
        (entry) => entry.tabId === tab.tabId && entry.status === "running",
      ) ||
      safeBool(() => tab.guest?.isBeingCaptured?.() ?? false, false)
    );
  }

  function hasPendingDownloadForTab(tabId: string): boolean {
    return [...state.downloads.values()].some(
      (record) => record.tabId === tabId && record.state === "pending",
    );
  }

  function refreshRuntimeProtection(tabId: string): void {
    const tab = state.tabs.get(tabId);
    if (!tab) return;
    state.residencyCoordinator.report(tabId, {
      loading: tab.loading,
      operationActive: hasRunningRequestForTab(tabId),
      captureActive: isTabCaptureActive(tab),
      audible: safeBool(() => tab.guest?.isCurrentlyAudible?.() ?? false, false),
      mediaActive: tab.mediaActive,
      downloadActive: hasPendingDownloadForTab(tabId),
    });
  }

  function registerTabResidency(
    tab: ManagedTab,
    visible: boolean,
    residency: BrowserTabResidencyRecord["residency"] = visible
      ? "live-visible"
      : "live-background",
    lastSelectedAt: number | null = null,
  ): void {
    state.residencyCoordinator.upsert({
      tabId: tab.tabId,
      windowId: tab.owner.windowId,
      sessionId: tab.owner.sessionId,
      residency,
      guestAttached: Boolean(tab.guest && !safeBool(() => tab.guest!.isDestroyed(), true)),
      openedAt: tab.openedAt,
      lastActivityAt: tab.openedAt,
      lastSelectedAt,
      preferred: visible,
      currentTask: false,
      selected: visible,
      visible,
      operationActive: false,
      captureActive: false,
      audible: false,
      mediaActive: false,
      loading: false,
      downloadActive: false,
    });
  }

  async function persistShell(tab: ManagedTab): Promise<void> {
    const store = state.residencyOptions.recoveryStore;
    if (!store || tab.lifecycle === "closed") return;
    const residency = state.residencyCoordinator.get(tab.tabId);
    const record: BrowserTabShellRecord = {
      schemaVersion: 1,
      tabId: tab.tabId,
      windowBindingId: null,
      workspaceKey: tab.owner.workspaceKey,
      ...(tab.owner.remoteSessionId ? { remoteSessionId: tab.owner.remoteSessionId } : {}),
      sessionId: tab.owner.sessionId,
      browserId: tab.owner.browserId,
      browserGeneration: tab.owner.browserGeneration,
      origin: tab.origin,
      lifecycle: tab.lifecycle,
      restoreUrl: tab.cachedUrl || null,
      title: tab.cachedTitle || null,
      faviconUrl: tab.cachedFaviconUrl,
      viewport: tab.viewportOverride ? { ...tab.viewportOverride } : null,
      openedAt: tab.openedAt,
      lastSelectedAt: residency?.lastSelectedAt ?? null,
      updatedAt: deps.now(),
    };
    try {
      await store.upsert(record);
    } catch (error) {
      emitBrowserWarn(state, `browser tab shell persist failed tabId=${tab.tabId}`, error);
    }
  }

  async function removeTabRecovery(tab: ManagedTab): Promise<void> {
    await state.residencyOptions.recoveryStore?.remove(tab.tabId);
  }

  function releaseTabResources(tab: ManagedTab): void {
    // tab 已不可再执行命令；不必为一个可能永久不回包的旧 CDP capture 保留 manager 引用。
    state.inFlightScreenshots.delete(tab.tabId);
    state.abandonedScreenshotCaptures.delete(tab.tabId);
    deps.resolveWaiters(tab.tabId, null);
    deps.detachAndCloseGuest(tab);
    for (const [downloadId, record] of state.downloads) {
      if (record.tabId === tab.tabId) state.downloads.delete(downloadId);
    }
    state.queuedDownloads.delete(tab.tabId);
    let waiter = state.downloadWaiters.get(tab.tabId)?.[0];
    while (waiter) {
      deps.finishDownloadWaiter(tab.tabId, waiter, null);
      waiter = state.downloadWaiters.get(tab.tabId)?.[0];
    }
    const key = scopeKey(tab.owner);
    if (state.activeTabByScope.get(key) === tab.tabId) state.activeTabByScope.delete(key);
    if (state.defaultTabByScope.get(key) === tab.tabId) state.defaultTabByScope.delete(key);
    state.residencyCoordinator.remove(tab.tabId);
    state.restoredTabClaims.delete(tab.tabId);
    state.tabs.delete(tab.tabId);
  }

  function closeTab(tab: ManagedTab, notifyRenderer = true): void {
    if (tab.lifecycle === "closed") return;
    deps.abortRecordings((entry) => entry.tabId === tab.tabId, "tab closed");
    tab.lifecycle = "closed";
    deps.markClosedTabId(tab.tabId);
    releaseTabResources(tab);
    if (notifyRenderer) state.onCloseTabRequested?.(tab.tabId, tab.owner);
  }

  async function closeTabDurably(tab: ManagedTab, notifyRenderer = true): Promise<void> {
    if (tab.lifecycle === "closed") return;
    // 旧 close 先回命令/通知 renderer，再 fire-and-forget 删除恢复仓库；紧接着退出时
    // 已关闭 tab 会从旧 shell 复活。先完成持久删除，失败时保留当前 logical tab 供调用方重试。
    await removeTabRecovery(tab);
    closeTab(tab, notifyRenderer);
  }

  /**
   * `closeSession({ closeTabs: true })`：真正关闭该 session 名下的全部 tab。按 session 归属而非完整
   * browser scope 匹配——finalize / deliverable 已释放回该 session 的 tab 换到了 `unclaimed-iab` scope，
   * 仍归它。只给永不回来认领的 session 用（dwf 子代理，
   * docs/browser-use/2026-07-14-browser-tab-conversation-isolation-spec.md §2.3）：它的 sessionId 不是任何
   * 对话，closeSession 保留的 view 无人可见、无人可认领，只会一直挂着 guest。
   */
  async function closeSessionTabs(context: InternalExecutionContext): Promise<void> {
    const owned = [...state.tabs.values()].filter(
      (tab) => tab.lifecycle !== "closed" && ownedBySession(tab.owner, context),
    );
    for (const tab of owned) await closeTabDurably(tab);
  }

  async function closeTabForLimit(record: BrowserTabResidencyRecord): Promise<boolean> {
    const tab = state.tabs.get(record.tabId);
    if (!tab || tab.lifecycle === "closed") return true;
    try {
      // 旧的数量门禁只销毁 WebContents 并保留 suspended logical tab，
      // 因此标签栏会突破 32。必须复用 durable close，按“恢复数据 → guest → renderer tab 壳”
      // 的顺序完整关闭，避免已关闭 tab 在当前 UI 或下次启动时复活。
      await closeTabDurably(tab);
      state.log?.(
        `[browser-use] closed tabId=${tab.tabId} reason=tab-limit windowId=${tab.owner.windowId}`,
      );
      return true;
    } catch (error) {
      emitBrowserWarn(state, `browser tab limit close failed tabId=${tab.tabId}`, error);
      return false;
    }
  }

  function requireRendererOwnedTab(
    payload:
      | (BrowserViewCloseTabRequest & { windowId: number })
      | (BrowserViewResidencyReportPayload & { windowId: number }),
    options?: { skipRemoteSession?: boolean },
  ): ManagedTab {
    const tab = state.tabs.get(payload.tabId);
    if (
      !tab ||
      tab.lifecycle === "closed" ||
      tab.owner.windowId !== payload.windowId ||
      tab.owner.workspaceKey !== payload.workspaceKey ||
      tab.owner.sessionId !== payload.sessionId ||
      (!options?.skipRemoteSession &&
        (tab.owner.remoteSessionId ?? "") !== (payload.remoteSessionId ?? ""))
    ) {
      throw new Error(`browser tab '${payload.tabId}' is unavailable for renderer scope`);
    }
    return tab;
  }

  function setupActivityTracking(tab: ManagedTab, guest: GuestWebContents): void {
    tab.activityCleanup?.();
    if (!guest.on || !guest.removeListener) return;
    const onLoadingStarted = () => {
      if (tab.guest !== guest) return;
      tab.loading = true;
      refreshRuntimeProtection(tab.tabId);
    };
    const onLoadingStopped = () => {
      if (tab.guest !== guest) return;
      tab.loading = false;
      if (!state.guestRecoveryFlights.has(tab.tabId)) {
        tab.cachedUrl = safeStr(() => guest.getURL(), tab.cachedUrl);
        tab.cachedTitle = safeStr(() => guest.getTitle(), tab.cachedTitle);
      }
      refreshRuntimeProtection(tab.tabId);
      void persistShell(tab);
    };
    const onAudioChanged = () => refreshRuntimeProtection(tab.tabId);
    const onMediaStarted = () => {
      if (tab.guest !== guest) return;
      tab.mediaActive = true;
      refreshRuntimeProtection(tab.tabId);
    };
    const onMediaPaused = () => {
      if (tab.guest !== guest) return;
      tab.mediaActive = false;
      refreshRuntimeProtection(tab.tabId);
    };
    guest.on("did-start-loading", onLoadingStarted);
    guest.on("did-stop-loading", onLoadingStopped);
    guest.on("audio-state-changed", onAudioChanged);
    guest.on("media-started-playing", onMediaStarted);
    guest.on("media-paused", onMediaPaused);
    tab.activityCleanup = () => {
      guest.removeListener?.("did-start-loading", onLoadingStarted);
      guest.removeListener?.("did-stop-loading", onLoadingStopped);
      guest.removeListener?.("audio-state-changed", onAudioChanged);
      guest.removeListener?.("media-started-playing", onMediaStarted);
      guest.removeListener?.("media-paused", onMediaPaused);
    };
  }

  async function reportResidency(
    payload: BrowserViewResidencyReportPayload & { windowId: number },
  ): Promise<void> {
    const tab = requireRendererOwnedTab(payload);
    tab.cachedUrl = payload.restoreUrl?.trim() || tab.cachedUrl;
    if (payload.title !== undefined) tab.cachedTitle = payload.title ?? "";
    if (payload.faviconUrl !== undefined) tab.cachedFaviconUrl = payload.faviconUrl;
    tab.loading = payload.loading;
    state.residencyCoordinator.report(tab.tabId, {
      selected: payload.selected,
      visible: payload.visible,
      currentTask: payload.currentTask,
      loading: payload.loading,
      audible: safeBool(() => tab.guest?.isCurrentlyAudible?.() ?? false, false),
      mediaActive: tab.mediaActive,
      operationActive: hasRunningRequestForTab(tab.tabId),
      captureActive: isTabCaptureActive(tab),
      downloadActive: hasPendingDownloadForTab(tab.tabId),
    });
    if (payload.selected) {
      tab.active = true;
      if (!tab.claimable) deps.selectTab(tab, false);
      // renderer 前台上报是用户真实在看的信号（面板展开/切 tab），与 claimable 无关，
      // 必须独立于 selectTab 触发恢复。
      deps.maybeRestoreBackgroundViewport(tab);
    } else {
      tab.active = false;
      const key = scopeKey(tab.owner);
      if (state.activeTabByScope.get(key) === tab.tabId) state.activeTabByScope.delete(key);
    }
    await persistShell(tab);
    await state.residencyCoordinator.whenIdle();
  }

  function acknowledgeSuspend(payload: {
    tabId: string;
    generation: number;
    windowId: number;
  }): void {
    const tab = state.tabs.get(payload.tabId);
    if (!tab || tab.owner.windowId !== payload.windowId) return;
    const key = suspendAckKey(payload.tabId, payload.generation);
    state.suspendAckWaiters.get(key)?.();
  }

  async function closeTabFromRenderer(
    payload: BrowserViewCloseTabRequest & { windowId: number },
  ): Promise<void> {
    // Agent close 已把 logical tab 从 main 删除，而 BrowserViewCloseTab 通知可能落在
    // 非当前 workspace 被 renderer 丢弃，UI 侧仍留着壳。此时用户点 × 走到这里，直接抛
    // "unavailable for renderer scope"，renderer 拿不到授权就永不移除 UI —— tab 永远关不掉。
    // main 已经没有这个 logical tab，renderer 想收敛自己的壳是安全且必要的：幂等放行，
    // 同时补上 tombstone，阻止迟到 attach 把它复活。scope 校验只对仍存活的 tab 生效，
    // 跨 window/workspace 越权关闭他人 tab 仍然被拒绝。
    const existing = state.tabs.get(payload.tabId);
    if (!existing || existing.lifecycle === "closed") {
      deps.markClosedTabId(payload.tabId);
      return;
    }
    // close 是收敛意图：remoteSessionId 的防重连语义只属于 attach（见 attachGuest 的
    // remote-session-mismatch）。attach 侧 renderer 对该字段有 workspaceRemoteSessionId 兜底、
    // close 侧没有，严格比对会让远程 human tab 永远关不掉。renderer 关闭自己看得见的 tab 不构成
    // 越权，window/workspace/session 三项仍严格校验，跨作用域越权关闭照旧拒绝。
    const tab = requireRendererOwnedTab(payload, { skipRemoteSession: true });
    await closeTabDurably(tab, false);
  }

  async function whenRecoveryIdle(): Promise<void> {
    await state.residencyOptions.recoveryStore?.whenIdle?.();
  }

  async function ensureResidentFromRenderer(
    payload: BrowserViewCloseTabRequest & { windowId: number },
  ): Promise<void> {
    const tab = requireRendererOwnedTab(payload);
    const guest = await deps.ensureGuest(tab, new AbortController().signal);
    if (!guest) throw new Error(`browser tab '${tab.tabId}' restore failed`);
  }

  async function restoreTabs(payload: {
    windowId: number;
    workspaceKey: string;
    remoteSessionId?: string;
    sessionId?: string;
  }): Promise<BrowserViewRestoredTabShell[]> {
    const records =
      (await state.residencyOptions.recoveryStore?.listShells({
        workspaceKey: payload.workspaceKey,
        ...(payload.remoteSessionId ? { remoteSessionId: payload.remoteSessionId } : {}),
        ...(payload.sessionId ? { sessionId: payload.sessionId } : {}),
      })) ?? [];
    state.log?.(
      `[browser-use] restoreTabs windowId=${payload.windowId} workspaceKey=${payload.workspaceKey} remoteSessionId=${payload.remoteSessionId ?? "<local>"} sessionId=${payload.sessionId ?? "<all>"} records=${records.length}`,
    );
    const restored: BrowserViewRestoredTabShell[] = [];
    for (const record of records) {
      if (state.closedTabIds.has(record.tabId)) continue;
      const claimedWindowId = state.restoredTabClaims.get(record.tabId);
      if (claimedWindowId !== undefined && claimedWindowId !== payload.windowId) continue;
      state.restoredTabClaims.set(record.tabId, payload.windowId);

      let tab = state.tabs.get(record.tabId);
      if (!tab) {
        const owner: InternalExecutionContext = {
          requestId: `restore:${randomUUID()}`,
          browserId:
            record.browserId ?? (record.origin === "user" ? "unclaimed-iab" : "restored-iab"),
          browserGeneration: record.browserGeneration ?? 0,
          windowId: payload.windowId,
          workspaceKey: record.workspaceKey,
          ...(record.remoteSessionId ? { remoteSessionId: record.remoteSessionId } : {}),
          sessionId: record.sessionId,
          clientMode: "desktop-continuous",
        };
        tab = {
          tabId: record.tabId,
          owner,
          cdpAttached: false,
          guestLifecycle: "detached",
          pendingCdpCommands: 0,
          guestGeneration: 0,
          hasAttachedGuest: false,
          rebindRequested: false,
          lifecycle: record.lifecycle,
          origin: record.origin,
          claimable: record.origin === "user",
          ...(record.origin === "user" ? { userOwner: { ...owner } } : {}),
          active: false,
          ...(record.viewport ? { viewportOverride: { ...record.viewport } } : {}),
          loading: false,
          mediaActive: false,
          cachedUrl: record.restoreUrl ?? "",
          cachedTitle: record.title ?? "",
          cachedFaviconUrl: record.faviconUrl,
          openedAt: record.openedAt,
          restoredFromStore: true,
        };
        state.tabs.set(record.tabId, tab);
        registerTabResidency(tab, false, "suspended", record.lastSelectedAt);
      } else if (tab.owner.windowId !== payload.windowId) {
        continue;
      }
      restored.push(toRestoredShell(record, tab.owner));
    }
    return restored;
  }

  async function restoreGuestState(tab: ManagedTab, guest: GuestWebContents): Promise<boolean> {
    const pageState = await state.residencyOptions.recoveryStore?.getPageState(tab.tabId);
    if (pageState && pageState.entries.length > 0) {
      const activePageState = pageState.entries[pageState.activeIndex];
      if (tab.cachedUrl && activePageState?.url !== tab.cachedUrl) {
        // pageState 只在预算挂起时刷新；恢复后导航会更新 shell，却留下旧快照。
        // 冷启动必须以 logical shell 的当前 URL 为准，不能把 B 回滚成快照里的 A。
        emitBrowserWarn(
          state,
          `browser tab stale page-state ignored tabId=${tab.tabId} shellUrl=${tab.cachedUrl} pageStateUrl=${activePageState?.url ?? "missing"}`,
        );
        await state.residencyOptions.recoveryStore?.removePageState(tab.tabId);
      } else {
        const acceptRestoredPageState = () => {
          const active = pageState.entries[pageState.activeIndex];
          tab.cachedUrl = active?.url ?? tab.cachedUrl;
          tab.cachedTitle = active?.title ?? tab.cachedTitle;
          return true;
        };
        try {
          state.log?.(
            `[browser-use] restore page-state start tabId=${tab.tabId} index=${pageState.activeIndex} entries=${JSON.stringify(pageState.entries.map((entry) => entry.url))}`,
          );
          await guest.navigationHistory.restore({
            entries: pageState.entries.map((entry) => ({ ...entry })),
            index: pageState.activeIndex,
          });
          state.log?.(
            `[browser-use] restore page-state complete tabId=${tab.tabId} url=${safeStr(() => guest.getURL(), "")} index=${safeStr(() => String(guest.navigationHistory.getActiveIndex()), "unknown")} entries=${safeStr(() => JSON.stringify(guest.navigationHistory.getAllEntries().map((entry) => entry.url)), "unknown")}`,
          );
          return acceptRestoredPageState();
        } catch (error) {
          const restoreAppliedDespiteAbort =
            String(error).includes("ERR_ABORTED") &&
            safeBool(() => {
              const actualEntries = guest.navigationHistory.getAllEntries();
              return (
                guest.navigationHistory.getActiveIndex() === pageState.activeIndex &&
                actualEntries.length === pageState.entries.length &&
                actualEntries.every((entry, index) => entry.url === pageState.entries[index]?.url)
              );
            }, false);
          if (restoreAppliedDespiteAbort) {
            // Electron 41 会在完整历史已写入后，仍以 ERR_ABORTED 报告默认 about:blank 被取消。
            // 以实际 navigationHistory 为准，避免误删有效 pageState 并发起第二次 URL 导航。
            return acceptRestoredPageState();
          }
          emitBrowserWarn(state, `browser tab page-state restore failed tabId=${tab.tabId}`, error);
          await state.residencyOptions.recoveryStore?.removePageState(tab.tabId);
        }
      }
    }
    if (!tab.cachedUrl) return false;
    let restoreUrl: string;
    try {
      // 冷恢复/挂起恢复同样不能绕过预览校验：file: 重新解析成签名目录 URL。
      restoreUrl = await resolveBrowserLocalPreviewNavigation(tab.cachedUrl);
    } catch (error) {
      // 解析失败时宁可不恢复，也不加载原始 file（否则分区里的 file handler 只会失败，且语义错误）。
      emitBrowserWarn(state, `browser tab preview URL restore rejected tabId=${tab.tabId}`, error);
      return false;
    }
    try {
      await guest.loadURL(restoreUrl);
      return true;
    } catch (error) {
      emitBrowserWarn(state, `browser tab URL restore failed tabId=${tab.tabId}`, error);
      return false;
    }
  }

  async function runRestoreSuspendedGuest(
    tab: ManagedTab,
    signal: AbortSignal,
  ): Promise<GuestWebContents | null> {
    const before = state.residencyCoordinator.get(tab.tabId);
    const transition = state.residencyCoordinator.markRestoring(tab.tabId);
    if (!transition) return null;
    if (before?.residency === "suspended") {
      const payload: BrowserViewResidencyTransitionPayload = {
        tabId: tab.tabId,
        workspaceKey: tab.owner.workspaceKey,
        remoteSessionId: tab.owner.remoteSessionId,
        sessionId: tab.owner.sessionId,
        browserId: tab.owner.browserId,
        browserGeneration: tab.owner.browserGeneration,
        generation: transition.generation,
        residency: "restoring",
      };
      if (state.residencyOptions.onRestoreTabRequested) {
        state.residencyOptions.onRestoreTabRequested(payload);
      } else {
        state.onOpenTabRequested?.(tab.tabId, tab.owner);
      }
    }

    const guest = await deps.waitForGuest(tab.tabId, signal);
    if (!guest) {
      const failed = state.residencyCoordinator.failRestore(tab.tabId, transition.generation);
      if (failed) {
        // 通知 renderer 回到轻量 shell；新 generation 同时让本轮迟到 attach fail closed。
        state.residencyOptions.onSuspendTabRequested?.({
          tabId: tab.tabId,
          workspaceKey: tab.owner.workspaceKey,
          remoteSessionId: tab.owner.remoteSessionId,
          sessionId: tab.owner.sessionId,
          browserId: tab.owner.browserId,
          browserGeneration: tab.owner.browserGeneration,
          generation: failed.generation,
          residency: "suspended",
        });
      }
      return null;
    }
    const restored = await restoreGuestState(tab, guest);
    if (!restored && tab.restoredFromStore && !tab.cachedUrl) {
      // 仅 forced restore mount 后三类恢复事实全部缺失才清理孤儿；普通 page-state 淘汰
      // 仍会保留 restoreUrl，不得进入这个分支形成 restore/close 循环。
      await removeTabRecovery(tab);
      state.residencyOptions.onRecoveryOrphanCloseRequested?.({
        tabId: tab.tabId,
        reason: "recovery-orphan",
      });
      closeTab(tab, false);
      return null;
    }
    if (!restored) {
      // 不能只处理“恢复事实全缺失”：history 与 URL 都失败时仍提交 live 的话，
      // bootstrap/about:blank 因而被永久当成成功页面。失败必须销毁本轮 guest 并回到可重试 shell。
      const failed = state.residencyCoordinator.failRestore(tab.tabId, transition.generation);
      deps.detachAndCloseGuest(tab);
      if (failed) {
        state.residencyOptions.onSuspendTabRequested?.({
          tabId: tab.tabId,
          workspaceKey: tab.owner.workspaceKey,
          remoteSessionId: tab.owner.remoteSessionId,
          sessionId: tab.owner.sessionId,
          browserId: tab.owner.browserId,
          browserGeneration: tab.owner.browserGeneration,
          generation: failed.generation,
          residency: "suspended",
        });
      }
      return null;
    }
    if (!state.residencyCoordinator.completeRestore(tab.tabId, transition.generation)) return null;
    const completed = state.residencyCoordinator.get(tab.tabId);
    if (completed) {
      // renderer 原来只收到 restoring 起点，成功后没有终态，会永久保留 restoring shell。
      state.residencyOptions.onResidencyChanged?.({
        tabId: tab.tabId,
        workspaceKey: tab.owner.workspaceKey,
        remoteSessionId: tab.owner.remoteSessionId,
        sessionId: tab.owner.sessionId,
        browserId: tab.owner.browserId,
        browserGeneration: tab.owner.browserGeneration,
        generation: completed.generation,
        residency: completed.residency === "live-visible" ? "live-visible" : "live-background",
      });
    }
    tab.restoredFromStore = false;
    await persistShell(tab);
    return guest;
  }

  async function restoreSuspendedGuest(
    tab: ManagedTab,
    signal: AbortSignal,
  ): Promise<GuestWebContents | null> {
    if (signal.aborted) return null;
    let flight = state.restoreFlights.get(tab.tabId);
    if (!flight) {
      // 旧 single-flight 直接采用首个 caller 的 AbortSignal；首个 command 取消会
      // 毒化所有并发 caller，并把 coordinator 留在 restoring。flight 改由 tab 生命周期拥有。
      flight = runRestoreSuspendedGuest(tab, new AbortController().signal).finally(() => {
        if (state.restoreFlights.get(tab.tabId) === flight) state.restoreFlights.delete(tab.tabId);
      });
      state.restoreFlights.set(tab.tabId, flight);
    }
    const result = await waitForPromiseWithSignal(flight, signal);
    return result.completed ? result.value : null;
  }

  async function restoreReboundGuest(
    tab: ManagedTab,
    guest: GuestWebContents,
  ): Promise<GuestWebContents | null> {
    if (tab.lifecycle === "closed" || tab.guest !== guest) return null;
    const restored = await restoreGuestState(tab, guest);
    // await 期间 tab 可能被关闭；lifecycle 是可变字段，重新读取以撤销上面的收窄。
    const lifecycleAfterRestore = tab.lifecycle as TabLifecycle;
    if (!restored || lifecycleAfterRestore === "closed" || tab.guest !== guest) {
      if (lifecycleAfterRestore !== "closed" && tab.guest === guest) {
        emitBrowserWarn(state, `browser tab guest rebind restore failed tabId=${tab.tabId}`);
      }
      return null;
    }
    state.log?.(
      `[browser-use] guest rebind restore complete tabId=${tab.tabId} url=${tab.cachedUrl}`,
    );
    await persistShell(tab);
    return guest;
  }

  return {
    registerTabResidency,
    closeTabForLimit,
    reportResidency,
    acknowledgeSuspend,
    closeTabFromRenderer,
    whenRecoveryIdle,
    ensureResidentFromRenderer,
    restoreTabs,
    restoreSuspendedGuest,
    restoreReboundGuest,
    persistShell,
    closeTabDurably,
    closeSessionTabs,
    releaseTabResources,
    closeTab,
    setupActivityTracking,
    refreshRuntimeProtection,
  };
}
