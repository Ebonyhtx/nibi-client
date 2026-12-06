// @vitest-environment jsdom
import { createElement } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    locale: "zh-CN",
    intl: {
      formatMessage: ({ id }: { id: string }) =>
        ({
          "occupationOnboarding.suggestionsHeading": "推荐任务",
          "chat.officeSuggestions.refresh": "换一批",
          "chat.officeSuggestions.closeTitle": "关闭推荐",
          "chat.officeSuggestions.closeDescription": "关闭后可在设置中重新开启。",
          "common.cancel": "取消",
          "common.confirm": "确认",
        })[id] ?? id,
    },
  }),
}));

import { ConversationDraftSuggestedPrompts } from "@/v4/ConversationDraftSuggestedPrompts.js";
import type { DraftSuggestedPromptItem } from "@/v4/draftSuggestedPromptItems.js";

const items: DraftSuggestedPromptItem[] = [
  {
    id: "recent-commits",
    label: { cn: "检查 commit", en: "Check commits" },
    prompt: { cn: "检查当前工作区的 commit。", en: "Check workspace commits." },
  },
  {
    id: "create-pdf",
    iconName: "file-text",
    label: { cn: "制作 PDF", en: "Create PDF" },
    prompt: {
      cn: "根据当前工作区制作 PDF。",
      en: "Create a PDF from the workspace.",
    },
    plugin: {
      stableId: "document-skills@nibi-official",
      label: { cn: "文档技能", en: "Document skills" },
    },
  },
];

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("ConversationDraftSuggestedPrompts", () => {
  it("renders localized labels while preserving prompts for selection", () => {
    const view = render(createElement(ConversationDraftSuggestedPrompts, { items }));
    const rows = screen.getAllByRole("button");

    expect(rows).toHaveLength(items.length);
    for (const [index, item] of items.entries()) {
      expect(rows[index]?.textContent).toBe(item.label.cn);
      expect(rows[index]?.getAttribute("aria-label")).toBe(item.label.cn);
      expect(rows[index]?.getAttribute("title")).toBe(item.label.cn);
      expect(rows[index]?.textContent).not.toBe(item.prompt.cn);
      expect(rows[index]?.getAttribute("data-draft-suggested-prompt")).toBe(item.id);
    }
    expect(view.container.textContent).not.toContain(items[1]?.plugin?.label.cn);
  });

  it("assigns stagger delays in recommendation order", () => {
    render(createElement(ConversationDraftSuggestedPrompts, { items }));
    const rows = screen.getAllByRole("button");

    expect(rows[0]?.style.getPropertyValue("--nibi-draft-prompt-waterfall-delay")).toBe("0ms");
    expect(rows[1]?.style.getPropertyValue("--nibi-draft-prompt-waterfall-delay")).toBe("65ms");
  });

  it("loads the configured Lucide name without rendering an image URL", async () => {
    const view = render(createElement(ConversationDraftSuggestedPrompts, { items }));
    const iconSlot = view.container.querySelectorAll("[data-draft-suggested-prompt-icon]")[1];
    await waitFor(() => {
      expect(iconSlot?.querySelector('[data-client-scene-lucide-icon="file-text"]')).not.toBeNull();
    });
    expect(iconSlot?.querySelector("img")).toBeNull();
  });

  it("falls back without loading a URL when img is not a known Lucide name", () => {
    const view = render(
      createElement(ConversationDraftSuggestedPrompts, {
        items: [{ ...items[0]!, iconName: "https://cdn.example.com/icon.svg" }],
      }),
    );
    const iconSlot = view.container.querySelector("[data-draft-suggested-prompt-icon]");

    expect(iconSlot?.querySelector("img")).toBeNull();
    expect(iconSlot?.querySelector("svg.lucide-square-code")).not.toBeNull();
    expect(iconSlot?.querySelector("[data-client-scene-lucide-icon]")).toBeNull();
  });

  it("forwards the complete clicked recommendation config, and stays inert without a handler", () => {
    const onSelect = vi.fn();
    const view = render(createElement(ConversationDraftSuggestedPrompts, { items, onSelect }));
    fireEvent.click(screen.getAllByRole("button")[1]!);

    expect(onSelect).toHaveBeenCalledOnce();
    expect(onSelect).toHaveBeenCalledWith(items[1]);
    expect(items[0]?.plugin).toBeUndefined();
    expect(items[1]?.plugin?.stableId).toBe("document-skills@nibi-official");

    view.rerender(createElement(ConversationDraftSuggestedPrompts, { items }));
    expect(() => fireEvent.click(screen.getAllByRole("button")[0]!)).not.toThrow();
  });

  it("anchors the Plugin action Popover to the selected recommendation", async () => {
    const onAction = vi.fn();
    const onDismiss = vi.fn();
    const view = render(
      createElement(ConversationDraftSuggestedPrompts, {
        items,
        onSelect: vi.fn(),
      }),
    );
    const originalPluginButton = screen.getByRole("button", { name: "制作 PDF" });

    view.rerender(
      createElement(ConversationDraftSuggestedPrompts, {
        items,
        onSelect: vi.fn(),
        pluginActionPopover: {
          anchorItemId: "create-pdf",
          operationId: "install-document-skills",
          phase: "confirmation",
          message: "Enable Document Skills Plugin",
          actionLabel: "确认",
          onAction,
          onDismiss,
        },
      }),
    );

    const plainButton = screen.getByRole("button", { name: "检查 commit" });
    const pluginButton = screen.getByRole("button", { name: "制作 PDF" });
    expect(pluginButton).toBe(originalPluginButton);
    expect(plainButton.hasAttribute("data-draft-suggested-plugin-popover-anchor")).toBe(false);
    expect(pluginButton.getAttribute("data-draft-suggested-plugin-popover-anchor")).toBe("true");

    const popover = await waitFor(() => {
      const element = document.querySelector<HTMLElement>(
        '[data-draft-suggested-plugin-popover="confirmation"]',
      );
      expect(element).not.toBeNull();
      return element!;
    });
    expect(popover.getAttribute("data-anchor-item-id")).toBe("create-pdf");
    expect(popover.getAttribute("data-side")).toBe("bottom");
    expect(popover.getAttribute("data-draft-suggested-plugin-popover-offset")).toBe("9");
    expect(popover.classList.contains("gap-3")).toBe(true);
    const confirmationMessage = popover.querySelector(
      '[data-draft-suggested-plugin-popover-message="true"]',
    );
    expect(confirmationMessage?.textContent).toBe("Enable Document Skills Plugin");

    const confirmButton = screen.getByRole("button", { name: "确认" });
    fireEvent.click(confirmButton);
    expect(onAction).toHaveBeenCalledOnce();
    expect(onDismiss).not.toHaveBeenCalled();

    fireEvent.pointerDown(document.body);
    expect(onDismiss).toHaveBeenCalledOnce();

    view.rerender(
      createElement(ConversationDraftSuggestedPrompts, {
        items,
        onSelect: vi.fn(),
        pluginActionPopover: {
          anchorItemId: "create-pdf",
          operationId: "install-document-skills",
          phase: "success",
          message: "安装成功",
        },
      }),
    );
    const resultPopover = await waitFor(() => {
      const element = document.querySelector<HTMLElement>(
        '[data-draft-suggested-plugin-popover="success"]',
      );
      expect(element).not.toBeNull();
      return element!;
    });
    // 确认、进度和结果阶段必须复用同一个 PopoverContent；只复用 anchor 仍会让浮窗闪断重挂。
    expect(resultPopover).toBe(popover);
    expect(resultPopover.classList.contains("gap-0")).toBe(true);
    const successContent = resultPopover.querySelector<HTMLElement>(
      '[data-draft-suggested-plugin-success-content="true"]',
    );
    const successIcon = resultPopover.querySelector<SVGElement>(
      '[data-draft-suggested-plugin-success-icon="true"]',
    );
    expect(successContent?.textContent).toBe("安装成功");
    expect(successIcon).not.toBeNull();
    expect(screen.queryByRole("button", { name: "确认" })).toBeNull();
  });

  it("uses one responsive grid card instead of a horizontally scrolling chip row", () => {
    const view = render(createElement(ConversationDraftSuggestedPrompts, { items }));
    const root = view.container.querySelector<HTMLElement>(
      '[data-v4-draft-suggested-prompts="true"]',
    );
    const group = view.container.querySelector<HTMLElement>(
      '[data-v4-draft-suggested-prompts-group="true"]',
    );
    const cardText = view.container.querySelector<HTMLElement>(
      "[data-draft-suggested-prompt-text]",
    );

    expect(root?.className).toContain("@container/suggestions");
    expect(root?.className).not.toContain("overflow-x-auto");
    expect(group?.className).toContain("grid-cols-1");
    expect(group?.className).toContain("@min-[480px]/suggestions:grid-cols-2");
    expect(group?.className).toContain("@min-[840px]/suggestions:grid-cols-3");
    expect(cardText?.className).toContain("line-clamp-2");
  });

  it("renders the proactive header with refresh and close actions", () => {
    const onRefresh = vi.fn();
    const onClose = vi.fn();
    render(
      createElement(ConversationDraftSuggestedPrompts, {
        items,
        onSelect: vi.fn(),
        onRefresh,
        onClose,
      }),
    );

    expect(screen.getByText("推荐任务")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "换一批" }));
    expect(onRefresh).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "关闭推荐" }));
    expect(screen.getByText("关闭后可在设置中重新开启。")).not.toBeNull();
  });

  it("renders an optional description under the two-line title", () => {
    render(
      createElement(ConversationDraftSuggestedPrompts, {
        items: [
          {
            ...items[0]!,
            description: { cn: "补充说明", en: "Extra context" },
          },
        ],
      }),
    );

    expect(screen.getByText("补充说明")).not.toBeNull();
  });

  it("caps compact draft suggestions at four single-line cards in a four-column container", () => {
    const fiveItems: DraftSuggestedPromptItem[] = Array.from({ length: 5 }, (_, index) => ({
      id: `compact-${index}`,
      iconName: "file-text",
      label: { cn: `任务${index}`, en: `Task ${index}` },
      description: { cn: `描述${index}`, en: `Description ${index}` },
      prompt: { cn: `提示${index}`, en: `Prompt ${index}` },
    }));
    const view = render(
      createElement(ConversationDraftSuggestedPrompts, {
        items: fiveItems,
        variant: "compact",
      }),
    );

    // 服务端顺序取前四条，第五条既不渲染也不留下空槽。
    const rows = screen.getAllByRole("button");
    expect(rows).toHaveLength(4);
    expect(rows.map((row) => row.getAttribute("data-draft-suggested-prompt"))).toEqual([
      "compact-0",
      "compact-1",
      "compact-2",
      "compact-3",
    ]);
    expect(view.container.textContent).not.toContain("任务4");

    const group = view.container.querySelector<HTMLElement>(
      '[data-v4-draft-suggested-prompts-group="true"]',
    );
    expect(group?.className).toContain("grid-cols-2");
    expect(group?.className).toContain("@min-[520px]/suggestions:grid-cols-4");
    expect(group?.className).not.toContain("grid-cols-3");

    const cardText = view.container.querySelector<HTMLElement>(
      "[data-draft-suggested-prompt-text]",
    );
    expect(cardText?.className).toContain("truncate");
    expect(cardText?.className).not.toContain("line-clamp-2");
    expect(rows[0]?.className).toContain("h-9");
    // 紧凑形态不渲染描述行，标签也不会把第二行内容带进卡片。
    expect(view.container.querySelector("[data-draft-suggested-prompt-description]")).toBeNull();
    expect(view.container.textContent).not.toContain("描述0");
  });

  it("keeps the default wide-card variant for office proactive suggestions", () => {
    const fiveItems: DraftSuggestedPromptItem[] = Array.from({ length: 5 }, (_, index) => ({
      id: `default-${index}`,
      label: { cn: `任务${index}`, en: `Task ${index}` },
      description: { cn: `描述${index}`, en: `Description ${index}` },
      prompt: { cn: `提示${index}`, en: `Prompt ${index}` },
    }));
    const view = render(
      createElement(ConversationDraftSuggestedPrompts, { items: fiveItems, variant: "default" }),
    );

    expect(screen.getAllByRole("button")).toHaveLength(5);
    expect(
      view.container.querySelectorAll("[data-draft-suggested-prompt-description]"),
    ).toHaveLength(5);
    const group = view.container.querySelector<HTMLElement>(
      '[data-v4-draft-suggested-prompts-group="true"]',
    );
    expect(group?.className).toContain("@min-[840px]/suggestions:grid-cols-3");
    expect(group?.className).not.toContain("grid-cols-4");
  });

  it("renders four default proactive cards in a balanced 2x2 equal-height grid", () => {
    const fourItems: DraftSuggestedPromptItem[] = Array.from({ length: 4 }, (_, index) => ({
      id: `office-${index}`,
      label: { cn: `办公任务${index}`, en: `Office Task ${index}` },
      description: { cn: `说明${index}`, en: `Summary ${index}` },
      prompt: { cn: `提示${index}`, en: `Prompt ${index}` },
    }));
    const view = render(
      createElement(ConversationDraftSuggestedPrompts, { items: fourItems, variant: "default" }),
    );

    const group = view.container.querySelector<HTMLElement>(
      '[data-v4-draft-suggested-prompts-group="true"]',
    );
    expect(group?.className).toContain("grid-cols-1");
    expect(group?.className).toContain("@min-[480px]/suggestions:grid-cols-2");
    expect(group?.className).not.toContain("grid-cols-3");

    const listItems = Array.from(group?.querySelectorAll("li") ?? []);
    expect(listItems).toHaveLength(4);
    expect(listItems.every((li) => li.className.includes("flex"))).toBe(true);

    const cards = screen.getAllByRole("button");
    expect(cards).toHaveLength(4);
    expect(cards.every((card) => card.className.includes("h-full"))).toBe(true);
  });

  it("renders nothing when the recommendation list is empty", () => {
    const view = render(createElement(ConversationDraftSuggestedPrompts, { items: [] }));

    expect(view.container.firstChild).toBeNull();
  });
});
