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
import {
  BrowserTabResidencyCoordinator,
  type BrowserTabResidencyRecord,
} from "../browserTabResidencyCoordinator.js";
import { createCdpAndViewportOps } from "./cdpAndViewport.js";
import { createCommandDispatchOps } from "./commandDispatch.js";
import { createGuestAttachOps } from "./guestAttach.js";
import { createGuestTeardownAndSessionOps } from "./guestTeardownAndSession.js";
import { sanitizeBrowserMetaUrl } from "./helpers.js";
import { createPageExportAndCaptureOps } from "./pageExportAndCapture.js";
import { createRecordingControllerOps } from "./recordingController.js";
import { createResidencyAndRecoveryOps } from "./residencyAndRecovery.js";
import { createTabOwnershipOps } from "./tabOwnership.js";
import type {
  BrowserGuestExecutionContext,
  BrowserGuestManagerCallbacks,
  BrowserGuestManagerResidencyOptions,
  BrowserGuestState,
  GuestWebContents,
  ManagedTab,
} from "./types.js";

export type {
  BrowserGuestExecutionContext,
  BrowserGuestManagerCallbacks,
  BrowserGuestManagerResidencyOptions,
} from "./types.js";
export { DEFAULT_ATTACH_TIMEOUT_MS, DEFAULT_GUEST_CDP_IDLE_RELEASE_MS } from "./types.js";
export { sanitizeBrowserMetaUrl };

export interface BrowserGuestRuntime {
  readonly residencyCoordinator: BrowserTabResidencyCoordinator;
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
  execute(
    contextOrKey: BrowserGuestExecutionContext | string,
    command: BrowserCommand,
    signal?: AbortSignal,
  ): Promise<BrowserCommandResult>;
  endTurn(context: BrowserGuestExecutionContext, turnId?: string): void;
  closeSession(context: BrowserGuestExecutionContext): void;
  closeWindow(windowId: number): void;
  detach(key: string): void;
  detachGuestBeforeReplacement(
    tabId: string,
    webContentsId: number,
    windowId: number,
  ): Promise<boolean>;
  collectMemoryDiagnostics(): Record<string, number>;
  hasGuest(key: string): boolean;
  disposeAll(): void;
}

export function createBrowserGuestRuntime(
  callbacks: BrowserGuestManagerCallbacks,
): BrowserGuestRuntime {
  let closeTabForLimitRef: (record: BrowserTabResidencyRecord) => Promise<boolean> = async () =>
    true;
  const residencyCoordinator = new BrowserTabResidencyCoordinator({
    tabLimit: callbacks.residencyOptions.tabLimit,
    now: callbacks.residencyOptions.now,
    onEvict: (record) => closeTabForLimitRef(record),
  });

  const state: BrowserGuestState = {
    ...callbacks,
    tabs: new Map(),
    closedTabIds: new Set(),
    activeTabByScope: new Map(),
    defaultTabByScope: new Map(),
    waiters: new Map(),
    pendingDialogs: new Map(),
    runningRequests: new Map(),
    inFlightScreenshots: new Map(),
    pageExportsInFlight: new Set(),
    elementCapturesInFlight: new Set(),
    abandonedScreenshotCaptures: new Map(),
    recordings: new Map(),
    downloads: new Map(),
    queuedDownloads: new Map(),
    downloadWaiters: new Map(),
    sessionNames: new Map(),
    visibilityByScope: new Map(),
    naturalViewportByWindow: new Map(),
    residencyCoordinator,
    suspendAckWaiters: new Map(),
    suspendFlights: new Map(),
    restoreFlights: new Map(),
    guestRecoveryFlights: new Map(),
    guestAttachFlights: new Map(),
    restoredTabClaims: new Map(),
  };

  let refreshRuntimeProtectionRef: (tabId: string) => void = () => {};
  let registerTabResidencyRef: (tab: ManagedTab, visible: boolean) => void = () => {};
  let persistShellRef: (tab: ManagedTab) => Promise<void> = async () => {};
  let abortRecordingsRef: (
    predicate: (entry: import("./types.js").BrowserRecordingEntry) => boolean,
    reason: string,
  ) => void = () => {};
  let resolveWaitersRef: (tabId: string, guest: GuestWebContents | null) => void = () => {};
  let detachAndCloseGuestRef: (tab: ManagedTab) => void = () => {};
  let detachGuestRef: (tab: ManagedTab) => void = () => {};
  let closeGuestWebContentsRef: (tab: ManagedTab, guest?: GuestWebContents) => void = () => {};
  let waitForGuestRef: (
    tabId: string,
    signal?: AbortSignal,
  ) => Promise<GuestWebContents | null> = async () => null;
  let ensureGuestRef: (
    tab: ManagedTab,
    signal: AbortSignal,
  ) => Promise<GuestWebContents | null> = async () => null;
  let getTabOwnerByWebContentsIdRef: (
    webContentsId: number,
  ) => (BrowserGuestExecutionContext & { tabId: string }) | null = () => null;

  const cdpAndViewport = createCdpAndViewportOps(state, {
    refreshRuntimeProtection: (tabId) => refreshRuntimeProtectionRef(tabId),
  });

  const ownership = createTabOwnershipOps(state, {
    registerTabResidency: (tab, visible) => registerTabResidencyRef(tab, visible),
    persistShell: (tab) => persistShellRef(tab),
    maybeRestoreBackgroundViewport: cdpAndViewport.maybeRestoreBackgroundViewport,
    applyBackgroundViewportFallback: cdpAndViewport.applyBackgroundViewportFallback,
  });

  const residency = createResidencyAndRecoveryOps(state, {
    now: ownership.now,
    markClosedTabId: ownership.markClosedTabId,
    selectTab: ownership.selectTab,
    maybeRestoreBackgroundViewport: cdpAndViewport.maybeRestoreBackgroundViewport,
    abortRecordings: (predicate, reason) => abortRecordingsRef(predicate, reason),
    resolveWaiters: (tabId, guest) => resolveWaitersRef(tabId, guest),
    detachAndCloseGuest: (tab) => detachAndCloseGuestRef(tab),
    finishDownloadWaiter: cdpAndViewport.finishDownloadWaiter,
    waitForGuest: (tabId, signal) => waitForGuestRef(tabId, signal),
    ensureGuest: (tab, signal) => ensureGuestRef(tab, signal),
  });
  refreshRuntimeProtectionRef = residency.refreshRuntimeProtection;
  registerTabResidencyRef = residency.registerTabResidency;
  persistShellRef = residency.persistShell;
  closeTabForLimitRef = residency.closeTabForLimit;

  const attach = createGuestAttachOps(state, {
    now: ownership.now,
    registerTabResidency: residency.registerTabResidency,
    selectTab: ownership.selectTab,
    maybeRestoreBackgroundViewport: cdpAndViewport.maybeRestoreBackgroundViewport,
    detachGuest: (tab) => detachGuestRef(tab),
    scheduleGuestCdpIdleRelease: cdpAndViewport.scheduleGuestCdpIdleRelease,
    setupCdpCrashGuard: cdpAndViewport.setupCdpCrashGuard,
    setupDialogTracking: cdpAndViewport.setupDialogTracking,
    setupDownloadTracking: cdpAndViewport.setupDownloadTracking,
    setupActivityTracking: residency.setupActivityTracking,
    applyViewportOverride: cdpAndViewport.applyViewportOverride,
    setTabViewport: cdpAndViewport.setTabViewport,
    resetTabViewport: cdpAndViewport.resetTabViewport,
    persistShell: residency.persistShell,
    restoreReboundGuest: residency.restoreReboundGuest,
    restoreSuspendedGuest: residency.restoreSuspendedGuest,
  });
  resolveWaitersRef = attach.resolveWaiters;
  waitForGuestRef = attach.waitForGuest;
  ensureGuestRef = attach.ensureGuest;
  closeGuestWebContentsRef = attach.closeGuestWebContents;
  getTabOwnerByWebContentsIdRef = attach.getTabOwnerByWebContentsId;

  const recording = createRecordingControllerOps(state, {
    refreshRuntimeProtection: residency.refreshRuntimeProtection,
    ensureGuest: attach.ensureGuest,
    setTabViewport: cdpAndViewport.setTabViewport,
    resetTabViewport: cdpAndViewport.resetTabViewport,
    sendGuestCdpCommand: cdpAndViewport.sendGuestCdpCommand,
    toControlledView: cdpAndViewport.toControlledView,
  });
  abortRecordingsRef = recording.abortRecordings;

  const teardown = createGuestTeardownAndSessionOps(state, {
    abortRecordings: recording.abortRecordings,
    releaseToUser: ownership.releaseToUser,
    releaseGuestCdpAfterIdle: cdpAndViewport.releaseGuestCdpAfterIdle,
    clearGuestCdpIdleRelease: cdpAndViewport.clearGuestCdpIdleRelease,
    waitForGuestCdpIdle: cdpAndViewport.waitForGuestCdpIdle,
    closeGuestWebContents: (tab, guest) => closeGuestWebContentsRef(tab, guest),
    releaseTabResources: residency.releaseTabResources,
    closeTab: residency.closeTab,
    resolveWaiters: attach.resolveWaiters,
    finishDownloadWaiter: cdpAndViewport.finishDownloadWaiter,
    refreshRuntimeProtection: residency.refreshRuntimeProtection,
  });
  detachAndCloseGuestRef = teardown.detachAndCloseGuest;
  detachGuestRef = teardown.detachGuest;

  const capture = createPageExportAndCaptureOps(state, {
    getTabOwnerByWebContentsId: (id) => getTabOwnerByWebContentsIdRef(id),
    readTabViewport: ownership.readTabViewport,
    enqueueViewportMutation: cdpAndViewport.enqueueViewportMutation,
    sendGuestCdpCommand: cdpAndViewport.sendGuestCdpCommand,
    ensureGuestCdpAttached: cdpAndViewport.ensureGuestCdpAttached,
    toControlledView: cdpAndViewport.toControlledView,
  });

  const dispatch = createCommandDispatchOps(state, {
    ownership,
    capture,
    recording,
    closeSession: teardown.closeSession,
    closeSessionTabs: residency.closeSessionTabs,
    endTurn: teardown.endTurn,
    setTabViewport: cdpAndViewport.setTabViewport,
    resetTabViewport: cdpAndViewport.resetTabViewport,
    ensureGuest: attach.ensureGuest,
    closeTabDurably: residency.closeTabDurably,
    detachGuest: teardown.detachGuest,
    refreshRuntimeProtection: residency.refreshRuntimeProtection,
    sendGuestCdpCommand: cdpAndViewport.sendGuestCdpCommand,
    waitForDownload: cdpAndViewport.waitForDownload,
    toControlledView: cdpAndViewport.toControlledView,
  });

  return {
    residencyCoordinator,
    listGuestWebContentsIds: attach.listGuestWebContentsIds,
    attachGuest: attach.attachGuest,
    updateViewportFromRenderer: attach.updateViewportFromRenderer,
    getTabOwner: attach.getTabOwner,
    getTabOwnerByWebContentsId: attach.getTabOwnerByWebContentsId,
    exportPage: capture.exportPage,
    capturePage: capture.capturePage,
    reportResidency: residency.reportResidency,
    acknowledgeSuspend: residency.acknowledgeSuspend,
    closeTabFromRenderer: residency.closeTabFromRenderer,
    whenRecoveryIdle: residency.whenRecoveryIdle,
    ensureResidentFromRenderer: residency.ensureResidentFromRenderer,
    restoreTabs: residency.restoreTabs,
    execute: dispatch.execute,
    endTurn: teardown.endTurn,
    closeSession: teardown.closeSession,
    closeWindow: teardown.closeWindow,
    detach: teardown.detach,
    detachGuestBeforeReplacement: teardown.detachGuestBeforeReplacement,
    collectMemoryDiagnostics: teardown.collectMemoryDiagnostics,
    hasGuest: teardown.hasGuest,
    disposeAll: teardown.disposeAll,
  };
}
