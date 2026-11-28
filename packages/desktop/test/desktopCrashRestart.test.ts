import { EventEmitter } from "node:events";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// app.relaunch / app.exit 是崩溃重启的提交动作；dialog.showMessageBox 需要逐案控制响应时机。
const appMock = {
  isPackaged: false,
  relaunch: vi.fn(),
  exit: vi.fn(),
};
type Deferred = { resolve: (value: { response: number }) => void };
let pendingDialogs: Deferred[] = [];
const dialogShowMessageBox = vi.fn(() => {
  return new Promise<{ response: number }>((resolve) => {
    pendingDialogs.push({ resolve });
  });
});

interface MockWindow {
  id: number;
  isDestroyed: ReturnType<typeof vi.fn>;
  isMinimized: ReturnType<typeof vi.fn>;
  restore: ReturnType<typeof vi.fn>;
  show: ReturnType<typeof vi.fn>;
  isCrashed: ReturnType<typeof vi.fn>;
  webContents: EventEmitter & { isCrashed: ReturnType<typeof vi.fn> };
}

function createMockWindow(): MockWindow {
  const webContents = Object.assign(new EventEmitter(), {
    isCrashed: vi.fn(() => true),
  });
  return {
    id: 1,
    isDestroyed: vi.fn(() => false),
    isMinimized: vi.fn(() => false),
    restore: vi.fn(),
    show: vi.fn(),
    webContents,
  };
}

vi.mock("electron", () => ({
  app: appMock,
  BrowserWindow: {
    getFocusedWindow: vi.fn(() => null),
    getAllWindows: vi.fn(() => []),
    fromWebContents: vi.fn(() => null),
  },
  dialog: {
    showMessageBox: (...args: unknown[]) => dialogShowMessageBox(...(args as [])),
  },
  net: { request: vi.fn() },
  nativeTheme: { shouldUseDarkColors: true },
  session: { fromPartition: vi.fn() },
  shell: { openExternal: vi.fn(() => Promise.resolve()) },
}));

// desktopCommandHandlers 的导入链会加载 autoUpdater 的 manifest provider，
// 单测环境必须补齐 electron-updater 命名导出（同 desktopCommandHandlers.test.ts）。
vi.mock("electron-updater", () => {
  class CancellationTokenMock {
    cancelled = false;
    private cancelListeners: Array<() => void> = [];

    cancel() {
      this.cancelled = true;
      const listeners = this.cancelListeners;
      this.cancelListeners = [];
      for (const listener of listeners) {
        listener();
      }
    }

    once(event: string, listener: () => void) {
      if (event === "cancel") {
        this.cancelListeners.push(listener);
      }
      return this;
    }

    dispose() {
      this.cancelListeners = [];
    }
  }

  class ProviderMock {
    constructor() {}
    get isUseMultipleRangeRequest() {
      return false;
    }
    setRequestHeaders() {}
  }

  return {
    CancellationToken: CancellationTokenMock,
    Provider: ProviderMock,
    default: {
      autoUpdater: {
        autoDownload: false,
        autoInstallOnAppQuit: false,
        logger: undefined,
        on: vi.fn(),
        checkForUpdates: vi.fn(() => Promise.resolve()),
        quitAndInstall: vi.fn(),
      },
    },
  };
});

const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };

/** 每个用例重新加载模块：crashRestartRequested / crashRecoveryDialogOpen 是模块级去重状态。 */
async function loadCrashRecovery() {
  return await import("../src/main/desktopCommandHandlers.js");
}

function emitGone(win: MockWindow, reason: string, exitCode: number) {
  win.webContents.emit("render-process-gone", {}, { reason, exitCode });
}

async function resolveDialog(response: number) {
  const deferred = pendingDialogs.shift();
  if (!deferred) throw new Error("no pending crash dialog");
  deferred.resolve({ response });
  // showRendererCrashDialog 的响应处理在 promise continuation 里；让事件循环走完再断言。
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("desktop crash restart", () => {
  beforeEach(() => {
    vi.resetModules();
    appMock.relaunch.mockClear();
    appMock.exit.mockClear();
    dialogShowMessageBox.mockClear();
    pendingDialogs = [];
    logger.info.mockClear();
    logger.error.mockClear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("clean-exit 与零退出码 killed 不弹恢复弹窗", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    emitGone(win, "clean-exit", 0);
    emitGone(win, "killed", 0);

    expect(dialogShowMessageBox).not.toHaveBeenCalled();
    expect(appMock.relaunch).not.toHaveBeenCalled();
    expect(appMock.exit).not.toHaveBeenCalled();
  });

  it("非零退出码 killed 仍提供恢复入口", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    // 实测 Electron 把 forcefullyCrashRenderer 报成 killed + exitCode=2，必须给恢复弹窗。
    emitGone(win, "killed", 2);

    expect(dialogShowMessageBox).toHaveBeenCalledTimes(1);
  });

  it("crashed 弹一次，重复事件不叠加弹窗", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    emitGone(win, "crashed", 1);
    // 弹窗还开着时又来一个同事故事件，不能叠加第二个弹窗。
    emitGone(win, "crashed", 1);

    expect(dialogShowMessageBox).toHaveBeenCalledTimes(1);
    expect(win.show).toHaveBeenCalledTimes(1);
    const dialogArgs = dialogShowMessageBox.mock.calls[0]?.[1] as Record<string, unknown>;
    expect(dialogArgs.title).toBe("NIBI");
    expect(dialogArgs.buttons).toEqual(["重启应用", "稍后"]);
  });

  it("应用退出中不再弹恢复弹窗", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => true,
      logger,
    });

    emitGone(win, "crashed", 1);

    expect(dialogShowMessageBox).not.toHaveBeenCalled();
  });

  it("选择重启后按 relaunch → exit(0) 顺序执行且只执行一次", async () => {
    const { registerMainWindowCrashRecovery, restartAppAfterCrash } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    emitGone(win, "crashed", 1);
    await resolveDialog(0);
    // 重复点击（重复到达的命令）也不能重启第二次。
    restartAppAfterCrash(logger);

    expect(appMock.relaunch).toHaveBeenCalledTimes(1);
    expect(appMock.exit).toHaveBeenCalledTimes(1);
    expect(appMock.exit).toHaveBeenCalledWith(0);
    expect(appMock.relaunch.mock.invocationCallOrder[0]).toBeLessThan(
      appMock.exit.mock.invocationCallOrder[0]!,
    );
  });

  it("弹窗等待期间应用开始退出，旧响应不再触发重启", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    let quitting = false;
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => quitting,
      logger,
    });

    emitGone(win, "crashed", 1);
    // 用户在弹窗等待期间退出应用；迟到的「重启」响应不能重启一个正在退出的实例。
    quitting = true;
    await resolveDialog(0);

    expect(appMock.relaunch).not.toHaveBeenCalled();
    expect(appMock.exit).not.toHaveBeenCalled();
  });

  it("响应到达时页面已恢复（isCrashed=false）不重启", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    win.webContents.isCrashed.mockReturnValue(false);
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    emitGone(win, "crashed", 1);
    await resolveDialog(0);

    expect(appMock.relaunch).not.toHaveBeenCalled();
    expect(appMock.exit).not.toHaveBeenCalled();
  });

  it("选择稍后不重启，且之后的新崩溃仍能再弹窗", async () => {
    const { registerMainWindowCrashRecovery } = await loadCrashRecovery();
    const win = createMockWindow();
    registerMainWindowCrashRecovery({
      window: win as never,
      getLocale: () => "zh-CN",
      isQuitting: () => false,
      logger,
    });

    emitGone(win, "crashed", 1);
    await resolveDialog(1);
    expect(appMock.relaunch).not.toHaveBeenCalled();
    expect(appMock.exit).not.toHaveBeenCalled();

    // 「稍后」结束后 dedup 打开态复位；新一轮事故仍要有恢复入口。
    emitGone(win, "crashed", 1);
    expect(dialogShowMessageBox).toHaveBeenCalledTimes(2);
    await resolveDialog(1);
  });

  it("restartAppAfterCrash 直接调用只执行一次 relaunch + exit", async () => {
    const { restartAppAfterCrash } = await loadCrashRecovery();

    restartAppAfterCrash(logger);
    restartAppAfterCrash(logger);

    expect(appMock.relaunch).toHaveBeenCalledTimes(1);
    expect(appMock.exit).toHaveBeenCalledTimes(1);
    expect(appMock.exit).toHaveBeenCalledWith(0);
    expect(logger.info).toHaveBeenCalledWith("[crash-recovery] restarting application");
  });
});
