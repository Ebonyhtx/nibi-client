// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IPluginManagementService } from "@nibi/services";
import type { NibiPluginInfo } from "@nibi/shared";
import { TooltipProvider } from "@/components/ui/tooltip.js";
import { PluginStorePage } from "@/settings/PluginStorePage.js";
import type { PluginStoreActions } from "@/settings/PluginStoreCard.js";
import type { StorePluginItem } from "@/settings/pluginStoreListing.js";
import {
  resetScopedPluginManagementStoresForTests,
  useScopedPluginManagementStore,
} from "@/store/pluginManagementStore.js";
import { resetPluginManagementSnapshotsForTests } from "@/store/pluginManagementStoreLoading.js";

const PLUGIN_ID = "panel@personal-market";
let service: IPluginManagementService;
let latestActions: PluginStoreActions;
let latestItems: StorePluginItem[] = [];
const openMock = vi.hoisted(() =>
  vi.fn(async (_pluginId: string, enable?: () => Promise<boolean>) => {
    if (enable) await enable();
  }),
);
const roots: Root[] = [];

vi.mock("@/hooks/usePlatform.js", () => ({
  usePlatform: () => ({ reportTelemetryEvent: vi.fn() }),
}));
vi.mock("@/hooks/useServices.js", () => ({
  useServices: () => ({ pluginManagementService: service, skillsService: {} }),
  useOptionalServices: () => null,
}));
vi.mock("@/hooks/usePluginStoreOrder.js", () => ({
  usePluginStoreOrder: () => ({ order: [], refresh: vi.fn() }),
}));
vi.mock("@/store/TabStoreProvider.js", () => ({ useOptionalTabStore: () => undefined }));
vi.mock("@/plugin-ui/index.js", () => ({
  useMarketPluginUi: () => ({
    open: openMock,
    surfaces: [],
    selectSurface: vi.fn(),
    closeSelection: vi.fn(),
  }),
  resolvePluginUiSurfaceTitle: () => "Panel",
}));
vi.mock("@/i18n/IntlProvider.js", () => ({
  useNibiIntl: () => ({
    intl: { formatMessage: ({ id }: { id: string }) => id },
    locale: "en-US",
  }),
}));
vi.mock("@/settings/useNibiMembership.js", () => ({
  useNibiMembership: () => ({ canUsePaidPlugins: true, refresh: vi.fn() }),
}));
vi.mock("@/conversation-workspace-target/PluginAddMenu.js", () => ({
  PluginAddMenu: () => null,
}));
vi.mock("@/settings/PluginStoreListView.js", () => ({
  PluginStoreListView: (props: { items: StorePluginItem[]; actions: PluginStoreActions }) => {
    latestItems = props.items;
    latestActions = props.actions;
    return null;
  },
}));
vi.mock("@/settings/PluginUninstallConfirmDialog.js", () => ({
  PluginConsentDialog: () => null,
  PluginUninstallConfirmDialog: () => null,
}));
vi.mock("@/settings/PluginStoreSourcesDialog.js", () => ({
  PluginStoreSourcesDialog: () => null,
}));
vi.mock("@/settings/AddMarketplaceSourceDialog.js", () => ({
  AddMarketplaceSourceDialog: () => null,
}));
vi.mock("@/settings/NibiMembershipDialog.js", () => ({
  NibiMembershipDialog: () => null,
}));

function makePlugin(overrides: Partial<NibiPluginInfo> = {}): NibiPluginInfo {
  return {
    id: PLUGIN_ID,
    name: "panel",
    enabled: true,
    enabledSource: "user",
    source: "cache",
    marketplace: "personal-market",
    skillCount: 0,
    skillRootCount: 0,
    commandRootCount: 0,
    mcpServerNames: [],
    rootPath: "/cache/panel",
    uiSurfaces: [
      {
        id: "main",
        server: "panel",
        resourceUri: "ui://panel/main.html",
        title: "Panel",
      },
    ],
    ...overrides,
  };
}

function createServiceMock(initialWorkspacePaused = true): IPluginManagementService {
  let workspacePaused = initialWorkspacePaused;
  return {
    listPlugins: vi.fn(async (params: { configScope?: "user" | "workspace" }) => ({
      plugins: [
        params.configScope === "user"
          ? makePlugin({ enabled: true, enabledSource: "user" })
          : makePlugin({
              enabled: !workspacePaused,
              enabledSource: workspacePaused ? "workspace" : "user",
            }),
      ],
      diagnostics: [],
    })),
    getPluginsOverview: vi.fn(async () => ({
      marketplaces: [{ id: "personal-market", name: "Personal", source: {}, pluginCount: 1 }],
      availablePlugins: [
        {
          id: PLUGIN_ID,
          name: "panel",
          marketplace: "personal-market",
          installed: true,
          componentTypes: ["ui"],
        },
      ],
      installedPlugins: [
        {
          id: PLUGIN_ID,
          name: "panel",
          marketplace: "personal-market",
          enabled: true,
          scope: "user",
        },
      ],
      restorableBuiltins: [],
      diagnostics: [],
    })),
    setPluginEnabled: vi.fn(async (params: { enabled: boolean; scope?: "user" | "workspace" }) => {
      if (params.scope === "workspace") workspacePaused = !params.enabled;
      return {
        plugin: makePlugin({
          enabled: !workspacePaused,
          enabledSource: workspacePaused ? "workspace" : "user",
        }),
        enabled: !workspacePaused,
      };
    }),
  } as unknown as IPluginManagementService;
}

async function mountPage(embedded: boolean): Promise<void> {
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(async () => {
    root.render(
      createElement(
        TooltipProvider,
        null,
        createElement(PluginStorePage, {
          workspacePath: "/project/a",
          sessionId: "session-1",
          embedded,
        }),
      ),
    );
  });
}

describe("PluginStorePage configScope behavior", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetScopedPluginManagementStoresForTests();
    resetPluginManagementSnapshotsForTests();
    service = createServiceMock();
    latestItems = [];
  });

  afterEach(async () => {
    for (const root of roots) await act(async () => root.unmount());
    roots.length = 0;
  });

  it("keeps main-nav marketplace on user configScope and writes user toggles", async () => {
    await mountPage(false);

    await vi.waitFor(() => expect(latestItems).toHaveLength(1));
    expect(service.listPlugins).toHaveBeenCalledWith({
      workspacePath: "/project/a",
      configScope: "user",
    });
    expect(latestItems[0]?.info?.enabled).toBe(true);
    expect(latestActions.onOpenUi).toBeUndefined();

    await act(async () => {
      latestActions.onSetEnabled?.(PLUGIN_ID, false);
    });
    await vi.waitFor(() => expect(service.setPluginEnabled).toHaveBeenCalledTimes(1));
    expect(service.setPluginEnabled).toHaveBeenCalledWith(
      expect.objectContaining({ pluginId: PLUGIN_ID, enabled: false, scope: "user" }),
    );
  });

  it("loads effective workspace projection in embedded side-pane market and clears workspace disable when opening UI", async () => {
    await mountPage(true);

    await vi.waitFor(() => expect(latestItems[0]?.info?.enabled).toBe(false));
    expect(service.listPlugins).toHaveBeenCalledWith({ workspacePath: "/project/a" });
    expect(latestItems[0]?.info?.enabledSource).toBe("workspace");
    expect(latestActions.onOpenUi).toBeDefined();

    await act(async () => {
      latestActions.onOpenUi?.(latestItems[0]!);
    });
    await vi.waitFor(() => expect(openMock).toHaveBeenCalledTimes(1));
    expect(service.setPluginEnabled).toHaveBeenCalledWith(
      expect.objectContaining({ pluginId: PLUGIN_ID, enabled: true, scope: "workspace" }),
    );
    await vi.waitFor(() => expect(latestItems[0]?.info?.enabled).toBe(true));
  });

  it("defaults embedded toggles without workspace override to user scope", async () => {
    await mountPage(true);

    await vi.waitFor(() => expect(latestItems).toHaveLength(1));
    // 先把项目覆盖启用回到 user 态，再在未指定项目的草稿/默认状态暂停，应写入 user 层。
    await act(async () => {
      latestActions.onSetEnabled?.(PLUGIN_ID, true);
    });
    await vi.waitFor(() => expect(latestItems[0]?.info?.enabledSource).toBe("user"));

    await act(async () => {
      latestActions.onSetEnabled?.(PLUGIN_ID, false);
    });
    await vi.waitFor(() => expect(service.setPluginEnabled).toHaveBeenCalledTimes(2));
    expect(service.setPluginEnabled).toHaveBeenLastCalledWith(
      expect.objectContaining({ pluginId: PLUGIN_ID, enabled: false, scope: "user" }),
    );
  });

  it("refreshes cached embedded market projection after an unmounted workspace pause (PLM-UI-001)", async () => {
    service = createServiceMock(false);
    await mountPage(true);
    await vi.waitFor(() => expect(latestItems[0]?.info?.enabled).toBe(true));

    // Close embedded side-pane market so its scoped store unsubscribes while snapshot stays cached.
    await act(async () => roots.pop()?.unmount());

    // Pause the plugin in workspace scope via a workspace-scoped management store (Main Nav Settings).
    let workspaceStore!: ReturnType<typeof useScopedPluginManagementStore>;
    function WorkspacePauseHarness() {
      workspaceStore = useScopedPluginManagementStore(service, {
        workspacePath: "/project/a",
        configScope: "workspace",
      });
      return null;
    }
    const helperRoot = createRoot(document.createElement("div"));
    roots.push(helperRoot);
    await act(async () => {
      helperRoot.render(createElement(WorkspacePauseHarness));
    });
    await act(async () => {
      await workspaceStore.getState().initialize({
        workspacePath: "/project/a",
        configScope: "workspace",
        pluginService: service,
      });
      await workspaceStore.getState().setEnabled(PLUGIN_ID, false, service, "workspace");
    });

    // Reopen embedded side-pane market: stale snapshot renders first, background refresh must converge to disabled.
    await mountPage(true);
    await vi.waitFor(() => expect(latestItems[0]?.info?.enabled).toBe(false));
    expect(latestItems[0]?.info?.enabledSource).toBe("workspace");
  });
});
