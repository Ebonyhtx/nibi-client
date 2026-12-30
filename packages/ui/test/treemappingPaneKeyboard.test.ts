// @vitest-environment jsdom

import { createElement } from "react";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NibiIntlProvider } from "@/i18n/IntlProvider.js";
import { TreemappingPane } from "@/TreemappingPane.js";
import type { TaskChatMessage } from "@/lib/taskChatMessageTypes.js";

const workspacePath = "/workspace";

vi.mock("@/v4/useTreemappingConversationMessage.js", () => ({
  useTreemappingConversationMessage: () =>
    ({
      id: "assistant-1",
      role: "assistant",
      content: "",
      timestamp: 1,
      toolCalls: [
        {
          toolId: "read-1",
          kind: "read",
          title: "Read app.ts",
          input: { file_path: "/workspace/src/app.ts" },
          output: {},
          raw: undefined,
          status: "completed",
          startedAt: 10,
        },
      ],
    }) satisfies TaskChatMessage,
}));

afterEach(() => cleanup());

function pressed(element: HTMLElement | null) {
  return element?.getAttribute("aria-pressed");
}

function renderPane() {
  const view = render(
    createElement(
      NibiIntlProvider,
      { initialLocale: "zh-CN" },
      createElement(TreemappingPane, {
        activeTaskId: "task-1",
        workspacePath,
        source: { kind: "current" },
      }),
    ),
  );
  // 目录块是 role=button 的 section（根目录 /workspace 与子目录 src）；文件块是树里唯一的原生 button。
  const [rootBox, srcBox] = Array.from(
    view.container.querySelectorAll<HTMLElement>('section[role="button"]'),
  );
  const fileBox = view.container.querySelector<HTMLElement>("button[aria-pressed]");
  return { rootBox, srcBox, fileBox };
}

describe("TreemappingPane directory boxes", () => {
  it("lets the keyboard select a directory", () => {
    const { rootBox, srcBox, fileBox } = renderPane();
    expect(rootBox).toBeInstanceOf(HTMLElement);
    expect(srcBox).toBeInstanceOf(HTMLElement);
    expect(fileBox).toBeInstanceOf(HTMLElement);

    // 默认选中第一个文件；目录块可聚焦，用 aria-pressed 表达选中态。
    expect(pressed(fileBox)).toBe("true");
    expect(rootBox?.getAttribute("tabindex")).toBe("0");
    expect(pressed(rootBox)).toBe("false");

    // Enter 选中根目录。
    fireEvent.keyDown(rootBox, { key: "Enter" });
    expect(pressed(rootBox)).toBe("true");
    expect(pressed(fileBox)).toBe("false");

    // Space 选中子目录，并且不再滚动页面。
    expect(fireEvent.keyDown(srcBox, { key: " " })).toBe(false);
    expect(pressed(srcBox)).toBe("true");
    expect(pressed(rootBox)).toBe("false");
  });

  it("does not let a key pressed on an inner file box fall through to the directory", () => {
    const { rootBox, srcBox, fileBox } = renderPane();
    fireEvent.keyDown(srcBox, { key: "Enter" });
    expect(pressed(srcBox)).toBe("true");

    // 焦点在文件块上按 Enter：按键先冒泡到目录块，浏览器随后才合成文件块自己的 click。
    fireEvent.keyDown(fileBox, { key: "Enter" });
    expect(pressed(srcBox)).toBe("true");

    fireEvent.click(fileBox);
    expect(pressed(fileBox)).toBe("true");
    expect(pressed(srcBox)).toBe("false");
    expect(pressed(rootBox)).toBe("false");
  });

  it("still selects a directory on click", () => {
    const { rootBox, fileBox } = renderPane();
    fireEvent.click(rootBox);
    expect(pressed(rootBox)).toBe("true");
    expect(pressed(fileBox)).toBe("false");
  });
});
