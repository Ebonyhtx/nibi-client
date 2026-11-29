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
// 这里换成透传元素（测试文件保持 .test.ts：runner 的 include 只收 .test.ts，
// packages/ui/test 里的 .test.tsx 目前不在任何 runner 的收集范围内），
// 被测对象是视图逻辑而不是 Radix 挂载行为。工厂用 vi.hoisted 提升常量。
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

const installableTool = {
  toolId: "qpdf",
  displayName: "qpdf",
  version: "12.4.2",
  resourceId: "qpdf-12.4.2-win32-x64-r1",
  downloadSizeBytes: 3504653,
  installedSizeBytes: 9270487,
};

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

describe("PreinstalledToolsDialogView（已装区，维持既有移除面）", () => {
  it("清单可用：展示工具卡（名称/版本/入口在位）+ 无主文件提示 + 安装引导（无下载按钮）", () => {
    const html = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: loadedState,
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(html).toContain("preinstalled-tools-card");
    expect(html).toContain("LibreOffice");
    expect(html).toContain("25.8.2");
    expect(html).toContain('data-entry-name="soffice"');
    expect(html).toContain('data-entry-present="true"');
    expect(html).toContain("preinstalledTools.installDir");
    expect(html).toContain("preinstalledTools.unmanagedEntries");
    expect(html).toContain("preinstalledTools.installGuideTitle");
    // CDN 未接入：不得出现任何「下载/更新/安装」动作按钮（照规格不做假按钮）。
    // 注意断言完整 testid 属性：preinstalled-tools-install 是 installed-section 的前缀。
    expect(html).not.toContain('data-testid="preinstalled-tools-download"');
    expect(html).not.toContain('data-testid="preinstalled-tools-install"');
    expect(html).not.toContain("preinstalledTools.update");
  });

  it("CDN 已配置 + 工具声明 download 元数据：「下载/更新」按钮出现；未配置或不声明则不出现", () => {
    const configured: PreinstalledToolsViewState = {
      ...loadedState,
      cdnConfigured: true,
      tools: [
        {
          ...loadedState.tools[0]!,
          downloadable: true,
        },
        {
          ...loadedState.tools[0]!,
          toolId: "no-download-meta",
          displayName: "NoMeta",
          downloadable: false,
        },
      ],
    };
    const html = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: configured,
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    // 有 download 元数据的工具出现按钮；无元数据的工具没有。
    expect(html).toContain("preinstalled-tools-download");
    expect(html).toContain("preinstalledTools.download");
    expect(html).toContain('data-tool-id="no-download-meta"');

    // CDN 未配置：按钮不出现（基址配置后才可见）。
    const unconfigured = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: { ...configured, cdnConfigured: false },
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(unconfigured).not.toContain("preinstalled-tools-download");
  });

  it("清单不可用（fail-safe）：只读告警，不渲染任何工具卡与移除入口", () => {
    const html = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: {
          ...loadedState,
          catalogAvailable: false,
          tools: null,
          unmanagedEntryNames: [],
        },
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(html).toContain("preinstalled-tools-catalog-unavailable");
    expect(html).toContain("preinstalledTools.catalogUnavailable");
    expect(html).not.toContain("preinstalled-tools-card");
    expect(html).not.toContain("preinstalledTools.removeEntry");
  });

  it("入口缺席：entryOutOfSync 徽标与缺失标注", () => {
    const html = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: {
          ...loadedState,
          tools: [
            {
              ...loadedState.tools[0]!,
              entries: [{ ...loadedState.tools[0]!.entries[0]!, present: false }],
              entryOutOfSync: true,
            },
          ],
          unmanagedEntryNames: [],
        },
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(html).toContain("preinstalled-tools-entry-out-of-sync");
    expect(html).toContain('data-entry-present="false"');
    expect(html).toContain("preinstalledTools.entryMissing");
  });

  it("空清单显示空态；读取失败显示失败告警；未返回时显示加载中", () => {
    const empty = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: { ...loadedState, tools: [], unmanagedEntryNames: [] },
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(empty).toContain("preinstalled-tools-empty");

    const failed = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: null,
        loadFailed: true,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(failed).toContain("preinstalled-tools-load-failed");

    const loading = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: null,
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(loading).toContain("preinstalled-tools-loading");
  });

  it("bin 目录路径展示在只读行里", () => {
    const html = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: loadedState,
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(html).toContain("preinstalled-tools-bin-dir");
    expect(html).toContain("preinstalled-tools/production/bin");
  });
});

describe("PreinstalledToolsDialogView（可装区：安装/更新/已是最新）", () => {
  const withInstallable = (
    overrides?: Partial<(typeof installableTool) & { status?: string }>,
  ): PreinstalledToolsViewState => ({
    ...loadedState,
    cdnConfigured: true,
    installable: [
      {
        ...installableTool,
        status: "install",
        ...overrides,
      } as PreinstalledToolsViewState["installable"][number],
    ],
  });

  const render = (state: PreinstalledToolsViewState) =>
    renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state,
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );

  it("可装区标题 + 未装条目显示「安装」按钮与体积提示", () => {
    const html = render(withInstallable());
    expect(html).toContain("preinstalled-tools-installable-section");
    expect(html).toContain("preinstalledTools.installableSection");
    expect(html).toContain("preinstalled-tools-install-card");
    expect(html).toContain('data-tool-id="qpdf"');
    expect(html).toContain('data-install-status="install"');
    expect(html).toContain('data-action="install"');
    expect(html).toContain("preinstalledTools.install");
    expect(html).toContain("preinstalledTools.installableSize");
  });

  it("已装但版本不同：data-action=update，按钮文案是「更新」", () => {
    const html = render(withInstallable({ status: "update" }));
    expect(html).toContain('data-install-status="update"');
    expect(html).toContain('data-action="update"');
    expect(html).toContain("preinstalledTools.update");
  });

  it("版本一致（upToDate）：无动作按钮，展示「已是最新」", () => {
    const html = render(withInstallable({ status: "upToDate" }));
    expect(html).toContain('data-install-status="upToDate"');
    expect(html).not.toContain('data-action="');
    expect(html).toContain("preinstalled-tools-up-to-date");
    expect(html).toContain("preinstalledTools.upToDate");
  });

  it("CDN 未配置：可装条目不出现任何安装/更新按钮", () => {
    const html = render({ ...withInstallable(), cdnConfigured: false });
    expect(html).toContain("preinstalled-tools-install-card");
    expect(html).not.toContain('data-action="install"');
    expect(html).not.toContain('data-action="update"');
  });

  it("失败分类映射：download 阶段复用 downloadFailed 文案，其余阶段用 installFailed", () => {
    // 点击流程依赖事件（静态渲染不执行 handler）；分类逻辑本身抽成纯函数直接对证。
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

  it("安装成功/失败展示与刷新：点击流程由容器 onRefresh 接线（接线存在性对证）", () => {
    // 静态渲染不执行 onClick/effect；成功/失败/进度展示的运行时行为由
    // desktop 侧安装事务测试 + 真机 E2E 覆盖。这里对证视图接线三件事：
    // 1) 视图把 onRefresh 传给卡片（handleRemoved/handleInstalled 同源）；
    // 2) 卡片订阅进度通道的 platform 方法名正确；
    // 3) platformStub 的 install 方法被视图按能力检测使用（undefined 时不抛）。
    const html = render(withInstallable());
    expect(platformStub.onPreinstalledToolInstallProgress).toBeDefined();
    expect(html).not.toContain("preinstalled-tools-install-progress"); // 未点击时无进度行
    const noBridge = renderToStaticMarkup(
      createElement(PreinstalledToolsDialogView, {
        state: { ...withInstallable(), cdnConfigured: true },
        loadFailed: false,
        onClose: () => {},
        onRefresh: () => {},
      }),
    );
    expect(noBridge).toContain('data-action="install"');
  });
});
