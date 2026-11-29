/** @vitest-environment jsdom */

import { createElement, type ReactElement, type ReactNode } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { GitRepositorySummary } from "@nibi/shared";

beforeAll(() => {
  class ResizeObserverStub {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  Object.defineProperty(window, "ResizeObserver", { writable: true, value: ResizeObserverStub });
  Object.defineProperty(globalThis, "ResizeObserver", {
    writable: true,
    value: ResizeObserverStub,
  });
  // jsdom 的 Range 没有几何接口；胶囊宽度测量补零值桩（结果=不折叠标题）。
  const zeroRect = () => ({
    width: 0,
    height: 0,
    top: 0,
    left: 0,
    right: 0,
    bottom: 0,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  });
  const rangeProto = Range.prototype as unknown as {
    getBoundingClientRect?: () => DOMRect;
    getClientRects?: () => DOMRectList;
  };
  if (!rangeProto.getBoundingClientRect) {
    rangeProto.getBoundingClientRect = zeroRect as () => DOMRect;
  }
  if (!rangeProto.getClientRects) {
    rangeProto.getClientRects = () => [zeroRect()] as unknown as DOMRectList;
  }
});

vi.mock("@/ControlHintTooltip.js", () => ({
  ControlHintTooltip: ({ children }: { children: ReactNode }) => children,
}));

vi.mock("@/GitActionMenu.js", () => ({
  GitActionMenu: () => createElement("div", { "data-testid": "mock-git-action-menu" }),
}));

vi.mock("@/GitBranchSwitcher.js", () => ({
  GitBranchSwitcher: () => createElement("div", { "data-testid": "mock-git-branch-switcher" }),
}));

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: {
      formatMessage: ({ id }: { id: string }, values?: Record<string, string | number>) =>
        values && Object.keys(values).length > 0
          ? `${id}:${Object.values(values).join("/")}`
          : id,
    },
    locale: "zh-CN",
  }),
}));

const repositorySummary: GitRepositorySummary = {
  workspacePath: "/repo",
  repoRoot: "/repo",
  workspaceInRepoPath: "",
  autoRefreshWatchPaths: [],
  branchName: "main",
  trackingBranchName: "origin/main",
  headRefType: "branch",
  ahead: 0,
  behind: 0,
  isDirty: true,
  isGitAvailable: true,
  isRepository: true,
};

afterEach(() => {
  cleanup();
});

describe("ConversationStatusPanel Git review entry", () => {
  it("opens the preferred worktree source from the git capsule popover", async () => {
    const onOpenGitReview = vi.fn();
    const { ComposerStatusRow, ConversationStatusPanel } = await import(
      "@/v4/ConversationStatusPanel.js"
    );

    render(
      createElement(
        ComposerStatusRow,
        null,
        createElement(ConversationStatusPanel, {
          workspacePath: "/repo",
          gitSummary: repositorySummary,
          gitDirtyFileCount: 1,
          gitWorktreeReviewSourceId: "staged",
          gitWorktreeChangeSummary: { added: 12, removed: 3 },
          onRefreshGit: vi.fn(),
          onOpenGitReview,
        }) as ReactElement,
      ),
    );

    // 胶囊 → 浮层 → 既有 Changes 入口：入口回调与来源身份链路保持不变。
    fireEvent.click(document.querySelector('[data-status-capsule="git"]') as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector('[data-status-capsule-content="git"]')).not.toBeNull();
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: /chat\.statusPanel\.changes/u,
      }),
    );

    expect(onOpenGitReview).toHaveBeenCalledOnce();
    expect(onOpenGitReview).toHaveBeenCalledWith("staged");
    // 导航前关浮层（closeOnNavigate），子会话标签切换只隐藏内容时不丢 Portal 锚点。
    expect(document.querySelector('[data-status-capsule-content="git"]')).toBeNull();
  });
});
