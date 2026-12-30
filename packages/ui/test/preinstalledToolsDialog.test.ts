import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PreinstalledToolInstallProgress,
  PreinstalledToolsViewState,
} from "@nibi/shared";
import {
  INSTALL_PROGRESS_MESSAGE_KEYS,
  PreinstalledToolsDialogView,
  groupInstallableTools,
  groupStatus,
  installFailureMessageKey,
} from "@/PreinstalledToolsDialog.js";

// 组件测试沿用 workspaceHelpMenuButton 先例：静态渲染 + hooks 替身。
vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: {
      formatMessage: ({ id }: { id: string }, values?: Record<string, string | number>) => {
        let text = id;
        for (const [key, value] of Object.entries(values ?? {})) {
          text = text.replaceAll(`{${key}}`, String(value));
        }
        return text;
      },
    },
  }),
}));

type ProgressHandler = (progress: PreinstalledToolInstallProgress) => void;
const progressHandlers: ProgressHandler[] = [];

const platformStub = {
  getPreinstalledToolsState: vi.fn(async () => null),
  removePreinstalledToolEntry: vi.fn(async () => ({
    toolId: "libreoffice",
    removedEntryNames: [],
  })),
  installPreinstalledTool: vi.fn(async () => ({
    status: "failed" as const,
    failure: { phase: "runtime-check" as const, message: "check failed" },
  })),
  onPreinstalledToolInstallProgress: vi.fn((handler: ProgressHandler) => {
    progressHandlers.push(handler);
    return () => {
      const index = progressHandlers.indexOf(handler);
      if (index >= 0) progressHandlers.splice(index, 1);
    };
  }),
};

vi.mock("@/hooks/usePlatform.js", () => ({
  usePlatform: () => platformStub,
}));

vi.mock("@/logger.js", () => ({ logger: { warn: vi.fn() } }));

// Radix Dialog/AlertDialog 走 Portal + Presence，静态渲染里不落内容；
// 这里换成透传元素（测试文件保持 .test.ts：runner 的 include 只收 .test.ts）。
const fakeDialogModules = vi.hoisted(() => {
  const makeFake = (testId: string) => {
    const Fake = ({ children, ...rest }: { children?: unknown } & Record<string, unknown>) =>
      createElement("div", { ...rest, "data-fake": testId }, children as ReactNode);
    return Fake;
  };
  return {
    dialog: {
      Dialog: makeFake("dialog"),
      DialogContent: makeFake("dialog-content"),
      DialogHeader: makeFake("dialog-header"),
      DialogTitle: makeFake("dialog-title"),
      DialogDescription: makeFake("dialog-description"),
      DialogFooter: makeFake("dialog-footer"),
    },
    alertDialog: {
      AlertDialog: makeFake("alert-dialog"),
      AlertDialogContent: makeFake("alert-dialog-content"),
      AlertDialogHeader: makeFake("alert-dialog-header"),
      AlertDialogTitle: makeFake("alert-dialog-title"),
      AlertDialogDescription: makeFake("alert-dialog-description"),
      AlertDialogFooter: makeFake("alert-dialog-footer"),
      AlertDialogCancel: makeFake("alert-dialog-cancel"),
      AlertDialogAction: makeFake("alert-dialog-action"),
    },
  };
});
vi.mock("@/components/ui/dialog.js", () => fakeDialogModules.dialog);
vi.mock("@/components/ui/alert-dialog.js", () => fakeDialogModules.alertDialog);

const loadedState: PreinstalledToolsViewState = {
  binDir: "C:/d/.nibi/preinstalled-tools/production/bin",
  catalogAvailable: true,
  cdnConfigured: false,
  tools: [
    {
      toolId: "libreoffice",
      displayName: "LibreOffice",
      version: "25.8.2",
      installDir: "C:/Users/me/AppData/Local/NIBI/libreoffice",
      entries: [
        {
          name: "soffice",
          target: "C:/Users/me/AppData/Local/NIBI/libreoffice/program/soffice.com",
          present: true,
        },
      ],
      entryOutOfSync: false,
      downloadable: false,
    },
  ],
  installable: [],
  unmanagedEntryNames: ["stray"],
};

type Installable = PreinstalledToolsViewState["installable"][number];

const installableTool = (toolId: string, status: Installable["status"] = "install"): Installable => ({
  toolId,
  displayName: toolId,
  version: "1.0.0",
  resourceId: `${toolId}-1.0.0-win32-x64-r1`,
  status,
  downloadSizeBytes: 3_504_653,
  installedSizeBytes: 9_270_487,
});

const render = (state: PreinstalledToolsViewState | null, loadFailed = false) =>
  renderToStaticMarkup(
    createElement(PreinstalledToolsDialogView, {
      state,
      loadFailed,
      onClose: () => {},
      onRefresh: () => {},
    }),
  );

beforeEach(() => {
  platformStub.getPreinstalledToolsState.mockClear();
  platformStub.removePreinstalledToolEntry.mockClear();
  platformStub.installPreinstalledTool.mockClear();
  platformStub.installPreinstalledTool.mockImplementation(async () => ({
    status: "failed" as const,
    failure: { phase: "runtime-check" as const, message: "check failed" },
  }));
  progressHandlers.length = 0;
});

describe("分组（能力包）", () => {
  it("七个制品按能力分成两个包；未知工具进「其它」", () => {
    const installable = [
      installableTool("python"),
      installableTool("qpdf"),
      installableTool("pandoc"),
      installableTool("poppler"),
      installableTool("libreoffice"),
      installableTool("nibi-math-venv"),
      installableTool("nibi-math-tex"),
      installableTool("future-tool"),
    ];
    const groups = groupInstallableTools(installable);
    expect(groups.map((group) => group.groupId)).toEqual(["documents", "math", "other"]);
    expect(groups[0]!.tools.map((tool) => tool.toolId)).toEqual([
      "python",
      "qpdf",
      "pandoc",
      "poppler",
      "libreoffice",
    ]);
    expect(groups[1]!.tools.map((tool) => tool.toolId)).toEqual([
      "nibi-math-venv",
      "nibi-math-tex",
    ]);
    expect(groups[2]!.tools.map((tool) => tool.toolId)).toEqual(["future-tool"]);
  });

  it("空组不展示；组状态四态判定", () => {
    expect(groupInstallableTools([])).toEqual([]);
    expect(groupInstallableTools([installableTool("qpdf")])).toHaveLength(1);
    expect(groupStatus([installableTool("qpdf", "upToDate")])).toEqual({ kind: "ready" });
    expect(groupStatus([installableTool("qpdf", "install")])).toEqual({ kind: "notInstalled" });
    expect(
      groupStatus([installableTool("qpdf", "upToDate"), installableTool("pandoc", "install")]),
    ).toEqual({ kind: "partial", installed: 1, total: 2 });
    expect(
      groupStatus([installableTool("qpdf", "upToDate"), installableTool("pandoc", "update")]),
    ).toEqual({ kind: "update", count: 1 });
  });
});

describe("PreinstalledToolsDialogView（用户视图：能力包 + 已装列表）", () => {
  it("主视图不暴露工程细节：无安装引导、无入口目录、无入口文件", () => {
    const html = render(loadedState);
    expect(html).toContain("preinstalled-tools-card");
    expect(html).toContain("LibreOffice");
    expect(html).toContain("25.8.2");
    expect(html).not.toContain("preinstalledTools.installGuide");
    expect(html).not.toContain("preinstalledTools.binDir");
    expect(html).not.toContain('data-entry-name="soffice"');
    expect(html).not.toContain("preinstalledTools.installDir");
    // 诊断区存在但默认折叠。
    expect(html).toContain("preinstalled-tools-advanced");
    expect(html).not.toContain("preinstalled-tools-bin-dir");
  });

  it("已装条目有移除按钮；清单不可用时不给移除（fail-safe）", () => {
    const html = render(loadedState);
    expect(html).toContain("preinstalled-tools-remove");
    expect(html).toContain("preinstalledTools.remove");
    const readOnly = render({
      ...loadedState,
      catalogAvailable: false,
      tools: null,
      unmanagedEntryNames: [],
    });
    expect(readOnly).toContain("preinstalled-tools-catalog-unavailable");
    expect(readOnly).not.toContain("preinstalled-tools-card");
    expect(readOnly).not.toContain("preinstalledTools.remove");
  });

  it("未装的能力包显示「准备」与体积；CDN 未配置不出现按钮", () => {
    const state: PreinstalledToolsViewState = {
      ...loadedState,
      cdnConfigured: true,
      installable: [
        installableTool("python"),
        installableTool("qpdf"),
        installableTool("pandoc"),
        installableTool("poppler"),
        installableTool("libreoffice"),
        installableTool("nibi-math-venv"),
        installableTool("nibi-math-tex"),
      ],
    };
    const html = render(state);
    expect(html).toContain("preinstalled-tools-installable-section");
    expect(html).toContain('data-bundle-id="documents"');
    expect(html).toContain('data-bundle-id="math"');
    expect(html).toContain('data-bundle-status="notInstalled"');
    expect(html).toContain('data-testid="preinstalled-tools-bundle-install"');
    expect(html).toContain('data-action="notInstalled"');
    expect(html).toContain("preinstalledTools.bundlePrepare");
    expect(html).toContain("preinstalledTools.bundleSize");
    // 组内条目默认折叠：不渲染单个工具行。
    expect(html).not.toContain("preinstalled-tools-tool-row");

    const unconfigured = render({ ...state, cdnConfigured: false });
    expect(unconfigured).not.toContain('data-testid="preinstalled-tools-bundle-install"');

    // 清单不可用时隐藏“准备”CTA 与孤立的“已准备工具”空段落，仅保留不可用提示。
    const unavailableCatalog = render({
      ...state,
      catalogAvailable: false,
      tools: null,
    });
    expect(unavailableCatalog).not.toContain('data-testid="preinstalled-tools-bundle-install"');
    expect(unavailableCatalog).not.toContain('data-testid="preinstalled-tools-installed-section"');
  });

  it("部分安装显示补全；可更新显示更新；全部就绪不出现按钮", () => {
    const partial = render({
      ...loadedState,
      cdnConfigured: true,
      installable: [
        installableTool("python", "upToDate"),
        installableTool("qpdf", "install"),
        installableTool("pandoc", "install"),
        installableTool("poppler", "install"),
        installableTool("libreoffice", "install"),
      ],
    });
    expect(partial).toContain('data-bundle-status="partial"');
    expect(partial).toContain('data-action="partial"');
    expect(partial).toContain("preinstalledTools.bundlePartial");
    expect(partial).toContain("preinstalledTools.bundleComplete");

    const update = render({
      ...loadedState,
      cdnConfigured: true,
      installable: [
        installableTool("python", "upToDate"),
        installableTool("qpdf", "update"),
        installableTool("pandoc", "upToDate"),
        installableTool("poppler", "upToDate"),
        installableTool("libreoffice", "upToDate"),
      ],
    });
    expect(update).toContain('data-bundle-status="update"');
    expect(update).toContain('data-action="update"');
    expect(update).toContain("preinstalledTools.bundleUpdate");

    const ready = render({
      ...loadedState,
      cdnConfigured: true,
      installable: [installableTool("python", "upToDate")],
    });
    expect(ready).toContain('data-bundle-status="ready"');
    expect(ready).toContain("preinstalled-tools-bundle-ready");
    expect(ready).not.toContain('data-testid="preinstalled-tools-bundle-install"');
  });

  it("入口缺席：已装行显示 entryOutOfSync 徽标", () => {
    const html = render({
      ...loadedState,
      tools: [
        {
          ...loadedState.tools[0]!,
          entries: [{ ...loadedState.tools[0]!.entries[0]!, present: false }],
          entryOutOfSync: true,
        },
      ],
      unmanagedEntryNames: [],
    });
    expect(html).toContain("preinstalled-tools-entry-out-of-sync");
    expect(html).toContain("preinstalledTools.entryOutOfSync");
  });

  it("空清单显示空态；读取失败显示失败告警；未返回时显示加载中", () => {
    expect(render({ ...loadedState, tools: [], unmanagedEntryNames: [] })).toContain(
      "preinstalled-tools-empty",
    );
    expect(render(null, true)).toContain("preinstalled-tools-load-failed");
    expect(render(null)).toContain("preinstalled-tools-loading");
  });

  it("失败分类映射：download 阶段复用 downloadFailed 文案，其余阶段用 installFailed", () => {
    expect(installFailureMessageKey("download")).toBe("downloadFailed");
    expect(installFailureMessageKey("network-only" as never)).toBe("installFailed");
    for (const phase of [
      "builtin-catalog",
      "local-catalog",
      "unpack",
      "rewrite",
      "required-files",
      "publish",
      "runtime-check",
      "entries",
      "catalog-write",
    ] as const) {
      expect(installFailureMessageKey(phase)).toBe("installFailed");
    }
  });

  it("进度相位 → 文案 key 映射完整（download 相位带字节插值）", () => {
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.downloading).toBe("installPhaseDownloading");
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.verifying).toBe("installPhaseVerifying");
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.unpacking).toBe("installPhaseUnpacking");
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.publishing).toBe("installPhasePublishing");
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.checking).toBe("installPhaseChecking");
    expect(INSTALL_PROGRESS_MESSAGE_KEYS.registering).toBe("installPhaseRegistering");
  });
});
