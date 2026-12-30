import { createElement } from "react";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DesktopCommandIds } from "@nibi/shared";
import {
  TID_WORKSPACE_HELP_MENU_PREINSTALLED_TOOLS,
  TID_WORKSPACE_HELP_MENU_RESOURCE_MANAGER,
} from "@nibi/shared/test-ids";
import { usePreinstalledToolsDialogStore } from "@/preinstalledToolsDialogStore.js";

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: {
      formatMessage: ({ id }: { id: string }) => id,
    },
    locale: "zh-CN",
  }),
}));

const captured = vi.hoisted(() => ({
  openExternal: vi.fn(),
  exportLogs: vi.fn(async () => ({ success: true })),
  toast: vi.fn(() => 7),
  dismissToast: vi.fn(),
  menuItems: [] as Array<{
    label: string;
    testId?: string;
    disabled?: boolean;
    onSelect: (() => void | Promise<void>) | undefined;
  }>,
  updateMenu: {
    visible: true,
    disabled: false,
    labelId: "titleBar.menu.help.checkForUpdates",
    labelValues: undefined,
  },
  executeDesktopCommand: vi.fn(async () => undefined),
  getDeviceId: vi.fn(() => "device-current"),
}));

vi.mock("@/components/ui/dropdown-menu.js", () => ({
  DropdownMenu: ({ children }: { children: ReactNode }) => createElement("div", null, children),
  DropdownMenuContent: ({ children }: { children: ReactNode }) =>
    createElement("div", null, children),
  DropdownMenuItem: ({
    children,
    onSelect,
    disabled,
    "data-testid": testId,
  }: {
    children: ReactNode;
    onSelect?: () => void | Promise<void>;
    disabled?: boolean;
    "data-testid"?: string;
  }) => {
    const label = Array.isArray(children)
      ? children.filter((child) => typeof child === "string").join("")
      : typeof children === "string"
        ? children
        : "";
    captured.menuItems.push({ label, testId, onSelect, disabled });
    return createElement("div", { "data-testid": testId }, children);
  },
  DropdownMenuSeparator: () => createElement("hr"),
  DropdownMenuTrigger: ({ children }: { children: ReactNode }) =>
    createElement("div", null, children),
}));

vi.mock("@/ControlHintTooltip.js", () => ({
  ControlHintTooltip: ({ children }: { children: ReactNode }) =>
    createElement("div", null, children),
}));

vi.mock("@/components/ui/toast.js", () => ({
  toast: captured.toast,
  dismissToast: captured.dismissToast,
}));

vi.mock("@/feedback/feedbackStore.js", () => ({
  useFeedbackStore: (
    selector: (state: {
      openSubmit: (draft?: unknown) => void;
      openFeatureRequest: () => void;
    }) => unknown,
  ) => selector({ openSubmit: vi.fn(), openFeatureRequest: vi.fn() }),
}));

vi.mock("@/hooks/useDesktopUpdateMenu.js", () => ({
  useDesktopUpdateMenu: (isDesktop: boolean) => ({
    ...captured.updateMenu,
    visible: isDesktop && captured.updateMenu.visible,
    checkForUpdates: () => captured.executeDesktopCommand(DesktopCommandIds.CheckForUpdates),
  }),
}));

vi.mock("@/hooks/usePlatform.js", () => ({
  usePlatform: () => ({
    captureWindowScreenshot: vi.fn(async () => null),
    executeDesktopCommand: captured.executeDesktopCommand,
    exportLogs: captured.exportLogs,
    getDeviceId: captured.getDeviceId,
    openCommunity: vi.fn(async () => undefined),
    openExternal: captured.openExternal,
  }),
}));

describe("WorkspaceHelpMenuButton", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  async function render(isDesktop: boolean | undefined) {
    captured.menuItems = [];
    captured.executeDesktopCommand.mockClear();
    captured.exportLogs.mockClear();
    captured.toast.mockClear();
    captured.dismissToast.mockClear();
    captured.getDeviceId.mockClear();
    const { WorkspaceHelpMenuButton } = await import("@/WorkspaceHelpMenuButton.js");
    return renderToStaticMarkup(createElement(WorkspaceHelpMenuButton, { isDesktop }));
  }

  it("桌面端渲染资源管理器项，点击走 OpenResourceManager 命令", async () => {
    // 原因：Windows/Linux 没有原生菜单栏，自绘箭头菜单也已下线，问号菜单是资源管理器唯一入口。
    const html = await render(true);

    expect(html).toContain("titleBar.menu.help.resourceManager");
    const item = captured.menuItems.find(
      (entry) => entry.testId === TID_WORKSPACE_HELP_MENU_RESOURCE_MANAGER,
    );
    expect(item).toBeDefined();
    await item!.onSelect?.();
    expect(captured.executeDesktopCommand).toHaveBeenCalledWith(
      DesktopCommandIds.OpenResourceManager,
    );
  });

  it("Web 端（isDesktop 缺省 / false）不渲染资源管理器项", async () => {
    for (const isDesktop of [undefined, false]) {
      const html = await render(isDesktop);
      expect(html).not.toContain("titleBar.menu.help.resourceManager");
      expect(
        captured.menuItems.some(
          (entry) => entry.testId === TID_WORKSPACE_HELP_MENU_RESOURCE_MANAGER,
        ),
      ).toBe(false);
    }
  });

  it("桌面端关于项位于最后，点击复用 ShowAbout", async () => {
    await render(true);
    const index = captured.menuItems.findIndex(
      (entry) => entry.label === "titleBar.menu.help.about",
    );
    expect(index).toBeGreaterThan(0);
    expect(index).toBe(captured.menuItems.length - 1);
    await captured.menuItems[index]?.onSelect?.();
    expect(captured.executeDesktopCommand).toHaveBeenCalledExactlyOnceWith(
      DesktopCommandIds.ShowAbout,
    );
  });

  it("Web 和手机远控不显示桌面关于入口", async () => {
    for (const isDesktop of [undefined, false]) {
      expect(await render(isDesktop)).not.toContain("titleBar.menu.help.about");
    }
  });

  it("资源管理器之后显示预装工具与检查更新，预装工具打开管理页 store", async () => {
    await render(true);
    const preinstalledIndex = captured.menuItems.findIndex(
      (entry) => entry.testId === TID_WORKSPACE_HELP_MENU_PREINSTALLED_TOOLS,
    );
    expect(preinstalledIndex).toBeGreaterThan(0);
    expect(captured.menuItems[preinstalledIndex - 1]?.testId).toBe(
      TID_WORKSPACE_HELP_MENU_RESOURCE_MANAGER,
    );
    // 打开管理页走 store，不发桌面命令（Dialog 由 RootShell 挂载）。
    expect(usePreinstalledToolsDialogStore.getState().open).toBe(false);
    await captured.menuItems[preinstalledIndex]?.onSelect?.();
    expect(usePreinstalledToolsDialogStore.getState().open).toBe(true);
    expect(captured.executeDesktopCommand).not.toHaveBeenCalled();
    usePreinstalledToolsDialogStore.getState().closeDialog();
    const index = captured.menuItems.findIndex(
      (entry) => entry.label === "titleBar.menu.help.checkForUpdates",
    );
    expect(index).toBe(preinstalledIndex + 1);
    await captured.menuItems[index]?.onSelect?.();
    expect(captured.executeDesktopCommand).toHaveBeenCalledExactlyOnceWith(
      DesktopCommandIds.CheckForUpdates,
    );
  });

  it("Web 与 Preview 不显示检查更新", async () => {
    expect(await render(false)).not.toContain("titleBar.menu.help.checkForUpdates");
    captured.updateMenu.visible = false;
    try {
      expect(await render(true)).not.toContain("titleBar.menu.help.checkForUpdates");
    } finally {
      captured.updateMenu.visible = true;
    }
  });

  it("桌面导出日志复用平台导出及共享提示", async () => {
    await render(true);
    const item = captured.menuItems.find(
      (entry) => entry.label === "titleBar.menu.help.exportLogs",
    );
    expect(item).toBeDefined();
    await item!.onSelect?.();
    expect(captured.exportLogs).toHaveBeenCalledExactlyOnceWith();
    expect(captured.toast).toHaveBeenCalledWith("sidebar.exportLogs.pending", {
      durationMs: Number.POSITIVE_INFINITY,
    });
    expect(captured.dismissToast).toHaveBeenCalledWith(7);
  });

  it("Web 和手机远控不显示本地导出日志入口", async () => {
    for (const isDesktop of [undefined, false]) {
      expect(await render(isDesktop)).not.toContain("titleBar.menu.help.exportLogs");
      expect(captured.exportLogs).not.toHaveBeenCalled();
    }
  });

  it("桌面帮助菜单复制当前设备号并给出成功提示", async () => {
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });

    await render(true);
    const item = captured.menuItems.find(
      (entry) => entry.label === "titleBar.menu.help.copyDeviceId",
    );
    expect(item).toBeDefined();
    await item!.onSelect?.();

    // 设备号必须来自既有权威读取路径 platform.getDeviceId()，而不是菜单自造值。
    expect(captured.getDeviceId).toHaveBeenCalledExactlyOnceWith();
    expect(writeText).toHaveBeenCalledExactlyOnceWith("device-current");
    expect(captured.toast).toHaveBeenCalledWith("workspaceHeader.help.copyDeviceIdSucceeded");
  });

  it("Web 和手机远控不显示复制设备号入口", async () => {
    for (const isDesktop of [undefined, false]) {
      expect(await render(isDesktop)).not.toContain("titleBar.menu.help.copyDeviceId");
      expect(captured.getDeviceId).not.toHaveBeenCalled();
    }
  });

  it("桌面两组一条分隔线，导出日志位于桌面组首项，Web 仅帮助组", async () => {
    for (const desktop of [true, false]) {
      const html = await render(desktop);
      expect(captured.menuItems.map((item) => item.label)).toEqual([
        "workspaceHeader.help.docs",
        "workspaceHeader.help.community",
        "workspaceHeader.help.issueReport",
        "workspaceHeader.help.productRequest",
        ...(desktop
          ? [
              "titleBar.menu.help.exportLogs",
              "titleBar.menu.help.resourceManager",
              "titleBar.menu.help.preinstalledTools",
              "titleBar.menu.help.checkForUpdates",
              "titleBar.menu.help.copyDeviceId",
              "titleBar.menu.help.about",
            ]
          : []),
      ]);
      expect((html.match(/<hr/g) ?? []).length).toBe(desktop ? 1 : 0);
    }
  });

  it("桌面端与 Web 端都保留原有帮助项", async () => {
    for (const isDesktop of [true, false]) {
      const html = await render(isDesktop);
      for (const id of [
        "workspaceHeader.help.issueReport",
        "workspaceHeader.help.productRequest",
        "workspaceHeader.help.community",
        "workspaceHeader.help.docs",
      ]) {
        expect(html).toContain(id);
      }
    }
  });
});
