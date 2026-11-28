import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  shellOpenPath: vi.fn(),
}));

vi.mock("electron", () => ({
  shell: {
    openPath: h.shellOpenPath,
  },
  // executableOpenGuard 经 desktopMainIpcHelpers 间接加载；本文件不触发确认框，占位即可。
  BrowserWindow: {},
  dialog: {},
}));

describe("openPathInDefaultApp", () => {
  beforeEach(() => {
    h.shellOpenPath.mockReset();
  });

  it("uses shell.openPath for a local HTML file and reports success", async () => {
    h.shellOpenPath.mockResolvedValue("");
    const { openPathInDefaultApp } = await import("../src/main/desktopMainIpcHelpers.js");
    const logger = { info: vi.fn(), warn: vi.fn() };

    const result = await openPathInDefaultApp("E:\\项目\\preview page.html", logger, vi.fn());

    expect(h.shellOpenPath).toHaveBeenCalledWith("E:\\项目\\preview page.html");
    expect(result).toEqual({ success: true });
    expect(logger.info).toHaveBeenCalledWith("[open-external] 本地文件打开成功", {
      path: "E:\\项目\\preview page.html",
    });
  });

  it("returns and logs the shell error instead of failing silently", async () => {
    h.shellOpenPath.mockResolvedValue("No application is associated with the specified file");
    const { openPathInDefaultApp } = await import("../src/main/desktopMainIpcHelpers.js");
    const logger = { info: vi.fn(), warn: vi.fn() };

    const result = await openPathInDefaultApp("E:\\preview.html", logger, vi.fn());

    expect(result).toEqual({
      success: false,
      error: "No application is associated with the specified file",
    });
    expect(logger.warn).toHaveBeenCalledWith("[open-external] 本地文件打开失败", {
      path: "E:\\preview.html",
      error: "No application is associated with the specified file",
    });
  });

  it("confirms executable files and reports cancelled as success without calling shell", async () => {
    h.shellOpenPath.mockResolvedValue("");
    const { openPathInDefaultApp } = await import("../src/main/desktopMainIpcHelpers.js");
    const logger = { info: vi.fn(), warn: vi.fn() };
    const confirmExecutableOpen = vi.fn().mockResolvedValue(false);

    // jar 在三个平台的可执行后缀表里共有，用例与运行平台无关。
    const cancelled = await openPathInDefaultApp("E:\\工具\\installer.jar", logger, confirmExecutableOpen);

    expect(confirmExecutableOpen).toHaveBeenCalledOnce();
    expect(h.shellOpenPath).not.toHaveBeenCalled();
    expect(cancelled).toEqual({ success: true, cancelled: true });
    expect(logger.info).toHaveBeenCalledWith("[open-external] 用户取消打开可执行类文件", {
      path: expect.stringContaining("installer.jar"),
    });

    const confirmed = await openPathInDefaultApp(
      "E:\\工具\\installer.jar",
      logger,
      vi.fn().mockResolvedValue(true),
    );
    expect(confirmed).toEqual({ success: true });
    expect(h.shellOpenPath).toHaveBeenCalled();
  });
});
