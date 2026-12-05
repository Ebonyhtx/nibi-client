import type { BrowserCommand, BrowserCommandResult, BrowserViewportSize } from "@nibi/shared";
import { executeBrowserCommandOnView } from "../browserCommandExecutor.js";
import type { ControlledView } from "../browserCommandTypes.js";
import { normalizePlaywrightTimeout } from "../browserPlaywrightTimeout.js";
import {
  isScreenshotCommand,
  linkAbortSignal,
  normalizeLegacyContext,
  raceBackendExecution,
  safeBool,
  sameScope,
  scopeKey,
  waitForCondition,
  waitForDelay,
} from "./helpers.js";
import {
  MAX_ABANDONED_SCREENSHOT_CAPTURES,
  TAB_CONTEXT_RECOVERY_HINT,
  type BrowserGuestExecutionContext,
  type BrowserGuestState,
  type GuestWebContents,
  type InFlightScreenshot,
  type InternalExecutionContext,
  type ManagedTab,
  type RunningRequest,
} from "./types.js";
import type { PageExportAndCaptureOps } from "./pageExportAndCapture.js";
import type { RecordingControllerOps } from "./recordingController.js";
import type { TabOwnershipOps } from "./tabOwnership.js";

export interface CommandDispatchOps {
  execute(
    contextOrKey: BrowserGuestExecutionContext | string,
    command: BrowserCommand,
    signal?: AbortSignal,
  ): Promise<BrowserCommandResult>;
}

export function createCommandDispatchOps(
  state: BrowserGuestState,
  deps: {
    ownership: TabOwnershipOps;
    capture: PageExportAndCaptureOps;
    recording: RecordingControllerOps;
    closeSession: (context: InternalExecutionContext) => void;
    closeSessionTabs: (context: InternalExecutionContext) => Promise<void>;
    endTurn: (context: InternalExecutionContext, turnId?: string) => void;
    setTabViewport: (tab: ManagedTab, viewport: BrowserViewportSize) => Promise<void>;
    resetTabViewport: (tab: ManagedTab) => Promise<void>;
    ensureGuest: (tab: ManagedTab, signal: AbortSignal) => Promise<GuestWebContents | null>;
    closeTabDurably: (tab: ManagedTab, notifyRenderer?: boolean) => Promise<void>;
    detachGuest: (tab: ManagedTab) => void;
    refreshRuntimeProtection: (tabId: string) => void;
    sendGuestCdpCommand: (
      tab: ManagedTab,
      guest: GuestWebContents,
      method: string,
      params?: unknown,
      sessionId?: string,
      assertCurrentGuest?: () => void,
    ) => Promise<unknown>;
    waitForDownload: (
      tabId: string,
      timeoutMs: number,
      signal: AbortSignal,
    ) => Promise<string | null>;
    toControlledView: (
      guest: GuestWebContents,
      normalizeScreenshotToCssPixels: boolean | undefined,
      captureViewportScreenshot: ControlledView["captureViewportScreenshot"] | undefined,
      assertCurrentGuest: () => void,
      sendCdpCommand: ControlledView["cdp"]["send"],
    ) => ControlledView;
  },
): CommandDispatchOps {
  async function executeGuestAction(
    context: InternalExecutionContext,
    command: BrowserCommand,
    running: RunningRequest,
    tab: ManagedTab,
    startedAt: number,
  ): Promise<BrowserCommandResult> {
    const { ownership } = deps;
    const guest = await deps.ensureGuest(tab, running.controller.signal);
    if (!guest) return ownership.cancelledOrUnavailable(context, running, startedAt, tab);
    if (safeBool(() => guest.isDestroyed(), false)) {
      deps.detachGuest(tab);
      return ownership.withMeta(
        {
          ok: false,
          error: { code: "backend_unavailable", message: "browser guest destroyed" },
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    if ((tab.viewportOverride || tab.backgroundViewportFallback) && guest.getZoomFactor() !== 1) {
      guest.setZoomFactor(1);
    }
    const guestGeneration = tab.guestGeneration;
    const assertCurrentGuest = (): void => {
      if (tab.guestLifecycle === "detaching") {
        throw new Error("browser guest is detaching");
      }
      if (
        tab.guest !== guest ||
        tab.guestGeneration !== guestGeneration ||
        safeBool(() => guest.isDestroyed(), true)
      ) {
        throw new Error("browser guest changed before command dispatch");
      }
    };
    const sendCdpCommand = (method: string, params?: unknown, sessionId?: string) =>
      deps.sendGuestCdpCommand(tab, guest, method, params, sessionId, assertCurrentGuest);

    if (
      command.method === "playwright" &&
      command.action.name === "waitForEvent" &&
      command.action.event === "download"
    ) {
      const downloadId = await deps.waitForDownload(
        tab.tabId,
        // 下载事件默认等待 3s，但允许调用方为真实下载显式扩到最多 120s。
        normalizePlaywrightTimeout(command.action.timeoutMs, 120_000),
        running.controller.signal,
      );
      if (!downloadId) {
        const result = running.controller.signal.aborted
          ? ownership.cancelledResult(context, false, startedAt)
          : {
              ok: false as const,
              error: { code: "timeout" as const, message: "Timeout waiting for download" },
              elapsedMs: Date.now() - startedAt,
            };
        return ownership.withMeta(result, context, tab);
      }
      return ownership.withMeta(
        { ok: true, value: { id: downloadId }, elapsedMs: Date.now() - startedAt },
        context,
        tab,
      );
    }

    if (command.method === "handleDialog") {
      try {
        assertCurrentGuest();
      } catch {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: "browser guest changed before command dispatch",
              sideEffect: "none",
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      running.dispatched = true;
      const execution = sendCdpCommand("Page.handleJavaScriptDialog", {
        accept: command.accept,
        ...(command.promptText !== undefined ? { promptText: command.promptText } : {}),
      })
        .then<BrowserCommandResult>(() => ({ ok: true, elapsedMs: Date.now() - startedAt }))
        .catch<BrowserCommandResult>((error: unknown) => ({
          ok: false,
          error: {
            code: "execution_error",
            message: error instanceof Error ? error.message : String(error),
          },
          elapsedMs: Date.now() - startedAt,
        }));
      const result = await raceBackendExecution(
        execution,
        running.controller.signal,
        command,
        startedAt,
      );
      if (result.ok) state.pendingDialogs.delete(tab.tabId);
      return ownership.withMeta(result, context, tab);
    }

    const screenshotCommand = isScreenshotCommand(command);
    const previousScreenshot = screenshotCommand
      ? state.inFlightScreenshots.get(tab.tabId)
      : undefined;
    if (previousScreenshot && deps.capture.isInFlightScreenshotAlive(previousScreenshot)) {
      const elapsedMs = Date.now() - previousScreenshot.startedAt;
      state.log?.(
        `[browser-use] screenshot rejected tabId=${tab.tabId} requestId=${context.requestId} pendingRequestId=${previousScreenshot.requestId} pendingMs=${elapsedMs}`,
      );
      return ownership.withMeta(
        {
          ok: false,
          error: {
            code: "timeout",
            message:
              "A previous screenshot for this browser tab is still completing after timeout. " +
              "Wait before retrying, or reopen the tab if it does not recover.",
            sideEffect: "none",
          },
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    const abandonedCaptures = screenshotCommand
      ? (state.abandonedScreenshotCaptures.get(tab.tabId) ?? 0)
      : 0;
    if (screenshotCommand && abandonedCaptures >= MAX_ABANDONED_SCREENSHOT_CAPTURES) {
      // 未结算的底层 capture 已达硬上限：不再叠加新的 pending CDP command，快速失败
      // 并提示重开 tab；旧 capture 落定后名额自动回收，无需人工干预即可恢复。
      state.log?.(
        `[browser-use] screenshot rejected tabId=${tab.tabId} requestId=${context.requestId} abandonedCaptures=${abandonedCaptures}`,
      );
      return ownership.withMeta(
        {
          ok: false,
          error: {
            code: "timeout",
            message:
              `${abandonedCaptures} previous screenshot captures for this browser tab are still ` +
              "stuck in the backend after timeout. Reopen the tab to recover.",
            sideEffect: "none",
          },
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    if (previousScreenshot) {
      // 整幅 capture 在隐藏窗口等帧时，30s watchdog 判死但底层 execution 永不
      // settle，tracker 无法清理，该 tab 后续截图全部被 0ms 秒拒直至关 tab（生产日志
      // pendingMs 高达 120s）。命令已返回或已被 abort 的挂起截图视为死条目，
      // 由新请求直接取代；清理以 entry identity 幂等，迟到的 settle 不会误删新请求。
      state.log?.(
        `[browser-use] screenshot superseded stale pending tabId=${tab.tabId} requestId=${context.requestId} pendingRequestId=${previousScreenshot.requestId} pendingMs=${Date.now() - previousScreenshot.startedAt}`,
      );
    }

    const execution = screenshotCommand
      ? deps.capture.executeScreenshotWithPreparedSurface(
          context,
          tab,
          guest,
          command,
          running,
          startedAt,
          assertCurrentGuest,
          sendCdpCommand,
        )
      : executeBrowserCommandOnView(
          deps.toControlledView(
            guest,
            Boolean(tab.viewportOverride || tab.backgroundViewportFallback),
            undefined,
            assertCurrentGuest,
            sendCdpCommand,
          ),
          command,
          { signal: running.controller.signal },
        );
    if (!screenshotCommand) running.dispatched = true;
    if (screenshotCommand) {
      const tracked: InFlightScreenshot = {
        execution,
        requestId: context.requestId,
        startedAt: Date.now(),
      };
      state.inFlightScreenshots.set(tab.tabId, tracked);
      deps.refreshRuntimeProtection(tab.tabId);
      const clearTrackedScreenshot = () => {
        if (state.inFlightScreenshots.get(tab.tabId) !== tracked) return;
        state.inFlightScreenshots.delete(tab.tabId);
        deps.refreshRuntimeProtection(tab.tabId);
        state.log?.(
          `[browser-use] screenshot backend settled tabId=${tab.tabId} requestId=${context.requestId} elapsedMs=${Date.now() - tracked.startedAt}`,
        );
      };
      // 同时提供 fulfilled/rejected handler，避免仅调用 finally 产生未处理的派生 rejection。
      void execution.then(clearTrackedScreenshot, clearTrackedScreenshot);
    }
    const result = await raceBackendExecution(
      execution,
      running.controller.signal,
      command,
      startedAt,
    );
    return ownership.withMeta(result, context, tab);
  }

  async function executeInScope(
    context: InternalExecutionContext,
    command: BrowserCommand,
    running: RunningRequest,
  ): Promise<BrowserCommandResult> {
    const { ownership, recording } = deps;
    const startedAt = Date.now();
    if (running.controller.signal.aborted) {
      return ownership.cancelledResult(context, false, startedAt);
    }
    if (command.method === "list") {
      const tabs = await Promise.all(ownership.ownedTabs(context).map((t) => ownership.summary(t)));
      return ownership.withMeta({ ok: true, tabs, elapsedMs: Date.now() - startedAt }, context);
    }
    if (command.method === "listUserTabs") {
      const userTabs = ownership.openUserTabs(context).map((t) => ownership.userTabInfo(t));
      return ownership.withMeta({ ok: true, userTabs, elapsedMs: Date.now() - startedAt }, context);
    }
    if (command.method === "nameSession") {
      state.sessionNames.set(scopeKey(context), command.name);
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context);
    }
    if (command.method === "browserVisibilityGet") {
      return ownership.withMeta(
        {
          ok: true,
          value: state.visibilityByScope.get(scopeKey(context)) === true,
          elapsedMs: Date.now() - startedAt,
        },
        context,
      );
    }
    if (command.method === "browserVisibilitySet") {
      const key = scopeKey(context);
      state.visibilityByScope.set(key, command.visible);
      const active = state.activeTabByScope.get(key);
      const selected = active ? state.tabs.get(active) : ownership.ownedTabs(context).at(-1);
      state.onVisibilityChanged?.(command.visible, context, selected?.tabId);
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, selected);
    }
    if (command.method === "browserViewportSet") {
      const tab = ownership.resolveTab(context, command.tabId);
      if (!tab) return ownership.unavailableTabResult(context, command.tabId, startedAt);
      const viewport = { width: command.width, height: command.height };
      await deps.setTabViewport(tab, viewport);
      ownership.selectTab(tab, true);
      state.onViewportChanged?.(viewport, tab.owner, tab.tabId);
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (command.method === "browserViewportReset") {
      const tab = ownership.resolveTab(context, command.tabId);
      if (!tab) return ownership.unavailableTabResult(context, command.tabId, startedAt);
      await deps.resetTabViewport(tab);
      state.onViewportChanged?.(null, tab.owner, tab.tabId);
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (command.method === "recordingStatus" || command.method === "recordingCancel") {
      const entry = state.recordings.get(command.recordingId);
      if (!entry || !sameScope(entry.context, context)) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `browser recording '${command.recordingId}' is unavailable in this context`,
              sideEffect: "none",
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
        );
      }
      if ("tabId" in command && command.tabId && command.tabId !== entry.tabId) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `browser recording '${command.recordingId}' does not belong to tab '${command.tabId}'`,
              sideEffect: "none",
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
        );
      }
      if (command.method === "recordingCancel" && entry.status === "running") {
        entry.controller.abort(new DOMException("recording cancelled", "AbortError"));
        recording.setRecordingTerminal(entry, "cancelled");
      }
      return ownership.withMeta(
        {
          ok: true,
          recording: recording.snapshotRecording(entry),
          elapsedMs: Date.now() - startedAt,
        },
        context,
        state.tabs.get(entry.tabId),
      );
    }
    if (command.method === "activateTab") {
      const tab = state.tabs.get(command.tabId);
      if (!tab || tab.lifecycle === "closed" || !sameScope(tab.owner, context)) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `browser tab '${command.tabId}' is unavailable for activation. ${TAB_CONTEXT_RECOVERY_HINT}`,
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
        );
      }
      running.tabId = tab.tabId;
      deps.refreshRuntimeProtection(tab.tabId);
      const guest = await deps.ensureGuest(tab, running.controller.signal);
      if (!guest || safeBool(() => guest.isDestroyed(), true)) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `browser tab '${command.tabId}' could not be restored for activation`,
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      // 旧 tabs.get 只在 agent 内创建 Tab binding，renderer 仍可能展示另一个页面。
      // 激活必须先原子更新 main selected 状态，再通知 origin renderer；renderer 仅在该 scope
      // 正处前台时展开对应 view，后台对话只能记录激活态，不能抢用户当前会话。
      ownership.selectTab(tab, true);
      return ownership.withMeta(
        { ok: true, tab: await ownership.summary(tab), elapsedMs: Date.now() - startedAt },
        context,
        tab,
      );
    }
    if (command.method === "claimTab") {
      const candidate = state.tabs.get(command.tabId);
      if (!candidate || !ownership.canClaimUserTab(candidate, context)) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `user browser tab '${command.tabId}' is unavailable or already claimed`,
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
        );
      }
      const tab = ownership.claimTab(candidate, context);
      return ownership.withMeta(
        { ok: true, tab: await ownership.summary(tab), elapsedMs: Date.now() - startedAt },
        context,
        tab,
      );
    }
    if (command.method === "finalizeTabs") {
      const keep = new Map(command.keep.map((item) => [item.tabId, item.status]));
      const unknown = [...keep.keys()].filter(
        (tabId) => !ownership.ownedTabs(context).some((tab) => tab.tabId === tabId),
      );
      if (unknown.length > 0) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "backend_unavailable",
              message: `cannot finalize unknown tab(s): ${unknown.join(", ")}`,
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
        );
      }
      ownership.finalizeTabs(context, keep);
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context);
    }
    if (command.method === "newTab") {
      const tab = ownership.createTab(context);
      running.tabId = tab.tabId;
      deps.refreshRuntimeProtection(tab.tabId);
      const guest = await deps.ensureGuest(tab, running.controller.signal);
      if (!guest) {
        const result = ownership.cancelledOrUnavailable(context, running, startedAt, tab);
        // newTab 在 ready ack 前失败时不能留下无 guest 的 provisional tab；否则后续 list/attach
        // 会把一次已取消的创建误当成仍存活的 tab。close 同时给 renderer 发卸载请求并留下 tombstone。
        await deps.closeTabDurably(tab);
        return ownership.withMeta(result, context, tab, "closed");
      }
      return ownership.withMeta(
        { ok: true, tab: await ownership.summary(tab), elapsedMs: Date.now() - startedAt },
        context,
        tab,
      );
    }

    const tab = ownership.resolveTab(context, "tabId" in command ? command.tabId : undefined);
    if (!tab) {
      return ownership.withMeta(
        {
          ok: false,
          error: {
            code: "backend_unavailable",
            message:
              "tabId" in command && command.tabId
                ? `browser tab '${command.tabId}' is not visible in the current context. ${TAB_CONTEXT_RECOVERY_HINT}`
                : "browser tab is unavailable",
          },
          elapsedMs: Date.now() - startedAt,
        },
        context,
      );
    }
    running.tabId = tab.tabId;
    deps.refreshRuntimeProtection(tab.tabId);

    if (command.method === "recordingStart") {
      const active = [...state.recordings.values()].find(
        (entry) => entry.tabId === tab.tabId && entry.status === "running",
      );
      if (active) {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "execution_error",
              message: `browser tab '${tab.tabId}' already has active recording '${active.id}'`,
              sideEffect: "none",
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      const entry = recording.createRecordingEntry(context, tab);
      state.recordings.set(entry.id, entry);
      deps.refreshRuntimeProtection(tab.tabId);
      void recording.runRecording(entry, tab, command.options).catch((error: unknown) => {
        if (entry.status !== "running") return;
        if (
          entry.controller.signal.aborted &&
          entry.controller.signal.reason instanceof DOMException &&
          entry.controller.signal.reason.name === "TimeoutError"
        ) {
          recording.setRecordingTerminal(entry, "failed", entry.controller.signal.reason.message);
        } else if (entry.controller.signal.aborted) {
          recording.setRecordingTerminal(entry, "cancelled");
        } else {
          recording.setRecordingTerminal(
            entry,
            "failed",
            error instanceof Error ? error.message : String(error),
          );
        }
      });
      return ownership.withMeta(
        {
          ok: true,
          recording: recording.snapshotRecording(entry),
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    if (command.method === "getDialog") {
      return ownership.withMeta(
        {
          ok: true,
          dialog: state.pendingDialogs.get(tab.tabId) ?? null,
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    if (command.method === "close") {
      await deps.closeTabDurably(tab);
      return ownership.withMeta(
        { ok: true, elapsedMs: Date.now() - startedAt },
        context,
        tab,
        "closed",
      );
    }
    if (command.method === "finalize") {
      tab.lifecycle = command.deliverable === false ? "active" : "deliverable";
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (command.method === "markDeliverable") {
      tab.lifecycle = "deliverable";
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (command.method === "markHandoff") {
      tab.lifecycle = "handoff";
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (command.method === "playwrightWaitForTimeout") {
      // 固定等待前先验证 tab；等待本身不触碰页面，也不要求 guest/CDP 已 attach。
      // turn/session/request abort 必须提前结束 timer，避免已取消的 sleep 继续占住生命周期。
      const completed = await waitForDelay(command.timeoutMs, running.controller.signal);
      if (!completed) {
        return ownership.withMeta(
          ownership.cancelledResult(context, false, startedAt),
          context,
          tab,
        );
      }
      return ownership.withMeta({ ok: true, elapsedMs: Date.now() - startedAt }, context, tab);
    }
    if (
      command.method === "playwright" &&
      (command.action.name === "fileChooserSetFiles" ||
        (command.action.name === "waitForEvent" && command.action.event === "filechooser"))
    ) {
      // IAB backend 不支持 filechooser；不能伪造成功或把它误当普通 DOM fill。
      return ownership.withMeta(
        {
          ok: false,
          error: {
            code: "capability_unsupported",
            message: "File uploads are not supported by iab",
          },
          elapsedMs: Date.now() - startedAt,
        },
        context,
        tab,
      );
    }
    if (command.method === "playwright" && command.action.name === "downloadPath") {
      const record = state.downloads.get(command.action.downloadId);
      if (!record || record.tabId !== tab.tabId) {
        return ownership.withMeta(
          {
            ok: false,
            error: { code: "backend_unavailable", message: "download is unavailable for this tab" },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      const status = await waitForCondition(
        // Playwright 的 download.path() 等下载完成后再返回；will-download 阶段已有
        // savePath 不代表文件已经可安全读取，不能提前 resolve。
        () => record.state !== "pending",
        command.action.timeoutMs ?? 30_000,
        running.controller.signal,
      );
      if (status === "cancelled") {
        return ownership.withMeta(
          ownership.cancelledResult(context, false, startedAt),
          context,
          tab,
        );
      }
      if (status === "timeout") {
        return ownership.withMeta(
          {
            ok: false,
            error: { code: "timeout", message: "Timeout waiting for download path" },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      if (record.state !== "completed") {
        return ownership.withMeta(
          {
            ok: false,
            error: {
              code: "execution_error",
              message: `download ${record.state}`,
              sideEffect: "uncertain",
            },
            elapsedMs: Date.now() - startedAt,
          },
          context,
          tab,
        );
      }
      return ownership.withMeta(
        { ok: true, value: record.path, elapsedMs: Date.now() - startedAt },
        context,
        tab,
      );
    }

    return executeGuestAction(context, command, running, tab, startedAt);
  }

  async function execute(
    contextOrKey: BrowserGuestExecutionContext | string,
    command: BrowserCommand,
    signal?: AbortSignal,
  ): Promise<BrowserCommandResult> {
    const context =
      typeof contextOrKey === "string" ? normalizeLegacyContext(contextOrKey) : contextOrKey;
    state.log?.(
      `[browser-use] execute requestId=${context.requestId} browserId=${context.browserId} generation=${context.browserGeneration} windowId=${context.windowId} sessionId=${context.sessionId} method=${command.method}`,
    );

    if (state.runningRequests.has(context.requestId)) {
      // requestId 是取消与 lifecycle cleanup 的 correlation key。同 key 覆盖会让
      // 取消命中错误 scope，且旧 finally 会删除仍在执行的新 entry。重复请求必须在下发前失败。
      return deps.ownership.withMeta(
        {
          ok: false,
          error: {
            code: "duplicate_request_id",
            message: `browser requestId '${context.requestId}' is already running`,
            sideEffect: "none",
          },
          elapsedMs: 0,
        },
        context,
      );
    }

    if (command.method === "cancelRequest") {
      const cancelled = deps.ownership.abortRequest(command.requestId, context);
      return deps.ownership.withMeta({ ok: true, value: { cancelled }, elapsedMs: 0 }, context);
    }
    if (command.method === "turnEnded") {
      deps.endTurn(context, command.turnId ?? context.turnId);
      return deps.ownership.withMeta({ ok: true, elapsedMs: 0 }, context);
    }
    if (command.method === "closeSession") {
      deps.closeSession(context);
      if (command.closeTabs === true) await deps.closeSessionTabs(context);
      return deps.ownership.withMeta({ ok: true, elapsedMs: 0 }, context);
    }

    const controller = new AbortController();
    const unlink = linkAbortSignal(signal, controller);
    const running: RunningRequest = { context, controller, dispatched: false };
    state.runningRequests.set(context.requestId, running);
    try {
      return await executeInScope(context, command, running);
    } finally {
      unlink();
      // 清理必须绑定 entry identity；即使未来其它入口误写同 key，旧请求也不能删除新状态。
      if (state.runningRequests.get(context.requestId) === running) {
        state.runningRequests.delete(context.requestId);
      }
      if (running.tabId) deps.refreshRuntimeProtection(running.tabId);
    }
  }

  return { execute };
}
