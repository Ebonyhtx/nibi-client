// @vitest-environment jsdom
import { createElement } from "react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { NibiIntlProvider } from "@/i18n/IntlProvider.js";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu.js";
import {
  ComposerModelMenu,
  type ComposerModelOptions,
} from "@/chat-input-toolbar/ComposerModelMenu.js";
import type { ModelSelectGroup } from "@/ModelConfigSelect.js";

// jsdom 没有 matchMedia / ResizeObserver；ComposerProviderMenu 与 ScrollFadeViewport 都按能力探测。
beforeAll(() => {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  });
});

afterEach(() => {
  cleanup();
});

const groups: readonly ModelSelectGroup[] = [
  {
    key: "registry-provider:demo",
    label: "Demo",
    items: [
      { key: "a", value: "a", name: "Alpha" },
      { key: "b", value: "b", name: "beta-two" },
      { key: "c", value: "c", name: "Gamma" },
    ],
  },
];

const options: ComposerModelOptions = {
  providerLabel: "Provider",
  modelsLabel: "Models",
  effortLabel: "Effort",
  selectModelLabel: "Select model",
  levels: [],
  value: "a",
  onValueChange: () => {},
};

function renderMenu() {
  return render(
    createElement(
      NibiIntlProvider,
      { initialLocale: "en-US" },
      createElement(
        DropdownMenu,
        { defaultOpen: true },
        createElement(DropdownMenuTrigger, null, "open"),
        createElement(
          DropdownMenuContent,
          null,
          createElement(ComposerModelMenu, {
            groups,
            normalizedValue: "a",
            options,
            renderItems: (items) =>
              items.map((item) =>
                createElement(
                  "div",
                  { key: item.value, role: "menuitemradio", tabIndex: 0 },
                  item.name,
                ),
              ),
            renderConnection: () => null,
            isItemLocked: () => false,
            onSelectModel: () => {},
          }),
        ),
      ),
    ),
  );
}

function listOptions(): HTMLElement[] {
  return Array.from(
    document.querySelectorAll<HTMLElement>('[data-composer-model-list] [role="menuitemradio"]'),
  );
}

describe("ComposerModelMenu 搜索", () => {
  it("渲染搜索框与占位文案", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search") as HTMLInputElement;
    expect(search.getAttribute("placeholder")).toBe("Search models...");
    expect(search.getAttribute("role")).toBe("searchbox");
    expect(listOptions()).toHaveLength(3);
  });

  it("大小写与首尾空白不敏感地过滤模型名", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search");
    fireEvent.change(search, { target: { value: "  tWO  " } });
    expect(listOptions().map((element) => element.textContent)).toEqual(["beta-two"]);
  });

  it("清除按钮清空搜索并把焦点留在搜索框", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "beta" } });
    expect(listOptions()).toHaveLength(1);

    const clear = screen.getByTestId("composer-model-search-clear");
    fireEvent.click(clear);

    expect(search.value).toBe("");
    expect(listOptions()).toHaveLength(3);
    expect(document.activeElement).toBe(search);
    expect(screen.queryByTestId("composer-model-search-clear")).toBeNull();
  });

  it("无匹配时显示 role=status 空态", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search");
    fireEvent.change(search, { target: { value: "missing-model" } });

    expect(listOptions()).toHaveLength(0);
    const status = document.querySelector('[data-composer-model-list] [role="status"]');
    expect(status?.textContent).toBe("No models found");
  });

  it("ArrowDown 把焦点移交给第一个可选项", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search");
    fireEvent.keyDown(search, { key: "ArrowDown" });

    expect(document.activeElement?.textContent).toBe("Alpha");
  });

  it("输入字符不触发菜单 typeahead 抢焦点（字符键不外冒到菜单）", () => {
    renderMenu();
    const search = screen.getByTestId("composer-model-search") as HTMLInputElement;
    search.focus();
    fireEvent.keyDown(search, { key: "g" });
    // 焦点仍在输入框；过滤由 change 事件驱动，而不是菜单 typeahead。
    expect(document.activeElement).toBe(search);
  });
});
