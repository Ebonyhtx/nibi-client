import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PreinstalledToolsViewState } from "@nibi/shared";
import { PreinstalledToolsDialogView } from "@/PreinstalledToolsDialog.js";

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

const platformStub = {
  getPreinstalledToolsState: vi.fn(async () => null),
  removePreinstalledToolEntry: vi.fn(async () => ({
    toolId: "libreoffice",
    removedEntryNames: [],
  })),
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
  unmanagedEntryNames: ["stray"],
};

beforeEach(() => {
  platformStub.getPreinstalledToolsState.mockClear();
  platformStub.removePreinstalledToolEntry.mockClear();
});

describe("PreinstalledToolsDialogView", () => {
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
    // CDN 未接入：不得出现任何「下载/更新」动作按钮（照规格不做假下载按钮）。
    expect(html).not.toContain("preinstalledTools.download");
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

    // CDN 未配置：按钮不出现（真桶 URL 占位：配置 NIBI_PREINSTALLED_TOOLS_CDN_BASE_URL 后才可见）。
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
