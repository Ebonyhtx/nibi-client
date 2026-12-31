import { createElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { StorePluginItem } from "../src/settings/pluginStoreListing.js";
import type { PluginStoreActions } from "../src/settings/PluginStoreCard.js";

// 与 pluginStoreInstalledStripTooltip.test.ts 同款：ControlHintTooltip 依赖 Root 的
// TooltipProvider，SSR 单测里桩成透传 span，把 title 落到属性上便于断言 hover 文案。
vi.mock("@/ControlHintTooltip.js", () => ({
  ControlHintTooltip: ({ children, title }: { children: ReactNode; title: string }) =>
    createElement("span", { "data-tooltip-title": title }, children),
}));

// Route B de-commercialization: paid plan badges are never rendered in the
// plugin store card or detail header regardless of `listing.requiresPaidPlan`.
function makeItem(requiresPaidPlan: boolean | undefined): StorePluginItem {
  return {
    id: "custom-plugin@custom-marketplace",
    name: "custom-plugin",
    marketplace: "custom-marketplace",
    installed: false,
    restorable: false,
    orphaned: false,
    listing: {
      displayName: "Custom Plugin",
      ...(requiresPaidPlan === undefined ? {} : { requiresPaidPlan }),
    },
  };
}

const actions: PluginStoreActions = {
  onOpenDetail: () => {},
  onInstall: () => {},
  onUninstall: () => {},
  onSetEnabled: () => {},
  onUpdate: () => {},
  activeOperations: [],
  togglingPluginId: null,
};

async function renderCard(item: StorePluginItem): Promise<string> {
  const { PluginStoreCard } = await import("../src/settings/PluginStoreCard.js");
  const { NibiIntlProvider } = await import("@/i18n/IntlProvider.js");
  return renderToStaticMarkup(
    createElement(
      NibiIntlProvider,
      { initialLocale: "en-US" },
      createElement(PluginStoreCard, { item, actions, locale: "en-US" }),
    ),
  );
}

async function renderDetail(item: StorePluginItem): Promise<string> {
  const { PluginStoreDetailView } = await import("../src/settings/PluginStoreDetailView.js");
  const { NibiIntlProvider } = await import("@/i18n/IntlProvider.js");
  return renderToStaticMarkup(
    createElement(
      NibiIntlProvider,
      { initialLocale: "en-US" },
      createElement(PluginStoreDetailView, {
        item,
        actions,
        onRetryDescribe: () => {},
        onUsePrompt: () => {},
      }),
    ),
  );
}

describe("plugin store paid plan badge (de-commercialized)", () => {
  it("never renders a paid plan badge on store card or detail views", async () => {
    for (const requiresPaidPlan of [true, false, undefined] as const) {
      const cardHtml = await renderCard(makeItem(requiresPaidPlan));
      const detailHtml = await renderDetail(makeItem(requiresPaidPlan));
      expect(cardHtml).not.toContain("plugin-store-paid-plan-badge");
      expect(cardHtml).not.toContain("Coding Plan");
      expect(detailHtml).not.toContain("plugin-store-paid-plan-badge");
      expect(detailHtml).not.toContain("Coding Plan");
    }
  });
});
