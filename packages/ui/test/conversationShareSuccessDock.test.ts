// @vitest-environment jsdom
import { createElement } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { TooltipProvider } from "@/components/ui/tooltip.js";
import { ConversationShareSuccessDock } from "@/v4/ConversationShareSuccessDock.js";

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    locale: "zh-CN",
    intl: {
      formatMessage: ({ id }: { id: string }, values?: Record<string, string | number>) =>
        values ? `${id}:${JSON.stringify(values)}` : id,
    },
  }),
}));

afterEach(() => cleanup());

describe("ConversationShareSuccessDock", () => {
  it("成功态只保留标题和打开/复制两个业务操作", () => {
    const onOpen = vi.fn();
    const onCopy = vi.fn();
    const onDismiss = vi.fn();

    render(
      createElement(ConversationShareSuccessDock, {
        title: "每日 AI 新闻汇总",
        onOpen,
        onCopy,
        onDismiss,
      }),
    );

    const dock = screen.getByTestId("conversation-share-success-dock");
    expect(dock).toBeTruthy();
    expect(screen.getByTestId("conversation-share-success-status").textContent).toContain(
      "conversationShare.result.title",
    );
    expect(screen.getByTestId("conversation-share-result-title").textContent).toBe(
      "每日 AI 新闻汇总",
    );
    expect(screen.queryByTestId("conversation-share-permission-picker")).toBeNull();
    expect(screen.queryByTestId("conversation-share-back")).toBeNull();
    expect(screen.queryByText("conversationShare.partial.cancel")).toBeNull();
    expect(screen.queryByTestId("conversation-share-selection-hint")).toBeNull();

    const actions = screen
      .getByTestId("conversation-share-success-actions")
      .querySelectorAll("button");
    expect(actions).toHaveLength(2);
    fireEvent.click(screen.getByTestId("conversation-share-open-browser"));
    fireEvent.click(screen.getByTestId("conversation-share-copy-link"));
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(onCopy).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("conversation-share-success-dismiss"));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it("展示服务端返回的链接到期时间", () => {
    render(
      createElement(ConversationShareSuccessDock, {
        title: "每日 AI 新闻汇总",
        expiresAt: Date.UTC(2026, 10, 20, 12, 30),
        onOpen: vi.fn(),
        onCopy: vi.fn(),
        onDismiss: vi.fn(),
      }),
    );
    const expires = screen.getByTestId("conversation-share-expires-at");
    expect(expires.textContent).toContain("conversationShare.result.expiresAt");
  });

  it("没有到期时间时不猜一个时间", () => {
    render(
      createElement(ConversationShareSuccessDock, {
        title: "每日 AI 新闻汇总",
        onOpen: vi.fn(),
        onCopy: vi.fn(),
        onDismiss: vi.fn(),
      }),
    );
    expect(screen.queryByTestId("conversation-share-expires-at")).toBeNull();
  });

  it("部分成功时保留成功状态并展示未完整包含提示与分组明细", () => {
    render(
      createElement(
        TooltipProvider,
        null,
        createElement(ConversationShareSuccessDock, {
          title: "Share",
          onOpen: vi.fn(),
          onCopy: vi.fn(),
          onDismiss: vi.fn(),
          warnings: {
            issues: [
              {
                code: "artifact_read_failed",
                scope: "artifact",
                artifactDisplayName: "报告.pdf",
              },
              {
                code: "tool_presentation_unavailable",
                scope: "turn",
                turnOrdinal: 1,
                actual: 2,
              },
            ],
          },
        }),
      ),
    );

    expect(screen.getByTestId("conversation-share-success-status").textContent).toContain(
      "conversationShare.result.title",
    );
    const warning = screen.getByTestId("conversation-share-success-warning");
    expect(warning.textContent).toContain("conversationShare.warning.banner");
    expect(warning.textContent).not.toContain("2");
    fireEvent.click(screen.getByTestId("conversation-share-success-warning-details"));
    expect(screen.getByTestId("conversation-share-warning-group-files").textContent).toContain(
      "conversationShare.warning.artifactSkipped",
    );
    expect(screen.getByTestId("conversation-share-warning-group-degraded").textContent).toContain(
      "conversationShare.warning.toolPresentationUnavailable",
    );
  });
});
