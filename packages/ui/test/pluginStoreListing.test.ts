import { describe, expect, it } from "vitest";
import type {
  NibiAvailablePluginSummary,
  NibiInstalledPluginSummary,
  NibiPluginInfo,
  NibiPluginMarketplaceSummary,
} from "@nibi/shared";
import {
  buildStoreItems,
  canUpdatePluginItem,
  formatCanonicalPluginName,
  groupItemsByCategory,
  resolveItemDisplayName,
  resolvePluginDisplayName,
  resolvePluginEnableScope,
  resolvePluginStoreSegment,
  resolveUniquePluginListingByName,
  resolveLocalizedList,
  resolveLocalizedText,
  selectFeaturedItems,
  sortMarketplaceSources,
  sortInstalledStripItems,
  sortPersonalMarketplaceGroups,
  type StorePluginItem,
} from "../src/settings/pluginStoreListing.js";

function makeSummary(
  overrides: Partial<NibiAvailablePluginSummary> & { id: string },
): NibiAvailablePluginSummary {
  const [name = "", marketplace = ""] = overrides.id.split("@");
  return {
    name,
    marketplace,
    installed: false,
    ...overrides,
  };
}

function makeInfo(overrides: Partial<NibiPluginInfo> & { id: string }): NibiPluginInfo {
  const [name = "", marketplace = ""] = overrides.id.split("@");
  return {
    name,
    marketplace,
    enabled: true,
    source: "cache",
    skillRootCount: 0,
    commandRootCount: 0,
    mcpServerNames: [],
    rootPath: `/cache/${name}`,
    ...overrides,
  };
}

function makeMarketplace(
  overrides: Partial<NibiPluginMarketplaceSummary> & { id: string },
): NibiPluginMarketplaceSummary {
  return {
    name: overrides.id,
    source: {},
    pluginCount: 0,
    ...overrides,
  };
}

describe("pluginStoreListing", () => {
  function makeStoreItem(
    marketplace: string,
    publisherClass?: "nibi" | "platform" | "community",
  ): StorePluginItem {
    return {
      id: `demo@${marketplace}`,
      name: "demo",
      marketplace,
      installed: false,
      restorable: false,
      orphaned: false,
      listing: publisherClass ? { publisherClass } : undefined,
    };
  }

  it("routes publisherClass platform to public, community to community, and other sources to personal", () => {
    expect(resolvePluginStoreSegment(makeStoreItem("nibi-plugin-catalog", "platform"))).toBe("public");
    expect(resolvePluginStoreSegment(makeStoreItem("nibi-plugin-catalog", "nibi"))).toBe("public");
    expect(resolvePluginStoreSegment(makeStoreItem("nibi-plugin-catalog", "community"))).toBe(
      "community",
    );
    expect(resolvePluginStoreSegment(makeStoreItem("custom-market"))).toBe("personal");
    expect(resolvePluginStoreSegment(makeStoreItem("nibi-official", "platform"))).toBe("public");
  });

  it("only falls back to a listing when the plugin name is unique", () => {
    const official = makeSummary({
      id: "computer-use@nibi-official",
      listing: { displayName: "Computer Use" },
    });
    const custom = makeSummary({
      id: "computer-use@custom-marketplace",
      listing: { displayName: "Custom CUA" },
    });

    expect(resolveUniquePluginListingByName([official], "computer-use")).toEqual(official.listing);
    expect(resolveUniquePluginListingByName([official, custom], "computer-use")).toBeUndefined();
  });

  it("prefers the official listing name over the internal plugin slug", () => {
    expect(
      resolvePluginDisplayName(
        {
          name: "computer-use",
          listing: {
            displayName: "Computer Use",
            displayNameI18n: { "zh-CN": "电脑控制" },
          },
        },
        "en-US",
      ),
    ).toBe("Computer Use");
    expect(
      resolvePluginDisplayName(
        {
          name: "computer-use",
          listing: {
            displayName: "Computer Use",
            displayNameI18n: { "zh-CN": "电脑控制" },
          },
        },
        "zh-CN",
      ),
    ).toBe("电脑控制");
    expect(resolvePluginDisplayName({ name: "third-party-tool" }, "en-US")).toBe(
      "Third Party Tool",
    );
  });

  it("resolves localized text with exact locale then language-prefix fallback", () => {
    expect(resolveLocalizedText("zh-CN", "base", { "zh-CN": "精确" })).toBe("精确");
    expect(resolveLocalizedText("zh-CN", "base", { zh: "前缀" })).toBe("前缀");
    expect(resolveLocalizedText("en-US", "base", { en: "english" })).toBe("english");
    expect(resolveLocalizedText("en-US", "base", { "zh-CN": "中文" })).toBe("base");
    expect(resolveLocalizedList("zh-CN", ["base"], { zh: ["列表"] })).toEqual(["列表"]);
    expect(resolveLocalizedList("en-US", undefined, undefined)).toBeUndefined();
  });

  it("joins catalog, runtime, and installed records into store items", () => {
    const items = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({ id: "a@nibi-official", installed: true }),
        makeSummary({ id: "b@nibi-official" }),
      ],
      installedPlugins: [
        {
          id: "a@nibi-official",
          name: "a",
          marketplace: "nibi-official",
          enabled: true,
          scope: "user",
        } as NibiInstalledPluginSummary,
      ],
      plugins: [
        makeInfo({ id: "a@nibi-official" }),
        // 运行时独有（inline）插件也要出现在条目集合里。
        makeInfo({ id: "c@inline", source: "inline" }),
      ],
      restorableBuiltins: [makeSummary({ id: "d@nibi-official" })],
    });
    const byId = new Map(items.map((item) => [item.id, item]));
    expect(byId.get("a@nibi-official")?.installed).toBe(true);
    expect(byId.get("a@nibi-official")?.info).toBeDefined();
    expect(byId.get("a@nibi-official")?.installedMeta).toBeDefined();
    expect(byId.get("b@nibi-official")?.installed).toBe(false);
    expect(byId.get("c@inline")?.installed).toBe(true);
    expect(byId.get("c@inline")?.orphaned).toBe(false);
    expect(byId.get("d@nibi-official")?.restorable).toBe(true);
  });

  it("merges a restorable built-in with its catalog entry instead of dropping detail metadata", () => {
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({
          id: "document-skills@nibi-official",
          listing: {
            category: "productivity",
            displayName: "Document Skills",
            descriptionI18n: { "en-US": "Work with documents" },
          },
        }),
      ],
      installedPlugins: [],
      plugins: [],
      restorableBuiltins: [makeSummary({ id: "document-skills@nibi-official" })],
    });

    expect(item).toMatchObject({
      id: "document-skills@nibi-official",
      installed: false,
      restorable: true,
      listing: {
        category: "productivity",
        displayName: "Document Skills",
      },
    });
  });

  it("does not treat a missing-package configuration projection as installed inventory", () => {
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "personal-market" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({
          id: "missing@personal-market",
          installed: true,
          marketplace: "personal-market",
        }),
      ],
      installedPlugins: [],
      plugins: [
        makeInfo({
          id: "missing@personal-market",
          packageStatus: "missing",
          rootPath: "",
          source: "missing",
        }),
      ],
      restorableBuiltins: [],
    });

    expect(item).toMatchObject({
      id: "missing@personal-market",
      installed: false,
      info: {
        packageStatus: "missing",
      },
    });
  });

  it("keeps marketplace ownership when a stale restorable marker overlaps an installed record", () => {
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({ id: "document-skills@nibi-official", installed: true }),
      ],
      installedPlugins: [
        {
          id: "document-skills@nibi-official",
          name: "document-skills",
          marketplace: "nibi-official",
          enabled: true,
          scope: "user",
        } as NibiInstalledPluginSummary,
      ],
      plugins: [makeInfo({ id: "document-skills@nibi-official", enabled: true })],
      restorableBuiltins: [makeSummary({ id: "document-skills@nibi-official" })],
    });

    expect(item).toMatchObject({
      id: "document-skills@nibi-official",
      installed: true,
      restorable: false,
      info: { enabled: true },
      installedMeta: { enabled: true },
    });
  });

  it("marks a cache install as orphaned when its known marketplace source is absent", () => {
    const [item] = buildStoreItems({
      marketplaces: [],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [],
      installedPlugins: [
        {
          id: "orphan@personal-market",
          name: "orphan",
          marketplace: "personal-market",
          enabled: true,
          scope: "user",
          updateStatus: "update-available",
        } as NibiInstalledPluginSummary,
      ],
      plugins: [makeInfo({ id: "orphan@personal-market" })],
      restorableBuiltins: [],
    });

    expect(item).toMatchObject({
      id: "orphan@personal-market",
      installed: true,
      orphaned: true,
    });
    expect(canUpdatePluginItem(item)).toBe(false);
  });

  it("does not infer orphaned from a missing catalog listing when the source still exists", () => {
    const installedMeta: NibiInstalledPluginSummary = {
      id: "installed@personal-market",
      name: "installed",
      marketplace: "personal-market",
      enabled: true,
      scope: "user",
      updateStatus: "update-available",
    };
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "personal-market" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [],
      installedPlugins: [installedMeta],
      plugins: [makeInfo({ id: "installed@personal-market" })],
      restorableBuiltins: [],
    });

    expect(item?.orphaned).toBe(false);
    expect(canUpdatePluginItem(item)).toBe(true);
  });

  it("does not turn missing configuration into an installable item without a catalog source", () => {
    const missing = makeInfo({
      id: "document-skills@nibi-official",
      source: "missing",
      packageStatus: "missing",
      rootPath: "",
    });
    const input = {
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [],
      installedPlugins: [],
      plugins: [missing],
      restorableBuiltins: [],
    };
    expect(buildStoreItems(input)).toEqual([]);
    // 配置诊断必须仍留给设置页，不能通过删源数据来掩盖商店误投影。
    expect(input.plugins).toEqual([missing]);
    expect(
      buildStoreItems({ ...input, availablePlugins: [makeSummary({ id: missing.id })] }),
    ).toEqual([
      expect.objectContaining({ id: missing.id, installed: false, summary: expect.any(Object) }),
    ]);
  });

  it("never marks official plugins as orphaned when the catalog listing is absent", () => {
    const [item] = buildStoreItems({
      marketplaces: [],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [],
      installedPlugins: [],
      plugins: [
        makeInfo({
          id: "builtin@nibi-official",
          source: "official",
        }),
      ],
      restorableBuiltins: [],
    });

    expect(item?.orphaned).toBe(false);
  });

  it("allows updates only when the installed item still has a marketplace source", () => {
    const installedMeta: NibiInstalledPluginSummary = {
      id: "plugin@personal-market",
      name: "plugin",
      marketplace: "personal-market",
      enabled: true,
      scope: "user",
      updateStatus: "update-available",
    };

    expect(canUpdatePluginItem({ installedMeta, orphaned: false })).toBe(true);
    expect(canUpdatePluginItem({ installedMeta, orphaned: true })).toBe(false);
    expect(
      canUpdatePluginItem({
        installedMeta: { ...installedMeta, updateStatus: "none" },
        orphaned: false,
      }),
    ).toBe(false);
  });

  it("selects featured items from public marketplaces in catalog order", () => {
    const items = buildStoreItems({
      marketplaces: [
        makeMarketplace({ id: "nibi-official" }),
        makeMarketplace({ id: "claude-plugins-official" }),
      ],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({ id: "alpha@nibi-official" }),
        makeSummary({ id: "beta@nibi-official" }),
        makeSummary({ id: "gamma@claude-plugins-official" }),
      ],
      installedPlugins: [],
      plugins: [],
      restorableBuiltins: [],
    });
    const publicItems = items.filter((item) => item.marketplace === "nibi-official");
    const featured = selectFeaturedItems(publicItems, [
      makeMarketplace({ id: "nibi-official", featured: ["beta", "missing", "alpha"] }),
      // 非公开市场的 featured 名单不参与。
      makeMarketplace({ id: "claude-plugins-official", featured: ["gamma"] }),
    ]);
    expect(featured.map((item) => item.name)).toEqual(["beta", "alpha"]);
  });

  it("orders category groups identically across locales with a fixed product order", () => {
    const items = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({ id: "a@nibi-official", listing: { category: "productivity" } }),
        makeSummary({ id: "b@nibi-official", listing: { category: "developer-tools" } }),
        makeSummary({ id: "c@nibi-official", listing: { category: "legal" } }),
        makeSummary({ id: "d@nibi-official", listing: { category: "template" } }),
        makeSummary({ id: "e@nibi-official", listing: { category: "utilities" } }),
        makeSummary({ id: "f@nibi-official", listing: { category: "zebra-unknown" } }),
        makeSummary({ id: "h@nibi-official", listing: { category: "finance" } }),
        makeSummary({ id: "g@nibi-official" }),
      ],
      installedPlugins: [],
      plugins: [],
      restorableBuiltins: [],
    });
    // 固定产品顺序：已知分类按 KNOWN_CATEGORY_ORDER，未知分类按 slug 排在其后，other 恒最后；
    // 与 UI locale 无关（旧实现按本地化标签排序，zh 拼音序与 en 字母序会得到不同分组顺序）。
    const expected = [
      "productivity",
      "developer-tools",
      "utilities",
      "finance",
      "legal",
      "template",
      "zebra-unknown",
      "other",
    ];
    for (const locale of ["zh-CN", "en-US"]) {
      expect(groupItemsByCategory(items, locale).map((group) => group.category)).toEqual(expected);
    }
  });

  it("prefers listing display name with locale resolution", () => {
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({
          id: "a@nibi-official",
          listing: { displayName: "Alpha", displayNameI18n: { "zh-CN": "阿尔法" } },
        }),
      ],
      installedPlugins: [],
      plugins: [],
      restorableBuiltins: [],
    });
    expect(item).toBeDefined();
    expect(resolveItemDisplayName(item!, "zh-CN")).toBe("阿尔法");
    expect(resolveItemDisplayName(item!, "en-US")).toBe("Alpha");
  });

  it("formats a canonical plugin name when no display name is configured", () => {
    const [item] = buildStoreItems({
      marketplaces: [makeMarketplace({ id: "nibi-official" })],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [
        makeSummary({
          id: "cloudbase-skills@nibi-official",
          name: "cloudbase-skills",
        }),
      ],
      installedPlugins: [],
      plugins: [],
      restorableBuiltins: [],
    });
    expect(item).toBeDefined();
    expect(resolveItemDisplayName(item!, "en-US")).toBe("Cloudbase Skills");
    expect(formatCanonicalPluginName("nibi-guide", "en-US")).toBe("NIBI Guide");
    expect(formatCanonicalPluginName("aws-mcp-server", "en-US")).toBe("AWS MCP Server");
    expect(formatCanonicalPluginName("AWS_mCp_tools", "en-US")).toBe("AWS MCP Tools");
  });

  it("sorts built-in and inline plugins first, then marketplace plugins by installedAt desc", () => {
    const items = buildStoreItems({
      marketplaces: [
        makeMarketplace({ id: "m" }),
        makeMarketplace({ id: "nibi-official" }),
      ],
      marketplaceAvailabilityKnown: true,
      availablePlugins: [],
      installedPlugins: [
        {
          id: "old@m",
          name: "old",
          marketplace: "m",
          enabled: true,
          scope: "user",
          installedAt: "2026-01-01T00:00:00Z",
        } as NibiInstalledPluginSummary,
        {
          id: "new@m",
          name: "new",
          marketplace: "m",
          enabled: true,
          scope: "user",
          installedAt: "2026-07-01T00:00:00Z",
        } as NibiInstalledPluginSummary,
        {
          id: "builtin@nibi-official",
          name: "builtin",
          marketplace: "nibi-official",
          enabled: true,
          scope: "user",
          installedAt: "2025-01-01T00:00:00Z",
        } as NibiInstalledPluginSummary,
      ],
      plugins: [
        makeInfo({ id: "old@m" }),
        makeInfo({ id: "new@m" }),
        makeInfo({ id: "inline@inline", source: "inline" }),
        makeInfo({ id: "builtin@nibi-official", source: "official" }),
      ],
      restorableBuiltins: [],
    });
    const sorted = sortInstalledStripItems(items, "en-US");
    expect(sorted.map((item) => item.name)).toEqual(["builtin", "inline", "new", "old"]);
  });

  it("orders personal marketplace groups by lastUpdated descending, sinking unknown to the end", () => {
    const groups = [
      { marketplace: "claude-plugins-official", title: "Claude Code Plugins", items: [] },
      { marketplace: "nibi-plugins-test", title: "nibi-plugins-test", items: [] },
      { marketplace: "never-refreshed", title: "never-refreshed", items: [] },
      { marketplace: "paid-demo-market", title: "paid-demo-market", items: [] },
    ];
    const sorted = sortPersonalMarketplaceGroups(
      groups,
      [
        makeMarketplace({ id: "claude-plugins-official", lastUpdated: "2026-01-01T00:00:00Z" }),
        makeMarketplace({ id: "nibi-plugins-test", lastUpdated: "2026-08-20T12:00:00Z" }),
        makeMarketplace({ id: "paid-demo-market", lastUpdated: "2026-08-20T12:00:00Z" }),
        // never-refreshed 无记录：没有 lastUpdated，按缺失沉底。
      ],
      "en-US",
    );
    expect(sorted.map((group) => group.marketplace)).toEqual([
      // 最近刷新的在前；同刻（nibi-plugins-test / paid-demo-market）按显示名字母序，Nibi 在前。
      "nibi-plugins-test",
      "paid-demo-market",
      "claude-plugins-official",
      "never-refreshed",
    ]);
  });

  it("pins official sources and sorts custom sources by lastUpdated", () => {
    const sorted = sortMarketplaceSources(
      [
        makeMarketplace({
          id: "never-refreshed",
          name: "Never Refreshed",
        }),
        makeMarketplace({
          id: "nibi-plugins-test",
          name: "nibi-plugins-test",
          lastUpdated: "2026-08-20T12:00:00Z",
        }),
        makeMarketplace({
          id: "claude-plugins-official",
          name: "claude-plugins-official",
          lastUpdated: "2026-01-01T00:00:00Z",
        }),
        makeMarketplace({
          id: "nibi-official",
          name: "nibi-official",
          lastUpdated: "2026-08-20T23:00:00Z",
        }),
        makeMarketplace({
          id: "nibi-labs",
          name: "nibi-labs",
          lastUpdated: "2026-08-20T12:00:00Z",
        }),
      ],
      "en-US",
    );

    expect(sorted.map((marketplace) => marketplace.id)).toEqual([
      "nibi-official",
      "claude-plugins-official",
      "nibi-labs",
      "nibi-plugins-test",
      "never-refreshed",
    ]);
  });
});

describe("document plugin default order", () => {
  const names = ["pdf", "presentations", "spreadsheets", "documents"];
  const ids = names.map((name) => `${name}@nibi-official`);
  const items = buildStoreItems({
    marketplaces: [],
    installedPlugins: [],
    restorableBuiltins: [],
    availablePlugins: ["aaa", ...names.toReversed()].map((name) =>
      makeSummary({
        id: `${name}@nibi-official`,
        installed: true,
        listing: { category: "productivity" },
      }),
    ),
    plugins: ["aaa", ...names].map((name) =>
      makeInfo({
        id: `${name}@nibi-official`,
        source: "official",
        enabled: false,
      }),
    ),
  });
  it.each(["en-US", "zh-CN"])(
    "pins documents across installed and category views in %s",
    (locale) => {
      expect(
        sortInstalledStripItems(items, locale)
          .slice(0, 4)
          .map((item) => item.id),
      ).toEqual(ids);
      expect(
        groupItemsByCategory(items, locale)[0]
          ?.items.slice(0, 4)
          .map((item) => item.id),
      ).toEqual(ids);
      expect(items[0]?.name).toBe("aaa");
    },
  );
  it("retains explicit server priority and skips absent document plugins", () => {
    const groups = groupItemsByCategory(
      items.filter((item) => item.name !== "pdf"),
      "en-US",
      {
        pluginOrder: { productivity: ["aaa@nibi-official"] },
      },
    );
    expect(groups[0]?.items.map((item) => item.name)).toEqual([
      "aaa",
      "presentations",
      "spreadsheets",
      "documents",
    ]);
  });
  it("does not pin personal plugins with the same name", () => {
    const personal = items.map((item) => ({
      ...item,
      id: `${item.name}@personal`,
      marketplace: "personal",
    }));
    expect(sortInstalledStripItems(personal, "en-US")[0]?.name).toBe("aaa");
  });
});

describe("resolvePluginEnableScope", () => {
  it("defaults to user scope and keeps workspace only for a project-level disable", () => {
    expect(resolvePluginEnableScope(undefined)).toBe("user");
    expect(resolvePluginEnableScope({ info: undefined })).toBe("user");
    expect(
      resolvePluginEnableScope({
        info: { enabledSource: "user" } as NibiPluginInfo,
      }),
    ).toBe("user");
    expect(
      resolvePluginEnableScope({
        info: { enabledSource: "workspace" } as NibiPluginInfo,
      }),
    ).toBe("workspace");
  });
});
